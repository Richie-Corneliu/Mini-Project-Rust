use std::collections::{HashMap, VecDeque};
use std::io::Write;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use bytes::Bytes;
use tokio::sync::mpsc;

use crate::config::{
    CanonicalZone, DetectorConfig, RawNode, Settings, expand_source, load_nodes, normalize_zones,
    save_zones_entry,
};
use crate::detector::{
    PreparedInput, RtdetrDetector, SceneLightingState, SizeHeuristicParams,
    build_night_tonemap_lut, filter_night_glare, postprocess_raw_with_calibration,
    prepare_input_into_with_lut,
};
use crate::renderer::{RenderExtras, render_and_encode_jpeg_with_extras};
use crate::state::{AppState, StopSignal, WorkerControlEvent};
use crate::stats::{
    BucketCounts, ClassCounts, DailyStatsDoc, NodeStatsDoc, hour_wib, now_wib, slot_wib, today_wib,
};
use crate::streamer::{StreamOptions, VideoStreamer, find_ffmpeg};
use crate::tracker::{CBIoUTracker, TrackerConfig};
use crate::zone_counter::{ZoneCounter, ZoneCounterConfig};

struct ResetOnDrop(Arc<AtomicBool>);
impl Drop for ResetOnDrop {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

struct ActiveWorkerGuard(AppState);
impl ActiveWorkerGuard {
    fn enter(state: AppState) -> Self {
        state
            .inner
            .telemetry
            .active_workers
            .fetch_add(1, Ordering::Relaxed);
        Self(state)
    }
}
impl Drop for ActiveWorkerGuard {
    fn drop(&mut self) {
        self.0
            .inner
            .telemetry
            .active_workers
            .fetch_sub(1, Ordering::Relaxed);
    }
}

fn detect_nvenc(ffmpeg: &std::path::Path) -> bool {
    static HAS_NVENC: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *HAS_NVENC.get_or_init(|| {
        let mut cmd = Command::new(ffmpeg);
        cmd.args(["-hide_banner", "-encoders"]);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
        }
        cmd.output()
            .ok()
            .is_some_and(|out| String::from_utf8_lossy(&out.stdout).contains("h264_nvenc"))
    })
}

fn recorder_codec_args(use_nvenc: bool) -> &'static [&'static str] {
    if use_nvenc {
        &["-c:v", "h264_nvenc", "-preset", "p4", "-cq", "26", "-pix_fmt", "yuv420p"]
    } else {
        &["-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p"]
    }
}

struct Recorder {
    tx: Option<std::sync::mpsc::SyncSender<Arc<Vec<u8>>>>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl Recorder {
    fn start(project_root: &std::path::Path, node_id: &str, w: u32, h: u32, fps: f64) -> Option<Self> {
        let ffmpeg = find_ffmpeg()?;
        let rec_dir = project_root.join("logs").join("recordings");
        let _ = std::fs::create_dir_all(&rec_dir);
        let ts = now_wib().format("%Y%m%d_%H%M%S");
        let out_path = rec_dir.join(format!("{node_id}_{ts}.mp4"));
        let fps_i = (fps.round() as i32).clamp(5, 30);
        let fps_str = fps_i.to_string();
        let use_nvenc = detect_nvenc(&ffmpeg);

        let mut cmd = Command::new(&ffmpeg);
        cmd.args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgb24",
            "-s",
            &format!("{w}x{h}"),
            "-r",
            &fps_str,
            "-i",
            "pipe:0",
        ]);
        cmd.args(recorder_codec_args(use_nvenc));
        cmd.arg(&out_path);
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
        }

        let mut child: Child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                tracing::warn!("[{node_id}] failed to start recording ffmpeg: {e}");
                return None;
            }
        };
        let Some(mut stdin) = child.stdin.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        };

        let (tx, rx) = std::sync::mpsc::sync_channel::<Arc<Vec<u8>>>(4);
        let nid = node_id.to_string();
        let handle = std::thread::Builder::new()
            .name(format!("rec-{node_id}"))
            .spawn(move || {
                while let Ok(frame) = rx.recv() {
                    if stdin.write_all(&frame).is_err() {
                        break;
                    }
                }
                drop(stdin);
                let _ = child.wait();
                tracing::info!("[{nid}] recording saved: {}", out_path.display());
            })
            .ok();

        Some(Self {
            tx: Some(tx),
            handle,
        })
    }

    fn write_nonblocking(&self, rgb: &Arc<Vec<u8>>) {
        if let Some(ref tx) = self.tx {
            let _ = tx.try_send(rgb.clone());
        }
    }

    fn stop(mut self) {
        self.tx.take();
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.tx.take();
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

struct BatchRequest {
    prep: PreparedInput,
    tx: std::sync::mpsc::SyncSender<Result<(Vec<f32>, Vec<usize>), String>>,
}

struct BatchQueueState {
    pending: VecDeque<BatchRequest>,
    closed: bool,
}

/// Shared GPU batch inference coordinator collecting up to `max_batch` frames
/// within `batch_window_ms` so TensorRT / CUDA amortize per-launch overhead.
struct BatchInferenceCoordinator {
    queue: Arc<(Mutex<BatchQueueState>, Condvar)>,
    buf_pool: Arc<Mutex<Vec<Vec<f32>>>>,
    input_name: String,
    input_is_f16: bool,
    imgsz: u32,
    cfg: DetectorConfig,
}

impl BatchInferenceCoordinator {
    fn start(
        state: AppState,
        mut detector: RtdetrDetector,
        num_nodes: usize,
        batch_window_ms: f64,
    ) -> Arc<Self> {
        let supports_batch = detector.dynamic_batch()
            && !matches!(
                detector.active_ep.as_str(),
                "DmlExecutionProvider" | "CPUExecutionProvider"
            );
        let max_batch = if supports_batch {
            num_nodes.clamp(1, 4)
        } else {
            1
        };
        let batch_window = Duration::from_secs_f64(batch_window_ms.clamp(0.0, 25.0) / 1000.0);
        let input_name = detector.input_name().to_string();
        let input_is_f16 = detector.input_is_f16();
        let imgsz = detector.imgsz();
        let cfg = detector.cfg.clone();
        let active_ep = detector.active_ep.clone();

        state
            .inner
            .telemetry
            .max_batch
            .store(max_batch, Ordering::Relaxed);
        if let Ok(mut ep_g) = state.inner.telemetry.ep.try_write() {
            *ep_g = active_ep.clone();
        } else {
            let st_ep = state.clone();
            let ep_val = active_ep.clone();
            tokio::spawn(async move {
                *st_ep.inner.telemetry.ep.write().await = ep_val;
            });
        }

        tracing::info!(
            "BatchInferenceCoordinator active (EP={}, max_batch={}, window_ms={:.1})",
            active_ep,
            max_batch,
            batch_window.as_secs_f64() * 1000.0
        );

        let queue = Arc::new((
            Mutex::new(BatchQueueState {
                pending: VecDeque::with_capacity(max_batch * 2),
                closed: false,
            }),
            Condvar::new(),
        ));

        let buf_pool: Arc<Mutex<Vec<Vec<f32>>>> = Arc::new(Mutex::new(Vec::with_capacity(max_batch * 2)));
        let pool_bg = buf_pool.clone();
        let q_bg = queue.clone();
        let st_tel = state;
        if let Err(e) = std::thread::Builder::new()
            .name("atcs-gpu-batch".to_string())
            .spawn(move || {
                let mut guard = q_bg.0.lock().expect("batch queue mutex");
                loop {
                    while guard.pending.is_empty() && !guard.closed {
                        guard = q_bg.1.wait(guard).expect("batch cvar wait");
                    }
                    if guard.closed {
                        while let Some(req) = guard.pending.pop_front() {
                            let _ = req.tx.send(Err("shutdown".to_string()));
                        }
                        break;
                    }
                    let target_batch = st_tel
                        .inner
                        .telemetry
                        .active_workers
                        .load(Ordering::Relaxed)
                        .clamp(1, max_batch);
                    if target_batch > 1 && guard.pending.len() < target_batch && !batch_window.is_zero() {
                        let deadline = Instant::now() + batch_window;
                        while guard.pending.len() < target_batch && !guard.closed {
                            let now = Instant::now();
                            if now >= deadline {
                                break;
                            }
                            let (next_g, timeout_res) = q_bg
                                .1
                                .wait_timeout(guard, deadline - now)
                                .expect("batch cvar wait_timeout");
                            guard = next_g;
                            if timeout_res.timed_out() {
                                break;
                            }
                        }
                    }
                    if guard.closed {
                        while let Some(req) = guard.pending.pop_front() {
                            let _ = req.tx.send(Err("shutdown".to_string()));
                        }
                        break;
                    }

                    let count = guard.pending.len().min(max_batch);
                    let batch: Vec<BatchRequest> = guard.pending.drain(..count).collect();
                    drop(guard);

                    let (preps, senders): (Vec<PreparedInput>, Vec<_>) =
                        batch.into_iter().map(|r| (r.prep, r.tx)).unzip();
                    let batch_count = preps.len() as u64;
                    let t_inf = Instant::now();
                    let infer_res = detector.run_batch_raw_slice(&preps);
                    if let Ok(mut pool) = pool_bg.lock() {
                        for p in preps {
                            if pool.len() < 8 {
                                pool.push(p.nchw_f32);
                            }
                        }
                    }
                    match infer_res {
                        Ok(outs) => {
                            let ms_tenths = (t_inf.elapsed().as_secs_f64() * 10000.0).round() as u64;
                            let tel = &st_tel.inner.telemetry;
                            tel.total_batches.fetch_add(1, Ordering::Relaxed);
                            tel.total_frames_inferred
                                .fetch_add(batch_count, Ordering::Relaxed);
                            tel.last_batch_ms_tenths.store(ms_tenths, Ordering::Relaxed);
                            let prev_ema = tel.avg_batch_ms_tenths.load(Ordering::Relaxed);
                            let next_ema = if prev_ema == 0 {
                                ms_tenths
                            } else {
                                (prev_ema * 85 + ms_tenths * 15) / 100
                            };
                            tel.avg_batch_ms_tenths.store(next_ema, Ordering::Relaxed);
                            for (tx, out) in senders.into_iter().zip(outs.into_iter()) {
                                let _ = tx.send(Ok(out));
                            }
                        }
                        Err(e) => {
                            let msg = e.to_string();
                            tracing::warn!("Batch GPU inference error: {msg}");
                            for tx in senders {
                                let _ = tx.send(Err(msg.clone()));
                            }
                        }
                    }

                    guard = q_bg.0.lock().expect("batch queue mutex");
                }
            })
        {
            tracing::error!("Failed to spawn batch GPU thread: {e}");
        }

        Arc::new(Self {
            queue,
            buf_pool,
            input_name,
            input_is_f16,
            imgsz,
            cfg,
        })
    }

    fn take_buf(&self) -> Vec<f32> {
        self.buf_pool
            .lock()
            .ok()
            .and_then(|mut pool| pool.pop())
            .unwrap_or_default()
    }

    fn infer_blocking(&self, prep: PreparedInput) -> Result<(Vec<f32>, Vec<usize>), String> {
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        {
            let mut guard = self.queue.0.lock().map_err(|_| "batch mutex poisoned".to_string())?;
            if guard.closed {
                return Err("shutdown".to_string());
            }
            guard.pending.push_back(BatchRequest { prep, tx });
            self.queue.1.notify_one();
        }
        rx.recv().map_err(|_| "batch channel closed".to_string())?
    }

    fn close(&self) {
        if let Ok(mut guard) = self.queue.0.lock() {
            guard.closed = true;
            self.queue.1.notify_all();
        }
    }
}

impl Drop for BatchInferenceCoordinator {
    fn drop(&mut self) {
        self.close();
    }
}

pub fn start_node_workers(state: AppState, settings: Settings) {
    let nodes = load_nodes(&state.inner.nodes_path).unwrap_or_default();

    let detector = match RtdetrDetector::load(&state.inner.project_root, settings.detector.clone()) {
        Ok(d) => d,
        Err(e) => {
            tracing::error!("Failed to load RT-DETR ONNX detector: {e}; workers will not run");
            return;
        }
    };

    let coordinator = BatchInferenceCoordinator::start(
        state.clone(),
        detector,
        nodes.len().max(1),
        settings.detector.batch_window_ms,
    );

    let coord_shutdown = coordinator.clone();
    let shutdown_notify = state.inner.shutdown_notify.clone();
    tokio::spawn(async move {
        shutdown_notify.notified().await;
        coord_shutdown.close();
    });

    let (ev_tx, mut ev_rx) = mpsc::unbounded_channel::<WorkerControlEvent>();
    let mut worker_stops: HashMap<String, Arc<StopSignal>> = HashMap::new();

    for node in nodes {
        if !node.enabled {
            tracing::info!("[{}] Skipping inactive node on startup", node.id);
            continue;
        }
        let stop = Arc::new(StopSignal::new());
        worker_stops.insert(node.id.clone(), stop.clone());
        let st = state.clone();
        let cfg = settings.clone();
        let coord = coordinator.clone();
        tokio::spawn(async move {
            run_node_worker(st, coord, cfg, node, stop).await;
        });
    }

    let st_mgr = state.clone();
    let cfg_mgr = settings.clone();
    let coord_mgr = coordinator;
    tokio::spawn(async move {
        *st_mgr.inner.worker_events_tx.write().await = Some(ev_tx);
        loop {
            tokio::select! {
                Some(ev) = ev_rx.recv() => {
                    match ev {
                        WorkerControlEvent::StartOrRestart(node) => {
                            if let Some(old_stop) = worker_stops.remove(&node.id) {
                                old_stop.cancel();
                                tokio::time::sleep(Duration::from_millis(80)).await;
                            }
                            if !node.enabled {
                                continue;
                            }
                            let stop = Arc::new(StopSignal::new());
                            worker_stops.insert(node.id.clone(), stop.clone());
                            let st = st_mgr.clone();
                            let cfg = cfg_mgr.clone();
                            let coord = coord_mgr.clone();
                            tokio::spawn(async move {
                                run_node_worker(st, coord, cfg, node, stop).await;
                            });
                        }
                        WorkerControlEvent::Stop(nid) => {
                            if let Some(old_stop) = worker_stops.remove(&nid) {
                                old_stop.cancel();
                            }
                        }
                    }
                }
                _ = st_mgr.inner.shutdown_notify.notified() => {
                    for (_, stop) in worker_stops.drain() {
                        stop.cancel();
                    }
                    break;
                }
            }
        }
    });

    let st_persist = state;
    let save_interval = settings.persistence.save_interval_sec.max(2);
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(save_interval));
        let mut current_date = today_wib();
        loop {
            tokio::select! {
                _ = interval.tick() => {
                    let now_date = today_wib();
                    if now_date != current_date {
                        archive_snapshot_for_date(&st_persist, &current_date).await;
                        rollover_midnight(&st_persist).await;
                        current_date = now_date;
                    }
                    persist_snapshot_for_date(&st_persist, &current_date).await;
                }
                _ = st_persist.inner.shutdown_notify.notified() => {
                    persist_snapshot_for_date(&st_persist, &current_date).await;
                    break;
                }
            }
        }
    });
}

async fn rollover_midnight(state: &AppState) {
    let node_ids: Vec<String> = {
        let mut map = state.inner.nodes_state.write().await;
        for st in map.values_mut() {
            st.motor = 0;
            st.mobil = 0;
            st.bus = 0;
            st.truk = 0;
            st.by_direction.clear();
            st.hourly_counts.clear();
            st.slot_counts.clear();
            st.session_starts.clear();
            st.peak_occupancy = 0;
        }
        map.keys().cloned().collect()
    };
    let mut cq = state.inner.command_queue.write().await;
    for nid in node_ids {
        cq.entry(nid).or_default().push(serde_json::json!("reset"));
    }
}

async fn build_daily_stats_doc(state: &AppState, date: &str) -> DailyStatsDoc {
    let map = state.inner.nodes_state.read().await;
    let mut nodes_doc = HashMap::new();
    for (nid, st) in map.iter() {
        let counts = ClassCounts {
            motor: st.motor,
            mobil: st.mobil,
            bus: st.bus,
            truk: st.truk,
        };
        nodes_doc.insert(
            nid.clone(),
            NodeStatsDoc {
                total: counts.total(),
                counts,
                by_direction: st.by_direction.clone(),
                hourly_counts: st.hourly_counts.clone(),
                slot_counts: st.slot_counts.clone(),
                session_starts: st.session_starts.clone(),
            },
        );
    }
    DailyStatsDoc {
        date: date.to_string(),
        nodes: nodes_doc,
    }
}

async fn persist_snapshot_for_date(state: &AppState, date: &str) {
    let doc = build_daily_stats_doc(state, date).await;
    if let Err(e) = state.inner.stats_store.save_atomic(&doc) {
        tracing::warn!("Failed to persist daily_stats: {e}");
    }
}

async fn archive_snapshot_for_date(state: &AppState, date: &str) {
    let doc = build_daily_stats_doc(state, date).await;
    if !doc.has_data() {
        return;
    }
    if let Err(e) = state.inner.stats_store.archive_atomic(&doc, date) {
        tracing::warn!("Failed to archive daily_stats for {date}: {e}");
    } else {
        tracing::info!("Archived daily_stats for {date}");
    }
}

fn merge_direction_counts(
    base: &HashMap<String, ClassCounts>,
    live: &HashMap<String, ClassCounts>,
) -> HashMap<String, ClassCounts> {
    let mut out = base.clone();
    for (k, v) in live {
        let entry = out.entry(k.clone()).or_default();
        entry.motor += v.motor;
        entry.mobil += v.mobil;
        entry.bus += v.bus;
        entry.truk += v.truk;
    }
    out
}

fn apply_bucket_delta(
    bucket: &mut BucketCounts,
    dir: &mut ClassCounts,
    class_name: &str,
    reattributed_from: Option<&str>,
) {
    if let Some(old_cls) = reattributed_from {
        match old_cls {
            "motor" => {
                bucket.motor = bucket.motor.saturating_sub(1);
                dir.motor = dir.motor.saturating_sub(1);
            }
            "mobil" => {
                bucket.mobil = bucket.mobil.saturating_sub(1);
                dir.mobil = dir.mobil.saturating_sub(1);
            }
            "bus" => {
                bucket.bus = bucket.bus.saturating_sub(1);
                dir.bus = dir.bus.saturating_sub(1);
            }
            "truk" | "truk/bus" => {
                bucket.truk = bucket.truk.saturating_sub(1);
                dir.truk = dir.truk.saturating_sub(1);
            }
            _ => {}
        }
    }
    match class_name {
        "motor" => {
            bucket.motor += 1;
            dir.motor += 1;
        }
        "mobil" => {
            bucket.mobil += 1;
            dir.mobil += 1;
        }
        "bus" => {
            bucket.bus += 1;
            dir.bus += 1;
        }
        "truk" | "truk/bus" => {
            bucket.truk += 1;
            dir.truk += 1;
        }
        _ => {}
    }
    bucket.total = bucket.motor + bucket.mobil + bucket.bus + bucket.truk;
}

fn resolve_points_update_zone(
    points_val: &serde_json::Value,
    existing_zones: &[CanonicalZone],
    frame_dims: (u32, u32),
) -> Option<Vec<CanonicalZone>> {
    let arr = points_val.as_array()?;
    if arr.len() < 3 {
        return None;
    }
    let fw = frame_dims.0.max(1) as f64;
    let fh = frame_dims.1.max(1) as f64;
    let mut poly = Vec::with_capacity(arr.len());
    for p in arr {
        let pair = p.as_array()?;
        if pair.len() != 2 {
            return None;
        }
        let x = pair[0].as_f64()?;
        let y = pair[1].as_f64()?;
        let (px, py) = if (0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y) {
            ((x * fw).round() as i32, (y * fh).round() as i32)
        } else {
            (x.round() as i32, y.round() as i32)
        };
        poly.push([px, py]);
    }
    let first = existing_zones.first();
    Some(vec![CanonicalZone {
        id: first.map(|z| z.id.clone()).unwrap_or_else(|| "zone_1".to_string()),
        name: first.map(|z| z.name.clone()).unwrap_or_else(|| "Utama".to_string()),
        direction: first.map(|z| z.direction.clone()).unwrap_or_else(|| "all".to_string()),
        color: first.map(|z| z.color.clone()).unwrap_or_else(|| "#eab308".to_string()),
        points: poly.clone(),
        polygon: poly,
    }])
}

async fn run_node_worker(
    state: AppState,
    coordinator: Arc<BatchInferenceCoordinator>,
    settings: Settings,
    node: RawNode,
    node_stop: Arc<StopSignal>,
) {
    let _active_guard = ActiveWorkerGuard::enter(state.clone());
    let node_id = node.id.clone();
    let node_name = node.nama.clone().unwrap_or_else(|| node_id.clone());
    let raw_src = node
        .source
        .as_ref()
        .map(|s| s.as_display_string())
        .unwrap_or_default();
    let source = expand_source(&raw_src);
    if source.is_empty() {
        tracing::warn!("[{node_id}] Empty stream source; worker exiting");
        return;
    }

    let zones = node
        .zones
        .as_ref()
        .and_then(|v| normalize_zones(Some(v), true, true).ok())
        .unwrap_or_default();

    let tc = &settings.detector.tracker_config;
    let mut tracker = CBIoUTracker::new(TrackerConfig {
        lost_track_buffer: tc.lost_track_buffer,
        track_activation_threshold: tc.track_activation_threshold,
        minimum_consecutive_frames: tc.minimum_consecutive_frames,
        minimum_iou_threshold_first_assoc: tc.minimum_iou_threshold_first_assoc,
        minimum_iou_threshold_second_assoc: tc.minimum_iou_threshold_second_assoc,
        ..Default::default()
    });

    let mut zc_cfg = ZoneCounterConfig::default();
    zc_cfg.dedup_cooldown_sec = settings.counter.dedup_cooldown_sec;
    zc_cfg.dedup_radius_px = settings.counter.dedup_radius_px;
    zc_cfg.min_displacement_px = settings.counter.min_displacement_px;
    zc_cfg.class_window = settings.counter.class_window;
    zc_cfg.motor_lock_frames = settings.counter.motor_lock_frames;
    zc_cfg.motor_flip_frames = settings.counter.motor_flip_frames;
    zc_cfg.car_lock_frames = settings.counter.car_lock_frames;
    zc_cfg.car_flip_frames = settings.counter.car_flip_frames;
    zc_cfg.truck_confirm_frames = settings.counter.truck_confirm_frames;
    zc_cfg.bus_min_area = node.bus_min_area;
    zc_cfg.bus_promote_area = node.bus_min_area.map(|v| v * 1.25);
    zc_cfg.bus_min_height_ratio = node.bus_min_height_ratio;
    zc_cfg.bus_promote_max_aspect = settings.counter.bus_promote_max_aspect;
    zc_cfg.bus_truck_flip_frames = settings.counter.bus_truck_flip_frames;
    zc_cfg.cabin_iou = settings.counter.cabin_iou;
    zc_cfg.cabin_area_ratio = settings.counter.cabin_area_ratio;
    zc_cfg.still_count_frames = settings.counter.still_count_frames;
    zc_cfg.still_min_conf = settings.counter.still_min_conf;
    zc_cfg.ghost_ttl_frames = settings.counter.ghost_ttl_frames;
    zc_cfg.ghost_radius_px = settings.counter.ghost_radius_px;
    zc_cfg.min_track_frames = node
        .min_track_frames
        .unwrap_or(settings.counter.min_track_frames);
    zc_cfg.motion_mode = node
        .motion_mode
        .clone()
        .unwrap_or_else(|| settings.counter.motion_mode.clone());
    zc_cfg.motion_window_frames = settings.counter.motion_window_frames;
    zc_cfg.stop_speed_px = settings.counter.stop_speed_px;
    zc_cfg.stop_frames = settings.counter.stop_frames;
    zc_cfg.resume_displacement_px = settings.counter.resume_displacement_px;
    zc_cfg.creep_displacement_px = settings.counter.creep_displacement_px;
    zc_cfg.resume_frames = settings.counter.resume_frames;
    zc_cfg.move_step_px = settings.counter.move_step_px;
    zc_cfg.stationary_lock_iou = settings.counter.stationary_lock_iou;
    zc_cfg.stationary_lock_clear_frames = settings.counter.stationary_lock_clear_frames;
    zc_cfg.allow_overtake_cross_zone = node
        .allow_overtake_cross_zone
        .unwrap_or(settings.counter.allow_overtake_cross_zone);
    zc_cfg.overtake_max_dist_px = node
        .overtake_max_dist_px
        .or(settings.counter.overtake_max_dist_px);
    zc_cfg.overtake_min_frames = settings.counter.overtake_min_frames;
    zc_cfg.overtake_max_angle_deg = settings.counter.overtake_max_angle_deg;
    zc_cfg.overtake_min_disp_mult = settings.counter.overtake_min_disp_mult;
    zc_cfg.occlusion_ghost_ttl_mult = settings.counter.occlusion_ghost_ttl_mult;
    zc_cfg.cabin_rel_speed_px = settings.counter.cabin_rel_speed_px;
    if let Some(tma) = node.truck_min_area {
        zc_cfg.truck_min_area = tma;
        zc_cfg.truck_promote_area = tma * 1.25;
    }
    if let Some(sf) = node.scale_far {
        zc_cfg.scale_far = sf;
    }
    if let Some(sn) = node.scale_near {
        zc_cfg.scale_near = sn;
    }
    if let Some(tmhr) = node.truck_min_height_ratio {
        zc_cfg.truck_min_height_ratio = tmhr;
    }
    if let Some(dirs) = node.allowed_directions.clone() {
        zc_cfg.allowed_directions = Some(dirs);
    }

    let mut counter = ZoneCounter::new(&zones, zc_cfg);
    let stream_opts = StreamOptions {
        backoff_sec: settings.stream.backoff_sec,
        rtsp_timeout_sec: settings.stream.rtsp_timeout_sec,
        rtsp_probesize: settings.stream.rtsp_probesize,
        rtsp_analyzeduration_us: settings.stream.rtsp_analyzeduration_us,
    };
    let mut streamer = VideoStreamer::start_with_options(node_id.clone(), source, stream_opts);

    let start_wall = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0);

    let (mut base_motor, mut base_mobil, mut base_bus, mut base_truk, mut base_by_direction) = {
        let mut map = state.inner.nodes_state.write().await;
        let st = map.entry(node_id.clone()).or_default();
        let hhmm = now_wib().format("%H:%M").to_string();
        if !st.session_starts.contains(&hhmm) {
            st.session_starts.push(hhmm);
        }
        (st.motor, st.mobil, st.bus, st.truk, st.by_direction.clone())
    };

    let input_name: Arc<str> = Arc::from(coordinator.input_name.as_str());
    let input_is_f16 = coordinator.input_is_f16;
    let imgsz = coordinator.imgsz;
    let det_cfg = Arc::new(coordinator.cfg.clone());

    let render_busy = Arc::new(AtomicBool::new(false));
    let mut fps_ema = 0.0f64;
    let mut last_tick = Instant::now();
    let mut current_zones = Arc::new(zones);
    let mut show_diagnostics = settings.ui.show_diagnostics
        || std::env::var("ATCS_DIAGNOSTICS")
            .ok()
            .is_some_and(|v| matches!(v.trim(), "1" | "true" | "TRUE" | "yes"));
    {
        let mut map = state.inner.nodes_state.write().await;
        if let Some(st) = map.get_mut(&node_id) {
            st.diagnostics = show_diagnostics;
        }
    }
    let mut trails: HashMap<i64, VecDeque<[i32; 2]>> = HashMap::new();
    let mut frame_rendered_once = false;
    let mut recorder: Option<Recorder> = None;
    let mut last_frame_dims = (1280u32, 720u32);
    let mut counted_buckets: HashMap<i64, (String, String)> = HashMap::new();
    let mut lighting = SceneLightingState::new(
        &det_cfg.night_mode,
        det_cfg.night_luma_enter,
        det_cfg.night_luma_exit,
    );
    let tonemap_lut: Option<Arc<[f32; 256]>> = if det_cfg.night_tone_map {
        Some(Arc::new(build_night_tonemap_lut()))
    } else {
        None
    };
    let mut glare_dropped_total: u64 = 0;
    let mut last_captured_at: Option<Instant> = None;
    let mut reconnecting_since: Option<Instant> = None;
    let mut freeze_grace_frames: u8 = 0;
    let gap_thresh_sec = settings.stream.gap_thresh_sec.max(0.1);
    let reconnecting_grace =
        Duration::from_secs_f64(settings.stream.reconnecting_grace_sec.clamp(0.0, 30.0));

    loop {
        if node_stop.is_cancelled() {
            break;
        }
        for cmd in state.pop_commands(&node_id).await {
            if cmd.as_str() == Some("reset") {
                counter.reset();
                tracker.reset();
                trails.clear();
                counted_buckets.clear();
                base_motor = 0;
                base_mobil = 0;
                base_bus = 0;
                base_truk = 0;
                base_by_direction.clear();
                glare_dropped_total = 0;
                last_captured_at = None;
                freeze_grace_frames = 0;
            } else if cmd.as_str() == Some("diagnostics") {
                show_diagnostics = !show_diagnostics;
                let mut map = state.inner.nodes_state.write().await;
                if let Some(st) = map.get_mut(&node_id) {
                    st.diagnostics = show_diagnostics;
                }
            } else if cmd.as_str() == Some("record") {
                if let Some(rec) = recorder.take() {
                    rec.stop();
                } else {
                    recorder = Recorder::start(
                        &state.inner.project_root,
                        &node_id,
                        last_frame_dims.0,
                        last_frame_dims.1,
                        if fps_ema > 1.0 { fps_ema } else { 15.0 },
                    );
                }
                let mut map = state.inner.nodes_state.write().await;
                if let Some(st) = map.get_mut(&node_id) {
                    st.recording = recorder.is_some();
                }
            } else if cmd.get("action").and_then(|v| v.as_str()) == Some("update_zone") {
                if let Some(zv) = cmd.get("zones")
                    && let Ok(nz) = normalize_zones(Some(zv), false, false)
                {
                    counter.apply_zones(&nz);
                    current_zones = Arc::new(nz);
                } else if let Some(pv) = cmd.get("points")
                    && let Some(nz) = resolve_points_update_zone(pv, &current_zones, last_frame_dims)
                {
                    let _ = save_zones_entry(&state.inner.nodes_path, &node_id, nz.clone());
                    state.invalidate_nodes_cache();
                    counter.apply_zones(&nz);
                    current_zones = Arc::new(nz);
                }
            }
        }

        let pkt = match streamer.take_latest() {
            Some(p) => {
                reconnecting_since = None;
                p
            }
            None => {
                if streamer.is_reconnecting() {
                    let since = reconnecting_since.get_or_insert_with(Instant::now);
                    if should_mark_reconnecting(
                        last_captured_at.is_some(),
                        since.elapsed(),
                        reconnecting_grace,
                    ) {
                        state.mark_reconnecting(&node_id).await;
                        state.observe_stream_status(&node_id, &node_name, "RECONNECTING").await;
                    }
                } else {
                    reconnecting_since = None;
                }
                tokio::select! {
                    _ = streamer.wait_for_frame() => continue,
                    _ = tokio::time::sleep(Duration::from_millis(250)) => continue,
                    _ = state.inner.shutdown_notify.notified() => break,
                    _ = node_stop.cancelled() => break,
                }
            }
        };

        last_frame_dims = (pkt.width, pkt.height);
        if let Some(ref rec) = recorder {
            rec.write_nonblocking(&pkt.rgb);
        }

        let dt = last_tick.elapsed().as_secs_f64().max(1e-3);
        last_tick = Instant::now();
        let inst_fps = 1.0 / dt;
        fps_ema = if fps_ema == 0.0 {
            inst_fps
        } else {
            0.85 * fps_ema + 0.15 * inst_fps
        };

        let dt_sec = last_captured_at
            .map(|prev| pkt.captured_at.saturating_duration_since(prev).as_secs_f64())
            .unwrap_or(1.0 / 25.0);
        last_captured_at = Some(pkt.captured_at);

        let is_night = lighting.update(&pkt.rgb, pkt.width, pkt.height);
        let scene_luma = lighting.ema_luma;
        tracker.set_night_mode(is_night, det_cfg.night_conf_boost);

        let coord_clone = coordinator.clone();
        let zones_clone = Arc::clone(&current_zones);
        let det_cfg_clone = Arc::clone(&det_cfg);
        let in_name = Arc::clone(&input_name);
        let rgb_for_infer = pkt.rgb.clone();
        let lut_for_infer = if is_night { tonemap_lut.clone() } else { None };
        let w = pkt.width;
        let h = pkt.height;
        let tma = node.truck_min_area;
        let cma = node.car_min_area;
        let sf = node.scale_far;
        let sn = node.scale_near;
        let tmhr = node.truck_min_height_ratio;
        let bma = node.bus_min_area;
        let bmhr = node.bus_min_height_ratio;

        let mut dets = tokio::task::spawn_blocking(move || {
            let buf = coord_clone.take_buf();
            let lut_ref = lut_for_infer.as_deref();
            let prep = prepare_input_into_with_lut(
                &rgb_for_infer,
                w,
                h,
                imgsz,
                &in_name,
                input_is_f16,
                lut_ref,
                buf,
            )
            .ok()?;
            let (raw_f32, shape) = coord_clone.infer_blocking(prep).ok()?;
            let params = SizeHeuristicParams {
                truck_min_area: tma.unwrap_or(det_cfg_clone.truck_min_area),
                car_min_area: cma.unwrap_or(det_cfg_clone.car_min_area),
                truck_min_height_ratio: tmhr.unwrap_or(det_cfg_clone.truck_min_height_ratio),
                bus_min_area: bma.or(det_cfg_clone.bus_min_area),
                bus_min_height_ratio: bmhr.or(det_cfg_clone.bus_min_height_ratio),
                bus_demote_conf: Some(det_cfg_clone.bus_demote_conf),
                frame_height: Some(h),
                perspective_scaling: det_cfg_clone.perspective_scaling,
                scale_far: sf.unwrap_or(det_cfg_clone.scale_far),
                scale_near: sn.unwrap_or(det_cfg_clone.scale_near),
            };
            Some(postprocess_raw_with_calibration(
                &det_cfg_clone,
                &raw_f32,
                &shape,
                w,
                h,
                &zones_clone,
                &params,
            ))
        })
        .await
        .ok()
        .flatten()
        .unwrap_or_default();

        if is_night && det_cfg.night_glare_filter {
            let (filtered, dropped) = filter_night_glare(dets, &pkt.rgb, w, h, &counter.zones);
            glare_dropped_total += dropped;
            dets = filtered;
        }

        let eff_gap_thresh = effective_gap_threshold(gap_thresh_sec, fps_ema);
        let gap_freeze = dt_sec > eff_gap_thresh;
        let severe_stall = dt_sec >= (eff_gap_thresh * 1.8).max(0.8);
        if gap_freeze && severe_stall {
            freeze_grace_frames = 1;
        }
        let is_freeze = gap_freeze || freeze_grace_frames > 0;
        if !gap_freeze {
            freeze_grace_frames = freeze_grace_frames.saturating_sub(1);
        }

        let tracked = tracker.update_with_dt(&dets, dt_sec);
        if node_stop.is_cancelled() {
            break;
        }
        let now_sec = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs_f64())
            .unwrap_or(0.0);
        let events = counter.update(&tracked, now_sec, is_freeze);
        let cc = counter.class_counts();
        let tot_motor = base_motor + cc.motor;
        let tot_mobil = base_mobil + cc.mobil;
        let tot_bus = base_bus + cc.bus;
        let tot_truk = base_truk + cc.truk;
        let occ = counter.occupancy;

        {
            let mut map = state.inner.nodes_state.write().await;
            if node_stop.is_cancelled() {
                break;
            }
            let st = map.entry(node_id.clone()).or_default();
            st.motor = tot_motor;
            st.mobil = tot_mobil;
            st.bus = tot_bus;
            st.truk = tot_truk;
            st.by_direction = merge_direction_counts(&base_by_direction, &counter.counts_by_direction);
            st.occupancy = occ;
            st.peak_occupancy = st.peak_occupancy.max(occ);
            st.fps = fps_ema;
            if st.start_time <= 0.0 {
                st.start_time = start_wall;
            }
            st.last_seen = Some(Instant::now());
            st.reconnecting = false;
            st.recording = recorder.is_some();
            st.diagnostics = show_diagnostics;
            st.frame_size = Some((w, h));

            if !events.is_empty() {
                let hk = hour_wib();
                let sk = slot_wib();
                for ev in &events {
                    let (target_hk, target_sk) = if ev.reattributed_from.is_some() {
                        counted_buckets
                            .get(&ev.track_id)
                            .cloned()
                            .unwrap_or_else(|| (hk.clone(), sk.clone()))
                    } else {
                        if counted_buckets.len() > 2000 {
                            let min_keep = ev.track_id.saturating_sub(1000);
                            counted_buckets.retain(|&tid, _| tid >= min_keep);
                            if counted_buckets.len() > 2000 {
                                counted_buckets.clear();
                            }
                        }
                        counted_buckets.insert(ev.track_id, (hk.clone(), sk.clone()));
                        (hk.clone(), sk.clone())
                    };
                    let hb = st
                        .hourly_counts
                        .entry(target_hk)
                        .or_insert_with(BucketCounts::default);
                    let mut h_dir = hb.by_direction.remove(&ev.zone_name).unwrap_or_default();
                    apply_bucket_delta(hb, &mut h_dir, &ev.class_name, ev.reattributed_from.as_deref());
                    hb.by_direction.insert(ev.zone_name.clone(), h_dir);

                    let sb = st
                        .slot_counts
                        .entry(target_sk)
                        .or_insert_with(BucketCounts::default);
                    let mut s_dir = sb.by_direction.remove(&ev.zone_name).unwrap_or_default();
                    apply_bucket_delta(sb, &mut s_dir, &ev.class_name, ev.reattributed_from.as_deref());
                    sb.by_direction.insert(ev.zone_name.clone(), s_dir);
                }
            }
        }

        state.observe_stream_status(&node_id, &node_name, "LIVE").await;
        state.observe_traffic_status(&node_id, &node_name, occ).await;

        let mut active_ids = std::collections::HashSet::with_capacity(tracked.len());
        for td in &tracked {
            if td.tracker_id < 0 {
                continue;
            }
            active_ids.insert(td.tracker_id);
            let cx = ((td.det.xyxy[0] + td.det.xyxy[2]) * 0.5).round() as i32;
            let cy = ((td.det.xyxy[1] + td.det.xyxy[3]) * 0.5).round() as i32;
            let q = trails.entry(td.tracker_id).or_default();
            if q.back().is_none_or(|p| (p[0] - cx).abs() + (p[1] - cy).abs() >= 3) {
                q.push_back([cx, cy]);
                while q.len() > 12 {
                    q.pop_front();
                }
            }
        }
        trails.retain(|tid, _| active_ids.contains(tid));

        // Fire-and-forget non-blocking HUD + JPEG encode so AI worker never stalls on JPEG
        if (!frame_rendered_once || state.is_node_render_active(&node_id).await)
            && !render_busy.swap(true, Ordering::AcqRel)
        {
            frame_rendered_once = true;
            let live_counts = ClassCounts {
                motor: tot_motor,
                mobil: tot_mobil,
                bus: tot_bus,
                truk: tot_truk,
            };
            let rgb_render = pkt.rgb.clone();
            let name_render = node_name.clone();
            let zones_render = counter.zones.clone();
            let tracked_render = tracked;
            let mut resolved_labels: HashMap<i64, &'static str> = HashMap::new();
            let mut trail_snap: HashMap<i64, Vec<[i32; 2]>> = HashMap::new();
            for td in &tracked_render {
                resolved_labels.insert(
                    td.tracker_id,
                    counter.resolved_label_for_track(td.tracker_id, td.det.class_id),
                );
                if let Some(q) = trails.get(&td.tracker_id) {
                    trail_snap.insert(td.tracker_id, q.iter().copied().collect());
                }
            }
            let extras = RenderExtras {
                trails: trail_snap,
                show_diagnostics,
                show_zone_labels: true,
                is_night,
                scene_luma,
                glare_dropped: glare_dropped_total,
                reattributed_count: counter.reattributed_count,
                overtake_count: counter.overtake_count,
            };
            let st_render = state.clone();
            let nid_render = node_id.clone();
            let busy_flag = render_busy.clone();
            let stop_render = node_stop.clone();
            tokio::spawn(async move {
                let _guard = ResetOnDrop(busy_flag);
                let jpg_opt = tokio::task::spawn_blocking(move || {
                    render_and_encode_jpeg_with_extras(
                        &rgb_render,
                        w,
                        h,
                        &name_render,
                        &zones_render,
                        &tracked_render,
                        &resolved_labels,
                        &live_counts,
                        fps_ema,
                        occ,
                        &extras,
                    )
                })
                .await
                .ok()
                .flatten();

                if let Some(jpg) = jpg_opt
                    && !stop_render.is_cancelled()
                {
                    let mut frames = st_render.inner.latest_frames.write().await;
                    if !stop_render.is_cancelled() {
                        let next_seq = frames.get(&nid_render).map_or(1, |(s, _)| s + 1);
                        frames.insert(nid_render, (next_seq, Bytes::from(jpg)));
                    }
                    drop(frames);
                    st_render.notify_frame();
                }
            });
        }
    }

    if let Some(rec) = recorder.take() {
        rec.stop();
    }
    if let Some(st) = state.inner.nodes_state.write().await.get_mut(&node_id) {
        st.recording = false;
    }
    streamer.stop();
}

pub(crate) fn effective_gap_threshold(base_gap_thresh_sec: f64, fps_ema: f64) -> f64 {
    let base = base_gap_thresh_sec.max(0.1);
    if fps_ema > 0.5 {
        let adaptive = (2.5 / fps_ema.clamp(2.5, 25.0)).min(1.2);
        base.max(adaptive)
    } else {
        base
    }
}

pub(crate) fn should_mark_reconnecting(
    has_seen_frame: bool,
    elapsed: Duration,
    grace: Duration,
) -> bool {
    !has_seen_frame || elapsed >= grace
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_effective_gap_threshold() {
        assert!((effective_gap_threshold(0.35, 25.0) - 0.35).abs() < 1e-6);
        assert!((effective_gap_threshold(0.35, 5.0) - 0.50).abs() < 1e-6);
        assert!((effective_gap_threshold(0.35, 2.5) - 1.0).abs() < 1e-6);
        assert!((effective_gap_threshold(0.35, 0.0) - 0.35).abs() < 1e-6);
    }

    #[test]
    fn test_should_mark_reconnecting() {
        let grace = Duration::from_secs(4);
        assert!(should_mark_reconnecting(false, Duration::from_millis(100), grace));
        assert!(!should_mark_reconnecting(true, Duration::from_secs(2), grace));
        assert!(should_mark_reconnecting(true, Duration::from_secs(4), grace));
    }

    #[test]
    fn test_merge_direction_counts() {
        let mut base = HashMap::new();
        base.insert("Utara".to_string(), ClassCounts { motor: 4, mobil: 2, bus: 0, truk: 1 });
        let mut live = HashMap::new();
        live.insert("Utara".to_string(), ClassCounts { motor: 3, mobil: 1, bus: 0, truk: 0 });
        live.insert("Selatan".to_string(), ClassCounts { motor: 2, mobil: 0, bus: 0, truk: 1 });
        let merged = merge_direction_counts(&base, &live);
        assert_eq!(merged["Utara"], ClassCounts { motor: 7, mobil: 3, bus: 0, truk: 1 });
        assert_eq!(merged["Selatan"], ClassCounts { motor: 2, mobil: 0, bus: 0, truk: 1 });
    }

    #[test]
    fn test_merge_direction_counts_includes_bus() {
        let mut base = HashMap::new();
        base.insert("Utara".to_string(), ClassCounts { motor: 2, mobil: 1, bus: 3, truk: 1 });
        let mut live = HashMap::new();
        live.insert("Utara".to_string(), ClassCounts { motor: 1, mobil: 2, bus: 4, truk: 0 });
        let merged = merge_direction_counts(&base, &live);
        assert_eq!(merged["Utara"], ClassCounts { motor: 3, mobil: 3, bus: 7, truk: 1 });
    }

    #[test]
    fn test_reattribution_truk_to_bus_bucket_no_underflow() {
        let mut bucket = BucketCounts {
            motor: 5,
            mobil: 3,
            bus: 0,
            truk: 1,
            total: 9,
            by_direction: HashMap::new(),
        };
        let mut dir = ClassCounts { motor: 5, mobil: 3, bus: 0, truk: 1 };
        apply_bucket_delta(&mut bucket, &mut dir, "bus", Some("truk"));
        assert_eq!(bucket.truk, 0);
        assert_eq!(bucket.bus, 1);
        assert_eq!(bucket.total, 9);
        assert_eq!(dir.truk, 0);
        assert_eq!(dir.bus, 1);

        // Second decrement on empty truk bucket saturates cleanly at 0 (no underflow)
        apply_bucket_delta(&mut bucket, &mut dir, "bus", Some("truk/bus"));
        assert_eq!(bucket.truk, 0);
        assert_eq!(bucket.bus, 2);
        assert_eq!(dir.truk, 0);
        assert_eq!(dir.bus, 2);
        assert_eq!(bucket.total, 10);
    }

    #[test]
    fn test_resolve_points_update_zone_normalized() {
        let existing = vec![CanonicalZone {
            id: "zone_1".to_string(),
            name: "Timur".to_string(),
            direction: "up".to_string(),
            color: "#38bdf8".to_string(),
            points: vec![[0, 0], [10, 0], [10, 10]],
            polygon: vec![[0, 0], [10, 0], [10, 10]],
        }];
        let pts = serde_json::json!([[0.0, 0.5], [1.0, 0.5], [1.0, 1.0], [0.0, 1.0]]);
        let out = resolve_points_update_zone(&pts, &existing, (1280, 720)).unwrap();
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].name, "Timur");
        assert_eq!(out[0].direction, "up");
        assert_eq!(out[0].polygon, vec![[0, 360], [1280, 360], [1280, 720], [0, 720]]);
    }

    #[test]
    fn test_recorder_codec_args_nvenc_and_fallback() {
        let nv = recorder_codec_args(true);
        assert!(nv.contains(&"h264_nvenc"));
        let cpu = recorder_codec_args(false);
        assert!(cpu.contains(&"libx264"));
    }
}

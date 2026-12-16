use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Instant;

use anyhow::{Context, Result};
use clap::Parser;

use atcs_rs::config::{detect_project_root, load_nodes, load_settings, normalize_zones};
use atcs_rs::detector::{
    CAR_CLS, MOTOR_CLS, RtdetrDetector, box_ioa, box_iou, postprocess_raw, prepare_input_into,
};
use atcs_rs::renderer::render_and_encode_jpeg_with_labels;
use atcs_rs::streamer::{find_ffmpeg, find_ffprobe};
use atcs_rs::tracker::{CBIoUTracker, TrackerConfig};
use atcs_rs::zone_counter::{ZoneCounter, ZoneCounterConfig};

#[derive(Debug, Parser)]
#[command(name = "bench_clip", about = "Offline MP4 benchmark for Smart ATCS Rust pipeline")]
struct Cli {
    #[arg(long)]
    node: String,
    #[arg(long)]
    video: PathBuf,
    #[arg(long)]
    model: Option<String>,
    #[arg(long)]
    dump_dir: Option<PathBuf>,
    #[arg(long, default_value_t = 30)]
    dump_every: usize,
    #[arg(long)]
    max_frames: Option<usize>,
    #[arg(long)]
    root: Option<PathBuf>,
    #[arg(long, default_value_t = 1)]
    batch: usize,
}

fn probe_video_dims(ffprobe: Option<&Path>, video: &Path) -> (u32, u32) {
    let Some(probe) = ffprobe else {
        return (1280, 720);
    };
    let mut cmd = Command::new(probe);
    cmd.args([
        "-v",
        "error",
        "-select_streams",
        "v:0",
        "-show_entries",
        "stream=width,height",
        "-of",
        "csv=p=0:s=x",
    ]);
    cmd.arg(video);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    if let Ok(out) = cmd.output()
        && out.status.success()
    {
        let txt = String::from_utf8_lossy(&out.stdout);
        if let Some((w_s, h_s)) = txt.trim().split_once('x')
            && let (Ok(w), Ok(h)) = (w_s.parse::<u32>(), h_s.parse::<u32>())
            && w > 0
            && h > 0
        {
            return (w, h);
        }
    }
    (1280, 720)
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let project_root = detect_project_root(cli.root);
    let settings = load_settings(&project_root.join("config").join("settings.yaml"))?;
    let nodes = load_nodes(&project_root.join("config").join("nodes.yaml"))?;
    let node = nodes
        .into_iter()
        .find(|n| n.id == cli.node)
        .with_context(|| format!("Node '{}' not found in config/nodes.yaml", cli.node))?;

    let mut det_cfg = settings.detector.clone();
    if let Some(ref m) = cli.model {
        det_cfg.model = m.clone();
    }
    let mut det = RtdetrDetector::load(&project_root, det_cfg.clone())?;

    let zones = node
        .zones
        .as_ref()
        .and_then(|v| normalize_zones(Some(v), true, true).ok())
        .unwrap_or_default();

    let mut tracker = CBIoUTracker::new(TrackerConfig {
        track_activation_threshold: settings.detector.conf,
        ..Default::default()
    });

    let mut zc_cfg = ZoneCounterConfig {
        dedup_cooldown_sec: settings.counter.dedup_cooldown_sec,
        dedup_radius_px: settings.counter.dedup_radius_px,
        min_displacement_px: settings.counter.min_displacement_px,
        class_window: settings.counter.class_window,
        motor_lock_frames: settings.counter.motor_lock_frames,
        motor_flip_frames: settings.counter.motor_flip_frames,
        car_lock_frames: settings.counter.car_lock_frames,
        car_flip_frames: settings.counter.car_flip_frames,
        truck_confirm_frames: settings.counter.truck_confirm_frames,
        cabin_iou: settings.counter.cabin_iou,
        cabin_area_ratio: settings.counter.cabin_area_ratio,
        still_count_frames: settings.counter.still_count_frames,
        still_min_conf: settings.counter.still_min_conf,
        ghost_ttl_frames: settings.counter.ghost_ttl_frames,
        ghost_radius_px: settings.counter.ghost_radius_px,
        min_track_frames: settings.counter.min_track_frames,
        motion_mode: node
            .motion_mode
            .clone()
            .unwrap_or_else(|| settings.counter.motion_mode.clone()),
        motion_window_frames: settings.counter.motion_window_frames,
        stop_speed_px: settings.counter.stop_speed_px,
        stop_frames: settings.counter.stop_frames,
        resume_displacement_px: settings.counter.resume_displacement_px,
        creep_displacement_px: settings.counter.creep_displacement_px,
        resume_frames: settings.counter.resume_frames,
        move_step_px: settings.counter.move_step_px,
        stationary_lock_iou: settings.counter.stationary_lock_iou,
        stationary_lock_clear_frames: settings.counter.stationary_lock_clear_frames,
        allow_overtake_cross_zone: settings.counter.allow_overtake_cross_zone,
        overtake_max_dist_px: settings.counter.overtake_max_dist_px,
        cabin_rel_speed_px: settings.counter.cabin_rel_speed_px,
        ..Default::default()
    };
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

    if let Some(ref dir) = cli.dump_dir {
        std::fs::create_dir_all(dir)?;
    }

    let ffmpeg_bin = find_ffmpeg().context("ffmpeg not found")?;
    let (w, h) = probe_video_dims(find_ffprobe().as_deref(), &cli.video);
    let mut cmd = Command::new(ffmpeg_bin);
    cmd.args(["-v", "error", "-i"]);
    cmd.arg(&cli.video);
    cmd.args([
        "-vf",
        &format!("scale={w}:{h}"),
        "-f",
        "rawvideo",
        "-pix_fmt",
        "rgb24",
        "pipe:1",
    ]);
    cmd.stdout(Stdio::piped()).stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }

    let mut child = cmd.spawn().context("failed to spawn ffmpeg")?;
    let mut stdout = child.stdout.take().context("ffmpeg stdout missing")?;

    let frame_bytes = (w as usize) * (h as usize) * 3;
    let mut frame_buf = vec![0u8; frame_bytes];
    let node_name = node.nama.clone().unwrap_or_else(|| node.id.clone());
    let imgsz = det.imgsz();
    let input_name = det.input_name().to_string();
    let input_is_f16 = det.input_is_f16();
    let tma = node.truck_min_area;
    let sf = node.scale_far;
    let sn = node.scale_near;
    let tmhr = node.truck_min_height_ratio;
    let dump_every = cli.dump_every.max(1);

    let mut frames: usize = 0;
    let mut unconfirmed_low_dets: u64 = 0;
    let mut overlap_warnings: u64 = 0;
    let mut total_read_ms: f64 = 0.0;
    let mut total_prep_ms: f64 = 0.0;
    let mut total_ort_ms: f64 = 0.0;
    let mut total_post_ms: f64 = 0.0;
    let mut total_track_ms: f64 = 0.0;
    let mut total_count_ms: f64 = 0.0;
    let mut total_infer_ms: f64 = 0.0;
    let mut prep_buf: Vec<f32> = Vec::new();
    let mut stopped_early = false;
    let batch_sz = cli.batch.max(1);
    let t_start = Instant::now();

    if batch_sz > 1 {
        let mut batch_preps: Vec<atcs_rs::detector::PreparedInput> = Vec::with_capacity(batch_sz);
        let mut batch_pool: Vec<Vec<f32>> = (0..batch_sz).map(|_| Vec::new()).collect();
        while !cli.max_frames.is_some_and(|m| frames >= m) {
            let t_read = Instant::now();
            if let Err(e) = stdout.read_exact(&mut frame_buf) {
                if e.kind() == std::io::ErrorKind::UnexpectedEof {
                    break;
                }
                return Err(e.into());
            }
            total_read_ms += t_read.elapsed().as_secs_f64() * 1000.0;
            frames += 1;
            let buf = batch_pool.pop().unwrap_or_default();
            let t_prep = Instant::now();
            let prep = prepare_input_into(&frame_buf, w, h, imgsz, &input_name, input_is_f16, buf)?;
            total_prep_ms += t_prep.elapsed().as_secs_f64() * 1000.0;
            batch_preps.push(prep);
            if batch_preps.len() == batch_sz {
                let t_ort = Instant::now();
                let outs = det.run_batch_raw_slice(&batch_preps)?;
                total_ort_ms += t_ort.elapsed().as_secs_f64() * 1000.0;
                for p in batch_preps.drain(..) {
                    batch_pool.push(p.nchw_f32);
                }
                for (raw_f32, shape) in outs {
                    let t_post = Instant::now();
                    let dets = postprocess_raw(&det_cfg, &raw_f32, &shape, w, h, &zones, tma, sf, sn, tmhr);
                    total_post_ms += t_post.elapsed().as_secs_f64() * 1000.0;
                    let t_trk = Instant::now();
                    let tracked = tracker.update(&dets);
                    total_track_ms += t_trk.elapsed().as_secs_f64() * 1000.0;
                    let t_cnt = Instant::now();
                    let _ = counter.update(&tracked, (frames as f64) / 25.0, false);
                    total_count_ms += t_cnt.elapsed().as_secs_f64() * 1000.0;
                }
            }
        }
        if !batch_preps.is_empty() {
            let t_ort = Instant::now();
            let outs = det.run_batch_raw_slice(&batch_preps)?;
            total_ort_ms += t_ort.elapsed().as_secs_f64() * 1000.0;
            for (raw_f32, shape) in outs {
                let dets = postprocess_raw(&det_cfg, &raw_f32, &shape, w, h, &zones, tma, sf, sn, tmhr);
                let tracked = tracker.update(&dets);
                let _ = counter.update(&tracked, (frames as f64) / 25.0, false);
            }
        }
        stopped_early = cli.max_frames.is_some_and(|m| frames >= m);
        total_infer_ms = total_prep_ms + total_ort_ms + total_post_ms;
    } else {
    loop {
        if cli.max_frames.is_some_and(|m| frames >= m) {
            stopped_early = true;
            break;
        }
        let t_read = Instant::now();
        if let Err(e) = stdout.read_exact(&mut frame_buf) {
            if e.kind() == std::io::ErrorKind::UnexpectedEof {
                break;
            }
            return Err(e.into());
        }
        total_read_ms += t_read.elapsed().as_secs_f64() * 1000.0;
        frames += 1;

        let t_inf = Instant::now();
        let t_prep = Instant::now();
        let prep = prepare_input_into(&frame_buf, w, h, imgsz, &input_name, input_is_f16, prep_buf)?;
        total_prep_ms += t_prep.elapsed().as_secs_f64() * 1000.0;

        let t_ort = Instant::now();
        let (raw_f32, shape) = det.run_raw_borrowed(&prep)?;
        total_ort_ms += t_ort.elapsed().as_secs_f64() * 1000.0;
        prep_buf = prep.nchw_f32;

        let t_post = Instant::now();
        let dets = postprocess_raw(
            &det_cfg,
            &raw_f32,
            &shape,
            w,
            h,
            &zones,
            tma,
            sf,
            sn,
            tmhr,
        );
        total_post_ms += t_post.elapsed().as_secs_f64() * 1000.0;
        total_infer_ms += t_inf.elapsed().as_secs_f64() * 1000.0;

        let t_trk = Instant::now();
        let tracked = tracker.update(&dets);
        total_track_ms += t_trk.elapsed().as_secs_f64() * 1000.0;
        for td in &tracked {
            if td.tracker_id < 0 {
                unconfirmed_low_dets += 1;
            }
        }
        let confirmed: Vec<_> = tracked.iter().filter(|td| td.tracker_id >= 0).collect();
        let mut frame_overlap = false;
        for i in 0..confirmed.len() {
            if frame_overlap {
                break;
            }
            for j in (i + 1)..confirmed.len() {
                let a = confirmed[i];
                let b = confirmed[j];
                let a_motor = a.det.class_id == MOTOR_CLS || a.det.demoted_car;
                let b_motor = b.det.class_id == MOTOR_CLS || b.det.demoted_car;
                if a_motor == b_motor && box_iou(a.det.xyxy, b.det.xyxy) >= 0.35 {
                    frame_overlap = true;
                    break;
                }
                if (a_motor
                    && b.det.class_id == CAR_CLS
                    && !b.det.demoted_car
                    && box_ioa(a.det.xyxy, b.det.xyxy) >= 0.55)
                    || (b_motor
                        && a.det.class_id == CAR_CLS
                        && !a.det.demoted_car
                        && box_ioa(b.det.xyxy, a.det.xyxy) >= 0.55)
                {
                    frame_overlap = true;
                    break;
                }
            }
        }
        if frame_overlap {
            overlap_warnings += 1;
        }
        let now_sec = (frames as f64) / 25.0;
        let t_cnt = Instant::now();
        let _events = counter.update(&tracked, now_sec, false);
        total_count_ms += t_cnt.elapsed().as_secs_f64() * 1000.0;

        if let Some(ref dir) = cli.dump_dir
            && frames.is_multiple_of(dump_every)
        {
            let mut resolved_labels: HashMap<i64, &'static str> = HashMap::new();
            for td in &tracked {
                resolved_labels.insert(
                    td.tracker_id,
                    counter.resolved_label_for_track(td.tracker_id, td.det.class_id),
                );
            }
            let cc = counter.class_counts();
            let elapsed = t_start.elapsed().as_secs_f64().max(1e-6);
            if let Some(jpg) = render_and_encode_jpeg_with_labels(
                &frame_buf,
                w,
                h,
                &node_name,
                &counter.zones,
                &tracked,
                &resolved_labels,
                &cc,
                (frames as f64) / elapsed,
                counter.occupancy,
            ) {
                let out_path = dir.join(format!("frame_{frames:06}.jpg"));
                std::fs::write(out_path, jpg)?;
            }
        }
    }
    }

    // Close pipe before waiting so ffmpeg never blocks on a full stdout buffer after --max-frames.
    drop(stdout);
    if stopped_early {
        let _ = child.kill();
    }
    let _ = child.wait();
    let elapsed = t_start.elapsed().as_secs_f64().max(1e-6);
    let cc = counter.class_counts();
    let denom = frames.max(1) as f64;
    let avg_infer_ms = if frames > 0 { total_infer_ms / denom } else { 0.0 };

    let summary = serde_json::json!({
        "frames": frames,
        "fps": (frames as f64) / elapsed,
        "active_ep": det.active_ep,
        "model": det.model_path.display().to_string(),
        "motor": cc.motor,
        "mobil": cc.mobil,
        "truk": cc.truk,
        "total": counter.total,
        "by_direction": counter.counts_by_direction,
        "unconfirmed_low_dets": unconfirmed_low_dets,
        "overlap_warnings": overlap_warnings,
        "suppressed": counter.suppressed,
        "suppressed_live_overlap": counter.suppressed_live_overlap,
        "suppressed_direction": counter.suppressed_direction,
        "ghost_handovers": counter.ghost_handovers,
        "avg_infer_ms": avg_infer_ms,
        "avg_read_ms": total_read_ms / denom,
        "avg_prep_ms": total_prep_ms / denom,
        "avg_ort_ms": total_ort_ms / denom,
        "avg_post_ms": total_post_ms / denom,
        "avg_track_ms": total_track_ms / denom,
        "avg_count_ms": total_count_ms / denom,
    });
    println!("{}", serde_json::to_string_pretty(&summary)?);
    Ok(())
}

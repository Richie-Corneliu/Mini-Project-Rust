use std::collections::HashMap;
use std::fs::File;
use std::io::{BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Instant;

use anyhow::{Context, Result};
use clap::Parser;

use atcs_rs::config::{detect_project_root, load_nodes, load_settings, normalize_zones};
use atcs_rs::detector::{
    CAR_CLS, MIN_PERSPECTIVE_SPAN_PX, MOTOR_CLS, RtdetrDetector, SceneLightingState,
    SizeHeuristicParams, box_ioa, box_iou, build_night_tonemap_lut, extract_polygon_y_bounds,
    filter_night_glare, perspective_scale_for_y, postprocess_raw_with_calibration,
    prepare_input_into_with_lut,
};
use atcs_rs::renderer::{RenderExtras, render_and_encode_jpeg_with_extras};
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
    #[arg(long)]
    calibrate_dump: Option<PathBuf>,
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
        bus_min_area: node.bus_min_area,
        bus_promote_area: node.bus_min_area.map(|v| v * 1.25),
        bus_promote_max_aspect: settings.counter.bus_promote_max_aspect,
        bus_min_height_ratio: node.bus_min_height_ratio,
        bus_truck_flip_frames: settings.counter.bus_truck_flip_frames,
        cabin_iou: settings.counter.cabin_iou,
        cabin_area_ratio: settings.counter.cabin_area_ratio,
        still_count_frames: settings.counter.still_count_frames,
        still_min_conf: settings.counter.still_min_conf,
        ghost_ttl_frames: settings.counter.ghost_ttl_frames,
        ghost_radius_px: settings.counter.ghost_radius_px,
        min_track_frames: node
            .min_track_frames
            .unwrap_or(settings.counter.min_track_frames),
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
        allow_overtake_cross_zone: node
            .allow_overtake_cross_zone
            .unwrap_or(settings.counter.allow_overtake_cross_zone),
        overtake_max_dist_px: node
            .overtake_max_dist_px
            .or(settings.counter.overtake_max_dist_px),
        overtake_min_frames: settings.counter.overtake_min_frames,
        overtake_max_angle_deg: settings.counter.overtake_max_angle_deg,
        overtake_min_disp_mult: settings.counter.overtake_min_disp_mult,
        occlusion_ghost_ttl_mult: settings.counter.occlusion_ghost_ttl_mult,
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
    let cma = node.car_min_area;
    let sf = node.scale_far;
    let sn = node.scale_near;
    let tmhr = node.truck_min_height_ratio;
    let size_params = SizeHeuristicParams {
        truck_min_area: tma.unwrap_or(det_cfg.truck_min_area),
        car_min_area: cma.unwrap_or(det_cfg.car_min_area),
        truck_min_height_ratio: tmhr.unwrap_or(det_cfg.truck_min_height_ratio),
        bus_min_area: node.bus_min_area.or(det_cfg.bus_min_area),
        bus_min_height_ratio: node.bus_min_height_ratio.or(det_cfg.bus_min_height_ratio),
        bus_demote_conf: Some(det_cfg.bus_demote_conf),
        frame_height: Some(h),
        perspective_scaling: det_cfg.perspective_scaling,
        scale_far: sf.unwrap_or(det_cfg.scale_far),
        scale_near: sn.unwrap_or(det_cfg.scale_near),
    };
    let base_car_min = cma.unwrap_or(det_cfg.car_min_area);
    let (y_far, y_near) = extract_polygon_y_bounds(&zones);
    let y_mid = match (y_far, y_near) {
        (Some(f), Some(n)) => Some(0.5 * (f + n)),
        _ => None,
    };
    let persp_active = det_cfg.perspective_scaling
        && y_far.is_some()
        && y_near.is_some()
        && (y_near.unwrap() - y_far.unwrap()) >= MIN_PERSPECTIVE_SPAN_PX;
    let eff_sf = sf.unwrap_or(det_cfg.scale_far);
    let eff_sn = sn.unwrap_or(det_cfg.scale_near);
    let mut cal_writer = if let Some(ref csv_path) = cli.calibrate_dump {
        if let Some(parent) = csv_path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        let mut wtr = BufWriter::new(File::create(csv_path)?);
        writeln!(
            wtr,
            "frame,tid,raw_cls,eff_cls,conf,y2,w,h,area,demoted_car,reclassified,eff_car_area,eff_truck_area,eff_truck_h,aspect,eff_bus_area,eff_bus_h"
        )?;
        Some(wtr)
    } else {
        None
    };

    let mut lighting = SceneLightingState::new(
        &det_cfg.night_mode,
        det_cfg.night_luma_enter,
        det_cfg.night_luma_exit,
    );
    let tonemap_lut = if det_cfg.night_tone_map {
        Some(build_night_tonemap_lut())
    } else {
        None
    };
    let mut glare_dropped_total: u64 = 0;
    let mut night_frames: u64 = 0;
    let dump_every = cli.dump_every.max(1);
    let write_cal_rows = |wtr: &mut BufWriter<File>,
                          frame_idx: usize,
                          tracked: &[atcs_rs::tracker::TrackedDetection]|
     -> Result<()> {
        for td in tracked {
            if td.tracker_id < 0 {
                continue;
            }
            let d = &td.det;
            let bw = (d.xyxy[2] - d.xyxy[0]).max(0.0);
            let bh = (d.xyxy[3] - d.xyxy[1]).max(0.0);
            let area = bw * bh;
            let aspect = bw / bh.max(1e-6);
            let y2 = d.xyxy[3] as f64;
            let scale = if persp_active {
                perspective_scale_for_y(y2, y_far, y_mid, y_near, eff_sf, eff_sn, true)
            } else {
                1.0
            };
            let eff_car_area = base_car_min * scale;
            writeln!(
                wtr,
                "{frame_idx},{},{},{},{:.4},{:.2},{:.2},{:.2},{:.2},{},{},{:.2},{:.2},{:.2},{:.3},{:.2},{:.2}",
                td.tracker_id,
                d.raw_class_id,
                d.class_id,
                d.confidence,
                y2,
                bw,
                bh,
                area,
                d.demoted_car as u8,
                d.reclassified as u8,
                eff_car_area,
                d.effective_truck_min_area,
                d.effective_truck_min_height,
                aspect,
                d.effective_bus_min_area,
                d.effective_bus_min_height
            )?;
        }
        Ok(())
    };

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
        let mut batch_night: Vec<bool> = Vec::with_capacity(batch_sz);
        let mut batch_frames: Vec<Vec<u8>> = Vec::with_capacity(batch_sz);
        let flush_batch = |det: &mut RtdetrDetector,
                           tracker: &mut CBIoUTracker,
                           counter: &mut ZoneCounter,
                           cal_writer: &mut Option<BufWriter<File>>,
                           batch_preps: &mut Vec<atcs_rs::detector::PreparedInput>,
                           batch_pool: &mut Vec<Vec<f32>>,
                           batch_night: &mut Vec<bool>,
                           batch_frames: &mut Vec<Vec<u8>>,
                           total_ort_ms: &mut f64,
                           total_post_ms: &mut f64,
                           total_track_ms: &mut f64,
                           total_count_ms: &mut f64,
                           glare_dropped_total: &mut u64,
                           base_frame: usize|
         -> Result<()> {
            let t_ort = Instant::now();
            let outs = det.run_batch_raw_slice(batch_preps)?;
            *total_ort_ms += t_ort.elapsed().as_secs_f64() * 1000.0;
            for p in batch_preps.drain(..) {
                batch_pool.push(p.nchw_f32);
            }
            for (bi, (raw_f32, shape)) in outs.into_iter().enumerate() {
                let frame_idx = base_frame + bi + 1;
                let is_n = batch_night[bi];
                let t_post = Instant::now();
                let mut dets = postprocess_raw_with_calibration(
                    &det_cfg, &raw_f32, &shape, w, h, &zones, &size_params,
                );
                if is_n && det_cfg.night_glare_filter && !batch_frames[bi].is_empty() {
                    let (f, d) = filter_night_glare(dets, &batch_frames[bi], w, h, &counter.zones);
                    *glare_dropped_total += d;
                    dets = f;
                }
                *total_post_ms += t_post.elapsed().as_secs_f64() * 1000.0;
                tracker.set_night_mode(is_n, det_cfg.night_conf_boost);
                let t_trk = Instant::now();
                let tracked = tracker.update_with_dt(&dets, 1.0 / 25.0);
                *total_track_ms += t_trk.elapsed().as_secs_f64() * 1000.0;
                if let Some(wtr) = cal_writer.as_mut() {
                    write_cal_rows(wtr, frame_idx, &tracked)?;
                }
                let t_cnt = Instant::now();
                let _ = counter.update(&tracked, (frame_idx as f64) / 25.0, false);
                *total_count_ms += t_cnt.elapsed().as_secs_f64() * 1000.0;
            }
            batch_night.clear();
            batch_frames.clear();
            Ok(())
        };
        let mut batch_start_frame = 0usize;
        while !cli.max_frames.is_some_and(|m| frames >= m) {
            let t_read = Instant::now();
            if let Err(e) = stdout.read_exact(&mut frame_buf) {
                if e.kind() == std::io::ErrorKind::UnexpectedEof {
                    break;
                }
                return Err(e.into());
            }
            total_read_ms += t_read.elapsed().as_secs_f64() * 1000.0;
            if batch_preps.is_empty() {
                batch_start_frame = frames;
            }
            frames += 1;
            let is_night = lighting.update(&frame_buf, w, h);
            if is_night {
                night_frames += 1;
            }
            let buf = batch_pool.pop().unwrap_or_default();
            let t_prep = Instant::now();
            let lut_ref = if is_night { tonemap_lut.as_ref() } else { None };
            let prep = prepare_input_into_with_lut(
                &frame_buf,
                w,
                h,
                imgsz,
                &input_name,
                input_is_f16,
                lut_ref,
                buf,
            )?;
            total_prep_ms += t_prep.elapsed().as_secs_f64() * 1000.0;
            batch_preps.push(prep);
            batch_night.push(is_night);
            batch_frames.push(if is_night && det_cfg.night_glare_filter {
                frame_buf.clone()
            } else {
                Vec::new()
            });
            if batch_preps.len() == batch_sz {
                flush_batch(
                    &mut det,
                    &mut tracker,
                    &mut counter,
                    &mut cal_writer,
                    &mut batch_preps,
                    &mut batch_pool,
                    &mut batch_night,
                    &mut batch_frames,
                    &mut total_ort_ms,
                    &mut total_post_ms,
                    &mut total_track_ms,
                    &mut total_count_ms,
                    &mut glare_dropped_total,
                    batch_start_frame,
                )?;
            }
        }
        if !batch_preps.is_empty() {
            flush_batch(
                &mut det,
                &mut tracker,
                &mut counter,
                &mut cal_writer,
                &mut batch_preps,
                &mut batch_pool,
                &mut batch_night,
                &mut batch_frames,
                &mut total_ort_ms,
                &mut total_post_ms,
                &mut total_track_ms,
                &mut total_count_ms,
                &mut glare_dropped_total,
                batch_start_frame,
            )?;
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

        let is_night = lighting.update(&frame_buf, w, h);
        if is_night {
            night_frames += 1;
        }
        tracker.set_night_mode(is_night, det_cfg.night_conf_boost);

        let t_inf = Instant::now();
        let t_prep = Instant::now();
        let lut_ref = if is_night { tonemap_lut.as_ref() } else { None };
        let prep = prepare_input_into_with_lut(
            &frame_buf,
            w,
            h,
            imgsz,
            &input_name,
            input_is_f16,
            lut_ref,
            prep_buf,
        )?;
        total_prep_ms += t_prep.elapsed().as_secs_f64() * 1000.0;

        let t_ort = Instant::now();
        let (raw_f32, shape) = det.run_raw_borrowed(&prep)?;
        total_ort_ms += t_ort.elapsed().as_secs_f64() * 1000.0;
        prep_buf = prep.nchw_f32;

        let t_post = Instant::now();
        let mut dets = postprocess_raw_with_calibration(
            &det_cfg,
            &raw_f32,
            &shape,
            w,
            h,
            &zones,
            &size_params,
        );
        if is_night && det_cfg.night_glare_filter {
            let (filtered, dropped) = filter_night_glare(dets, &frame_buf, w, h, &counter.zones);
            glare_dropped_total += dropped;
            dets = filtered;
        }
        total_post_ms += t_post.elapsed().as_secs_f64() * 1000.0;
        total_infer_ms += t_inf.elapsed().as_secs_f64() * 1000.0;

        let t_trk = Instant::now();
        let tracked = tracker.update_with_dt(&dets, 1.0 / 25.0);
        total_track_ms += t_trk.elapsed().as_secs_f64() * 1000.0;
        if let Some(ref mut wtr) = cal_writer {
            write_cal_rows(wtr, frames, &tracked)?;
        }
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
            let extras = RenderExtras {
                show_diagnostics: true,
                show_zone_labels: true,
                is_night,
                scene_luma: lighting.ema_luma,
                glare_dropped: glare_dropped_total,
                reattributed_count: counter.reattributed_count,
                overtake_count: counter.overtake_count,
                ..Default::default()
            };
            if let Some(jpg) = render_and_encode_jpeg_with_extras(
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
                &extras,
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
    if let Some(mut wtr) = cal_writer {
        wtr.flush()?;
    }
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
        "bus": cc.bus,
        "truk": cc.truk,
        "total": counter.total,
        "by_direction": counter.counts_by_direction,
        "unconfirmed_low_dets": unconfirmed_low_dets,
        "overlap_warnings": overlap_warnings,
        "suppressed": counter.suppressed,
        "suppressed_live_overlap": counter.suppressed_live_overlap,
        "suppressed_direction": counter.suppressed_direction,
        "ghost_handovers": counter.ghost_handovers,
        "reattributed_count": counter.reattributed_count,
        "overtake_count": counter.overtake_count,
        "glare_dropped": glare_dropped_total,
        "night_frames": night_frames,
        "final_luma": lighting.ema_luma,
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

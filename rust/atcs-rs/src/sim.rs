use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use bytes::Bytes;
use tokio::sync::mpsc;

use crate::config::{CanonicalZone, RawNode, Settings, load_nodes, normalize_zones};
use crate::detector::{BUS_CLS, CAR_CLS, Detection, MOTOR_CLS, TRUCK_CLS};
use crate::renderer::{
    RenderExtras, draw_line_public, fill_rect_alpha, render_and_encode_jpeg_with_extras,
};
use crate::state::{AppState, StopSignal, WorkerControlEvent};
use crate::stats::{BucketCounts, ClassCounts, hour_wib, now_wib, slot_wib};
use crate::tracker::TrackedDetection;
use crate::zone_counter::ZoneEntry;

struct ActiveSimGuard(AppState);
impl ActiveSimGuard {
    fn enter(state: AppState) -> Self {
        state
            .inner
            .telemetry
            .active_workers
            .fetch_add(1, Ordering::Relaxed);
        Self(state)
    }
}
impl Drop for ActiveSimGuard {
    fn drop(&mut self) {
        self.0
            .inner
            .telemetry
            .active_workers
            .fetch_sub(1, Ordering::Relaxed);
    }
}

#[derive(Clone)]
struct SimVehicle {
    id: i64,
    class_id: i64,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    vx: f32,
    vy: f32,
    conf: f32,
    counted: bool,
    zone_name: String,
    trail: VecDeque<[i32; 2]>,
}

impl SimVehicle {
    fn label(&self) -> &'static str {
        match self.class_id {
            MOTOR_CLS => "motor",
            CAR_CLS => "mobil",
            BUS_CLS => "bus",
            TRUCK_CLS => "truk",
            _ => "mobil",
        }
    }

    fn key(&self) -> &'static str {
        match self.class_id {
            MOTOR_CLS => "motor",
            CAR_CLS => "mobil",
            BUS_CLS => "bus",
            TRUCK_CLS => "truk",
            _ => "truk",
        }
    }

    fn body_color(&self) -> [u8; 3] {
        match self.class_id {
            MOTOR_CLS => [56, 189, 248],
            CAR_CLS => [226, 232, 240],
            BUS_CLS => [249, 115, 22],
            _ => [245, 158, 11],
        }
    }

    fn xyxy(&self) -> [f32; 4] {
        [
            self.x - self.w * 0.5,
            self.y - self.h * 0.5,
            self.x + self.w * 0.5,
            self.y + self.h * 0.5,
        ]
    }
}

struct SimpleRng(u64);
impl SimpleRng {
    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
    fn next_f32(&mut self) -> f32 {
        (self.next_u64() & 0x00FF_FFFF) as f32 / 16_777_216.0
    }
    fn range_usize(&mut self, max: usize) -> usize {
        if max == 0 {
            return 0;
        }
        (self.next_u64() as usize) % max
    }
}

pub fn build_road_background(w: u32, h: u32, seed: u64) -> Vec<u8> {
    let mut rgb = vec![0u8; (w as usize) * (h as usize) * 3];
    let stride = w as usize * 3;
    let road_l = (w as f32 * 0.10) as i32;
    let road_r = (w as f32 * 0.90) as i32;
    let center = w as i32 / 2;

    for y in 0..h as i32 {
        let gy = y as f32 / h as f32;
        let base_r = (16.0 + gy * 10.0) as u8;
        let base_g = (22.0 + gy * 12.0) as u8;
        let base_b = (32.0 + gy * 14.0) as u8;
        let asphalt = (32.0 + gy * 14.0) as u8;
        let row = y as usize * stride;
        for x in 0..w as i32 {
            let idx = row + x as usize * 3;
            let on_road = x >= road_l && x <= road_r;
            let grain = (((x as u64 * 31) ^ (y as u64 * 17) ^ seed) & 7) as u8;
            if on_road {
                rgb[idx] = asphalt.saturating_add(grain / 2);
                rgb[idx + 1] = (asphalt + 3).saturating_add(grain / 2);
                rgb[idx + 2] = (asphalt + 10).saturating_add(grain / 2);
            } else {
                rgb[idx] = base_r;
                rgb[idx + 1] = base_g;
                rgb[idx + 2] = base_b;
            }
        }
    }

    // Curb shoulders
    fill_rect_alpha(&mut rgb, w, h, road_l - 8, 0, road_l, h as i32 - 1, [71, 85, 105], 0.9);
    fill_rect_alpha(&mut rgb, w, h, road_r, 0, road_r + 8, h as i32 - 1, [71, 85, 105], 0.9);

    // Double yellow median
    draw_line_public(&mut rgb, w, h, center - 4, 0, center - 4, h as i32 - 1, [234, 179, 8], 2);
    draw_line_public(&mut rgb, w, h, center + 4, 0, center + 4, h as i32 - 1, [234, 179, 8], 2);

    // Dashed white lane dividers
    let lane_offsets = [
        road_l + (center - road_l) / 2,
        center + (road_r - center) / 2,
    ];
    for lx in lane_offsets {
        let mut y = 0i32;
        while y < h as i32 {
            draw_line_public(
                &mut rgb,
                w,
                h,
                lx,
                y,
                lx,
                (y + 34).min(h as i32 - 1),
                [226, 232, 240],
                2,
            );
            y += 66;
        }
    }

    // Crosswalk zebra stripes near bottom-mid
    let cy = (h as f32 * 0.62) as i32;
    let mut cx = road_l + 24;
    while cx < road_r - 36 {
        fill_rect_alpha(&mut rgb, w, h, cx, cy, cx + 28, cy + 48, [226, 232, 240], 0.55);
        cx += 52;
    }

    rgb
}

fn draw_vehicle(rgb: &mut [u8], w: u32, h: u32, v: &SimVehicle) {
    let [fx1, fy1, fx2, fy2] = v.xyxy();
    let x1 = fx1.round() as i32;
    let y1 = fy1.round() as i32;
    let x2 = fx2.round() as i32;
    let y2 = fy2.round() as i32;
    // Shadow
    fill_rect_alpha(rgb, w, h, x1 + 4, y1 + 5, x2 + 4, y2 + 5, [5, 8, 14], 0.45);
    // Body
    fill_rect_alpha(rgb, w, h, x1, y1, x2, y2, v.body_color(), 0.92);
    // Roof/windshield accent
    let pad_x = ((x2 - x1) / 6).max(2);
    let pad_y = ((y2 - y1) / 4).max(3);
    fill_rect_alpha(
        rgb,
        w,
        h,
        x1 + pad_x,
        y1 + pad_y,
        x2 - pad_x,
        y2 - pad_y,
        [15, 23, 42],
        0.55,
    );
    // Headlights/taillights
    let light_y = if v.vy > 0.0 { y2 - 4 } else { y1 + 1 };
    let light_col = if v.vy > 0.0 { [254, 240, 138] } else { [248, 113, 113] };
    fill_rect_alpha(rgb, w, h, x1 + 3, light_y, x1 + 9, light_y + 3, light_col, 0.95);
    fill_rect_alpha(rgb, w, h, x2 - 9, light_y, x2 - 3, light_y + 3, light_col, 0.95);
}

fn zone_entries_from_canonical(zones: &[CanonicalZone]) -> Vec<ZoneEntry> {
    zones
        .iter()
        .map(|z| ZoneEntry {
            id: z.id.clone(),
            name: z.name.clone(),
            direction: z.direction.clone(),
            color: z.color.clone(),
            polygon: z.polygon.iter().map(|p| [p[0] as f64, p[1] as f64]).collect(),
            dir_vecs: Vec::new(),
            cos_thr: 0.0,
        })
        .collect()
}

fn spawn_vehicle(rng: &mut SimpleRng, id: i64, zones: &[ZoneEntry], w: u32, h: u32) -> SimVehicle {
    let roll = rng.next_f32();
    let (class_id, bw, bh) = if roll < 0.62 {
        (MOTOR_CLS, 26.0, 50.0)
    } else if roll < 0.90 {
        (CAR_CLS, 56.0, 102.0)
    } else if roll < 0.95 {
        (BUS_CLS, 72.0, 152.0)
    } else {
        (TRUCK_CLS, 76.0, 162.0)
    };

    let going_down = rng.next_f32() < 0.5;
    let lane_idx = rng.range_usize(2);
    let x = if going_down {
        match lane_idx {
            0 => w as f32 * 0.24,
            _ => w as f32 * 0.39,
        }
    } else {
        match lane_idx {
            0 => w as f32 * 0.61,
            _ => w as f32 * 0.76,
        }
    };
    let speed = if class_id == MOTOR_CLS {
        9.5 + rng.next_f32() * 4.5
    } else if class_id == CAR_CLS {
        7.0 + rng.next_f32() * 3.5
    } else {
        4.8 + rng.next_f32() * 2.0
    };
    let (y, vy) = if going_down {
        (-bh * 0.5, speed)
    } else {
        (h as f32 + bh * 0.5, -speed)
    };
    let zone_name = zones
        .get(rng.range_usize(zones.len()))
        .map(|z| z.name.clone())
        .unwrap_or_else(|| "Utama".to_string());

    SimVehicle {
        id,
        class_id,
        x,
        y,
        w: bw,
        h: bh,
        vx: 0.0,
        vy,
        conf: 0.72 + rng.next_f32() * 0.25,
        counted: false,
        zone_name,
        trail: VecDeque::with_capacity(12),
    }
}

fn seed_demo_history(
    rng: &mut SimpleRng,
    zone_names: &[String],
) -> (
    u64,
    u64,
    u64,
    u64,
    HashMap<String, ClassCounts>,
    HashMap<String, BucketCounts>,
    HashMap<String, BucketCounts>,
) {
    let mut motor = 0u64;
    let mut mobil = 0u64;
    let mut bus = 0u64;
    let mut truk = 0u64;
    let mut by_direction: HashMap<String, ClassCounts> = HashMap::new();
    let mut hourly: HashMap<String, BucketCounts> = HashMap::new();
    let mut slots: HashMap<String, BucketCounts> = HashMap::new();

    let cur_hour: u32 = hour_wib().parse().unwrap_or(10);
    let start_h = cur_hour.saturating_sub(3);
    for h in start_h..cur_hour {
        let hk = format!("{h:02}");
        for m in [0u32, 15, 30, 45] {
            let sk = format!("{h:02}:{m:02}");
            let bm = 45 + (rng.next_u64() % 55);
            let bb = 15 + (rng.next_u64() % 28);
            let bbus = 1 + (rng.next_u64() % 4);
            let bt = 2 + (rng.next_u64() % 8);
            motor += bm;
            mobil += bb;
            bus += bbus;
            truk += bt;

            let mut sb = BucketCounts {
                motor: bm,
                mobil: bb,
                bus: bbus,
                truk: bt,
                total: bm + bb + bbus + bt,
                by_direction: HashMap::new(),
            };
            if let Some(zn) = zone_names.first() {
                sb.by_direction.insert(
                    zn.clone(),
                    ClassCounts {
                        motor: bm,
                        mobil: bb,
                        bus: bbus,
                        truk: bt,
                    },
                );
                let bd = by_direction.entry(zn.clone()).or_default();
                bd.motor += bm;
                bd.mobil += bb;
                bd.bus += bbus;
                bd.truk += bt;
            }
            slots.insert(sk, sb);

            let hb = hourly.entry(hk.clone()).or_default();
            hb.motor += bm;
            hb.mobil += bb;
            hb.bus += bbus;
            hb.truk += bt;
            hb.total = hb.motor + hb.mobil + hb.bus + hb.truk;
        }
    }

    (motor, mobil, bus, truk, by_direction, hourly, slots)
}

pub fn start_simulated_workers(state: AppState, settings: Settings) {
    let nodes = load_nodes(&state.inner.nodes_path).unwrap_or_default();
    let max_b = nodes.len().max(1);
    state.inner.telemetry.max_batch.store(max_b, Ordering::Relaxed);
    let st_ep = state.clone();
    tokio::spawn(async move {
        *st_ep.inner.telemetry.ep.write().await = "SimulatedPipeline".to_string();
    });

    tracing::info!(
        "SimulatedPipeline active for {} node(s) (persistence isolated in-memory)",
        nodes.len()
    );

    let (ev_tx, mut ev_rx) = mpsc::unbounded_channel::<WorkerControlEvent>();
    let mut worker_stops: HashMap<String, Arc<StopSignal>> = HashMap::new();

    for (idx, node) in nodes.into_iter().enumerate() {
        if !node.enabled {
            tracing::info!("[{}] Skipping inactive simulated node on startup", node.id);
            continue;
        }
        let stop = Arc::new(StopSignal::new());
        worker_stops.insert(node.id.clone(), stop.clone());
        let st = state.clone();
        let cfg = settings.clone();
        tokio::spawn(async move {
            run_simulated_node(st, cfg, node, idx as u64, stop).await;
        });
    }

    let st_mgr = state;
    let cfg_mgr = settings;
    tokio::spawn(async move {
        *st_mgr.inner.worker_events_tx.write().await = Some(ev_tx);
        let mut next_idx = 100u64;
        loop {
            tokio::select! {
                Some(ev) = ev_rx.recv() => {
                    match ev {
                        WorkerControlEvent::StartOrRestart(node) => {
                            if let Some(old_stop) = worker_stops.remove(&node.id) {
                                old_stop.cancel();
                                tokio::time::sleep(Duration::from_millis(60)).await;
                            }
                            if !node.enabled {
                                continue;
                            }
                            let stop = Arc::new(StopSignal::new());
                            worker_stops.insert(node.id.clone(), stop.clone());
                            let st = st_mgr.clone();
                            let cfg = cfg_mgr.clone();
                            let seed_idx = next_idx;
                            next_idx += 1;
                            tokio::spawn(async move {
                                run_simulated_node(st, cfg, node, seed_idx, stop).await;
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
}

async fn run_simulated_node(
    state: AppState,
    settings: Settings,
    node: RawNode,
    idx: u64,
    node_stop: Arc<StopSignal>,
) {
    let _active_guard = ActiveSimGuard::enter(state.clone());
    let node_id = node.id.clone();
    let node_name = node.nama.clone().unwrap_or_else(|| node_id.clone());
    let w = 1280u32;
    let h = 720u32;
    let bg = Arc::new(build_road_background(w, h, 1001 + idx * 97));

    let mut current_zones = node
        .zones
        .as_ref()
        .and_then(|v| normalize_zones(Some(v), true, true).ok())
        .unwrap_or_default();
    let mut zone_entries = zone_entries_from_canonical(&current_zones);
    let zone_names: Vec<String> = zone_entries.iter().map(|z| z.name.clone()).collect();

    let mut rng = SimpleRng(0x9E37_79B9_7F4A_7C15 ^ (idx + 1).wrapping_mul(0xBF58_476D));
    let (init_m, init_b, init_bus, init_t, init_dir, init_h, init_s) =
        seed_demo_history(&mut rng, &zone_names);

    let start_wall = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
        - 3.0 * 3600.0;

    let mut show_diagnostics = settings.ui.show_diagnostics
        || std::env::var("ATCS_DIAGNOSTICS")
            .ok()
            .is_some_and(|v| matches!(v.trim(), "1" | "true" | "TRUE" | "yes"));
    let mut recording = false;

    {
        let mut map = state.inner.nodes_state.write().await;
        let st = map.entry(node_id.clone()).or_default();
        st.motor = init_m;
        st.mobil = init_b;
        st.bus = init_bus;
        st.truk = init_t;
        st.by_direction = init_dir;
        st.hourly_counts = init_h;
        st.slot_counts = init_s;
        st.start_time = start_wall;
        st.diagnostics = show_diagnostics;
        st.frame_size = Some((w, h));
        let hhmm = now_wib().format("%H:%M").to_string();
        if !st.session_starts.contains(&hhmm) {
            st.session_starts.push(hhmm);
        }
    }

    let mut vehicles: Vec<SimVehicle> = Vec::with_capacity(14);
    let mut next_vid = (idx as i64 + 1) * 1000;
    for _ in 0..6 {
        let mut v = spawn_vehicle(&mut rng, next_vid, &zone_entries, w, h);
        next_vid += 1;
        v.y = 80.0 + rng.next_f32() * (h as f32 - 160.0);
        vehicles.push(v);
    }

    let mut tick_idx = 0u64;
    let mut frame_rendered_once = false;
    let mut interval = tokio::time::interval(Duration::from_millis(120));

    loop {
        if node_stop.is_cancelled() {
            break;
        }
        tokio::select! {
            _ = interval.tick() => {}
            _ = state.inner.shutdown_notify.notified() => break,
            _ = node_stop.cancelled() => break,
        }
        if node_stop.is_cancelled() {
            break;
        }
        tick_idx += 1;

        for cmd in state.pop_commands(&node_id).await {
            if cmd.as_str() == Some("reset") {
                let mut map = state.inner.nodes_state.write().await;
                if let Some(st) = map.get_mut(&node_id) {
                    st.motor = 0;
                    st.mobil = 0;
                    st.bus = 0;
                    st.truk = 0;
                    st.by_direction.clear();
                    st.hourly_counts.clear();
                    st.slot_counts.clear();
                    st.peak_occupancy = 0;
                }
            } else if cmd.as_str() == Some("record") {
                recording = !recording;
            } else if cmd.as_str() == Some("diagnostics") {
                show_diagnostics = !show_diagnostics;
            } else if cmd.get("action").and_then(|v| v.as_str()) == Some("update_zone")
                && let Some(zv) = cmd.get("zones")
                && let Ok(nz) = normalize_zones(Some(zv), false, false)
            {
                current_zones = nz;
                zone_entries = zone_entries_from_canonical(&current_zones);
            }
        }

        // Smooth occupancy wave per node so dashboard exercises LANCAR / PADAT / MACET transitions
        let phase = (tick_idx as f64 * 0.045) + idx as f64 * 1.9;
        let base_occ = match idx % 4 {
            1 => 42.0 + 32.0 * phase.sin(), // swings LANCAR -> PADAT -> MACET
            2 => 26.0 + 18.0 * phase.sin(), // swings LANCAR -> PADAT
            _ => 18.0 + 16.0 * phase.sin(),
        };
        let occ = base_occ.clamp(4.0, 92.0).round() as u32;
        let target_vehicles = ((occ as usize) / 8 + 3).clamp(3, 12);

        if vehicles.len() < target_vehicles && tick_idx % 4 == 0 {
            vehicles.push(spawn_vehicle(&mut rng, next_vid, &zone_entries, w, h));
            next_vid += 1;
        }

        let count_line_y = h as f32 * 0.52;
        let mut new_events: Vec<(&'static str, String)> = Vec::new();
        for v in &mut vehicles {
            let prev_y = v.y;
            v.x += v.vx;
            v.y += v.vy;
            v.trail.push_back([v.x.round() as i32, v.y.round() as i32]);
            while v.trail.len() > 12 {
                v.trail.pop_front();
            }
            if !v.counted
                && ((prev_y < count_line_y && v.y >= count_line_y)
                    || (prev_y > count_line_y && v.y <= count_line_y))
            {
                v.counted = true;
                new_events.push((v.key(), v.zone_name.clone()));
            }
        }
        vehicles.retain(|v| v.y > -v.h && v.y < h as f32 + v.h);

        let (tot_motor, tot_mobil, tot_bus, tot_truk) = {
            let mut map = state.inner.nodes_state.write().await;
            if node_stop.is_cancelled() {
                break;
            }
            let st = map.entry(node_id.clone()).or_default();
            if !new_events.is_empty() {
                let hk = hour_wib();
                let sk = slot_wib();
                for (cls_key, zname) in new_events {
                    let hb = st.hourly_counts.entry(hk.clone()).or_default();
                    let sb = st.slot_counts.entry(sk.clone()).or_default();
                    let bd = st.by_direction.entry(zname.clone()).or_default();
                    let h_dir = hb.by_direction.entry(zname.clone()).or_default();
                    let s_dir = sb.by_direction.entry(zname).or_default();
                    match cls_key {
                        "motor" => {
                            st.motor += 1;
                            hb.motor += 1;
                            sb.motor += 1;
                            bd.motor += 1;
                            h_dir.motor += 1;
                            s_dir.motor += 1;
                        }
                        "mobil" => {
                            st.mobil += 1;
                            hb.mobil += 1;
                            sb.mobil += 1;
                            bd.mobil += 1;
                            h_dir.mobil += 1;
                            s_dir.mobil += 1;
                        }
                        "bus" => {
                            st.bus += 1;
                            hb.bus += 1;
                            sb.bus += 1;
                            bd.bus += 1;
                            h_dir.bus += 1;
                            s_dir.bus += 1;
                        }
                        _ => {
                            st.truk += 1;
                            hb.truk += 1;
                            sb.truk += 1;
                            bd.truk += 1;
                            h_dir.truk += 1;
                            s_dir.truk += 1;
                        }
                    }
                    hb.total = hb.motor + hb.mobil + hb.bus + hb.truk;
                    sb.total = sb.motor + sb.mobil + sb.bus + sb.truk;
                }
            }
            st.occupancy = occ;
            st.peak_occupancy = st.peak_occupancy.max(occ);
            st.fps = 8.3 + (idx as f64) * 0.2;
            st.last_seen = Some(Instant::now());
            st.reconnecting = false;
            st.recording = recording;
            st.diagnostics = show_diagnostics;
            st.frame_size = Some((w, h));
            (st.motor, st.mobil, st.bus, st.truk)
        };

        let tel = &state.inner.telemetry;
        tel.total_batches.fetch_add(1, Ordering::Relaxed);
        tel.total_frames_inferred.fetch_add(1, Ordering::Relaxed);
        tel.last_batch_ms_tenths.store(65 + idx * 5, Ordering::Relaxed);
        tel.avg_batch_ms_tenths.store(68, Ordering::Relaxed);

        state.observe_stream_status(&node_id, &node_name, "LIVE").await;
        state.observe_traffic_status(&node_id, &node_name, occ).await;

        if !frame_rendered_once || state.is_node_render_active(&node_id).await {
            frame_rendered_once = true;
            let mut rgb = (*bg).clone();
            let mut tracked = Vec::with_capacity(vehicles.len());
            let mut resolved_labels = HashMap::with_capacity(vehicles.len());
            let mut trails = HashMap::with_capacity(vehicles.len());
            for v in &vehicles {
                draw_vehicle(&mut rgb, w, h, v);
                let mut det = Detection::new(v.xyxy(), v.conf, v.class_id);
                det.effective_truck_min_area = 14000.0;
                if v.class_id == BUS_CLS {
                    det.effective_bus_min_area = 10500.0;
                }
                tracked.push(TrackedDetection {
                    det,
                    tracker_id: v.id,
                });
                resolved_labels.insert(v.id, v.label());
                trails.insert(v.id, v.trail.iter().copied().collect());
            }
            let counts = ClassCounts {
                motor: tot_motor,
                mobil: tot_mobil,
                bus: tot_bus,
                truk: tot_truk,
            };
            let extras = RenderExtras {
                trails,
                show_diagnostics,
                show_zone_labels: true,
                ..Default::default()
            };
            let name_r = node_name.clone();
            let zones_r = zone_entries.clone();
            let jpg_opt = tokio::task::spawn_blocking(move || {
                render_and_encode_jpeg_with_extras(
                    &rgb,
                    w,
                    h,
                    &name_r,
                    &zones_r,
                    &tracked,
                    &resolved_labels,
                    &counts,
                    8.3,
                    occ,
                    &extras,
                )
            })
            .await
            .ok()
            .flatten();

            if let Some(jpg) = jpg_opt
                && !node_stop.is_cancelled()
            {
                let mut frames = state.inner.latest_frames.write().await;
                if !node_stop.is_cancelled() {
                    let next_seq = frames.get(&node_id).map_or(1, |(s, _)| s + 1);
                    frames.insert(node_id.clone(), (next_seq, Bytes::from(jpg)));
                }
                drop(frames);
                state.notify_frame();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_sim_background_and_seed_history() {
        let bg = build_road_background(320, 180, 42);
        assert_eq!(bg.len(), 320 * 180 * 3);
        let mut rng = SimpleRng(12345);
        let zones = vec!["Utama".to_string()];
        let (m, b, bus, t, by_dir, hourly, _slots) = seed_demo_history(&mut rng, &zones);
        // Works at any hour including 00:xx
        assert_eq!(m + b + bus + t, by_dir.values().map(|c| c.total()).sum::<u64>());
        if hour_wib() != "00" {
            assert!(m + b + bus + t > 0);
            assert!(bus > 0);
            assert!(!hourly.is_empty());
        }
    }
}

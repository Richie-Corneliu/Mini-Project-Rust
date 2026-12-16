use std::collections::{HashMap, HashSet, VecDeque};

use crate::config::CanonicalZone;
use crate::detector::{
    CAR_CLS, DEFAULT_SCALE_FAR, DEFAULT_SCALE_NEAR, DEFAULT_TRUCK_MIN_HEIGHT_RATIO, MOTOR_CLS,
    extract_polygon_y_bounds, is_truck_cls, perspective_scale_for_y,
};
use crate::stats::ClassCounts;
use crate::tracker::TrackedDetection;

pub const CLASS_WINDOW: usize = 15;
pub const STABLE_FRAMES: usize = 5;
pub const STABLE_CONF: f32 = 0.35;
pub const MOTOR_LOCK_FRAMES: usize = 3;
pub const MOTOR_FLIP_FRAMES: usize = 4;
pub const CAR_LOCK_FRAMES: usize = 3;
pub const CAR_FLIP_FRAMES: usize = 6;
pub const GHOST_TTL_FRAMES: usize = 30;
pub const GHOST_RADIUS_PX: f64 = 35.0;
pub const MAX_STALE_FRAMES: usize = 300;
pub const FLOW_MAX_ANGLE_DEG: f64 = 75.0;
pub const MIN_DISPLACEMENT_PX: f64 = 12.0;
pub const MIN_TRACK_FRAMES: usize = 3;
pub const RECENT_TRACK_TTL_SEC: f64 = 4.0;
pub const RECENT_TRACK_IOU: f64 = 0.35;
pub const TRUCK_MIN_AREA: f64 = 12000.0;
pub const TRUCK_PROMOTE_MAX_ASPECT: f64 = 2.0;
pub const TRUCK_CONFIRM_FRAMES: usize = 5;
pub const TRUCK_FAST_TRACK_FRAMES: usize = 4;
pub const MAX_STATIONARY_LOCKS_PER_ZONE: usize = 256;

fn bbox_iou_f64(a: [f64; 4], b: [f64; 4]) -> f64 {
    let ix1 = a[0].max(b[0]);
    let iy1 = a[1].max(b[1]);
    let ix2 = a[2].min(b[2]);
    let iy2 = a[3].min(b[3]);
    let inter = (ix2 - ix1).max(0.0) * (iy2 - iy1).max(0.0);
    if inter <= 0.0 {
        return 0.0;
    }
    let area_a = (a[2] - a[0]).max(0.0) * (a[3] - a[1]).max(0.0);
    let area_b = (b[2] - b[0]).max(0.0) * (b[3] - b[1]).max(0.0);
    inter / (area_a + area_b - inter).max(1e-6)
}

fn point_to_segment_dist(pt: (f64, f64), a: [f64; 2], b: [f64; 2]) -> f64 {
    let vx = b[0] - a[0];
    let vy = b[1] - a[1];
    let len2 = vx * vx + vy * vy;
    if len2 <= 1e-12 {
        return (pt.0 - a[0]).hypot(pt.1 - a[1]);
    }
    let t = (((pt.0 - a[0]) * vx + (pt.1 - a[1]) * vy) / len2).clamp(0.0, 1.0);
    let px = a[0] + t * vx;
    let py = a[1] + t * vy;
    (pt.0 - px).hypot(pt.1 - py)
}

fn point_to_polygon_distance(pt: (f64, f64), poly: &[[f64; 2]]) -> f64 {
    if poly.len() < 3 {
        return f64::INFINITY;
    }
    if point_in_polygon(pt, poly) {
        return 0.0;
    }
    let mut best = f64::INFINITY;
    let n = poly.len();
    for i in 0..n {
        let d = point_to_segment_dist(pt, poly[i], poly[(i + 1) % n]);
        if d < best {
            best = d;
        }
    }
    best
}

pub fn class_label(cls: i64) -> &'static str {
    match cls {
        2 => "mobil",
        3 => "motor",
        5 | 7 => "truk/bus",
        _ => "unknown",
    }
}

fn dir_bucket_key(label: &str) -> &str {
    if label == "truk/bus" || label.starts_with("truk") {
        "truk"
    } else {
        label
    }
}

fn direction_vector(spec: &str) -> Option<(f64, f64)> {
    let key = spec.trim().to_ascii_lowercase().replace('_', "-");
    let (dx, dy): (f64, f64) = match key.as_str() {
        "down" => (0.0, 1.0),
        "up" => (0.0, -1.0),
        "left" => (-1.0, 0.0),
        "right" => (1.0, 0.0),
        "down-left" => (-1.0, 1.0),
        "down-right" => (1.0, 1.0),
        "up-left" => (-1.0, -1.0),
        "up-right" => (1.0, -1.0),
        _ => return None,
    };
    let n = dx.hypot(dy);
    Some((dx / n, dy / n))
}

fn point_on_segment(p: (f64, f64), a: [f64; 2], b: [f64; 2]) -> bool {
    let cross = (p.0 - a[0]) * (b[1] - a[1]) - (p.1 - a[1]) * (b[0] - a[0]);
    if cross.abs() > 1e-6 {
        return false;
    }
    p.0 >= a[0].min(b[0]) - 1e-6
        && p.0 <= a[0].max(b[0]) + 1e-6
        && p.1 >= a[1].min(b[1]) - 1e-6
        && p.1 <= a[1].max(b[1]) + 1e-6
}

pub fn point_in_polygon(pt: (f64, f64), poly: &[[f64; 2]]) -> bool {
    let n = poly.len();
    if n < 3 {
        return false;
    }
    let mut inside = false;
    let mut j = n - 1;
    for i in 0..n {
        if point_on_segment(pt, poly[j], poly[i]) {
            return true;
        }
        let xi = poly[i][0];
        let yi = poly[i][1];
        let xj = poly[j][0];
        let yj = poly[j][1];
        let intersect = ((yi > pt.1) != (yj > pt.1))
            && (pt.0 < (xj - xi) * (pt.1 - yi) / ((yj - yi) + 1e-12) + xi);
        if intersect {
            inside = !inside;
        }
        j = i;
    }
    inside
}

fn orient(a: (f64, f64), b: (f64, f64), c: (f64, f64)) -> i8 {
    let v = (b.0 - a.0) * (c.1 - a.1) - (b.1 - a.1) * (c.0 - a.0);
    if v > 0.0 {
        1
    } else if v < 0.0 {
        -1
    } else {
        0
    }
}

pub fn segments_cross(a: (f64, f64), b: (f64, f64), c: (f64, f64), d: (f64, f64)) -> bool {
    if a.0.max(b.0) < c.0.min(d.0)
        || c.0.max(d.0) < a.0.min(b.0)
        || a.1.max(b.1) < c.1.min(d.1)
        || c.1.max(d.1) < a.1.min(b.1)
    {
        return false;
    }
    orient(a, b, c) != orient(a, b, d) && orient(c, d, a) != orient(c, d, b)
}

pub fn crosses_polygon(poly: &[[f64; 2]], a: (f64, f64), b: (f64, f64)) -> bool {
    let n = poly.len();
    for k in 0..n {
        let p1 = (poly[k][0], poly[k][1]);
        let p2 = (poly[(k + 1) % n][0], poly[(k + 1) % n][1]);
        if segments_cross(a, b, p1, p2) {
            return true;
        }
    }
    false
}

#[derive(Debug, Clone)]
pub struct ZoneCounterConfig {
    pub dedup_cooldown_sec: f64,
    pub dedup_radius_px: f64,
    pub min_displacement_px: f64,
    pub class_window: usize,
    pub motor_lock_frames: usize,
    pub motor_flip_frames: usize,
    pub car_lock_frames: usize,
    pub car_flip_frames: usize,
    pub cabin_iou: f64,
    pub cabin_area_ratio: f64,
    pub still_count_frames: usize,
    pub still_min_conf: f32,
    pub ghost_ttl_frames: usize,
    pub ghost_radius_px: f64,
    pub max_stale_frames: usize,
    pub allowed_directions: Option<Vec<String>>,
    pub flow_max_angle_deg: f64,
    pub min_track_frames: usize,
    pub truck_min_area: f64,
    pub truck_promote_area: f64,
    pub truck_promote_max_aspect: f64,
    pub truck_confirm_frames: usize,
    pub truck_min_height_ratio: f64,
    pub scale_far: f64,
    pub scale_near: f64,
    pub motion_mode: String,
    pub motion_window_frames: usize,
    pub stop_speed_px: f64,
    pub stop_frames: usize,
    pub resume_displacement_px: f64,
    pub creep_displacement_px: f64,
    pub resume_frames: usize,
    pub move_step_px: f64,
    pub stationary_lock_iou: f64,
    pub stationary_lock_clear_frames: usize,
    pub allow_overtake_cross_zone: bool,
    pub overtake_max_dist_px: Option<f64>,
    pub cabin_rel_speed_px: f64,
}

impl Default for ZoneCounterConfig {
    fn default() -> Self {
        Self {
            dedup_cooldown_sec: 4.0,
            dedup_radius_px: 10.0,
            min_displacement_px: MIN_DISPLACEMENT_PX,
            class_window: CLASS_WINDOW,
            motor_lock_frames: MOTOR_LOCK_FRAMES,
            motor_flip_frames: MOTOR_FLIP_FRAMES,
            car_lock_frames: CAR_LOCK_FRAMES,
            car_flip_frames: CAR_FLIP_FRAMES,
            cabin_iou: 0.6,
            cabin_area_ratio: 0.55,
            still_count_frames: 30,
            still_min_conf: 0.35,
            ghost_ttl_frames: GHOST_TTL_FRAMES,
            ghost_radius_px: GHOST_RADIUS_PX,
            max_stale_frames: MAX_STALE_FRAMES,
            allowed_directions: None,
            flow_max_angle_deg: FLOW_MAX_ANGLE_DEG,
            min_track_frames: MIN_TRACK_FRAMES,
            truck_min_area: TRUCK_MIN_AREA,
            truck_promote_area: TRUCK_MIN_AREA * 1.25,
            truck_promote_max_aspect: TRUCK_PROMOTE_MAX_ASPECT,
            truck_confirm_frames: TRUCK_CONFIRM_FRAMES,
            truck_min_height_ratio: DEFAULT_TRUCK_MIN_HEIGHT_RATIO,
            scale_far: DEFAULT_SCALE_FAR,
            scale_near: DEFAULT_SCALE_NEAR,
            motion_mode: "legacy".to_string(),
            motion_window_frames: 5,
            stop_speed_px: 1.5,
            stop_frames: 10,
            resume_displacement_px: 22.0,
            creep_displacement_px: 45.0,
            resume_frames: 3,
            move_step_px: 2.0,
            stationary_lock_iou: 0.5,
            stationary_lock_clear_frames: 15,
            allow_overtake_cross_zone: true,
            overtake_max_dist_px: None,
            cabin_rel_speed_px: 3.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AcceptOutcome {
    Deferred,
    Suppressed,
    Handover,
    Accepted,
}

struct DetGeom {
    idx: usize,
    tid: i64,
    cls: i64,
    pt: (f64, f64),
    bottom_pt: (f64, f64),
    bbox: [f64; 4],
    w_box: f64,
    h_box: f64,
    conf: f32,
    prev: Option<(f64, f64)>,
    lin_scale: f64,
    reclassified: bool,
    demoted_car: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MotionState {
    Unknown,
    Moving,
    Stationary,
}

#[derive(Debug, Clone)]
struct StationaryLock {
    bbox: [f64; 4],
    group: &'static str,
    label: String,
    last_alive_frame: usize,
    last_seen_frame: usize,
}

#[derive(Debug, Clone)]
pub struct ZoneEntry {
    pub id: String,
    pub name: String,
    pub direction: String,
    pub color: String,
    pub polygon: Vec<[f64; 2]>,
    pub dir_vecs: Vec<(f64, f64)>,
    pub cos_thr: f64,
}

#[derive(Debug, Clone)]
pub struct CountEvent {
    pub zone: usize,
    pub zone_id: String,
    pub zone_name: String,
    pub zone_direction: String,
    pub track_id: i64,
    pub class_id: i64,
    pub class_name: String,
    pub confidence: f32,
    pub cx: f64,
    pub cy: f64,
    pub t: f64,
    pub reattributed_from: Option<String>,
    pub was_stationary: bool,
}

#[derive(Debug, Clone)]
struct RecentCountedTrack {
    group: &'static str,
    bbox: [f64; 4],
    vx: f64,
    vy: f64,
    frame_idx: usize,
    t: f64,
}

pub struct ZoneCounter {
    pub cfg: ZoneCounterConfig,
    pub zones: Vec<ZoneEntry>,
    pub frame_height: f64,
    zone_y_far: Option<f64>,
    zone_y_mid: Option<f64>,
    zone_y_near: Option<f64>,
    single_count_per_track: bool,

    pub total: u64,
    pub suppressed: u64,
    pub suppressed_live_overlap: u64,
    pub suppressed_cabin: u64,
    pub suppressed_direction: u64,
    pub ghost_handovers: u64,
    pub n_frames: u64,
    pub occupancy: u32,
    pub total_by_class: HashMap<String, u64>,
    pub counts_by_direction: HashMap<String, ClassCounts>,

    frame_idx: usize,
    last_now: Option<f64>,
    counted_track_zone: HashMap<i64, usize>,
    counted_id_class: Vec<HashMap<i64, String>>,
    counted: Vec<HashSet<i64>>,
    recent: Vec<VecDeque<(f64, f64, f64, &'static str)>>,
    recent_counted_tracks: Vec<HashMap<i64, RecentCountedTrack>>,
    zone_ghost: Vec<HashMap<i64, (f64, f64)>>,

    class_hist: HashMap<i64, VecDeque<(i64, f32)>>,
    first_cls: HashMap<i64, Vec<i64>>,
    car_lock_latched: HashSet<i64>,
    truck_lock_latched: HashSet<i64>,
    consec_valid_truck: HashMap<i64, usize>,
    consec_fast_truck: HashMap<i64, usize>,
    last_truck_cls: HashMap<i64, i64>,

    prev: HashMap<i64, (f64, f64)>,
    vel: HashMap<i64, (f64, f64)>,
    last_valid_dir: HashMap<i64, (f64, f64)>,
    last_box: HashMap<i64, [f64; 4]>,
    start: HashMap<i64, (f64, f64)>,
    age: HashMap<i64, usize>,
    missing: HashMap<i64, usize>,
    zone_still: HashMap<i64, HashMap<usize, usize>>,
    born_frame: HashMap<i64, usize>,
    birth_centroid: HashMap<i64, (f64, f64)>,
    birth_box: HashMap<i64, [f64; 4]>,
    last_seen_frame: HashMap<i64, usize>,
    last_centroid: HashMap<i64, (f64, f64)>,
    pos_hist: HashMap<i64, VecDeque<(f64, f64)>>,
    motion_state: HashMap<i64, MotionState>,
    stop_streak: HashMap<i64, usize>,
    stop_anchor: HashMap<i64, (f64, f64)>,
    was_stationary: HashSet<i64>,
    resume_streak: HashMap<i64, usize>,
    cabin_deferred_tids: HashSet<i64>,
    stationary_locks: Vec<HashMap<i64, StationaryLock>>,
}

impl ZoneCounter {
    pub fn new(zones: &[CanonicalZone], cfg: ZoneCounterConfig) -> Self {
        let mut s = Self {
            cfg,
            zones: Vec::new(),
            frame_height: 720.0,
            zone_y_far: None,
            zone_y_mid: None,
            zone_y_near: None,
            single_count_per_track: false,
            total: 0,
            suppressed: 0,
            suppressed_live_overlap: 0,
            suppressed_cabin: 0,
            suppressed_direction: 0,
            ghost_handovers: 0,
            n_frames: 0,
            occupancy: 0,
            total_by_class: HashMap::new(),
            counts_by_direction: HashMap::new(),
            frame_idx: 0,
            last_now: None,
            counted_track_zone: HashMap::new(),
            counted_id_class: Vec::new(),
            counted: Vec::new(),
            recent: Vec::new(),
            recent_counted_tracks: Vec::new(),
            zone_ghost: Vec::new(),
            class_hist: HashMap::new(),
            first_cls: HashMap::new(),
            car_lock_latched: HashSet::new(),
            truck_lock_latched: HashSet::new(),
            consec_valid_truck: HashMap::new(),
            consec_fast_truck: HashMap::new(),
            last_truck_cls: HashMap::new(),
            prev: HashMap::new(),
            vel: HashMap::new(),
            last_valid_dir: HashMap::new(),
            last_box: HashMap::new(),
            start: HashMap::new(),
            age: HashMap::new(),
            missing: HashMap::new(),
            zone_still: HashMap::new(),
            born_frame: HashMap::new(),
            birth_centroid: HashMap::new(),
            birth_box: HashMap::new(),
            last_seen_frame: HashMap::new(),
            last_centroid: HashMap::new(),
            pos_hist: HashMap::new(),
            motion_state: HashMap::new(),
            stop_streak: HashMap::new(),
            stop_anchor: HashMap::new(),
            was_stationary: HashSet::new(),
            resume_streak: HashMap::new(),
            cabin_deferred_tids: HashSet::new(),
            stationary_locks: Vec::new(),
        };
        s.apply_zones(zones);
        s
    }

    pub fn apply_zones(&mut self, zones: &[CanonicalZone]) {
        let cos_thr = self.cfg.flow_max_angle_deg.to_radians().cos();
        let default_vecs: Vec<(f64, f64)> = self
            .cfg
            .allowed_directions
            .as_ref()
            .map(|dirs| dirs.iter().filter_map(|d| direction_vector(d)).collect())
            .unwrap_or_default();

        self.zones = zones
            .iter()
            .map(|z| {
                let pts = if !z.polygon.is_empty() {
                    &z.polygon
                } else {
                    &z.points
                };
                let poly: Vec<[f64; 2]> = pts.iter().map(|p| [p[0] as f64, p[1] as f64]).collect();
                let dir_vecs = if z.direction != "all" {
                    direction_vector(&z.direction).into_iter().collect()
                } else {
                    default_vecs.clone()
                };
                ZoneEntry {
                    id: z.id.clone(),
                    name: z.name.clone(),
                    direction: z.direction.clone(),
                    color: z.color.clone(),
                    polygon: poly,
                    dir_vecs,
                    cos_thr,
                }
            })
            .collect();

        let (far, near) = extract_polygon_y_bounds(zones);
        self.zone_y_far = far;
        self.zone_y_near = near;
        self.zone_y_mid = match (far, near) {
            (Some(f), Some(n)) => Some(0.5 * (f + n)),
            _ => None,
        };
        self.single_count_per_track = self.zones.iter().any(|z| z.direction != "all");

        let n = self.zones.len();
        self.counted_id_class.resize_with(n, HashMap::new);
        self.counted.resize_with(n, HashSet::new);
        self.recent.resize_with(n, VecDeque::new);
        self.recent_counted_tracks.resize_with(n, HashMap::new);
        self.zone_ghost.resize_with(n, HashMap::new);
        self.stationary_locks.resize_with(n, HashMap::new);

        for z in &self.zones {
            self.counts_by_direction.entry(z.name.clone()).or_default();
        }
    }

    pub fn reset(&mut self) {
        self.total = 0;
        self.suppressed = 0;
        self.suppressed_live_overlap = 0;
        self.suppressed_cabin = 0;
        self.suppressed_direction = 0;
        self.ghost_handovers = 0;
        self.occupancy = 0;
        self.total_by_class.clear();
        self.counts_by_direction = self
            .zones
            .iter()
            .map(|z| (z.name.clone(), ClassCounts::default()))
            .collect();
        self.counted_track_zone.clear();
        self.class_hist.clear();
        self.first_cls.clear();
        self.car_lock_latched.clear();
        self.truck_lock_latched.clear();
        self.consec_valid_truck.clear();
        self.consec_fast_truck.clear();
        self.last_truck_cls.clear();
        self.prev.clear();
        self.vel.clear();
        self.last_valid_dir.clear();
        self.last_box.clear();
        self.start.clear();
        self.age.clear();
        self.missing.clear();
        self.zone_still.clear();
        self.born_frame.clear();
        self.birth_centroid.clear();
        self.birth_box.clear();
        self.last_seen_frame.clear();
        self.last_centroid.clear();
        self.pos_hist.clear();
        self.motion_state.clear();
        self.stop_streak.clear();
        self.stop_anchor.clear();
        self.was_stationary.clear();
        self.resume_streak.clear();
        self.cabin_deferred_tids.clear();
        for l in &mut self.stationary_locks {
            l.clear();
        }
        for c in &mut self.counted_id_class {
            c.clear();
        }
        for c in &mut self.counted {
            c.clear();
        }
        for r in &mut self.recent {
            r.clear();
        }
        for r in &mut self.recent_counted_tracks {
            r.clear();
        }
        for g in &mut self.zone_ghost {
            g.clear();
        }
    }

    pub fn class_counts(&self) -> ClassCounts {
        ClassCounts {
            motor: *self.total_by_class.get("motor").unwrap_or(&0),
            mobil: *self.total_by_class.get("mobil").unwrap_or(&0),
            truk: *self.total_by_class.get("truk/bus").unwrap_or(&0),
        }
    }

    pub fn resolved_label_for_track(&self, tid: i64, fallback_cls: i64) -> &'static str {
        class_label(self.resolved_class(tid, fallback_cls))
    }

    fn perspective_scale(&self, y2: f64) -> f64 {
        perspective_scale_for_y(
            y2,
            self.zone_y_far,
            self.zone_y_mid,
            self.zone_y_near,
            self.cfg.scale_far,
            self.cfg.scale_near,
            true,
        )
    }

    fn is_stop_and_go(&self) -> bool {
        self.cfg.motion_mode == "stop_and_go"
    }

    fn linear_perspective_scale(&self, y2: f64) -> f64 {
        self.perspective_scale(y2).max(0.01).sqrt()
    }

    fn pos_hist_maxlen(&self) -> usize {
        (self.cfg.motion_window_frames + 1).max(10)
    }

    fn update_track_motion(
        &mut self,
        tid: i64,
        pt: (f64, f64),
        prev: Option<(f64, f64)>,
        prev_seen: Option<usize>,
        lin_scale: f64,
    ) {
        let maxlen = self.pos_hist_maxlen();
        let (win_span, ref_pt, hist_len) = {
            let hist = self
                .pos_hist
                .entry(tid)
                .or_insert_with(|| VecDeque::with_capacity(maxlen));
            if hist.len() == maxlen {
                hist.pop_front();
            }
            hist.push_back(pt);
            let span = (hist.len().saturating_sub(1)).min(self.cfg.motion_window_frames);
            let rpt = hist[hist.len() - 1 - span];
            (span, rpt, hist.len())
        };

        let state = *self.motion_state.entry(tid).or_insert(MotionState::Unknown);
        if prev.is_none() || prev_seen.is_none() || hist_len < 2 {
            self.stop_streak.entry(tid).or_insert(0);
            self.resume_streak.entry(tid).or_insert(0);
            return;
        }
        let prev = prev.unwrap();
        let prev_seen = prev_seen.unwrap();
        let dt_f = self.frame_idx.saturating_sub(prev_seen).max(1) as f64;
        let step_dx = pt.0 - prev.0;
        let step_dy = pt.1 - prev.1;
        let step_speed = step_dx.hypot(step_dy) / dt_f;
        let win_speed = (pt.0 - ref_pt.0).hypot(pt.1 - ref_pt.1) / (win_span.max(1) as f64);

        let stop_thr = self.cfg.stop_speed_px * lin_scale;
        let resume_disp_thr = self.cfg.resume_displacement_px * lin_scale;
        let creep_disp_thr = self.cfg.creep_displacement_px * lin_scale;
        let move_step_thr = self.cfg.move_step_px * lin_scale;
        let min_disp_thr = self.cfg.min_displacement_px * lin_scale;
        let is_slow = win_speed < stop_thr && step_speed < (stop_thr * 1.5).max(move_step_thr);

        match state {
            MotionState::Unknown | MotionState::Moving => {
                if is_slow {
                    let streak = self.stop_streak.get(&tid).copied().unwrap_or(0) + 1;
                    self.stop_streak.insert(tid, streak);
                    if streak >= self.cfg.stop_frames {
                        self.motion_state.insert(tid, MotionState::Stationary);
                        self.was_stationary.insert(tid);
                        self.stop_anchor.insert(tid, pt);
                        self.resume_streak.insert(tid, 0);
                    }
                } else {
                    self.stop_streak.insert(tid, 0);
                    if state == MotionState::Unknown {
                        let (sx, sy) = self.start.get(&tid).copied().unwrap_or(pt);
                        if (pt.0 - sx).hypot(pt.1 - sy) >= min_disp_thr {
                            self.motion_state.insert(tid, MotionState::Moving);
                        }
                    }
                }
            }
            MotionState::Stationary => {
                let (ax, ay) = self.stop_anchor.get(&tid).copied().unwrap_or(pt);
                let anchor_dx = pt.0 - ax;
                let anchor_dy = pt.1 - ay;
                let anchor_dist = anchor_dx.hypot(anchor_dy);
                let aligned = (step_dx * anchor_dx + step_dy * anchor_dy) > 0.0;
                if step_speed >= move_step_thr && aligned {
                    let rs = self.resume_streak.get(&tid).copied().unwrap_or(0) + 1;
                    self.resume_streak.insert(tid, rs);
                } else {
                    self.resume_streak.insert(tid, 0);
                }
                let rs_now = self.resume_streak.get(&tid).copied().unwrap_or(0);
                if (anchor_dist >= resume_disp_thr && rs_now >= self.cfg.resume_frames)
                    || anchor_dist >= creep_disp_thr
                {
                    self.motion_state.insert(tid, MotionState::Moving);
                    self.stop_streak.insert(tid, 0);
                }
            }
        }
    }

    fn voted_class(&self, tid: i64, fallback: i64) -> i64 {
        let Some(h) = self.class_hist.get(&tid) else {
            return fallback;
        };
        if h.is_empty() {
            return fallback;
        }
        let mut votes: HashMap<i64, (usize, f64)> = HashMap::new();
        for &(cls, conf) in h {
            let ent = votes.entry(cls).or_insert((0, 0.0));
            ent.0 += 1;
            ent.1 += conf as f64;
        }
        votes
            .into_iter()
            .max_by(|(_, a), (_, b)| {
                a.0.cmp(&b.0)
                    .then_with(|| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))
            })
            .map(|(c, _)| c)
            .unwrap_or(fallback)
    }

    fn longest_non_run(hist: &VecDeque<(i64, f32)>, target: i64) -> usize {
        let mut longest = 0usize;
        let mut run = 0usize;
        for &(c, _) in hist {
            if c == target {
                run = 0;
            } else {
                run += 1;
                longest = longest.max(run);
            }
        }
        longest
    }

    fn car_locked(&self, tid: i64) -> bool {
        if self.truck_lock_latched.contains(&tid) {
            return false;
        }
        if self.car_lock_latched.contains(&tid) {
            return true;
        }
        if self
            .first_cls
            .get(&tid)
            .is_some_and(|fc| fc.iter().any(|&c| is_truck_cls(c)))
        {
            return false;
        }
        self.class_hist
            .get(&tid)
            .is_some_and(|h| h.iter().filter(|&&(c, _)| c == CAR_CLS).count() >= self.cfg.car_lock_frames)
    }

    pub fn resolved_class(&self, tid: i64, fallback: i64) -> i64 {
        let Some(h) = self.class_hist.get(&tid) else {
            return fallback;
        };
        if h.is_empty() {
            return fallback;
        }
        let vote = self.voted_class(tid, fallback);
        if vote == MOTOR_CLS {
            return vote;
        }
        let motor_seen = h.iter().filter(|&&(c, _)| c == MOTOR_CLS).count();
        if motor_seen >= self.cfg.motor_lock_frames
            && Self::longest_non_run(h, MOTOR_CLS) <= self.cfg.motor_flip_frames
        {
            return MOTOR_CLS;
        }
        if self.truck_lock_latched.contains(&tid) {
            return *self.last_truck_cls.get(&tid).unwrap_or(&7);
        }
        let opened_as_car = self
            .first_cls
            .get(&tid)
            .is_some_and(|fc| fc.first() == Some(&CAR_CLS));
        if is_truck_cls(vote)
            && (self.car_locked(tid) || (opened_as_car && !self.truck_lock_latched.contains(&tid)))
        {
            return CAR_CLS;
        }
        vote
    }

    fn is_direction_allowed(&self, dx: f64, dy: f64, zi: usize) -> bool {
        let Some(z) = self.zones.get(zi) else {
            return true;
        };
        if z.dir_vecs.is_empty() {
            return true;
        }
        let norm = dx.hypot(dy);
        if norm <= 1e-9 {
            return false;
        }
        let ux = dx / norm;
        let uy = dy / norm;
        z.dir_vecs
            .iter()
            .map(|&(vx, vy)| ux * vx + uy * vy)
            .fold(f64::NEG_INFINITY, f64::max)
            >= z.cos_thr
    }

    fn inside_truck(&self, car: [f64; 4], trucks: &[[f64; 4]]) -> bool {
        let cx = (car[0] + car[2]) * 0.5;
        let cy = (car[1] + car[3]) * 0.5;
        let ca = (car[2] - car[0]).max(0.0) * (car[3] - car[1]).max(0.0);
        for t in trucks {
            let ta = (t[2] - t[0]).max(0.0) * (t[3] - t[1]).max(0.0);
            if t[0] <= cx && cx <= t[2] && t[1] <= cy && cy <= t[3] && ca < self.cfg.cabin_area_ratio * ta {
                return true;
            }
            let ix1 = car[0].max(t[0]);
            let iy1 = car[1].max(t[1]);
            let ix2 = car[2].min(t[2]);
            let iy2 = car[3].min(t[3]);
            let inter = (ix2 - ix1).max(0.0) * (iy2 - iy1).max(0.0);
            if inter / (ca + ta - inter).max(1e-6) >= self.cfg.cabin_iou {
                return true;
            }
        }
        false
    }

    fn is_jitter_duplicate(
        &mut self,
        zi: usize,
        pt: (f64, f64),
        now: f64,
        group: &'static str,
        min_dim: f64,
        trusted: bool,
    ) -> bool {
        let events = &mut self.recent[zi];
        while let Some(&(t0, _, _, _)) = events.front() {
            if now - t0 > self.cfg.dedup_cooldown_sec {
                events.pop_front();
            } else {
                break;
            }
        }
        if !trusted {
            let eff_r = if group == "motor" {
                self.cfg.dedup_radius_px.max(18.0)
            } else {
                self.cfg.dedup_radius_px.max(0.35 * min_dim)
            };
            let r2 = eff_r * eff_r;
            return events
                .iter()
                .any(|&(_, ex, ey, _)| (ex - pt.0).powi(2) + (ey - pt.1).powi(2) <= r2);
        }
        let tight_r = 0.25 * min_dim;
        let tight_r2 = tight_r * tight_r;
        events.iter().any(|&(et, ex, ey, eg)| {
            eg == group
                && (now - et) <= 1.2
                && (ex - pt.0).powi(2) + (ey - pt.1).powi(2) <= tight_r2
        })
    }

    fn match_live_counted_overlap(
        &self,
        zi: usize,
        tid: i64,
        group: &'static str,
        bbox: [f64; 4],
        live: &HashSet<i64>,
    ) -> bool {
        let area_new = (bbox[2] - bbox[0]).max(0.0) * (bbox[3] - bbox[1]).max(0.0);
        let cx = 0.5 * (bbox[0] + bbox[2]);
        let cy = 0.5 * (bbox[1] + bbox[3]);
        for &other_tid in live {
            if other_tid == tid || !self.counted[zi].contains(&other_tid) {
                continue;
            }
            let Some(other_label) = self.counted_id_class[zi].get(&other_tid) else {
                continue;
            };
            let Some(&ob) = self.last_box.get(&other_tid) else {
                continue;
            };
            let other_group = Self::class_group_from_label(other_label);
            let ix1 = bbox[0].max(ob[0]);
            let iy1 = bbox[1].max(ob[1]);
            let ix2 = bbox[2].min(ob[2]);
            let iy2 = bbox[3].min(ob[3]);
            let inter = (ix2 - ix1).max(0.0) * (iy2 - iy1).max(0.0);
            if inter <= 0.0 {
                continue;
            }
            let area_old = (ob[2] - ob[0]).max(0.0) * (ob[3] - ob[1]).max(0.0);
            let iou = inter / (area_new + area_old - inter).max(1e-6);
            let ioa_new_in_old = inter / area_new.max(1e-6);
            let ioa_old_in_new = inter / area_old.max(1e-6);
            if group == other_group
                && (iou >= 0.35 || ioa_new_in_old >= 0.60 || ioa_old_in_new >= 0.60)
            {
                return true;
            }
            if group == "motor"
                && other_group == "non_motor"
                && ioa_new_in_old >= 0.55
                && ob[0] <= cx
                && cx <= ob[2]
                && ob[1] <= cy
                && cy <= ob[3]
            {
                return true;
            }
        }
        false
    }

    fn class_group_from_label(label: &str) -> &'static str {
        if label == "motor" {
            "motor"
        } else {
            "non_motor"
        }
    }

    fn record_counted_track(&mut self, zi: usize, tid: i64, group: &'static str, bbox: [f64; 4], now: f64) {
        let (vx, vy) = *self.vel.get(&tid).unwrap_or(&(0.0, 0.0));
        self.recent_counted_tracks[zi].insert(
            tid,
            RecentCountedTrack {
                group,
                bbox,
                vx,
                vy,
                frame_idx: self.frame_idx,
                t: now,
            },
        );
    }

    fn match_vanished_track(
        &mut self,
        zi: usize,
        tid: i64,
        group: &'static str,
        bbox: [f64; 4],
        pt: (f64, f64),
        live: &HashSet<i64>,
        now: f64,
    ) -> Option<i64> {
        self.recent_counted_tracks[zi]
            .retain(|_, ent| now - ent.t <= RECENT_TRACK_TTL_SEC);
        let born = self.born_frame.get(&tid).copied();
        let area_new = (bbox[2] - bbox[0]).max(0.0) * (bbox[3] - bbox[1]).max(0.0);
        for (&old, ent) in &self.recent_counted_tracks[zi] {
            if old == tid || live.contains(&old) || ent.group != group {
                continue;
            }
            if born.is_some_and(|b| b < ent.frame_idx) {
                continue;
            }
            let missed = self.frame_idx.saturating_sub(ent.frame_idx) as f64;
            let dx = ent.vx * missed;
            let dy = ent.vy * missed;
            let px1 = ent.bbox[0] + dx;
            let py1 = ent.bbox[1] + dy;
            let px2 = ent.bbox[2] + dx;
            let py2 = ent.bbox[3] + dy;
            if px1 <= pt.0 && pt.0 <= px2 && py1 <= pt.1 && pt.1 <= py2 {
                return Some(old);
            }
            let ix1 = bbox[0].max(px1);
            let iy1 = bbox[1].max(py1);
            let ix2 = bbox[2].min(px2);
            let iy2 = bbox[3].min(py2);
            let inter = (ix2 - ix1).max(0.0) * (iy2 - iy1).max(0.0);
            if inter > 0.0 {
                let area_old = (px2 - px1).max(0.0) * (py2 - py1).max(0.0);
                let iou = inter / (area_new + area_old - inter).max(1e-6);
                let ioa_new = inter / area_new.max(1e-6);
                let ioa_old = inter / area_old.max(1e-6);
                if iou >= RECENT_TRACK_IOU || ioa_new >= 0.55 || ioa_old >= 0.55 {
                    return Some(old);
                }
            }
        }
        None
    }

    fn match_ghost(&self, zi: usize, tid: i64, live: &HashSet<i64>) -> Option<i64> {
        let ghosts = &self.zone_ghost[zi];
        let born = *self.born_frame.get(&tid)?;
        let birth = *self.birth_centroid.get(&tid)?;
        if ghosts.is_empty() {
            return None;
        }
        let new_is_motor = self.resolved_class(tid, -1) == MOTOR_CLS;
        let new_dim = self
            .last_box
            .get(&tid)
            .map_or(0.0, |b| (b[2] - b[0]).max(b[3] - b[1]));

        let mut best: Option<i64> = None;
        let mut best_d2 = f64::INFINITY;
        for (&old, &(ox, oy)) in ghosts {
            if old == tid || live.contains(&old) {
                continue;
            }
            let old_seen = *self.last_seen_frame.get(&old).unwrap_or(&born);
            if born <= old_seen {
                continue;
            }
            let gap = born - old_seen;
            if gap < 1 || gap > self.cfg.ghost_ttl_frames {
                continue;
            }
            let old_is_motor = match self.counted_id_class[zi].get(&old) {
                Some(lbl) => lbl == "motor",
                None => self.resolved_class(old, -1) == MOTOR_CLS,
            };
            if new_is_motor != old_is_motor {
                continue;
            }
            let radius = if new_is_motor {
                self.cfg.ghost_radius_px
            } else {
                let old_dim = self
                    .last_box
                    .get(&old)
                    .map_or(0.0, |b| (b[2] - b[0]).max(b[3] - b[1]));
                self.cfg.ghost_radius_px.max(0.65 * old_dim.max(new_dim))
            };
            let (vx, vy) = *self.vel.get(&old).unwrap_or(&(0.0, 0.0));
            if let (Some(&ns), Some(&nl)) = (self.birth_centroid.get(&tid), self.last_centroid.get(&tid)) {
                let ndx = nl.0 - ns.0;
                let ndy = nl.1 - ns.1;
                if ndx.hypot(ndy) >= 8.0 && vx.hypot(vy) >= 1.0 && (ndx * vx + ndy * vy) < 0.0 {
                    continue;
                }
            }
            let px = ox + vx * (gap as f64);
            let py = oy + vy * (gap as f64);
            let d2_last = (birth.0 - ox).powi(2) + (birth.1 - oy).powi(2);
            let d2_pred = (birth.0 - px).powi(2) + (birth.1 - py).powi(2);
            let d2 = d2_last.min(d2_pred);
            if d2 <= radius * radius && d2 < best_d2 {
                best = Some(old);
                best_d2 = d2;
            }
        }
        best
    }

    fn handover(&mut self, zi: usize, old: i64, new: i64, count_as_suppressed: bool) {
        let label = self.counted_id_class[zi].remove(&old);
        self.zone_ghost[zi].remove(&old);
        self.counted[zi].insert(new);
        self.counted_track_zone.insert(new, zi);
        if let Some(ref lbl) = label {
            self.counted_id_class[zi].insert(new, lbl.clone());
            if lbl == "mobil" {
                self.car_lock_latched.insert(new);
            }
        }
        if self.car_lock_latched.contains(&old) {
            self.car_lock_latched.insert(new);
        }
        if self.truck_lock_latched.contains(&old) {
            self.truck_lock_latched.insert(new);
            self.car_lock_latched.remove(&new);
        }
        if let Some(&v) = self.consec_valid_truck.get(&old) {
            let e = self.consec_valid_truck.entry(new).or_insert(0);
            *e = (*e).max(v);
        }
        if let Some(&v) = self.consec_fast_truck.get(&old) {
            let e = self.consec_fast_truck.entry(new).or_insert(0);
            *e = (*e).max(v);
        }
        let prev_ent = self.recent_counted_tracks[zi].remove(&old);
        if let (Some(&nb), Some(now)) = (self.last_box.get(&new), self.last_now) {
            let grp = label
                .as_deref()
                .map(Self::class_group_from_label)
                .unwrap_or_else(|| prev_ent.map_or("non_motor", |p| p.group));
            self.record_counted_track(zi, new, grp, nb, now);
        }
        if let Some(&lt) = self.last_truck_cls.get(&old) {
            self.last_truck_cls.entry(new).or_insert(lt);
        }
        if let Some(oh) = self.class_hist.get(&old).cloned() {
            let own: Vec<_> = self
                .class_hist
                .get(&new)
                .map(|q| q.iter().copied().collect())
                .unwrap_or_default();
            let nh = self
                .class_hist
                .entry(new)
                .or_insert_with(|| VecDeque::with_capacity(self.cfg.class_window));
            nh.clear();
            for item in oh.into_iter().chain(own.into_iter()) {
                if nh.len() == self.cfg.class_window {
                    nh.pop_front();
                }
                nh.push_back(item);
            }
        }
        if let Some(fc) = self.first_cls.get(&old).cloned() {
            self.first_cls.insert(new, fc);
        }
        if let Some(&st) = self.start.get(&old) {
            self.start.insert(new, st);
        }
        if let Some(&ld) = self.last_valid_dir.get(&old) {
            self.last_valid_dir.entry(new).or_insert(ld);
        }
        if let Some(oh_pos) = self.pos_hist.get(&old).cloned() {
            let own_pos: Vec<_> = self
                .pos_hist
                .get(&new)
                .map(|q| q.iter().copied().collect())
                .unwrap_or_default();
            let maxlen = self.pos_hist_maxlen();
            let nh_pos = self
                .pos_hist
                .entry(new)
                .or_insert_with(|| VecDeque::with_capacity(maxlen));
            nh_pos.clear();
            for item in oh_pos.into_iter().chain(own_pos.into_iter()) {
                if nh_pos.len() == maxlen {
                    nh_pos.pop_front();
                }
                nh_pos.push_back(item);
            }
        }
        if let Some(&bb) = self.birth_box.get(&old) {
            self.birth_box.entry(new).or_insert(bb);
        }
        if self.was_stationary.contains(&old) {
            self.was_stationary.insert(new);
        }
        if self.cabin_deferred_tids.contains(&old) {
            self.cabin_deferred_tids.insert(new);
        }
        if let Some(&old_ms) = self.motion_state.get(&old) {
            let cur_ms = self.motion_state.get(&new).copied();
            if cur_ms.is_none() || cur_ms == Some(MotionState::Unknown) {
                self.motion_state.insert(new, old_ms);
                if let Some(&ss) = self.stop_streak.get(&old) {
                    self.stop_streak.insert(new, ss);
                }
                if let Some(&sa) = self.stop_anchor.get(&old) {
                    self.stop_anchor.insert(new, sa);
                }
                if let Some(&rs) = self.resume_streak.get(&old) {
                    self.resume_streak.insert(new, rs);
                }
            }
        }
        let old_age = *self.age.get(&old).unwrap_or(&0);
        *self.age.entry(new).or_insert(0) += old_age;
        if count_as_suppressed {
            self.suppressed += 1;
        } else {
            self.ghost_handovers += 1;
        }
    }

    fn reattribute(
        &mut self,
        zi: usize,
        tid: i64,
        vote: i64,
        conf: f32,
        cx: f64,
        cy: f64,
        now: f64,
    ) -> Option<CountEvent> {
        let old_label = self.counted_id_class[zi].get(&tid)?.clone();
        let new_label = class_label(vote).to_string();
        if new_label == old_label {
            return None;
        }
        if new_label == "truk/bus" && old_label == "mobil" && self.car_locked(tid) {
            return None;
        }
        if old_label == "truk/bus" && self.truck_lock_latched.contains(&tid) {
            return None;
        }
        if new_label == "mobil" {
            self.car_lock_latched.insert(tid);
        }

        if let Some(c) = self.total_by_class.get_mut(&old_label) {
            *c = c.saturating_sub(1);
        }
        *self.total_by_class.entry(new_label.clone()).or_insert(0) += 1;
        self.counted_id_class[zi].insert(tid, new_label.clone());

        let z = &self.zones[zi];
        let db = self.counts_by_direction.entry(z.name.clone()).or_default();
        match dir_bucket_key(&old_label) {
            "motor" => db.motor = db.motor.saturating_sub(1),
            "mobil" => db.mobil = db.mobil.saturating_sub(1),
            "truk" => db.truk = db.truk.saturating_sub(1),
            _ => {}
        }
        match dir_bucket_key(&new_label) {
            "motor" => db.motor += 1,
            "mobil" => db.mobil += 1,
            "truk" => db.truk += 1,
            _ => {}
        }

        Some(CountEvent {
            zone: zi,
            zone_id: z.id.clone(),
            zone_name: z.name.clone(),
            zone_direction: z.direction.clone(),
            track_id: tid,
            class_id: vote,
            class_name: new_label,
            confidence: conf,
            cx,
            cy,
            t: now,
            reattributed_from: Some(old_label),
            was_stationary: self.was_stationary.contains(&tid),
        })
    }

    fn record_stationary_lock(
        &mut self,
        zi: usize,
        tid: i64,
        bbox: [f64; 4],
        group: &'static str,
        label: &str,
    ) {
        let locks = &mut self.stationary_locks[zi];
        if !locks.contains_key(&tid) && locks.len() >= MAX_STATIONARY_LOCKS_PER_ZONE {
            if let Some(oldest) = locks
                .iter()
                .min_by_key(|(_, l)| l.last_alive_frame)
                .map(|(&k, _)| k)
            {
                locks.remove(&oldest);
            }
        }
        locks.insert(
            tid,
            StationaryLock {
                bbox,
                group,
                label: label.to_string(),
                last_alive_frame: self.frame_idx,
                last_seen_frame: self.frame_idx,
            },
        );
    }

    fn refresh_stationary_locks(&mut self, live: &HashSet<i64>, live_boxes: &HashMap<i64, [f64; 4]>) {
        if !self.is_stop_and_go() {
            return;
        }
        let det_boxes: Vec<[f64; 4]> = live_boxes.values().copied().collect();
        for locks in &mut self.stationary_locks {
            let old_tids: Vec<i64> = locks.keys().copied().collect();
            for old_tid in old_tids {
                let mut remove = false;
                if let Some(lock) = locks.get_mut(&old_tid) {
                    if live.contains(&old_tid) {
                        if let Some(&cur_box) = live_boxes.get(&old_tid) {
                            match self.motion_state.get(&old_tid).copied() {
                                Some(MotionState::Stationary) => {
                                    lock.bbox = cur_box;
                                    lock.last_alive_frame = self.frame_idx;
                                    lock.last_seen_frame = self.frame_idx;
                                }
                                Some(MotionState::Moving)
                                    if bbox_iou_f64(cur_box, lock.bbox)
                                        < self.cfg.stationary_lock_iou =>
                                {
                                    remove = true;
                                }
                                _ => {}
                            }
                        }
                    } else if det_boxes
                        .iter()
                        .any(|&b| bbox_iou_f64(b, lock.bbox) >= self.cfg.stationary_lock_iou)
                    {
                        lock.last_alive_frame = self.frame_idx;
                    } else if self.frame_idx.saturating_sub(lock.last_alive_frame)
                        > self.cfg.stationary_lock_clear_frames
                    {
                        remove = true;
                    }
                }
                if remove {
                    locks.remove(&old_tid);
                }
            }
        }
    }

    fn match_stationary_lock(
        &self,
        zi: usize,
        tid: i64,
        group: &'static str,
        pt: (f64, f64),
        live: &HashSet<i64>,
    ) -> Option<i64> {
        let locks = &self.stationary_locks[zi];
        if locks.is_empty() {
            return None;
        }
        let born = self.born_frame.get(&tid).copied()?;
        let birth_pt = self.birth_centroid.get(&tid).copied().unwrap_or(pt);
        let birth_box = self.birth_box.get(&tid).copied();
        for (&old_tid, lock) in locks {
            if old_tid == tid || live.contains(&old_tid) || lock.group != group {
                continue;
            }
            if born <= lock.last_seen_frame {
                continue;
            }
            let [bx1, by1, bx2, by2] = lock.bbox;
            let inside_lock =
                bx1 <= birth_pt.0 && birth_pt.0 <= bx2 && by1 <= birth_pt.1 && birth_pt.1 <= by2;
            let iou_match = birth_box
                .is_some_and(|bb| bbox_iou_f64(bb, lock.bbox) >= self.cfg.stationary_lock_iou);
            if inside_lock || iou_match {
                return Some(old_tid);
            }
        }
        None
    }

    fn resolve_direction_vector(
        &self,
        tid: i64,
        pt: (f64, f64),
        sx: f64,
        sy: f64,
        zi: usize,
        lin_scale: f64,
        still_escaped: bool,
    ) -> (bool, f64, f64) {
        let (mut dir_dx, mut dir_dy) = if self.is_stop_and_go() {
            if let Some(&(ax, ay)) = self.stop_anchor.get(&tid) {
                (pt.0 - ax, pt.1 - ay)
            } else {
                (pt.0 - sx, pt.1 - sy)
            }
        } else {
            (pt.0 - sx, pt.1 - sy)
        };
        let mut skip_dir_check = false;
        if !self.is_stop_and_go() && still_escaped {
            if let Some(&(ldx, ldy)) = self.last_valid_dir.get(&tid) {
                if dir_dx.hypot(dir_dy) <= 1e-9 {
                    dir_dx = ldx;
                    dir_dy = ldy;
                }
            } else if dir_dx.hypot(dir_dy) < 2.0 {
                skip_dir_check = true;
            }
        }
        if skip_dir_check || self.is_direction_allowed(dir_dx, dir_dy, zi) {
            return (true, dir_dx, dir_dy);
        }
        if self.is_stop_and_go() {
            if let Some(hist) = self.pos_hist.get(&tid) {
                if hist.len() >= 2 {
                    let wx = pt.0 - hist[0].0;
                    let wy = pt.1 - hist[0].1;
                    if wx.hypot(wy) >= self.cfg.min_displacement_px * lin_scale
                        && self.is_direction_allowed(wx, wy, zi)
                    {
                        return (true, wx, wy);
                    }
                }
            }
        }
        (false, dir_dx, dir_dy)
    }

    fn find_overtake_zone(
        &self,
        tid: i64,
        pt: (f64, f64),
        fallback_dx: f64,
        fallback_dy: f64,
        rejected_zis: &HashSet<usize>,
        lin_scale: f64,
    ) -> Option<usize> {
        let (mut dx, mut dy) = (fallback_dx, fallback_dy);
        if let Some(hist) = self.pos_hist.get(&tid) {
            if hist.len() >= 2 {
                let wx = pt.0 - hist[0].0;
                let wy = pt.1 - hist[0].1;
                if wx.hypot(wy) >= self.cfg.min_displacement_px * lin_scale {
                    dx = wx;
                    dy = wy;
                }
            }
        }
        let norm = dx.hypot(dy);
        if norm <= 1e-9 {
            return None;
        }
        let (ux, uy) = (dx / norm, dy / norm);
        let mut best_zj: Option<usize> = None;
        let mut best_score: Option<(f64, f64)> = None;
        for (zj, z) in self.zones.iter().enumerate() {
            if rejected_zis.contains(&zj) || self.counted[zj].contains(&tid) {
                continue;
            }
            if z.dir_vecs.is_empty() {
                continue;
            }
            let cos_align = z
                .dir_vecs
                .iter()
                .map(|&(vx, vy)| ux * vx + uy * vy)
                .fold(f64::NEG_INFINITY, f64::max);
            if cos_align < z.cos_thr {
                continue;
            }
            let dist_to_poly = point_to_polygon_distance(pt, &z.polygon);
            if let Some(max_d) = self.cfg.overtake_max_dist_px {
                if dist_to_poly > max_d {
                    continue;
                }
            }
            let score = (cos_align, -dist_to_poly);
            if best_score.is_none_or(|bs| {
                score.0 > bs.0 || (score.0 == bs.0 && score.1 > bs.1)
            }) {
                best_score = Some(score);
                best_zj = Some(zj);
            }
        }
        best_zj
    }

    fn handle_counted_in_zone(
        &mut self,
        zi: usize,
        tid: i64,
        cls: i64,
        conf: f32,
        pt: (f64, f64),
        bbox: [f64; 4],
        in_zone: bool,
        now_sec: f64,
        events: &mut Vec<CountEvent>,
    ) {
        if !(self.counted_id_class[zi].contains_key(&tid) && in_zone) {
            return;
        }
        self.zone_ghost[zi].insert(tid, pt);
        let rc = self.resolved_class(tid, cls);
        if let Some(re) = self.reattribute(zi, tid, rc, conf, pt.0, pt.1, now_sec) {
            events.push(re);
        }
        if let Some(lbl) = self.counted_id_class[zi].get(&tid).cloned() {
            let group = Self::class_group_from_label(&lbl);
            self.record_counted_track(zi, tid, group, bbox, now_sec);
            if self.is_stop_and_go() {
                match self.motion_state.get(&tid).copied() {
                    Some(MotionState::Stationary) => {
                        self.record_stationary_lock(zi, tid, bbox, group, &lbl);
                    }
                    Some(MotionState::Moving) => {
                        if let Some(lock) = self.stationary_locks[zi].get(&tid) {
                            if bbox_iou_f64(bbox, lock.bbox) < self.cfg.stationary_lock_iou {
                                self.stationary_locks[zi].remove(&tid);
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn try_accept_count(
        &mut self,
        zi: usize,
        g: &DetGeom,
        sx: f64,
        sy: f64,
        ghost: Option<i64>,
        live: &HashSet<i64>,
        truck_boxes: &[(usize, [f64; 4], i64)],
        dedup_r2: f64,
        now_sec: f64,
        events: &mut Vec<CountEvent>,
    ) -> AcceptOutcome {
        let tid = g.tid;
        let vote = self.resolved_class(tid, g.cls);
        let cabin_box = vote == CAR_CLS || g.demoted_car;
        if cabin_box && !truck_boxes.is_empty() && !g.reclassified {
            let other_trucks: Vec<[f64; 4]> = if self.is_stop_and_go() {
                let &(cvx, cvy) = self.vel.get(&tid).unwrap_or(&(0.0, 0.0));
                let rel_thr = self.cfg.cabin_rel_speed_px * g.lin_scale;
                truck_boxes
                    .iter()
                    .filter(|(j, _, t_tid)| {
                        if *j == g.idx {
                            return false;
                        }
                        let &(tvx, tvy) = self.vel.get(t_tid).unwrap_or(&(0.0, 0.0));
                        (cvx - tvx).hypot(cvy - tvy) < rel_thr
                    })
                    .map(|(_, tb, _)| *tb)
                    .collect()
            } else {
                truck_boxes
                    .iter()
                    .filter(|(j, _, _)| *j != g.idx)
                    .map(|(_, tb, _)| *tb)
                    .collect()
            };
            if !other_trucks.is_empty() && self.inside_truck(g.bbox, &other_trucks) {
                if self.is_stop_and_go() {
                    if !self.cabin_deferred_tids.contains(&tid) {
                        self.cabin_deferred_tids.insert(tid);
                        self.suppressed_cabin += 1;
                    }
                    return AcceptOutcome::Deferred;
                }
                self.counted[zi].insert(tid);
                self.counted_track_zone.insert(tid, zi);
                self.suppressed_cabin += 1;
                return AcceptOutcome::Suppressed;
            }
        }

        let label = class_label(vote).to_string();
        let group = Self::class_group_from_label(&label);
        let min_dim = g.w_box.min(g.h_box);
        let track_age = self.age.get(&tid).copied().unwrap_or(0);
        let trusted = if self.is_stop_and_go() {
            track_age >= STABLE_FRAMES
                && (g.conf >= STABLE_CONF
                    || (self.motion_state.get(&tid).copied() == Some(MotionState::Moving)
                        && (g.pt.0 - sx).hypot(g.pt.1 - sy)
                            >= self.cfg.resume_displacement_px * g.lin_scale))
        } else {
            track_age >= STABLE_FRAMES && g.conf >= STABLE_CONF
        };

        if self.is_jitter_duplicate(zi, g.pt, now_sec, group, min_dim, trusted) {
            if self.is_stop_and_go() && !trusted {
                return AcceptOutcome::Deferred;
            }
            self.counted[zi].insert(tid);
            self.counted_track_zone.insert(tid, zi);
            self.suppressed += 1;
            self.zone_ghost[zi].retain(|_, (ox, oy)| {
                (*ox - g.pt.0).powi(2) + (*oy - g.pt.1).powi(2) > dedup_r2
            });
            return AcceptOutcome::Suppressed;
        }

        if let Some(gh) = ghost {
            self.handover(zi, gh, tid, false);
            return AcceptOutcome::Handover;
        }

        if self.match_live_counted_overlap(zi, tid, group, g.bbox, live) {
            self.counted[zi].insert(tid);
            self.counted_track_zone.insert(tid, zi);
            self.suppressed += 1;
            self.suppressed_live_overlap += 1;
            return AcceptOutcome::Suppressed;
        }

        if let Some(dup_old) =
            self.match_vanished_track(zi, tid, group, g.bbox, g.pt, live, now_sec)
        {
            self.handover(zi, dup_old, tid, true);
            return AcceptOutcome::Handover;
        }

        self.counted[zi].insert(tid);
        self.counted_track_zone.insert(tid, zi);
        self.counted_id_class[zi].insert(tid, label.clone());
        self.recent[zi].push_back((now_sec, g.pt.0, g.pt.1, group));
        self.record_counted_track(zi, tid, group, g.bbox, now_sec);
        self.total += 1;
        *self.total_by_class.entry(label.clone()).or_insert(0) += 1;

        let z = &self.zones[zi];
        let db = self.counts_by_direction.entry(z.name.clone()).or_default();
        match dir_bucket_key(&label) {
            "motor" => db.motor += 1,
            "mobil" => db.mobil += 1,
            "truk" => db.truk += 1,
            _ => {}
        }
        events.push(CountEvent {
            zone: zi,
            zone_id: z.id.clone(),
            zone_name: z.name.clone(),
            zone_direction: z.direction.clone(),
            track_id: tid,
            class_id: vote,
            class_name: label,
            confidence: g.conf,
            cx: g.pt.0,
            cy: g.pt.1,
            t: now_sec,
            reattributed_from: None,
            was_stationary: self.was_stationary.contains(&tid),
        });
        AcceptOutcome::Accepted
    }

    fn prune_stale_tracks(&mut self) {
        let ghost_cutoff = self.frame_idx.saturating_sub(self.cfg.ghost_ttl_frames);
        for ghosts in &mut self.zone_ghost {
            ghosts.retain(|old, _| *self.last_seen_frame.get(old).unwrap_or(&0) >= ghost_cutoff);
        }
        if let Some(now) = self.last_now {
            for recent in &mut self.recent_counted_tracks {
                recent.retain(|_, ent| now - ent.t <= RECENT_TRACK_TTL_SEC);
            }
        }
        for locks in &mut self.stationary_locks {
            locks.retain(|_, lock| {
                self.frame_idx.saturating_sub(lock.last_alive_frame)
                    <= self.cfg.stationary_lock_clear_frames
            });
        }
        if !self.frame_idx.is_multiple_of(100) {
            return;
        }
        let max_keep = self.cfg.max_stale_frames.max(self.cfg.ghost_ttl_frames * 3);
        let stale_cutoff = self.frame_idx.saturating_sub(max_keep);
        let stale_tids: Vec<i64> = self
            .last_seen_frame
            .iter()
            .filter_map(|(&tid, &ls)| if ls < stale_cutoff { Some(tid) } else { None })
            .collect();
        for tid in stale_tids {
            self.class_hist.remove(&tid);
            self.prev.remove(&tid);
            self.vel.remove(&tid);
            self.last_valid_dir.remove(&tid);
            self.last_box.remove(&tid);
            self.start.remove(&tid);
            self.first_cls.remove(&tid);
            self.car_lock_latched.remove(&tid);
            self.truck_lock_latched.remove(&tid);
            self.consec_valid_truck.remove(&tid);
            self.consec_fast_truck.remove(&tid);
            self.last_truck_cls.remove(&tid);
            self.zone_still.remove(&tid);
            self.age.remove(&tid);
            self.missing.remove(&tid);
            self.born_frame.remove(&tid);
            self.birth_centroid.remove(&tid);
            self.birth_box.remove(&tid);
            self.last_seen_frame.remove(&tid);
            self.last_centroid.remove(&tid);
            self.counted_track_zone.remove(&tid);
            self.pos_hist.remove(&tid);
            self.motion_state.remove(&tid);
            self.stop_streak.remove(&tid);
            self.stop_anchor.remove(&tid);
            self.was_stationary.remove(&tid);
            self.resume_streak.remove(&tid);
            self.cabin_deferred_tids.remove(&tid);
            for zi in 0..self.zones.len() {
                self.counted[zi].remove(&tid);
                self.counted_id_class[zi].remove(&tid);
                self.zone_ghost[zi].remove(&tid);
                self.recent_counted_tracks[zi].remove(&tid);
                self.stationary_locks[zi].remove(&tid);
            }
        }
    }

    pub fn update(
        &mut self,
        tracked: &[TrackedDetection],
        now_sec: f64,
        freeze: bool,
    ) -> Vec<CountEvent> {
        self.last_now = Some(now_sec);
        self.n_frames += 1;
        self.frame_idx += 1;
        let mut events = Vec::new();

        if tracked.is_empty() {
            self.occupancy = 0;
            self.refresh_stationary_locks(&HashSet::new(), &HashMap::new());
            self.prune_stale_tracks();
            return events;
        }

        let live: HashSet<i64> = tracked.iter().map(|t| t.tracker_id).collect();
        let truck_boxes: Vec<(usize, [f64; 4], i64)> = tracked
            .iter()
            .enumerate()
            .filter(|(_, t)| is_truck_cls(t.det.class_id))
            .map(|(j, t)| {
                let b = t.det.xyxy;
                (j, [b[0] as f64, b[1] as f64, b[2] as f64, b[3] as f64], t.tracker_id)
            })
            .collect();

        let min_disp2 = self.cfg.min_displacement_px * self.cfg.min_displacement_px;
        let dedup_r2 = self.cfg.dedup_radius_px * self.cfg.dedup_radius_px;
        let mut occ_set: HashSet<i64> = HashSet::new();
        let mut live_boxes: HashMap<i64, [f64; 4]> = HashMap::with_capacity(tracked.len());
        let mut det_geom: Vec<DetGeom> = Vec::with_capacity(tracked.len());

        // Pass 1: track kinematics, motion state, class locks, and zone occupancy.
        for (i, td) in tracked.iter().enumerate() {
            let tid = td.tracker_id;
            let cls = td.det.class_id;
            let b = td.det.xyxy;
            let bbox = [b[0] as f64, b[1] as f64, b[2] as f64, b[3] as f64];
            live_boxes.insert(tid, bbox);
            let w_box = (bbox[2] - bbox[0]).max(0.0);
            let h_box = (bbox[3] - bbox[1]).max(0.0);
            let area = w_box * h_box;
            let aspect = w_box / h_box.max(1e-6);
            let pt = ((bbox[0] + bbox[2]) * 0.5, (bbox[1] + bbox[3]) * 0.5);
            let bottom_pt = (pt.0, bbox[3]);
            let conf = td.det.confidence;

            let prev = self.prev.get(&tid).copied();
            let prev_seen = self.last_seen_frame.get(&tid).copied();
            self.prev.insert(tid, pt);
            self.last_box.insert(tid, bbox);
            if let (Some(p), Some(ps)) = (prev, prev_seen) {
                let dt_f = self.frame_idx.saturating_sub(ps).max(1) as f64;
                let sdx = pt.0 - p.0;
                let sdy = pt.1 - p.1;
                self.vel.insert(tid, (sdx / dt_f, sdy / dt_f));
                if sdx.hypot(sdy) >= 2.0 {
                    self.last_valid_dir.insert(tid, (sdx, sdy));
                }
            } else {
                self.vel.entry(tid).or_insert((0.0, 0.0));
            }

            self.start.entry(tid).or_insert(pt);
            if !self.born_frame.contains_key(&tid) {
                self.born_frame.insert(tid, self.frame_idx);
                self.birth_centroid.insert(tid, pt);
                self.birth_box.insert(tid, bbox);
            }
            self.last_seen_frame.insert(tid, self.frame_idx);
            self.last_centroid.insert(tid, pt);
            *self.age.entry(tid).or_insert(0) += 1;

            let lin_scale = self.linear_perspective_scale(bottom_pt.1);
            self.update_track_motion(tid, pt, prev, prev_seen, lin_scale);

            let fc = self.first_cls.entry(tid).or_default();
            if fc.len() < 2 {
                fc.push(cls);
            }
            let fc_first_is_car = fc.first() == Some(&CAR_CLS);
            let fc_has_truck = fc.iter().any(|&c| is_truck_cls(c));

            self.missing.remove(&tid);
            {
                let h = self
                    .class_hist
                    .entry(tid)
                    .or_insert_with(|| VecDeque::with_capacity(self.cfg.class_window));
                if h.len() == self.cfg.class_window {
                    h.pop_front();
                }
                h.push_back((cls, conf));
            }

            let eff_area = if td.det.effective_truck_min_area > 0.0 {
                td.det.effective_truck_min_area as f64
            } else {
                self.cfg.truck_min_area * self.perspective_scale(bottom_pt.1)
            };
            let eff_h = if td.det.effective_truck_min_height > 0.0 {
                td.det.effective_truck_min_height as f64
            } else if self.cfg.truck_min_height_ratio > 0.0 {
                (self.frame_height * self.cfg.truck_min_height_ratio)
                    * self.perspective_scale(bottom_pt.1)
            } else {
                0.0
            };

            if is_truck_cls(cls) {
                self.last_truck_cls.insert(tid, cls);
                let aspect_ok = aspect <= self.cfg.truck_promote_max_aspect;
                let height_ok = eff_h <= 0.0 || h_box >= eff_h;
                let is_large = area >= self.cfg.truck_promote_area && height_ok;
                let is_valid_truck = aspect_ok && (td.det.perspective_truck || is_large);
                let is_fast_truck = aspect_ok
                    && eff_area > 0.0
                    && area >= 1.5 * eff_area
                    && (eff_h <= 0.0 || h_box >= 1.2 * eff_h);

                let cvt = if is_valid_truck {
                    self.consec_valid_truck.get(&tid).copied().unwrap_or(0) + 1
                } else {
                    0
                };
                self.consec_valid_truck.insert(tid, cvt);
                let cft = if is_fast_truck {
                    self.consec_fast_truck.get(&tid).copied().unwrap_or(0) + 1
                } else {
                    0
                };
                self.consec_fast_truck.insert(tid, cft);
                if cvt >= self.cfg.truck_confirm_frames || cft >= TRUCK_FAST_TRACK_FRAMES {
                    if !self.car_lock_latched.contains(&tid) || conf >= 0.55 {
                        self.car_lock_latched.remove(&tid);
                        self.truck_lock_latched.insert(tid);
                    }
                }
            } else {
                self.consec_valid_truck.insert(tid, 0);
                self.consec_fast_truck.insert(tid, 0);
            }

            let track_age = self.age.get(&tid).copied().unwrap_or(0);
            let car_count = self
                .class_hist
                .get(&tid)
                .map_or(0, |h| h.iter().filter(|&&(c, _)| c == CAR_CLS).count());
            if !self.truck_lock_latched.contains(&tid)
                && ((fc_first_is_car && track_age >= 2)
                    || (!fc_has_truck && car_count >= self.cfg.car_lock_frames))
            {
                self.car_lock_latched.insert(tid);
            }

            for z in &self.zones {
                if point_in_polygon(pt, &z.polygon) || point_in_polygon(bottom_pt, &z.polygon) {
                    occ_set.insert(tid);
                    break;
                }
            }

            det_geom.push(DetGeom {
                idx: i,
                tid,
                cls,
                pt,
                bottom_pt,
                bbox,
                w_box,
                h_box,
                conf,
                prev,
                lin_scale,
                reclassified: td.det.reclassified,
                demoted_car: td.det.demoted_car,
            });
        }

        self.refresh_stationary_locks(&live, &live_boxes);

        // Pass 2: counting, stationary lock handovers, stop-and-go gates, and cross-zone overtakes.
        for g in &det_geom {
            let tid = g.tid;
            let track_age = self.age.get(&tid).copied().unwrap_or(0);
            if freeze || tid < 0 || track_age < self.cfg.min_track_frames {
                continue;
            }

            let claimed_zi = if self.single_count_per_track {
                self.counted_track_zone.get(&tid).copied()
            } else {
                None
            };
            if let Some(zi) = claimed_zi {
                if zi < self.zones.len() {
                    let in_zone = point_in_polygon(g.pt, &self.zones[zi].polygon)
                        || point_in_polygon(g.bottom_pt, &self.zones[zi].polygon);
                    self.handle_counted_in_zone(
                        zi, tid, g.cls, g.conf, g.pt, g.bbox, in_zone, now_sec, &mut events,
                    );
                }
                continue;
            }

            let mut dir_rejected = false;
            let mut matched = false;
            let mut rejected_zis: HashSet<usize> = HashSet::new();
            let mut overtake_vec: Option<(f64, f64)> = None;
            let n_zones = self.zones.len();

            for zi in 0..n_zones {
                let in_zone = point_in_polygon(g.pt, &self.zones[zi].polygon)
                    || point_in_polygon(g.bottom_pt, &self.zones[zi].polygon);
                if self.counted[zi].contains(&tid) {
                    self.handle_counted_in_zone(
                        zi, tid, g.cls, g.conf, g.pt, g.bbox, in_zone, now_sec, &mut events,
                    );
                    if self.single_count_per_track {
                        matched = true;
                        break;
                    }
                    continue;
                }

                let crossed = g
                    .prev
                    .is_some_and(|p| crosses_polygon(&self.zones[zi].polygon, p, g.pt));
                if !in_zone && !crossed {
                    continue;
                }

                if self.is_stop_and_go() {
                    let rc_pre = self.resolved_class(tid, g.cls);
                    let grp_pre = Self::class_group_from_label(class_label(rc_pre));
                    if let Some(lock_old) =
                        self.match_stationary_lock(zi, tid, grp_pre, g.pt, &live)
                    {
                        if let Some(lock) = self.stationary_locks[zi].remove(&lock_old) {
                            self.handover(zi, lock_old, tid, true);
                            if lock.label == class_label(CAR_CLS) {
                                self.car_lock_latched.insert(tid);
                            }
                            self.counted_id_class[zi].insert(tid, lock.label);
                            if self.single_count_per_track {
                                matched = true;
                                break;
                            }
                            continue;
                        }
                    }
                }

                let ghost = self.match_ghost(zi, tid, &live);
                let (sx, sy) = ghost
                    .and_then(|gh| self.start.get(&gh).copied())
                    .or_else(|| self.start.get(&tid).copied())
                    .unwrap_or(g.pt);

                let mut still_escaped = false;
                if self.is_stop_and_go() {
                    if self.motion_state.get(&tid).copied() != Some(MotionState::Moving) {
                        continue;
                    }
                } else if (g.pt.0 - sx).powi(2) + (g.pt.1 - sy).powi(2) < min_disp2 {
                    let still = self.zone_still.entry(tid).or_default();
                    let cnt = still.entry(zi).or_insert(0);
                    *cnt += 1;
                    if *cnt >= self.cfg.still_count_frames && g.conf >= self.cfg.still_min_conf {
                        still.remove(&zi);
                        still_escaped = true;
                    } else {
                        continue;
                    }
                }

                let (dir_ok, dir_dx, dir_dy) = self.resolve_direction_vector(
                    tid,
                    g.pt,
                    sx,
                    sy,
                    zi,
                    g.lin_scale,
                    still_escaped,
                );
                if !dir_ok {
                    dir_rejected = true;
                    rejected_zis.insert(zi);
                    overtake_vec = Some((dir_dx, dir_dy));
                    continue;
                }

                let outcome = self.try_accept_count(
                    zi,
                    g,
                    sx,
                    sy,
                    ghost,
                    &live,
                    &truck_boxes,
                    dedup_r2,
                    now_sec,
                    &mut events,
                );
                if outcome == AcceptOutcome::Deferred {
                    continue;
                }
                if self.single_count_per_track {
                    matched = true;
                    break;
                }
            }

            if self.is_stop_and_go()
                && self.cfg.allow_overtake_cross_zone
                && dir_rejected
                && !matched
                && !self.counted_track_zone.contains_key(&tid)
            {
                if let Some((odx, ody)) = overtake_vec {
                    if let Some(best_zj) = self.find_overtake_zone(
                        tid,
                        g.pt,
                        odx,
                        ody,
                        &rejected_zis,
                        g.lin_scale,
                    ) {
                        let ghost_ov = self.match_ghost(best_zj, tid, &live);
                        let (sx_ov, sy_ov) = ghost_ov
                            .and_then(|gh| self.start.get(&gh).copied())
                            .or_else(|| self.start.get(&tid).copied())
                            .unwrap_or(g.pt);
                        self.try_accept_count(
                            best_zj,
                            g,
                            sx_ov,
                            sy_ov,
                            ghost_ov,
                            &live,
                            &truck_boxes,
                            dedup_r2,
                            now_sec,
                            &mut events,
                        );
                        matched = true;
                    }
                }
            }

            if dir_rejected && !matched {
                self.suppressed_direction += 1;
            }
        }

        self.occupancy = occ_set.len() as u32;

        let missing_tids: Vec<i64> = self
            .class_hist
            .keys()
            .filter(|t| !live.contains(t))
            .copied()
            .collect();
        for tid in missing_tids {
            let m = self.missing.entry(tid).or_insert(0);
            *m += 1;
            if *m >= self.cfg.class_window {
                self.class_hist.remove(&tid);
                self.missing.remove(&tid);
            }
        }
        self.prune_stale_tracks();
        events
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detector::Detection;

    fn make_zone(id: &str, name: &str, dir: &str, pts: Vec<[i32; 2]>) -> CanonicalZone {
        CanonicalZone {
            id: id.to_string(),
            name: name.to_string(),
            direction: dir.to_string(),
            color: "#22c55e".to_string(),
            points: pts.clone(),
            polygon: pts,
        }
    }

    fn td(tid: i64, xyxy: [f32; 4], cls: i64, conf: f32) -> TrackedDetection {
        TrackedDetection {
            det: Detection::new(xyxy, conf, cls),
            tracker_id: tid,
        }
    }

    #[test]
    fn test_polygon_and_jump_crossing() {
        let poly = [[100.0, 100.0], [200.0, 100.0], [200.0, 120.0], [100.0, 120.0]];
        assert!(point_in_polygon((150.0, 110.0), &poly));
        assert!(!point_in_polygon((150.0, 90.0), &poly));
        assert!(crosses_polygon(&poly, (150.0, 80.0), (150.0, 140.0)));
    }

    #[test]
    fn test_zone_counter_displacement_and_directional_count() {
        let zones = vec![
            make_zone("z1", "Utara", "up", vec![[0, 100], [300, 100], [300, 300], [0, 300]]),
            make_zone("z2", "Selatan", "down", vec![[0, 100], [300, 100], [300, 300], [0, 300]]),
        ];
        let mut zc = ZoneCounter::new(&zones, ZoneCounterConfig::default());

        // Track 1 moves downward (y=110 -> y=160)
        let ev1 = zc.update(&[td(1, [100.0, 90.0, 140.0, 130.0], CAR_CLS, 0.9)], 1.0, false);
        assert!(ev1.is_empty()); // min_track_frames = 3
        let ev2 = zc.update(&[td(1, [100.0, 115.0, 140.0, 155.0], CAR_CLS, 0.9)], 1.05, false);
        assert!(ev2.is_empty());
        let ev3 = zc.update(&[td(1, [100.0, 140.0, 140.0, 180.0], CAR_CLS, 0.9)], 1.1, false);
        assert_eq!(ev3.len(), 1);
        assert_eq!(ev3[0].zone_name, "Selatan");
        assert_eq!(ev3[0].class_name, "mobil");
        assert_eq!(zc.total, 1);
        assert_eq!(zc.counts_by_direction["Selatan"].mobil, 1);
        assert_eq!(zc.counts_by_direction["Utara"].mobil, 0);
    }

    #[test]
    fn test_cabin_suppression_and_motor_inertia() {
        let zones = vec![make_zone("z1", "Utama", "all", vec![[0, 0], [500, 0], [500, 500], [0, 500]])];
        let mut zc = ZoneCounter::new(&zones, ZoneCounterConfig::default());

        // Frame 1..3: motor moving
        for f in 0..3 {
            let y = 100.0 + (f as f32) * 20.0;
            zc.update(&[td(10, [100.0, y, 130.0, y + 30.0], MOTOR_CLS, 0.9)], f as f64 * 0.1, false);
        }
        assert_eq!(zc.total, 1);
        assert_eq!(zc.class_counts().motor, 1);

        // Flicker to car for 2 frames (< motor_flip_frames=4) -> stays motor
        for f in 3..5 {
            let y = 100.0 + (f as f32) * 20.0;
            let ev = zc.update(&[td(10, [100.0, y, 130.0, y + 30.0], CAR_CLS, 0.8)], f as f64 * 0.1, false);
            assert!(ev.is_empty());
        }
        assert_eq!(zc.class_counts().motor, 1);
        assert_eq!(zc.class_counts().mobil, 0);

        // Truck + small cabin car inside truck -> cabin suppressed (needs 3 frames for MIN_TRACK_FRAMES=3)
        for f in 0..3 {
            let dy = (f as f32) * 15.0;
            zc.update(
                &[
                    td(20, [200.0, 100.0 + dy, 380.0, 280.0 + dy], 7, 0.9),
                    td(21, [220.0, 180.0 + dy, 270.0, 230.0 + dy], CAR_CLS, 0.8),
                ],
                1.0 + f as f64 * 0.1,
                false,
            );
        }
        assert_eq!(zc.suppressed_cabin, 1);
    }

    #[test]
    fn test_macet_stopped_on_birth_and_wrong_way_stationary_rejection() {
        let zones = vec![make_zone(
            "z1",
            "Selatan",
            "down",
            vec![[0, 0], [500, 0], [500, 500], [0, 500]],
        )];
        let mut cfg = ZoneCounterConfig::default();
        cfg.still_count_frames = 4;
        cfg.still_min_conf = 0.35;
        let mut zc = ZoneCounter::new(&zones, cfg);

        // Track 1: born stationary inside directional zone (macet) -> counted after still_count_frames
        for f in 0..6 {
            zc.update(&[td(1, [100.0, 100.0, 160.0, 160.0], CAR_CLS, 0.80)], f as f64 * 0.1, false);
        }
        assert_eq!(zc.total, 1);
        assert_eq!(zc.class_counts().mobil, 1);

        // Track 2: starts at y=200..260, moves 3px UP (wrong-way) and stalls -> rejected
        zc.update(&[td(2, [200.0, 200.0, 260.0, 260.0], CAR_CLS, 0.80)], 1.0, false);
        for f in 1..7 {
            zc.update(
                &[td(2, [200.0, 197.0, 260.0, 257.0], CAR_CLS, 0.80)],
                1.0 + f as f64 * 0.1,
                false,
            );
        }
        assert_eq!(zc.total, 1);
        assert!(zc.suppressed_direction >= 1);
    }

    #[test]
    fn test_mpv_car_lock_latched_protection() {
        let zones = vec![make_zone("z1", "Utama", "all", vec![[0, 0], [800, 0], [800, 800], [0, 800]])];
        let mut zc = ZoneCounter::new(&zones, ZoneCounterConfig::default());

        // 4 frames as CAR -> car_lock_latched & counted as mobil
        for f in 0..4 {
            let y = 100.0 + (f as f32) * 20.0;
            zc.update(&[td(5, [100.0, y, 250.0, y + 120.0], CAR_CLS, 0.85)], f as f64 * 0.1, false);
        }
        assert_eq!(zc.class_counts().mobil, 1);
        assert_eq!(zc.class_counts().truk, 0);

        // Flicker to low-conf truck (conf=0.45 < 0.55) for 6 frames -> car_lock_latched blocks override
        for f in 4..10 {
            let y = 100.0 + (f as f32) * 20.0;
            zc.update(&[td(5, [100.0, y, 260.0, y + 140.0], 7, 0.45)], f as f64 * 0.1, false);
        }
        assert_eq!(zc.class_counts().mobil, 1);
        assert_eq!(zc.class_counts().truk, 0);
    }

    #[test]
    fn test_live_counted_overlap_and_trusted_jitter_dedup() {
        let zones = vec![make_zone("z1", "Utama", "all", vec![[0, 0], [800, 0], [800, 800], [0, 800]])];
        let mut zc = ZoneCounter::new(&zones, ZoneCounterConfig::default());

        // Track 1: CAR counted over 3 frames
        for f in 0..3 {
            let y = 100.0 + (f as f32) * 15.0;
            zc.update(&[td(1, [100.0, y, 220.0, y + 100.0], CAR_CLS, 0.9)], f as f64 * 0.1, false);
        }
        assert_eq!(zc.total, 1);

        // Track 2: duplicate CAR overlapping live Track 1 -> suppressed_live_overlap
        for f in 3..6 {
            let y = 100.0 + (f as f32) * 15.0;
            zc.update(
                &[
                    td(1, [100.0, y, 220.0, y + 100.0], CAR_CLS, 0.9),
                    td(2, [105.0, y + 5.0, 215.0, y + 95.0], CAR_CLS, 0.85),
                ],
                f as f64 * 0.1,
                false,
            );
        }
        assert_eq!(zc.total, 1);
        assert_eq!(zc.suppressed_live_overlap, 1);

        // Track 3: nested MOTOR inside live Track 1 -> suppressed_live_overlap
        for f in 6..9 {
            let y = 100.0 + (f as f32) * 15.0;
            zc.update(
                &[
                    td(1, [100.0, y, 220.0, y + 100.0], CAR_CLS, 0.9),
                    td(3, [120.0, y + 20.0, 170.0, y + 80.0], MOTOR_CLS, 0.70),
                ],
                f as f64 * 0.1,
                false,
            );
        }
        assert_eq!(zc.total, 1);
        assert_eq!(zc.suppressed_live_overlap, 2);
    }

    fn stop_and_go_cfg() -> ZoneCounterConfig {
        ZoneCounterConfig {
            motion_mode: "stop_and_go".to_string(),
            stop_frames: 4,
            stop_speed_px: 1.5,
            resume_displacement_px: 20.0,
            creep_displacement_px: 45.0,
            resume_frames: 2,
            move_step_px: 2.0,
            stationary_lock_iou: 0.5,
            stationary_lock_clear_frames: 5,
            min_track_frames: 3,
            ..ZoneCounterConfig::default()
        }
    }

    #[test]
    fn test_stop_and_go_stationary_until_resume() {
        let zones = vec![make_zone("z1", "Utara", "down", vec![[0, 0], [800, 0], [800, 800], [0, 800]])];
        let mut zc = ZoneCounter::new(&zones, stop_and_go_cfg());

        // Spawn inside queue & stay stationary (y=200) -> enters Stationary, NOT counted yet
        for f in 0..8 {
            let ev = zc.update(&[td(10, [100.0, 200.0, 200.0, 300.0], CAR_CLS, 0.9)], f as f64 * 0.1, false);
            assert!(ev.is_empty(), "frame {f} should stay uncounted while queued");
        }
        assert_eq!(zc.total, 0);

        // Resume moving downward past resume_displacement_px (20px) for resume_frames (2)
        let mut counted_ev = Vec::new();
        for (idx, dy) in [8.0f32, 16.0, 26.0, 38.0].into_iter().enumerate() {
            let ev = zc.update(
                &[td(10, [100.0, 200.0 + dy, 200.0, 300.0 + dy], CAR_CLS, 0.9)],
                (8 + idx) as f64 * 0.1,
                false,
            );
            counted_ev.extend(ev);
        }
        assert_eq!(zc.total, 1);
        assert_eq!(counted_ev.len(), 1);
        assert!(counted_ev[0].was_stationary);
    }

    #[test]
    fn test_stop_and_go_stationary_lock_prevents_double_count() {
        let zones = vec![make_zone("z1", "Utara", "down", vec![[0, 0], [800, 0], [800, 800], [0, 800]])];
        let mut zc = ZoneCounter::new(&zones, stop_and_go_cfg());

        // Track 1 drives into zone and gets counted
        for f in 0..5 {
            let y = 100.0 + (f as f32) * 15.0;
            zc.update(&[td(1, [100.0, y, 220.0, y + 100.0], CAR_CLS, 0.9)], f as f64 * 0.1, false);
        }
        assert_eq!(zc.total, 1);

        // Track 1 stops at y=160 for motion_window_frames + stop_frames -> becomes Stationary and records lock
        for f in 5..16 {
            zc.update(&[td(1, [100.0, 160.0, 220.0, 260.0], CAR_CLS, 0.9)], f as f64 * 0.1, false);
        }

        // Tracker drops Track 1 for 1 frame, then assigns new ID 99 on the same stopped car
        zc.update(&[], 1.6, false);
        for f in 17..22 {
            let y = 160.0 + ((f - 17) as f32) * 10.0;
            zc.update(&[td(99, [102.0, y, 222.0, y + 100.0], CAR_CLS, 0.9)], f as f64 * 0.1, false);
        }
        assert_eq!(zc.total, 1);
        assert!(zc.suppressed >= 1);
    }

    #[test]
    fn test_stop_and_go_cabin_suppression_relative_speed() {
        let zones = vec![make_zone("z1", "Utara", "down", vec![[0, 0], [800, 0], [800, 800], [0, 800]])];
        let mut zc = ZoneCounter::new(&zones, stop_and_go_cfg());

        // Stationary truck at [200, 200, 420, 480] + fast-moving car (vx/vy differs by > cabin_rel_speed_px)
        for f in 0..5 {
            let cy = 180.0 + (f as f32) * 18.0;
            zc.update(
                &[
                    td(1, [200.0, 200.0, 420.0, 480.0], 7, 0.9),
                    td(2, [250.0, cy, 350.0, cy + 90.0], CAR_CLS, 0.9),
                ],
                f as f64 * 0.1,
                false,
            );
        }
        // Car moves rapidly relative to stationary truck -> NOT suppressed as truck cabin
        assert_eq!(zc.class_counts().mobil, 1);
        assert_eq!(zc.suppressed_cabin, 0);

        // Now co-moving car inside truck at matched speed -> deferred, then pulls out later & counts
        let mut zc2 = ZoneCounter::new(&zones, stop_and_go_cfg());
        for f in 0..5 {
            let y = 150.0 + (f as f32) * 15.0;
            zc2.update(
                &[
                    td(10, [200.0, y, 420.0, y + 260.0], 7, 0.9),
                    td(11, [240.0, y + 40.0, 350.0, y + 140.0], CAR_CLS, 0.9),
                ],
                f as f64 * 0.1,
                false,
            );
        }
        assert_eq!(zc2.suppressed_cabin, 1);
        assert_eq!(zc2.class_counts().mobil, 0);

        // Car exits truck bounding box -> deferred track can still count cleanly!
        for f in 5..9 {
            let y = 150.0 + (f as f32) * 15.0;
            zc2.update(
                &[
                    td(10, [200.0, y, 420.0, y + 260.0], 7, 0.9),
                    td(11, [460.0, y + 40.0, 560.0, y + 140.0], CAR_CLS, 0.9),
                ],
                f as f64 * 0.1,
                false,
            );
        }
        assert_eq!(zc2.class_counts().mobil, 1);
    }

    #[test]
    fn test_stop_and_go_overtake_cross_zone() {
        // Zone 0: left half moving "up"; Zone 1: right half moving "down"
        let zones = vec![
            make_zone("z0", "Lajur Naik", "up", vec![[0, 0], [400, 0], [400, 600], [0, 600]]),
            make_zone("z1", "Lajur Turun", "down", vec![[400, 0], [800, 0], [800, 600], [400, 600]]),
        ];
        let mut zc = ZoneCounter::new(&zones, stop_and_go_cfg());

        // Vehicle overtakes inside Zone 0 physical polygon while heading "down"
        for f in 0..5 {
            let y = 100.0 + (f as f32) * 20.0;
            zc.update(&[td(77, [300.0, y, 380.0, y + 90.0], CAR_CLS, 0.9)], f as f64 * 0.1, false);
        }
        assert_eq!(zc.total, 1);
        assert_eq!(zc.suppressed_direction, 0);
        assert_eq!(zc.counts_by_direction.get("Lajur Naik").map_or(0, |d| d.mobil), 0);
        assert_eq!(zc.counts_by_direction.get("Lajur Turun").map_or(0, |d| d.mobil), 1);
    }

    #[test]
    fn test_stop_and_go_stale_lock_expires() {
        let zones = vec![make_zone("z1", "Utara", "down", vec![[0, 0], [800, 0], [800, 800], [0, 800]])];
        let mut zc = ZoneCounter::new(&zones, stop_and_go_cfg());

        // Drive & stop -> counted and locked
        for f in 0..5 {
            let y = 100.0 + (f as f32) * 15.0;
            zc.update(&[td(1, [100.0, y, 220.0, y + 100.0], CAR_CLS, 0.9)], f as f64 * 0.1, false);
        }
        for f in 5..16 {
            zc.update(&[td(1, [100.0, 160.0, 220.0, 260.0], CAR_CLS, 0.9)], f as f64 * 0.1, false);
        }
        assert_eq!(zc.stationary_locks[0].len(), 1);

        // Absent for > stationary_lock_clear_frames (5) -> lock expires cleanly
        for f in 16..23 {
            zc.update(&[], f as f64 * 0.1, false);
        }
        assert!(zc.stationary_locks[0].is_empty());
    }
}

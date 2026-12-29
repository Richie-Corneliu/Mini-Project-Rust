use crate::detector::{Detection, MOTOR_CLS, box_ioa, box_iou, is_heavy_cls};

#[derive(Debug, Clone)]
pub struct TrackerConfig {
    pub lost_track_buffer: usize,
    pub track_activation_threshold: f32,
    pub low_conf_activation_threshold: f32,
    pub minimum_consecutive_frames: usize,
    pub minimum_iou_threshold_first_assoc: f32,
    pub minimum_iou_threshold_second_assoc: f32,
    pub minimum_iou_threshold_unconfirmed_assoc: f32,
    pub high_conf_det_threshold: f32,
    pub low_conf_confirm_frames: usize,
    pub buffer_ratio_first: f32,
    pub buffer_ratio_second: f32,
}

impl Default for TrackerConfig {
    fn default() -> Self {
        Self {
            lost_track_buffer: 90,
            track_activation_threshold: 0.20,
            low_conf_activation_threshold: 0.35,
            minimum_consecutive_frames: 1,
            minimum_iou_threshold_first_assoc: 0.25,
            minimum_iou_threshold_second_assoc: 0.40,
            minimum_iou_threshold_unconfirmed_assoc: 0.25,
            high_conf_det_threshold: 0.50,
            low_conf_confirm_frames: 4,
            buffer_ratio_first: 0.30,
            buffer_ratio_second: 0.50,
        }
    }
}

#[derive(Debug, Clone)]
pub struct TrackedDetection {
    pub det: Detection,
    pub tracker_id: i64,
}

#[derive(Debug, Clone)]
struct Tracklet {
    tracker_id: i64,
    cx: f32,
    cy: f32,
    last_cx: f32,
    last_cy: f32,
    w: f32,
    h: f32,
    last_w: f32,
    last_h: f32,
    vx: f32,
    vy: f32,
    vw: f32,
    vh: f32,
    area: f32,
    is_motor: bool,
    occluded_by_large: bool,
    elapsed_dt_ratio: f32,
    time_since_update: usize,
    hits: usize,
}

impl Tracklet {
    fn from_det(det: &Detection, tracker_id: i64) -> Self {
        let xyxy = det.xyxy;
        let w = (xyxy[2] - xyxy[0]).max(1.0);
        let h = (xyxy[3] - xyxy[1]).max(1.0);
        let cx = xyxy[0] + w * 0.5;
        let cy = xyxy[1] + h * 0.5;
        Self {
            tracker_id,
            cx,
            cy,
            last_cx: cx,
            last_cy: cy,
            w,
            h,
            last_w: w,
            last_h: h,
            vx: 0.0,
            vy: 0.0,
            vw: 0.0,
            vh: 0.0,
            area: w * h,
            is_motor: det.class_id == MOTOR_CLS || det.demoted_car,
            occluded_by_large: false,
            elapsed_dt_ratio: 0.0,
            time_since_update: 0,
            hits: 1,
        }
    }

    fn predict(&mut self, pred_dt_ratio: f32, raw_dt_ratio: f32) {
        if self.time_since_update > 0 {
            self.vw = 0.0;
            self.vh = 0.0;
        }
        if self.time_since_update > 3 {
            self.vx *= 0.92;
            self.vy *= 0.92;
        }
        self.cx += self.vx * pred_dt_ratio;
        self.cy += self.vy * pred_dt_ratio;
        self.w = (self.w + self.vw * pred_dt_ratio).max(1.0);
        self.h = (self.h + self.vh * pred_dt_ratio).max(1.0);
        self.elapsed_dt_ratio = (self.elapsed_dt_ratio + raw_dt_ratio).min(25.0);
        self.time_since_update += 1;
    }

    fn update(&mut self, det: &Detection, dt_ratio: f32) {
        let xyxy = det.xyxy;
        let nw = (xyxy[2] - xyxy[0]).max(1.0);
        let nh = (xyxy[3] - xyxy[1]).max(1.0);
        let ncx = xyxy[0] + nw * 0.5;
        let ncy = xyxy[1] + nh * 0.5;
        let eff_dt = self.elapsed_dt_ratio.max(dt_ratio).max(0.5);

        let dvx = (ncx - self.last_cx) / eff_dt;
        let dvy = (ncy - self.last_cy) / eff_dt;
        let dvw = (nw - self.w) / eff_dt;
        let dvh = (nh - self.h) / eff_dt;

        if self.hits == 1 {
            self.vx = dvx;
            self.vy = dvy;
            self.vw = 0.0;
            self.vh = 0.0;
        } else {
            let alpha = 0.5f32;
            let beta = 0.5f32;
            self.vx = alpha * self.vx + beta * dvx;
            self.vy = alpha * self.vy + beta * dvy;
            let size_beta = if det.confidence < 0.45 {
                0.15f32
            } else {
                0.25f32
            };
            let max_vw = 0.08 * nw;
            let max_vh = 0.08 * nh;
            self.vw = ((1.0 - size_beta) * self.vw + size_beta * dvw).clamp(-max_vw, max_vw);
            self.vh = ((1.0 - size_beta) * self.vh + size_beta * dvh).clamp(-max_vh, max_vh);
        }

        self.cx = ncx;
        self.cy = ncy;
        self.last_cx = ncx;
        self.last_cy = ncy;
        self.w = nw;
        self.h = nh;
        self.last_w = nw;
        self.last_h = nh;
        self.area = nw * nh;
        self.is_motor = det.class_id == MOTOR_CLS || det.demoted_car;
        self.occluded_by_large = false;
        self.elapsed_dt_ratio = 0.0;
        self.time_since_update = 0;
        self.hits += 1;
    }

    fn predicted_xyxy(&self) -> [f32; 4] {
        [
            self.cx - self.w * 0.5,
            self.cy - self.h * 0.5,
            self.cx + self.w * 0.5,
            self.cy + self.h * 0.5,
        ]
    }

    fn last_xyxy(&self) -> [f32; 4] {
        [
            self.last_cx - self.last_w * 0.5,
            self.last_cy - self.last_h * 0.5,
            self.last_cx + self.last_w * 0.5,
            self.last_cy + self.last_h * 0.5,
        ]
    }
}

pub fn buffered_box(xyxy: [f32; 4], ratio: f32) -> [f32; 4] {
    let w = (xyxy[2] - xyxy[0]).max(0.0);
    let h = (xyxy[3] - xyxy[1]).max(0.0);
    let dw = w * ratio;
    let dh = h * ratio;
    [xyxy[0] - dw, xyxy[1] - dh, xyxy[2] + dw, xyxy[3] + dh]
}

pub fn buffered_iou(a: [f32; 4], b: [f32; 4], ratio: f32) -> f32 {
    box_iou(buffered_box(a, ratio), buffered_box(b, ratio))
}

/// Exact Jonker-Volgenant / Hungarian O(N^3) max-weight bipartite matching filtered by `min_threshold`.
/// Returns `(matched_pairs, unmatched_rows, unmatched_cols)`.
pub fn linear_sum_assignment_max_score(
    scores: &[Vec<f32>],
    min_threshold: f32,
) -> (Vec<(usize, usize)>, Vec<usize>, Vec<usize>) {
    let n_rows = scores.len();
    let n_cols = scores.first().map_or(0, Vec::len);
    if n_rows == 0 || n_cols == 0 {
        return (Vec::new(), (0..n_rows).collect(), (0..n_cols).collect());
    }

    // Pad to square matrix of size n = max(n_rows, n_cols) with dummy 0-score edges,
    // and minimize cost = max_score - score.
    let n = n_rows.max(n_cols);
    let mut max_val = 0.0f64;
    for row in scores {
        for &v in row {
            if v.is_finite() && (v as f64) > max_val {
                max_val = v as f64;
            }
        }
    }
    let big_cost = max_val + 1000.0;

    let mut cost = vec![vec![big_cost; n + 1]; n + 1];
    for r in 0..n_rows {
        for c in 0..n_cols {
            let s = scores[r][c];
            if s >= min_threshold && s.is_finite() {
                cost[r + 1][c + 1] = max_val - (s as f64);
            }
        }
    }

    let mut u = vec![0.0f64; n + 1];
    let mut v = vec![0.0f64; n + 1];
    let mut p = vec![0usize; n + 1];
    let mut way = vec![0usize; n + 1];

    for i in 1..=n {
        p[0] = i;
        let mut j0 = 0usize;
        let mut minv = vec![f64::INFINITY; n + 1];
        let mut used = vec![false; n + 1];
        loop {
            used[j0] = true;
            let i0 = p[j0];
            let mut delta = f64::INFINITY;
            let mut j1 = 0usize;
            for j in 1..=n {
                if !used[j] {
                    let cur = cost[i0][j] - u[i0] - v[j];
                    if cur < minv[j] {
                        minv[j] = cur;
                        way[j] = j0;
                    }
                    if minv[j] < delta {
                        delta = minv[j];
                        j1 = j;
                    }
                }
            }
            for j in 0..=n {
                if used[j] {
                    u[p[j]] += delta;
                    v[j] -= delta;
                } else {
                    minv[j] -= delta;
                }
            }
            j0 = j1;
            if p[j0] == 0 {
                break;
            }
        }
        loop {
            let j1 = way[j0];
            p[j0] = p[j1];
            j0 = j1;
            if j0 == 0 {
                break;
            }
        }
    }

    let mut row_matched = vec![false; n_rows];
    let mut col_matched = vec![false; n_cols];
    let mut matched = Vec::new();
    for j in 1..=n {
        let i = p[j];
        if i >= 1 && i <= n_rows && j <= n_cols {
            let r = i - 1;
            let c = j - 1;
            if scores[r][c] >= min_threshold {
                matched.push((r, c));
                row_matched[r] = true;
                col_matched[c] = true;
            }
        }
    }

    let unmatched_rows: Vec<usize> = (0..n_rows).filter(|&r| !row_matched[r]).collect();
    let unmatched_cols: Vec<usize> = (0..n_cols).filter(|&c| !col_matched[c]).collect();
    (matched, unmatched_rows, unmatched_cols)
}

pub struct CBIoUTracker {
    cfg: TrackerConfig,
    tracks: Vec<Tracklet>,
    next_id: i64,
    frame_id: usize,
    night_mode: bool,
    night_conf_boost: f32,
}

impl CBIoUTracker {
    pub fn new(cfg: TrackerConfig) -> Self {
        Self {
            cfg,
            tracks: Vec::new(),
            next_id: 1,
            frame_id: 0,
            night_mode: false,
            night_conf_boost: 0.0,
        }
    }

    pub fn set_night_mode(&mut self, is_night: bool, conf_boost: f32) {
        self.night_mode = is_night;
        self.night_conf_boost = conf_boost.max(0.0);
    }

    fn allocate_id(&mut self) -> i64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    pub fn reset(&mut self) {
        self.tracks.clear();
        self.next_id = 1;
        self.frame_id = 0;
    }

    pub fn update(&mut self, dets: &[Detection]) -> Vec<TrackedDetection> {
        self.update_with_dt(dets, 1.0 / 25.0)
    }

    fn is_compatible_match(trk: &Tracklet, det: &Detection) -> bool {
        let det_is_motor = det.class_id == MOTOR_CLS || det.demoted_car;
        let dw = (det.xyxy[2] - det.xyxy[0]).max(1.0);
        let dh = (det.xyxy[3] - det.xyxy[1]).max(1.0);
        let det_area = dw * dh;
        let area_ratio = det_area / trk.area.max(1.0);
        // Block cross-group ID theft when box areas diverge sharply (e.g. SUV swallowing a scooter).
        if trk.is_motor != det_is_motor && !det.demoted_car && !(0.25..=4.0).contains(&area_ratio) {
            return false;
        }
        // Block opposite-direction ID theft on established moving tracks (e.g. oncoming lane at frame edge).
        let speed = trk.vx.hypot(trk.vy);
        if trk.hits >= 3 && speed >= 6.0 {
            let dcx = det.xyxy[0] + dw * 0.5;
            let dcy = det.xyxy[1] + dh * 0.5;
            let mdx = dcx - trk.last_cx;
            let mdy = dcy - trk.last_cy;
            let mlen = mdx.hypot(mdy);
            let min_rev_dist = 10.0f32.max(0.28 * trk.w.max(trk.h));
            if mlen >= min_rev_dist {
                let cos_a = (trk.vx * mdx + trk.vy * mdy) / (speed * mlen);
                if cos_a < -0.35 {
                    return false;
                }
            }
        }
        true
    }

    pub fn update_with_dt(&mut self, dets: &[Detection], dt_sec: f64) -> Vec<TrackedDetection> {
        let raw_dt_ratio = (dt_sec / 0.04).clamp(0.5, 18.0) as f32;
        let pred_dt_ratio = if raw_dt_ratio > 4.0 {
            4.0 + (raw_dt_ratio - 4.0) * 0.65
        } else {
            raw_dt_ratio
        };
        let act_boost = if self.night_mode {
            self.night_conf_boost
        } else {
            0.0
        };
        let eff_track_act = self.cfg.track_activation_threshold + act_boost;
        let eff_low_act = self.cfg.low_conf_activation_threshold + act_boost;

        self.frame_id += 1;
        for t in &mut self.tracks {
            t.predict(pred_dt_ratio, raw_dt_ratio);
        }

        if dets.is_empty() {
            let max_lost = self.cfg.lost_track_buffer;
            self.tracks
                .retain(|t| t.tracker_id >= 0 && t.time_since_update <= max_lost);
            return Vec::new();
        }

        let large_boxes: Vec<[f32; 4]> = dets
            .iter()
            .filter(|d| is_heavy_cls(d.class_id))
            .map(|d| d.xyxy)
            .collect();

        let mut high_indices = Vec::new();
        let mut low_indices = Vec::new();
        for (i, d) in dets.iter().enumerate() {
            if d.confidence >= self.cfg.high_conf_det_threshold {
                high_indices.push(i);
            } else if d.confidence > 0.1 {
                low_indices.push(i);
            }
        }

        let mut confirmed_pool = Vec::new();
        let mut unconfirmed_pool = Vec::new();
        for (ti, t) in self.tracks.iter().enumerate() {
            if t.tracker_id >= 0 {
                confirmed_pool.push(ti);
            } else {
                unconfirmed_pool.push(ti);
            }
        }

        let mut out = Vec::new();

        // Step 1: High-conf dets vs confirmed + lost tracks (buffer_ratio_first + score fusion)
        let (matched1, unmatched_pool1, unmatched_high1) =
            if confirmed_pool.is_empty() || high_indices.is_empty() {
                (
                    Vec::new(),
                    (0..confirmed_pool.len()).collect(),
                    (0..high_indices.len()).collect(),
                )
            } else {
                let mut scores1 = vec![vec![0.0f32; high_indices.len()]; confirmed_pool.len()];
                for (r, &ti) in confirmed_pool.iter().enumerate() {
                    let trk = &self.tracks[ti];
                    let tbox = trk.predicted_xyxy();
                    let mut buf_ratio = if trk.occluded_by_large {
                        0.65
                    } else {
                        self.cfg.buffer_ratio_first
                    };
                    if raw_dt_ratio >= 4.0 {
                        buf_ratio = buf_ratio.max(0.55);
                    }
                    for (c, &di) in high_indices.iter().enumerate() {
                        if !Self::is_compatible_match(trk, &dets[di]) {
                            continue;
                        }
                        let biou = buffered_iou(tbox, dets[di].xyxy, buf_ratio);
                        scores1[r][c] = biou * dets[di].confidence;
                    }
                }
                linear_sum_assignment_max_score(
                    &scores1,
                    self.cfg.minimum_iou_threshold_first_assoc,
                )
            };

        for (r, c) in matched1 {
            let ti = confirmed_pool[r];
            let di = high_indices[c];
            self.tracks[ti].update(&dets[di], raw_dt_ratio);
            if self.tracks[ti].hits >= self.cfg.minimum_consecutive_frames
                && self.tracks[ti].tracker_id == -1
            {
                self.tracks[ti].tracker_id = self.allocate_id();
            }
            out.push(TrackedDetection {
                det: dets[di].clone(),
                tracker_id: self.tracks[ti].tracker_id,
            });
        }

        // Tier 1.5: speed-gated centroid fallback for fast movers with no buffered IoU overlap.
        let tier15_pool: Vec<usize> = unmatched_pool1
            .iter()
            .map(|&r| confirmed_pool[r])
            .filter(|&ti| self.tracks[ti].time_since_update <= 6)
            .collect();
        let tier15_high: Vec<usize> = unmatched_high1.iter().map(|&c| high_indices[c]).collect();
        let mut matched_pool_tis = Vec::new();
        let mut matched_high_dis = Vec::new();
        if !tier15_pool.is_empty() && !tier15_high.is_empty() {
            let mut scores15 = vec![vec![0.0f32; tier15_high.len()]; tier15_pool.len()];
            let (area_lo, area_hi) = if raw_dt_ratio >= 2.0 {
                (0.18f32, 5.5f32)
            } else {
                (0.40f32, 2.50f32)
            };
            for (r, &ti) in tier15_pool.iter().enumerate() {
                let trk = &self.tracks[ti];
                let speed = trk.vx.hypot(trk.vy);
                for (c, &di) in tier15_high.iter().enumerate() {
                    let det = &dets[di];
                    let det_is_motor = det.class_id == MOTOR_CLS || det.demoted_car;
                    if trk.is_motor != det_is_motor {
                        continue;
                    }
                    let dw = (det.xyxy[2] - det.xyxy[0]).max(1.0);
                    let dh = (det.xyxy[3] - det.xyxy[1]).max(1.0);
                    let det_area = dw * dh;
                    let area_ratio = det_area / trk.area.max(1.0);
                    if !(area_lo..=area_hi).contains(&area_ratio) {
                        continue;
                    }
                    let dcx = det.xyxy[0] + dw * 0.5;
                    let dcy = det.xyxy[1] + dh * 0.5;
                    let dist = (dcx - trk.cx).hypot(dcy - trk.cy);
                    let max_dim = trk.w.max(trk.h).max(dw).max(dh);
                    let max_dist = (2.5 * max_dim).max(140.0 * pred_dt_ratio);
                    if dist > max_dist {
                        continue;
                    }
                    if trk.hits >= 2 && speed >= 8.0 {
                        let mdx = dcx - trk.last_cx;
                        let mdy = dcy - trk.last_cy;
                        let mlen = mdx.hypot(mdy);
                        if mlen > 1e-3 {
                            let cos_a = (trk.vx * mdx + trk.vy * mdy) / (speed * mlen);
                            let min_cos = if (0.40..=2.50).contains(&area_ratio) {
                                0.70
                            } else {
                                0.78
                            };
                            if cos_a < min_cos {
                                continue;
                            }
                        }
                    }
                    scores15[r][c] = 1.0 - dist / (max_dist + 1.0);
                }
            }
            let (matched15, _, _) = linear_sum_assignment_max_score(&scores15, 0.01);
            for (r, c) in matched15 {
                let ti = tier15_pool[r];
                let di = tier15_high[c];
                matched_pool_tis.push(ti);
                matched_high_dis.push(di);
                self.tracks[ti].update(&dets[di], raw_dt_ratio);
                out.push(TrackedDetection {
                    det: dets[di].clone(),
                    tracker_id: self.tracks[ti].tracker_id,
                });
            }
        }

        let remaining_pool1: Vec<usize> = unmatched_pool1
            .into_iter()
            .map(|r| confirmed_pool[r])
            .filter(|ti| !matched_pool_tis.contains(ti))
            .collect();
        let remaining_high1: Vec<usize> = unmatched_high1
            .into_iter()
            .map(|c| high_indices[c])
            .filter(|di| !matched_high_dis.contains(di))
            .collect();

        // Mark lost tracks hidden behind a live truck/bus for extended Step 2 recovery.
        for &ti in &remaining_pool1 {
            let tbox = self.tracks[ti].predicted_xyxy();
            if large_boxes.iter().any(|&lbox| {
                buffered_iou(tbox, lbox, 0.25) > 0.10 || box_ioa(tbox, lbox) > 0.25
            }) {
                self.tracks[ti].occluded_by_large = true;
            }
        }

        // Step 2: Remaining active tracks (extended TTL/buffer if occluded by truck/bus)
        let mut remaining_active: Vec<usize> = remaining_pool1
            .into_iter()
            .filter(|&ti| {
                let ttl = if self.tracks[ti].occluded_by_large {
                    15
                } else {
                    8
                };
                self.tracks[ti].time_since_update <= ttl
            })
            .collect();

        // Step 2a: Unweighted buffered-IoU recovery for remaining high-conf dets
        // (avoids losing tracks when confidence drops to 0.50-0.65 or box wobbles slightly).
        let mut remaining_high1 = remaining_high1;
        if !remaining_active.is_empty() && !remaining_high1.is_empty() {
            let mut scores2a = vec![vec![0.0f32; remaining_high1.len()]; remaining_active.len()];
            for (r, &ti) in remaining_active.iter().enumerate() {
                let trk = &self.tracks[ti];
                let tbox = trk.predicted_xyxy();
                let lbox = trk.last_xyxy();
                let use_last = trk.time_since_update <= 4 && trk.vx.hypot(trk.vy) < 12.0;
                let buf_ratio = if trk.occluded_by_large {
                    0.65
                } else {
                    self.cfg.buffer_ratio_second
                };
                for (c, &di) in remaining_high1.iter().enumerate() {
                    if !Self::is_compatible_match(trk, &dets[di]) {
                        continue;
                    }
                    let mut biou = buffered_iou(tbox, dets[di].xyxy, buf_ratio);
                    if use_last {
                        biou = biou.max(buffered_iou(lbox, dets[di].xyxy, buf_ratio));
                    }
                    if trk.time_since_update <= 2 {
                        let dbox = dets[di].xyxy;
                        let dw = (dbox[2] - dbox[0]).max(1.0);
                        let dh = (dbox[3] - dbox[1]).max(1.0);
                        let area_ratio = (dw * dh) / trk.area.max(1.0);
                        if (0.30..=3.33).contains(&area_ratio) {
                            let ioa_min = box_ioa(lbox, dbox).max(box_ioa(dbox, lbox));
                            if ioa_min >= 0.68 {
                                biou = biou.max(ioa_min * 0.80);
                            }
                        }
                    }
                    scores2a[r][c] = biou;
                }
            }
            let (matched2a, unm_act2a, unm_hi2a) =
                linear_sum_assignment_max_score(&scores2a, self.cfg.minimum_iou_threshold_second_assoc);
            for (r, c) in matched2a {
                let ti = remaining_active[r];
                let di = remaining_high1[c];
                self.tracks[ti].update(&dets[di], raw_dt_ratio);
                out.push(TrackedDetection {
                    det: dets[di].clone(),
                    tracker_id: self.tracks[ti].tracker_id,
                });
            }
            remaining_active = unm_act2a.into_iter().map(|r| remaining_active[r]).collect();
            remaining_high1 = unm_hi2a.into_iter().map(|c| remaining_high1[c]).collect();
        }

        // Step 2b: Low-conf dets vs remaining active tracks

        let (matched2, _, unmatched_low2) = if remaining_active.is_empty() || low_indices.is_empty() {
            (
                Vec::new(),
                (0..remaining_active.len()).collect(),
                (0..low_indices.len()).collect(),
            )
        } else {
            let mut scores2 = vec![vec![0.0f32; low_indices.len()]; remaining_active.len()];
            for (r, &ti) in remaining_active.iter().enumerate() {
                let trk = &self.tracks[ti];
                let tbox = trk.predicted_xyxy();
                let buf_ratio = if trk.occluded_by_large {
                    0.65
                } else {
                    self.cfg.buffer_ratio_second
                };
                for (c, &di) in low_indices.iter().enumerate() {
                    if !Self::is_compatible_match(trk, &dets[di]) {
                        continue;
                    }
                    scores2[r][c] = buffered_iou(tbox, dets[di].xyxy, buf_ratio);
                }
            }
            linear_sum_assignment_max_score(&scores2, self.cfg.minimum_iou_threshold_second_assoc)
        };

        for (r, c) in matched2 {
            let ti = remaining_active[r];
            let di = low_indices[c];
            self.tracks[ti].update(&dets[di], raw_dt_ratio);
            out.push(TrackedDetection {
                det: dets[di].clone(),
                tracker_id: self.tracks[ti].tracker_id,
            });
        }
        let mut remaining_low = Vec::new();
        for c in unmatched_low2 {
            let di = low_indices[c];
            if dets[di].confidence >= eff_low_act {
                remaining_low.push(di);
            } else {
                out.push(TrackedDetection {
                    det: dets[di].clone(),
                    tracker_id: -1,
                });
            }
        }

        // Active-track overlap guard: drop unmatched dets overlapping confirmed tracks updated this frame
        let active_confirmed: Vec<([f32; 4], bool, bool)> = out
            .iter()
            .filter(|td| td.tracker_id >= 0)
            .map(|td| {
                let is_motor = td.det.class_id == MOTOR_CLS || td.det.demoted_car;
                let is_large = is_heavy_cls(td.det.class_id);
                (td.det.xyxy, is_motor, is_large)
            })
            .collect();

        let overlaps_active_confirmed = |det: &Detection| -> bool {
            let det_is_motor = det.class_id == MOTOR_CLS || det.demoted_car;
            active_confirmed.iter().any(|&(abox, act_is_motor, act_is_large)| {
                let same_group = det_is_motor == act_is_motor;
                let motor_in_non_motor = det_is_motor && !act_is_motor;
                if !(same_group || motor_in_non_motor) {
                    return false;
                }
                let iou = box_iou(det.xyxy, abox);
                if act_is_large && det.confidence >= 0.45 && iou < 0.30 {
                    return false;
                }
                iou >= 0.38 || box_ioa(det.xyxy, abox) >= 0.62 || box_ioa(abox, det.xyxy) >= 0.62
            })
        };

        // Step 3: Remaining unmatched dets (high-conf + activatable low-conf) vs unconfirmed tracks
        let mut remaining_step3: Vec<usize> = remaining_high1
            .into_iter()
            .chain(remaining_low.into_iter())
            .filter(|&di| !overlaps_active_confirmed(&dets[di]))
            .collect();
        let remove_unconfirmed = if !unconfirmed_pool.is_empty() && !remaining_step3.is_empty() {
            let mut scores3 = vec![vec![0.0f32; remaining_step3.len()]; unconfirmed_pool.len()];
            for (r, &ti) in unconfirmed_pool.iter().enumerate() {
                let tbox = self.tracks[ti].predicted_xyxy();
                for (c, &di) in remaining_step3.iter().enumerate() {
                    scores3[r][c] = buffered_iou(tbox, dets[di].xyxy, self.cfg.buffer_ratio_first);
                }
            }
            let (matched3, unm_uc, unm_rh) = linear_sum_assignment_max_score(
                &scores3,
                self.cfg.minimum_iou_threshold_unconfirmed_assoc.max(0.35),
            );
            for (r, c) in matched3 {
                let ti = unconfirmed_pool[r];
                let di = remaining_step3[c];
                self.tracks[ti].update(&dets[di], raw_dt_ratio);
                let is_high = dets[di].confidence >= self.cfg.high_conf_det_threshold;
                let confirm_needed = if is_high {
                    self.cfg.minimum_consecutive_frames
                } else {
                    self.cfg.low_conf_confirm_frames
                };
                if self.tracks[ti].hits >= confirm_needed && self.tracks[ti].tracker_id == -1 {
                    self.tracks[ti].tracker_id = self.allocate_id();
                }
                out.push(TrackedDetection {
                    det: dets[di].clone(),
                    tracker_id: self.tracks[ti].tracker_id,
                });
            }
            remaining_step3 = unm_rh.into_iter().map(|c| remaining_step3[c]).collect();
            unm_uc.into_iter().map(|r| unconfirmed_pool[r]).collect()
        } else {
            unconfirmed_pool
        };

        if !remove_unconfirmed.is_empty() {
            let mut keep = vec![true; self.tracks.len()];
            for ti in remove_unconfirmed {
                keep[ti] = false;
            }
            let mut idx = 0;
            self.tracks.retain(|_| {
                let k = keep[idx];
                idx += 1;
                k
            });
        }

        // Spawn new tracks for remaining unmatched detections
        for di in remaining_step3 {
            if dets[di].confidence >= eff_track_act {
                let is_high = dets[di].confidence >= self.cfg.high_conf_det_threshold;
                let instant_id = if is_high {
                    self.frame_id == 1 || self.cfg.minimum_consecutive_frames <= 1
                } else {
                    self.cfg.low_conf_confirm_frames <= 1
                };
                let tid = if instant_id { self.allocate_id() } else { -1 };
                self.tracks.push(Tracklet::from_det(&dets[di], tid));
                out.push(TrackedDetection {
                    det: dets[di].clone(),
                    tracker_id: tid,
                });
            }
        }

        let max_lost = self.cfg.lost_track_buffer;
        self.tracks.retain(|t| {
            (t.tracker_id >= 0 || t.time_since_update == 0) && t.time_since_update <= max_lost
        });

        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detector::CAR_CLS;

    #[test]
    fn test_hungarian_assignment() {
        let scores = vec![vec![0.9, 0.1], vec![0.2, 0.85]];
        let (m, ur, uc) = linear_sum_assignment_max_score(&scores, 0.25);
        assert_eq!(m, vec![(0, 0), (1, 1)]);
        assert!(ur.is_empty());
        assert!(uc.is_empty());
    }

    #[test]
    fn test_cbiou_stability_across_occlusion_and_expiry() {
        let mut tracker = CBIoUTracker::new(TrackerConfig {
            lost_track_buffer: 3,
            ..Default::default()
        });
        let d1 = vec![Detection::new([100.0, 100.0, 160.0, 160.0], 0.9, CAR_CLS)];
        let r1 = tracker.update(&d1);
        assert_eq!(r1.len(), 1);
        let tid1 = r1[0].tracker_id;
        assert!(tid1 > 0);

        // 2 missed frames (within lost_track_buffer = 3)
        assert!(tracker.update(&[]).is_empty());
        assert!(tracker.update(&[]).is_empty());

        // Reappear shifted slightly
        let d2 = vec![Detection::new([108.0, 105.0, 168.0, 165.0], 0.9, CAR_CLS)];
        let r2 = tracker.update(&d2);
        assert_eq!(r2.len(), 1);
        assert_eq!(r2[0].tracker_id, tid1);

        // Exceed lost_track_buffer (4 missed frames) -> new ID
        for _ in 0..4 {
            tracker.update(&[]);
        }
        let r3 = tracker.update(&d2);
        assert_eq!(r3.len(), 1);
        assert_ne!(r3[0].tracker_id, tid1);
    }

    #[test]
    fn test_low_conf_motor_promotion_and_noise_rejection() {
        let mut tracker = CBIoUTracker::new(TrackerConfig {
            track_activation_threshold: 0.20,
            low_conf_activation_threshold: 0.35,
            high_conf_det_threshold: 0.50,
            low_conf_confirm_frames: 4,
            ..Default::default()
        });

        // Sub-0.35 low-conf det does NOT spawn an unconfirmed track
        let sub = vec![Detection::new([10.0, 10.0, 40.0, 40.0], 0.30, MOTOR_CLS)];
        let r_sub = tracker.update(&sub);
        assert_eq!(r_sub.len(), 1);
        assert_eq!(r_sub[0].tracker_id, -1);
        assert!(tracker.tracks.is_empty());

        // 1-frame activatable low-conf noise followed by empty frame -> never promoted, dropped
        let noise = vec![Detection::new([10.0, 10.0, 40.0, 40.0], 0.38, MOTOR_CLS)];
        let r_noise = tracker.update(&noise);
        assert_eq!(r_noise.len(), 1);
        assert_eq!(r_noise[0].tracker_id, -1);
        assert!(tracker.update(&[]).is_empty());
        assert!(tracker.tracks.is_empty());

        // 4 consecutive frames of low-conf motor (>= 0.35) -> promoted on frame 4
        let m1 = vec![Detection::new([200.0, 200.0, 240.0, 250.0], 0.37, MOTOR_CLS)];
        assert_eq!(tracker.update(&m1)[0].tracker_id, -1);

        let m2 = vec![Detection::new([202.0, 203.0, 242.0, 253.0], 0.39, MOTOR_CLS)];
        assert_eq!(tracker.update(&m2)[0].tracker_id, -1);

        let m3 = vec![Detection::new([204.0, 206.0, 244.0, 256.0], 0.38, MOTOR_CLS)];
        assert_eq!(tracker.update(&m3)[0].tracker_id, -1);

        let m4 = vec![Detection::new([206.0, 209.0, 246.0, 259.0], 0.40, MOTOR_CLS)];
        let r4 = tracker.update(&m4);
        assert!(r4[0].tracker_id > 0);
        let promoted_id = r4[0].tracker_id;

        // Subsequent frame keeps the promoted ID
        let m5 = vec![Detection::new([208.0, 212.0, 248.0, 262.0], 0.36, MOTOR_CLS)];
        let r5 = tracker.update(&m5);
        assert_eq!(r5[0].tracker_id, promoted_id);
    }

    #[test]
    fn test_active_track_overlap_guard_drops_duplicate_and_nested_motor() {
        let mut tracker = CBIoUTracker::new(TrackerConfig::default());

        // Frame 1: confirmed CAR
        let f1 = vec![Detection::new([100.0, 100.0, 220.0, 200.0], 0.85, CAR_CLS)];
        let r1 = tracker.update(&f1);
        assert_eq!(r1.len(), 1);
        let car_id = r1[0].tracker_id;
        assert!(car_id > 0);

        // Frame 2: CAR + overlapping duplicate CAR + nested MOTOR -> both extras dropped
        let f2 = vec![
            Detection::new([102.0, 102.0, 222.0, 202.0], 0.85, CAR_CLS),
            Detection::new([110.0, 110.0, 210.0, 195.0], 0.70, CAR_CLS),
            Detection::new([120.0, 120.0, 170.0, 180.0], 0.60, MOTOR_CLS),
        ];
        let r2 = tracker.update(&f2);
        assert_eq!(r2.len(), 1);
        assert_eq!(r2[0].tracker_id, car_id);
        assert_eq!(tracker.tracks.len(), 1);
    }

    #[test]
    fn test_fast_motor_90px_per_frame_single_id() {
        let mut tracker = CBIoUTracker::new(TrackerConfig::default());
        let mut prev_id = None;
        for f in 0..5 {
            let x = 100.0 + (f as f32) * 90.0;
            let det = vec![Detection::new([x, 200.0, x + 36.0, 248.0], 0.85, MOTOR_CLS)];
            let r = tracker.update(&det);
            assert_eq!(r.len(), 1);
            let tid = r[0].tracker_id;
            assert!(tid > 0);
            if let Some(pid) = prev_id {
                assert_eq!(tid, pid, "fast motor dropped ID at frame {f}");
            }
            prev_id = Some(tid);
        }
    }

    #[test]
    fn test_3x_frame_drop_resilience() {
        let mut tracker = CBIoUTracker::new(TrackerConfig::default());
        let r1 = tracker.update_with_dt(&[Detection::new([100.0, 200.0, 150.0, 250.0], 0.85, CAR_CLS)], 0.04);
        let tid = r1[0].tracker_id;
        let r2 = tracker.update_with_dt(&[Detection::new([130.0, 200.0, 180.0, 250.0], 0.85, CAR_CLS)], 0.04);
        assert_eq!(r2[0].tracker_id, tid);
        // 3x dt jump (0.12s -> 90px displacement at 30px/frame)
        let r3 = tracker.update_with_dt(&[Detection::new([220.0, 200.0, 270.0, 250.0], 0.85, CAR_CLS)], 0.12);
        assert_eq!(r3[0].tracker_id, tid);
    }

    #[test]
    fn test_opposite_lane_non_swap() {
        let mut tracker = CBIoUTracker::new(TrackerConfig::default());
        let r1 = tracker.update(&[Detection::new([100.0, 200.0, 150.0, 250.0], 0.85, CAR_CLS)]);
        let tid_right = r1[0].tracker_id;
        let r2 = tracker.update(&[Detection::new([125.0, 200.0, 175.0, 250.0], 0.85, CAR_CLS)]);
        assert_eq!(r2[0].tracker_id, tid_right);
        // Eastbound det drops; opposite westbound det appears near last position -> must NOT steal ID.
        let r3 = tracker.update(&[Detection::new([70.0, 200.0, 120.0, 250.0], 0.85, CAR_CLS)]);
        assert_eq!(r3.len(), 1);
        assert_ne!(r3[0].tracker_id, tid_right);
    }

    #[test]
    fn test_occluded_by_large_12_frame_recovery() {
        use crate::detector::TRUCK_CLS;
        let mut tracker = CBIoUTracker::new(TrackerConfig::default());
        let r1 = tracker.update(&[Detection::new([200.0, 200.0, 240.0, 245.0], 0.85, CAR_CLS)]);
        let car_id = r1[0].tracker_id;
        let r2 = tracker.update(&[Detection::new([208.0, 200.0, 248.0, 245.0], 0.85, CAR_CLS)]);
        assert_eq!(r2[0].tracker_id, car_id);
        // Truck covers the car for 12 frames while moving slightly.
        for f in 0..12 {
            let tx = 180.0 + (f as f32) * 4.0;
            let truck = Detection::new([tx, 150.0, tx + 160.0, 310.0], 0.90, TRUCK_CLS);
            let _ = tracker.update(&[truck]);
        }
        // Car reappears with low-conf det near damped predicted position.
        let reappear = Detection::new([280.0, 200.0, 320.0, 245.0], 0.32, CAR_CLS);
        let truck = Detection::new([228.0, 150.0, 388.0, 310.0], 0.90, TRUCK_CLS);
        let r_rec = tracker.update(&[truck, reappear]);
        let found = r_rec.iter().find(|td| td.det.class_id == CAR_CLS).expect("car recovered");
        assert_eq!(found.tracker_id, car_id);
    }

    #[test]
    fn test_night_activation_boost_only_gates_new_tracks() {
        let mut tracker = CBIoUTracker::new(TrackerConfig {
            track_activation_threshold: 0.25,
            low_conf_activation_threshold: 0.35,
            high_conf_det_threshold: 0.50,
            low_conf_confirm_frames: 4,
            ..Default::default()
        });
        tracker.set_night_mode(true, 0.08);
        // 0.38 < 0.35 + 0.08 = 0.43 -> must NOT spawn unconfirmed track.
        let r1 = tracker.update(&[Detection::new([10.0, 10.0, 50.0, 60.0], 0.38, MOTOR_CLS)]);
        assert_eq!(r1[0].tracker_id, -1);
        assert!(tracker.tracks.is_empty());

        // Existing active track still matches a 0.38 det in Step 2.
        let r_hi = tracker.update(&[Detection::new([100.0, 100.0, 140.0, 150.0], 0.85, MOTOR_CLS)]);
        let tid = r_hi[0].tracker_id;
        assert!(tid > 0);
        let r_lo = tracker.update(&[Detection::new([102.0, 101.0, 142.0, 151.0], 0.38, MOTOR_CLS)]);
        assert_eq!(r_lo[0].tracker_id, tid);
    }

    #[test]
    fn test_cross_class_large_suv_cannot_steal_motor_id() {
        let mut tracker = CBIoUTracker::new(TrackerConfig::default());
        let r1 = tracker.update(&[Detection::new([200.0, 300.0, 260.0, 380.0], 0.85, MOTOR_CLS)]);
        let motor_id = r1[0].tracker_id;
        let r2 = tracker.update(&[Detection::new([212.0, 290.0, 272.0, 370.0], 0.85, MOTOR_CLS)]);
        assert_eq!(r2[0].tracker_id, motor_id);
        // Overlapping 20x larger SUV appears where motor was -> must NOT inherit motor_id.
        let r3 = tracker.update(&[Detection::new([120.0, 180.0, 440.0, 480.0], 0.90, CAR_CLS)]);
        assert_eq!(r3.len(), 1);
        assert_ne!(r3[0].tracker_id, motor_id);
    }

    #[test]
    fn test_opposite_direction_id_theft_blocked_even_with_overlap() {
        let mut tracker = CBIoUTracker::new(TrackerConfig::default());
        let mut mid = -1;
        for f in 0..4 {
            let x = 200.0 - (f as f32) * 14.0;
            let y = 500.0 + (f as f32) * 14.0;
            let r = tracker.update(&[Detection::new([x, y, x + 70.0, y + 80.0], 0.85, MOTOR_CLS)]);
            mid = r[0].tracker_id;
        }
        // Established down-left track; oncoming vehicle overlaps near last_cx/cy but moves up-right.
        let r_opp = tracker.update(&[Detection::new([185.0, 515.0, 295.0, 605.0], 0.85, CAR_CLS)]);
        assert_eq!(r_opp.len(), 1);
        assert_ne!(r_opp[0].tracker_id, mid);
    }

    #[test]
    fn test_rtsp_stall_0_8s_retains_motor_with_perspective_shrink() {
        let mut tracker = CBIoUTracker::new(TrackerConfig::default());
        let r1 = tracker.update_with_dt(&[Detection::new([100.0, 500.0, 190.0, 610.0], 0.85, MOTOR_CLS)], 0.04);
        let mid = r1[0].tracker_id;
        let r2 = tracker.update_with_dt(&[Detection::new([115.0, 488.0, 200.0, 595.0], 0.85, MOTOR_CLS)], 0.04);
        assert_eq!(r2[0].tracker_id, mid);
        // 0.8s RTSP stall: scooter moves up-right (~220px) and shrinks ~3.5x in perspective.
        let r3 = tracker.update_with_dt(&[Detection::new([320.0, 330.0, 370.0, 385.0], 0.85, MOTOR_CLS)], 0.80);
        assert_eq!(r3.len(), 1);
        assert_eq!(r3[0].tracker_id, mid);
    }

    #[test]
    fn test_large_truck_box_wobble_keeps_id() {
        use crate::detector::TRUCK_CLS;
        let mut tracker = CBIoUTracker::new(TrackerConfig::default());
        let mut tid = -1;
        for f in 0..3 {
            let x = 100.0 + (f as f32) * 12.0;
            let y = 200.0 - (f as f32) * 8.0;
            let r = tracker.update(&[Detection::new([x, y, x + 250.0, y + 230.0], 0.85, TRUCK_CLS)]);
            tid = r[0].tracker_id;
        }
        // Frame 4: 20px backward box-edge wobble on a 250x230 truck must not break ID.
        let r4 = tracker.update(&[Detection::new([104.0, 198.0, 354.0, 428.0], 0.80, TRUCK_CLS)]);
        assert_eq!(r4.len(), 1);
        assert_eq!(r4[0].tracker_id, tid);
    }

    #[test]
    fn test_high_conf_recovers_after_5_frame_smear_gap() {
        let mut tracker = CBIoUTracker::new(TrackerConfig::default());
        let r1 = tracker.update(&[Detection::new([200.0, 200.0, 245.0, 260.0], 0.85, MOTOR_CLS)]);
        let tid = r1[0].tracker_id;
        let r2 = tracker.update(&[Detection::new([204.0, 206.0, 249.0, 266.0], 0.82, MOTOR_CLS)]);
        assert_eq!(r2[0].tracker_id, tid);
        for _ in 0..5 {
            assert!(tracker.update(&[]).is_empty());
        }
        let r_rec = tracker.update(&[Detection::new([224.0, 236.0, 269.0, 296.0], 0.60, MOTOR_CLS)]);
        assert_eq!(r_rec.len(), 1);
        assert_eq!(r_rec[0].tracker_id, tid);
    }

    #[test]
    fn test_stationary_car_survives_low_conf_width_spike() {
        let mut tracker = CBIoUTracker::new(TrackerConfig::default());
        let mut tid = -1;
        for _ in 0..4 {
            let r = tracker.update(&[Detection::new([500.0, 160.0, 565.0, 258.0], 0.75, CAR_CLS)]);
            tid = r[0].tracker_id;
        }
        // Single noisy low-conf wide frame (like parked MPV #425 on 640x480 sub-stream).
        let r_noisy = tracker.update(&[Detection::new([455.0, 160.0, 566.0, 259.0], 0.32, CAR_CLS)]);
        assert_eq!(r_noisy[0].tracker_id, tid);
        // Normal frame returns immediately -> must retain same ID.
        let r_back = tracker.update(&[Detection::new([500.0, 161.0, 566.0, 257.0], 0.63, CAR_CLS)]);
        assert_eq!(r_back.len(), 1);
        assert_eq!(r_back[0].tracker_id, tid);
    }

    #[test]
    fn test_single_frame_canopy_blink_keeps_car_id() {
        let mut tracker = CBIoUTracker::new(TrackerConfig::default());
        let r1 = tracker.update(&[Detection::new([200.0, 128.0, 318.0, 289.0], 0.88, CAR_CLS)]);
        let tid = r1[0].tracker_id;
        let r2 = tracker.update(&[Detection::new([195.0, 139.0, 313.0, 300.0], 0.85, CAR_CLS)]);
        assert_eq!(r2[0].tracker_id, tid);
        // Single-frame canopy smear shrinks box from 118x161 down to 92x110 while moving down-left.
        let r_blink = tracker.update(&[Detection::new([204.0, 201.0, 296.0, 311.0], 0.60, CAR_CLS)]);
        assert_eq!(r_blink[0].tracker_id, tid);
        // Full box snaps back to 135x170 on the very next frame.
        let r_back = tracker.update(&[Detection::new([182.0, 155.0, 317.0, 325.0], 0.58, CAR_CLS)]);
        assert_eq!(r_back.len(), 1);
        assert_eq!(r_back[0].tracker_id, tid);
    }
}

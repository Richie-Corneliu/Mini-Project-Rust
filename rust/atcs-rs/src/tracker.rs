use crate::detector::{Detection, MOTOR_CLS, box_ioa, box_iou};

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
    w: f32,
    h: f32,
    vx: f32,
    vy: f32,
    vw: f32,
    vh: f32,
    time_since_update: usize,
    hits: usize,
}

impl Tracklet {
    fn from_box(xyxy: [f32; 4], tracker_id: i64) -> Self {
        let w = (xyxy[2] - xyxy[0]).max(1.0);
        let h = (xyxy[3] - xyxy[1]).max(1.0);
        let cx = xyxy[0] + w * 0.5;
        let cy = xyxy[1] + h * 0.5;
        Self {
            tracker_id,
            cx,
            cy,
            w,
            h,
            vx: 0.0,
            vy: 0.0,
            vw: 0.0,
            vh: 0.0,
            time_since_update: 0,
            hits: 1,
        }
    }

    fn predict(&mut self) {
        self.cx += self.vx;
        self.cy += self.vy;
        self.w = (self.w + self.vw).max(1.0);
        self.h = (self.h + self.vh).max(1.0);
        self.time_since_update += 1;
    }

    fn update(&mut self, xyxy: [f32; 4]) {
        let nw = (xyxy[2] - xyxy[0]).max(1.0);
        let nh = (xyxy[3] - xyxy[1]).max(1.0);
        let ncx = xyxy[0] + nw * 0.5;
        let ncy = xyxy[1] + nh * 0.5;

        let alpha = 0.7f32;
        let beta = 0.3f32;
        let dvx = ncx - self.cx;
        let dvy = ncy - self.cy;
        let dvw = nw - self.w;
        let dvh = nh - self.h;

        self.vx = alpha * self.vx + beta * dvx;
        self.vy = alpha * self.vy + beta * dvy;
        self.vw = alpha * self.vw + beta * dvw;
        self.vh = alpha * self.vh + beta * dvh;

        self.cx = ncx;
        self.cy = ncy;
        self.w = nw;
        self.h = nh;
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
}

impl CBIoUTracker {
    pub fn new(cfg: TrackerConfig) -> Self {
        Self {
            cfg,
            tracks: Vec::new(),
            next_id: 1,
            frame_id: 0,
        }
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
        self.frame_id += 1;
        for t in &mut self.tracks {
            t.predict();
        }

        if dets.is_empty() {
            let max_lost = self.cfg.lost_track_buffer;
            self.tracks
                .retain(|t| t.tracker_id >= 0 && t.time_since_update <= max_lost);
            return Vec::new();
        }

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
                    let tbox = self.tracks[ti].predicted_xyxy();
                    for (c, &di) in high_indices.iter().enumerate() {
                        let biou = buffered_iou(tbox, dets[di].xyxy, self.cfg.buffer_ratio_first);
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
            self.tracks[ti].update(dets[di].xyxy);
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

        // Step 2: Low-conf dets vs remaining active tracks (time_since_update <= 5, buffer_ratio_second)
        let remaining_active: Vec<usize> = unmatched_pool1
            .into_iter()
            .map(|r| confirmed_pool[r])
            .filter(|&ti| self.tracks[ti].time_since_update <= 5)
            .collect();

        let (matched2, _, unmatched_low2) = if remaining_active.is_empty() || low_indices.is_empty() {
            (
                Vec::new(),
                (0..remaining_active.len()).collect(),
                (0..low_indices.len()).collect(),
            )
        } else {
            let mut scores2 = vec![vec![0.0f32; low_indices.len()]; remaining_active.len()];
            for (r, &ti) in remaining_active.iter().enumerate() {
                let tbox = self.tracks[ti].predicted_xyxy();
                for (c, &di) in low_indices.iter().enumerate() {
                    scores2[r][c] =
                        buffered_iou(tbox, dets[di].xyxy, self.cfg.buffer_ratio_second);
                }
            }
            linear_sum_assignment_max_score(&scores2, self.cfg.minimum_iou_threshold_second_assoc)
        };

        for (r, c) in matched2 {
            let ti = remaining_active[r];
            let di = low_indices[c];
            self.tracks[ti].update(dets[di].xyxy);
            out.push(TrackedDetection {
                det: dets[di].clone(),
                tracker_id: self.tracks[ti].tracker_id,
            });
        }
        let mut remaining_low = Vec::new();
        for c in unmatched_low2 {
            let di = low_indices[c];
            if dets[di].confidence >= self.cfg.low_conf_activation_threshold {
                remaining_low.push(di);
            } else {
                out.push(TrackedDetection {
                    det: dets[di].clone(),
                    tracker_id: -1,
                });
            }
        }

        // Active-track overlap guard: drop unmatched dets overlapping confirmed tracks updated this frame
        let active_confirmed: Vec<([f32; 4], bool)> = out
            .iter()
            .filter(|td| td.tracker_id >= 0)
            .map(|td| {
                let is_motor = td.det.class_id == MOTOR_CLS || td.det.demoted_car;
                (td.det.xyxy, is_motor)
            })
            .collect();

        let overlaps_active_confirmed = |det: &Detection| -> bool {
            let det_is_motor = det.class_id == MOTOR_CLS || det.demoted_car;
            active_confirmed.iter().any(|&(abox, act_is_motor)| {
                let same_group = det_is_motor == act_is_motor;
                let motor_in_non_motor = det_is_motor && !act_is_motor;
                if !(same_group || motor_in_non_motor) {
                    return false;
                }
                box_iou(det.xyxy, abox) >= 0.38
                    || box_ioa(det.xyxy, abox) >= 0.62
                    || box_ioa(abox, det.xyxy) >= 0.62
            })
        };

        // Step 3: Remaining unmatched dets (high-conf + activatable low-conf) vs unconfirmed tracks
        let mut remaining_step3: Vec<usize> = unmatched_high1
            .iter()
            .map(|&c| high_indices[c])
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
                self.tracks[ti].update(dets[di].xyxy);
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
            if dets[di].confidence >= self.cfg.track_activation_threshold {
                let is_high = dets[di].confidence >= self.cfg.high_conf_det_threshold;
                let instant_id = if is_high {
                    self.frame_id == 1 || self.cfg.minimum_consecutive_frames <= 1
                } else {
                    self.cfg.low_conf_confirm_frames <= 1
                };
                let tid = if instant_id { self.allocate_id() } else { -1 };
                self.tracks.push(Tracklet::from_box(dets[di].xyxy, tid));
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
}

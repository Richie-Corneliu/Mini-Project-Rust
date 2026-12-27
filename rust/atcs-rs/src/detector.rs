use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

use anyhow::{Context, Result};
use half::f16;
use ort::ep;
use ort::session::Session;
use ort::session::builder::GraphOptimizationLevel;
use ort::value::{TensorElementType, TensorRef, ValueType};

use crate::config::{CanonicalZone, DetectorConfig};
use crate::zone_counter::{ZoneEntry, point_in_polygon};

pub const CAR_CLS: i64 = 2;
pub const MOTOR_CLS: i64 = 3;
pub const BUS_CLS: i64 = 5;
pub const TRUCK_CLS: i64 = 7;

pub const DEFAULT_TRUCK_MIN_AREA: f64 = 12000.0;
pub const DEFAULT_TRUCK_MIN_HEIGHT_RATIO: f64 = 0.070;
pub const DEFAULT_CAR_MIN_AREA: f64 = 3000.0;
pub const DEFAULT_BUS_MIN_AREA_RATIO: f64 = 0.75;
pub const DEFAULT_BUS_MIN_HEIGHT_RATIO_MULT: f64 = 0.85;
pub const DEFAULT_BUS_DEMOTE_CONF: f32 = 0.70;
pub const DEFAULT_SCALE_FAR: f64 = 0.42;
pub const DEFAULT_SCALE_NEAR: f64 = 1.95;
pub const MIN_PERSPECTIVE_SPAN_PX: f64 = 40.0;

#[derive(Debug, Clone)]
pub struct Detection {
    pub xyxy: [f32; 4],
    pub confidence: f32,
    pub class_id: i64,
    pub raw_class_id: i64,
    pub reclassified: bool,
    pub demoted_car: bool,
    pub perspective_heavy: bool,
    pub perspective_truck: bool,
    pub effective_truck_min_area: f32,
    pub effective_truck_min_height: f32,
    pub effective_bus_min_area: f32,
    pub effective_bus_min_height: f32,
}

impl Detection {
    pub fn new(xyxy: [f32; 4], confidence: f32, class_id: i64) -> Self {
        Self {
            xyxy,
            confidence,
            class_id,
            raw_class_id: class_id,
            reclassified: false,
            demoted_car: false,
            perspective_heavy: false,
            perspective_truck: false,
            effective_truck_min_area: 0.0,
            effective_truck_min_height: 0.0,
            effective_bus_min_area: 0.0,
            effective_bus_min_height: 0.0,
        }
    }

    pub fn area(&self) -> f32 {
        (self.xyxy[2] - self.xyxy[0]).max(0.0) * (self.xyxy[3] - self.xyxy[1]).max(0.0)
    }

    pub fn centroid(&self) -> (f64, f64) {
        (
            ((self.xyxy[0] + self.xyxy[2]) * 0.5) as f64,
            ((self.xyxy[1] + self.xyxy[3]) * 0.5) as f64,
        )
    }
}

pub fn class_priority(cls: i64) -> u8 {
    match cls {
        CAR_CLS | BUS_CLS | TRUCK_CLS => 2,
        MOTOR_CLS => 1,
        _ => 0,
    }
}

pub fn is_heavy_cls(cls: i64) -> bool {
    cls == BUS_CLS || cls == TRUCK_CLS
}

pub fn is_truck_cls(cls: i64) -> bool {
    is_heavy_cls(cls)
}

pub fn perspective_linear_scale_for_y(
    y: f64,
    far: Option<f64>,
    mid: Option<f64>,
    near: Option<f64>,
    scale_far: f64,
    scale_near: f64,
    perspective_scaling: bool,
) -> f64 {
    let (Some(far), Some(near)) = (far, near) else {
        return 1.0;
    };
    if !perspective_scaling || (near - far) < MIN_PERSPECTIVE_SPAN_PX {
        return 1.0;
    }
    let mid_raw = mid.unwrap_or(0.5 * (far + near));
    let y_mid = mid_raw.clamp(far + 1.0, near - 1.0);
    let lin_far = scale_far.max(0.04).sqrt();
    let lin_near = scale_near.max(0.04).sqrt();
    if y < far {
        // Soft extrapolation above horizon edge avoids over-shrinking far vehicles.
        (lin_far + ((y - far) / (y_mid - far)) * (1.0 - lin_far)).max(0.55 * lin_far)
    } else if y <= y_mid {
        let t = (y - far) / (y_mid - far);
        lin_far + t * (1.0 - lin_far)
    } else if y <= near {
        let t = (y - y_mid) / (near - y_mid);
        1.0 + t * (lin_near - 1.0)
    } else {
        lin_near
    }
}

pub fn perspective_scale_for_y(
    y: f64,
    far: Option<f64>,
    mid: Option<f64>,
    near: Option<f64>,
    scale_far: f64,
    scale_near: f64,
    perspective_scaling: bool,
) -> f64 {
    let lin = perspective_linear_scale_for_y(
        y,
        far,
        mid,
        near,
        scale_far,
        scale_near,
        perspective_scaling,
    );
    lin * lin
}

pub fn extract_polygon_y_bounds(zones: &[CanonicalZone]) -> (Option<f64>, Option<f64>) {
    let mut min_y: Option<f64> = None;
    let mut max_y: Option<f64> = None;
    for z in zones {
        let pts = if !z.polygon.is_empty() {
            &z.polygon
        } else {
            &z.points
        };
        for p in pts {
            let y = p[1] as f64;
            min_y = Some(min_y.map_or(y, |m| m.min(y)));
            max_y = Some(max_y.map_or(y, |m| m.max(y)));
        }
    }
    (min_y, max_y)
}

pub fn box_iou(a: [f32; 4], b: [f32; 4]) -> f32 {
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

pub fn box_ioa(inner: [f32; 4], outer: [f32; 4]) -> f32 {
    let ix1 = inner[0].max(outer[0]);
    let iy1 = inner[1].max(outer[1]);
    let ix2 = inner[2].min(outer[2]);
    let iy2 = inner[3].min(outer[3]);
    let inter = (ix2 - ix1).max(0.0) * (iy2 - iy1).max(0.0);
    if inter <= 0.0 {
        return 0.0;
    }
    let area_inner = (inner[2] - inner[0]).max(0.0) * (inner[3] - inner[1]).max(0.0);
    inter / area_inner.max(1e-6)
}

pub fn suppress_duplicates_and_nested(dets: Vec<Detection>, duplicate_iou: f32) -> Vec<Detection> {
    let n = dets.len();
    if n <= 1 {
        return dets;
    }

    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by(|&a, &b| {
        dets[b]
            .confidence
            .partial_cmp(&dets[a].confidence)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| {
                dets[b]
                    .area()
                    .partial_cmp(&dets[a].area())
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
    });

    let mut keep = vec![true; n];
    let same_iou_thr = duplicate_iou.min(0.45);

    // Pass A: Same-class NMS + sub-box containment
    for ai in 0..n {
        let i = order[ai];
        if !keep[i] {
            continue;
        }
        for bi in (ai + 1)..n {
            let j = order[bi];
            if !keep[j] || dets[i].class_id != dets[j].class_id {
                continue;
            }
            let iou = box_iou(dets[i].xyxy, dets[j].xyxy);
            let area_i = dets[i].area();
            let area_j = dets[j].area();
            let (smaller, larger) = if area_i <= area_j {
                (dets[i].xyxy, dets[j].xyxy)
            } else {
                (dets[j].xyxy, dets[i].xyxy)
            };
            let ioa = box_ioa(smaller, larger);
            let mut motor_vertical_split = false;
            if dets[i].class_id == MOTOR_CLS && ioa >= 0.25 {
                let a_min = area_i.min(area_j);
                let a_max = area_i.max(area_j).max(1.0);
                if a_min <= 0.68 * a_max {
                    let wi = (dets[i].xyxy[2] - dets[i].xyxy[0]).max(1.0);
                    let wj = (dets[j].xyxy[2] - dets[j].xyxy[0]).max(1.0);
                    let x_ov = (dets[i].xyxy[2].min(dets[j].xyxy[2])
                        - dets[i].xyxy[0].max(dets[j].xyxy[0]))
                    .max(0.0);
                    let u_w = (dets[i].xyxy[2].max(dets[j].xyxy[2])
                        - dets[i].xyxy[0].min(dets[j].xyxy[0]))
                    .max(1.0);
                    let u_h = (dets[i].xyxy[3].max(dets[j].xyxy[3])
                        - dets[i].xyxy[1].min(dets[j].xyxy[1]))
                    .max(1.0);
                    if x_ov / wi.min(wj) >= 0.60 && u_h / u_w <= 2.4 {
                        motor_vertical_split = true;
                    }
                }
            }
            if iou >= same_iou_thr || ioa >= 0.68 || motor_vertical_split {
                if ((dets[i].confidence - dets[j].confidence).abs() <= 0.15 || motor_vertical_split)
                    && area_j > area_i
                {
                    keep[i] = false;
                    break;
                } else {
                    keep[j] = false;
                }
            }
        }
    }

    // Pass B1: Cross-class NMS
    for ai in 0..n {
        let i = order[ai];
        if !keep[i] {
            continue;
        }
        for bi in (ai + 1)..n {
            let j = order[bi];
            if !keep[j] || dets[i].class_id == dets[j].class_id {
                continue;
            }
            if box_iou(dets[i].xyxy, dets[j].xyxy) < 0.45 {
                continue;
            }
            let pi = class_priority(dets[i].class_id);
            let pj = class_priority(dets[j].class_id);
            if dets[i].class_id == MOTOR_CLS
                && dets[i].confidence >= 0.65
                && dets[j].class_id == CAR_CLS
                && dets[j].confidence < 0.30
            {
                keep[j] = false;
            } else if dets[j].class_id == MOTOR_CLS
                && dets[j].confidence >= 0.65
                && dets[i].class_id == CAR_CLS
                && dets[i].confidence < 0.30
            {
                keep[i] = false;
                break;
            } else if pi < pj {
                keep[i] = false;
                break;
            } else if pj < pi {
                keep[j] = false;
            } else if (dets[i].confidence - dets[j].confidence).abs() <= 0.15
                && dets[j].area() > dets[i].area()
            {
                keep[i] = false;
                break;
            } else {
                keep[j] = false;
            }
        }
    }

    // Pass B2: Nested MOTOR (or demoted_car) inside CAR/TRUCK/BUS
    for mi in 0..n {
        if !keep[mi] || (dets[mi].class_id != MOTOR_CLS && !dets[mi].demoted_car) {
            continue;
        }
        let m = &dets[mi];
        let cx = 0.5 * (m.xyxy[0] + m.xyxy[2]);
        let cy = 0.5 * (m.xyxy[1] + m.xyxy[3]);
        for vi in 0..n {
            if vi == mi || !keep[vi] {
                continue;
            }
            let v = &dets[vi];
            if !(v.class_id == CAR_CLS || is_heavy_cls(v.class_id))
                || v.demoted_car
                || v.confidence < 0.30
            {
                continue;
            }
            let ioa = box_ioa(m.xyxy, v.xyxy);
            if !m.demoted_car && m.confidence >= 0.55 && ioa < 0.78 {
                continue;
            }
            let center_inside = cx >= v.xyxy[0] - 4.0
                && cx <= v.xyxy[2] + 4.0
                && cy >= v.xyxy[1] - 4.0
                && cy <= v.xyxy[3] + 4.0;
            let vh = (v.xyxy[3] - v.xyxy[1]).max(0.0);
            let not_in_front = m.xyxy[3] <= v.xyxy[3] + 0.08 * vh;
            if (ioa >= 0.55 && center_inside && not_in_front)
                || ioa >= 0.72
                || (m.demoted_car && ioa >= 0.40 && center_inside)
            {
                keep[mi] = false;
                break;
            }
        }
    }

    // Pass B3: Nested CAR inside TRUCK/BUS
    for ci in 0..n {
        if !keep[ci] || dets[ci].class_id != CAR_CLS || dets[ci].demoted_car {
            continue;
        }
        let c = &dets[ci];
        let c_area = c.area();
        let cx = 0.5 * (c.xyxy[0] + c.xyxy[2]);
        let cy = 0.5 * (c.xyxy[1] + c.xyxy[3]);
        for ti in 0..n {
            if ti == ci || !keep[ti] || !is_heavy_cls(dets[ti].class_id) {
                continue;
            }
            let t = &dets[ti];
            if c_area >= 0.45 * t.area() {
                continue;
            }
            let th = (t.xyxy[3] - t.xyxy[1]).max(0.0);
            let center_inside =
                cx >= t.xyxy[0] && cx <= t.xyxy[2] && cy >= t.xyxy[1] && cy <= t.xyxy[3];
            // Hard-delete only lower/front cab sub-boxes inside large trucks/buses.
            if box_ioa(c.xyxy, t.xyxy) >= 0.80
                && center_inside
                && c.xyxy[3] >= t.xyxy[1] + 0.35 * th
            {
                keep[ci] = false;
                break;
            }
        }
    }

    // Pass B4: Nested BUS <-> TRUCK suppression
    for i in 0..n {
        if !keep[i] || !is_heavy_cls(dets[i].class_id) {
            continue;
        }
        for j in (i + 1)..n {
            if !keep[j] || !is_heavy_cls(dets[j].class_id) || dets[i].class_id == dets[j].class_id {
                continue;
            }
            let area_i = dets[i].area();
            let area_j = dets[j].area();
            let (smaller_idx, larger_idx) = if area_i < area_j {
                (i, j)
            } else if area_j < area_i {
                (j, i)
            } else {
                continue;
            };
            if dets[smaller_idx].area() < 0.85 * dets[larger_idx].area()
                && box_ioa(dets[smaller_idx].xyxy, dets[larger_idx].xyxy) >= 0.70
            {
                keep[smaller_idx] = false;
                if smaller_idx == i {
                    break;
                }
            }
        }
    }

    dets.into_iter()
        .enumerate()
        .filter_map(|(i, d)| if keep[i] { Some(d) } else { None })
        .collect()
}

pub fn cross_class_nms(dets: Vec<Detection>, duplicate_iou: f32) -> Vec<Detection> {
    let n = dets.len();
    if n <= 1 {
        return dets;
    }
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by(|&a, &b| {
        dets[b]
            .area()
            .partial_cmp(&dets[a].area())
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    let mut keep = vec![true; n];
    for ai in 0..n {
        let i = order[ai];
        if !keep[i] {
            continue;
        }
        for bi in (ai + 1)..n {
            let j = order[bi];
            if !keep[j] {
                continue;
            }
            if box_iou(dets[i].xyxy, dets[j].xyxy) < duplicate_iou {
                continue;
            }
            if class_priority(dets[i].class_id) < class_priority(dets[j].class_id) {
                keep[i] = false;
                break;
            } else {
                keep[j] = false;
            }
        }
    }

    dets.into_iter()
        .enumerate()
        .filter_map(|(i, d)| if keep[i] { Some(d) } else { None })
        .collect()
}

#[derive(Debug, Clone, Copy, Default)]
pub struct SizeHeuristicParams {
    pub truck_min_area: f64,
    pub car_min_area: f64,
    pub truck_min_height_ratio: f64,
    pub bus_min_area: Option<f64>,
    pub bus_min_height_ratio: Option<f64>,
    pub bus_demote_conf: Option<f32>,
    pub frame_height: Option<u32>,
    pub perspective_scaling: bool,
    pub scale_far: f64,
    pub scale_near: f64,
}

pub fn apply_size_heuristics(
    dets: Vec<Detection>,
    truck_min_area: f64,
    car_min_area: f64,
    truck_min_height_ratio: f64,
    frame_height: Option<u32>,
    zones: &[CanonicalZone],
    perspective_scaling: bool,
    scale_far: f64,
    scale_near: f64,
) -> Vec<Detection> {
    let params = SizeHeuristicParams {
        truck_min_area,
        car_min_area,
        truck_min_height_ratio,
        bus_min_area: None,
        bus_min_height_ratio: None,
        bus_demote_conf: None,
        frame_height,
        perspective_scaling,
        scale_far,
        scale_near,
    };
    apply_size_heuristics_with_params(dets, &params, zones)
}

pub fn apply_size_heuristics_with_params(
    mut dets: Vec<Detection>,
    params: &SizeHeuristicParams,
    zones: &[CanonicalZone],
) -> Vec<Detection> {
    if dets.is_empty() {
        return dets;
    }
    let base_truck_h = match params.frame_height {
        Some(h) if h > 0 && params.truck_min_height_ratio > 0.0 => {
            (h as f64) * params.truck_min_height_ratio
        }
        _ => 0.0,
    };
    let base_bus_area = params
        .bus_min_area
        .unwrap_or(params.truck_min_area * DEFAULT_BUS_MIN_AREA_RATIO);
    let base_bus_h = match params.frame_height {
        Some(h) if h > 0 => {
            let r = params
                .bus_min_height_ratio
                .unwrap_or(params.truck_min_height_ratio * DEFAULT_BUS_MIN_HEIGHT_RATIO_MULT);
            if r > 0.0 {
                (h as f64) * r
            } else {
                0.0
            }
        }
        _ => 0.0,
    };
    let bus_conf_thr = params.bus_demote_conf.unwrap_or(DEFAULT_BUS_DEMOTE_CONF);
    if params.truck_min_area <= 0.0
        && params.car_min_area <= 0.0
        && base_truck_h <= 0.0
        && base_bus_area <= 0.0
        && base_bus_h <= 0.0
    {
        return dets;
    }

    let (far, near) = extract_polygon_y_bounds(zones);
    let mid = match (far, near) {
        (Some(f), Some(n)) => Some(0.5 * (f + n)),
        _ => None,
    };
    let persp_active = params.perspective_scaling
        && far.is_some()
        && near.is_some()
        && (near.unwrap() - far.unwrap()) >= MIN_PERSPECTIVE_SPAN_PX;

    for det in &mut dets {
        let y2 = det.xyxy[3] as f64;
        let lin = if persp_active {
            perspective_linear_scale_for_y(
                y2,
                far,
                mid,
                near,
                params.scale_far,
                params.scale_near,
                true,
            )
        } else {
            1.0
        };
        let area_scale = lin * lin;
        let eff_truck_area = params.truck_min_area * area_scale;
        let eff_car_area = params.car_min_area * area_scale;
        let eff_truck_h = base_truck_h * lin;
        let eff_bus_area = base_bus_area * area_scale;
        let eff_bus_h = base_bus_h * lin;

        let w = (det.xyxy[2] - det.xyxy[0]).max(0.0) as f64;
        let h = (det.xyxy[3] - det.xyxy[1]).max(0.0) as f64;
        let area = w * h;

        // 1. Car sweep first (confidence-gated to protect clear far cars)
        if det.class_id == CAR_CLS
            && eff_car_area > 0.0
            && area < eff_car_area
            && (det.confidence < 0.72 || area < 0.45 * eff_car_area)
        {
            det.class_id = MOTOR_CLS;
            det.demoted_car = true;
        }
        // 2. Truck/bus sweep second (softer gate for BUS than TRUCK pickup sweep)
        let demote_truck = if det.class_id == BUS_CLS {
            ((eff_bus_area > 0.0 && area < eff_bus_area) || (eff_bus_h > 0.0 && h < eff_bus_h))
                && det.confidence < bus_conf_thr
        } else if det.class_id == TRUCK_CLS {
            (eff_truck_area > 0.0 && area < eff_truck_area)
                || (eff_truck_h > 0.0 && h < eff_truck_h)
        } else {
            false
        };
        if demote_truck {
            det.class_id = CAR_CLS;
            det.reclassified = true;
        }

        det.effective_truck_min_area = eff_truck_area as f32;
        det.effective_truck_min_height = eff_truck_h as f32;
        det.effective_bus_min_area = eff_bus_area as f32;
        det.effective_bus_min_height = eff_bus_h as f32;
        if persp_active && is_heavy_cls(det.class_id) {
            det.perspective_heavy = true;
            det.perspective_truck = true;
        }
    }

    dets
}

/// Bilinear resize RGB24 -> NCHW float32 normalized to [0.0, 1.0], reusing `out`.
pub fn resize_rgb_bilinear_into(
    rgb: &[u8],
    src_w: u32,
    src_h: u32,
    dst_w: u32,
    dst_h: u32,
    out: &mut Vec<f32>,
) {
    let dw = dst_w as usize;
    let dh = dst_h as usize;
    let sw = src_w as usize;
    let sh = src_h as usize;
    let plane = dw * dh;
    let total = 3 * plane;
    if out.len() != total {
        out.resize(total, 0.0f32);
    }
    if sw == 0 || sh == 0 || dw == 0 || dh == 0 || rgb.len() < sw * sh * 3 {
        out.fill(0.0);
        return;
    }

    let (r_plane, rest) = out.split_at_mut(plane);
    let (g_plane, b_plane) = rest.split_at_mut(plane);

    let scale_x = sw as f32 / dw as f32;
    let scale_y = sh as f32 / dh as f32;
    let inv255 = 1.0f32 / 255.0;
    let src_stride = sw * 3;

    // Exact fast path for 2:1 horizontal downsampling (e.g. 1280x720 -> 640x640):
    // wx0 == wx == 0.5 for every output column. Unroll 4 output pixels per iteration
    // (24 source bytes -> 4 contiguous f32 stores per plane) for clean auto-vectorization.
    if sw == 2 * dw {
        let half_inv255 = 0.5f32 * inv255;
        let full_chunks = dw / 4;
        for dy in 0..dh {
            let sy = ((dy as f32 + 0.5) * scale_y - 0.5).clamp(0.0, (sh - 1) as f32);
            let y0 = sy.floor() as usize;
            let y1 = (y0 + 1).min(sh - 1);
            let wy = sy - y0 as f32;
            let wy0_h = (1.0 - wy) * half_inv255;
            let wy1_h = wy * half_inv255;

            let row0 = &rgb[y0 * src_stride..(y0 + 1) * src_stride];
            let row1 = &rgb[y1 * src_stride..(y1 + 1) * src_stride];
            let r_row = &mut r_plane[dy * dw..(dy + 1) * dw];
            let g_row = &mut g_plane[dy * dw..(dy + 1) * dw];
            let b_row = &mut b_plane[dy * dw..(dy + 1) * dw];

            let mut si = 0usize;
            for c in 0..full_chunks {
                let s0 = &row0[si..si + 24];
                let s1 = &row1[si..si + 24];
                let di = c * 4;
                let rd = &mut r_row[di..di + 4];
                let gd = &mut g_row[di..di + 4];
                let bd = &mut b_row[di..di + 4];

                rd[0] = (s0[0] as u32 + s0[3] as u32) as f32 * wy0_h + (s1[0] as u32 + s1[3] as u32) as f32 * wy1_h;
                rd[1] = (s0[6] as u32 + s0[9] as u32) as f32 * wy0_h + (s1[6] as u32 + s1[9] as u32) as f32 * wy1_h;
                rd[2] = (s0[12] as u32 + s0[15] as u32) as f32 * wy0_h + (s1[12] as u32 + s1[15] as u32) as f32 * wy1_h;
                rd[3] = (s0[18] as u32 + s0[21] as u32) as f32 * wy0_h + (s1[18] as u32 + s1[21] as u32) as f32 * wy1_h;

                gd[0] = (s0[1] as u32 + s0[4] as u32) as f32 * wy0_h + (s1[1] as u32 + s1[4] as u32) as f32 * wy1_h;
                gd[1] = (s0[7] as u32 + s0[10] as u32) as f32 * wy0_h + (s1[7] as u32 + s1[10] as u32) as f32 * wy1_h;
                gd[2] = (s0[13] as u32 + s0[16] as u32) as f32 * wy0_h + (s1[13] as u32 + s1[16] as u32) as f32 * wy1_h;
                gd[3] = (s0[19] as u32 + s0[22] as u32) as f32 * wy0_h + (s1[19] as u32 + s1[22] as u32) as f32 * wy1_h;

                bd[0] = (s0[2] as u32 + s0[5] as u32) as f32 * wy0_h + (s1[2] as u32 + s1[5] as u32) as f32 * wy1_h;
                bd[1] = (s0[8] as u32 + s0[11] as u32) as f32 * wy0_h + (s1[8] as u32 + s1[11] as u32) as f32 * wy1_h;
                bd[2] = (s0[14] as u32 + s0[17] as u32) as f32 * wy0_h + (s1[14] as u32 + s1[17] as u32) as f32 * wy1_h;
                bd[3] = (s0[20] as u32 + s0[23] as u32) as f32 * wy0_h + (s1[20] as u32 + s1[23] as u32) as f32 * wy1_h;
                si += 24;
            }
            for dx in (full_chunks * 4)..dw {
                let off = dx * 6;
                let p0 = &row0[off..off + 6];
                let p1 = &row1[off..off + 6];
                r_row[dx] = (p0[0] as u32 + p0[3] as u32) as f32 * wy0_h + (p1[0] as u32 + p1[3] as u32) as f32 * wy1_h;
                g_row[dx] = (p0[1] as u32 + p0[4] as u32) as f32 * wy0_h + (p1[1] as u32 + p1[4] as u32) as f32 * wy1_h;
                b_row[dx] = (p0[2] as u32 + p0[5] as u32) as f32 * wy0_h + (p1[2] as u32 + p1[5] as u32) as f32 * wy1_h;
            }
        }
        return;
    }

    let x_lut: Vec<(usize, usize, f32, f32)> = (0..dw)
        .map(|dx| {
            let sx = ((dx as f32 + 0.5) * scale_x - 0.5).clamp(0.0, (sw - 1) as f32);
            let x0 = sx.floor() as usize;
            let x1 = (x0 + 1).min(sw - 1);
            let wx = sx - x0 as f32;
            (x0 * 3, x1 * 3, 1.0 - wx, wx)
        })
        .collect();

    for dy in 0..dh {
        let sy = ((dy as f32 + 0.5) * scale_y - 0.5).clamp(0.0, (sh - 1) as f32);
        let y0 = sy.floor() as usize;
        let y1 = (y0 + 1).min(sh - 1);
        let wy = sy - y0 as f32;
        let wy0_s = (1.0 - wy) * inv255;
        let wy1_s = wy * inv255;

        let row0 = &rgb[y0 * src_stride..(y0 + 1) * src_stride];
        let row1 = &rgb[y1 * src_stride..(y1 + 1) * src_stride];
        let r_row = &mut r_plane[dy * dw..(dy + 1) * dw];
        let g_row = &mut g_plane[dy * dw..(dy + 1) * dw];
        let b_row = &mut b_plane[dy * dw..(dy + 1) * dw];

        for ((&(i0, i1, wx0, wx), r_dst), (g_dst, b_dst)) in x_lut
            .iter()
            .zip(r_row.iter_mut())
            .zip(g_row.iter_mut().zip(b_row.iter_mut()))
        {
            let r0 = row0[i0] as f32 * wx0 + row0[i1] as f32 * wx;
            let g0 = row0[i0 + 1] as f32 * wx0 + row0[i1 + 1] as f32 * wx;
            let b0 = row0[i0 + 2] as f32 * wx0 + row0[i1 + 2] as f32 * wx;
            let r1 = row1[i0] as f32 * wx0 + row1[i1] as f32 * wx;
            let g1 = row1[i0 + 1] as f32 * wx0 + row1[i1 + 1] as f32 * wx;
            let b1 = row1[i0 + 2] as f32 * wx0 + row1[i1 + 2] as f32 * wx;
            *r_dst = r0 * wy0_s + r1 * wy1_s;
            *g_dst = g0 * wy0_s + g1 * wy1_s;
            *b_dst = b0 * wy0_s + b1 * wy1_s;
        }
    }
}

pub fn build_night_tonemap_lut() -> [f32; 256] {
    let mut lut = [0.0f32; 256];
    for (i, slot) in lut.iter_mut().enumerate() {
        let x = i as f32 / 255.0;
        // Shadow lift with soft highlight roll-off to preserve dark vehicle edges.
        let lifted = x.powf(0.72);
        *slot = (lifted / (0.80 + 0.20 * lifted)).clamp(0.0, 1.0);
    }
    lut
}

pub fn resize_rgb_bilinear_into_with_lut(
    rgb: &[u8],
    src_w: u32,
    src_h: u32,
    dst_w: u32,
    dst_h: u32,
    lut: Option<&[f32; 256]>,
    out: &mut Vec<f32>,
) {
    let Some(lut) = lut else {
        resize_rgb_bilinear_into(rgb, src_w, src_h, dst_w, dst_h, out);
        return;
    };
    let dw = dst_w as usize;
    let dh = dst_h as usize;
    let sw = src_w as usize;
    let sh = src_h as usize;
    let plane = dw * dh;
    let total = 3 * plane;
    if out.len() != total {
        out.resize(total, 0.0f32);
    }
    if sw == 0 || sh == 0 || dw == 0 || dh == 0 || rgb.len() < sw * sh * 3 {
        out.fill(0.0);
        return;
    }

    let (r_plane, rest) = out.split_at_mut(plane);
    let (g_plane, b_plane) = rest.split_at_mut(plane);
    let scale_x = sw as f32 / dw as f32;
    let scale_y = sh as f32 / dh as f32;
    let src_stride = sw * 3;

    let x_lut: Vec<(usize, usize, f32, f32)> = (0..dw)
        .map(|dx| {
            let sx = ((dx as f32 + 0.5) * scale_x - 0.5).clamp(0.0, (sw - 1) as f32);
            let x0 = sx.floor() as usize;
            let x1 = (x0 + 1).min(sw - 1);
            let wx = sx - x0 as f32;
            (x0 * 3, x1 * 3, 1.0 - wx, wx)
        })
        .collect();

    for dy in 0..dh {
        let sy = ((dy as f32 + 0.5) * scale_y - 0.5).clamp(0.0, (sh - 1) as f32);
        let y0 = sy.floor() as usize;
        let y1 = (y0 + 1).min(sh - 1);
        let wy = sy - y0 as f32;
        let wy0 = 1.0 - wy;
        let row0 = &rgb[y0 * src_stride..(y0 + 1) * src_stride];
        let row1 = &rgb[y1 * src_stride..(y1 + 1) * src_stride];
        let r_row = &mut r_plane[dy * dw..(dy + 1) * dw];
        let g_row = &mut g_plane[dy * dw..(dy + 1) * dw];
        let b_row = &mut b_plane[dy * dw..(dy + 1) * dw];

        for ((&(i0, i1, wx0, wx), r_dst), (g_dst, b_dst)) in x_lut
            .iter()
            .zip(r_row.iter_mut())
            .zip(g_row.iter_mut().zip(b_row.iter_mut()))
        {
            let r0 = lut[row0[i0] as usize] * wx0 + lut[row0[i1] as usize] * wx;
            let g0 = lut[row0[i0 + 1] as usize] * wx0 + lut[row0[i1 + 1] as usize] * wx;
            let b0 = lut[row0[i0 + 2] as usize] * wx0 + lut[row0[i1 + 2] as usize] * wx;
            let r1 = lut[row1[i0] as usize] * wx0 + lut[row1[i1] as usize] * wx;
            let g1 = lut[row1[i0 + 1] as usize] * wx0 + lut[row1[i1 + 1] as usize] * wx;
            let b1 = lut[row1[i0 + 2] as usize] * wx0 + lut[row1[i1 + 2] as usize] * wx;
            *r_dst = r0 * wy0 + r1 * wy;
            *g_dst = g0 * wy0 + g1 * wy;
            *b_dst = b0 * wy0 + b1 * wy;
        }
    }
}

#[derive(Debug, Clone)]
pub struct SceneLightingState {
    pub mode: String,
    pub luma_enter: f32,
    pub luma_exit: f32,
    pub ema_luma: f32,
    pub is_night: bool,
    initialized: bool,
}

impl SceneLightingState {
    pub fn new(mode: &str, luma_enter: f32, luma_exit: f32) -> Self {
        let m = mode.trim().to_ascii_lowercase();
        let is_night = m == "on";
        Self {
            mode: m,
            luma_enter,
            luma_exit: luma_exit.max(luma_enter),
            ema_luma: 128.0,
            is_night,
            initialized: false,
        }
    }

    pub fn update(&mut self, rgb: &[u8], w: u32, h: u32) -> bool {
        let sample = sample_mean_luma_stride16(rgb, w, h);
        if !self.initialized {
            self.ema_luma = sample;
            self.initialized = true;
            if self.mode == "auto" {
                self.is_night = sample < self.luma_enter;
            }
        } else {
            self.ema_luma = self.ema_luma * 0.98 + sample * 0.02;
        }
        match self.mode.as_str() {
            "on" => self.is_night = true,
            "off" => self.is_night = false,
            _ => {
                if !self.is_night && self.ema_luma < self.luma_enter {
                    self.is_night = true;
                } else if self.is_night && self.ema_luma > self.luma_exit {
                    self.is_night = false;
                }
            }
        }
        self.is_night
    }
}

pub fn sample_mean_luma_stride16(rgb: &[u8], w: u32, h: u32) -> f32 {
    let sw = w as usize;
    let sh = h as usize;
    if sw == 0 || sh == 0 || rgb.len() < sw * sh * 3 {
        return 128.0;
    }
    let stride = sw * 3;
    let mut sum = 0.0f64;
    let mut count = 0u64;
    for y in (0..sh).step_by(16) {
        let row = &rgb[y * stride..(y + 1) * stride];
        for x in (0..sw).step_by(16) {
            let i = x * 3;
            sum += 0.299 * row[i] as f64 + 0.587 * row[i + 1] as f64 + 0.114 * row[i + 2] as f64;
            count += 1;
        }
    }
    if count == 0 { 128.0 } else { (sum / count as f64) as f32 }
}

struct PatchStats {
    mean_luma: f32,
    std_luma: f32,
    sat_frac: f32,
    edge_mean: f32,
    inner_mean: f32,
    outer_mean: f32,
    inner_sat_frac: f32,
}

fn sample_patch_8x8(rgb: &[u8], w: u32, h: u32, xyxy: [f32; 4]) -> PatchStats {
    let sw = w as usize;
    let sh = h as usize;
    let mut grid = [0.0f32; 64];
    if sw == 0 || sh == 0 || rgb.len() < sw * sh * 3 {
        return PatchStats {
            mean_luma: 0.0,
            std_luma: 0.0,
            sat_frac: 0.0,
            edge_mean: 0.0,
            inner_mean: 0.0,
            outer_mean: 0.0,
            inner_sat_frac: 0.0,
        };
    }
    let x1 = xyxy[0].clamp(0.0, (sw - 1) as f32);
    let y1 = xyxy[1].clamp(0.0, (sh - 1) as f32);
    let x2 = xyxy[2].clamp(x1, (sw - 1) as f32);
    let y2 = xyxy[3].clamp(y1, (sh - 1) as f32);
    let bw = (x2 - x1).max(1.0);
    let bh = (y2 - y1).max(1.0);
    let stride = sw * 3;

    let mut sum = 0.0f32;
    let mut sat = 0u32;
    let mut inner_sum = 0.0f32;
    let mut inner_sat = 0u32;
    let mut outer_sum = 0.0f32;

    for gy in 0..8 {
        let py = (y1 + (gy as f32 + 0.5) * bh / 8.0).round() as usize;
        let py = py.min(sh - 1);
        for gx in 0..8 {
            let px = (x1 + (gx as f32 + 0.5) * bw / 8.0).round() as usize;
            let px = px.min(sw - 1);
            let idx = py * stride + px * 3;
            let luma = 0.299 * rgb[idx] as f32
                + 0.587 * rgb[idx + 1] as f32
                + 0.114 * rgb[idx + 2] as f32;
            grid[gy * 8 + gx] = luma;
            sum += luma;
            let is_sat = luma >= 230.0;
            if is_sat {
                sat += 1;
            }
            if (2..=5).contains(&gx) && (2..=5).contains(&gy) {
                inner_sum += luma;
                if is_sat {
                    inner_sat += 1;
                }
            } else {
                outer_sum += luma;
            }
        }
    }

    let mean_luma = sum / 64.0;
    let var = grid.iter().map(|&l| (l - mean_luma) * (l - mean_luma)).sum::<f32>() / 64.0;
    let mut edge_sum = 0.0f32;
    let mut edge_cnt = 0u32;
    for gy in 0..8 {
        for gx in 0..8 {
            let cur = grid[gy * 8 + gx];
            if gx + 1 < 8 {
                edge_sum += (cur - grid[gy * 8 + gx + 1]).abs();
                edge_cnt += 1;
            }
            if gy + 1 < 8 {
                edge_sum += (cur - grid[(gy + 1) * 8 + gx]).abs();
                edge_cnt += 1;
            }
        }
    }

    PatchStats {
        mean_luma,
        std_luma: var.sqrt(),
        sat_frac: sat as f32 / 64.0,
        edge_mean: edge_sum / edge_cnt.max(1) as f32,
        inner_mean: inner_sum / 16.0,
        outer_mean: outer_sum / 48.0,
        inner_sat_frac: inner_sat as f32 / 16.0,
    }
}

fn is_road_glare_ahead(det: &Detection, anchors: &[&Detection], zones: &[ZoneEntry]) -> bool {
    let (cx, cy) = det.centroid();
    let cand_area = det.area();
    for anc in anchors {
        if anc.confidence < 0.55 || cand_area > 0.75 * anc.area() {
            continue;
        }
        let (acx, acy) = anc.centroid();
        let aw = (anc.xyxy[2] - anc.xyxy[0]).max(30.0) as f64;
        let ah = (anc.xyxy[3] - anc.xyxy[1]).max(40.0) as f64;
        let vx = cx - acx;
        let vy = cy - acy;
        let dist = vx.hypot(vy);
        if dist <= 5.0 || dist > 2.2 * ah {
            continue;
        }
        for z in zones {
            if z.dir_vecs.is_empty() || !point_in_polygon((acx, acy), &z.polygon) {
                continue;
            }
            for &(dx, dy) in &z.dir_vecs {
                let cos_a = (vx * dx + vy * dy) / dist;
                let lat = (vx * -dy + vy * dx).abs();
                if cos_a >= 0.80 && lat <= 0.65 * aw {
                    return true;
                }
            }
        }
    }
    false
}

fn is_twin_headlight_motor_split(det: &Detection, anchors: &[&Detection]) -> bool {
    if det.class_id != MOTOR_CLS && !det.demoted_car {
        return false;
    }
    let cand_area = det.area();
    anchors.iter().any(|anc| {
        anc.class_id == CAR_CLS
            && !anc.demoted_car
            && anc.confidence >= 0.50
            && cand_area <= 0.55 * anc.area()
            && (box_ioa(det.xyxy, anc.xyxy) >= 0.35 || box_iou(det.xyxy, anc.xyxy) >= 0.20)
    })
}

pub fn filter_night_glare(
    dets: Vec<Detection>,
    rgb: &[u8],
    w: u32,
    h: u32,
    zones: &[ZoneEntry],
) -> (Vec<Detection>, u64) {
    if dets.is_empty() || w == 0 || h == 0 || rgb.len() < (w as usize) * (h as usize) * 3 {
        return (dets, 0);
    }
    let anchors: Vec<&Detection> = dets.iter().filter(|d| d.confidence >= 0.50).collect();
    let mut keep = Vec::with_capacity(dets.len());
    let mut dropped = 0u64;

    for det in &dets {
        if det.confidence >= 0.50 {
            keep.push(det.clone());
            continue;
        }
        let s = sample_patch_8x8(rgb, w, h, det.xyxy);
        let pure_bloom = (s.mean_luma >= 200.0 && s.std_luma < 35.0)
            || (s.sat_frac >= 0.25 && s.edge_mean < 38.0)
            || (s.inner_sat_frac >= 0.40 && s.outer_mean < s.inner_mean * 0.72);
        let bright_reflection = s.mean_luma >= 120.0 || s.sat_frac >= 0.12;
        let drop = pure_bloom
            || (bright_reflection && is_road_glare_ahead(det, &anchors, zones))
            || ((s.sat_frac >= 0.12 || s.mean_luma >= 140.0)
                && is_twin_headlight_motor_split(det, &anchors));
        if drop {
            dropped += 1;
        } else {
            keep.push(det.clone());
        }
    }
    (keep, dropped)
}

/// Bilinear resize RGB24 -> NCHW float32 normalized to [0.0, 1.0].
pub fn resize_rgb_bilinear(
    rgb: &[u8],
    src_w: u32,
    src_h: u32,
    dst_w: u32,
    dst_h: u32,
) -> Vec<f32> {
    let mut out = Vec::new();
    resize_rgb_bilinear_into(rgb, src_w, src_h, dst_w, dst_h, &mut out);
    out
}

pub fn prepend_venv_cuda_to_path(project_root: &Path) {
    let mut extra_dirs: Vec<PathBuf> = Vec::new();
    let torch_lib = project_root
        .join(".venv")
        .join("Lib")
        .join("site-packages")
        .join("torch")
        .join("lib");
    if torch_lib.is_dir() {
        extra_dirs.push(torch_lib.clone());
    }
    let ort_lib = project_root
        .join("rust")
        .join("atcs-rs")
        .join("ort-cuda12")
        .join("lib");
    if ort_lib.is_dir() {
        extra_dirs.push(ort_lib.clone());
    }
    if !extra_dirs.is_empty() {
        let current = std::env::var_os("PATH").unwrap_or_default();
        let current_str = current.to_string_lossy().to_string();
        let mut prefix = Vec::new();
        for d in extra_dirs {
            let s = d.to_string_lossy().to_string();
            if !current_str.contains(&s) {
                prefix.push(s);
            }
        }
        if !prefix.is_empty() {
            let new_path = format!("{};{current_str}", prefix.join(";"));
            // SAFETY: called once during startup before spawning inference threads.
            unsafe {
                std::env::set_var("PATH", new_path);
            }
        }
    }
    if torch_lib.is_dir() {
        for dll in [
            "cudart64_12.dll",
            "cublasLt64_12.dll",
            "cublas64_12.dll",
            "cufft64_11.dll",
            "curand64_10.dll",
            "nvrtc64_120_0.dll",
        ] {
            let p = torch_lib.join(dll);
            if p.is_file() {
                let _ = ort::util::preload_dylib(&p);
            }
        }
        let _ = ep::cuda::preload_dylibs(None, Some(&torch_lib));
    }
    if ort_lib.is_dir() {
        // Do not eagerly preload nvinfer_builder_resource_10.dll (~1.8 GB):
        // TensorRT loads it on demand only when compiling an uncached engine.
        for dll in [
            "nvinfer_10.dll",
            "nvinfer_plugin_10.dll",
            "nvonnxparser_10.dll",
        ] {
            let p = ort_lib.join(dll);
            if p.is_file() {
                let _ = ort::util::preload_dylib(&p);
            }
        }
    }
}

fn resolve_ort_dll(project_root: &Path) -> Option<PathBuf> {
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let beside = dir.join("onnxruntime.dll");
        if beside.is_file() {
            return Some(beside);
        }
    }
    let bundled = project_root
        .join("rust")
        .join("atcs-rs")
        .join("ort-cuda12")
        .join("lib")
        .join("onnxruntime.dll");
    if bundled.is_file() {
        return Some(bundled);
    }
    None
}

pub fn trt_cache_dir_for_model(project_root: &Path, model_path: &Path) -> PathBuf {
    let stem = model_path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("default");
    project_root
        .join("rust")
        .join("atcs-rs")
        .join("trt_cache")
        .join(stem)
}

pub fn resolve_onnx_model_path(project_root: &Path, configured: &str) -> Result<PathBuf> {
    let env_val = std::env::var("ATCS_MODEL_PATH").ok();
    resolve_onnx_model_path_with_env(project_root, configured, env_val.as_deref())
}

pub fn resolve_onnx_model_path_with_env(
    project_root: &Path,
    configured: &str,
    env_model_path: Option<&str>,
) -> Result<PathBuf> {
    if let Some(raw) = env_model_path {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            let p = PathBuf::from(trimmed);
            let p = if p.is_absolute() { p } else { project_root.join(p) };
            if p.exists()
                && p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("onnx"))
            {
                return Ok(p);
            }
        }
    }
    let banyumas = project_root
        .join("rust")
        .join("atcs-rs")
        .join("models")
        .join("rtdetr-banyumas.onnx");
    if banyumas.exists() {
        return Ok(banyumas);
    }
    let direct = project_root.join(configured);
    if direct.exists() && configured.ends_with(".onnx") {
        return Ok(direct);
    }
    // Prefer FP32 ONNX for CUDA EP because RT-DETR's 18 GridSample ops lack FP16 CUDA
    // kernels in ORT (FP16 ONNX falls back to CPU/Cast and is 3x slower).
    for cand in ["rtdetr-l.onnx", "rtdetr-l.fp16.onnx"] {
        let p = project_root.join(cand);
        if p.exists() {
            return Ok(p);
        }
    }
    anyhow::bail!(
        "No ONNX model found in {} (checked ATCS_MODEL_PATH, rust/atcs-rs/models/rtdetr-banyumas.onnx, {configured}, rtdetr-l.onnx, rtdetr-l.fp16.onnx)",
        project_root.display()
    )
}

#[derive(Debug, Clone, Copy)]
enum GpuBackend {
    TensorRt,
    Cuda,
    DirectMl,
    Cpu,
}

impl GpuBackend {
    fn label(self) -> &'static str {
        match self {
            Self::TensorRt => "TensorrtExecutionProvider",
            Self::Cuda => "CUDAExecutionProvider",
            Self::DirectMl => "DmlExecutionProvider",
            Self::Cpu => "CPUExecutionProvider",
        }
    }
}

pub struct PreparedInput {
    pub input_name: String,
    pub nchw_f32: Vec<f32>,
    pub imgsz: u32,
    pub orig_w: u32,
    pub orig_h: u32,
}

pub fn prepare_input_into_with_lut(
    rgb: &[u8],
    orig_w: u32,
    orig_h: u32,
    imgsz: u32,
    input_name: &str,
    _input_is_f16: bool,
    lut: Option<&[f32; 256]>,
    mut buf: Vec<f32>,
) -> Result<PreparedInput> {
    let sz = imgsz.max(32);
    resize_rgb_bilinear_into_with_lut(rgb, orig_w, orig_h, sz, sz, lut, &mut buf);
    Ok(PreparedInput {
        input_name: input_name.to_string(),
        nchw_f32: buf,
        imgsz: sz,
        orig_w,
        orig_h,
    })
}

pub fn prepare_input_into(
    rgb: &[u8],
    orig_w: u32,
    orig_h: u32,
    imgsz: u32,
    input_name: &str,
    input_is_f16: bool,
    buf: Vec<f32>,
) -> Result<PreparedInput> {
    prepare_input_into_with_lut(rgb, orig_w, orig_h, imgsz, input_name, input_is_f16, None, buf)
}

pub fn prepare_input(
    rgb: &[u8],
    orig_w: u32,
    orig_h: u32,
    imgsz: u32,
    input_name: &str,
    input_is_f16: bool,
) -> Result<PreparedInput> {
    prepare_input_into(rgb, orig_w, orig_h, imgsz, input_name, input_is_f16, Vec::new())
}

pub fn decode_predictions(
    cfg: &DetectorConfig,
    data: &[f32],
    shape: &[usize],
    ow: f32,
    oh: f32,
) -> Vec<Detection> {
    if shape.len() < 2 {
        return Vec::new();
    }
    let cols = *shape.last().unwrap_or(&0);
    let rows = if shape.len() == 3 { shape[1] } else { shape[0] };
    if cols < 6 || data.len() < rows * cols {
        return Vec::new();
    }

    let mut out = Vec::new();
    for r in 0..rows {
        let row = &data[r * cols..(r + 1) * cols];
        let cx = row[0];
        let cy = row[1];
        let w = row[2];
        let h = row[3];

        let (score, cls_id) = if cols == 6 {
            (row[4], row[5].round() as i64)
        } else {
            let mut best_c = 0usize;
            let mut best_s = f32::NEG_INFINITY;
            for (ci, &val) in row[4..].iter().enumerate() {
                if val > best_s {
                    best_s = val;
                    best_c = ci;
                }
            }
            let prob = if !(0.0..=1.0).contains(&best_s) {
                1.0 / (1.0 + (-best_s).exp())
            } else {
                best_s
            };
            (prob, best_c as i64)
        };

        if score < cfg.conf {
            continue;
        }
        if !cfg.classes.is_empty() && !cfg.classes.contains(&cls_id) {
            continue;
        }

        let x1 = ((cx - w * 0.5) * ow).clamp(0.0, ow);
        let y1 = ((cy - h * 0.5) * oh).clamp(0.0, oh);
        let x2 = ((cx + w * 0.5) * ow).clamp(0.0, ow);
        let y2 = ((cy + h * 0.5) * oh).clamp(0.0, oh);
        let area = (x2 - x1).max(0.0) * (y2 - y1).max(0.0);
        if (area as f64) < cfg.min_area {
            continue;
        }

        out.push(Detection::new([x1, y1, x2, y2], score, cls_id));
    }
    out
}

pub fn postprocess_raw(
    cfg: &DetectorConfig,
    raw_f32: &[f32],
    shape: &[usize],
    orig_w: u32,
    orig_h: u32,
    zones: &[CanonicalZone],
    truck_min_area_override: Option<f64>,
    scale_far_override: Option<f64>,
    scale_near_override: Option<f64>,
    truck_min_height_ratio_override: Option<f64>,
) -> Vec<Detection> {
    postprocess_raw_with_car_min(
        cfg,
        raw_f32,
        shape,
        orig_w,
        orig_h,
        zones,
        truck_min_area_override,
        None,
        scale_far_override,
        scale_near_override,
        truck_min_height_ratio_override,
    )
}

pub fn postprocess_raw_with_car_min(
    cfg: &DetectorConfig,
    raw_f32: &[f32],
    shape: &[usize],
    orig_w: u32,
    orig_h: u32,
    zones: &[CanonicalZone],
    truck_min_area_override: Option<f64>,
    car_min_area_override: Option<f64>,
    scale_far_override: Option<f64>,
    scale_near_override: Option<f64>,
    truck_min_height_ratio_override: Option<f64>,
) -> Vec<Detection> {
    let params = SizeHeuristicParams {
        truck_min_area: truck_min_area_override.unwrap_or(cfg.truck_min_area),
        car_min_area: car_min_area_override.unwrap_or(cfg.car_min_area),
        truck_min_height_ratio: truck_min_height_ratio_override
            .unwrap_or(cfg.truck_min_height_ratio),
        bus_min_area: cfg.bus_min_area,
        bus_min_height_ratio: cfg.bus_min_height_ratio,
        bus_demote_conf: Some(cfg.bus_demote_conf),
        frame_height: Some(orig_h),
        perspective_scaling: cfg.perspective_scaling,
        scale_far: scale_far_override.unwrap_or(cfg.scale_far),
        scale_near: scale_near_override.unwrap_or(cfg.scale_near),
    };
    postprocess_raw_with_calibration(cfg, raw_f32, shape, orig_w, orig_h, zones, &params)
}

pub fn postprocess_raw_with_calibration(
    cfg: &DetectorConfig,
    raw_f32: &[f32],
    shape: &[usize],
    orig_w: u32,
    orig_h: u32,
    zones: &[CanonicalZone],
    params: &SizeHeuristicParams,
) -> Vec<Detection> {
    let mut dets = decode_predictions(cfg, raw_f32, shape, orig_w as f32, orig_h as f32);
    dets = suppress_duplicates_and_nested(dets, cfg.duplicate_iou);
    dets = apply_size_heuristics_with_params(dets, params, zones);
    suppress_duplicates_and_nested(dets, cfg.duplicate_iou)
}

pub struct RtdetrDetector {
    session: Session,
    input_name: String,
    input_is_f16: bool,
    dynamic_batch: bool,
    input_f32_scratch: Vec<f32>,
    input_f16_scratch: Vec<f16>,
    pub active_ep: String,
    pub model_path: PathBuf,
    pub cfg: DetectorConfig,
}

impl RtdetrDetector {
    pub fn input_name(&self) -> &str {
        &self.input_name
    }

    pub fn input_is_f16(&self) -> bool {
        self.input_is_f16
    }

    pub fn dynamic_batch(&self) -> bool {
        self.dynamic_batch
    }

    pub fn imgsz(&self) -> u32 {
        self.cfg.imgsz.max(32)
    }

    fn build_session(
        env: &ort::environment::Environment,
        model_path: &Path,
        trt_cache_dir: &Path,
        backend: GpuBackend,
    ) -> Result<Session> {
        let mut builder = Session::builder(env)
            .map_err(|e| anyhow::anyhow!("Session::builder failed: {e}"))?
            .with_optimization_level(GraphOptimizationLevel::Level3)
            .map_err(|e| anyhow::anyhow!("with_optimization_level failed: {e}"))?;
        match backend {
            GpuBackend::TensorRt => {
                let _ = std::fs::create_dir_all(trt_cache_dir);
                let cache_str = trt_cache_dir.to_string_lossy().to_string();
                builder = builder
                    .with_execution_providers([ep::TensorRT::default()
                        .with_device_id(0)
                        .with_fp16(true)
                        .with_engine_cache(true)
                        .with_engine_cache_path(&cache_str)
                        .with_timing_cache(true)
                        .with_timing_cache_path(&cache_str)
                        .with_profile_min_shapes("images:1x3x640x640")
                        .with_profile_opt_shapes("images:4x3x640x640")
                        .with_profile_max_shapes("images:4x3x640x640")
                        .build()
                        .error_on_failure()])
                    .map_err(|e| anyhow::anyhow!("TensorRT EP registration failed: {e}"))?;
            }
            GpuBackend::Cuda => {
                builder = builder
                    .with_execution_providers([ep::CUDA::default()
                        .with_device_id(0)
                        .with_conv_algorithm_search(ep::cuda::ConvAlgorithmSearch::Heuristic)
                        .with_tf32(true)
                        .build()
                        .error_on_failure()])
                    .map_err(|e| anyhow::anyhow!("CUDA EP registration failed: {e}"))?;
            }
            GpuBackend::DirectMl => {
                builder = builder
                    .with_memory_pattern(false)
                    .map_err(|e| anyhow::anyhow!("with_memory_pattern failed: {e}"))?
                    .with_execution_providers([ep::DirectML::default()
                        .with_performance_preference(
                            ep::directml::PerformancePreference::HighPerformance,
                        )
                        .build()
                        .error_on_failure()])
                    .map_err(|e| anyhow::anyhow!("DirectML EP registration failed: {e}"))?;
            }
            GpuBackend::Cpu => {}
        }
        builder
            .commit_from_file(model_path)
            .map_err(|e| anyhow::anyhow!("{} commit failed: {e}", backend.label()))
    }

    pub fn load(project_root: &Path, cfg: DetectorConfig) -> Result<Self> {
        static ORT_ENV: OnceLock<ort::environment::Environment> = OnceLock::new();
        let env = if let Some(existing) = ORT_ENV.get() {
            existing.clone()
        } else {
            let dll = resolve_ort_dll(project_root)
                .context("onnxruntime.dll (CUDA 12) not found in ort-cuda12/lib")?;
            let dll_canon = std::fs::canonicalize(&dll).unwrap_or(dll);
            // SAFETY: called once during startup before spawning inference threads.
            unsafe {
                std::env::set_var("ORT_DYLIB_PATH", &dll_canon);
            }
            let builder = ort::init_from(&dll_canon)
                .map_err(|e| anyhow::anyhow!("ort::init_from({}) failed: {e}", dll_canon.display()))?;
            prepend_venv_cuda_to_path(project_root);
            let built = builder
                .with_name("smart-atcs")
                .build()
                .map_err(|e| anyhow::anyhow!("ort env build failed: {e}"))?;
            let _ = ORT_ENV.set(built.clone());
            ORT_ENV.get().cloned().unwrap_or(built)
        };

        let primary_model = resolve_onnx_model_path(project_root, &cfg.model)?;
        let fp32_fallback = project_root.join("rtdetr-l.onnx");
        let want_gpu = cfg.device.to_ascii_lowercase().starts_with("cuda")
            || cfg.device.to_ascii_lowercase().starts_with("dml");

        let trt_cache_dir = trt_cache_dir_for_model(project_root, &primary_model);
        static TRT_AVAILABLE: AtomicBool = AtomicBool::new(true);
        let mut chosen: Option<(Session, String, PathBuf)> = None;
        if want_gpu {
            let candidates = [GpuBackend::TensorRt, GpuBackend::Cuda, GpuBackend::DirectMl];
            for backend in candidates {
                if matches!(backend, GpuBackend::TensorRt) && !TRT_AVAILABLE.load(Ordering::Relaxed) {
                    continue;
                }
                match Self::build_session(&env, &primary_model, &trt_cache_dir, backend) {
                    Ok(s) => {
                        chosen = Some((s, backend.label().to_string(), primary_model.clone()));
                        break;
                    }
                    Err(e) => {
                        if matches!(backend, GpuBackend::TensorRt) {
                            TRT_AVAILABLE.store(false, Ordering::Relaxed);
                            tracing::warn!("TensorRT EP failed ({e}); using CUDAExecutionProvider");
                        } else {
                            tracing::warn!(
                                "GPU EP {} on {} failed: {e}",
                                backend.label(),
                                primary_model.display()
                            );
                        }
                        if matches!(backend, GpuBackend::DirectMl)
                            && fp32_fallback.exists()
                            && fp32_fallback != primary_model
                        {
                            let fallback_cache_dir = trt_cache_dir_for_model(project_root, &fp32_fallback);
                            match Self::build_session(&env, &fp32_fallback, &fallback_cache_dir, backend) {
                                Ok(s) => {
                                    chosen = Some((
                                        s,
                                        backend.label().to_string(),
                                        fp32_fallback.clone(),
                                    ));
                                    break;
                                }
                                Err(e2) => {
                                    tracing::warn!(
                                        "GPU EP {} on {} failed: {e2}",
                                        backend.label(),
                                        fp32_fallback.display()
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }

        let (session, active_ep, model_path) = match chosen {
            Some(v) => v,
            None => {
                if want_gpu {
                    tracing::warn!("All GPU EPs failed; falling back to CPUExecutionProvider");
                }
                let s = Self::build_session(&env, &primary_model, &trt_cache_dir, GpuBackend::Cpu)?;
                (s, GpuBackend::Cpu.label().to_string(), primary_model)
            }
        };

        let first_in = session
            .inputs()
            .first()
            .context("ONNX model has no inputs")?;
        let input_name = first_in.name().to_string();
        let (input_is_f16, dynamic_batch) = match first_in.dtype() {
            ValueType::Tensor { ty, shape, .. } => {
                let is_f16 = matches!(ty, TensorElementType::Float16);
                let dyn_b = shape.first().copied().unwrap_or(1) < 0;
                (is_f16, dyn_b)
            }
            _ => (false, false),
        };

        tracing::info!(
            "Loaded RT-DETR ONNX: {} (EP={}, input={}, f16={}, dynamic_batch={})",
            model_path.display(),
            active_ep,
            input_name,
            input_is_f16,
            dynamic_batch
        );

        Ok(Self {
            session,
            input_name,
            input_is_f16,
            dynamic_batch,
            input_f32_scratch: Vec::new(),
            input_f16_scratch: Vec::new(),
            active_ep,
            model_path,
            cfg,
        })
    }

    pub fn run_raw(&mut self, prep: PreparedInput) -> Result<(Vec<f32>, Vec<usize>)> {
        self.run_raw_borrowed(&prep)
    }

    pub fn run_raw_borrowed(&mut self, prep: &PreparedInput) -> Result<(Vec<f32>, Vec<usize>)> {
        let mut res = self.run_batch_raw_slice(std::slice::from_ref(prep))?;
        Ok(res.pop().expect("single item"))
    }

    pub fn run_batch_raw(&mut self, preps: Vec<PreparedInput>) -> Result<Vec<(Vec<f32>, Vec<usize>)>> {
        self.run_batch_raw_slice(&preps)
    }

    pub fn run_batch_raw_slice(&mut self, preps: &[PreparedInput]) -> Result<Vec<(Vec<f32>, Vec<usize>)>> {
        let batch = preps.len();
        if batch == 0 {
            return Ok(Vec::new());
        }
        if batch > 1 && !self.dynamic_batch {
            let mut out = Vec::with_capacity(batch);
            for p in preps {
                out.push(self.run_raw_borrowed(p)?);
            }
            return Ok(out);
        }

        let sz = preps[0].imgsz as usize;
        let single_elems = 3 * sz * sz;
        let in_name = preps[0].input_name.as_str();

        let outputs = if self.input_is_f16 {
            self.input_f16_scratch.clear();
            let needed = batch * single_elems;
            if self.input_f16_scratch.capacity() < needed {
                self.input_f16_scratch
                    .reserve(needed - self.input_f16_scratch.capacity());
            }
            for p in preps {
                self.input_f16_scratch
                    .extend(p.nchw_f32.iter().map(|&v| f16::from_f32(v)));
            }
            let view = TensorRef::from_array_view(([batch, 3, sz, sz], self.input_f16_scratch.as_slice()))
                .map_err(|e| anyhow::anyhow!("tensor view f16 failed: {e}"))?;
            self.session
                .run(ort::inputs![in_name => view])
                .map_err(|e| anyhow::anyhow!("ort run f16 failed: {e}"))?
        } else if batch == 1 {
            let view = TensorRef::from_array_view(([1, 3, sz, sz], preps[0].nchw_f32.as_slice()))
                .map_err(|e| anyhow::anyhow!("tensor view f32 failed: {e}"))?;
            self.session
                .run(ort::inputs![in_name => view])
                .map_err(|e| anyhow::anyhow!("ort run f32 failed: {e}"))?
        } else {
            self.input_f32_scratch.clear();
            let needed = batch * single_elems;
            if self.input_f32_scratch.capacity() < needed {
                self.input_f32_scratch
                    .reserve(needed - self.input_f32_scratch.capacity());
            }
            for p in preps {
                self.input_f32_scratch.extend_from_slice(&p.nchw_f32);
            }
            let view = TensorRef::from_array_view(([batch, 3, sz, sz], self.input_f32_scratch.as_slice()))
                .map_err(|e| anyhow::anyhow!("tensor view f32 failed: {e}"))?;
            self.session
                .run(ort::inputs![in_name => view])
                .map_err(|e| anyhow::anyhow!("ort run f32 failed: {e}"))?
        };

        let (_, first_out) = outputs.iter().next().context("ONNX model returned no outputs")?;
        let raw_f32: Vec<f32>;
        let shape: Vec<usize>;
        if let Ok((out_shape, slice)) = first_out.try_extract_tensor::<f32>() {
            shape = out_shape.iter().map(|&d| d.max(0) as usize).collect();
            raw_f32 = slice.to_vec();
        } else {
            let (out_shape, slice) = first_out
                .try_extract_tensor::<f16>()
                .map_err(|e| anyhow::anyhow!("Unsupported output tensor dtype (expected f32 or f16): {e}"))?;
            shape = out_shape.iter().map(|&d| d.max(0) as usize).collect();
            raw_f32 = slice.iter().map(|v| v.to_f32()).collect();
        }
        drop(outputs);

        if batch == 1 {
            return Ok(vec![(raw_f32, shape)]);
        }

        let per_item = raw_f32.len() / batch;
        let mut item_shape = shape.clone();
        if !item_shape.is_empty() {
            item_shape[0] = 1;
        }
        let mut out = Vec::with_capacity(batch);
        for b in 0..batch {
            let start = b * per_item;
            let end = start + per_item;
            out.push((raw_f32[start..end].to_vec(), item_shape.clone()));
        }
        Ok(out)
    }

    pub fn detect_rgb(
        &mut self,
        rgb: &[u8],
        orig_w: u32,
        orig_h: u32,
        zones: &[CanonicalZone],
        truck_min_area_override: Option<f64>,
        scale_far_override: Option<f64>,
        scale_near_override: Option<f64>,
        truck_min_height_ratio_override: Option<f64>,
    ) -> Result<Vec<Detection>> {
        let prep = prepare_input(
            rgb,
            orig_w,
            orig_h,
            self.imgsz(),
            &self.input_name,
            self.input_is_f16,
        )?;
        let (raw_f32, shape) = self.run_raw(prep)?;
        Ok(postprocess_raw(
            &self.cfg,
            &raw_f32,
            &shape,
            orig_w,
            orig_h,
            zones,
            truck_min_area_override,
            scale_far_override,
            scale_near_override,
            truck_min_height_ratio_override,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_perspective_scale_for_y() {
        let s_far = perspective_scale_for_y(100.0, Some(100.0), Some(300.0), Some(500.0), 0.42, 1.95, true);
        let s_mid = perspective_scale_for_y(300.0, Some(100.0), Some(300.0), Some(500.0), 0.42, 1.95, true);
        let s_near = perspective_scale_for_y(500.0, Some(100.0), Some(300.0), Some(500.0), 0.42, 1.95, true);
        assert!((s_far - 0.42).abs() < 1e-6);
        assert!((s_mid - 1.0).abs() < 1e-6);
        assert!((s_near - 1.95).abs() < 1e-6);
    }

    #[test]
    fn test_cross_class_nms_priority_and_tie() {
        let d_motor = Detection::new([0.0, 0.0, 100.0, 100.0], 0.9, MOTOR_CLS);
        let d_car = Detection::new([5.0, 5.0, 95.0, 95.0], 0.8, CAR_CLS);
        let kept = cross_class_nms(vec![d_motor, d_car], 0.65);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].class_id, CAR_CLS);

        // Same priority -> larger area wins
        let d_big = Detection::new([0.0, 0.0, 120.0, 120.0], 0.6, CAR_CLS);
        let d_small = Detection::new([10.0, 10.0, 110.0, 110.0], 0.9, TRUCK_CLS);
        let kept2 = cross_class_nms(vec![d_small, d_big], 0.65);
        assert_eq!(kept2.len(), 1);
        assert_eq!(kept2[0].class_id, CAR_CLS);
    }

    #[test]
    fn test_apply_size_heuristics_flags() {
        let d_small_car = Detection::new([0.0, 0.0, 30.0, 30.0], 0.9, CAR_CLS); // 900 < 3000 -> motor
        let d_small_truck = Detection::new([0.0, 0.0, 50.0, 50.0], 0.9, TRUCK_CLS); // 2500 < 12000 -> car
        let out = apply_size_heuristics(
            vec![d_small_car, d_small_truck],
            12000.0,
            3000.0,
            0.0,
            Some(720),
            &[],
            false,
            0.42,
            1.95,
        );
        assert_eq!(out[0].class_id, MOTOR_CLS);
        assert!(out[0].demoted_car);
        assert_eq!(out[1].class_id, CAR_CLS);
        assert!(out[1].reclassified);
    }

    #[test]
    fn test_resize_rgb_bilinear() {
        let rgb = vec![255u8; 4 * 4 * 3];
        let out = resize_rgb_bilinear(&rgb, 4, 4, 2, 2);
        assert_eq!(out.len(), 3 * 2 * 2);
        assert!(out.iter().all(|&v| (v - 1.0).abs() < 1e-5));
    }

    #[test]
    fn test_onnx_smoke_if_present() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..");
        if !root.join("rtdetr-l.onnx").exists() && !root.join("rtdetr-l.fp16.onnx").exists() {
            return;
        }
        let mut det = RtdetrDetector::load(&root, DetectorConfig::default()).expect("load rtdetr onnx");
        let rgb = vec![128u8; 640 * 360 * 3];
        let t_warm = std::time::Instant::now();
        for _ in 0..3 {
            let _ = det.detect_rgb(&rgb, 640, 360, &[], None, None, None, None).expect("warmup");
        }
        let warmup_ms = t_warm.elapsed().as_secs_f64() * 1000.0;

        let t0 = std::time::Instant::now();
        for _ in 0..10 {
            let _ = det.detect_rgb(&rgb, 640, 360, &[], None, None, None, None).expect("infer");
        }
        let steady_avg_ms = (t0.elapsed().as_secs_f64() * 1000.0) / 10.0;

        let sz = det.imgsz();
        let in_name = det.input_name().to_string();
        let is_f16 = det.input_is_f16();
        let prep_fn = || prepare_input(&rgb, 640, 360, sz, &in_name, is_f16).unwrap();
        let _ = det.run_batch_raw(vec![prep_fn(), prep_fn(), prep_fn(), prep_fn()]);
        let tb = std::time::Instant::now();
        for _ in 0..5 {
            let _ = det
                .run_batch_raw(vec![prep_fn(), prep_fn(), prep_fn(), prep_fn()])
                .expect("batch4");
        }
        let batch4_ms = (tb.elapsed().as_secs_f64() * 1000.0) / 5.0;
        println!(
            "BENCH model={} EP={} dyn_batch={} warmup3={warmup_ms:.1}ms b1={steady_avg_ms:.1}ms b4={batch4_ms:.1}ms ({:.1}ms/cam)",
            det.model_path.display(),
            det.active_ep,
            det.dynamic_batch(),
            batch4_ms / 4.0,
        );
        assert_ne!(det.active_ep, "CPUExecutionProvider", "Expected GPU EP on RTX 3050");
    }

    #[test]
    fn test_resolve_onnx_model_path_and_trt_cache_isolation() {
        let tmp = std::env::temp_dir().join(format!("atcs_det_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let models_dir = tmp.join("rust").join("atcs-rs").join("models");
        std::fs::create_dir_all(&models_dir).unwrap();

        let fallback = tmp.join("rtdetr-l.onnx");
        let custom = tmp.join("custom.onnx");
        let banyumas = models_dir.join("rtdetr-banyumas.onnx");
        let env_model = tmp.join("override.onnx");

        std::fs::write(&fallback, b"").unwrap();
        assert_eq!(
            resolve_onnx_model_path_with_env(&tmp, "missing.onnx", None).unwrap(),
            fallback
        );

        std::fs::write(&custom, b"").unwrap();
        assert_eq!(
            resolve_onnx_model_path_with_env(&tmp, "custom.onnx", None).unwrap(),
            custom
        );

        std::fs::write(&banyumas, b"").unwrap();
        assert_eq!(
            resolve_onnx_model_path_with_env(&tmp, "custom.onnx", None).unwrap(),
            banyumas
        );

        std::fs::write(&env_model, b"").unwrap();
        assert_eq!(
            resolve_onnx_model_path_with_env(&tmp, "custom.onnx", Some("override.onnx")).unwrap(),
            env_model
        );

        let c1 = trt_cache_dir_for_model(&tmp, &fallback);
        let c2 = trt_cache_dir_for_model(&tmp, &banyumas);
        assert_ne!(c1, c2);
        assert!(c1.ends_with(Path::new("trt_cache").join("rtdetr-l")));
        assert!(c2.ends_with(Path::new("trt_cache").join("rtdetr-banyumas")));

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn test_suppress_duplicates_and_nested() {
        // 1. Same-class duplicate + sub-box containment
        let car_big = Detection::new([100.0, 100.0, 220.0, 200.0], 0.80, CAR_CLS);
        let car_sub = Detection::new([110.0, 110.0, 190.0, 180.0], 0.82, CAR_CLS);
        let kept_same = suppress_duplicates_and_nested(vec![car_big.clone(), car_sub], 0.65);
        assert_eq!(kept_same.len(), 1);
        assert_eq!(kept_same[0].xyxy, car_big.xyxy);

        // 2. Nested MOTOR inside CAR is suppressed, MOTOR in front is kept
        let motor_inside = Detection::new([120.0, 120.0, 170.0, 190.0], 0.60, MOTOR_CLS);
        let motor_front = Detection::new([120.0, 175.0, 170.0, 235.0], 0.70, MOTOR_CLS);
        let kept_m = suppress_duplicates_and_nested(
            vec![car_big.clone(), motor_inside, motor_front.clone()],
            0.65,
        );
        assert_eq!(kept_m.len(), 2);
        assert!(kept_m.iter().any(|d| d.xyxy == car_big.xyxy));
        assert!(kept_m.iter().any(|d| d.xyxy == motor_front.xyxy));

        // 3. Nested CAR cabin inside TRUCK is suppressed
        let truck = Detection::new([300.0, 100.0, 500.0, 320.0], 0.85, TRUCK_CLS);
        let cabin = Detection::new([330.0, 200.0, 430.0, 300.0], 0.75, CAR_CLS);
        let kept_t = suppress_duplicates_and_nested(vec![truck.clone(), cabin], 0.65);
        assert_eq!(kept_t.len(), 1);
        assert_eq!(kept_t[0].class_id, TRUCK_CLS);
    }

    #[test]
    fn test_perspective_linear_and_quadratic_scaling() {
        let l_far = perspective_linear_scale_for_y(100.0, Some(100.0), Some(300.0), Some(500.0), 0.25, 2.25, true);
        let l_mid = perspective_linear_scale_for_y(300.0, Some(100.0), Some(300.0), Some(500.0), 0.25, 2.25, true);
        let l_near = perspective_linear_scale_for_y(500.0, Some(100.0), Some(300.0), Some(500.0), 0.25, 2.25, true);
        let l_above = perspective_linear_scale_for_y(0.0, Some(100.0), Some(300.0), Some(500.0), 0.25, 2.25, true);
        let l_below = perspective_linear_scale_for_y(700.0, Some(100.0), Some(300.0), Some(500.0), 0.25, 2.25, true);

        assert!((l_far - 0.5).abs() < 1e-6);
        assert!((l_mid - 1.0).abs() < 1e-6);
        assert!((l_near - 1.5).abs() < 1e-6);
        assert!(l_above >= 0.55 * l_far && l_above < l_far);
        assert!((l_below - l_near).abs() < 1e-6);

        let a_far = perspective_scale_for_y(100.0, Some(100.0), Some(300.0), Some(500.0), 0.25, 2.25, true);
        let a_near = perspective_scale_for_y(500.0, Some(100.0), Some(300.0), Some(500.0), 0.25, 2.25, true);
        assert!((a_far - 0.25).abs() < 1e-6);
        assert!((a_near - 2.25).abs() < 1e-6);
    }

    #[test]
    fn test_confidence_gated_demotion_and_linear_truck_height() {
        let zone = CanonicalZone {
            id: "z".to_string(),
            name: "Z".to_string(),
            direction: "down".to_string(),
            color: "#fff".to_string(),
            points: vec![[0, 100], [100, 100], [100, 500], [0, 500]],
            polygon: vec![[0, 100], [100, 100], [100, 500], [0, 500]],
        };
        // High-conf car at 60% of eff_car_area stays CAR; low-conf car demotes to MOTOR.
        let hi_car = Detection::new([0.0, 260.0, 40.0, 305.0], 0.80, CAR_CLS); // area=1800, y2=305 (~mid)
        let lo_car = Detection::new([0.0, 260.0, 40.0, 305.0], 0.60, CAR_CLS);
        // High-conf bus stays BUS; low-conf bus demotes; truck always uses full sweep.
        let hi_bus = Detection::new([0.0, 200.0, 85.0, 300.0], 0.80, BUS_CLS); // area=8500 < 0.75*12000
        let lo_bus = Detection::new([0.0, 200.0, 85.0, 300.0], 0.60, BUS_CLS);
        let trk = Detection::new([0.0, 200.0, 85.0, 300.0], 0.85, TRUCK_CLS);

        let out = apply_size_heuristics(
            vec![hi_car, lo_car, hi_bus, lo_bus, trk],
            12000.0,
            3000.0,
            0.07,
            Some(720),
            &[zone],
            true,
            0.25,
            2.25,
        );
        assert_eq!(out[0].class_id, CAR_CLS);
        assert_eq!(out[0].raw_class_id, CAR_CLS);
        assert!(!out[0].demoted_car);
        assert_eq!(out[1].class_id, MOTOR_CLS);
        assert_eq!(out[1].raw_class_id, CAR_CLS);
        assert!(out[1].demoted_car);
        assert_eq!(out[2].class_id, BUS_CLS);
        assert_eq!(out[3].class_id, CAR_CLS);
        assert!(out[3].reclassified);
        assert_eq!(out[3].raw_class_id, BUS_CLS);
        assert_eq!(out[4].class_id, CAR_CLS);
        assert!(out[4].reclassified);
        assert_eq!(out[4].raw_class_id, TRUCK_CLS);
        // Effective truck height scales linearly with sqrt(area_scale).
        let lin = perspective_linear_scale_for_y(300.0, Some(100.0), Some(300.0), Some(500.0), 0.25, 2.25, true);
        assert!((out[4].effective_truck_min_height - (720.0 * 0.07 * lin) as f32).abs() < 1e-2);
    }

    #[test]
    fn test_scene_lighting_hysteresis_and_modes() {
        let dark = vec![20u8; 64 * 64 * 3];
        let mid = vec![75u8; 64 * 64 * 3];
        let bright = vec![140u8; 64 * 64 * 3];

        let mut st = SceneLightingState::new("auto", 65.0, 85.0);
        assert!(st.update(&dark, 64, 64));
        // Inside hysteresis band (65..=85), stay night.
        for _ in 0..80 {
            st.update(&mid, 64, 64);
        }
        assert!(st.is_night);
        // Sustained bright frames push EMA above 85 -> day.
        for _ in 0..120 {
            st.update(&bright, 64, 64);
        }
        assert!(!st.is_night);
        // Inside hysteresis band again, stay day.
        for _ in 0..80 {
            st.update(&mid, 64, 64);
        }
        assert!(!st.is_night);

        let mut forced_on = SceneLightingState::new("on", 65.0, 85.0);
        assert!(forced_on.update(&bright, 64, 64));
        let mut forced_off = SceneLightingState::new("off", 65.0, 85.0);
        assert!(!forced_off.update(&dark, 64, 64));
    }

    #[test]
    fn test_filter_night_glare_drops_bloom_keeps_textured_vehicle() {
        let w = 200u32;
        let h = 200u32;
        let mut rgb = vec![18u8; (w * h * 3) as usize];
        // Synthetic bloom patch at [20..80, 20..80]
        for y in 20..80 {
            for x in 20..80 {
                let d = ((x as f32 - 50.0).powi(2) + (y as f32 - 50.0).powi(2)).sqrt();
                let v = if d < 18.0 {
                    255u8
                } else {
                    (255.0 * (1.0 - ((d - 18.0) / 18.0)).clamp(0.0, 1.0)) as u8
                };
                let i = ((y * w + x) * 3) as usize;
                rgb[i] = v;
                rgb[i + 1] = v;
                rgb[i + 2] = v;
            }
        }
        // Textured night vehicle at [110..170, 110..170]
        for y in 110..170 {
            for x in 110..170 {
                let stripe = if ((x / 8) + (y / 8)) % 2 == 0 { 115u8 } else { 32u8 };
                let i = ((y * w + x) * 3) as usize;
                rgb[i] = stripe;
                rgb[i + 1] = stripe.saturating_add(10);
                rgb[i + 2] = stripe.saturating_add(20);
            }
        }
        let bloom_det = Detection::new([20.0, 20.0, 80.0, 80.0], 0.40, CAR_CLS);
        let veh_det = Detection::new([110.0, 110.0, 170.0, 170.0], 0.40, CAR_CLS);
        let (kept, dropped) = filter_night_glare(vec![bloom_det, veh_det.clone()], &rgb, w, h, &[]);
        assert_eq!(dropped, 1);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].xyxy, veh_det.xyxy);
    }

    #[test]
    fn test_vertical_motor_rider_split_suppressed_while_two_bikes_kept() {
        // Scooter + upper rider/backpack split (horizontally aligned, partial vertical overlap, smaller <= 0.68x).
        let scooter = Detection::new([200.0, 300.0, 275.0, 375.0], 0.78, MOTOR_CLS); // 5625px
        let rider = Detection::new([212.0, 270.0, 258.0, 320.0], 0.52, MOTOR_CLS); // 2300px, ioa=0.40
        let out_split = suppress_duplicates_and_nested(vec![scooter.clone(), rider], 0.45);
        assert_eq!(out_split.len(), 1);
        assert_eq!(out_split[0].xyxy, scooter.xyxy);

        // Two distinct side-by-side motorcycles -> both kept.
        let bike_a = Detection::new([200.0, 300.0, 260.0, 370.0], 0.80, MOTOR_CLS);
        let bike_b = Detection::new([275.0, 305.0, 335.0, 375.0], 0.78, MOTOR_CLS);
        let out_two = suppress_duplicates_and_nested(vec![bike_a, bike_b], 0.45);
        assert_eq!(out_two.len(), 2);
    }

    #[test]
    fn test_suppress_nested_bus_inside_truck() {
        // Nested BUS strictly inside larger TRUCK with IoU < 0.45 and IoA == 1.0 (Pass B4 only).
        let truck_big = Detection::new([100.0, 100.0, 400.0, 320.0], 0.80, TRUCK_CLS);
        let bus_nested = Detection::new([220.0, 130.0, 380.0, 290.0], 0.75, BUS_CLS);
        assert!(box_iou(truck_big.xyxy, bus_nested.xyxy) < 0.45);
        assert!((box_ioa(bus_nested.xyxy, truck_big.xyxy) - 1.0).abs() < 1e-6);
        let kept = suppress_duplicates_and_nested(vec![truck_big.clone(), bus_nested], 0.65);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].class_id, TRUCK_CLS);

        // Reverse: nested TRUCK strictly inside larger BUS -> keeps BUS.
        let bus_big = Detection::new([100.0, 100.0, 400.0, 320.0], 0.80, BUS_CLS);
        let truck_nested = Detection::new([220.0, 130.0, 380.0, 290.0], 0.75, TRUCK_CLS);
        let kept_rev = suppress_duplicates_and_nested(vec![bus_big, truck_nested], 0.65);
        assert_eq!(kept_rev.len(), 1);
        assert_eq!(kept_rev[0].class_id, BUS_CLS);

        // Brief reference coordinates also collapse to larger TRUCK.
        let bus_ref = Detection::new([200.0, 120.0, 380.0, 290.0], 0.75, BUS_CLS);
        let kept_ref = suppress_duplicates_and_nested(vec![truck_big, bus_ref], 0.65);
        assert_eq!(kept_ref.len(), 1);
        assert_eq!(kept_ref[0].class_id, TRUCK_CLS);
    }

    #[test]
    fn test_bus_min_area_override_and_fallback() {
        let fb_params = SizeHeuristicParams {
            truck_min_area: 12000.0,
            car_min_area: 3000.0,
            truck_min_height_ratio: 0.070,
            bus_min_area: None,
            bus_min_height_ratio: None,
            bus_demote_conf: None,
            frame_height: Some(720),
            perspective_scaling: false,
            scale_far: 0.42,
            scale_near: 1.95,
        };
        let fb_bus = Detection::new([0.0, 0.0, 100.0, 150.0], 0.80, BUS_CLS);
        let fb_out = apply_size_heuristics_with_params(vec![fb_bus], &fb_params, &[]);
        assert!((fb_out[0].effective_bus_min_area - (0.75 * 12000.0) as f32).abs() < 1e-2);
        assert!(
            (fb_out[0].effective_bus_min_height - (0.85 * 0.070 * 720.0) as f32).abs() < 1e-2
        );

        let ov_params = SizeHeuristicParams {
            truck_min_area: 12000.0,
            car_min_area: 3000.0,
            truck_min_height_ratio: 0.0,
            bus_min_area: Some(20000.0),
            bus_min_height_ratio: None,
            bus_demote_conf: Some(0.70),
            frame_height: Some(720),
            perspective_scaling: false,
            scale_far: 0.42,
            scale_near: 1.95,
        };
        let bus_lo = Detection::new([0.0, 0.0, 150.0, 100.0], 0.60, BUS_CLS); // area 15000 < 20000, conf < 0.70
        let bus_hi = Detection::new([0.0, 0.0, 150.0, 100.0], 0.75, BUS_CLS); // area 15000 < 20000, conf >= 0.70
        let trk_lo = Detection::new([0.0, 0.0, 150.0, 100.0], 0.60, TRUCK_CLS); // area 15000 >= 12000
        let ov_out =
            apply_size_heuristics_with_params(vec![bus_lo, bus_hi, trk_lo], &ov_params, &[]);
        assert_eq!(ov_out[0].class_id, CAR_CLS);
        assert!(ov_out[0].reclassified);
        assert_eq!(ov_out[1].class_id, BUS_CLS);
        assert!(!ov_out[1].reclassified);
        assert_eq!(ov_out[2].class_id, TRUCK_CLS);
        assert!(!ov_out[2].reclassified);
    }
}

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const ZONE_COLOR_PALETTE: [&str; 4] = ["#22c55e", "#38bdf8", "#eab308", "#f97316"];
pub const LEGACY_DEFAULT_COLOR: &str = "#eab308";
pub const DEFAULT_NODE_ZONE_POLYGON: [[i32; 2]; 4] =
    [[100, 360], [1180, 360], [1180, 680], [100, 680]];
pub const DEFAULT_NODE_TRUCK_MIN_AREA: f64 = 14000.0;
pub const DEFAULT_NODE_SCALE_FAR: f64 = 0.45;
pub const DEFAULT_NODE_SCALE_NEAR: f64 = 1.85;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Settings {
    #[serde(default)]
    pub stream: StreamConfig,
    #[serde(default)]
    pub detector: DetectorConfig,
    #[serde(default)]
    pub counter: CounterConfig,
    #[serde(default)]
    pub ui: UiConfig,
    #[serde(default)]
    pub persistence: PersistenceConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct UiConfig {
    #[serde(default)]
    pub show_diagnostics: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrackerYamlConfig {
    #[serde(default = "default_lost_track_buffer")]
    pub lost_track_buffer: usize,
    #[serde(default = "default_conf")]
    pub track_activation_threshold: f32,
    #[serde(default = "default_min_consec")]
    pub minimum_consecutive_frames: usize,
    #[serde(default = "default_iou_first")]
    pub minimum_iou_threshold_first_assoc: f32,
    #[serde(default = "default_iou_second")]
    pub minimum_iou_threshold_second_assoc: f32,
}

impl Default for TrackerYamlConfig {
    fn default() -> Self {
        Self {
            lost_track_buffer: 90,
            track_activation_threshold: 0.2,
            minimum_consecutive_frames: 1,
            minimum_iou_threshold_first_assoc: 0.25,
            minimum_iou_threshold_second_assoc: 0.40,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StreamConfig {
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default = "default_true")]
    pub reconnect: bool,
    #[serde(default = "default_backoff")]
    pub backoff_sec: f64,
    #[serde(default = "default_queue_size")]
    pub queue_size: usize,
    #[serde(default = "default_gap_thresh")]
    pub gap_thresh_sec: f64,
    #[serde(default = "default_rtsp_timeout_sec")]
    pub rtsp_timeout_sec: f64,
    #[serde(default = "default_rtsp_probesize")]
    pub rtsp_probesize: u64,
    #[serde(default = "default_rtsp_analyzeduration_us")]
    pub rtsp_analyzeduration_us: u64,
    #[serde(default = "default_reconnecting_grace_sec")]
    pub reconnecting_grace_sec: f64,
}

impl Default for StreamConfig {
    fn default() -> Self {
        Self {
            source: None,
            reconnect: true,
            backoff_sec: 2.0,
            queue_size: 3,
            gap_thresh_sec: 0.5,
            rtsp_timeout_sec: default_rtsp_timeout_sec(),
            rtsp_probesize: default_rtsp_probesize(),
            rtsp_analyzeduration_us: default_rtsp_analyzeduration_us(),
            reconnecting_grace_sec: default_reconnecting_grace_sec(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DetectorConfig {
    #[serde(default = "default_conf")]
    pub conf: f32,
    #[serde(default = "default_model")]
    pub model: String,
    #[serde(default = "default_device")]
    pub device: String,
    #[serde(default = "default_dup_iou")]
    pub duplicate_iou: f32,
    #[serde(default = "default_imgsz")]
    pub imgsz: u32,
    #[serde(default = "default_batch_window")]
    pub batch_window_ms: f64,
    #[serde(default = "default_classes")]
    pub classes: Vec<i64>,
    #[serde(default = "default_min_area")]
    pub min_area: f64,
    #[serde(default = "default_truck_min_area")]
    pub truck_min_area: f64,
    #[serde(default = "default_truck_min_height_ratio")]
    pub truck_min_height_ratio: f64,
    #[serde(default = "default_car_min_area")]
    pub car_min_area: f64,
    #[serde(default)]
    pub bus_min_area: Option<f64>,
    #[serde(default)]
    pub bus_min_height_ratio: Option<f64>,
    #[serde(default = "default_bus_demote_conf")]
    pub bus_demote_conf: f32,
    #[serde(default = "default_true")]
    pub perspective_scaling: bool,
    #[serde(default = "default_scale_far")]
    pub scale_far: f64,
    #[serde(default = "default_scale_near")]
    pub scale_near: f64,
    #[serde(default = "default_night_mode")]
    pub night_mode: String,
    #[serde(default = "default_night_luma_enter")]
    pub night_luma_enter: f32,
    #[serde(default = "default_night_luma_exit")]
    pub night_luma_exit: f32,
    #[serde(default = "default_night_conf_boost")]
    pub night_conf_boost: f32,
    #[serde(default = "default_true")]
    pub night_glare_filter: bool,
    #[serde(default)]
    pub night_tone_map: bool,
    #[serde(default)]
    pub tracker_config: TrackerYamlConfig,
}

impl Default for DetectorConfig {
    fn default() -> Self {
        Self {
            conf: 0.2,
            model: "rtdetr-l.onnx".to_string(),
            device: "cuda:0".to_string(),
            duplicate_iou: 0.65,
            imgsz: 640,
            batch_window_ms: 4.0,
            classes: vec![2, 3, 5, 7],
            min_area: 20.0,
            truck_min_area: 12000.0,
            truck_min_height_ratio: 0.070,
            car_min_area: 3000.0,
            bus_min_area: None,
            bus_min_height_ratio: None,
            bus_demote_conf: 0.70,
            perspective_scaling: true,
            scale_far: 0.42,
            scale_near: 1.95,
            night_mode: "auto".to_string(),
            night_luma_enter: 65.0,
            night_luma_exit: 85.0,
            night_conf_boost: 0.08,
            night_glare_filter: true,
            night_tone_map: false,
            tracker_config: TrackerYamlConfig::default(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CounterConfig {
    #[serde(default = "default_dedup_cooldown")]
    pub dedup_cooldown_sec: f64,
    #[serde(default = "default_dedup_radius")]
    pub dedup_radius_px: f64,
    #[serde(default = "default_min_disp")]
    pub min_displacement_px: f64,
    #[serde(default = "default_class_window")]
    pub class_window: usize,
    #[serde(default = "default_lock_frames")]
    pub motor_lock_frames: usize,
    #[serde(default = "default_motor_flip_frames")]
    pub motor_flip_frames: usize,
    #[serde(default = "default_lock_frames")]
    pub car_lock_frames: usize,
    #[serde(default = "default_car_flip_frames")]
    pub car_flip_frames: usize,
    #[serde(default = "default_truck_confirm_frames")]
    pub truck_confirm_frames: usize,
    #[serde(default = "default_bus_promote_max_aspect")]
    pub bus_promote_max_aspect: f64,
    #[serde(default = "default_bus_truck_flip_frames")]
    pub bus_truck_flip_frames: usize,
    #[serde(default = "default_cabin_iou")]
    pub cabin_iou: f64,
    #[serde(default = "default_cabin_area_ratio")]
    pub cabin_area_ratio: f64,
    #[serde(default = "default_still_count_frames")]
    pub still_count_frames: usize,
    #[serde(default = "default_still_min_conf")]
    pub still_min_conf: f32,
    #[serde(default = "default_ghost_ttl_frames")]
    pub ghost_ttl_frames: usize,
    #[serde(default = "default_ghost_radius_px")]
    pub ghost_radius_px: f64,
    #[serde(default = "default_min_track_frames")]
    pub min_track_frames: usize,
    #[serde(default = "default_motion_mode")]
    pub motion_mode: String,
    #[serde(default = "default_motion_window")]
    pub motion_window_frames: usize,
    #[serde(default = "default_stop_speed")]
    pub stop_speed_px: f64,
    #[serde(default = "default_stop_frames")]
    pub stop_frames: usize,
    #[serde(default = "default_resume_disp")]
    pub resume_displacement_px: f64,
    #[serde(default = "default_creep_disp")]
    pub creep_displacement_px: f64,
    #[serde(default = "default_resume_frames")]
    pub resume_frames: usize,
    #[serde(default = "default_move_step")]
    pub move_step_px: f64,
    #[serde(default = "default_stationary_lock_iou")]
    pub stationary_lock_iou: f64,
    #[serde(default = "default_stationary_lock_clear")]
    pub stationary_lock_clear_frames: usize,
    #[serde(default = "default_true")]
    pub allow_overtake_cross_zone: bool,
    #[serde(default)]
    pub overtake_max_dist_px: Option<f64>,
    #[serde(default = "default_overtake_min_frames")]
    pub overtake_min_frames: usize,
    #[serde(default = "default_overtake_max_angle_deg")]
    pub overtake_max_angle_deg: f64,
    #[serde(default = "default_overtake_min_disp_mult")]
    pub overtake_min_disp_mult: f64,
    #[serde(default = "default_occlusion_ghost_ttl_mult")]
    pub occlusion_ghost_ttl_mult: f64,
    #[serde(default = "default_cabin_rel_speed")]
    pub cabin_rel_speed_px: f64,
}

impl Default for CounterConfig {
    fn default() -> Self {
        Self {
            dedup_cooldown_sec: 4.0,
            dedup_radius_px: 10.0,
            min_displacement_px: 12.0,
            class_window: 15,
            motor_lock_frames: 3,
            motor_flip_frames: 4,
            car_lock_frames: 3,
            car_flip_frames: 6,
            truck_confirm_frames: 5,
            bus_promote_max_aspect: 3.0,
            bus_truck_flip_frames: 4,
            cabin_iou: 0.6,
            cabin_area_ratio: 0.55,
            still_count_frames: 30,
            still_min_conf: 0.35,
            ghost_ttl_frames: 12,
            ghost_radius_px: 35.0,
            min_track_frames: 2,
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
            overtake_min_frames: 4,
            overtake_max_angle_deg: 45.0,
            overtake_min_disp_mult: 2.0,
            occlusion_ghost_ttl_mult: 2.5,
            cabin_rel_speed_px: 3.0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PersistenceConfig {
    #[serde(default = "default_stats_file")]
    pub stats_file: String,
    #[serde(default = "default_save_interval")]
    pub save_interval_sec: u64,
    #[serde(default = "default_min_persist")]
    pub min_persist_uptime_seconds: u64,
}

impl Default for PersistenceConfig {
    fn default() -> Self {
        Self {
            stats_file: "logs/daily_stats.json".to_string(),
            save_interval_sec: 5,
            min_persist_uptime_seconds: 900,
        }
    }
}

fn default_true() -> bool { true }
fn is_true(v: &bool) -> bool { *v }
fn default_backoff() -> f64 { 2.0 }
fn default_queue_size() -> usize { 3 }
fn default_gap_thresh() -> f64 { 0.5 }
fn default_rtsp_timeout_sec() -> f64 { 15.0 }
fn default_rtsp_probesize() -> u64 { 1_000_000 }
fn default_rtsp_analyzeduration_us() -> u64 { 2_000_000 }
fn default_reconnecting_grace_sec() -> f64 { 4.0 }
fn default_conf() -> f32 { 0.2 }
fn default_model() -> String { "rtdetr-l.onnx".to_string() }
fn default_device() -> String { "cuda:0".to_string() }
fn default_dup_iou() -> f32 { 0.65 }
fn default_imgsz() -> u32 { 640 }
fn default_batch_window() -> f64 { 4.0 }
fn default_classes() -> Vec<i64> { vec![2, 3, 5, 7] }
fn default_min_area() -> f64 { 20.0 }
fn default_truck_min_area() -> f64 { 12000.0 }
fn default_truck_min_height_ratio() -> f64 { 0.070 }
fn default_car_min_area() -> f64 { 3000.0 }
fn default_bus_demote_conf() -> f32 { 0.70 }
fn default_scale_far() -> f64 { 0.42 }
fn default_scale_near() -> f64 { 1.95 }
fn default_dedup_cooldown() -> f64 { 4.0 }
fn default_dedup_radius() -> f64 { 10.0 }
fn default_min_disp() -> f64 { 12.0 }
fn default_class_window() -> usize { 15 }
fn default_lost_track_buffer() -> usize { 90 }
fn default_min_consec() -> usize { 1 }
fn default_iou_first() -> f32 { 0.25 }
fn default_iou_second() -> f32 { 0.40 }
fn default_night_mode() -> String { "auto".to_string() }
fn default_night_luma_enter() -> f32 { 65.0 }
fn default_night_luma_exit() -> f32 { 85.0 }
fn default_night_conf_boost() -> f32 { 0.08 }
fn default_overtake_min_frames() -> usize { 4 }
fn default_overtake_max_angle_deg() -> f64 { 45.0 }
fn default_overtake_min_disp_mult() -> f64 { 2.0 }
fn default_occlusion_ghost_ttl_mult() -> f64 { 2.5 }
fn default_lock_frames() -> usize { 3 }
fn default_motor_flip_frames() -> usize { 4 }
fn default_car_flip_frames() -> usize { 6 }
fn default_truck_confirm_frames() -> usize { 5 }
fn default_bus_promote_max_aspect() -> f64 { 3.0 }
fn default_bus_truck_flip_frames() -> usize { 4 }
fn default_cabin_iou() -> f64 { 0.6 }
fn default_cabin_area_ratio() -> f64 { 0.55 }
fn default_still_count_frames() -> usize { 30 }
fn default_still_min_conf() -> f32 { 0.35 }
fn default_ghost_ttl_frames() -> usize { 12 }
fn default_ghost_radius_px() -> f64 { 35.0 }
fn default_min_track_frames() -> usize { 2 }
fn default_motion_mode() -> String { "legacy".to_string() }
fn default_motion_window() -> usize { 5 }
fn default_stop_speed() -> f64 { 1.5 }
fn default_stop_frames() -> usize { 10 }
fn default_resume_disp() -> f64 { 22.0 }
fn default_creep_disp() -> f64 { 45.0 }
fn default_resume_frames() -> usize { 3 }
fn default_move_step() -> f64 { 2.0 }
fn default_stationary_lock_iou() -> f64 { 0.5 }
fn default_stationary_lock_clear() -> usize { 15 }
fn default_cabin_rel_speed() -> f64 { 3.0 }
fn default_stats_file() -> String { "logs/daily_stats.json".to_string() }
fn default_save_interval() -> u64 { 5 }
fn default_min_persist() -> u64 { 900 }

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CanonicalZone {
    pub id: String,
    pub name: String,
    pub direction: String,
    pub color: String,
    pub points: Vec<[i32; 2]>,
    pub polygon: Vec<[i32; 2]>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RawZoneYaml {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub direction: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    pub polygon: Vec<[i32; 2]>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum SourceValue {
    Int(i64),
    Str(String),
}

impl SourceValue {
    pub fn as_display_string(&self) -> String {
        match self {
            SourceValue::Int(i) => i.to_string(),
            SourceValue::Str(s) => s.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RawNode {
    pub id: String,
    #[serde(default)]
    pub nama: Option<String>,
    #[serde(default)]
    pub lat: Option<f64>,
    #[serde(default)]
    pub lng: Option<f64>,
    #[serde(default)]
    pub source: Option<SourceValue>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub truck_min_area: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub car_min_area: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bus_min_area: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bus_min_height_ratio: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scale_far: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scale_near: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub truck_min_height_ratio: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allowed_directions: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub motion_mode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min_track_frames: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_overtake_cross_zone: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub overtake_max_dist_px: Option<f64>,
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub zones: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct NodesDoc {
    #[serde(default)]
    pub nodes: Vec<RawNode>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PublicNodeConfig {
    pub id: String,
    pub nama: String,
    pub lat: Option<f64>,
    pub lng: Option<f64>,
    pub source: String,
    pub truck_min_area: Option<f64>,
    pub car_min_area: Option<f64>,
    pub bus_min_area: Option<f64>,
    pub bus_min_height_ratio: Option<f64>,
    pub scale_far: Option<f64>,
    pub scale_near: Option<f64>,
    pub truck_min_height_ratio: Option<f64>,
    pub allowed_directions: Option<Vec<String>>,
    pub enabled: bool,
    pub zones: Vec<CanonicalZone>,
}

impl RawNode {
    pub fn to_public(&self) -> PublicNodeConfig {
        let source = match &self.source {
            Some(SourceValue::Str(s)) => redact_url(&expand_source(s)),
            Some(SourceValue::Int(i)) => i.to_string(),
            None => String::new(),
        };
        let zones = match &self.zones {
            Some(v) => normalize_zones(Some(v), true, false).unwrap_or_default(),
            None => Vec::new(),
        };
        PublicNodeConfig {
            id: self.id.clone(),
            nama: self.nama.clone().unwrap_or_else(|| self.id.clone()),
            lat: self.lat,
            lng: self.lng,
            source,
            truck_min_area: self.truck_min_area,
            car_min_area: self.car_min_area,
            bus_min_area: self.bus_min_area,
            bus_min_height_ratio: self.bus_min_height_ratio,
            scale_far: self.scale_far,
            scale_near: self.scale_near,
            truck_min_height_ratio: self.truck_min_height_ratio,
            allowed_directions: self.allowed_directions.clone(),
            enabled: self.enabled,
            zones,
        }
    }
}

pub fn detect_project_root(explicit: Option<PathBuf>) -> PathBuf {
    if let Some(p) = explicit {
        return p;
    }
    if let Ok(cwd) = std::env::current_dir() {
        for anc in cwd.ancestors() {
            if anc.join("config").join("nodes.yaml").exists() {
                return anc.to_path_buf();
            }
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        for anc in exe.ancestors() {
            if anc.join("config").join("nodes.yaml").exists() {
                return anc.to_path_buf();
            }
        }
    }
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

fn is_py_whitespace(c: char) -> bool {
    c.is_whitespace() || matches!(c, '\u{001C}'..='\u{001F}')
}

/// Mask `user:pass@` in URLs matching `^[a-zA-Z][a-zA-Z0-9+.-]*://([^/@:\s]+):([^/\s]+)@`.
pub fn redact_url(url: &str) -> String {
    let bytes = url.as_bytes();
    if !bytes.first().is_some_and(u8::is_ascii_alphabetic) {
        return url.to_owned();
    }
    let mut i = 1;
    while i < bytes.len()
        && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'+' | b'.' | b'-'))
    {
        i += 1;
    }
    if !bytes.get(i..i + 3).is_some_and(|s| s == b"://") {
        return url.to_owned();
    }
    let scheme_end = i + 3;
    let rest = &url[scheme_end..];
    let mut user_bytes = 0;
    for c in rest.chars() {
        if c == ':' {
            break;
        }
        if c == '/' || c == '@' || is_py_whitespace(c) {
            return url.to_owned();
        }
        user_bytes += c.len_utf8();
    }
    if user_bytes == 0 || !rest.as_bytes().get(user_bytes).is_some_and(|&b| b == b':') {
        return url.to_owned();
    }

    let pass_start = scheme_end + user_bytes + 1;
    let mut last_at = None;
    for (rel, c) in url[pass_start..].char_indices() {
        if c == '/' || is_py_whitespace(c) {
            break;
        }
        if c == '@' {
            last_at = Some(pass_start + rel);
        }
    }
    match last_at {
        Some(at_idx) if at_idx > pass_start => {
            let mut out = String::with_capacity(scheme_end + 8 + (url.len() - at_idx - 1));
            out.push_str(&url[..scheme_end]);
            out.push_str("***:***@");
            out.push_str(&url[at_idx + 1..]);
            out
        }
        _ => url.to_owned(),
    }
}

pub fn expand_source(src: &str) -> String {
    let mut out = String::with_capacity(src.len() + 16);
    let bytes = src.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'{'
            && let Some(rel_end) = src[i + 1..].find('}')
        {
            let end = i + 1 + rel_end;
            let token = &src[i + 1..end];
            let env_key = if token == "user" {
                Some("CCTV_USER".to_string())
            } else if token == "pass" {
                Some("CCTV_PASS".to_string())
            } else if let Some(suf) = token.strip_prefix("user_") {
                if !suf.is_empty() && suf.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                    Some(format!("CCTV_USER_{}", suf.to_ascii_uppercase()))
                } else {
                    None
                }
            } else if let Some(suf) = token.strip_prefix("pass_") {
                if !suf.is_empty() && suf.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                    Some(format!("CCTV_PASS_{}", suf.to_ascii_uppercase()))
                } else {
                    None
                }
            } else {
                None
            };
            if let Some(k) = env_key
                && let Ok(val) = std::env::var(&k)
                && !val.is_empty()
            {
                out.push_str(&val);
                i = end + 1;
                continue;
            }
        }
        let ch = src[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn is_valid_hex_color(s: &str) -> bool {
    let Some(hex) = s.strip_prefix('#') else {
        return false;
    };
    (hex.len() == 3 || hex.len() == 6) && hex.chars().all(|c| c.is_ascii_hexdigit())
}

fn is_valid_direction(d: &str) -> bool {
    matches!(
        d,
        "all" | "up" | "down" | "left" | "right"
            | "up-left" | "up-right" | "down-left" | "down-right"
    )
}

fn is_point_pair(v: &Value) -> bool {
    let Some(arr) = v.as_array() else {
        return false;
    };
    arr.len() == 2 && arr[0].as_f64().is_some() && arr[1].as_f64().is_some()
}

fn clean_polygon_points(pts: Option<&Value>, label: &str) -> Result<Vec<[i32; 2]>, String> {
    let Some(arr) = pts.and_then(|v| v.as_array()) else {
        return Err(format!("{label} needs >= 3 points"));
    };
    if arr.len() < 3 {
        return Err(format!("{label} needs >= 3 points"));
    }
    let mut out = Vec::with_capacity(arr.len());
    for p in arr {
        let Some(pair) = p.as_array() else {
            return Err(format!("{label} points must be [x, y]"));
        };
        if pair.len() != 2 {
            return Err(format!("{label} points must be [x, y]"));
        }
        if pair[0].is_boolean() || pair[1].is_boolean() {
            return Err(format!("{label} points must be numeric"));
        }
        let (Some(x), Some(y)) = (pair[0].as_f64(), pair[1].as_f64()) else {
            return Err(format!("{label} points must be numeric"));
        };
        if !x.is_finite() || !y.is_finite() {
            return Err(format!("{label} points must be finite"));
        }
        out.push([x.round() as i32, y.round() as i32]);
    }
    Ok(out)
}

fn next_zone_id(used: &mut HashSet<String>) -> String {
    let mut idx = 1usize;
    loop {
        let cand = format!("zone_{idx}");
        if !used.contains(&cand) {
            used.insert(cand.clone());
            return cand;
        }
        idx += 1;
    }
}

fn default_zone_entry() -> CanonicalZone {
    let pts = DEFAULT_NODE_ZONE_POLYGON.to_vec();
    CanonicalZone {
        id: "zone_1".to_string(),
        name: "Utama".to_string(),
        direction: "all".to_string(),
        color: LEGACY_DEFAULT_COLOR.to_string(),
        points: pts.clone(),
        polygon: pts,
    }
}

pub fn normalize_zones(
    raw_zones: Option<&Value>,
    allow_empty: bool,
    default_on_none: bool,
) -> Result<Vec<CanonicalZone>, String> {
    let Some(raw) = raw_zones else {
        if default_on_none {
            return Ok(vec![default_zone_entry()]);
        }
        if allow_empty {
            return Ok(Vec::new());
        }
        return Err("zones is required".to_string());
    };

    if raw.is_null() {
        if default_on_none {
            return Ok(vec![default_zone_entry()]);
        }
        if allow_empty {
            return Ok(Vec::new());
        }
        return Err("zones is required".to_string());
    }

    let Some(list) = raw.as_array() else {
        return Err("zones must be a list".to_string());
    };
    if list.is_empty() {
        if default_on_none {
            return Ok(vec![default_zone_entry()]);
        }
        if allow_empty {
            return Ok(Vec::new());
        }
        return Err("zones must contain at least 1 zone".to_string());
    }

    let normalized_input: Vec<Value> =
        if list.len() >= 3 && list.iter().all(is_point_pair) {
            vec![Value::Array(list.clone())]
        } else {
            list.clone()
        };

    let mut used_ids = HashSet::new();
    for z in &normalized_input {
        if let Some(obj) = z.as_object()
            && let Some(raw_id) = obj.get("id").and_then(|v| v.as_str())
        {
            let zid = raw_id.trim();
            if !zid.is_empty() {
                if !used_ids.insert(zid.to_string()) {
                    return Err(format!("duplicate zone id: {zid}"));
                }
            }
        }
    }

    let total_zones = normalized_input.len();
    let mut out = Vec::with_capacity(total_zones);
    for (idx, z) in normalized_input.iter().enumerate() {
        if z.is_array() {
            let pts = clean_polygon_points(Some(z), &format!("zone[{idx}].points"))?;
            let zid = next_zone_id(&mut used_ids);
            let name = if total_zones == 1 {
                "Utama".to_string()
            } else {
                format!("Zona {}", idx + 1)
            };
            let color = if total_zones == 1 {
                LEGACY_DEFAULT_COLOR.to_string()
            } else {
                ZONE_COLOR_PALETTE[idx % ZONE_COLOR_PALETTE.len()].to_string()
            };
            out.push(CanonicalZone {
                id: zid,
                name,
                direction: "all".to_string(),
                color,
                points: pts.clone(),
                polygon: pts,
            });
            continue;
        }

        let Some(obj) = z.as_object() else {
            return Err(format!("zone[{idx}] must be an object or polygon"));
        };

        let pts_val = obj
            .get("points")
            .filter(|v| !v.is_null())
            .or_else(|| obj.get("polygon"));
        let pts = clean_polygon_points(pts_val, &format!("zone[{idx}].points"))?;

        let zid = match obj.get("id").and_then(|v| v.as_str()).map(str::trim) {
            Some(s) if !s.is_empty() => s.to_string(),
            _ => next_zone_id(&mut used_ids),
        };

        let name = if let Some(v) = obj.get("name") {
            let raw_name = v.as_str().unwrap_or("").trim();
            if raw_name.is_empty() {
                return Err(format!("zone[{idx}].name cannot be empty"));
            }
            raw_name.to_string()
        } else if obj.contains_key("points") && !obj.contains_key("polygon") {
            return Err(format!("zone[{idx}].name is required"));
        } else if total_zones == 1 {
            "Utama".to_string()
        } else {
            format!("Zona {}", idx + 1)
        };

        let direction = match obj.get("direction").and_then(|v| v.as_str()) {
            Some(d) => {
                let dl = d.trim().to_ascii_lowercase();
                if !is_valid_direction(&dl) {
                    return Err(format!("zone[{idx}].direction invalid: {d}"));
                }
                dl
            }
            None => "all".to_string(),
        };

        let color = match obj.get("color").and_then(|v| v.as_str()) {
            Some(c) if !c.trim().is_empty() => {
                let ct = c.trim();
                if !is_valid_hex_color(ct) {
                    return Err(format!("zone[{idx}].color invalid hex: {c}"));
                }
                ct.to_string()
            }
            _ => {
                if total_zones == 1 {
                    LEGACY_DEFAULT_COLOR.to_string()
                } else {
                    ZONE_COLOR_PALETTE[idx % ZONE_COLOR_PALETTE.len()].to_string()
                }
            }
        };

        out.push(CanonicalZone {
            id: zid,
            name,
            direction,
            color,
            points: pts.clone(),
            polygon: pts,
        });
    }

    Ok(out)
}

pub fn load_settings(path: &Path) -> anyhow::Result<Settings> {
    if !path.exists() {
        return Ok(Settings::default());
    }
    let raw = std::fs::read_to_string(path)?;
    let parsed: Settings = serde_yaml_ng::from_str(&raw)?;
    Ok(parsed)
}

pub fn load_nodes(path: &Path) -> anyhow::Result<Vec<RawNode>> {
    if !path.exists() {
        return Ok(Vec::new());
    }
    let raw = std::fs::read_to_string(path)?;
    if raw.trim().is_empty() {
        return Ok(Vec::new());
    }
    let doc: NodesDoc = serde_yaml_ng::from_str(&raw)?;
    Ok(doc.nodes)
}

fn leading_comments(text: &str) -> String {
    let mut lines = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            lines.push(line);
        } else {
            break;
        }
    }
    lines.join("\n")
}

pub fn atomic_replace(tmp: &Path, dest: &Path) -> std::io::Result<()> {
    match std::fs::rename(tmp, dest) {
        Ok(()) => Ok(()),
        Err(e) => {
            if dest.exists() {
                let _ = std::fs::remove_file(dest);
                std::fs::rename(tmp, dest)
            } else {
                Err(e)
            }
        }
    }
}

fn atomic_write_nodes(path: &Path, raw_text: &str, nodes: &[RawNode]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let doc = NodesDoc {
        nodes: nodes.to_vec(),
    };
    let body = serde_yaml_ng::to_string(&doc).map_err(|e| e.to_string())?;
    let header = leading_comments(raw_text);
    let content = if header.is_empty() {
        body
    } else {
        format!("{header}\n{body}")
    };
    let tmp = path.with_extension("yaml.tmp");
    std::fs::write(&tmp, content).map_err(|e| e.to_string())?;
    atomic_replace(&tmp, path).map_err(|e| e.to_string())?;
    Ok(())
}

fn canonical_to_yaml_value(zones: &[CanonicalZone]) -> Value {
    let arr: Vec<Value> = zones
        .iter()
        .map(|z| {
            serde_json::json!({
                "id": z.id,
                "name": z.name,
                "direction": z.direction,
                "color": z.color,
                "polygon": z.polygon,
            })
        })
        .collect();
    Value::Array(arr)
}

fn validate_coord(val: Option<&Value>, name: &str, lo: f64, hi: f64) -> Result<f64, String> {
    let Some(v) = val else {
        return Err(format!("{name} is required"));
    };
    if v.is_null() || v.is_boolean() {
        return Err(format!("{name} is required"));
    }
    let num = if let Some(n) = v.as_f64() {
        n
    } else if let Some(s) = v.as_str() {
        s.trim()
            .parse::<f64>()
            .map_err(|_| format!("{name} must be a number"))?
    } else {
        return Err(format!("{name} must be a number"));
    };
    if !num.is_finite() || num < lo || num > hi {
        return Err(format!("{name} must be between {lo} and {hi}"));
    }
    Ok((num * 1_000_000.0).round() / 1_000_000.0)
}

fn validate_source(val: Option<&Value>) -> Result<SourceValue, String> {
    let Some(v) = val else {
        return Err("source is required".to_string());
    };
    if v.is_null() || v.is_boolean() {
        return Err("source is required".to_string());
    }
    if let Some(i) = v.as_i64() {
        if i < 0 {
            return Err("source index must be >= 0".to_string());
        }
        return Ok(SourceValue::Int(i));
    }
    let text = v.as_str().unwrap_or("").trim().to_string();
    if text.is_empty() {
        return Err("source is required".to_string());
    }
    if text.chars().all(|c| c.is_ascii_digit())
        && let Ok(i) = text.parse::<i64>()
    {
        return Ok(SourceValue::Int(i));
    }
    Ok(SourceValue::Str(text))
}

fn is_valid_node_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 48
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn next_node_id(existing: &HashSet<String>) -> String {
    let mut max_num = 0usize;
    for nid in existing {
        if let Some(rest) = nid.strip_prefix("node_")
            && let Ok(n) = rest.parse::<usize>()
        {
            max_num = max_num.max(n);
        }
    }
    let mut cand = max_num + 1;
    loop {
        let s = format!("node_{cand:02}");
        if !existing.contains(&s) {
            return s;
        }
        cand += 1;
    }
}

fn opt_pos_float(val: Option<&Value>, default: Option<f64>) -> Option<f64> {
    match val {
        None | Some(Value::Null) => default,
        Some(v) => v.as_f64().or_else(|| v.as_str()?.trim().parse().ok()),
    }
}

pub fn create_node_entry(
    path: &Path,
    payload: &Value,
) -> Result<RawNode, (StatusCode, String)> {
    let Some(obj) = payload.as_object() else {
        return Err((StatusCode::BAD_REQUEST, "payload must be an object".to_string()));
    };

    let raw_text = std::fs::read_to_string(path).unwrap_or_default();
    let mut nodes = load_nodes(path).map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let existing_ids: HashSet<String> = nodes.iter().map(|n| n.id.clone()).collect();

    let node_id = match obj.get("id").and_then(|v| v.as_str()).map(str::trim) {
        Some(s) if !s.is_empty() => {
            if !is_valid_node_id(s) {
                return Err((StatusCode::BAD_REQUEST, "invalid node id".to_string()));
            }
            if existing_ids.contains(s) {
                return Err((StatusCode::CONFLICT, format!("duplicate node id: {s}")));
            }
            s.to_string()
        }
        _ => next_node_id(&existing_ids),
    };

    let nama = obj
        .get("nama")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| (StatusCode::BAD_REQUEST, "nama is required".to_string()))?
        .to_string();

    let lat = validate_coord(obj.get("lat"), "lat", -90.0, 90.0)
        .map_err(|e| (StatusCode::BAD_REQUEST, e))?;
    let lng = validate_coord(obj.get("lng"), "lng", -180.0, 180.0)
        .map_err(|e| (StatusCode::BAD_REQUEST, e))?;
    let source =
        validate_source(obj.get("source")).map_err(|e| (StatusCode::BAD_REQUEST, e))?;

    let zones = normalize_zones(obj.get("zones"), false, true)
        .map_err(|e| (StatusCode::BAD_REQUEST, e))?;

    let allowed_directions = obj.get("allowed_directions").and_then(|v| {
        v.as_array().map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_str().map(|s| s.trim().to_ascii_lowercase()))
                .filter(|s| is_valid_direction(s))
                .collect::<Vec<_>>()
        })
    });

    let new_node = RawNode {
        id: node_id,
        nama: Some(nama),
        lat: Some(lat),
        lng: Some(lng),
        source: Some(source),
        truck_min_area: opt_pos_float(obj.get("truck_min_area"), Some(DEFAULT_NODE_TRUCK_MIN_AREA)),
        car_min_area: opt_pos_float(obj.get("car_min_area"), None),
        bus_min_area: opt_pos_float(obj.get("bus_min_area"), None),
        bus_min_height_ratio: opt_pos_float(obj.get("bus_min_height_ratio"), None),
        scale_far: opt_pos_float(obj.get("scale_far"), Some(DEFAULT_NODE_SCALE_FAR)),
        scale_near: opt_pos_float(obj.get("scale_near"), Some(DEFAULT_NODE_SCALE_NEAR)),
        truck_min_height_ratio: opt_pos_float(obj.get("truck_min_height_ratio"), None),
        allowed_directions,
        motion_mode: None,
        min_track_frames: None,
        allow_overtake_cross_zone: None,
        overtake_max_dist_px: None,
        enabled: obj.get("enabled").and_then(Value::as_bool).unwrap_or(true),
        zones: Some(canonical_to_yaml_value(&zones)),
    };

    nodes.push(new_node.clone());
    atomic_write_nodes(path, &raw_text, &nodes)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?;

    Ok(new_node)
}

pub fn update_node_entry(
    path: &Path,
    node_id: &str,
    payload: &Value,
) -> Result<(RawNode, bool), (StatusCode, String)> {
    let Some(obj) = payload.as_object() else {
        return Err((StatusCode::BAD_REQUEST, "payload must be an object".to_string()));
    };

    let raw_text = std::fs::read_to_string(path).unwrap_or_default();
    let mut nodes = load_nodes(path).map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let Some(node) = nodes.iter_mut().find(|n| n.id == node_id) else {
        return Err((StatusCode::NOT_FOUND, format!("Node {node_id} not found")));
    };

    if let Some(v) = obj.get("nama") {
        let nama = v.as_str().unwrap_or("").trim();
        if nama.is_empty() {
            return Err((StatusCode::BAD_REQUEST, "nama cannot be empty".to_string()));
        }
        node.nama = Some(nama.to_string());
    }
    if obj.contains_key("lat") {
        node.lat = Some(
            validate_coord(obj.get("lat"), "lat", -90.0, 90.0)
                .map_err(|e| (StatusCode::BAD_REQUEST, e))?,
        );
    }
    if obj.contains_key("lng") {
        node.lng = Some(
            validate_coord(obj.get("lng"), "lng", -180.0, 180.0)
                .map_err(|e| (StatusCode::BAD_REQUEST, e))?,
        );
    }

    let mut source_changed = false;
    if let Some(src_val) = obj.get("source") {
        let is_empty_or_redacted = src_val.is_null()
            || src_val
                .as_str()
                .is_some_and(|s| s.trim().is_empty() || s.contains("***:***@"));
        if !is_empty_or_redacted {
            let incoming =
                validate_source(Some(src_val)).map_err(|e| (StatusCode::BAD_REQUEST, e))?;
            let old_redacted = match &node.source {
                Some(SourceValue::Str(s)) => redact_url(&expand_source(s)),
                Some(SourceValue::Int(i)) => i.to_string(),
                None => String::new(),
            };
            if incoming.as_display_string() != old_redacted {
                let old_display = node
                    .source
                    .as_ref()
                    .map(|s| s.as_display_string())
                    .unwrap_or_default();
                if incoming.as_display_string() != old_display {
                    source_changed = true;
                }
                node.source = Some(incoming);
            }
        }
    }

    if let Some(en) = obj.get("enabled").and_then(Value::as_bool) {
        node.enabled = en;
    }
    if obj.contains_key("allowed_directions") {
        match obj.get("allowed_directions") {
            None | Some(Value::Null) => node.allowed_directions = None,
            Some(Value::Array(arr)) => {
                let dirs: Vec<String> = arr
                    .iter()
                    .filter_map(|x| x.as_str().map(|s| s.trim().to_ascii_lowercase()))
                    .filter(|s| is_valid_direction(s))
                    .collect();
                node.allowed_directions = if dirs.is_empty() { None } else { Some(dirs) };
            }
            _ => {
                return Err((
                    StatusCode::BAD_REQUEST,
                    "allowed_directions must be an array".to_string(),
                ));
            }
        }
    }

    if obj.contains_key("truck_min_area") {
        node.truck_min_area = opt_pos_float(obj.get("truck_min_area"), node.truck_min_area);
    }
    if obj.contains_key("car_min_area") {
        node.car_min_area = opt_pos_float(obj.get("car_min_area"), None);
    }
    if obj.contains_key("bus_min_area") {
        node.bus_min_area = opt_pos_float(obj.get("bus_min_area"), None);
    }
    if obj.contains_key("bus_min_height_ratio") {
        node.bus_min_height_ratio = opt_pos_float(obj.get("bus_min_height_ratio"), None);
    }
    if obj.contains_key("scale_far") {
        node.scale_far = opt_pos_float(obj.get("scale_far"), node.scale_far);
    }
    if obj.contains_key("scale_near") {
        node.scale_near = opt_pos_float(obj.get("scale_near"), node.scale_near);
    }
    if obj.contains_key("truck_min_height_ratio") {
        node.truck_min_height_ratio = opt_pos_float(obj.get("truck_min_height_ratio"), None);
    }
    if obj.contains_key("zones") {
        let z = normalize_zones(obj.get("zones"), false, false)
            .map_err(|e| (StatusCode::BAD_REQUEST, e))?;
        node.zones = Some(canonical_to_yaml_value(&z));
    }

    let updated = node.clone();
    atomic_write_nodes(path, &raw_text, &nodes)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?;

    Ok((updated, source_changed))
}

pub fn set_node_enabled_entry(
    path: &Path,
    node_id: &str,
    enabled: Option<bool>,
) -> Result<RawNode, (StatusCode, String)> {
    let raw_text = std::fs::read_to_string(path).unwrap_or_default();
    let mut nodes = load_nodes(path).map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let Some(node) = nodes.iter_mut().find(|n| n.id == node_id) else {
        return Err((StatusCode::NOT_FOUND, format!("Node {node_id} not found")));
    };
    node.enabled = enabled.unwrap_or(!node.enabled);
    let updated = node.clone();
    atomic_write_nodes(path, &raw_text, &nodes)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?;
    Ok(updated)
}

pub fn delete_node_entry(path: &Path, node_id: &str) -> Result<(), (StatusCode, String)> {
    let raw_text = std::fs::read_to_string(path).unwrap_or_default();
    let mut nodes = load_nodes(path).map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let before = nodes.len();
    nodes.retain(|n| n.id != node_id);
    if nodes.len() == before {
        return Err((StatusCode::NOT_FOUND, format!("Node {node_id} not found")));
    }
    atomic_write_nodes(path, &raw_text, &nodes)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?;
    Ok(())
}

pub fn save_zones_entry(
    path: &Path,
    node_id: &str,
    zones: Vec<CanonicalZone>,
) -> Result<Vec<CanonicalZone>, (StatusCode, String)> {
    let raw_text = std::fs::read_to_string(path).unwrap_or_default();
    let mut nodes = load_nodes(path).map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let Some(node) = nodes.iter_mut().find(|n| n.id == node_id) else {
        return Err((StatusCode::NOT_FOUND, format!("Node {node_id} not found")));
    };
    node.zones = Some(canonical_to_yaml_value(&zones));
    atomic_write_nodes(path, &raw_text, &nodes)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?;
    Ok(zones)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_redact_url() {
        assert_eq!(
            redact_url("rtsp://admin:secret123@10.26.110.128/h264/ch1/main/av_stream"),
            "rtsp://***:***@10.26.110.128/h264/ch1/main/av_stream"
        );
        assert_eq!(
            redact_url("http://127.0.0.1:8000/stream"),
            "http://127.0.0.1:8000/stream"
        );
        assert_eq!(redact_url("0"), "0");
    }

    #[test]
    fn test_normalize_zones_legacy_and_multi() {
        let legacy = serde_json::json!([[0, 0], [100, 0], [100, 100]]);
        let res = normalize_zones(Some(&legacy), false, false).unwrap();
        assert_eq!(res.len(), 1);
        assert_eq!(res[0].name, "Utama");
        assert_eq!(res[0].color, LEGACY_DEFAULT_COLOR);
        assert_eq!(res[0].points.len(), 3);
        assert_eq!(res[0].polygon, res[0].points);

        let multi = serde_json::json!([
            {"name": "Utara", "direction": "up", "points": [[1,2],[3,4],[5,6]]},
            {"name": "Selatan", "direction": "down", "points": [[10,20],[30,40],[50,60]]}
        ]);
        let res2 = normalize_zones(Some(&multi), false, false).unwrap();
        assert_eq!(res2.len(), 2);
        assert_eq!(res2[0].id, "zone_1");
        assert_eq!(res2[0].direction, "up");
        assert_eq!(res2[1].id, "zone_2");
        assert_eq!(res2[1].color, ZONE_COLOR_PALETTE[1]);
    }

    #[test]
    fn test_settings_yaml_full_parity() {
        let yaml = r#"
detector:
  conf: 0.22
  tracker_config:
    lost_track_buffer: 75
    track_activation_threshold: 0.25
    minimum_consecutive_frames: 2
    minimum_iou_threshold_first_assoc: 0.30
    minimum_iou_threshold_second_assoc: 0.70
counter:
  motor_lock_frames: 4
  motor_flip_frames: 5
  car_lock_frames: 3
  car_flip_frames: 7
  truck_confirm_frames: 6
  cabin_iou: 0.58
  cabin_area_ratio: 0.52
  still_count_frames: 25
  still_min_conf: 0.40
  ghost_ttl_frames: 10
  ghost_radius_px: 42.0
  min_track_frames: 3
  motion_mode: stop_and_go
  motion_window_frames: 6
  stop_speed_px: 1.8
  stop_frames: 12
  resume_displacement_px: 24.0
  creep_displacement_px: 48.0
  resume_frames: 4
  move_step_px: 2.2
  stationary_lock_iou: 0.55
  stationary_lock_clear_frames: 18
  allow_overtake_cross_zone: true
  cabin_rel_speed_px: 3.5
ui:
  show_diagnostics: true
"#;
        let s: Settings = serde_yaml_ng::from_str(yaml).unwrap();
        assert!((s.stream.rtsp_timeout_sec - 15.0).abs() < 1e-6);
        assert_eq!(s.stream.rtsp_probesize, 1_000_000);
        assert_eq!(s.stream.rtsp_analyzeduration_us, 2_000_000);
        assert!((s.stream.reconnecting_grace_sec - 4.0).abs() < 1e-6);
        assert_eq!(s.detector.tracker_config.lost_track_buffer, 75);
        assert_eq!(s.detector.tracker_config.minimum_consecutive_frames, 2);
        assert_eq!(s.detector.night_mode, "auto");
        assert_eq!(s.detector.night_luma_enter, 65.0);
        assert_eq!(s.detector.night_luma_exit, 85.0);
        assert_eq!(s.detector.night_conf_boost, 0.08);
        assert!(s.detector.night_glare_filter);
        assert!(!s.detector.night_tone_map);
        assert_eq!(s.detector.bus_min_area, None);
        assert_eq!(s.detector.bus_min_height_ratio, None);
        assert!((s.detector.bus_demote_conf - 0.70).abs() < 1e-6);
        assert_eq!(s.counter.motor_flip_frames, 5);
        assert_eq!(s.counter.ghost_ttl_frames, 10);
        assert_eq!(s.counter.min_track_frames, 3);
        assert_eq!(s.counter.motion_mode, "stop_and_go");
        assert_eq!(s.counter.motion_window_frames, 6);
        assert_eq!(s.counter.stop_frames, 12);
        assert!(s.counter.allow_overtake_cross_zone);
        assert_eq!(s.counter.overtake_min_frames, 4);
        assert_eq!(s.counter.overtake_max_angle_deg, 45.0);
        assert_eq!(s.counter.overtake_min_disp_mult, 2.0);
        assert_eq!(s.counter.occlusion_ghost_ttl_mult, 2.5);
        assert!((s.counter.bus_promote_max_aspect - 3.0).abs() < 1e-6);
        assert_eq!(s.counter.bus_truck_flip_frames, 4);
        assert!(s.ui.show_diagnostics);
    }

    #[test]
    fn test_settings_repo_yaml_loads() {
        let root = detect_project_root(None);
        let s = load_settings(&root.join("config").join("settings.yaml")).unwrap();
        assert!((s.stream.gap_thresh_sec - 0.35).abs() < 1e-6);
        assert!((s.stream.rtsp_timeout_sec - 15.0).abs() < 1e-6);
        assert_eq!(s.stream.rtsp_probesize, 1_000_000);
        assert_eq!(s.stream.rtsp_analyzeduration_us, 2_000_000);
        assert!((s.stream.reconnecting_grace_sec - 4.0).abs() < 1e-6);
        assert!((s.detector.tracker_config.minimum_iou_threshold_second_assoc - 0.40).abs() < 1e-6);
        assert_eq!(s.detector.bus_min_area, None);
        assert_eq!(s.detector.bus_min_height_ratio, None);
        assert!((s.detector.bus_demote_conf - 1.0).abs() < 1e-6);
        assert_eq!(s.counter.overtake_max_dist_px, Some(120.0));
        assert_eq!(s.counter.overtake_min_frames, 4);
        assert_eq!(s.counter.overtake_max_angle_deg, 45.0);
        assert_eq!(s.counter.overtake_min_disp_mult, 2.0);
        assert_eq!(s.counter.occlusion_ghost_ttl_mult, 2.5);
        assert!((s.counter.bus_promote_max_aspect - 3.0).abs() < 1e-6);
        assert_eq!(s.counter.bus_truck_flip_frames, 4);
        assert_eq!(s.detector.night_mode, "auto");
        let nodes = load_nodes(&root.join("config").join("nodes.yaml")).unwrap();
        let n06 = nodes.iter().find(|n| n.id == "node_06").unwrap();
        assert_eq!(n06.scale_far, Some(0.22));
        assert_eq!(n06.scale_near, Some(2.35));
        assert_eq!(n06.truck_min_area, Some(82000.0));
        assert_eq!(n06.car_min_area, Some(18000.0));
        assert_eq!(n06.bus_min_area, Some(90000.0));
        assert_eq!(n06.truck_min_height_ratio, Some(0.14));
        assert_eq!(n06.bus_min_height_ratio, Some(0.14));
        assert_eq!(n06.min_track_frames, None);
        let n07 = nodes.iter().find(|n| n.id == "node_07").unwrap();
        assert_eq!(n07.scale_far, Some(0.22));
        assert_eq!(n07.scale_near, Some(2.35));
        assert_eq!(n07.truck_min_area, Some(26000.0));
        assert_eq!(n07.car_min_area, Some(6000.0));
        assert_eq!(n07.bus_min_area, Some(28500.0));
        assert_eq!(n07.truck_min_height_ratio, Some(0.14));
        assert_eq!(n07.bus_min_height_ratio, Some(0.14));
        assert_eq!(n07.min_track_frames, Some(14));
        let n02 = nodes.iter().find(|n| n.id == "node_02").unwrap();
        assert_eq!(n02.scale_far, Some(0.3));
        assert_eq!(n02.scale_near, Some(2.1));
        assert_eq!(n02.bus_min_area, Some(16000.0));
        assert_eq!(n02.bus_min_height_ratio, Some(0.06));
    }

    #[test]
    fn test_config_bus_calibration_fields_roundtrip() {
        let s: Settings = serde_yaml_ng::from_str("{}").unwrap();
        assert!((s.detector.bus_demote_conf - 0.70).abs() < 1e-6);
        assert!((s.counter.bus_promote_max_aspect - 3.0).abs() < 1e-6);
        assert_eq!(s.counter.bus_truck_flip_frames, 4);
        assert_eq!(s.detector.bus_min_area, None);
        assert_eq!(s.detector.bus_min_height_ratio, None);

        let raw_yaml = r#"
id: node_bus_test
nama: Uji Bus
bus_min_area: 20000.0
bus_min_height_ratio: 0.09
"#;
        let node: RawNode = serde_yaml_ng::from_str(raw_yaml).unwrap();
        assert_eq!(node.bus_min_area, Some(20000.0));
        assert_eq!(node.bus_min_height_ratio, Some(0.09));
        let pub_node = node.to_public();
        assert_eq!(pub_node.bus_min_area, Some(20000.0));
        assert_eq!(pub_node.bus_min_height_ratio, Some(0.09));
        let re_yaml = serde_yaml_ng::to_string(&node).unwrap();
        let re_node: RawNode = serde_yaml_ng::from_str(&re_yaml).unwrap();
        assert_eq!(re_node.bus_min_area, Some(20000.0));
        assert_eq!(re_node.bus_min_height_ratio, Some(0.09));

        let root = detect_project_root(None);
        let nodes = load_nodes(&root.join("config").join("nodes.yaml")).unwrap();
        assert!(!nodes.is_empty());
        let n02 = nodes.iter().find(|n| n.id == "node_02").unwrap();
        let n06 = nodes.iter().find(|n| n.id == "node_06").unwrap();
        let n07 = nodes.iter().find(|n| n.id == "node_07").unwrap();
        assert_eq!(n02.bus_min_area, Some(16000.0));
        assert_eq!(n06.bus_min_area, Some(90000.0));
        assert_eq!(n07.bus_min_area, Some(28500.0));
        assert_eq!(n07.bus_min_height_ratio, Some(0.14));
        assert!(nodes
            .iter()
            .filter(|n| n.id != "node_02" && n.id != "node_06" && n.id != "node_07")
            .all(|n| n.bus_min_area.is_none()));
    }

    #[test]
    fn test_expand_source_multi_profile() {
        let _ = std::fs::remove_file(std::env::temp_dir().join("noop_unused"));
        unsafe {
            std::env::set_var("CCTV_USER", "u_def");
            std::env::set_var("CCTV_PASS", "p_def");
            std::env::set_var("CCTV_USER_PEKUNCEN_TEST", "u_pek");
            std::env::set_var("CCTV_PASS_PEKUNCEN_TEST", "p_pek");
            std::env::remove_var("CCTV_USER_MISSING_TEST");
        }
        assert_eq!(
            expand_source("rtsp://{user}:{pass}@10.0.0.1/s"),
            "rtsp://u_def:p_def@10.0.0.1/s"
        );
        assert_eq!(
            expand_source("rtsp://{user_pekuncen_test}:{pass_pekuncen_test}@192.100.24.251:8554/ch101"),
            "rtsp://u_pek:p_pek@192.100.24.251:8554/ch101"
        );
        assert_eq!(
            expand_source("rtsp://{user_missing_test}:{pass_missing_test}@host/s"),
            "rtsp://{user_missing_test}:{pass_missing_test}@host/s"
        );
        unsafe {
            std::env::remove_var("CCTV_USER_PEKUNCEN_TEST");
            std::env::remove_var("CCTV_PASS_PEKUNCEN_TEST");
        }
    }

    #[test]
    fn test_normalize_zones_diagonal_directions() {
        let multi = serde_json::json!([
            {"name": "Arah Bumiayu", "direction": "up-right", "points": [[0,0],[10,0],[10,10]]},
            {"name": "Arah Ajibarang", "direction": "down-left", "points": [[1,1],[20,1],[20,20]]}
        ]);
        let res = normalize_zones(Some(&multi), false, false).unwrap();
        assert_eq!(res[0].direction, "up-right");
        assert_eq!(res[1].direction, "down-left");
    }
}

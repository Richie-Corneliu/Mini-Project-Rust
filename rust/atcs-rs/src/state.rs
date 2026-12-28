use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use bytes::Bytes;
use serde::Serialize;
use serde_json::Value;
use tokio::sync::{Notify, RwLock, broadcast, mpsc};

use crate::config::{CanonicalZone, RawNode, load_nodes, normalize_zones};
use crate::stats::{
    BucketCounts, ClassCounts, DailyStatsStore, NodeStatsDoc, compute_peak_metrics, compute_smp,
    now_wib,
};

pub const STALE_SEC: f64 = 10.0;
pub const PREVIEW_TTL_SEC: f64 = 3.0;
pub const MAX_ALERTS: usize = 100;
pub const ALERT_COOLDOWN_SEC: f64 = 60.0;

#[derive(Debug, Clone, Serialize)]
pub struct TrafficAlert {
    pub id: u64,
    pub timestamp_wib: String,
    pub node_id: String,
    pub node_name: String,
    pub kind: String,
    pub severity: String,
    pub message: String,
    pub acknowledged: bool,
}

#[derive(Debug, Clone)]
pub struct NodeLiveState {
    pub motor: u64,
    pub mobil: u64,
    pub bus: u64,
    pub truk: u64,
    pub by_direction: HashMap<String, ClassCounts>,
    pub occupancy: u32,
    pub fps: f64,
    pub start_time: f64,
    pub peak_occupancy: u32,
    pub hourly_counts: HashMap<String, BucketCounts>,
    pub slot_counts: HashMap<String, BucketCounts>,
    pub session_starts: Vec<String>,
    pub last_seen: Option<Instant>,
    pub reconnecting: bool,
    pub recording: bool,
    pub diagnostics: bool,
    pub frame_size: Option<(u32, u32)>,
}

impl Default for NodeLiveState {
    fn default() -> Self {
        Self {
            motor: 0,
            mobil: 0,
            bus: 0,
            truk: 0,
            by_direction: HashMap::new(),
            occupancy: 0,
            fps: 0.0,
            start_time: 0.0,
            peak_occupancy: 0,
            hourly_counts: HashMap::new(),
            slot_counts: HashMap::new(),
            session_starts: Vec::new(),
            last_seen: None,
            reconnecting: false,
            recording: false,
            diagnostics: false,
            frame_size: None,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct PublicNodeState {
    pub nama: String,
    pub lat: Option<f64>,
    pub lng: Option<f64>,
    pub status: String,
    pub stream_status: String,
    pub stale_seconds: Option<f64>,
    pub motor: u64,
    pub mobil: u64,
    pub bus: u64,
    pub truk: u64,
    pub by_direction: HashMap<String, ClassCounts>,
    pub zones: Vec<CanonicalZone>,
    pub occupancy: u32,
    pub fps: f64,
    pub start_time: f64,
    pub peak_occupancy: u32,
    pub hourly_counts: HashMap<String, BucketCounts>,
    pub slot_counts: HashMap<String, BucketCounts>,
    pub session_starts: Vec<String>,
    pub avg_per_hour: u64,
    pub avg_basis_label: String,
    pub smp_total: f64,
    pub smp_per_hour: f64,
    pub phf: Option<f64>,
    pub peak_hour_label: Option<String>,
    pub peak_slot_label: Option<String>,
    pub online: bool,
    pub enabled: bool,
    pub recording: bool,
    pub diagnostics: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_historical: Option<bool>,
}

pub fn status_for(occupancy: u32) -> &'static str {
    if occupancy >= 65 {
        "MACET"
    } else if occupancy >= 20 {
        "PADAT"
    } else {
        "LANCAR"
    }
}

pub fn stream_health(st: &NodeLiveState, now: Instant) -> (&'static str, Option<f64>) {
    let Some(last_seen) = st.last_seen else {
        return ("OFFLINE", None);
    };
    let stale = now.saturating_duration_since(last_seen).as_secs_f64();
    let stale_round = (stale * 10.0).round() / 10.0;
    if st.reconnecting || stale > STALE_SEC {
        ("RECONNECTING", Some(stale_round))
    } else {
        ("LIVE", Some(stale_round))
    }
}

pub fn compute_avg_per_hour(
    total: u64,
    slot_counts: &HashMap<String, BucketCounts>,
    start_time: f64,
    is_historical: bool,
) -> (u64, String) {
    if is_historical {
        return (((total as f64) / 24.0).round() as u64, "rata-rata 24 jam".to_string());
    }
    let now_wall = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0);
    let elapsed_hours = if start_time > 0.0 {
        (now_wall - start_time).max(0.0) / 3600.0
    } else {
        0.0
    };
    let active_slots = slot_counts
        .values()
        .filter(|b| b.total.max(b.motor + b.mobil + b.bus + b.truk) > 0)
        .count() as f64;
    let active_hours = elapsed_hours.max(active_slots * 0.25).max(0.25);
    let avg = if total > 0 {
        ((total as f64) / active_hours).round() as u64
    } else {
        0
    };
    (avg, format!("dari {active_hours:.1} jam aktif"))
}

pub fn build_public_state(
    node_id: &str,
    reg: Option<&RawNode>,
    st: &NodeLiveState,
    now: Instant,
) -> PublicNodeState {
    let (stream_status, stale_seconds) = stream_health(st, now);
    let online = st
        .last_seen
        .is_some_and(|ls| now.saturating_duration_since(ls).as_secs_f64() <= STALE_SEC);
    let total = st.motor + st.mobil + st.bus + st.truk;
    let (avg_per_hour, avg_basis_label) =
        compute_avg_per_hour(total, &st.slot_counts, st.start_time, false);
    let smp_total = compute_smp(st.motor, st.mobil, st.bus, st.truk);
    let active_hours = {
        let now_wall = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs_f64())
            .unwrap_or(0.0);
        let elapsed_h = if st.start_time > 0.0 {
            (now_wall - st.start_time).max(0.0) / 3600.0
        } else {
            0.0
        };
        let active_slots = st
            .slot_counts
            .values()
            .filter(|b| b.total.max(b.motor + b.mobil + b.bus + b.truk) > 0)
            .count() as f64;
        elapsed_h.max(active_slots * 0.25).max(0.25)
    };
    let smp_per_hour = ((smp_total / active_hours) * 10.0).round() / 10.0;
    let peak = compute_peak_metrics(&st.slot_counts, &st.hourly_counts);
    let zones = reg
        .and_then(|r| r.zones.as_ref())
        .and_then(|v| normalize_zones(Some(v), true, false).ok())
        .unwrap_or_default();
    let nama = reg
        .and_then(|r| r.nama.clone())
        .unwrap_or_else(|| node_id.to_string());
    let enabled = reg.is_none_or(|r| r.enabled);
    let (status, effective_stream, effective_stale, effective_online, occ, fps, rec) = if enabled {
        (
            if online {
                status_for(st.occupancy).to_string()
            } else {
                "OFFLINE".to_string()
            },
            stream_status.to_string(),
            stale_seconds,
            online,
            st.occupancy,
            (st.fps * 10.0).round() / 10.0,
            st.recording,
        )
    } else {
        (
            "NONAKTIF".to_string(),
            "INACTIVE".to_string(),
            None,
            false,
            0,
            0.0,
            false,
        )
    };

    PublicNodeState {
        nama,
        lat: reg.and_then(|r| r.lat),
        lng: reg.and_then(|r| r.lng),
        status,
        stream_status: effective_stream,
        stale_seconds: effective_stale,
        motor: st.motor,
        mobil: st.mobil,
        bus: st.bus,
        truk: st.truk,
        by_direction: st.by_direction.clone(),
        zones,
        occupancy: occ,
        fps,
        start_time: st.start_time,
        peak_occupancy: st.peak_occupancy,
        hourly_counts: st
            .hourly_counts
            .iter()
            .map(|(k, v)| (k.clone(), v.normalized()))
            .collect(),
        slot_counts: st
            .slot_counts
            .iter()
            .map(|(k, v)| (k.clone(), v.normalized()))
            .collect(),
        session_starts: st.session_starts.clone(),
        avg_per_hour,
        avg_basis_label,
        smp_total,
        smp_per_hour,
        phf: peak.phf,
        peak_hour_label: peak.peak_hour_label,
        peak_slot_label: peak.peak_slot_label,
        online: effective_online,
        enabled,
        recording: rec,
        diagnostics: st.diagnostics,
        is_historical: None,
    }
}

pub fn build_historical_state(
    node_id: &str,
    reg: Option<&RawNode>,
    raw: &NodeStatsDoc,
) -> PublicNodeState {
    let total = raw.total.max(raw.counts.total());
    let (avg_per_hour, avg_basis_label) =
        compute_avg_per_hour(total, &raw.slot_counts, 0.0, true);
    let smp_total = compute_smp(raw.counts.motor, raw.counts.mobil, raw.counts.bus, raw.counts.truk);
    let smp_per_hour = ((smp_total / 24.0) * 10.0).round() / 10.0;
    let peak = compute_peak_metrics(&raw.slot_counts, &raw.hourly_counts);
    let zones = reg
        .and_then(|r| r.zones.as_ref())
        .and_then(|v| normalize_zones(Some(v), true, false).ok())
        .unwrap_or_default();
    let nama = reg
        .and_then(|r| r.nama.clone())
        .unwrap_or_else(|| node_id.to_string());

    PublicNodeState {
        nama,
        lat: reg.and_then(|r| r.lat),
        lng: reg.and_then(|r| r.lng),
        status: "ARSIP".to_string(),
        stream_status: "OFFLINE".to_string(),
        stale_seconds: None,
        motor: raw.counts.motor,
        mobil: raw.counts.mobil,
        bus: raw.counts.bus,
        truk: raw.counts.truk,
        by_direction: raw.by_direction.clone(),
        zones,
        occupancy: 0,
        fps: 0.0,
        start_time: 0.0,
        peak_occupancy: 0,
        hourly_counts: raw
            .hourly_counts
            .iter()
            .map(|(k, v)| (k.clone(), v.normalized()))
            .collect(),
        slot_counts: raw
            .slot_counts
            .iter()
            .map(|(k, v)| (k.clone(), v.normalized()))
            .collect(),
        session_starts: raw.session_starts.clone(),
        avg_per_hour,
        avg_basis_label,
        smp_total,
        smp_per_hour,
        phf: peak.phf,
        peak_hour_label: peak.peak_hour_label,
        peak_slot_label: peak.peak_slot_label,
        online: false,
        enabled: reg.is_none_or(|r| r.enabled),
        recording: false,
        diagnostics: false,
        is_historical: Some(true),
    }
}

/// Level-triggered worker cancellation handle so a missed Notify pulse cannot resurrect a stopped worker.
pub struct StopSignal {
    stopped: AtomicBool,
    notify: Notify,
}

impl Default for StopSignal {
    fn default() -> Self {
        Self::new()
    }
}

impl StopSignal {
    pub fn new() -> Self {
        Self {
            stopped: AtomicBool::new(false),
            notify: Notify::new(),
        }
    }

    pub fn cancel(&self) {
        self.stopped.store(true, Ordering::Release);
        self.notify.notify_waiters();
    }

    pub fn is_cancelled(&self) -> bool {
        self.stopped.load(Ordering::Acquire)
    }

    pub async fn cancelled(&self) {
        loop {
            let fut = self.notify.notified();
            if self.is_cancelled() {
                return;
            }
            fut.await;
        }
    }
}

#[derive(Debug, Clone)]
pub enum WorkerControlEvent {
    StartOrRestart(RawNode),
    Stop(String),
}

pub struct EngineTelemetry {
    pub server_started_at: Instant,
    pub ep: RwLock<String>,
    pub max_batch: AtomicUsize,
    pub total_batches: AtomicU64,
    pub total_frames_inferred: AtomicU64,
    pub last_batch_ms_tenths: AtomicU64,
    pub avg_batch_ms_tenths: AtomicU64,
    pub active_workers: AtomicUsize,
}

impl EngineTelemetry {
    pub fn new() -> Self {
        Self {
            server_started_at: Instant::now(),
            ep: RwLock::new("idle".to_string()),
            max_batch: AtomicUsize::new(1),
            total_batches: AtomicU64::new(0),
            total_frames_inferred: AtomicU64::new(0),
            last_batch_ms_tenths: AtomicU64::new(0),
            avg_batch_ms_tenths: AtomicU64::new(0),
            active_workers: AtomicUsize::new(0),
        }
    }
}

#[derive(Clone)]
pub struct AppState {
    pub inner: Arc<AppStateInner>,
}

pub struct AppStateInner {
    pub project_root: PathBuf,
    pub nodes_path: PathBuf,
    pub nodes_cache: std::sync::Mutex<Option<(Option<SystemTime>, u64, Arc<Vec<RawNode>>)>>,
    pub web_dir: PathBuf,
    pub api_key: Option<String>,
    pub stats_store: DailyStatsStore,
    pub nodes_state: RwLock<HashMap<String, NodeLiveState>>,
    pub active_focus: RwLock<Option<String>>,
    pub active_viewers: std::sync::Mutex<HashMap<String, usize>>,
    pub preview_expires: RwLock<HashMap<String, Instant>>,
    pub latest_frames: RwLock<HashMap<String, (u64, Bytes)>>,
    pub command_queue: RwLock<HashMap<String, Vec<Value>>>,
    pub worker_events_tx: RwLock<Option<mpsc::UnboundedSender<WorkerControlEvent>>>,
    pub telemetry: EngineTelemetry,
    pub alerts: RwLock<VecDeque<TrafficAlert>>,
    pub next_alert_id: AtomicU64,
    pub alert_tx: broadcast::Sender<String>,
    pub last_traffic_status: std::sync::Mutex<HashMap<String, String>>,
    pub last_stream_status: std::sync::Mutex<HashMap<String, String>>,
    pub last_alert_at: std::sync::Mutex<HashMap<String, Instant>>,
    pub frame_notify: Arc<Notify>,
    pub shutdown_notify: Arc<Notify>,
}

impl AppState {
    pub fn new(project_root: PathBuf, stats_rel: &str, api_key: Option<String>) -> Self {
        Self::with_stats_store(
            project_root.clone(),
            DailyStatsStore::new(&project_root, stats_rel),
            api_key,
        )
    }

    pub fn new_simulated(project_root: PathBuf, stats_rel: &str, api_key: Option<String>) -> Self {
        Self::with_stats_store(
            project_root.clone(),
            DailyStatsStore::new_read_only(&project_root, stats_rel),
            api_key,
        )
    }

    pub fn with_stats_store(
        project_root: PathBuf,
        stats_store: DailyStatsStore,
        api_key: Option<String>,
    ) -> Self {
        let nodes_path = project_root.join("config").join("nodes.yaml");
        let rust_web = project_root.join("rust").join("atcs-rs").join("web");
        let web_dir = if rust_web.is_dir() {
            rust_web
        } else {
            project_root.join("web").join("command-center")
        };
        let (alert_tx, _) = broadcast::channel(64);
        Self {
            inner: Arc::new(AppStateInner {
                project_root,
                nodes_path,
                nodes_cache: std::sync::Mutex::new(None),
                web_dir,
                api_key: api_key.filter(|s| !s.trim().is_empty()),
                stats_store,
                nodes_state: RwLock::new(HashMap::new()),
                active_focus: RwLock::new(None),
                active_viewers: std::sync::Mutex::new(HashMap::new()),
                preview_expires: RwLock::new(HashMap::new()),
                latest_frames: RwLock::new(HashMap::new()),
                command_queue: RwLock::new(HashMap::new()),
                worker_events_tx: RwLock::new(None),
                telemetry: EngineTelemetry::new(),
                alerts: RwLock::new(VecDeque::with_capacity(MAX_ALERTS)),
                next_alert_id: AtomicU64::new(1),
                alert_tx,
                last_traffic_status: std::sync::Mutex::new(HashMap::new()),
                last_stream_status: std::sync::Mutex::new(HashMap::new()),
                last_alert_at: std::sync::Mutex::new(HashMap::new()),
                frame_notify: Arc::new(Notify::new()),
                shutdown_notify: Arc::new(Notify::new()),
            }),
        }
    }

    pub fn load_nodes_cached(&self) -> Arc<Vec<RawNode>> {
        let meta = std::fs::metadata(&self.inner.nodes_path).ok();
        let mtime = meta.as_ref().and_then(|m| m.modified().ok());
        let len = meta.as_ref().map_or(0, |m| m.len());
        if let Ok(guard) = self.inner.nodes_cache.lock()
            && let Some((cm, cl, ref arc)) = *guard
            && cm == mtime
            && cl == len
        {
            return Arc::clone(arc);
        }
        let fresh = Arc::new(load_nodes(&self.inner.nodes_path).unwrap_or_default());
        if let Ok(mut guard) = self.inner.nodes_cache.lock() {
            *guard = Some((mtime, len, Arc::clone(&fresh)));
        }
        fresh
    }

    pub fn invalidate_nodes_cache(&self) {
        if let Ok(mut guard) = self.inner.nodes_cache.lock() {
            *guard = None;
        }
    }

    pub async fn push_alert(
        &self,
        node_id: &str,
        node_name: &str,
        kind: &str,
        severity: &str,
        message: impl Into<String>,
    ) -> TrafficAlert {
        let alert = TrafficAlert {
            id: self.inner.next_alert_id.fetch_add(1, Ordering::Relaxed),
            timestamp_wib: now_wib().format("%H:%M:%S WIB").to_string(),
            node_id: node_id.to_string(),
            node_name: node_name.to_string(),
            kind: kind.to_string(),
            severity: severity.to_string(),
            message: message.into(),
            acknowledged: false,
        };
        {
            let mut q = self.inner.alerts.write().await;
            q.push_front(alert.clone());
            while q.len() > MAX_ALERTS {
                q.pop_back();
            }
        }
        if let Ok(json_str) = serde_json::to_string(&alert) {
            let _ = self.inner.alert_tx.send(json_str);
        }
        alert
    }

    pub async fn list_alerts(&self) -> (Vec<TrafficAlert>, usize) {
        let q = self.inner.alerts.read().await;
        let unread = q.iter().filter(|a| !a.acknowledged).count();
        (q.iter().cloned().collect(), unread)
    }

    pub async fn unread_alert_count(&self) -> usize {
        self.inner
            .alerts
            .read()
            .await
            .iter()
            .filter(|a| !a.acknowledged)
            .count()
    }

    pub async fn ack_alerts(&self, id: Option<u64>) -> usize {
        let mut q = self.inner.alerts.write().await;
        for a in q.iter_mut() {
            if id.is_none() || id == Some(a.id) {
                a.acknowledged = true;
            }
        }
        q.iter().filter(|a| !a.acknowledged).count()
    }

    pub async fn observe_traffic_status(&self, node_id: &str, node_name: &str, occupancy: u32) {
        let new_status = status_for(occupancy);
        let prev = {
            let Ok(mut map) = self.inner.last_traffic_status.lock() else {
                return;
            };
            map.insert(node_id.to_string(), new_status.to_string())
        };
        let Some(prev_status) = prev else {
            return;
        };
        if prev_status == new_status || new_status != "MACET" {
            return;
        }
        let now = Instant::now();
        {
            let Ok(mut map) = self.inner.last_alert_at.lock() else {
                return;
            };
            if let Some(last) = map.get(node_id)
                && now.saturating_duration_since(*last) < Duration::from_secs_f64(ALERT_COOLDOWN_SEC)
            {
                return;
            }
            map.insert(node_id.to_string(), now);
        }
        self.push_alert(
            node_id,
            node_name,
            "congestion",
            "critical",
            format!("{node_name} mengalami MACET (okupansi {occupancy}%)."),
        )
        .await;
    }

    pub async fn observe_stream_status(&self, node_id: &str, _node_name: &str, new_status: &str) {
        if let Ok(mut map) = self.inner.last_stream_status.lock() {
            map.insert(node_id.to_string(), new_status.to_string());
        }
    }

    pub async fn emit_worker_event(&self, ev: WorkerControlEvent) {
        if let Some(tx) = self.inner.worker_events_tx.read().await.as_ref() {
            let _ = tx.send(ev);
        }
    }

    pub async fn seed_from_daily_stats(&self) {
        let doc = self.inner.stats_store.load_or_archive_today();
        let reg_nodes = load_nodes(&self.inner.nodes_path).unwrap_or_default();
        let reg_ids: HashSet<String> = reg_nodes.iter().map(|n| n.id.clone()).collect();
        let mut map = self.inner.nodes_state.write().await;

        for (nid, node_doc) in doc.nodes {
            if !reg_ids.contains(&nid) {
                continue;
            }
            map.insert(
                nid,
                NodeLiveState {
                    motor: node_doc.counts.motor,
                    mobil: node_doc.counts.mobil,
                    bus: node_doc.counts.bus,
                    truk: node_doc.counts.truk,
                    by_direction: node_doc.by_direction,
                    hourly_counts: node_doc.hourly_counts,
                    slot_counts: node_doc.slot_counts,
                    session_starts: node_doc.session_starts,
                    last_seen: None,
                    ..Default::default()
                },
            );
        }

        for rn in reg_nodes {
            map.entry(rn.id).or_default();
        }
    }

    pub async fn purge_node_runtime(&self, node_id: &str) {
        self.inner.nodes_state.write().await.remove(node_id);
        self.inner.latest_frames.write().await.remove(node_id);
        self.inner.command_queue.write().await.remove(node_id);
        self.inner.preview_expires.write().await.remove(node_id);
        if let Ok(mut m) = self.inner.last_traffic_status.lock() {
            m.remove(node_id);
        }
        if let Ok(mut m) = self.inner.last_stream_status.lock() {
            m.remove(node_id);
        }
        if let Ok(mut m) = self.inner.last_alert_at.lock() {
            m.remove(node_id);
        }
        self.notify_frame();
    }

    pub async fn deactivate_node_runtime(&self, node_id: &str) {
        self.inner.latest_frames.write().await.remove(node_id);
        self.inner.preview_expires.write().await.remove(node_id);
        if let Some(st) = self.inner.nodes_state.write().await.get_mut(node_id) {
            st.last_seen = None;
            st.reconnecting = false;
            st.recording = false;
            st.occupancy = 0;
            st.fps = 0.0;
        }
        if let Ok(mut m) = self.inner.last_traffic_status.lock() {
            m.remove(node_id);
        }
        if let Ok(mut m) = self.inner.last_stream_status.lock() {
            m.remove(node_id);
        }
        self.notify_frame();
    }

    pub async fn touch_preview(&self, node_id: &str, ttl_sec: f64) {
        if node_id.is_empty() || node_id == "none" {
            return;
        }
        let ttl = Duration::from_secs_f64(ttl_sec.max(0.2));
        let mut map = self.inner.preview_expires.write().await;
        map.insert(node_id.to_string(), Instant::now() + ttl);
    }

    pub async fn clear_preview(&self, node_id: Option<&str>) {
        let mut map = self.inner.preview_expires.write().await;
        match node_id {
            None | Some("none") => map.clear(),
            Some(id) => {
                map.remove(id);
            }
        }
    }

    pub fn add_viewer(&self, node_id: &str) -> ViewerGuard {
        if let Ok(mut map) = self.inner.active_viewers.lock() {
            *map.entry(node_id.to_string()).or_insert(0) += 1;
        }
        ViewerGuard {
            state: self.clone(),
            node_id: node_id.to_string(),
        }
    }

    pub fn viewer_count(&self, node_id: &str) -> usize {
        self.inner
            .active_viewers
            .lock()
            .ok()
            .and_then(|map| map.get(node_id).copied())
            .unwrap_or(0)
    }

    pub async fn is_node_render_active(&self, node_id: &str) -> bool {
        if self.viewer_count(node_id) > 0 {
            return true;
        }
        if self
            .inner
            .active_focus
            .read()
            .await
            .as_deref()
            == Some(node_id)
        {
            return true;
        }
        let now = Instant::now();
        let mut map = self.inner.preview_expires.write().await;
        map.retain(|_, exp| *exp > now);
        map.contains_key(node_id)
    }

    pub async fn pop_commands(&self, node_id: &str) -> Vec<Value> {
        let mut q = self.inner.command_queue.write().await;
        q.remove(node_id).unwrap_or_default()
    }

    pub async fn mark_reconnecting(&self, node_id: &str) {
        let mut map = self.inner.nodes_state.write().await;
        if let Some(st) = map.get_mut(node_id) {
            st.reconnecting = true;
        }
    }

    pub fn notify_frame(&self) {
        self.inner.frame_notify.notify_waiters();
    }
}

pub struct ViewerGuard {
    state: AppState,
    node_id: String,
}

impl Drop for ViewerGuard {
    fn drop(&mut self) {
        if let Ok(mut map) = self.state.inner.active_viewers.lock() {
            if let Some(cnt) = map.get_mut(&self.node_id) {
                *cnt = cnt.saturating_sub(1);
                if *cnt == 0 {
                    map.remove(&self.node_id);
                }
            }
        }
    }
}

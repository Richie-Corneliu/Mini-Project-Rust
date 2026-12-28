use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use chrono::{FixedOffset, Timelike, Utc};
use serde::{Deserialize, Serialize};

use crate::config::atomic_replace;

pub fn wib_offset() -> FixedOffset {
    FixedOffset::east_opt(7 * 3600).expect("valid UTC+7 offset")
}

pub fn now_wib() -> chrono::DateTime<FixedOffset> {
    Utc::now().with_timezone(&wib_offset())
}

pub fn today_wib() -> String {
    now_wib().format("%Y-%m-%d").to_string()
}

pub fn current_month_wib() -> String {
    now_wib().format("%Y-%m").to_string()
}

pub fn hour_wib() -> String {
    now_wib().format("%H").to_string()
}

pub fn slot_wib() -> String {
    let dt = now_wib();
    let floored_min = (dt.minute() / 15) * 15;
    format!("{:02}:{:02}", dt.hour(), floored_min)
}

pub fn all_slot_keys() -> Vec<String> {
    let mut keys = Vec::with_capacity(96);
    for h in 0..24 {
        for m in [0, 15, 30, 45] {
            keys.push(format!("{h:02}:{m:02}"));
        }
    }
    keys
}

pub fn format_slot_interval(slot_hhmm: &str, session_starts: &[String]) -> String {
    let mut parts = slot_hhmm.split(':');
    let hh: u32 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    let mm: u32 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    let start_min = hh * 60 + mm;
    let end_min = start_min + 15;
    let end_str = format!("{:02}:{:02}", (end_min / 60) % 24, end_min % 60);

    let mut matched: Option<(u32, String)> = None;
    for raw in session_starts {
        let mut sp = raw.trim().split(':');
        let (Some(sh_s), Some(sm_s)) = (sp.next(), sp.next()) else {
            continue;
        };
        let (Ok(sh), Ok(sm)) = (sh_s.parse::<u32>(), sm_s.parse::<u32>()) else {
            continue;
        };
        let s_min = sh * 60 + sm;
        if s_min >= start_min && s_min < end_min {
            if matched.as_ref().is_none_or(|(m, _)| s_min < *m) {
                matched = Some((s_min, format!("{sh:02}:{sm:02}")));
            }
        }
    }

    if let Some((_, start_label)) = matched {
        format!("{start_label} (system start) - {end_str}")
    } else {
        format!("{slot_hhmm} - {end_str}")
    }
}

pub fn is_valid_date(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 10 {
        return false;
    }
    b[0..4].iter().all(u8::is_ascii_digit)
        && b[4] == b'-'
        && b[5..7].iter().all(u8::is_ascii_digit)
        && b[7] == b'-'
        && b[8..10].iter().all(u8::is_ascii_digit)
}

pub fn is_valid_month(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 7 || b[4] != b'-' {
        return false;
    }
    if !b[0..4].iter().all(u8::is_ascii_digit) || !b[5..7].iter().all(u8::is_ascii_digit) {
        return false;
    }
    matches!(s[5..7].parse::<u32>(), Ok(1..=12))
}

pub fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

pub fn all_month_dates(month: &str) -> Vec<String> {
    if !is_valid_month(month) {
        return Vec::new();
    }
    let year: i32 = month[0..4].parse().unwrap_or(0);
    let m: u32 = month[5..7].parse().unwrap_or(0);
    let n_days = days_in_month(year, m);
    (1..=n_days)
        .map(|d| format!("{year:04}-{m:02}-{d:02}"))
        .collect()
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ClassCounts {
    #[serde(default)]
    pub motor: u64,
    #[serde(default)]
    pub mobil: u64,
    #[serde(default)]
    pub bus: u64,
    #[serde(default, alias = "truk/bus")]
    pub truk: u64,
}

impl ClassCounts {
    pub fn total(&self) -> u64 {
        self.motor + self.mobil + self.bus + self.truk
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct BucketCounts {
    #[serde(default)]
    pub motor: u64,
    #[serde(default)]
    pub mobil: u64,
    #[serde(default)]
    pub bus: u64,
    #[serde(default, alias = "truk/bus")]
    pub truk: u64,
    #[serde(default)]
    pub total: u64,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub by_direction: HashMap<String, ClassCounts>,
}

impl BucketCounts {
    pub fn normalized(&self) -> Self {
        let mut out = self.clone();
        out.total = out.total.max(out.motor + out.mobil + out.bus + out.truk);
        out
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct NodeStatsDoc {
    #[serde(default)]
    pub total: u64,
    #[serde(default)]
    pub counts: ClassCounts,
    #[serde(default)]
    pub by_direction: HashMap<String, ClassCounts>,
    #[serde(default)]
    pub hourly_counts: HashMap<String, BucketCounts>,
    #[serde(default)]
    pub slot_counts: HashMap<String, BucketCounts>,
    #[serde(default)]
    pub session_starts: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DailyStatsDoc {
    #[serde(default)]
    pub date: String,
    #[serde(default)]
    pub nodes: HashMap<String, NodeStatsDoc>,
}

impl DailyStatsDoc {
    pub fn has_data(&self) -> bool {
        self.nodes.values().any(|n| {
            n.total > 0
                || n.counts.total() > 0
                || !n.slot_counts.is_empty()
                || !n.hourly_counts.is_empty()
        })
    }
}

pub const SMP_MOTOR: f64 = 0.25;
pub const SMP_MOBIL: f64 = 1.0;
pub const SMP_BUS: f64 = 1.3;
pub const SMP_TRUK: f64 = 1.3;

pub fn compute_smp(motor: u64, mobil: u64, bus: u64, truk: u64) -> f64 {
    let raw = motor as f64 * SMP_MOTOR
        + mobil as f64 * SMP_MOBIL
        + bus as f64 * SMP_BUS
        + truk as f64 * SMP_TRUK;
    (raw * 10.0).round() / 10.0
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct PeakMetrics {
    pub peak_hour_label: Option<String>,
    pub peak_hour_volume: u64,
    pub peak_slot_label: Option<String>,
    pub peak_slot_volume: u64,
    pub phf: Option<f64>,
}

pub fn compute_peak_metrics(
    slot_counts: &HashMap<String, BucketCounts>,
    hourly_counts: &HashMap<String, BucketCounts>,
) -> PeakMetrics {
    let mut best_hour: Option<(String, u64)> = None;
    for (hk, b) in hourly_counts {
        let vol = b.total.max(b.motor + b.mobil + b.bus + b.truk);
        if vol > 0
            && best_hour
                .as_ref()
                .is_none_or(|(bh, bv)| vol > *bv || (vol == *bv && hk < bh))
        {
            best_hour = Some((hk.clone(), vol));
        }
    }

    let mut best_slot: Option<(String, u64)> = None;
    for (sk, b) in slot_counts {
        let vol = b.total.max(b.motor + b.mobil + b.bus + b.truk);
        if vol > 0
            && best_slot
                .as_ref()
                .is_none_or(|(bs, bv)| vol > *bv || (vol == *bv && sk < bs))
        {
            best_slot = Some((sk.clone(), vol));
        }
    }

    let (peak_hour_label, peak_hour_volume, phf) = match best_hour {
        Some((hk, hvol)) => {
            let max_15m = slot_counts
                .iter()
                .filter(|(sk, _)| sk.len() >= 2 && &sk[..2] == hk.as_str())
                .map(|(_, b)| b.total.max(b.motor + b.mobil + b.bus + b.truk))
                .max()
                .unwrap_or(0);
            let phf = if max_15m > 0 {
                let raw = (hvol as f64 / (4.0 * max_15m as f64)).clamp(0.0, 1.0);
                Some((raw * 100.0).round() / 100.0)
            } else {
                None
            };
            (Some(format!("{hk}:00")), hvol, phf)
        }
        None => (None, 0, None),
    };

    let (peak_slot_label, peak_slot_volume) = match best_slot {
        Some((sk, svol)) => (Some(format_slot_interval(&sk, &[])), svol),
        None => (None, 0),
    };

    PeakMetrics {
        peak_hour_label,
        peak_hour_volume,
        peak_slot_label,
        peak_slot_volume,
        phf,
    }
}

#[derive(Debug, Clone)]
pub struct DailyStatsStore {
    pub stats_file: PathBuf,
    pub archive_dir: PathBuf,
    pub persist_enabled: bool,
}

impl DailyStatsStore {
    pub fn new(project_root: &Path, stats_rel: &str) -> Self {
        let stats_file = project_root.join(stats_rel);
        let archive_dir = stats_file
            .parent()
            .unwrap_or_else(|| Path::new("logs"))
            .join("archive");
        Self {
            stats_file,
            archive_dir,
            persist_enabled: true,
        }
    }

    pub fn new_read_only(project_root: &Path, stats_rel: &str) -> Self {
        let mut s = Self::new(project_root, stats_rel);
        s.persist_enabled = false;
        s
    }

    pub fn from_paths(stats_file: PathBuf, archive_dir: PathBuf) -> Self {
        Self {
            stats_file,
            archive_dir,
            persist_enabled: true,
        }
    }

    fn read_doc(path: &Path) -> Option<DailyStatsDoc> {
        let raw = std::fs::read_to_string(path).ok()?;
        serde_json::from_str::<DailyStatsDoc>(&raw).ok()
    }

    pub fn load_today(&self) -> DailyStatsDoc {
        let today = today_wib();
        if let Some(doc) = Self::read_doc(&self.stats_file)
            && doc.date == today
        {
            return doc;
        }
        DailyStatsDoc {
            date: today,
            nodes: HashMap::new(),
        }
    }

    pub fn load_or_archive_today(&self) -> DailyStatsDoc {
        let today = today_wib();
        if !self.persist_enabled {
            return DailyStatsDoc {
                date: today,
                nodes: HashMap::new(),
            };
        }
        if let Some(doc) = Self::read_doc(&self.stats_file) {
            if doc.date == today {
                return doc;
            }
            if is_valid_date(&doc.date) && doc.has_data() {
                let stale_date = doc.date.clone();
                if let Err(e) = self.archive_atomic(&doc, &stale_date) {
                    tracing::warn!("Failed to archive stale daily stats ({stale_date}): {e}");
                } else {
                    tracing::info!("Archived stale daily stats for {stale_date}");
                }
            }
        }
        DailyStatsDoc {
            date: today,
            nodes: HashMap::new(),
        }
    }

    fn legacy_date_path(&self, date: &str) -> Option<PathBuf> {
        let parent = self.stats_file.parent()?;
        Some(parent.join(format!("daily_stats_{date}.json")))
    }

    pub fn load_date(&self, date: &str) -> Option<DailyStatsDoc> {
        if !is_valid_date(date) {
            return None;
        }
        if let Some(doc) = Self::read_doc(&self.stats_file)
            && doc.date == date
        {
            return Some(doc);
        }
        let archive_path = self.archive_dir.join(format!("daily_stats_{date}.json"));
        if let Some(doc) = Self::read_doc(&archive_path) {
            return Some(doc);
        }
        if let Some(legacy_path) = self.legacy_date_path(date)
            && legacy_path != archive_path
            && let Some(doc) = Self::read_doc(&legacy_path)
        {
            return Some(doc);
        }
        None
    }

    pub fn load_month_docs(&self, month: &str) -> BTreeMap<String, DailyStatsDoc> {
        let mut out = BTreeMap::new();
        for d in all_month_dates(month) {
            if let Some(doc) = self.load_date(&d) {
                out.insert(d, doc);
            }
        }
        out
    }

    fn collect_dates_in_dir(dir: &Path, dates: &mut BTreeSet<String>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let s = name.to_string_lossy();
            if let Some(rest) = s.strip_prefix("daily_stats_")
                && let Some(date) = rest.strip_suffix(".json")
                && is_valid_date(date)
                && !dates.contains(date)
                && let Some(doc) = Self::read_doc(&entry.path())
                && doc.has_data()
            {
                dates.insert(date.to_string());
            }
        }
    }

    pub fn recorded_dates(&self) -> Vec<String> {
        let mut dates = BTreeSet::new();
        Self::collect_dates_in_dir(&self.archive_dir, &mut dates);
        if let Some(parent) = self.stats_file.parent()
            && parent != self.archive_dir
        {
            Self::collect_dates_in_dir(parent, &mut dates);
        }
        if let Some(doc) = Self::read_doc(&self.stats_file)
            && is_valid_date(&doc.date)
            && doc.has_data()
        {
            dates.insert(doc.date);
        }
        dates.into_iter().collect()
    }

    pub fn archive_atomic(&self, doc: &DailyStatsDoc, date: &str) -> anyhow::Result<PathBuf> {
        let target = self.archive_dir.join(format!("daily_stats_{date}.json"));
        if !self.persist_enabled {
            return Ok(target);
        }
        std::fs::create_dir_all(&self.archive_dir)?;
        let tmp = self.archive_dir.join(format!("daily_stats_{date}.json.tmp"));
        let body = serde_json::to_string_pretty(doc)?;
        std::fs::write(&tmp, body)?;
        atomic_replace(&tmp, &target)?;
        Ok(target)
    }

    pub fn save_atomic(&self, doc: &DailyStatsDoc) -> anyhow::Result<()> {
        if !self.persist_enabled {
            return Ok(());
        }
        if let Some(parent) = self.stats_file.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let tmp = self.stats_file.with_extension("json.tmp");
        let body = serde_json::to_string_pretty(doc)?;
        std::fs::write(&tmp, body)?;
        atomic_replace(&tmp, &self.stats_file)?;
        Ok(())
    }

    pub fn remove_node_from_today(&self, node_id: &str) {
        if !self.persist_enabled || !self.stats_file.is_file() {
            return;
        }
        if let Some(mut doc) = Self::read_doc(&self.stats_file)
            && doc.nodes.remove(node_id).is_some()
            && let Err(e) = self.save_atomic(&doc)
        {
            tracing::warn!("Failed to purge removed node {node_id} from daily_stats: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_all_slot_keys() {
        let keys = all_slot_keys();
        assert_eq!(keys.len(), 96);
        assert_eq!(keys.first().unwrap(), "00:00");
        assert_eq!(keys.last().unwrap(), "23:45");
    }

    #[test]
    fn test_format_slot_interval() {
        assert_eq!(format_slot_interval("09:00", &[]), "09:00 - 09:15");
        assert_eq!(
            format_slot_interval("09:00", &["09:04".to_string(), "09:10".to_string()]),
            "09:04 (system start) - 09:15"
        );
        assert_eq!(format_slot_interval("23:45", &[]), "23:45 - 00:00");
    }

    #[test]
    fn test_stats_store_save_load_dates() {
        let base = std::env::temp_dir().join(format!(
            "atcs_stats_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        let stats_file = base.join("daily_stats.json");
        let archive_dir = base.join("archive");
        std::fs::create_dir_all(&archive_dir).unwrap();

        let store = DailyStatsStore::from_paths(stats_file, archive_dir.clone());
        let today = today_wib();
        let mut nodes = HashMap::new();
        nodes.insert(
            "node_01".to_string(),
            NodeStatsDoc {
                total: 10,
                counts: ClassCounts {
                    motor: 6,
                    mobil: 3,
                    bus: 0,
                    truk: 1,
                },
                ..Default::default()
            },
        );
        let doc = DailyStatsDoc {
            date: today.clone(),
            nodes,
        };
        store.save_atomic(&doc).unwrap();
        std::fs::write(
            archive_dir.join("daily_stats_2026-12-01.json"),
            r#"{"date":"2026-12-01","nodes":{"node_01":{"total":4,"counts":{"motor":3,"mobil":1,"truk":0}}}}"#,
        )
        .unwrap();

        let loaded = store.load_date(&today).unwrap();
        assert_eq!(loaded.nodes["node_01"].counts.motor, 6);
        let dates = store.recorded_dates();
        assert!(dates.contains(&"2026-12-01".to_string()));
        assert!(dates.contains(&today));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn test_archive_and_stale_boot_and_legacy_discovery() {
        let base = std::env::temp_dir().join(format!(
            "atcs_stats_archive_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        let logs = base.join("logs");
        let archive_dir = logs.join("archive");
        std::fs::create_dir_all(&archive_dir).unwrap();
        let stats_file = logs.join("daily_stats.json");
        let store = DailyStatsStore::from_paths(stats_file.clone(), archive_dir.clone());

        // Stale yesterday snapshot with data gets archived on load_or_archive_today
        let mut nodes = HashMap::new();
        nodes.insert(
            "node_01".to_string(),
            NodeStatsDoc {
                total: 5,
                counts: ClassCounts { motor: 5, mobil: 0, bus: 0, truk: 0 },
                ..Default::default()
            },
        );
        let stale_doc = DailyStatsDoc {
            date: "2026-11-10".to_string(),
            nodes,
        };
        store.save_atomic(&stale_doc).unwrap();
        let booted = store.load_or_archive_today();
        assert_eq!(booted.date, today_wib());
        assert!(booted.nodes.is_empty());
        assert!(archive_dir.join("daily_stats_2026-11-10.json").is_file());

        // Legacy root-level file with data is discovered; empty file is ignored
        std::fs::write(
            logs.join("daily_stats_2026-11-08.json"),
            r#"{"date":"2026-11-08","nodes":{"node_01":{"total":3,"counts":{"motor":2,"mobil":1,"truk":0}}}}"#,
        )
        .unwrap();
        std::fs::write(
            archive_dir.join("daily_stats_2026-11-09.json"),
            r#"{"date":"2026-11-09","nodes":{}}"#,
        )
        .unwrap();

        let dates = store.recorded_dates();
        assert!(dates.contains(&"2026-11-10".to_string()));
        assert!(dates.contains(&"2026-11-08".to_string()));
        assert!(!dates.contains(&"2026-11-09".to_string()));
        assert_eq!(store.load_date("2026-11-08").unwrap().nodes["node_01"].counts.mobil, 1);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn test_compute_smp_and_peak_metrics() {
        assert!((compute_smp(100, 50, 0, 10) - 88.0).abs() < 1e-6);
        assert!((compute_smp(0, 0, 0, 0) - 0.0).abs() < 1e-6);

        let mut hourly = HashMap::new();
        hourly.insert("08".to_string(), BucketCounts { motor: 20, mobil: 10, bus: 0, truk: 2, total: 32, by_direction: HashMap::new() });
        hourly.insert("09".to_string(), BucketCounts { motor: 60, mobil: 30, bus: 0, truk: 10, total: 100, by_direction: HashMap::new() });

        let mut slots = HashMap::new();
        slots.insert("09:00".to_string(), BucketCounts { motor: 30, mobil: 15, bus: 0, truk: 5, total: 50, by_direction: HashMap::new() });
        slots.insert("09:15".to_string(), BucketCounts { motor: 30, mobil: 15, bus: 0, truk: 5, total: 50, by_direction: HashMap::new() });

        let pm = compute_peak_metrics(&slots, &hourly);
        assert_eq!(pm.peak_hour_label.as_deref(), Some("09:00"));
        assert_eq!(pm.peak_hour_volume, 100);
        assert_eq!(pm.peak_slot_volume, 50);
        assert_eq!(pm.phf, Some(0.5));

        let empty_pm = compute_peak_metrics(&HashMap::new(), &HashMap::new());
        assert_eq!(empty_pm.phf, None);
        assert_eq!(empty_pm.peak_hour_label, None);
    }

    #[test]
    fn test_legacy_archive_without_bus_field_defaults_zero() {
        let c1: ClassCounts = serde_json::from_str(r#"{"motor":10,"mobil":5,"truk":3}"#).unwrap();
        assert_eq!(c1.bus, 0);
        assert_eq!(c1.truk, 3);
        assert_eq!(c1.total(), 18);

        let c2: ClassCounts =
            serde_json::from_str(r#"{"motor":10,"mobil":5,"truk/bus":3}"#).unwrap();
        assert_eq!(c2.bus, 0);
        assert_eq!(c2.truk, 3);
        assert_eq!(c2.total(), 18);

        assert!((compute_smp(10, 5, 2, 3) - 14.0).abs() < 1e-6);
    }

    #[test]
    fn test_month_helpers_and_load_month_docs() {
        assert!(is_valid_month("2026-01"));
        assert!(is_valid_month("2024-12"));
        assert!(!is_valid_month("2026-13"));
        assert!(!is_valid_month("2026-00"));
        assert!(!is_valid_month("bad"));

        assert_eq!(days_in_month(2024, 2), 29);
        assert_eq!(days_in_month(2025, 2), 28);
        assert_eq!(days_in_month(2026, 4), 30);
        assert_eq!(all_month_dates("2024-02").len(), 29);
        assert_eq!(all_month_dates("2025-02").len(), 28);
        assert!(all_month_dates("invalid").is_empty());

        let base = std::env::temp_dir().join(format!("atcs_rs_month_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let logs = base.join("logs");
        let archive = logs.join("archive");
        let store = DailyStatsStore::from_paths(logs.join("daily_stats.json"), archive.clone());

        let mut d1_nodes = HashMap::new();
        d1_nodes.insert(
            "node_01".to_string(),
            NodeStatsDoc {
                total: 12,
                counts: ClassCounts { motor: 8, mobil: 3, bus: 0, truk: 1 },
                ..Default::default()
            },
        );
        store
            .archive_atomic(
                &DailyStatsDoc {
                    date: "2026-11-05".to_string(),
                    nodes: d1_nodes,
                },
                "2026-11-05",
            )
            .unwrap();

        let mut d2_nodes = HashMap::new();
        d2_nodes.insert(
            "node_01".to_string(),
            NodeStatsDoc {
                total: 7,
                counts: ClassCounts { motor: 5, mobil: 2, bus: 0, truk: 0 },
                ..Default::default()
            },
        );
        store
            .archive_atomic(
                &DailyStatsDoc {
                    date: "2026-11-20".to_string(),
                    nodes: d2_nodes,
                },
                "2026-11-20",
            )
            .unwrap();

        let month_docs = store.load_month_docs("2026-11");
        assert_eq!(month_docs.len(), 2);
        assert_eq!(month_docs["2026-11-05"].nodes["node_01"].total, 12);
        assert_eq!(month_docs["2026-11-20"].nodes["node_01"].counts.mobil, 2);

        let _ = std::fs::remove_dir_all(&base);
    }
}

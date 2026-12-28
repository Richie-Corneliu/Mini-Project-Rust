use std::net::SocketAddr;
use std::path::PathBuf;

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::Value;
use tower::ServiceExt;

use atcs_rs::api;
use atcs_rs::state::AppState;

fn setup_temp_project(tag: &str) -> PathBuf {
    let base = std::env::temp_dir().join(format!("atcs_rs_it_{tag}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(base.join("config")).unwrap();
    std::fs::create_dir_all(base.join("logs")).unwrap();
    std::fs::write(
        base.join("config").join("nodes.yaml"),
        r#"# Node registry
nodes:
- id: node_01
  nama: Simpang Omnia
  lat: -7.419797
  lng: 109.229791
  source: rtsp://admin:secret@10.26.110.128/h264/ch1/main/av_stream/
  zones:
  - name: zone
    polygon:
    - - 13
      - 701
    - - 34
      - 21
    - - 722
      - 5
"#,
    )
    .unwrap();
    base
}

async fn read_json(resp: axum::response::Response) -> Value {
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).unwrap()
}

#[tokio::test]
async fn test_status_and_nodes_redacted() {
    let root = setup_temp_project("status_nodes");
    let state = AppState::new(root.clone(), "logs/daily_stats.json", None);
    state.seed_from_daily_stats().await;
    let app = api::router(state);

    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/status")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = read_json(resp).await;
    assert_eq!(body["status"], "active");
    assert_eq!(body["nodes"][0], "node_01");

    let resp = app
        .oneshot(
            Request::builder()
                .uri("/api/v1/nodes")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = read_json(resp).await;
    assert_eq!(
        body["nodes"][0]["source"],
        "rtsp://***:***@10.26.110.128/h264/ch1/main/av_stream/"
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn test_nodes_crud_roundtrip() {
    let root = setup_temp_project("crud");
    let state = AppState::new(root.clone(), "logs/daily_stats.json", None);
    let app = api::router(state);

    // Create
    let create_payload = serde_json::json!({
        "nama": "Simpang Baru",
        "lat": -7.425,
        "lng": 109.235,
        "source": "rtsp://user:pw@10.0.0.5/stream"
    });
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/nodes")
                .header("content-type", "application/json")
                .body(Body::from(create_payload.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    let created = read_json(resp).await;
    let new_id = created["node"]["id"].as_str().unwrap().to_string();
    assert_eq!(new_id, "node_02");

    // Update (keep redacted source -> source_changed = false)
    let update_payload = serde_json::json!({
        "nama": "Simpang Baru Updated",
        "source": "rtsp://***:***@10.0.0.5/stream"
    });
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("PUT")
                .uri(format!("/api/v1/nodes/{new_id}"))
                .header("content-type", "application/json")
                .body(Body::from(update_payload.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let updated = read_json(resp).await;
    assert_eq!(updated["node"]["nama"], "Simpang Baru Updated");
    assert_eq!(updated["source_changed"], false);

    // Delete
    let resp = app
        .oneshot(
            Request::builder()
                .method("DELETE")
                .uri(format!("/api/v1/nodes/{new_id}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let deleted = read_json(resp).await;
    assert_eq!(deleted["deleted"], new_id);

    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn test_traffic_data_and_export_csv() {
    let root = setup_temp_project("traffic_csv");
    let state = AppState::new(root.clone(), "logs/daily_stats.json", None);
    state.seed_from_daily_stats().await;
    let app = api::router(state);

    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/traffic-data")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let td = read_json(resp).await;
    assert_eq!(td["is_historical"], false);
    assert_eq!(td["nodes"]["node_01"]["nama"], "Simpang Omnia");

    let resp = app
        .oneshot(
            Request::builder()
                .uri("/api/v1/export-csv/node_01")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let text = String::from_utf8(bytes.to_vec()).unwrap();
    assert!(text.starts_with('\u{feff}'));
    let lines: Vec<&str> = text.trim_start_matches('\u{feff}').lines().collect();
    // 1 header + 96 intervals + 1 TOTAL row = 98 lines
    assert_eq!(lines.len(), 98);
    assert_eq!(lines[0], "Interval Waktu,Arah,Motor,Mobil,Bus,Truk,Total");
    assert!(lines.last().unwrap().starts_with("TOTAL,Semua,"));

    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn test_shutdown_localhost_only() {
    let root = setup_temp_project("shutdown");
    let state = AppState::new(root.clone(), "logs/daily_stats.json", None);
    let app = api::router(state);

    // Remote IP -> 403
    let mut req_remote = Request::builder()
        .method("POST")
        .uri("/api/v1/system/shutdown")
        .body(Body::empty())
        .unwrap();
    req_remote
        .extensions_mut()
        .insert(ConnectInfo(SocketAddr::from(([192, 168, 1, 50], 1234))));
    let resp = app.clone().oneshot(req_remote).await.unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);

    // Localhost IP -> 200
    let mut req_local = Request::builder()
        .method("POST")
        .uri("/api/v1/system/shutdown")
        .body(Body::empty())
        .unwrap();
    req_local
        .extensions_mut()
        .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 1234))));
    let resp = app.oneshot(req_local).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = read_json(resp).await;
    assert_eq!(body["status"], "shutting_down");

    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn test_telemetry_and_zone_queue() {
    let root = setup_temp_project("telemetry_zone");
    let state = AppState::new(root.clone(), "logs/daily_stats.json", None);
    let app = api::router(state.clone());

    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/system/telemetry")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let tel = read_json(resp).await;
    assert_eq!(tel["engine"], "idle");
    assert_eq!(tel["ui_variant"], "macos-liquid-glass");
    assert!(tel["uptime_seconds"].is_u64());
    assert_eq!(tel["active_workers"], 0);

    let zone_payload = serde_json::json!({
        "zones": [{
            "id": "zone_1",
            "name": "Jalur Utama",
            "direction": "all",
            "color": "#38bdf8",
            "points": [[10, 10], [100, 10], [100, 100], [10, 100]]
        }]
    });
    let resp = app
        .oneshot(
            Request::builder()
                .method("PUT")
                .uri("/api/v1/nodes/node_01/zones")
                .header("content-type", "application/json")
                .body(Body::from(zone_payload.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let zres = read_json(resp).await;
    assert_eq!(zres["applied"], true);

    let cmds = state.pop_commands("node_01").await;
    assert_eq!(cmds.len(), 1);
    assert_eq!(cmds[0]["action"], "update_zone");

    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn test_viewer_refcount_keeps_render_active() {
    let root = setup_temp_project("viewer_refcount");
    let state = AppState::new(root.clone(), "logs/daily_stats.json", None);
    assert!(!state.is_node_render_active("node_01").await);

    let g1 = state.add_viewer("node_01");
    let g2 = state.add_viewer("node_01");
    assert_eq!(state.viewer_count("node_01"), 2);
    assert!(state.is_node_render_active("node_01").await);

    drop(g1);
    assert_eq!(state.viewer_count("node_01"), 1);
    assert!(state.is_node_render_active("node_01").await);

    drop(g2);
    assert_eq!(state.viewer_count("node_01"), 0);
    assert!(!state.is_node_render_active("node_01").await);

    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn test_alerts_lifecycle_and_ack() {
    let root = setup_temp_project("alerts");
    let state = AppState::new(root.clone(), "logs/daily_stats.json", None);
    state.observe_traffic_status("node_01", "Simpang Omnia", 10).await;
    // Duplicate same status -> 0 alerts
    state.observe_traffic_status("node_01", "Simpang Omnia", 12).await;
    // Escalate to PADAT -> 0 alerts (only MACET triggers alerts)
    state.observe_traffic_status("node_01", "Simpang Omnia", 30).await;
    // Escalate to MACET -> 1 critical alert
    state.observe_traffic_status("node_01", "Simpang Omnia", 75).await;
    // Recovery to LANCAR -> no recovery alert
    state.observe_traffic_status("node_01", "Simpang Omnia", 10).await;
    // Re-enter MACET inside 60s cooldown -> suppressed
    state.observe_traffic_status("node_01", "Simpang Omnia", 80).await;

    let app = api::router(state.clone());
    let resp = app
        .clone()
        .oneshot(Request::builder().uri("/api/v1/alerts").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let data = read_json(resp).await;
    assert_eq!(data["unread_count"], 1);
    assert_eq!(data["alerts"].as_array().unwrap().len(), 1);
    assert_eq!(data["alerts"][0]["severity"], "critical");

    let resp = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/alerts/ack")
                .header("content-type", "application/json")
                .body(Body::from("{}"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let acked = read_json(resp).await;
    assert_eq!(acked["unread_count"], 0);

    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn test_summary_csv_and_snapshot_and_diagnostics() {
    let root = setup_temp_project("summary_snap");
    let state = AppState::new(root.clone(), "logs/daily_stats.json", None);
    state.seed_from_daily_stats().await;
    {
        let mut map = state.inner.nodes_state.write().await;
        let st = map.entry("node_01".to_string()).or_default();
        st.motor = 100;
        st.mobil = 50;
        st.truk = 10;
    }
    let app = api::router(state.clone());

    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/export-summary-csv")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let text = String::from_utf8(resp.into_body().collect().await.unwrap().to_bytes().to_vec()).unwrap();
    let lines: Vec<&str> = text.trim_start_matches('\u{feff}').lines().collect();
    assert_eq!(lines[0], "Simpang,Status,Motor,Mobil,Bus,Truk,Total,SMP,SMP/Jam,Jam Puncak,Slot Puncak,PHF");
    assert!(lines[1].contains("88.0"));
    assert!(lines.last().unwrap().starts_with("TOTAL JARINGAN,Semua,"));

    // No frame yet -> 503
    let resp503 = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/snapshot/node_01")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp503.status(), StatusCode::SERVICE_UNAVAILABLE);

    // Frame present -> 200 JPEG
    state
        .inner
        .latest_frames
        .write()
        .await
        .insert("node_01".to_string(), (1, bytes::Bytes::from_static(&[0xFF, 0xD8, 0xAA, 0xFF, 0xD9])));
    let resp200 = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/snapshot/node_01")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp200.status(), StatusCode::OK);
    let jpg = resp200.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(&jpg[..2], &[0xFF, 0xD8]);

    // Diagnostics command queues properly even with non-JSON Content-Type & empty body
    let diag_resp = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/control/node_01/diagnostics")
                .header("content-type", "application/x-www-form-urlencoded")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(diag_resp.status(), StatusCode::OK);
    let cmds = state.pop_commands("node_01").await;
    assert_eq!(cmds[0], serde_json::json!("diagnostics"));

    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn test_sse_stream_endpoint_headers() {
    let root = setup_temp_project("sse");
    let state = AppState::new(root.clone(), "logs/daily_stats.json", None);
    let app = api::router(state);
    let resp = app
        .oneshot(
            Request::builder()
                .uri("/api/v1/stream/events")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let ct = resp
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(ct.contains("text/event-stream"), "got content-type: {ct}");
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn test_monthly_csv_node_and_summary() {
    let root = setup_temp_project("monthly_csv");
    let state = AppState::new(root.clone(), "logs/daily_stats.json", None);
    state.seed_from_daily_stats().await;

    // Archive two days inside 2026-11
    let mut day1_nodes = std::collections::HashMap::new();
    let mut day1_hourly = std::collections::HashMap::new();
    day1_hourly.insert(
        "08".to_string(),
        atcs_rs::stats::BucketCounts {
            motor: 10,
            mobil: 5,
            bus: 0,
            truk: 1,
            total: 16,
            by_direction: Default::default(),
        },
    );
    let mut day1_slots = std::collections::HashMap::new();
    day1_slots.insert(
        "08:00".to_string(),
        atcs_rs::stats::BucketCounts {
            motor: 10,
            mobil: 5,
            bus: 0,
            truk: 1,
            total: 16,
            by_direction: Default::default(),
        },
    );
    day1_nodes.insert(
        "node_01".to_string(),
        atcs_rs::stats::NodeStatsDoc {
            total: 16,
            counts: atcs_rs::stats::ClassCounts { motor: 10, mobil: 5, bus: 0, truk: 1 },
            by_direction: Default::default(),
            hourly_counts: day1_hourly,
            slot_counts: day1_slots,
            session_starts: Vec::new(),
        },
    );
    state
        .inner
        .stats_store
        .archive_atomic(
            &atcs_rs::stats::DailyStatsDoc {
                date: "2026-11-05".to_string(),
                nodes: day1_nodes,
            },
            "2026-11-05",
        )
        .unwrap();

    let mut day2_nodes = std::collections::HashMap::new();
    day2_nodes.insert(
        "node_01".to_string(),
        atcs_rs::stats::NodeStatsDoc {
            total: 24,
            counts: atcs_rs::stats::ClassCounts { motor: 14, mobil: 8, bus: 0, truk: 2 },
            ..Default::default()
        },
    );
    state
        .inner
        .stats_store
        .archive_atomic(
            &atcs_rs::stats::DailyStatsDoc {
                date: "2026-11-20".to_string(),
                nodes: day2_nodes,
            },
            "2026-11-20",
        )
        .unwrap();

    let app = api::router(state);

    // Invalid month -> 400
    let bad = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/export-monthly-csv/node_01?month=2026-13")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bad.status(), StatusCode::BAD_REQUEST);

    // Unknown node -> 404
    let miss = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/export-monthly-csv/node_99?month=2026-11")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(miss.status(), StatusCode::NOT_FOUND);

    // Per-node monthly CSV
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/export-monthly-csv/node_01?month=2026-11")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let cd = resp
        .headers()
        .get("content-disposition")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(cd.contains("laporan_bulanan_Simpang_Omnia_11-2026.csv"), "cd={cd}");
    let body_bytes = resp.into_body().collect().await.unwrap().to_bytes();
    assert!(body_bytes.starts_with("\u{feff}".as_bytes()), "missing UTF-8 BOM");
    let text = String::from_utf8(body_bytes.to_vec()).unwrap();
    let lines: Vec<&str> = text.trim_start_matches('\u{feff}').lines().collect();
    assert_eq!(lines[0], "Tanggal,Arah,Motor,Mobil,Bus,Truk,Total,SMP,Jam Puncak,PHF");
    assert!(lines.iter().any(|l| l.starts_with("05-11-2026,Semua,10,5,0,1,16,8.8,08:00,0.25")));
    assert!(lines.iter().any(|l| l.starts_with("20-11-2026,Semua,14,8,0,2,24,14.1,")));
    assert!(lines.iter().any(|l| *l == "TOTAL BULAN,Semua,24,13,0,3,40,22.9,-,-"));
    assert!(lines.iter().any(|l| l.starts_with("RATA-RATA / HARI AKTIF,2 hari,12.0,6.5,0.0,1.5,20.0,")));

    // Summary monthly CSV
    let sum_resp = app
        .oneshot(
            Request::builder()
                .uri("/api/v1/export-monthly-summary-csv?month=2026-11")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(sum_resp.status(), StatusCode::OK);
    let sum_cd = sum_resp
        .headers()
        .get("content-disposition")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(sum_cd.contains("rekap_bulanan_semua_simpang_11-2026.csv"), "cd={sum_cd}");
    let sum_text = String::from_utf8(sum_resp.into_body().collect().await.unwrap().to_bytes().to_vec()).unwrap();
    let sum_lines: Vec<&str> = sum_text.trim_start_matches('\u{feff}').lines().collect();
    assert_eq!(
        sum_lines[0],
        "Simpang,Hari Aktif,Motor,Mobil,Bus,Truk,Total,SMP,Rata-rata/Hari,Tanggal Puncak,Volume Puncak"
    );
    assert!(sum_lines.iter().any(|l| *l == "Simpang Omnia,2,24,13,0,3,40,22.9,20.0,20-11-2026,24"));
    assert!(sum_lines.last().unwrap().starts_with("TOTAL JARINGAN,2,24,13,0,3,40,22.9,20.0,-,-"));

    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn test_delete_node_purges_state_and_daily_stats_no_resurrection() {
    let root = setup_temp_project("del_purge");
    let store = atcs_rs::stats::DailyStatsStore::new(&root, "logs/daily_stats.json");
    let today = atcs_rs::stats::today_wib();
    let mut day_nodes = std::collections::HashMap::new();
    day_nodes.insert(
        "node_01".to_string(),
        atcs_rs::stats::NodeStatsDoc {
            total: 10,
            counts: atcs_rs::stats::ClassCounts { motor: 6, mobil: 3, bus: 0, truk: 1 },
            ..Default::default()
        },
    );
    day_nodes.insert(
        "ghost_old".to_string(),
        atcs_rs::stats::NodeStatsDoc {
            total: 99,
            counts: atcs_rs::stats::ClassCounts { motor: 99, mobil: 0, bus: 0, truk: 0 },
            ..Default::default()
        },
    );
    store
        .save_atomic(&atcs_rs::stats::DailyStatsDoc {
            date: today,
            nodes: day_nodes,
        })
        .unwrap();

    let state = AppState::new(root.clone(), "logs/daily_stats.json", None);
    state.seed_from_daily_stats().await;
    // Unregistered ghost_old must NOT be seeded or returned in /traffic-data
    let app = api::router(state.clone());
    let td_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/traffic-data")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let td = read_json(td_resp).await;
    assert!(td["nodes"].get("ghost_old").is_none());
    assert!(td["nodes"].get("node_01").is_some());

    // Delete node_01 -> gone from registry, runtime state, traffic-data, and today's daily_stats.json
    let del_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("DELETE")
                .uri("/api/v1/nodes/node_01")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(del_resp.status(), StatusCode::OK);

    let td_after = read_json(
        app.clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/traffic-data")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap(),
    )
    .await;
    assert!(td_after["nodes"].get("node_01").is_none());

    let persisted = store.load_today();
    assert!(!persisted.nodes.contains_key("node_01"));

    // Fresh boot / re-seed must NOT resurrect node_01
    let state2 = AppState::new(root.clone(), "logs/daily_stats.json", None);
    state2.seed_from_daily_stats().await;
    let app2 = api::router(state2);
    let td_reseed = read_json(
        app2.oneshot(
            Request::builder()
                .uri("/api/v1/traffic-data")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap(),
    )
    .await;
    assert!(td_reseed["nodes"].get("node_01").is_none());

    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn test_toggle_node_inactive_and_active_preserves_counts() {
    let root = setup_temp_project("toggle_inactive");
    let state = AppState::new(root.clone(), "logs/daily_stats.json", None);
    state.seed_from_daily_stats().await;
    {
        let mut map = state.inner.nodes_state.write().await;
        let st = map.entry("node_01".to_string()).or_default();
        st.motor = 25;
        st.mobil = 10;
        st.occupancy = 45;
        st.fps = 24.0;
        st.last_seen = Some(std::time::Instant::now());
    }
    let app = api::router(state.clone());

    // Toggle inactive
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/nodes/node_01/toggle")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = read_json(resp).await;
    assert_eq!(body["enabled"], false);
    assert_eq!(body["node"]["enabled"], false);

    let td = read_json(
        app.clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/traffic-data")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(td["nodes"]["node_01"]["enabled"], false);
    assert_eq!(td["nodes"]["node_01"]["status"], "NONAKTIF");
    assert_eq!(td["nodes"]["node_01"]["stream_status"], "INACTIVE");
    assert_eq!(td["nodes"]["node_01"]["online"], false);
    assert_eq!(td["nodes"]["node_01"]["motor"], 25);
    assert_eq!(td["nodes"]["node_01"]["mobil"], 10);

    // Video feed returns 503 when inactive
    let vf = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/video-feed/node_01")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(vf.status(), StatusCode::SERVICE_UNAVAILABLE);

    // Toggle back active
    let resp2 = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/nodes/node_01/toggle")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp2.status(), StatusCode::OK);
    let body2 = read_json(resp2).await;
    assert_eq!(body2["enabled"], true);

    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn test_export_node_xlsx() {
    fn zip_entry_names(bytes: &[u8]) -> Vec<String> {
        let mut names = Vec::new();
        let mut i = 0usize;
        while i + 30 <= bytes.len() {
            if &bytes[i..i + 4] == b"PK\x03\x04" {
                let comp_size = u32::from_le_bytes([
                    bytes[i + 18],
                    bytes[i + 19],
                    bytes[i + 20],
                    bytes[i + 21],
                ]) as usize;
                let fname_len = u16::from_le_bytes([bytes[i + 26], bytes[i + 27]]) as usize;
                let extra_len = u16::from_le_bytes([bytes[i + 28], bytes[i + 29]]) as usize;
                let fname_start = i + 30;
                let fname_end = fname_start + fname_len;
                if fname_end <= bytes.len() {
                    if let Ok(name) = std::str::from_utf8(&bytes[fname_start..fname_end]) {
                        names.push(name.to_string());
                    }
                    let next = fname_end + extra_len + comp_size;
                    if next > i {
                        i = next;
                        continue;
                    }
                }
            }
            i += 1;
        }
        names
    }

    let root = setup_temp_project("export_xlsx");
    let state = AppState::new(root.clone(), "logs/daily_stats.json", None);
    state.seed_from_daily_stats().await;
    {
        let mut map = state.inner.nodes_state.write().await;
        let st = map.entry("node_01".to_string()).or_default();
        st.motor = 120;
        st.mobil = 45;
        st.truk = 8;
        let mut b = atcs_rs::stats::BucketCounts {
            motor: 120,
            mobil: 45,
            bus: 0,
            truk: 8,
            total: 173,
            by_direction: std::collections::HashMap::new(),
        };
        b.by_direction.insert(
            "zone".to_string(),
            atcs_rs::stats::ClassCounts {
                motor: 120,
                mobil: 45,
                bus: 0,
                truk: 8,
            },
        );
        st.slot_counts.insert("10:00".to_string(), b);
    }
    let app = api::router(state);

    // 1. Primary endpoint
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/export-xlsx/node_01")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let ct = resp
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert_eq!(
        ct,
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
    );
    let cd = resp
        .headers()
        .get("content-disposition")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(cd.contains("laporan_counting_Simpang_Omnia_") && cd.contains(".xlsx"));
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    assert!(bytes.starts_with(b"PK\x03\x04"));
    let entries = zip_entry_names(&bytes);
    for required in [
        "xl/worksheets/sheet1.xml",
        "xl/worksheets/sheet2.xml",
        "xl/worksheets/sheet3.xml",
        "xl/charts/chart1.xml",
        "xl/charts/chart2.xml",
        "xl/charts/chart3.xml",
    ] {
        assert!(
            entries.iter().any(|e| e == required),
            "missing zip entry {required} in {entries:?}"
        );
    }

    // 2. Alias route with explicit date
    let resp_alias = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/nodes/node_01/export-xlsx?date=2026-12-17")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp_alias.status(), StatusCode::OK);

    // 3. Invalid date -> 400
    let resp_bad = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/export-xlsx/node_01?date=not-a-date")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp_bad.status(), StatusCode::BAD_REQUEST);

    // 4. Unknown node -> 404
    let resp_missing = app
        .oneshot(
            Request::builder()
                .uri("/api/v1/export-xlsx/unknown_99")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp_missing.status(), StatusCode::NOT_FOUND);

    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn test_legacy_archive_history_and_csv_export_bus_defaults_zero() {
    let root = setup_temp_project("legacy_bus_zero");
    let archive_dir = root.join("logs").join("archive");
    std::fs::create_dir_all(&archive_dir).unwrap();
    std::fs::write(
        archive_dir.join("daily_stats_2026-10-15.json"),
        r#"{"date":"2026-10-15","nodes":{"node_01":{"total":19,"counts":{"motor":10,"mobil":5,"truk":4}}}}"#,
    )
    .unwrap();

    let state = AppState::new(root.clone(), "logs/daily_stats.json", None);
    let app = api::router(state);

    let hist_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/history/node_01/2026-10-15")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(hist_resp.status(), StatusCode::OK);
    let hist = read_json(hist_resp).await;
    assert_eq!(hist["bus"], 0);
    assert_eq!(hist["truk"], 4);

    let csv_resp = app
        .oneshot(
            Request::builder()
                .uri("/api/v1/export-csv/node_01?date=2026-10-15")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(csv_resp.status(), StatusCode::OK);
    let text = String::from_utf8(csv_resp.into_body().collect().await.unwrap().to_bytes().to_vec())
        .unwrap();
    assert!(text.contains("TOTAL,Semua,10,5,0,4,19"), "csv={text}");

    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn test_node_crud_bus_calibration_roundtrip() {
    let root = setup_temp_project("bus_cal_crud");
    let state = AppState::new(root.clone(), "logs/daily_stats.json", None);
    let app = api::router(state);

    let create_payload = serde_json::json!({
        "nama": "Simpang Bus",
        "lat": -7.425,
        "lng": 109.235,
        "source": "rtsp://user:pw@10.0.0.6/stream",
        "bus_min_area": 18500.0,
        "bus_min_height_ratio": 0.085
    });
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/nodes")
                .header("content-type", "application/json")
                .body(Body::from(create_payload.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    let created = read_json(resp).await;
    let new_id = created["node"]["id"].as_str().unwrap().to_string();
    assert_eq!(created["node"]["bus_min_area"], 18500.0);
    assert_eq!(created["node"]["bus_min_height_ratio"], 0.085);

    let update_payload = serde_json::json!({
        "bus_min_area": 19500.0,
        "bus_min_height_ratio": 0.09
    });
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("PUT")
                .uri(format!("/api/v1/nodes/{new_id}"))
                .header("content-type", "application/json")
                .body(Body::from(update_payload.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let updated = read_json(resp).await;
    assert_eq!(updated["node"]["bus_min_area"], 19500.0);
    assert_eq!(updated["node"]["bus_min_height_ratio"], 0.09);

    let _ = std::fs::remove_dir_all(&root);
}

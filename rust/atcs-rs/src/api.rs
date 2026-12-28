use std::collections::{BTreeMap, HashMap, HashSet};
use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::{ConnectInfo, Path, Query, State};
use axum::http::header::{CONTENT_DISPOSITION, CONTENT_TYPE};
use axum::http::{HeaderMap, HeaderName, StatusCode};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use bytes::Bytes;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;
use tower_http::cors::{Any, CorsLayer};
use tower_http::services::ServeDir;

use crate::config::{
    CanonicalZone, RawNode, create_node_entry, delete_node_entry, normalize_zones,
    save_zones_entry, set_node_enabled_entry, update_node_entry,
};
use crate::report_xlsx::{NodeReportInput, build_node_daily_xlsx};
use crate::state::{
    AppState, NodeLiveState, PREVIEW_TTL_SEC, PublicNodeState, WorkerControlEvent,
    build_historical_state, build_public_state,
};
use crate::stats::{
    BucketCounts, ClassCounts, DailyStatsDoc, NodeStatsDoc, all_month_dates, all_slot_keys,
    compute_peak_metrics, compute_smp, current_month_wib, format_slot_interval, is_valid_date,
    is_valid_month, now_wib, today_wib,
};

type ApiError = (StatusCode, Json<Value>);

fn err_resp(status: StatusCode, detail: impl Into<String>) -> ApiError {
    (status, Json(json!({ "detail": detail.into() })))
}

fn require_api_key(state: &AppState, headers: &HeaderMap) -> Result<(), ApiError> {
    let Some(expected) = state.inner.api_key.as_deref() else {
        return Ok(());
    };
    let provided = headers
        .get("x-api-key")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if provided.as_bytes() == expected.as_bytes() {
        Ok(())
    } else {
        Err(err_resp(StatusCode::UNAUTHORIZED, "invalid or missing API key"))
    }
}

fn registry_map(state: &AppState) -> HashMap<String, RawNode> {
    state
        .load_nodes_cached()
        .iter()
        .cloned()
        .map(|n| (n.id.clone(), n))
        .collect()
}

fn ordered_registry(state: &AppState) -> Arc<Vec<RawNode>> {
    state.load_nodes_cached()
}

pub fn router(state: AppState) -> Router {
    let cors = CorsLayer::new()
        .allow_origin(Any)
        .allow_methods(Any)
        .allow_headers(Any)
        .expose_headers([CONTENT_DISPOSITION]);

    let api = Router::new()
        .route("/api/v1/status", get(api_status))
        .route("/api/v1/system/telemetry", get(system_telemetry))
        .route("/api/v1/system/shutdown", post(system_shutdown))
        .route("/api/v1/nodes", get(get_nodes).post(create_node))
        .route(
            "/api/v1/nodes/{node_id}",
            put(update_node).delete(delete_node),
        )
        .route("/api/v1/nodes/{node_id}/toggle", post(toggle_node_enabled))
        .route("/api/v1/history/dates", get(get_history_dates))
        .route("/api/v1/history/{node_id}/{date}", get(get_node_history))
        .route("/api/v1/traffic-data", get(get_traffic_data))
        .route("/api/v1/stream/events", get(stream_events))
        .route("/api/v1/alerts", get(get_alerts))
        .route("/api/v1/alerts/ack", post(ack_alerts))
        .route("/api/v1/set-focus/{node_id}", post(set_focus))
        .route("/api/v1/preview-focus/{node_id}", post(preview_focus))
        .route(
            "/api/v1/nodes/{node_id}/zones",
            put(save_node_zones).post(save_node_zones),
        )
        .route("/api/v1/control/{node_id}/{action}", post(control_node))
        .route("/api/v1/export-summary-csv", get(export_summary_csv))
        .route("/api/v1/export-csv/{node_id}", get(export_node_csv))
        .route(
            "/api/v1/nodes/{node_id}/export-csv",
            get(export_node_csv),
        )
        .route("/api/v1/export-xlsx/{node_id}", get(export_node_xlsx))
        .route(
            "/api/v1/nodes/{node_id}/export-xlsx",
            get(export_node_xlsx),
        )
        .route("/api/v1/export-monthly-summary-csv", get(export_monthly_summary_csv))
        .route("/api/v1/export-monthly-csv/{node_id}", get(export_monthly_node_csv))
        .route(
            "/api/v1/nodes/{node_id}/export-monthly-csv",
            get(export_monthly_node_csv),
        )
        .route("/api/v1/snapshot/{node_id}", get(snapshot_node))
        .route("/api/v1/video-feed/{node_id}", get(video_feed));

    let app = if state.inner.web_dir.is_dir() {
        api.fallback_service(ServeDir::new(&state.inner.web_dir).append_index_html_on_directories(true))
    } else {
        api.route("/", get(root_fallback))
    };

    app.layer(cors).with_state(state)
}

async fn root_fallback(State(state): State<AppState>) -> Json<Value> {
    let ids: Vec<String> = ordered_registry(&state).iter().map(|n| n.id.clone()).collect();
    Json(json!({
        "message": "Smart ATCS API Server Running",
        "status": "active",
        "nodes": ids
    }))
}

async fn api_status(State(state): State<AppState>) -> Json<Value> {
    let ids: Vec<String> = ordered_registry(&state).iter().map(|n| n.id.clone()).collect();
    Json(json!({
        "message": "Smart ATCS API Server Running",
        "status": "active",
        "nodes": ids
    }))
}

async fn build_telemetry_value(state: &AppState) -> Value {
    let t = &state.inner.telemetry;
    let ep = t.ep.read().await.clone();
    let avg_ms = t.avg_batch_ms_tenths.load(Ordering::Relaxed) as f64 / 10.0;
    let last_ms = t.last_batch_ms_tenths.load(Ordering::Relaxed) as f64 / 10.0;
    json!({
        "engine": ep,
        "max_batch": t.max_batch.load(Ordering::Relaxed),
        "avg_batch_ms": (avg_ms * 10.0).round() / 10.0,
        "last_batch_ms": (last_ms * 10.0).round() / 10.0,
        "total_batches": t.total_batches.load(Ordering::Relaxed),
        "total_frames": t.total_frames_inferred.load(Ordering::Relaxed),
        "active_workers": t.active_workers.load(Ordering::Relaxed),
        "uptime_seconds": t.server_started_at.elapsed().as_secs(),
        "ui_variant": "macos-liquid-glass"
    })
}

async fn system_telemetry(State(state): State<AppState>) -> Json<Value> {
    Json(build_telemetry_value(&state).await)
}

async fn get_alerts(State(state): State<AppState>) -> Json<Value> {
    let (alerts, unread_count) = state.list_alerts().await;
    Json(json!({ "alerts": alerts, "unread_count": unread_count }))
}

async fn ack_alerts(
    State(state): State<AppState>,
    body: Bytes,
) -> Json<Value> {
    let val = serde_json::from_slice::<Value>(&body).ok();
    let id = val.and_then(|v| v.get("id").and_then(|x| x.as_u64()));
    let unread_count = state.ack_alerts(id).await;
    Json(json!({ "unread_count": unread_count }))
}

async fn build_live_traffic_snapshot(state: &AppState) -> (String, HashMap<String, PublicNodeState>) {
    let nodes_arc = ordered_registry(state);
    let today = today_wib();
    let now = Instant::now();
    let blank = NodeLiveState::default();
    let mut snap: HashMap<String, PublicNodeState> = HashMap::with_capacity(nodes_arc.len());
    let tracked = state.inner.nodes_state.read().await;
    for rn in nodes_arc.iter() {
        let st = tracked.get(&rn.id).unwrap_or(&blank);
        snap.insert(rn.id.clone(), build_public_state(&rn.id, Some(rn), st, now));
    }
    (today, snap)
}

async fn stream_events(
    State(state): State<AppState>,
) -> impl IntoResponse {
    let (tx, rx) = mpsc::channel::<Result<Event, Infallible>>(16);
    let st = state.clone();
    let mut alert_rx = state.inner.alert_tx.subscribe();

    tokio::spawn(async move {
        let send_snapshot = |st: AppState, tx: mpsc::Sender<Result<Event, Infallible>>| async move {
            let (date, nodes) = build_live_traffic_snapshot(&st).await;
            let telemetry = build_telemetry_value(&st).await;
            let unread_alerts = st.unread_alert_count().await;
            let payload = json!({
                "date": date,
                "is_historical": false,
                "nodes": nodes,
                "telemetry": telemetry,
                "unread_alerts": unread_alerts,
            });
            let ev = Event::default().event("snapshot").data(payload.to_string());
            tx.send(Ok(ev)).await.is_ok()
        };

        if !send_snapshot(st.clone(), tx.clone()).await {
            return;
        }

        let mut interval = tokio::time::interval(Duration::from_millis(500));
        interval.tick().await;
        loop {
            tokio::select! {
                _ = interval.tick() => {
                    if tx.is_closed() || !send_snapshot(st.clone(), tx.clone()).await {
                        break;
                    }
                }
                res = alert_rx.recv() => {
                    match res {
                        Ok(data) => {
                            let ev = Event::default().event("alert").data(data);
                            if tx.send(Ok(ev)).await.is_err() {
                                break;
                            }
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    }
                }
                _ = st.inner.shutdown_notify.notified() => break,
            }
        }
    });

    Sse::new(ReceiverStream::new(rx)).keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))
}

async fn system_shutdown(
    State(state): State<AppState>,
    req: axum::extract::Request,
) -> Result<Json<Value>, ApiError> {
    let connect_info = req.extensions().get::<ConnectInfo<SocketAddr>>().copied();
    let is_local = connect_info.is_some_and(|ConnectInfo(addr)| {
        let ip = addr.ip();
        ip.is_loopback()
            || match ip {
                std::net::IpAddr::V6(v6) => v6.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback()),
                _ => false,
            }
    });
    if !is_local {
        return Err(err_resp(
            StatusCode::FORBIDDEN,
            "shutdown endpoint is restricted to localhost",
        ));
    }
    state.inner.shutdown_notify.notify_waiters();
    Ok(Json(json!({ "status": "shutting_down" })))
}

async fn get_nodes(State(state): State<AppState>) -> Json<Value> {
    let nodes: Vec<_> = ordered_registry(&state)
        .iter()
        .map(RawNode::to_public)
        .collect();
    Json(json!({ "nodes": nodes }))
}

async fn create_node(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(payload): Json<Value>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    require_api_key(&state, &headers)?;
    let saved = create_node_entry(&state.inner.nodes_path, &payload)
        .map_err(|(st, msg)| err_resp(st, msg))?;
    state.invalidate_nodes_cache();
    {
        let mut map = state.inner.nodes_state.write().await;
        map.entry(saved.id.clone()).or_default();
    }
    if saved.enabled {
        state
            .emit_worker_event(WorkerControlEvent::StartOrRestart(saved.clone()))
            .await;
    }
    Ok((
        StatusCode::CREATED,
        Json(json!({ "node": saved.to_public() })),
    ))
}

async fn update_node(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(node_id): Path<String>,
    Json(payload): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    require_api_key(&state, &headers)?;
    let (saved, source_changed) = update_node_entry(&state.inner.nodes_path, &node_id, &payload)
        .map_err(|(st, msg)| err_resp(st, msg))?;
    state.invalidate_nodes_cache();
    if saved.enabled {
        state
            .emit_worker_event(WorkerControlEvent::StartOrRestart(saved.clone()))
            .await;
    } else {
        state
            .emit_worker_event(WorkerControlEvent::Stop(node_id.clone()))
            .await;
        state.deactivate_node_runtime(&node_id).await;
    }
    Ok(Json(json!({
        "node": saved.to_public(),
        "source_changed": source_changed
    })))
}

async fn toggle_node_enabled(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(node_id): Path<String>,
    body: Bytes,
) -> Result<Json<Value>, ApiError> {
    require_api_key(&state, &headers)?;
    let desired = if body.is_empty() {
        None
    } else {
        serde_json::from_slice::<Value>(&body)
            .ok()
            .and_then(|v| v.get("enabled").and_then(Value::as_bool))
    };
    let saved = set_node_enabled_entry(&state.inner.nodes_path, &node_id, desired)
        .map_err(|(st, msg)| err_resp(st, msg))?;
    state.invalidate_nodes_cache();
    if saved.enabled {
        {
            let mut map = state.inner.nodes_state.write().await;
            map.entry(node_id.clone()).or_default();
        }
        state
            .emit_worker_event(WorkerControlEvent::StartOrRestart(saved.clone()))
            .await;
    } else {
        state
            .emit_worker_event(WorkerControlEvent::Stop(node_id.clone()))
            .await;
        state.deactivate_node_runtime(&node_id).await;
    }
    Ok(Json(json!({
        "node": saved.to_public(),
        "enabled": saved.enabled
    })))
}

async fn delete_node(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(node_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    require_api_key(&state, &headers)?;
    delete_node_entry(&state.inner.nodes_path, &node_id)
        .map_err(|(st, msg)| err_resp(st, msg))?;
    state.invalidate_nodes_cache();
    state
        .emit_worker_event(WorkerControlEvent::Stop(node_id.clone()))
        .await;
    state.purge_node_runtime(&node_id).await;
    state.inner.stats_store.remove_node_from_today(&node_id);

    let remaining = ordered_registry(&state);
    let mut focus = state.inner.active_focus.write().await;
    if focus.as_deref() == Some(node_id.as_str()) {
        *focus = remaining
            .iter()
            .find(|n| n.enabled)
            .or_else(|| remaining.first())
            .map(|n| n.id.clone());
    }
    Ok(Json(json!({
        "deleted": node_id,
        "active_focus": *focus
    })))
}

async fn get_history_dates(State(state): State<AppState>) -> Json<Value> {
    let today = today_wib();
    let mut dates: HashSet<String> = state
        .inner
        .stats_store
        .recorded_dates()
        .into_iter()
        .collect();
    {
        let map = state.inner.nodes_state.read().await;
        let has_live = map.values().any(|st| {
            (st.motor + st.mobil + st.bus + st.truk > 0)
                || !st.slot_counts.is_empty()
                || !st.hourly_counts.is_empty()
        });
        if has_live {
            dates.insert(today.clone());
        }
    }
    let mut sorted: Vec<String> = dates.into_iter().collect();
    sorted.sort();
    Json(json!({ "dates": sorted, "today": today }))
}

async fn get_node_history(
    State(state): State<AppState>,
    Path((node_id, date)): Path<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    if !is_valid_date(&date) {
        return Err(err_resp(
            StatusCode::BAD_REQUEST,
            "invalid date format, expected YYYY-MM-DD",
        ));
    }
    let reg_map = registry_map(&state);
    let today = today_wib();
    if date == today {
        let now = Instant::now();
        let st = {
            let map = state.inner.nodes_state.read().await;
            map.get(&node_id).cloned()
        };
        let live = match st {
            Some(s) => s,
            None => {
                if !reg_map.contains_key(&node_id) {
                    return Err(err_resp(StatusCode::NOT_FOUND, "Node not found"));
                }
                NodeLiveState::default()
            }
        };
        let pub_st = build_public_state(&node_id, reg_map.get(&node_id), &live, now);
        let mut val = serde_json::to_value(pub_st).unwrap_or_else(|_| json!({}));
        if let Some(obj) = val.as_object_mut() {
            obj.insert("node_id".to_string(), json!(node_id));
            obj.insert("date".to_string(), json!(date));
            obj.insert("is_historical".to_string(), json!(false));
        }
        return Ok(Json(val));
    }

    let doc = state.inner.stats_store.load_date(&date);
    let hist_node = doc.as_ref().and_then(|d| d.nodes.get(&node_id));
    if hist_node.is_none() && !reg_map.contains_key(&node_id) {
        return Err(err_resp(StatusCode::NOT_FOUND, "Node not found"));
    }
    let default_doc = Default::default();
    let pub_st = build_historical_state(
        &node_id,
        reg_map.get(&node_id),
        hist_node.unwrap_or(&default_doc),
    );
    let mut val = serde_json::to_value(pub_st).unwrap_or_else(|_| json!({}));
    if let Some(obj) = val.as_object_mut() {
        obj.insert("node_id".to_string(), json!(node_id));
        obj.insert("date".to_string(), json!(date));
    }
    Ok(Json(val))
}

#[derive(Debug, Deserialize)]
struct DateQuery {
    date: Option<String>,
}

async fn get_traffic_data(
    State(state): State<AppState>,
    Query(q): Query<DateQuery>,
) -> Result<Json<Value>, ApiError> {
    if let Some(ref d) = q.date
        && !is_valid_date(d)
    {
        return Err(err_resp(
            StatusCode::BAD_REQUEST,
            "invalid date format, expected YYYY-MM-DD",
        ));
    }
    let reg = registry_map(&state);
    let today = today_wib();
    if q.date.as_deref().is_none_or(|d| d == today) {
        let (date, snap) = build_live_traffic_snapshot(&state).await;
        return Ok(Json(json!({
            "date": date,
            "is_historical": false,
            "nodes": snap
        })));
    }

    let target_date = q.date.unwrap_or_else(|| today.clone());
    let doc = state.inner.stats_store.load_date(&target_date);
    let hist_nodes = doc.map(|d| d.nodes).unwrap_or_default();
    let mut snap: HashMap<String, PublicNodeState> = HashMap::new();
    for (nid, node_doc) in &hist_nodes {
        snap.insert(
            nid.clone(),
            build_historical_state(nid, reg.get(nid), node_doc),
        );
    }
    let blank = Default::default();
    for (nid, rn) in &reg {
        snap.entry(nid.clone()).or_insert_with(|| {
            build_historical_state(nid, Some(rn), hist_nodes.get(nid).unwrap_or(&blank))
        });
    }
    Ok(Json(json!({
        "date": target_date,
        "is_historical": true,
        "nodes": snap
    })))
}

async fn set_focus(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(node_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    require_api_key(&state, &headers)?;
    let mut focus = state.inner.active_focus.write().await;
    *focus = if node_id == "none" {
        None
    } else {
        Some(node_id)
    };
    Ok(Json(json!({ "focus": *focus })))
}

#[derive(Debug, Deserialize)]
struct PreviewQuery {
    ttl: Option<f64>,
}

async fn preview_focus(
    State(state): State<AppState>,
    Path(node_id): Path<String>,
    Query(q): Query<PreviewQuery>,
) -> Result<Json<Value>, ApiError> {
    let ttl = q.ttl.unwrap_or(PREVIEW_TTL_SEC);
    if !(0.5..=15.0).contains(&ttl) {
        return Err(err_resp(
            StatusCode::UNPROCESSABLE_ENTITY,
            "ttl must be between 0.5 and 15.0",
        ));
    }
    if node_id == "none" {
        state.clear_preview(None).await;
        return Ok(Json(json!({ "preview": Value::Null })));
    }
    let reg = registry_map(&state);
    let has_state = state.inner.nodes_state.read().await.contains_key(&node_id);
    if !reg.contains_key(&node_id) && !has_state {
        return Err(err_resp(StatusCode::NOT_FOUND, format!("unknown node {node_id}")));
    }
    state.touch_preview(&node_id, ttl).await;
    Ok(Json(json!({ "preview": node_id, "ttl": ttl })))
}

fn scale_zone_points_if_normalized(pts: &Value, fw: Option<f64>, fh: Option<f64>) -> Value {
    let (Some(fw), Some(fh)) = (fw, fh) else {
        return pts.clone();
    };
    if fw <= 0.0 || fh <= 0.0 {
        return pts.clone();
    }
    let Some(arr) = pts.as_array() else {
        return pts.clone();
    };
    if arr.len() < 3 {
        return pts.clone();
    }
    let mut pairs = Vec::with_capacity(arr.len());
    for p in arr {
        let Some(pair) = p.as_array() else {
            return pts.clone();
        };
        if pair.len() != 2 {
            return pts.clone();
        }
        let (Some(x), Some(y)) = (pair[0].as_f64(), pair[1].as_f64()) else {
            return pts.clone();
        };
        pairs.push((x, y));
    }
    if pairs
        .iter()
        .all(|(x, y)| (0.0..=1.0).contains(x) && (0.0..=1.0).contains(y))
    {
        Value::Array(
            pairs
                .into_iter()
                .map(|(x, y)| json!([(x * fw).round() as i32, (y * fh).round() as i32]))
                .collect(),
        )
    } else {
        pts.clone()
    }
}

async fn prepare_zones_payload(
    state: &AppState,
    payload: &Value,
    node_id: &str,
) -> Result<Vec<CanonicalZone>, String> {
    let (mut raw_zones, mut fw, mut fh) = if payload.is_array() {
        (payload.clone(), None, None)
    } else if let Some(obj) = payload.as_object() {
        let fw = obj.get("frame_width").and_then(|v| v.as_f64());
        let fh = obj.get("frame_height").and_then(|v| v.as_f64());
        let rz = if let Some(z) = obj.get("zones") {
            z.clone()
        } else if let Some(p) = obj.get("points") {
            Value::Array(vec![p.clone()])
        } else {
            return Err("zones or points is required".to_string());
        };
        (rz, fw, fh)
    } else {
        return Err("invalid zones payload".to_string());
    };

    if fw.is_none() || fh.is_none() {
        let map = state.inner.nodes_state.read().await;
        if let Some(st) = map.get(node_id)
            && let Some((w, h)) = st.frame_size
        {
            fw = Some(w as f64);
            fh = Some(h as f64);
        }
    }

    if let Some(arr) = raw_zones.as_array() {
        let is_flat_poly = arr.len() >= 3
            && arr.iter().all(|p| {
                p.as_array()
                    .is_some_and(|a| a.len() == 2 && a[0].is_number() && a[1].is_number())
            });
        let items = if is_flat_poly {
            vec![Value::Array(arr.clone())]
        } else {
            arr.clone()
        };
        let mut scaled = Vec::with_capacity(items.len());
        for z in items {
            if let Some(mut obj) = z.as_object().cloned() {
                let pts = obj
                    .get("points")
                    .filter(|v| !v.is_null())
                    .or_else(|| obj.get("polygon"))
                    .cloned()
                    .unwrap_or(Value::Null);
                let scaled_pts = scale_zone_points_if_normalized(&pts, fw, fh);
                if obj.contains_key("points") || !obj.contains_key("polygon") {
                    obj.insert("points".to_string(), scaled_pts);
                } else {
                    obj.insert("polygon".to_string(), scaled_pts);
                }
                scaled.push(Value::Object(obj));
            } else if z.is_array() {
                scaled.push(scale_zone_points_if_normalized(&z, fw, fh));
            } else {
                scaled.push(z);
            }
        }
        raw_zones = Value::Array(scaled);
    }

    normalize_zones(Some(&raw_zones), false, false)
}

async fn save_node_zones(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(node_id): Path<String>,
    Json(payload): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    require_api_key(&state, &headers)?;
    let prepared = prepare_zones_payload(&state, &payload, &node_id)
        .await
        .map_err(|e| err_resp(StatusCode::BAD_REQUEST, e))?;
    let saved = save_zones_entry(&state.inner.nodes_path, &node_id, prepared)
        .map_err(|(st, msg)| err_resp(st, msg))?;
    state.invalidate_nodes_cache();
    let cmd = json!({ "action": "update_zone", "zones": saved, "applied": true });
    state
        .inner
        .command_queue
        .write()
        .await
        .entry(node_id.clone())
        .or_default()
        .push(cmd);
    Ok(Json(json!({
        "node_id": node_id,
        "zones": saved,
        "applied": true
    })))
}

async fn control_node(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((node_id, action)): Path<(String, String)>,
    body: Bytes,
) -> Result<Json<Value>, ApiError> {
    require_api_key(&state, &headers)?;
    let reg = registry_map(&state);
    let has_state = state.inner.nodes_state.read().await.contains_key(&node_id);
    if !reg.contains_key(&node_id) && !has_state {
        return Err(err_resp(StatusCode::NOT_FOUND, format!("unknown node {node_id}")));
    }

    let payload = if body.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice::<Value>(&body).unwrap_or(Value::Null)
    };
    if action == "update_zone" {
        if payload.get("zones").is_some() {
            let prepared = prepare_zones_payload(&state, &payload, &node_id)
                .await
                .map_err(|e| err_resp(StatusCode::BAD_REQUEST, e))?;
            let saved = save_zones_entry(&state.inner.nodes_path, &node_id, prepared.clone())
                .unwrap_or(prepared);
            state.invalidate_nodes_cache();
            let cmd = json!({ "action": "update_zone", "zones": saved, "applied": true });
            state
                .inner
                .command_queue
                .write()
                .await
                .entry(node_id.clone())
                .or_default()
                .push(cmd);
            return Ok(Json(json!({
                "node_id": node_id,
                "action": action,
                "queued": true,
                "applied": true,
                "zones": saved
            })));
        }

        let points = payload.get("points").and_then(|v| v.as_array());
        let Some(pts) = points else {
            return Err(err_resp(
                StatusCode::BAD_REQUEST,
                "update_zone needs points: [[x, y], ...] with >=3 pairs normalized to 0.0-1.0",
            ));
        };
        if pts.len() < 3 {
            return Err(err_resp(
                StatusCode::BAD_REQUEST,
                "update_zone needs points: [[x, y], ...] with >=3 pairs normalized to 0.0-1.0",
            ));
        }
        let mut clean = Vec::with_capacity(pts.len());
        for p in pts {
            let Some(pair) = p.as_array() else {
                return Err(err_resp(
                    StatusCode::BAD_REQUEST,
                    "update_zone needs points: [[x, y], ...] with >=3 pairs normalized to 0.0-1.0",
                ));
            };
            if pair.len() != 2 {
                return Err(err_resp(
                    StatusCode::BAD_REQUEST,
                    "update_zone needs points: [[x, y], ...] with >=3 pairs normalized to 0.0-1.0",
                ));
            }
            let (Some(x), Some(y)) = (pair[0].as_f64(), pair[1].as_f64()) else {
                return Err(err_resp(
                    StatusCode::BAD_REQUEST,
                    "update_zone needs points: [[x, y], ...] with >=3 pairs normalized to 0.0-1.0",
                ));
            };
            if !(0.0..=1.0).contains(&x) || !(0.0..=1.0).contains(&y) {
                return Err(err_resp(
                    StatusCode::BAD_REQUEST,
                    "update_zone needs points: [[x, y], ...] with >=3 pairs normalized to 0.0-1.0",
                ));
            }
            clean.push([x, y]);
        }

        let cmd = json!({ "action": "update_zone", "points": clean });
        state
            .inner
            .command_queue
            .write()
            .await
            .entry(node_id.clone())
            .or_default()
            .push(cmd);
        return Ok(Json(json!({
            "node_id": node_id,
            "action": action,
            "queued": true,
            "applied": false
        })));
    }

    if action == "reset" || action == "record" || action == "diagnostics" {
        state
            .inner
            .command_queue
            .write()
            .await
            .entry(node_id.clone())
            .or_default()
            .push(json!(action));
        return Ok(Json(json!({
            "node_id": node_id,
            "action": action,
            "queued": true,
            "applied": false
        })));
    }

    Err(err_resp(
        StatusCode::BAD_REQUEST,
        "unsupported action; use reset, record, diagnostics or update_zone",
    ))
}

fn sanitize_csv_name(nama: Option<&str>, fallback: &str) -> String {
    let clean = |s: &str| -> String {
        let mut out = String::new();
        let mut prev_us = true;
        for ch in s.trim().chars() {
            if ch.is_ascii_alphanumeric() {
                out.push(ch);
                prev_us = false;
            } else if !prev_us {
                out.push('_');
                prev_us = true;
            }
        }
        out.trim_matches('_').to_string()
    };
    if let Some(n) = nama {
        let c = clean(n);
        if !c.is_empty() {
            return c;
        }
    }
    let fb = clean(fallback);
    if fb.is_empty() {
        "node".to_string()
    } else {
        fb
    }
}

fn format_csv_date(iso_date: &str) -> String {
    if is_valid_date(iso_date) {
        let parts: Vec<&str> = iso_date.split('-').collect();
        if parts.len() == 3 {
            return format!("{}-{}-{}", parts[2], parts[1], parts[0]);
        }
    }
    iso_date.to_string()
}

fn format_csv_month(iso_month: &str) -> String {
    if is_valid_month(iso_month) {
        return format!("{}-{}", &iso_month[5..7], &iso_month[0..4]);
    }
    iso_month.to_string()
}

#[derive(Debug, Deserialize)]
struct MonthQuery {
    month: Option<String>,
}

fn resolve_month_param(q: MonthQuery) -> Result<String, ApiError> {
    let target = q.month.unwrap_or_else(current_month_wib);
    if !is_valid_month(&target) {
        return Err(err_resp(
            StatusCode::BAD_REQUEST,
            "invalid month format, expected YYYY-MM",
        ));
    }
    Ok(target)
}

async fn collect_month_docs(state: &AppState, month: &str) -> BTreeMap<String, DailyStatsDoc> {
    let mut docs = state.inner.stats_store.load_month_docs(month);
    let today = today_wib();
    if today.starts_with(month) {
        let live_map = state.inner.nodes_state.read().await.clone();
        if !live_map.is_empty() {
            let entry = docs.entry(today.clone()).or_insert_with(|| DailyStatsDoc {
                date: today,
                nodes: HashMap::new(),
            });
            for (nid, st) in live_map {
                let total = st.motor + st.mobil + st.bus + st.truk;
                entry.nodes.insert(
                    nid,
                    NodeStatsDoc {
                        total,
                        counts: ClassCounts {
                            motor: st.motor,
                            mobil: st.mobil,
                            bus: st.bus,
                            truk: st.truk,
                        },
                        by_direction: st.by_direction,
                        hourly_counts: st.hourly_counts,
                        slot_counts: st.slot_counts,
                        session_starts: st.session_starts,
                    },
                );
            }
        }
    }
    docs
}

fn ordered_node_directions(
    by_dir: &HashMap<String, ClassCounts>,
    zone_order: &[String],
) -> Vec<String> {
    let mut ordered: Vec<String> = zone_order
        .iter()
        .filter(|n| by_dir.contains_key(*n))
        .cloned()
        .collect();
    let mut extra: Vec<String> = by_dir
        .keys()
        .filter(|k| !zone_order.contains(*k))
        .cloned()
        .collect();
    extra.sort();
    ordered.extend(extra);
    ordered
}

async fn resolve_node_export_input(
    state: &AppState,
    node_id: &str,
    date: Option<String>,
) -> Result<NodeReportInput, ApiError> {
    if let Some(ref d) = date
        && !is_valid_date(d)
    {
        return Err(err_resp(
            StatusCode::BAD_REQUEST,
            "invalid date format, expected YYYY-MM-DD",
        ));
    }
    let today = today_wib();
    let target_date = date.unwrap_or_else(|| today.clone());
    let reg_map = registry_map(state);

    let (motor, mobil, bus, truk, by_direction, hourly_counts, slot_counts, session_starts): (
        u64,
        u64,
        u64,
        u64,
        HashMap<String, ClassCounts>,
        HashMap<String, BucketCounts>,
        HashMap<String, BucketCounts>,
        Vec<String>,
    ) = if target_date == today {
        let st_opt = state.inner.nodes_state.read().await.get(node_id).cloned();
        if let Some(st) = st_opt {
            (
                st.motor,
                st.mobil,
                st.bus,
                st.truk,
                st.by_direction,
                st.hourly_counts,
                st.slot_counts,
                st.session_starts,
            )
        } else if let Some(doc) = state.inner.stats_store.load_date(&target_date)
            && let Some(nd) = doc.nodes.get(node_id)
        {
            (
                nd.counts.motor,
                nd.counts.mobil,
                nd.counts.bus,
                nd.counts.truk,
                nd.by_direction.clone(),
                nd.hourly_counts.clone(),
                nd.slot_counts.clone(),
                nd.session_starts.clone(),
            )
        } else if reg_map.contains_key(node_id) {
            (0, 0, 0, 0, HashMap::new(), HashMap::new(), HashMap::new(), Vec::new())
        } else {
            return Err(err_resp(StatusCode::NOT_FOUND, "Node not found"));
        }
    } else if let Some(doc) = state.inner.stats_store.load_date(&target_date)
        && let Some(nd) = doc.nodes.get(node_id)
    {
        (
            nd.counts.motor,
            nd.counts.mobil,
            nd.counts.bus,
            nd.counts.truk,
            nd.by_direction.clone(),
            nd.hourly_counts.clone(),
            nd.slot_counts.clone(),
            nd.session_starts.clone(),
        )
    } else if reg_map.contains_key(node_id) {
        (0, 0, 0, 0, HashMap::new(), HashMap::new(), HashMap::new(), Vec::new())
    } else {
        return Err(err_resp(StatusCode::NOT_FOUND, "Node not found"));
    };

    let reg_node = reg_map.get(node_id);
    let node_name = reg_node
        .and_then(|n| n.nama.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(node_id)
        .to_string();

    let mut zone_order: Vec<String> = Vec::new();
    if let Some(rn) = reg_node
        && let Some(raw_z) = &rn.zones
        && let Ok(nz) = normalize_zones(Some(raw_z), true, false)
    {
        for z in nz {
            let name = z.name.trim().to_string();
            if !name.is_empty() && !zone_order.contains(&name) {
                zone_order.push(name);
            }
        }
    }

    Ok(NodeReportInput {
        node_id: node_id.to_string(),
        node_name,
        target_date,
        motor,
        mobil,
        bus,
        truk,
        by_direction,
        hourly_counts,
        slot_counts,
        session_starts,
        zone_order,
    })
}

async fn export_node_xlsx(
    State(state): State<AppState>,
    Path(node_id): Path<String>,
    Query(q): Query<DateQuery>,
) -> Result<Response, ApiError> {
    let report_input = resolve_node_export_input(&state, &node_id, q.date).await?;
    let safe_name = sanitize_csv_name(Some(report_input.node_name.as_str()), &report_input.node_id);
    let date_ddmmyyyy = format_csv_date(&report_input.target_date);
    let filename = format!("laporan_counting_{safe_name}_{date_ddmmyyyy}.xlsx");

    let xlsx_bytes = tokio::task::spawn_blocking(move || build_node_daily_xlsx(&report_input))
        .await
        .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, format!("xlsx task failed: {e}")))?
        .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, format!("xlsx build failed: {e}")))?;

    let mut resp = Response::new(Body::from(xlsx_bytes));
    *resp.status_mut() = StatusCode::OK;
    resp.headers_mut().insert(
        CONTENT_TYPE,
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
            .parse()
            .expect("valid header"),
    );
    resp.headers_mut().insert(
        CONTENT_DISPOSITION,
        format!("attachment; filename=\"{filename}\"")
            .parse()
            .expect("valid header"),
    );
    Ok(resp)
}

async fn export_node_csv(
    State(state): State<AppState>,
    Path(node_id): Path<String>,
    Query(q): Query<DateQuery>,
) -> Result<Response, ApiError> {
    let report_input = resolve_node_export_input(&state, &node_id, q.date).await?;
    let NodeReportInput {
        node_id,
        node_name,
        target_date,
        motor,
        mobil,
        bus,
        truk,
        slot_counts: slots,
        session_starts: starts,
        zone_order,
        ..
    } = report_input;

    let mut wtr = csv::WriterBuilder::new()
        .terminator(csv::Terminator::Any(b'\n'))
        .from_writer(Vec::new());
    wtr.write_record(["Interval Waktu", "Arah", "Motor", "Mobil", "Bus", "Truk", "Total"])
        .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let mut slot_m = 0u64;
    let mut slot_b = 0u64;
    let mut slot_bus = 0u64;
    let mut slot_t = 0u64;
    let mut slot_tot = 0u64;

    for skey in all_slot_keys() {
        let interval_str = format_slot_interval(&skey, &starts);
        let bucket = slots.get(&skey).cloned().unwrap_or_default();
        let bm = bucket.motor;
        let bb = bucket.mobil;
        let bbus = bucket.bus;
        let bt = bucket.truk;
        let btot = bucket.total.max(bm + bb + bbus + bt);

        if !bucket.by_direction.is_empty() {
            let mut ordered_dirs: Vec<String> = zone_order
                .iter()
                .filter(|n| bucket.by_direction.contains_key(*n))
                .cloned()
                .collect();
            let mut extra: Vec<String> = bucket
                .by_direction
                .keys()
                .filter(|k| !zone_order.contains(*k))
                .cloned()
                .collect();
            extra.sort();
            ordered_dirs.extend(extra);

            let mut dir_m = 0u64;
            let mut dir_b = 0u64;
            let mut dir_bus = 0u64;
            let mut dir_t = 0u64;
            for dname in ordered_dirs {
                let db = &bucket.by_direction[&dname];
                let dtot = db.total();
                dir_m += db.motor;
                dir_b += db.mobil;
                dir_bus += db.bus;
                dir_t += db.truk;
                wtr.write_record([
                    &interval_str,
                    &dname,
                    &db.motor.to_string(),
                    &db.mobil.to_string(),
                    &db.bus.to_string(),
                    &db.truk.to_string(),
                    &dtot.to_string(),
                ])
                .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
            }
            let sm = bm.max(dir_m);
            let sb = bb.max(dir_b);
            let sbus = bbus.max(dir_bus);
            let st = bt.max(dir_t);
            slot_m += sm;
            slot_b += sb;
            slot_bus += sbus;
            slot_t += st;
            slot_tot += btot.max(sm + sb + sbus + st);
        } else {
            slot_m += bm;
            slot_b += bb;
            slot_bus += bbus;
            slot_t += bt;
            slot_tot += btot;
            wtr.write_record([
                &interval_str,
                "Semua",
                &bm.to_string(),
                &bb.to_string(),
                &bbus.to_string(),
                &bt.to_string(),
                &btot.to_string(),
            ])
            .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        }
    }

    let tm = if slots.is_empty() { motor } else { slot_m.max(motor) };
    let tb = if slots.is_empty() { mobil } else { slot_b.max(mobil) };
    let tbus = if slots.is_empty() { bus } else { slot_bus.max(bus) };
    let tt = if slots.is_empty() { truk } else { slot_t.max(truk) };
    let grand = slot_tot.max(tm + tb + tbus + tt);

    wtr.write_record([
        "TOTAL",
        "Semua",
        &tm.to_string(),
        &tb.to_string(),
        &tbus.to_string(),
        &tt.to_string(),
        &grand.to_string(),
    ])
    .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let csv_bytes = wtr
        .into_inner()
        .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let mut out = Vec::with_capacity(3 + csv_bytes.len());
    out.extend_from_slice("\u{feff}".as_bytes());
    out.extend_from_slice(&csv_bytes);

    let safe_name = sanitize_csv_name(Some(node_name.as_str()), &node_id);
    let date_ddmmyyyy = format_csv_date(&target_date);
    let filename = format!("laporan_counting_{safe_name}_{date_ddmmyyyy}.csv");

    let mut resp = Response::new(Body::from(out));
    *resp.status_mut() = StatusCode::OK;
    resp.headers_mut().insert(
        CONTENT_TYPE,
        "text/csv; charset=utf-8".parse().expect("valid header"),
    );
    resp.headers_mut().insert(
        CONTENT_DISPOSITION,
        format!("attachment; filename=\"{filename}\"")
            .parse()
            .expect("valid header"),
    );
    Ok(resp)
}

async fn export_summary_csv(
    State(state): State<AppState>,
    Query(q): Query<DateQuery>,
) -> Result<Response, ApiError> {
    if let Some(ref d) = q.date
        && !is_valid_date(d)
    {
        return Err(err_resp(
            StatusCode::BAD_REQUEST,
            "invalid date format, expected YYYY-MM-DD",
        ));
    }
    let today = today_wib();
    let target_date = q.date.unwrap_or_else(|| today.clone());
    let ordered = ordered_registry(&state);

    let snap: HashMap<String, PublicNodeState> = if target_date == today {
        build_live_traffic_snapshot(&state).await.1
    } else {
        let reg = registry_map(&state);
        let doc = state.inner.stats_store.load_date(&target_date);
        let hist_nodes = doc.map(|d| d.nodes).unwrap_or_default();
        let mut s = HashMap::new();
        for (nid, nd) in &hist_nodes {
            s.insert(nid.clone(), build_historical_state(nid, reg.get(nid), nd));
        }
        let blank = Default::default();
        for (nid, rn) in &reg {
            s.entry(nid.clone()).or_insert_with(|| {
                build_historical_state(nid, Some(rn), hist_nodes.get(nid).unwrap_or(&blank))
            });
        }
        s
    };

    let mut ordered_ids: Vec<String> = ordered.iter().map(|n| n.id.clone()).collect();
    let mut extras: Vec<String> = snap
        .keys()
        .filter(|id| !ordered_ids.contains(id))
        .cloned()
        .collect();
    extras.sort();
    ordered_ids.extend(extras);

    let mut wtr = csv::WriterBuilder::new()
        .terminator(csv::Terminator::Any(b'\n'))
        .from_writer(Vec::new());
    wtr.write_record([
        "Simpang",
        "Status",
        "Motor",
        "Mobil",
        "Bus",
        "Truk",
        "Total",
        "SMP",
        "SMP/Jam",
        "Jam Puncak",
        "Slot Puncak",
        "PHF",
    ])
    .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let mut tot_m = 0u64;
    let mut tot_b = 0u64;
    let mut tot_bus = 0u64;
    let mut tot_t = 0u64;
    let mut tot_smp_h = 0.0f64;

    for nid in ordered_ids {
        let Some(ns) = snap.get(&nid) else {
            continue;
        };
        let ntot = ns.motor + ns.mobil + ns.bus + ns.truk;
        let smp = compute_smp(ns.motor, ns.mobil, ns.bus, ns.truk);
        let peak = compute_peak_metrics(&ns.slot_counts, &ns.hourly_counts);
        let phf_str = peak.phf.map(|v| format!("{v:.2}")).unwrap_or_else(|| "-".to_string());
        wtr.write_record([
            ns.nama.as_str(),
            ns.status.as_str(),
            &ns.motor.to_string(),
            &ns.mobil.to_string(),
            &ns.bus.to_string(),
            &ns.truk.to_string(),
            &ntot.to_string(),
            &format!("{smp:.1}"),
            &format!("{:.1}", ns.smp_per_hour),
            peak.peak_hour_label.as_deref().unwrap_or("-"),
            peak.peak_slot_label.as_deref().unwrap_or("-"),
            &phf_str,
        ])
        .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        tot_m += ns.motor;
        tot_b += ns.mobil;
        tot_bus += ns.bus;
        tot_t += ns.truk;
        tot_smp_h += ns.smp_per_hour;
    }

    let grand = tot_m + tot_b + tot_bus + tot_t;
    let grand_smp = compute_smp(tot_m, tot_b, tot_bus, tot_t);
    wtr.write_record([
        "TOTAL JARINGAN",
        "Semua",
        &tot_m.to_string(),
        &tot_b.to_string(),
        &tot_bus.to_string(),
        &tot_t.to_string(),
        &grand.to_string(),
        &format!("{grand_smp:.1}"),
        &format!("{tot_smp_h:.1}"),
        "-",
        "-",
        "-",
    ])
    .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let csv_bytes = wtr
        .into_inner()
        .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let mut out = Vec::with_capacity(3 + csv_bytes.len());
    out.extend_from_slice("\u{feff}".as_bytes());
    out.extend_from_slice(&csv_bytes);

    let date_ddmmyyyy = format_csv_date(&target_date);
    let filename = format!("rekap_semua_simpang_{date_ddmmyyyy}.csv");
    let mut resp = Response::new(Body::from(out));
    *resp.status_mut() = StatusCode::OK;
    resp.headers_mut().insert(
        CONTENT_TYPE,
        "text/csv; charset=utf-8".parse().expect("valid header"),
    );
    resp.headers_mut().insert(
        CONTENT_DISPOSITION,
        format!("attachment; filename=\"{filename}\"")
            .parse()
            .expect("valid header"),
    );
    Ok(resp)
}

fn csv_download_response(csv_bytes: Vec<u8>, filename: &str) -> Response {
    let mut out = Vec::with_capacity(3 + csv_bytes.len());
    out.extend_from_slice("\u{feff}".as_bytes());
    out.extend_from_slice(&csv_bytes);
    let mut resp = Response::new(Body::from(out));
    *resp.status_mut() = StatusCode::OK;
    resp.headers_mut().insert(
        CONTENT_TYPE,
        "text/csv; charset=utf-8".parse().expect("valid header"),
    );
    resp.headers_mut().insert(
        CONTENT_DISPOSITION,
        format!("attachment; filename=\"{filename}\"")
            .parse()
            .expect("valid header"),
    );
    resp
}

async fn export_monthly_node_csv(
    State(state): State<AppState>,
    Path(node_id): Path<String>,
    Query(q): Query<MonthQuery>,
) -> Result<Response, ApiError> {
    let target_month = resolve_month_param(q)?;
    let reg_map = registry_map(&state);
    let month_docs = collect_month_docs(&state, &target_month).await;
    let seen_in_docs = month_docs.values().any(|d| d.nodes.contains_key(&node_id));
    if !reg_map.contains_key(&node_id) && !seen_in_docs {
        return Err(err_resp(StatusCode::NOT_FOUND, "Node not found"));
    }

    let reg_node = reg_map.get(&node_id);
    let mut zone_order: Vec<String> = Vec::new();
    if let Some(rn) = reg_node
        && let Some(raw_z) = &rn.zones
        && let Ok(nz) = normalize_zones(Some(raw_z), true, false)
    {
        for z in nz {
            let name = z.name.trim().to_string();
            if !name.is_empty() && !zone_order.contains(&name) {
                zone_order.push(name);
            }
        }
    }

    let mut wtr = csv::WriterBuilder::new()
        .terminator(csv::Terminator::Any(b'\n'))
        .from_writer(Vec::new());
    wtr.write_record([
        "Tanggal",
        "Arah",
        "Motor",
        "Mobil",
        "Bus",
        "Truk",
        "Total",
        "SMP",
        "Jam Puncak",
        "PHF",
    ])
    .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let mut tot_m = 0u64;
    let mut tot_b = 0u64;
    let mut tot_bus = 0u64;
    let mut tot_t = 0u64;
    let mut active_days = 0u64;

    for date in all_month_dates(&target_month) {
        let date_label = format_csv_date(&date);
        let nd_opt = month_docs.get(&date).and_then(|d| d.nodes.get(&node_id));
        let Some(nd) = nd_opt else {
            wtr.write_record([
                &date_label,
                "Semua",
                "0",
                "0",
                "0",
                "0",
                "0",
                "0.0",
                "-",
                "-",
            ])
            .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
            continue;
        };

        let peak = compute_peak_metrics(&nd.slot_counts, &nd.hourly_counts);
        let peak_hr = peak.peak_hour_label.unwrap_or_else(|| "-".to_string());
        let phf_str = peak
            .phf
            .map(|v| format!("{v:.2}"))
            .unwrap_or_else(|| "-".to_string());

        if !nd.by_direction.is_empty() {
            let mut dir_m = 0u64;
            let mut dir_b = 0u64;
            let mut dir_bus = 0u64;
            let mut dir_t = 0u64;
            for dname in ordered_node_directions(&nd.by_direction, &zone_order) {
                let db = &nd.by_direction[&dname];
                let dtot = db.total();
                let dsmp = compute_smp(db.motor, db.mobil, db.bus, db.truk);
                dir_m += db.motor;
                dir_b += db.mobil;
                dir_bus += db.bus;
                dir_t += db.truk;
                wtr.write_record([
                    &date_label,
                    &dname,
                    &db.motor.to_string(),
                    &db.mobil.to_string(),
                    &db.bus.to_string(),
                    &db.truk.to_string(),
                    &dtot.to_string(),
                    &format!("{dsmp:.1}"),
                    &peak_hr,
                    &phf_str,
                ])
                .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
            }
            let dm = nd.counts.motor.max(dir_m);
            let db = nd.counts.mobil.max(dir_b);
            let dbus = nd.counts.bus.max(dir_bus);
            let dt = nd.counts.truk.max(dir_t);
            let day_tot = nd.total.max(dm + db + dbus + dt);
            if day_tot > 0 {
                active_days += 1;
            }
            tot_m += dm;
            tot_b += db;
            tot_bus += dbus;
            tot_t += dt;
        } else {
            let dm = nd.counts.motor;
            let db = nd.counts.mobil;
            let dbus = nd.counts.bus;
            let dt = nd.counts.truk;
            let day_tot = nd.total.max(dm + db + dbus + dt);
            let dsmp = compute_smp(dm, db, dbus, dt);
            wtr.write_record([
                &date_label,
                "Semua",
                &dm.to_string(),
                &db.to_string(),
                &dbus.to_string(),
                &dt.to_string(),
                &day_tot.to_string(),
                &format!("{dsmp:.1}"),
                &peak_hr,
                &phf_str,
            ])
            .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
            if day_tot > 0 {
                active_days += 1;
            }
            tot_m += dm;
            tot_b += db;
            tot_bus += dbus;
            tot_t += dt;
        }
    }

    let grand = tot_m + tot_b + tot_bus + tot_t;
    let grand_smp = compute_smp(tot_m, tot_b, tot_bus, tot_t);
    wtr.write_record([
        "TOTAL BULAN",
        "Semua",
        &tot_m.to_string(),
        &tot_b.to_string(),
        &tot_bus.to_string(),
        &tot_t.to_string(),
        &grand.to_string(),
        &format!("{grand_smp:.1}"),
        "-",
        "-",
    ])
    .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let denom = if active_days > 0 { active_days as f64 } else { 1.0 };
    let avg_row = if active_days > 0 {
        [
            "RATA-RATA / HARI AKTIF".to_string(),
            format!("{active_days} hari"),
            format!("{:.1}", tot_m as f64 / denom),
            format!("{:.1}", tot_b as f64 / denom),
            format!("{:.1}", tot_bus as f64 / denom),
            format!("{:.1}", tot_t as f64 / denom),
            format!("{:.1}", grand as f64 / denom),
            format!("{:.1}", grand_smp / denom),
            "-".to_string(),
            "-".to_string(),
        ]
    } else {
        [
            "RATA-RATA / HARI AKTIF".to_string(),
            "0 hari".to_string(),
            "0.0".to_string(),
            "0.0".to_string(),
            "0.0".to_string(),
            "0.0".to_string(),
            "0.0".to_string(),
            "0.0".to_string(),
            "-".to_string(),
            "-".to_string(),
        ]
    };
    wtr.write_record(avg_row)
        .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let csv_bytes = wtr
        .into_inner()
        .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let safe_name = sanitize_csv_name(reg_node.and_then(|n| n.nama.as_deref()), &node_id);
    let filename = format!("laporan_bulanan_{safe_name}_{}.csv", format_csv_month(&target_month));
    Ok(csv_download_response(csv_bytes, &filename))
}

async fn export_monthly_summary_csv(
    State(state): State<AppState>,
    Query(q): Query<MonthQuery>,
) -> Result<Response, ApiError> {
    let target_month = resolve_month_param(q)?;
    let ordered = ordered_registry(&state);
    let reg_map: HashMap<String, RawNode> = ordered
        .iter()
        .cloned()
        .map(|n| (n.id.clone(), n))
        .collect();
    let month_docs = collect_month_docs(&state, &target_month).await;

    let mut ordered_ids: Vec<String> = ordered.iter().map(|n| n.id.clone()).collect();
    let mut extras: Vec<String> = month_docs
        .values()
        .flat_map(|d| d.nodes.keys())
        .filter(|id| !ordered_ids.contains(id))
        .cloned()
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    extras.sort();
    ordered_ids.extend(extras);

    let month_dates = all_month_dates(&target_month);

    let mut wtr = csv::WriterBuilder::new()
        .terminator(csv::Terminator::Any(b'\n'))
        .from_writer(Vec::new());
    wtr.write_record([
        "Simpang",
        "Hari Aktif",
        "Motor",
        "Mobil",
        "Bus",
        "Truk",
        "Total",
        "SMP",
        "Rata-rata/Hari",
        "Tanggal Puncak",
        "Volume Puncak",
    ])
    .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let mut net_m = 0u64;
    let mut net_b = 0u64;
    let mut net_bus = 0u64;
    let mut net_t = 0u64;
    let mut net_active_days = 0u64;
    for d in &month_dates {
        if let Some(doc) = month_docs.get(d)
            && doc.nodes.values().any(|n| n.total.max(n.counts.total()) > 0)
        {
            net_active_days += 1;
        }
    }

    for nid in ordered_ids {
        let nama = reg_map
            .get(&nid)
            .and_then(|n| n.nama.clone())
            .unwrap_or_else(|| nid.clone());
        let mut active_days = 0u64;
        let mut m = 0u64;
        let mut b = 0u64;
        let mut bus = 0u64;
        let mut t = 0u64;
        let mut peak_day: Option<(String, u64)> = None;

        for d in &month_dates {
            let Some(nd) = month_docs.get(d).and_then(|doc| doc.nodes.get(&nid)) else {
                continue;
            };
            let dm = nd.counts.motor;
            let db = nd.counts.mobil;
            let dbus = nd.counts.bus;
            let dt = nd.counts.truk;
            let dtot = nd.total.max(dm + db + dbus + dt);
            if dtot > 0 {
                active_days += 1;
                if peak_day.as_ref().is_none_or(|(_, pv)| dtot > *pv) {
                    peak_day = Some((format_csv_date(d), dtot));
                }
            }
            m += dm;
            b += db;
            bus += dbus;
            t += dt;
        }

        let ntot = m + b + bus + t;
        let smp = compute_smp(m, b, bus, t);
        let avg_day = if active_days > 0 {
            ntot as f64 / active_days as f64
        } else {
            0.0
        };
        let (peak_date_str, peak_vol_str) = match peak_day {
            Some((pd, pv)) => (pd, pv.to_string()),
            None => ("-".to_string(), "0".to_string()),
        };

        wtr.write_record([
            nama.as_str(),
            &active_days.to_string(),
            &m.to_string(),
            &b.to_string(),
            &bus.to_string(),
            &t.to_string(),
            &ntot.to_string(),
            &format!("{smp:.1}"),
            &format!("{avg_day:.1}"),
            &peak_date_str,
            &peak_vol_str,
        ])
        .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

        net_m += m;
        net_b += b;
        net_bus += bus;
        net_t += t;
    }

    let grand = net_m + net_b + net_bus + net_t;
    let grand_smp = compute_smp(net_m, net_b, net_bus, net_t);
    let net_avg = if net_active_days > 0 {
        grand as f64 / net_active_days as f64
    } else {
        0.0
    };
    wtr.write_record([
        "TOTAL JARINGAN",
        &net_active_days.to_string(),
        &net_m.to_string(),
        &net_b.to_string(),
        &net_bus.to_string(),
        &net_t.to_string(),
        &grand.to_string(),
        &format!("{grand_smp:.1}"),
        &format!("{net_avg:.1}"),
        "-",
        "-",
    ])
    .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let csv_bytes = wtr
        .into_inner()
        .map_err(|e| err_resp(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let filename = format!("rekap_bulanan_semua_simpang_{}.csv", format_csv_month(&target_month));
    Ok(csv_download_response(csv_bytes, &filename))
}

async fn snapshot_node(
    State(state): State<AppState>,
    Path(node_id): Path<String>,
) -> Result<Response, ApiError> {
    let reg = registry_map(&state);
    let has_state = state.inner.nodes_state.read().await.contains_key(&node_id);
    if !reg.contains_key(&node_id) && !has_state {
        return Err(err_resp(StatusCode::NOT_FOUND, format!("unknown node {node_id}")));
    }
    if reg.get(&node_id).is_some_and(|n| !n.enabled) {
        return Err(err_resp(
            StatusCode::SERVICE_UNAVAILABLE,
            "node is inactive",
        ));
    }
    let frame_opt = state.inner.latest_frames.read().await.get(&node_id).cloned();
    let Some((_, jpg)) = frame_opt else {
        state.touch_preview(&node_id, PREVIEW_TTL_SEC).await;
        return Err(err_resp(
            StatusCode::SERVICE_UNAVAILABLE,
            "snapshot frame not ready yet; retry in a moment",
        ));
    };
    let safe = sanitize_csv_name(reg.get(&node_id).and_then(|n| n.nama.as_deref()), &node_id);
    let ts = now_wib().format("%Y%m%d_%H%M%S");
    let filename = format!("snapshot_{safe}_{ts}.jpg");
    let mut resp = Response::new(Body::from(jpg));
    *resp.status_mut() = StatusCode::OK;
    resp.headers_mut().insert(
        CONTENT_TYPE,
        "image/jpeg".parse().expect("valid header"),
    );
    resp.headers_mut().insert(
        CONTENT_DISPOSITION,
        format!("attachment; filename=\"{filename}\"")
            .parse()
            .expect("valid header"),
    );
    Ok(resp)
}

async fn video_feed(
    State(state): State<AppState>,
    Path(node_id): Path<String>,
) -> Result<impl IntoResponse, ApiError> {
    let reg = registry_map(&state);
    let has_state = state.inner.nodes_state.read().await.contains_key(&node_id);
    if !reg.contains_key(&node_id) && !has_state {
        return Err(err_resp(StatusCode::NOT_FOUND, format!("unknown node {node_id}")));
    }
    if reg.get(&node_id).is_some_and(|n| !n.enabled) {
        return Err(err_resp(
            StatusCode::SERVICE_UNAVAILABLE,
            "node is inactive",
        ));
    }

    let viewer_guard = state.add_viewer(&node_id);

    let (tx, rx) = mpsc::channel::<Result<Bytes, Infallible>>(4);
    let st = state.clone();
    let nid = node_id.clone();

    tokio::spawn(async move {
        let _viewer = viewer_guard;
        let mut last_seq: Option<u64> = None;
        let mut last_sent = Instant::now() - Duration::from_secs(10);
        loop {
            if tx.is_closed() {
                break;
            }
            let now = Instant::now();

            let frame = {
                let guard = st.inner.latest_frames.read().await;
                guard.get(&nid).cloned()
            };

            if let Some((seq, jpg)) = frame {
                let changed = last_seq != Some(seq);
                if changed || now.duration_since(last_sent) >= Duration::from_secs(1) {
                    let mut chunk = Vec::with_capacity(64 + jpg.len());
                    chunk.extend_from_slice(
                        b"--frame\r\nContent-Type: image/jpeg\r\n\r\n",
                    );
                    chunk.extend_from_slice(&jpg);
                    chunk.extend_from_slice(b"\r\n");
                    if tx.send(Ok(Bytes::from(chunk))).await.is_err() {
                        break;
                    }
                    last_seq = Some(seq);
                    last_sent = now;
                }
            }
            tokio::select! {
                _ = st.inner.frame_notify.notified() => {}
                _ = tokio::time::sleep(Duration::from_millis(250)) => {}
            }
        }
    });

    let stream = ReceiverStream::new(rx);
    let body = Body::from_stream(stream);
    let mut resp = Response::new(body);
    *resp.status_mut() = StatusCode::OK;
    resp.headers_mut().insert(
        HeaderName::from_static("content-type"),
        "multipart/x-mixed-replace; boundary=frame"
            .parse()
            .expect("valid header"),
    );
    Ok(resp)
}

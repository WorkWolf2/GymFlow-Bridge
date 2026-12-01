use crate::config::Config;
use crate::local::db::LocalDatabase;
use crate::nfc::door;
use crate::nfc::listener::ScanProcessor;
use crate::vps::client::VpsClient;
use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    response::IntoResponse,
    routing::{get, post},
    Json, Router,
};
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;

#[derive(Clone)]
pub struct AppState {
    pub config: Config,
    pub db: LocalDatabase,
    pub vps_client: Arc<VpsClient>,
    pub processor: Arc<ScanProcessor>,
}

#[derive(Debug, Deserialize)]
pub struct ScanRequest {
    #[serde(rename = "tagUid")]
    pub tag_uid: Option<String>,
    pub tag: Option<String>,
    pub uid: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct OpenDoorRequest {
    pub seconds: Option<u8>,
}

/// Verifica il token API opzionale. Ritorna Err con 401 se configurato ma assente/errato.
fn check_auth(state: &AppState, headers: &HeaderMap) -> Result<(), (StatusCode, axum::Json<serde_json::Value>)> {
    if let Some(expected) = &state.config.local.api_token {
        if expected.is_empty() {
            return Ok(());
        }
        let provided = headers
            .get("X-Bridge-Token")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        if provided != expected.as_str() {
            return Err((StatusCode::UNAUTHORIZED, Json(json!({"error": "Unauthorized"}))));
        }
    }
    Ok(())
}

pub fn create_router(state: AppState) -> Router {
    Router::new()
        .route("/health", get(health_handler))
        .route("/status", get(status_handler))
        .route("/scan", post(scan_handler))
        .route("/door/open", post(door_open_handler))
        .with_state(state)
}

async fn health_handler(State(state): State<AppState>) -> impl IntoResponse {
    let payload = json!({
        "status": "UP",
        "vpsConnected": state.vps_client.is_connected(),
        "eventServer": format!("0.0.0.0:{}", state.config.local.nfc_event_port),
        "doorReader": format!("{}:{}", state.config.door.host, state.config.door.port),
    });
    (StatusCode::OK, Json(payload))
}

async fn status_handler(State(state): State<AppState>) -> impl IntoResponse {
    let count = state.db.count_cards().unwrap_or(0);
    let pending_sync = state.db.count_unsynced_scans().unwrap_or(0);
    let payload = json!({
        "vpsConnected": state.vps_client.is_connected(),
        "localCardsCount": count,
        "pendingSync": pending_sync,
        "doorHost": state.config.door.host,
        "doorPort": state.config.door.port,
    });
    (StatusCode::OK, Json(payload))
}

async fn scan_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<ScanRequest>,
) -> impl IntoResponse {
    if let Err(e) = check_auth(&state, &headers) {
        return e.into_response();
    }
    let raw_tag = body.tag_uid.or(body.tag).or(body.uid).unwrap_or_default();
    let result = state.processor.process_scan(&raw_tag, "127.0.0.1").await;
    (StatusCode::OK, Json(result)).into_response()
}

async fn door_open_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Option<Json<OpenDoorRequest>>,
) -> impl IntoResponse {
    if let Err(e) = check_auth(&state, &headers) {
        return e.into_response();
    }
    let seconds = body
        .and_then(|b| b.seconds)
        .unwrap_or(state.config.door.default_open_seconds);

    let res = door::open_door(
        &state.config.door.host,
        state.config.door.port,
        seconds,
        state.config.door.connect_timeout_ms,
        state.config.door.read_timeout_ms,
    )
    .await;

    match res {
        Ok(_) => (StatusCode::OK, Json(json!({ "success": true, "seconds": seconds }))).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "success": false, "error": e.to_string() })),
        ).into_response(),
    }
}

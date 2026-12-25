use std::sync::Arc;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use tokio::sync::broadcast::error::RecvError;
use tower_http::cors::{Any, CorsLayer};
use tower_http::trace::TraceLayer;
use uuid::Uuid;
use vm_core::{
    ConsoleEvent, CreateVmRequest, HostResources, KvmStatus, UpdateVmRequest, VmManager, VmMetrics,
    VmSummary,
};

use crate::dto::{ApiError, ApiResponse, ConsoleQuery, HealthResponse, WsConsoleFrame};

/// Shared application state injected into Axum handlers.
#[derive(Clone)]
pub struct AppState {
    pub manager: Arc<VmManager>,
}

/// Builds the complete MirageVM REST + WebSocket [`Router`].
pub fn build_router(state: AppState) -> Router {
    let cors = CorsLayer::new()
        .allow_origin(Any)
        .allow_methods(Any)
        .allow_headers(Any);

    Router::new()
        .route("/api/v1/health", get(health))
        .route("/api/v1/system/kvm", get(check_kvm))
        .route("/api/v1/system/resources", get(host_resources))
        .route("/api/v1/vms", get(list_vms).post(create_vm))
        .route(
            "/api/v1/vms/{id}",
            get(get_vm).patch(update_vm).delete(delete_vm),
        )
        .route("/api/v1/vms/{id}/start", post(start_vm))
        .route("/api/v1/vms/{id}/stop", post(stop_vm))
        .route("/api/v1/vms/{id}/pause", post(pause_vm))
        .route("/api/v1/vms/{id}/resume", post(resume_vm))
        .route("/api/v1/vms/{id}/metrics", get(vm_metrics))
        .route(
            "/api/v1/vms/{id}/console",
            get(get_console).delete(clear_console),
        )
        .route("/api/v1/vms/{id}/console/ws", get(console_ws))
        .layer(cors)
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}

async fn health(State(state): State<AppState>) -> Json<ApiResponse<HealthResponse>> {
    let kvm = state.manager.check_kvm();
    Json(ApiResponse::success(HealthResponse {
        status: "ok",
        version: env!("CARGO_PKG_VERSION"),
        kvm_available: kvm.available,
    }))
}

async fn check_kvm(State(state): State<AppState>) -> Json<ApiResponse<KvmStatus>> {
    Json(ApiResponse::success(state.manager.check_kvm()))
}

async fn host_resources(State(state): State<AppState>) -> Json<ApiResponse<HostResources>> {
    Json(ApiResponse::success(state.manager.host_resources()))
}

async fn list_vms(State(state): State<AppState>) -> Json<ApiResponse<Vec<VmSummary>>> {
    Json(ApiResponse::success(state.manager.list_vms()))
}

async fn create_vm(
    State(state): State<AppState>,
    Json(req): Json<CreateVmRequest>,
) -> Result<(StatusCode, Json<ApiResponse<VmSummary>>), ApiError> {
    let created = state.manager.create_vm(req)?;
    Ok((StatusCode::CREATED, Json(ApiResponse::success(created))))
}

async fn get_vm(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> Result<Json<ApiResponse<VmSummary>>, ApiError> {
    let vm = state.manager.get_vm(id)?;
    Ok(Json(ApiResponse::success(vm)))
}

async fn update_vm(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Json(req): Json<UpdateVmRequest>,
) -> Result<Json<ApiResponse<VmSummary>>, ApiError> {
    let updated = state.manager.update_vm(id, req)?;
    Ok(Json(ApiResponse::success(updated)))
}

async fn delete_vm(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> Result<Json<ApiResponse<()>>, ApiError> {
    state.manager.delete_vm(id)?;
    Ok(Json(ApiResponse::success(())))
}

async fn start_vm(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> Result<Json<ApiResponse<VmSummary>>, ApiError> {
    let summary = state.manager.start_vm(id)?;
    Ok(Json(ApiResponse::success(summary)))
}

async fn stop_vm(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> Result<Json<ApiResponse<VmSummary>>, ApiError> {
    let summary = state.manager.stop_vm(id)?;
    Ok(Json(ApiResponse::success(summary)))
}

async fn pause_vm(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> Result<Json<ApiResponse<VmSummary>>, ApiError> {
    let summary = state.manager.pause_vm(id)?;
    Ok(Json(ApiResponse::success(summary)))
}

async fn resume_vm(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> Result<Json<ApiResponse<VmSummary>>, ApiError> {
    let summary = state.manager.resume_vm(id)?;
    Ok(Json(ApiResponse::success(summary)))
}

async fn vm_metrics(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> Result<Json<ApiResponse<VmMetrics>>, ApiError> {
    let metrics = state.manager.vm_metrics(id)?;
    Ok(Json(ApiResponse::success(metrics)))
}

async fn get_console(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Query(query): Query<ConsoleQuery>,
) -> Result<Json<ApiResponse<Vec<ConsoleEvent>>>, ApiError> {
    let events = state
        .manager
        .get_console_events(id, query.since_seq, query.limit)?;
    Ok(Json(ApiResponse::success(events)))
}

async fn clear_console(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> Result<Json<ApiResponse<()>>, ApiError> {
    state.manager.clear_console(id)?;
    Ok(Json(ApiResponse::success(())))
}

async fn console_ws(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    ws: WebSocketUpgrade,
) -> Result<impl IntoResponse, ApiError> {
    // Validate VM exists and grab initial history + live subscription before upgrading.
    let rx = state.manager.subscribe_console(id)?;
    let history = state.manager.get_console_events(id, None, Some(500))?;

    Ok(ws.on_upgrade(move |socket| handle_console_socket(socket, history, rx)))
}

async fn handle_console_socket(
    mut socket: WebSocket,
    history: Vec<ConsoleEvent>,
    mut rx: tokio::sync::broadcast::Receiver<ConsoleEvent>,
) {
    let init_frame = WsConsoleFrame::History { events: history };
    if let Ok(payload) = serde_json::to_string(&init_frame) {
        if socket.send(Message::Text(payload.into())).await.is_err() {
            return;
        }
    }

    loop {
        tokio::select! {
            recv = rx.recv() => {
                match recv {
                    Ok(event) => {
                        let frame = WsConsoleFrame::Event { event };
                        if let Ok(payload) = serde_json::to_string(&frame) {
                            if socket.send(Message::Text(payload.into())).await.is_err() {
                                break;
                            }
                        }
                    }
                    Err(RecvError::Lagged(skipped)) => {
                        let frame = WsConsoleFrame::Notice {
                            message: format!("Skipped {skipped} console events due to slow consumer"),
                        };
                        if let Ok(payload) = serde_json::to_string(&frame) {
                            let _ = socket.send(Message::Text(payload.into())).await;
                        }
                    }
                    Err(RecvError::Closed) => break,
                }
            }
            incoming = socket.recv() => {
                match incoming {
                    Some(Ok(Message::Close(_))) | None => break,
                    Some(Ok(Message::Ping(data))) => {
                        let _ = socket.send(Message::Pong(data)).await;
                    }
                    _ => {}
                }
            }
        }
    }
}

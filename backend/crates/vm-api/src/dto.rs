use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::{Deserialize, Serialize};
use vm_core::{ConsoleEvent, ErrorDetail, MirageError};

/// Standard JSON envelope for all MirageVM HTTP responses.
#[derive(Debug, Serialize)]
pub struct ApiResponse<T: Serialize> {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<T>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<ErrorDetail>,
}

impl<T: Serialize> ApiResponse<T> {
    pub fn success(data: T) -> Self {
        Self {
            ok: true,
            data: Some(data),
            error: None,
        }
    }

    pub fn failure(err: ErrorDetail) -> Self {
        Self {
            ok: false,
            data: None,
            error: Some(err),
        }
    }
}

/// Wrapper converting [`MirageError`] into an Axum HTTP JSON response with appropriate status code.
pub struct ApiError(pub MirageError);

impl From<MirageError> for ApiError {
    fn from(value: MirageError) -> Self {
        Self(value)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let status = match &self.0 {
            MirageError::VmNotFound(_) => StatusCode::NOT_FOUND,
            MirageError::VmNameConflict(_) | MirageError::InvalidState { .. } => {
                StatusCode::CONFLICT
            }
            MirageError::InvalidConfig(_) => StatusCode::BAD_REQUEST,
            MirageError::KvmUnavailable(_) => StatusCode::SERVICE_UNAVAILABLE,
            MirageError::Hypervisor(_)
            | MirageError::Storage(_)
            | MirageError::Io(_)
            | MirageError::Serialization(_) => StatusCode::INTERNAL_SERVER_ERROR,
        };
        let body = ApiResponse::<()>::failure(self.0.to_detail());
        (status, Json(body)).into_response()
    }
}

/// Response payload for `GET /api/v1/health`.
#[derive(Debug, Serialize)]
pub struct HealthResponse {
    pub status: &'static str,
    pub version: &'static str,
    pub kvm_available: bool,
}

/// Query parameters for `GET /api/v1/vms/{id}/console`.
#[derive(Debug, Default, Deserialize)]
pub struct ConsoleQuery {
    pub since_seq: Option<u64>,
    pub limit: Option<usize>,
}

/// Tagged WebSocket frame emitted on `WS /api/v1/vms/{id}/console/ws`.
#[derive(Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum WsConsoleFrame {
    /// Initial snapshot of buffered events sent immediately upon connecting.
    History { events: Vec<ConsoleEvent> },
    /// Live serial output or hypervisor log event.
    Event { event: ConsoleEvent },
    /// Non-fatal stream notice (e.g. lagged subscriber).
    Notice { message: String },
}

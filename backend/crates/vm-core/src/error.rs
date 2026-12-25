use serde::Serialize;
use thiserror::Error;
use uuid::Uuid;

/// Unified error type for all `vm-core` operations.
#[derive(Debug, Error)]
pub enum MirageError {
    #[error("VM not found: {0}")]
    VmNotFound(Uuid),

    #[error("VM with name '{0}' already exists")]
    VmNameConflict(String),

    #[error("Invalid VM configuration: {0}")]
    InvalidConfig(String),

    #[error("Invalid VM state transition for {vm_id}: cannot perform '{action}' while in state '{current_state}'")]
    InvalidState {
        vm_id: Uuid,
        action: &'static str,
        current_state: String,
    },

    #[error("KVM unavailable: {0}")]
    KvmUnavailable(String),

    #[error("KVM hypervisor error: {0}")]
    Hypervisor(String),

    #[error("Storage error: {0}")]
    Storage(String),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("Serialization error: {0}")]
    Serialization(#[from] serde_json::Error),
}

/// Machine-readable error payload returned to frontends (HTTP & Tauri IPC).
#[derive(Debug, Clone, Serialize)]
pub struct ErrorDetail {
    pub code: &'static str,
    pub message: String,
}

impl MirageError {
    /// Returns a stable machine-readable error code for frontend branching.
    pub fn code(&self) -> &'static str {
        match self {
            Self::VmNotFound(_) => "VM_NOT_FOUND",
            Self::VmNameConflict(_) => "VM_NAME_CONFLICT",
            Self::InvalidConfig(_) => "INVALID_CONFIG",
            Self::InvalidState { .. } => "INVALID_STATE",
            Self::KvmUnavailable(_) => "KVM_UNAVAILABLE",
            Self::Hypervisor(_) => "HYPERVISOR_ERROR",
            Self::Storage(_) => "STORAGE_ERROR",
            Self::Io(_) => "IO_ERROR",
            Self::Serialization(_) => "SERIALIZATION_ERROR",
        }
    }

    /// Converts this error into a serializable [`ErrorDetail`].
    pub fn to_detail(&self) -> ErrorDetail {
        ErrorDetail {
            code: self.code(),
            message: self.to_string(),
        }
    }
}

pub type Result<T> = std::result::Result<T, MirageError>;

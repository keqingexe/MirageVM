//! # `vm-api` — MirageVM HTTP/WebSocket API & Tauri v2 IPC Bridge
//!
//! Frontends (Tauri v2 + React/TypeScript) can integrate with MirageVM in either of two ways:
//! 1. **Direct Tauri IPC**: Call the functions in [`tauri_bridge`] inside `#[tauri::command]` handlers.
//! 2. **Local HTTP/WebSocket API**: Run the `mirage-server` binary (default `127.0.0.1:7878`) and
//!    consume the REST & WebSocket endpoints defined in [`routes::build_router`].

pub mod dto;
pub mod routes;
pub mod tauri_bridge;

pub use dto::{ApiError, ApiResponse, ConsoleQuery, HealthResponse, WsConsoleFrame};
pub use routes::{build_router, AppState};
pub use vm_core;

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use tracing::{info, warn};
use tracing_subscriber::EnvFilter;
use vm_api::{build_router, AppState};
use vm_core::VmManager;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let bind_addr: SocketAddr = std::env::var("MIRAGE_BIND_ADDR")
        .unwrap_or_else(|_| "127.0.0.1:7878".to_string())
        .parse()?;

    let data_dir: Option<PathBuf> = std::env::var("MIRAGE_DATA_DIR").ok().map(PathBuf::from);
    let manager = Arc::new(VmManager::new(data_dir)?);

    let kvm = manager.check_kvm();
    if kvm.available {
        info!(
            api_version = ?kvm.api_version,
            max_vcpus = ?kvm.max_vcpus,
            "KVM is available at {}",
            kvm.device_path
        );
    } else {
        warn!(
            error = ?kvm.error_message,
            hint = ?kvm.hint,
            "KVM is currently unavailable; VM start operations will fail until resolved"
        );
    }

    let app = build_router(AppState { manager });
    let listener = tokio::net::TcpListener::bind(bind_addr).await?;
    info!("MirageVM API server listening on http://{bind_addr}");

    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await?;

    Ok(())
}

async fn shutdown_signal() {
    let _ = tokio::signal::ctrl_c().await;
    info!("Shutdown signal received, stopping MirageVM API server...");
}

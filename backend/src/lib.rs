//! # `vm-core` — MirageVM KVM Hypervisor & VM Management Engine
//!
//! Direct-link Rust backend designed for the native Slint desktop UI (`crates/vm-ui`).
//!
//! Shared workspace contract types:
//! - [`VmManager`] — thread-safe coordinator (`Arc<VmManager>`)
//! - [`VmConfig`], [`CreateVmRequest`], [`UpdateVmRequest`], [`VmSummary`], [`VmState`]
//! - [`VmError`], [`ErrorDetail`], [`Result`]
//! - [`KvmStatus`], [`HostResources`], [`VmMetrics`]
//! - [`ConsoleChannel`], [`ConsoleEvent`], [`ConsoleStreamKind`], [`LogLevel`]

pub mod console;
pub mod display;
pub mod error;
pub mod hypervisor;
pub mod kvm_check;
pub mod manager;
pub mod models;
pub mod monitor;
pub mod storage;

pub use console::ConsoleChannel;
pub use display::{VirtualDisplay, DISPLAY_HEIGHT, DISPLAY_WIDTH};
pub use error::{ErrorDetail, Result, VmError};
pub use kvm_check::check_kvm_status;
pub use manager::VmManager;
pub use models::{
    ConsoleEvent, ConsoleStreamKind, CreateVmRequest, FramebufferSnapshot, HostResources, KeyEvent,
    KvmStatus, LogLevel, PointerEvent, UpdateVmRequest, VmConfig, VmMetrics, VmState, VmSummary,
};
pub use monitor::HostMonitor;
pub use storage::VmStore;

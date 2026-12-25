//! # `vm-core` — MirageVM KVM Hypervisor & VM Management Engine
//!
//! Provides:
//! - VM configuration CRUD & atomic JSON persistence ([`VmStore`], [`VmManager`])
//! - `/dev/kvm` hardware & permission checks ([`check_kvm_status`])
//! - KVM vCPU execution engine with 16-bit x86 real-mode test payload and COM1 (`0x3f8`) capture
//! - Host & per-VM resource monitoring ([`HostMonitor`], [`VmMetrics`])
//! - Per-VM serial console & system log ring buffer + live broadcast stream ([`ConsoleChannel`])

pub mod console;
pub mod error;
pub mod hypervisor;
pub mod kvm_check;
pub mod manager;
pub mod models;
pub mod monitor;
pub mod storage;

pub use console::ConsoleChannel;
pub use error::{ErrorDetail, MirageError, Result};
pub use kvm_check::check_kvm_status;
pub use manager::VmManager;
pub use models::{
    ConsoleEvent, ConsoleStreamKind, CreateVmRequest, HostResources, KvmStatus, LogLevel,
    UpdateVmRequest, VmConfig, VmMetrics, VmState, VmSummary,
};
pub use monitor::HostMonitor;
pub use storage::VmStore;

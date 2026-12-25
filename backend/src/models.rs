use std::path::PathBuf;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Runtime lifecycle state of a virtual machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum VmState {
    Running,
    Stopped,
    Paused,
    Error,
}

impl std::fmt::Display for VmState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Running => write!(f, "Running"),
            Self::Stopped => write!(f, "Stopped"),
            Self::Paused => write!(f, "Paused"),
            Self::Error => write!(f, "Error"),
        }
    }
}

/// Persistent configuration of a virtual machine.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VmConfig {
    pub id: Uuid,
    pub name: String,
    pub vcpu_count: u32,
    pub memory_mb: u64,
    pub disk_size_gb: u64,
    pub disk_path: PathBuf,
    pub iso_path: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Input parameters for creating a new virtual machine.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateVmRequest {
    pub name: String,
    pub vcpu_count: u32,
    pub memory_mb: u64,
    pub disk_size_gb: u64,
    #[serde(default)]
    pub iso_path: Option<String>,
}

/// Input parameters for updating an existing stopped virtual machine.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UpdateVmRequest {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub vcpu_count: Option<u32>,
    #[serde(default)]
    pub memory_mb: Option<u64>,
    #[serde(default)]
    pub disk_size_gb: Option<u64>,
    #[serde(default)]
    pub iso_path: Option<String>,
}

/// Combined VM configuration and live runtime state for UI lists and detail views.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VmSummary {
    pub config: VmConfig,
    pub state: VmState,
    pub last_error: Option<String>,
    pub started_at: Option<DateTime<Utc>>,
}

/// Hardware virtualization and `/dev/kvm` readiness report.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KvmStatus {
    pub available: bool,
    pub device_path: String,
    pub device_exists: bool,
    pub readable: bool,
    pub writable: bool,
    pub api_version: Option<i32>,
    pub recommended_vcpus: Option<usize>,
    pub max_vcpus: Option<usize>,
    pub cpu_virtualization_flag: Option<String>,
    pub error_message: Option<String>,
    pub hint: Option<String>,
}

/// Snapshot of the host system's available resources (CachyOS / PikaOS / Linux).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HostResources {
    pub os_name: String,
    pub os_version: String,
    pub kernel_version: String,
    pub cpu_brand: String,
    pub cpu_logical_cores: usize,
    pub cpu_usage_percent: f32,
    pub memory_total_mb: u64,
    pub memory_used_mb: u64,
    pub memory_available_mb: u64,
    pub disk_total_gb: u64,
    pub disk_available_gb: u64,
    pub timestamp: DateTime<Utc>,
}

/// Live resource usage snapshot for a single virtual machine.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VmMetrics {
    pub vm_id: Uuid,
    pub state: VmState,
    pub allocated_memory_mb: u64,
    pub estimated_memory_used_mb: u64,
    pub vcpu_count: u32,
    pub estimated_cpu_usage_percent: f32,
    pub uptime_seconds: u64,
    pub serial_bytes_emitted: u64,
    pub io_exits: u64,
    pub timestamp: DateTime<Utc>,
}

/// Distinguishes guest serial port (`0x3f8`) output from hypervisor system logs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConsoleStreamKind {
    Serial,
    SystemLog,
}

/// Severity level for hypervisor system logs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LogLevel {
    Debug,
    Info,
    Warn,
    Error,
}

/// Single event emitted by a VM's serial console or hypervisor logger.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConsoleEvent {
    pub seq: u64,
    pub vm_id: Uuid,
    pub kind: ConsoleStreamKind,
    pub level: Option<LogLevel>,
    pub data: String,
    pub timestamp: DateTime<Utc>,
}

/// RGBA8 framebuffer snapshot of a VM's virtual display, directly consumable by Slint's
/// `SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(&fb.rgba, fb.width, fb.height)`.
#[derive(Debug, Clone)]
pub struct FramebufferSnapshot {
    pub vm_id: Uuid,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    /// Monotonically increasing revision counter; unchanged revisions can be skipped by the UI.
    pub revision: u64,
}

/// Keyboard input event forwarded from the VM display window to the guest.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KeyEvent {
    pub text: String,
    pub pressed: bool,
}

/// Pointer (mouse) event forwarded from the VM display window to the guest.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct PointerEvent {
    pub x: u32,
    pub y: u32,
    /// Bitmask: bit 0 = left, bit 1 = right, bit 2 = middle.
    pub buttons: u8,
}

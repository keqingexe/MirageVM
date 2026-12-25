# MirageVM `vm-core` API Specification (v1 — Slint Native Backend)

This document is the canonical Rust contract between `backend/` (crate `vm-core`, KVM hypervisor backend) and `frontend/` (crate `vm-ui`, native Slint desktop UI).

`vm-ui` links directly against `vm-core` in the same Cargo workspace — **no HTTP server, no JSON IPC overhead, and no Tokio runtime required**.

---

## 1. Entry Point (`Arc<VmManager>`)

Create one shared `Arc<VmManager>` at startup in `frontend/src/main.rs` and clone the `Arc` into Slint callbacks, `slint::Timer` ticks, and background threads:

```rust
use std::sync::Arc;
use vm_core::VmManager;

let manager = Arc::new(VmManager::new(None)?);
// Default data dir: $XDG_DATA_HOME/miragevm (or ~/.local/share/miragevm)
// Stores `vms.json` + sparse disk images in `disks/<uuid>.raw`.
```

All methods on `VmManager` take `&self` and are thread-safe (`Send + Sync`).

---

## 2. Shared Contract Types (`vm_core::*`)

### `VmState`
```rust
pub enum VmState {
    Running,
    Stopped,
    Paused,
    Error,
}
```

### `VmConfig`
```rust
pub struct VmConfig {
    pub id: Uuid,
    pub name: String,
    pub vcpu_count: u32,          // 1..=128
    pub memory_mb: u64,           // >= 16
    pub disk_size_gb: u64,        // 1..=16384
    pub disk_path: PathBuf,       // <data_dir>/disks/<id>.raw
    pub iso_path: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}
```

### `CreateVmRequest` & `UpdateVmRequest`
```rust
pub struct CreateVmRequest {
    pub name: String,
    pub vcpu_count: u32,
    pub memory_mb: u64,
    pub disk_size_gb: u64,
    pub iso_path: Option<String>,
}

#[derive(Default)]
pub struct UpdateVmRequest {
    pub name: Option<String>,
    pub vcpu_count: Option<u32>,
    pub memory_mb: Option<u64>,
    pub disk_size_gb: Option<u64>,
    pub iso_path: Option<String>, // Some("") clears ISO path
}
```

### `VmSummary`
```rust
pub struct VmSummary {
    pub config: VmConfig,
    pub state: VmState,
    pub last_error: Option<String>,
    pub started_at: Option<DateTime<Utc>>,
}
```

### `KvmStatus`
```rust
pub struct KvmStatus {
    pub available: bool,
    pub device_path: String,                 // "/dev/kvm"
    pub device_exists: bool,
    pub readable: bool,
    pub writable: bool,
    pub api_version: Option<i32>,            // typically 12
    pub recommended_vcpus: Option<usize>,
    pub max_vcpus: Option<usize>,
    pub cpu_virtualization_flag: Option<String>, // "vmx" (Intel) or "svm" (AMD)
    pub error_message: Option<String>,
    pub hint: Option<String>,                // actionable fix for CachyOS/PikaOS
}
```

### `HostResources` & `VmMetrics`
```rust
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
```

### `ConsoleEvent`, `ConsoleStreamKind`, `LogLevel`
```rust
pub enum ConsoleStreamKind {
    Serial,    // Guest COM1 (0x3f8) output
    SystemLog, // Hypervisor lifecycle & error logs
}

pub enum LogLevel {
    Debug,
    Info,
    Warn,
    Error,
}

pub struct ConsoleEvent {
    pub seq: u64,              // monotonically increasing per VM
    pub vm_id: Uuid,
    pub kind: ConsoleStreamKind,
    pub level: Option<LogLevel>,
    pub data: String,
    pub timestamp: DateTime<Utc>,
}
```

### `FramebufferSnapshot`, `KeyEvent`, `PointerEvent` (VM Display Window)
```rust
pub const DISPLAY_WIDTH: u32 = 640;
pub const DISPLAY_HEIGHT: u32 = 400;

pub struct FramebufferSnapshot {
    pub vm_id: Uuid,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,   // tightly packed width * height * 4 RGBA8 bytes
    pub revision: u64,   // monotonically increasing; skip UI re-upload when unchanged
}

pub struct KeyEvent {
    pub text: String,
    pub pressed: bool,
}

pub struct PointerEvent {
    pub x: u32,
    pub y: u32,
    pub buttons: u8,     // bit 0 = left, bit 1 = right, bit 2 = middle
}
```

### `VmError` & `ErrorDetail`
```rust
pub enum VmError {
    VmNotFound(Uuid),
    VmNameConflict(String),
    InvalidConfig(String),
    InvalidState { vm_id: Uuid, action: &'static str, current_state: String },
    KvmUnavailable(String),
    Hypervisor(String),
    Storage(String),
    Io(std::io::Error),
    Serialization(serde_json::Error),
}
```
Call `err.code()` (`"VM_NOT_FOUND"`, `"KVM_UNAVAILABLE"`, `"INVALID_STATE"`, etc.) or `err.to_detail()` for UI error banners/dialogs.

---

## 3. `VmManager` Method Reference

| Method | Signature | Behavior |
| --- | --- | --- |
| `new` | `VmManager::new(data_dir: Option<PathBuf>) -> Result<Self>` | Opens/creates `vms.json` and `disks/` |
| `check_kvm` | `(&self) -> KvmStatus` | Checks `/dev/kvm` existence, r/w permissions, `vmx`/`svm`, KVM API version |
| `host_resources` | `(&self) -> HostResources` | Live host CPU, RAM, and disk availability |
| `list_vms` | `(&self) -> Vec<VmSummary>` | All configured VMs ordered by `created_at` |
| `get_vm` | `(&self, vm_id: Uuid) -> Result<VmSummary>` | Single VM config + live state |
| `create_vm` | `(&self, req: CreateVmRequest) -> Result<VmSummary>` | Validates config, creates sparse `.raw` disk, saves `vms.json` |
| `update_vm` | `(&self, vm_id: Uuid, req: UpdateVmRequest) -> Result<VmSummary>` | Updates a `Stopped` VM (`InvalidState` if running/paused) |
| `delete_vm` | `(&self, vm_id: Uuid) -> Result<()>` | Stops if active, removes from `vms.json`, deletes `.raw` disk |
| `start_vm` | `(&self, vm_id: Uuid) -> Result<VmSummary>` | Starts KVM vCPU (16-bit real-mode COM1 `0x3f8` test payload) or resumes if paused |
| `pause_vm` | `(&self, vm_id: Uuid) -> Result<VmSummary>` | Pauses a `Running` VM |
| `resume_vm` | `(&self, vm_id: Uuid) -> Result<VmSummary>` | Resumes a `Paused` VM |
| `stop_vm` | `(&self, vm_id: Uuid) -> Result<VmSummary>` | Stops a `Running`/`Paused` VM and releases KVM + guest RAM |
| `vm_metrics` | `(&self, vm_id: Uuid) -> Result<VmMetrics>` | Live VM CPU/RAM/uptime/serial/IO metrics |
| `vm_framebuffer` | `(&self, vm_id: Uuid) -> Result<Option<FramebufferSnapshot>>` | Latest RGBA8 display frame (`None` when Stopped) |
| `send_key_event` | `(&self, vm_id: Uuid, event: KeyEvent) -> Result<()>` | Forwards keyboard input from VM display window to guest |
| `send_pointer_event` | `(&self, vm_id: Uuid, event: PointerEvent) -> Result<()>` | Forwards mouse coordinates/buttons to guest |
| `get_console_events` | `(&self, vm_id: Uuid, since_seq: Option<u64>, limit: Option<usize>) -> Result<Vec<ConsoleEvent>>` | Polling getter over the 2048-event ring buffer |
| `subscribe_console` | `(&self, vm_id: Uuid) -> Result<std::sync::mpsc::Receiver<ConsoleEvent>>` | Live push stream for background threads |
| `clear_console` | `(&self, vm_id: Uuid) -> Result<()>` | Clears buffered console events for a VM |

---

## 4. Slint UI Integration Patterns

### Pattern A — Periodic Metrics & Host Resources (`slint::Timer`)
```rust
let ui_weak = ui.as_weak();
let mgr = Arc::clone(&manager);
let timer = slint::Timer::default();
timer.start(slint::TimerMode::Repeated, std::time::Duration::from_secs(1), move || {
    if let Some(ui) = ui_weak.upgrade() {
        let host = mgr.host_resources();
        ui.set_host_cpu_percent(host.cpu_usage_percent);
        ui.set_host_ram_free_mb(host.memory_available_mb as i32);
    }
});
```

### Pattern B — Live Serial Console (`0x3f8`) Stream (`mpsc` + `invoke_from_event_loop`)
```rust
let rx = manager.subscribe_console(vm_id)?;
let ui_weak = ui.as_weak();
std::thread::spawn(move || {
    while let Ok(event) = rx.recv() {
        let _ = ui_weak.upgrade_in_event_loop(move |ui| {
            // Append `event.data` to Slint console text / VecModel
            let mut log = ui.get_console_text().to_string();
            log.push_str(&event.data);
            ui.set_console_text(log.into());
        });
    }
});
```

### Pattern D — Live VM Display Window (`slint::Image::from_rgba8`)
```rust
if let Ok(Some(fb)) = manager.vm_framebuffer(vm_id) {
    if fb.revision != last_revision {
        last_revision = fb.revision;
        let buf = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(
            &fb.rgba,
            fb.width,
            fb.height,
        );
        display_window.set_frame(slint::Image::from_rgba8(buf));
    }
}
```

### Pattern C — Non-blocking Start/Stop Callbacks
```rust
let mgr = Arc::clone(&manager);
let ui_weak = ui.as_weak();
ui.on_start_vm(move |vm_id_str| {
    let Ok(vm_id) = uuid::Uuid::parse_str(vm_id_str.as_str()) else { return; };
    match mgr.start_vm(vm_id) {
        Ok(summary) => { /* refresh Slint VM list model */ }
        Err(err) => {
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_error_banner(err.to_string().into());
            }
        }
    }
});
```

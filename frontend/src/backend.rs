//! The one place where the UI meets `vm-core`.
//!
//! This file translates between the Slint display types in `ui/types.slint` and `vm-core`
//! (`backend/`):
//!
//! * [`Backend::open`] initializes `vm_core::VmManager` and exposes a non-blocking [`Handler`].
//! * [`Backend::attach`] loads the initial persisted VM list and polls live usage & serial
//!   console output into the window through [`crate::show_vms`].
//! * Every mutating request runs on a worker thread so disk creation or vCPU teardown never
//!   stalls the Slint event loop.

use std::sync::Arc;
use std::time::Duration;

use slint::{ComponentHandle, ModelRc, SharedString, Timer, TimerMode, VecModel};
use uuid::Uuid;
use vm_core::{ConsoleStreamKind, CreateVmRequest, LogLevel, VmManager, VmState, VmSummary};

use crate::{AppWindow, Feed, VmStatus, VmView, new_vm::NewVm, show_vms};

/// Something the user asked for. The strings are [`crate::VmView::id`]s.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request {
    /// Also resumes a paused VM.
    Start(String),
    Pause(String),
    Stop(String),
    Delete(String),
    Create(NewVm),
}

/// Receives requests on the UI thread, so it must not block.
pub type Handler = Box<dyn Fn(&AppWindow, Request)>;

/// Live connection to `vm-core`.
#[derive(Clone)]
pub struct Backend {
    manager: Arc<VmManager>,
}

impl Backend {
    /// Opens the local `vm-core` manager (defaulting to `$XDG_DATA_HOME/miragevm`).
    pub fn open() -> Option<Self> {
        match VmManager::new(None) {
            Ok(manager) => Some(Self {
                manager: Arc::new(manager),
            }),
            Err(err) => {
                eprintln!("miragevm: failed to open vm-core backend: {err}");
                None
            }
        }
    }

    /// Returns a non-blocking UI request handler backed by `vm-core`.
    pub fn handler(&self) -> Handler {
        let manager = Arc::clone(&self.manager);
        Box::new(move |ui: &AppWindow, request: Request| {
            let manager = Arc::clone(&manager);
            let ui_weak = ui.as_weak();

            std::thread::spawn(move || {
                let result: vm_core::Result<()> = match request {
                    Request::Create(new) => manager
                        .create_vm(CreateVmRequest {
                            name: new.name,
                            vcpu_count: new.cpu_cores,
                            memory_mb: u64::from(new.memory_mib),
                            disk_size_gb: u64::from(new.disk_gib),
                            iso_path: new.iso_path.map(|p| p.to_string_lossy().into_owned()),
                        })
                        .map(|_| ()),
                    Request::Start(id) => parse_id(&id).and_then(|u| manager.start_vm(u)).map(|_| ()),
                    Request::Pause(id) => parse_id(&id).and_then(|u| manager.pause_vm(u)).map(|_| ()),
                    Request::Stop(id) => parse_id(&id).and_then(|u| manager.stop_vm(u)).map(|_| ()),
                    Request::Delete(id) => parse_id(&id).and_then(|u| manager.delete_vm(u)),
                };

                if let Err(err) = result {
                    eprintln!("miragevm: backend request failed: {err}");
                }

                let _ = ui_weak.upgrade_in_event_loop(move |ui| {
                    show_vms(&ui, snapshot_vms(&manager));
                });
            });
        })
    }

    /// Populates the initial VM list and starts a periodic timer that refreshes live
    /// resource usage and COM1 (`0x3f8`) serial console output.
    ///
    /// Keep the returned [`Timer`] alive for the lifetime of the window.
    pub fn attach(&self, ui: &AppWindow) -> Timer {
        show_vms(ui, snapshot_vms(&self.manager));

        let timer = Timer::default();
        let manager = Arc::clone(&self.manager);
        let ui_weak = ui.as_weak();
        timer.start(TimerMode::Repeated, Duration::from_millis(500), move || {
            if let Some(ui) = ui_weak.upgrade() {
                show_vms(&ui, snapshot_vms(&manager));
            }
        });
        timer
    }
}

/// Connects to the backend, or returns `None` if initialization fails.
pub fn connect() -> Option<Handler> {
    Backend::open().map(|b| b.handler())
}

fn parse_id(id: &str) -> vm_core::Result<Uuid> {
    Uuid::parse_str(id)
        .map_err(|e| vm_core::VmError::InvalidConfig(format!("invalid VM id '{id}': {e}")))
}

fn snapshot_vms(manager: &VmManager) -> Vec<VmView> {
    manager
        .list_vms()
        .into_iter()
        .map(|summary| to_vm_view(manager, summary))
        .collect()
}

fn to_vm_view(manager: &VmManager, summary: VmSummary) -> VmView {
    let vm_id = summary.config.id;
    let status = match summary.state {
        VmState::Running => VmStatus::Running,
        VmState::Paused => VmStatus::Paused,
        VmState::Stopped | VmState::Error => VmStatus::Stopped,
    };

    let (usage, cpu_percent, memory_used_mib) = match manager.vm_metrics(vm_id) {
        Ok(metrics) if matches!(summary.state, VmState::Running | VmState::Paused) => {
            let normalized_cpu =
                (metrics.estimated_cpu_usage_percent / (metrics.vcpu_count.max(1) as f32))
                    .clamp(0.0, 100.0);
            (
                Feed::Live,
                normalized_cpu,
                metrics.estimated_memory_used_mb as i32,
            )
        }
        _ => (Feed::Waiting, 0.0, 0),
    };

    let lines = collect_console_lines(manager, vm_id);
    let console = if lines.is_empty() {
        Feed::Waiting
    } else {
        Feed::Live
    };

    VmView {
        id: vm_id.to_string().into(),
        name: summary.config.name.into(),
        status,
        cpu_cores: summary.config.vcpu_count as i32,
        memory_mib: summary.config.memory_mb as i32,
        disk_gib: summary.config.disk_size_gb as i32,
        iso_path: summary.config.iso_path.unwrap_or_default().into(),
        usage,
        cpu_percent,
        memory_used_mib,
        console,
        console_lines: ModelRc::new(VecModel::from(lines)),
    }
}

fn collect_console_lines(manager: &VmManager, vm_id: Uuid) -> Vec<SharedString> {
    let Ok(events) = manager.get_console_events(vm_id, None, Some(500)) else {
        return Vec::new();
    };

    let mut out = Vec::new();
    for ev in events {
        match ev.kind {
            ConsoleStreamKind::Serial => {
                for line in ev.data.lines() {
                    let clean = line.trim_end_matches('\r');
                    if !clean.is_empty() {
                        out.push(SharedString::from(clean));
                    }
                }
            }
            ConsoleStreamKind::SystemLog => {
                let tag = match ev.level.unwrap_or(LogLevel::Info) {
                    LogLevel::Debug => "DEBUG",
                    LogLevel::Info => "INFO",
                    LogLevel::Warn => "WARN",
                    LogLevel::Error => "ERROR",
                };
                out.push(SharedString::from(format!("[{tag}] {}", ev.data)));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use vm_core::VmManager;

    #[test]
    fn vm_ui_links_against_vm_core() {
        let dir = std::env::temp_dir().join("miragevm-ui-smoke");
        let manager = VmManager::new(Some(dir.clone())).unwrap();
        let _ = manager.check_kvm();
        let _ = std::fs::remove_dir_all(&dir);
    }
}

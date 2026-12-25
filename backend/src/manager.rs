use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};

use chrono::Utc;
use uuid::Uuid;

use crate::console::ConsoleChannel;
use crate::error::{Result, VmError};
use crate::hypervisor::VmInstance;
use crate::kvm_check::check_kvm_status;
use crate::models::{
    ConsoleEvent, CreateVmRequest, FramebufferSnapshot, HostResources, KeyEvent, KvmStatus,
    LogLevel, PointerEvent, UpdateVmRequest, VmConfig, VmMetrics, VmState, VmSummary,
};
use crate::monitor::HostMonitor;
use crate::storage::VmStore;

/// Thread-safe backend facade for `crates/vm-ui` (Slint).
///
/// Wrap in `Arc<VmManager>` and share freely across Slint callbacks, `slint::Timer` ticks,
/// and background worker threads.
pub struct VmManager {
    store: VmStore,
    host_monitor: HostMonitor,
    configs: Mutex<HashMap<Uuid, VmConfig>>,
    instances: Mutex<HashMap<Uuid, VmInstance>>,
    consoles: Mutex<HashMap<Uuid, Arc<ConsoleChannel>>>,
}

impl VmManager {
    /// Initializes a [`VmManager`] using `data_dir` (or `$XDG_DATA_HOME/miragevm`).
    pub fn new(data_dir: Option<PathBuf>) -> Result<Self> {
        let store = VmStore::open(data_dir)?;
        let persisted = store.load_all()?;

        let mut configs = HashMap::with_capacity(persisted.len());
        let mut consoles = HashMap::with_capacity(persisted.len());
        for cfg in persisted {
            let id = cfg.id;
            configs.insert(id, cfg);
            consoles.insert(id, Arc::new(ConsoleChannel::new(id)));
        }

        Ok(Self {
            store,
            host_monitor: HostMonitor::new(),
            configs: Mutex::new(configs),
            instances: Mutex::new(HashMap::new()),
            consoles: Mutex::new(consoles),
        })
    }

    /// Checks `/dev/kvm` availability, permissions, CPU virt flag, and KVM API capabilities.
    pub fn check_kvm(&self) -> KvmStatus {
        check_kvm_status()
    }

    /// Returns a live snapshot of host CPU, memory, and disk availability.
    pub fn host_resources(&self) -> HostResources {
        self.host_monitor.snapshot(self.store.root_dir())
    }

    /// Creates a new virtual machine, provisions its sparse `.raw` disk, and persists it.
    pub fn create_vm(&self, req: CreateVmRequest) -> Result<VmSummary> {
        let name = req.name.trim().to_string();
        if name.is_empty() {
            return Err(VmError::InvalidConfig("VM name cannot be empty".into()));
        }
        if req.vcpu_count == 0 || req.vcpu_count > 128 {
            return Err(VmError::InvalidConfig(
                "vcpu_count must be between 1 and 128".into(),
            ));
        }
        if req.memory_mb < 16 {
            return Err(VmError::InvalidConfig(
                "memory_mb must be at least 16 MB".into(),
            ));
        }
        if req.disk_size_gb == 0 || req.disk_size_gb > 16_384 {
            return Err(VmError::InvalidConfig(
                "disk_size_gb must be between 1 and 16384 GB".into(),
            ));
        }

        let mut configs = self.configs.lock().expect("configs mutex poisoned");
        if configs
            .values()
            .any(|c| c.name.eq_ignore_ascii_case(&name))
        {
            return Err(VmError::VmNameConflict(name));
        }

        let id = Uuid::new_v4();
        let disk_path = self.store.disk_path_for(id);
        self.store.provision_disk(&disk_path, req.disk_size_gb)?;

        let now = Utc::now();
        let config = VmConfig {
            id,
            name,
            vcpu_count: req.vcpu_count,
            memory_mb: req.memory_mb,
            disk_size_gb: req.disk_size_gb,
            disk_path,
            iso_path: req.iso_path.filter(|p| !p.trim().is_empty()),
            created_at: now,
            updated_at: now,
        };

        configs.insert(id, config.clone());
        let all: Vec<VmConfig> = configs.values().cloned().collect();
        self.store.save_all(&all)?;
        drop(configs);

        let console = Arc::new(ConsoleChannel::new(id));
        console.emit_log(
            LogLevel::Info,
            format!(
                "Created VM '{}' ({} vCPU, {} MB RAM, {} GB disk).",
                config.name, config.vcpu_count, config.memory_mb, config.disk_size_gb
            ),
        );
        self.consoles
            .lock()
            .expect("consoles mutex poisoned")
            .insert(id, console);

        Ok(VmSummary {
            config,
            state: VmState::Stopped,
            last_error: None,
            started_at: None,
        })
    }

    /// Lists all configured VMs ordered by creation time ascending.
    pub fn list_vms(&self) -> Vec<VmSummary> {
        let configs = self.configs.lock().expect("configs mutex poisoned");
        let instances = self.instances.lock().expect("instances mutex poisoned");

        let mut list: Vec<VmSummary> = configs
            .values()
            .map(|cfg| self.build_summary(cfg, instances.get(&cfg.id)))
            .collect();
        list.sort_by(|a, b| a.config.created_at.cmp(&b.config.created_at));
        list
    }

    /// Fetches a single VM's configuration and live runtime state.
    pub fn get_vm(&self, vm_id: Uuid) -> Result<VmSummary> {
        let configs = self.configs.lock().expect("configs mutex poisoned");
        let cfg = configs.get(&vm_id).ok_or(VmError::VmNotFound(vm_id))?;
        let instances = self.instances.lock().expect("instances mutex poisoned");
        Ok(self.build_summary(cfg, instances.get(&vm_id)))
    }

    /// Updates configuration of a stopped VM.
    pub fn update_vm(&self, vm_id: Uuid, req: UpdateVmRequest) -> Result<VmSummary> {
        {
            let instances = self.instances.lock().expect("instances mutex poisoned");
            if let Some(inst) = instances.get(&vm_id) {
                let state = inst.state();
                if state == VmState::Running || state == VmState::Paused {
                    return Err(VmError::InvalidState {
                        vm_id,
                        action: "update",
                        current_state: state.to_string(),
                    });
                }
            }
        }

        let mut configs = self.configs.lock().expect("configs mutex poisoned");
        if let Some(ref new_name) = req.name {
            let trimmed = new_name.trim();
            if trimmed.is_empty() {
                return Err(VmError::InvalidConfig("VM name cannot be empty".into()));
            }
            if configs
                .values()
                .any(|c| c.id != vm_id && c.name.eq_ignore_ascii_case(trimmed))
            {
                return Err(VmError::VmNameConflict(trimmed.to_string()));
            }
        }

        let cfg = configs
            .get_mut(&vm_id)
            .ok_or(VmError::VmNotFound(vm_id))?;

        if let Some(new_name) = req.name {
            cfg.name = new_name.trim().to_string();
        }
        if let Some(vcpus) = req.vcpu_count {
            if vcpus == 0 || vcpus > 128 {
                return Err(VmError::InvalidConfig(
                    "vcpu_count must be between 1 and 128".into(),
                ));
            }
            cfg.vcpu_count = vcpus;
        }
        if let Some(mem) = req.memory_mb {
            if mem < 16 {
                return Err(VmError::InvalidConfig(
                    "memory_mb must be at least 16 MB".into(),
                ));
            }
            cfg.memory_mb = mem;
        }
        if let Some(disk_gb) = req.disk_size_gb {
            if disk_gb == 0 || disk_gb > 16_384 {
                return Err(VmError::InvalidConfig(
                    "disk_size_gb must be between 1 and 16384 GB".into(),
                ));
            }
            self.store.provision_disk(&cfg.disk_path, disk_gb)?;
            cfg.disk_size_gb = disk_gb;
        }
        if let Some(iso) = req.iso_path {
            cfg.iso_path = if iso.trim().is_empty() {
                None
            } else {
                Some(iso)
            };
        }

        cfg.updated_at = Utc::now();
        let updated = cfg.clone();

        let all: Vec<VmConfig> = configs.values().cloned().collect();
        self.store.save_all(&all)?;

        Ok(VmSummary {
            config: updated,
            state: VmState::Stopped,
            last_error: None,
            started_at: None,
        })
    }

    /// Stops (if active) and permanently deletes a VM along with its sparse disk image.
    pub fn delete_vm(&self, vm_id: Uuid) -> Result<()> {
        if let Some(mut inst) = self
            .instances
            .lock()
            .expect("instances mutex poisoned")
            .remove(&vm_id)
        {
            inst.stop();
        }

        let removed = {
            let mut configs = self.configs.lock().expect("configs mutex poisoned");
            let removed = configs
                .remove(&vm_id)
                .ok_or(VmError::VmNotFound(vm_id))?;
            let all: Vec<VmConfig> = configs.values().cloned().collect();
            self.store.save_all(&all)?;
            removed
        };

        self.consoles
            .lock()
            .expect("consoles mutex poisoned")
            .remove(&vm_id);
        self.store.remove_disk(&removed.disk_path)?;
        Ok(())
    }

    /// Starts a stopped VM (or resumes it if paused).
    pub fn start_vm(&self, vm_id: Uuid) -> Result<VmSummary> {
        let cfg = self.get_config_cloned(vm_id)?;
        let console = self.get_or_create_console(vm_id);

        let mut instances = self.instances.lock().expect("instances mutex poisoned");
        if let Some(existing) = instances.get(&vm_id) {
            match existing.state() {
                VmState::Running => {
                    return Err(VmError::InvalidState {
                        vm_id,
                        action: "start",
                        current_state: VmState::Running.to_string(),
                    });
                }
                VmState::Paused => {
                    existing.resume()?;
                    return Ok(self.build_summary(&cfg, Some(existing)));
                }
                VmState::Stopped | VmState::Error => {
                    instances.remove(&vm_id);
                }
            }
        }

        let kvm_status = check_kvm_status();
        if !kvm_status.available {
            let reason = kvm_status
                .error_message
                .unwrap_or_else(|| "/dev/kvm is not accessible".into());
            console.emit_log(LogLevel::Error, format!("Cannot start VM: {reason}"));
            return Err(VmError::KvmUnavailable(reason));
        }

        let instance = VmInstance::start(cfg.clone(), console)?;
        let summary = self.build_summary(&cfg, Some(&instance));
        instances.insert(vm_id, instance);
        Ok(summary)
    }

    /// Stops a running or paused VM.
    pub fn stop_vm(&self, vm_id: Uuid) -> Result<VmSummary> {
        let cfg = self.get_config_cloned(vm_id)?;
        let mut instances = self.instances.lock().expect("instances mutex poisoned");

        if let Some(mut instance) = instances.remove(&vm_id) {
            instance.stop();
        }
        Ok(VmSummary {
            config: cfg,
            state: VmState::Stopped,
            last_error: None,
            started_at: None,
        })
    }

    /// Pauses a running VM.
    pub fn pause_vm(&self, vm_id: Uuid) -> Result<VmSummary> {
        let cfg = self.get_config_cloned(vm_id)?;
        let instances = self.instances.lock().expect("instances mutex poisoned");
        let inst = instances
            .get(&vm_id)
            .ok_or_else(|| VmError::InvalidState {
                vm_id,
                action: "pause",
                current_state: VmState::Stopped.to_string(),
            })?;
        inst.pause()?;
        Ok(self.build_summary(&cfg, Some(inst)))
    }

    /// Resumes a paused VM.
    pub fn resume_vm(&self, vm_id: Uuid) -> Result<VmSummary> {
        let cfg = self.get_config_cloned(vm_id)?;
        let instances = self.instances.lock().expect("instances mutex poisoned");
        let inst = instances
            .get(&vm_id)
            .ok_or_else(|| VmError::InvalidState {
                vm_id,
                action: "resume",
                current_state: VmState::Stopped.to_string(),
            })?;
        inst.resume()?;
        Ok(self.build_summary(&cfg, Some(inst)))
    }

    /// Returns live CPU/RAM/IO metrics for a single VM.
    pub fn vm_metrics(&self, vm_id: Uuid) -> Result<VmMetrics> {
        let cfg = self.get_config_cloned(vm_id)?;
        let instances = self.instances.lock().expect("instances mutex poisoned");
        if let Some(inst) = instances.get(&vm_id) {
            Ok(inst.metrics())
        } else {
            Ok(VmMetrics {
                vm_id,
                state: VmState::Stopped,
                allocated_memory_mb: cfg.memory_mb,
                estimated_memory_used_mb: 0,
                vcpu_count: cfg.vcpu_count,
                estimated_cpu_usage_percent: 0.0,
                uptime_seconds: 0,
                serial_bytes_emitted: 0,
                io_exits: 0,
                timestamp: Utc::now(),
            })
        }
    }

    /// Returns the latest RGBA8 virtual display framebuffer if the VM is Running or Paused.
    /// Returns `Ok(None)` when the VM is Stopped.
    pub fn vm_framebuffer(&self, vm_id: Uuid) -> Result<Option<FramebufferSnapshot>> {
        let _ = self.get_config_cloned(vm_id)?;
        let instances = self.instances.lock().expect("instances mutex poisoned");
        Ok(instances.get(&vm_id).map(|inst| inst.framebuffer()))
    }

    /// Forwards a keyboard event from the VM display window to a running VM.
    pub fn send_key_event(&self, vm_id: Uuid, event: KeyEvent) -> Result<()> {
        let _ = self.get_config_cloned(vm_id)?;
        let instances = self.instances.lock().expect("instances mutex poisoned");
        let inst = instances
            .get(&vm_id)
            .ok_or_else(|| VmError::InvalidState {
                vm_id,
                action: "send_key_event",
                current_state: VmState::Stopped.to_string(),
            })?;
        inst.send_key(event);
        Ok(())
    }

    /// Forwards a pointer (mouse) event from the VM display window to a running VM.
    pub fn send_pointer_event(&self, vm_id: Uuid, event: PointerEvent) -> Result<()> {
        let _ = self.get_config_cloned(vm_id)?;
        let instances = self.instances.lock().expect("instances mutex poisoned");
        let inst = instances
            .get(&vm_id)
            .ok_or_else(|| VmError::InvalidState {
                vm_id,
                action: "send_pointer_event",
                current_state: VmState::Stopped.to_string(),
            })?;
        inst.send_pointer(event);
        Ok(())
    }

    /// Retrieves buffered serial (`0x3f8`) outputs and system logs for a VM.
    pub fn get_console_events(
        &self,
        vm_id: Uuid,
        since_seq: Option<u64>,
        limit: Option<usize>,
    ) -> Result<Vec<ConsoleEvent>> {
        let _ = self.get_config_cloned(vm_id)?;
        let channel = self.get_or_create_console(vm_id);
        Ok(channel.history(since_seq, limit))
    }

    /// Subscribes to live serial console and system log events over `std::sync::mpsc::Receiver`.
    /// Designed for driving Slint UI updates via `slint::invoke_from_event_loop`.
    pub fn subscribe_console(&self, vm_id: Uuid) -> Result<Receiver<ConsoleEvent>> {
        let _ = self.get_config_cloned(vm_id)?;
        let channel = self.get_or_create_console(vm_id);
        Ok(channel.subscribe())
    }

    /// Clears buffered console events for a VM.
    pub fn clear_console(&self, vm_id: Uuid) -> Result<()> {
        let _ = self.get_config_cloned(vm_id)?;
        let channel = self.get_or_create_console(vm_id);
        channel.clear();
        Ok(())
    }

    fn get_config_cloned(&self, vm_id: Uuid) -> Result<VmConfig> {
        self.configs
            .lock()
            .expect("configs mutex poisoned")
            .get(&vm_id)
            .cloned()
            .ok_or(VmError::VmNotFound(vm_id))
    }

    fn get_or_create_console(&self, vm_id: Uuid) -> Arc<ConsoleChannel> {
        let mut consoles = self.consoles.lock().expect("consoles mutex poisoned");
        Arc::clone(
            consoles
                .entry(vm_id)
                .or_insert_with(|| Arc::new(ConsoleChannel::new(vm_id))),
        )
    }

    fn build_summary(&self, cfg: &VmConfig, inst: Option<&VmInstance>) -> VmSummary {
        match inst {
            Some(running) => VmSummary {
                config: cfg.clone(),
                state: running.state(),
                last_error: running.last_error(),
                started_at: Some(running.started_at()),
            },
            None => VmSummary {
                config: cfg.clone(),
                state: VmState::Stopped,
                last_error: None,
                started_at: None,
            },
        }
    }
}

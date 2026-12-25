pub mod vcpu;
pub mod x86_16bit;

use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Instant;

use chrono::{DateTime, Utc};

use crate::console::ConsoleChannel;
use crate::display::VirtualDisplay;
use crate::error::{Result, VmError};
use crate::hypervisor::vcpu::{run_kvm_guest, VcpuControl, VmRuntimeStats};
use crate::models::{
    FramebufferSnapshot, KeyEvent, LogLevel, PointerEvent, VmConfig, VmMetrics, VmState,
};

/// Live execution handle for a running or paused KVM virtual machine.
pub struct VmInstance {
    config: VmConfig,
    control: Arc<VcpuControl>,
    stats: Arc<VmRuntimeStats>,
    console: Arc<ConsoleChannel>,
    display: Arc<VirtualDisplay>,
    started_at: DateTime<Utc>,
    started_instant: Instant,
    worker: Option<JoinHandle<()>>,
}

impl VmInstance {
    /// Spawns a dedicated OS thread running the KVM vCPU loop for `config`.
    pub fn start(config: VmConfig, console: Arc<ConsoleChannel>) -> Result<Self> {
        let control = Arc::new(VcpuControl::new());
        let stats = Arc::new(VmRuntimeStats::default());
        let display = Arc::new(VirtualDisplay::new(
            config.id,
            &config.name,
            config.vcpu_count,
            config.memory_mb,
        ));
        let started_at = Utc::now();
        let started_instant = Instant::now();

        let thread_config = config.clone();
        let thread_control = Arc::clone(&control);
        let thread_stats = Arc::clone(&stats);
        let thread_console = Arc::clone(&console);
        let thread_display = Arc::clone(&display);

        let worker = thread::Builder::new()
            .name(format!("mirage-vcpu-{}", config.id))
            .spawn(move || {
                if let Err(err) = run_kvm_guest(
                    &thread_config,
                    &thread_control,
                    &thread_stats,
                    &thread_console,
                    &thread_display,
                ) {
                    let msg = err.to_string();
                    thread_console.emit_log(LogLevel::Error, format!("Hypervisor error: {msg}"));
                    thread_control.set_error(msg);
                }
            })
            .map_err(|e| VmError::Hypervisor(format!("Failed to spawn vCPU thread: {e}")))?;

        Ok(Self {
            config,
            control,
            stats,
            console,
            display,
            started_at,
            started_instant,
            worker: Some(worker),
        })
    }

    pub fn state(&self) -> VmState {
        self.control.current_state()
    }

    pub fn last_error(&self) -> Option<String> {
        self.control
            .last_error
            .lock()
            .expect("VcpuControl error poisoned")
            .clone()
    }

    pub fn started_at(&self) -> DateTime<Utc> {
        self.started_at
    }

    pub fn pause(&self) -> Result<()> {
        let current = self.state();
        if current != VmState::Running {
            return Err(VmError::InvalidState {
                vm_id: self.config.id,
                action: "pause",
                current_state: current.to_string(),
            });
        }
        self.control.pause_requested.store(true, Ordering::Release);
        self.control.set_state(VmState::Paused);
        self.console
            .emit_log(LogLevel::Info, "VM paused by user request.");
        Ok(())
    }

    pub fn resume(&self) -> Result<()> {
        let current = self.state();
        if current != VmState::Paused {
            return Err(VmError::InvalidState {
                vm_id: self.config.id,
                action: "resume",
                current_state: current.to_string(),
            });
        }
        self.control.pause_requested.store(false, Ordering::Release);
        self.control.set_state(VmState::Running);
        self.console
            .emit_log(LogLevel::Info, "VM resumed by user request.");
        Ok(())
    }

    pub fn stop(&mut self) {
        self.control.pause_requested.store(false, Ordering::Release);
        self.control.stop_requested.store(true, Ordering::Release);
        self.control.condvar.notify_all();
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }

    pub fn framebuffer(&self) -> FramebufferSnapshot {
        self.display.snapshot()
    }

    pub fn send_key(&self, event: KeyEvent) {
        self.display.handle_key(&event);
    }

    pub fn send_pointer(&self, event: PointerEvent) {
        self.display.handle_pointer(&event);
    }

    pub fn metrics(&self) -> VmMetrics {
        let state = self.state();
        let uptime_secs = self.started_instant.elapsed().as_secs();
        let elapsed_ns = self.started_instant.elapsed().as_nanos().max(1) as f64;
        let active_ns = self.stats.active_cpu_nanos.load(Ordering::Relaxed) as f64;
        let cpu_pct = if state == VmState::Running {
            ((active_ns / elapsed_ns) * 100.0).clamp(0.0, 100.0 * self.config.vcpu_count as f64)
                as f32
        } else {
            0.0
        };

        VmMetrics {
            vm_id: self.config.id,
            state,
            allocated_memory_mb: self.config.memory_mb,
            estimated_memory_used_mb: self.stats.estimated_memory_used_mb.load(Ordering::Relaxed),
            vcpu_count: self.config.vcpu_count,
            estimated_cpu_usage_percent: cpu_pct,
            uptime_seconds: uptime_secs,
            serial_bytes_emitted: self.stats.serial_bytes_emitted.load(Ordering::Relaxed),
            io_exits: self.stats.io_exits.load(Ordering::Relaxed),
            timestamp: Utc::now(),
        }
    }
}

impl Drop for VmInstance {
    fn drop(&mut self) {
        self.stop();
    }
}

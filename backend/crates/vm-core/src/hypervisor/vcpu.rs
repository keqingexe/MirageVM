use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use kvm_bindings::kvm_userspace_memory_region;
use kvm_ioctls::{Kvm, VcpuExit};
use vm_memory::{Bytes, GuestAddress, GuestMemory, GuestMemoryMmap};

use crate::console::ConsoleChannel;
use crate::error::{MirageError, Result};
use crate::hypervisor::x86_16bit::{
    build_serial_hello_payload, COM1_DATA_PORT, COM1_LSR_PORT, REAL_MODE_LOAD_ADDR,
};
use crate::models::{LogLevel, VmConfig, VmState};

/// Shared runtime telemetry updated by the vCPU thread.
pub struct VmRuntimeStats {
    pub serial_bytes_emitted: AtomicU64,
    pub io_exits: AtomicU64,
    pub active_cpu_nanos: AtomicU64,
    pub estimated_memory_used_mb: AtomicU64,
}

impl Default for VmRuntimeStats {
    fn default() -> Self {
        Self {
            serial_bytes_emitted: AtomicU64::new(0),
            io_exits: AtomicU64::new(0),
            active_cpu_nanos: AtomicU64::new(0),
            estimated_memory_used_mb: AtomicU64::new(0),
        }
    }
}

/// Shared lifecycle control handle between `VmInstance` and the vCPU worker thread.
pub struct VcpuControl {
    pub state: Mutex<VmState>,
    pub last_error: Mutex<Option<String>>,
    pub stop_requested: AtomicBool,
    pub pause_requested: AtomicBool,
    pub condvar: Condvar,
}

impl VcpuControl {
    pub fn new() -> Self {
        Self {
            state: Mutex::new(VmState::Running),
            last_error: Mutex::new(None),
            stop_requested: AtomicBool::new(false),
            pause_requested: AtomicBool::new(false),
            condvar: Condvar::new(),
        }
    }

    pub fn current_state(&self) -> VmState {
        *self.state.lock().expect("VcpuControl state poisoned")
    }

    pub fn set_state(&self, next: VmState) {
        let mut guard = self.state.lock().expect("VcpuControl state poisoned");
        *guard = next;
        self.condvar.notify_all();
    }

    pub fn set_error(&self, msg: String) {
        *self.last_error.lock().expect("VcpuControl error poisoned") = Some(msg);
        self.set_state(VmState::Error);
    }

    /// Blocks while `pause_requested` is true and `stop_requested` is false.
    /// Returns `true` if stop was requested.
    pub fn wait_if_paused(&self) -> bool {
        let mut state_guard = self.state.lock().expect("VcpuControl state poisoned");
        while self.pause_requested.load(Ordering::Acquire)
            && !self.stop_requested.load(Ordering::Acquire)
        {
            *state_guard = VmState::Paused;
            let (guard, _) = self
                .condvar
                .wait_timeout(state_guard, Duration::from_millis(50))
                .expect("VcpuControl condvar poisoned");
            state_guard = guard;
        }
        if self.stop_requested.load(Ordering::Acquire) {
            return true;
        }
        if *state_guard == VmState::Paused {
            *state_guard = VmState::Running;
        }
        false
    }
}

/// Executes a single-vCPU KVM guest loaded with the 16-bit x86 real-mode test payload,
/// capturing serial port (`0x3f8`) output into `console`.
pub fn run_kvm_guest(
    config: &VmConfig,
    control: &Arc<VcpuControl>,
    stats: &Arc<VmRuntimeStats>,
    console: &Arc<ConsoleChannel>,
) -> Result<()> {
    console.emit_log(
        LogLevel::Info,
        format!(
            "Opening /dev/kvm for VM '{}' ({} vCPU, {} MB RAM)...",
            config.name, config.vcpu_count, config.memory_mb
        ),
    );

    let kvm = Kvm::new().map_err(|e| MirageError::KvmUnavailable(e.to_string()))?;
    let vm_fd = kvm
        .create_vm()
        .map_err(|e| MirageError::Hypervisor(format!("KVM_CREATE_VM failed: {e}")))?;

    // Allocate guest physical RAM via vm-memory (minimum 1 MB for real-mode test).
    let mem_bytes = (config.memory_mb.max(1))
        .checked_mul(1024 * 1024)
        .ok_or_else(|| MirageError::InvalidConfig("memory_mb overflow".into()))?;

    let guest_mem = GuestMemoryMmap::<()>::from_ranges(&[(GuestAddress(0), mem_bytes as usize)])
        .map_err(|e| MirageError::Hypervisor(format!("Failed to mmap guest memory: {e}")))?;

    let host_addr = guest_mem
        .get_host_address(GuestAddress(0))
        .map_err(|e| MirageError::Hypervisor(format!("Failed to get host address: {e}")))?;

    let mem_region = kvm_userspace_memory_region {
        slot: 0,
        guest_phys_addr: 0,
        memory_size: mem_bytes,
        userspace_addr: host_addr as u64,
        flags: 0,
    };

    // SAFETY: `guest_mem` remains alive and pinned for the entire lifetime of `vm_fd`.
    unsafe {
        vm_fd
            .set_user_memory_region(mem_region)
            .map_err(|e| MirageError::Hypervisor(format!("KVM_SET_USER_MEMORY_REGION failed: {e}")))?;
    }

    // Track minimal resident pages touched for the MVP payload (at least 1 MB reported).
    stats.estimated_memory_used_mb.store(1.min(config.memory_mb.max(1)), Ordering::Relaxed);

    // Load 16-bit x86 real-mode payload at 0x1000.
    let payload = build_serial_hello_payload(&config.name, config.vcpu_count, config.memory_mb);
    guest_mem
        .write_slice(&payload, GuestAddress(REAL_MODE_LOAD_ADDR))
        .map_err(|e| MirageError::Hypervisor(format!("Failed to write guest payload: {e}")))?;

    // Create primary vCPU (vCPU 0) and configure 16-bit real-mode registers.
    let mut vcpu_fd = vm_fd
        .create_vcpu(0)
        .map_err(|e| MirageError::Hypervisor(format!("KVM_CREATE_VCPU failed: {e}")))?;

    let mut sregs = vcpu_fd
        .get_sregs()
        .map_err(|e| MirageError::Hypervisor(format!("KVM_GET_SREGS failed: {e}")))?;
    sregs.cs.base = 0;
    sregs.cs.selector = 0;
    sregs.ds.base = 0;
    sregs.ds.selector = 0;
    sregs.es.base = 0;
    sregs.es.selector = 0;
    sregs.ss.base = 0;
    sregs.ss.selector = 0;
    vcpu_fd
        .set_sregs(&sregs)
        .map_err(|e| MirageError::Hypervisor(format!("KVM_SET_SREGS failed: {e}")))?;

    let mut regs = vcpu_fd
        .get_regs()
        .map_err(|e| MirageError::Hypervisor(format!("KVM_GET_REGS failed: {e}")))?;
    regs.rip = REAL_MODE_LOAD_ADDR;
    regs.rflags = 0x2; // Reserved bit 1 set, DF=0
    vcpu_fd
        .set_regs(&regs)
        .map_err(|e| MirageError::Hypervisor(format!("KVM_SET_REGS failed: {e}")))?;

    console.emit_log(
        LogLevel::Info,
        format!(
            "vCPU0 initialized in 16-bit real mode (RIP=0x{:04x}). Entering KVM_RUN loop.",
            REAL_MODE_LOAD_ADDR
        ),
    );

    let mut serial_line_buf: Vec<u8> = Vec::with_capacity(128);
    let mut guest_halted = false;

    while !control.stop_requested.load(Ordering::Acquire) {
        if control.wait_if_paused() {
            break;
        }

        if guest_halted {
            // Keep VM alive in Running state after guest HLT so pause/stop/metrics can be exercised.
            std::thread::sleep(Duration::from_millis(50));
            continue;
        }

        let step_start = Instant::now();
        let exit = vcpu_fd
            .run()
            .map_err(|e| MirageError::Hypervisor(format!("KVM_RUN failed: {e}")))?;
        let elapsed_ns = step_start.elapsed().as_nanos() as u64;
        stats
            .active_cpu_nanos
            .fetch_add(elapsed_ns, Ordering::Relaxed);

        match exit {
            VcpuExit::IoOut(port, data) => {
                stats.io_exits.fetch_add(1, Ordering::Relaxed);
                if port == COM1_DATA_PORT {
                    stats
                        .serial_bytes_emitted
                        .fetch_add(data.len() as u64, Ordering::Relaxed);
                    serial_line_buf.extend_from_slice(data);
                    if data.contains(&b'\n') || serial_line_buf.len() >= 128 {
                        flush_serial_buffer(&mut serial_line_buf, console);
                    }
                }
            }
            VcpuExit::IoIn(port, data) => {
                stats.io_exits.fetch_add(1, Ordering::Relaxed);
                if port == COM1_LSR_PORT {
                    // Transmitter Holding Register Empty (0x20) | Transmitter Empty (0x40)
                    for byte in data.iter_mut() {
                        *byte = 0x60;
                    }
                } else {
                    for byte in data.iter_mut() {
                        *byte = 0x00;
                    }
                }
            }
            VcpuExit::Hlt => {
                flush_serial_buffer(&mut serial_line_buf, console);
                guest_halted = true;
                console.emit_log(
                    LogLevel::Info,
                    "Guest vCPU executed HLT (idle). VM remains Running until paused or stopped.",
                );
            }
            VcpuExit::Shutdown => {
                flush_serial_buffer(&mut serial_line_buf, console);
                console.emit_log(LogLevel::Info, "Guest initiated shutdown.");
                break;
            }
            other => {
                console.emit_log(
                    LogLevel::Warn,
                    format!("Unhandled KVM vCPU exit: {other:?}"),
                );
                break;
            }
        }
    }

    flush_serial_buffer(&mut serial_line_buf, console);
    stats.estimated_memory_used_mb.store(0, Ordering::Relaxed);
    control.set_state(VmState::Stopped);
    console.emit_log(LogLevel::Info, "VM vCPU loop exited cleanly.");
    Ok(())
}

fn flush_serial_buffer(buf: &mut Vec<u8>, console: &ConsoleChannel) {
    if buf.is_empty() {
        return;
    }
    let text = String::from_utf8_lossy(buf).into_owned();
    buf.clear();
    console.emit_serial(text);
}

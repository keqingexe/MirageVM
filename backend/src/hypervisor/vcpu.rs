use std::collections::VecDeque;
use std::fs;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use kvm_bindings::kvm_userspace_memory_region;
use kvm_ioctls::{Kvm, VcpuExit};
use vm_memory::{Bytes, GuestAddress, GuestMemory, GuestMemoryMmap};

use crate::console::ConsoleChannel;
use crate::display::{transliterate_to_ascii, VirtualDisplay};
use crate::error::{Result, VmError};
use crate::hypervisor::boot::BootMediaReport;
use crate::hypervisor::x86_16bit::{
    build_serial_hello_payload, COM1_DATA_PORT, COM1_LSR_PORT, REAL_MODE_LOAD_ADDR,
};
use crate::models::{KeyEvent, LogLevel, VmConfig, VmState};

/// Shared runtime telemetry updated by the vCPU thread.
#[derive(Default)]
pub struct VmRuntimeStats {
    pub serial_bytes_emitted: AtomicU64,
    pub io_exits: AtomicU64,
    pub active_cpu_nanos: AtomicU64,
    pub estimated_memory_used_mb: AtomicU64,
}

/// Thread-safe COM1 (`0x3f8`) UART receive FIFO fed by `send_key_event` and drained by the guest.
#[derive(Default)]
pub struct GuestInputQueue {
    rx_fifo: Mutex<VecDeque<u8>>,
}

impl GuestInputQueue {
    /// Queues a frontend keyboard event as ASCII bytes into the guest's COM1 RX FIFO.
    /// Returns `true` if at least one byte was enqueued.
    pub fn push_key(&self, event: &KeyEvent) -> bool {
        if !event.pressed || event.text.is_empty() {
            return false;
        }
        let mut fifo = self.rx_fifo.lock().expect("GuestInputQueue mutex poisoned");
        let before = fifo.len();
        if event.text == "\r" || event.text == "\n" {
            fifo.push_back(b'\r');
            fifo.push_back(b'\n');
        } else if event.text == "\u{8}" || event.text == "\u{7f}" {
            fifo.push_back(0x08);
        } else {
            let ascii = transliterate_to_ascii(&event.text);
            for b in ascii.bytes() {
                if (0x20..=0x7e).contains(&b) {
                    fifo.push_back(b);
                }
            }
        }
        fifo.len() > before
    }

    pub fn has_data(&self) -> bool {
        !self
            .rx_fifo
            .lock()
            .expect("GuestInputQueue mutex poisoned")
            .is_empty()
    }

    pub fn pop_byte(&self) -> Option<u8> {
        self.rx_fifo
            .lock()
            .expect("GuestInputQueue mutex poisoned")
            .pop_front()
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

impl Default for VcpuControl {
    fn default() -> Self {
        Self::new()
    }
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

    /// Sleeps briefly while the guest is halted until input arrives, pause/stop is requested,
    /// or the timeout elapses.
    pub fn wait_while_halted(&self, input: &GuestInputQueue, timeout: Duration) {
        let guard = self.state.lock().expect("VcpuControl state poisoned");
        if self.stop_requested.load(Ordering::Acquire)
            || self.pause_requested.load(Ordering::Acquire)
            || input.has_data()
        {
            return;
        }
        let _ = self
            .condvar
            .wait_timeout(guard, timeout)
            .expect("VcpuControl condvar poisoned");
    }
}

/// Executes a single-vCPU KVM guest loaded with the interactive 16-bit x86 real-mode payload,
/// capturing serial port (`0x3f8`) output and delivering keyboard input via COM1 RX (`0x3f8`/`0x3fd`).
pub fn run_kvm_guest(
    config: &VmConfig,
    control: &Arc<VcpuControl>,
    stats: &Arc<VmRuntimeStats>,
    console: &Arc<ConsoleChannel>,
    display: &Arc<VirtualDisplay>,
    input: &Arc<GuestInputQueue>,
) -> Result<()> {
    console.emit_log(
        LogLevel::Info,
        format!(
            "Opening /dev/kvm for VM '{}' ({} vCPU, {} MiB RAM)...",
            config.name, config.vcpu_count, config.memory_mb
        ),
    );

    // Inspect attached ISO / disk image before launching vCPU.
    let boot_report = BootMediaReport::inspect(config.iso_path.as_deref(), &config.disk_path);
    for line in boot_report.summary_lines() {
        console.emit_log(LogLevel::Info, line.clone());
        display.write_text(&format!("{line}\r\n"));
    }

    let kvm = Kvm::new().map_err(|e| VmError::KvmUnavailable(e.to_string()))?;
    let vm_fd = kvm
        .create_vm()
        .map_err(|e| VmError::Hypervisor(format!("KVM_CREATE_VM failed: {e}")))?;

    let mem_bytes = config
        .memory_mb
        .max(1)
        .checked_mul(1024 * 1024)
        .ok_or_else(|| VmError::InvalidConfig("memory_mb overflow".into()))?;

    let guest_mem = GuestMemoryMmap::<()>::from_ranges(&[(GuestAddress(0), mem_bytes as usize)])
        .map_err(|e| VmError::Hypervisor(format!("Failed to mmap guest memory: {e}")))?;

    let host_addr = guest_mem
        .get_host_address(GuestAddress(0))
        .map_err(|e| VmError::Hypervisor(format!("Failed to get host address: {e}")))?;
    let host_addr_usize = host_addr as usize;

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
            .map_err(|e| VmError::Hypervisor(format!("KVM_SET_USER_MEMORY_REGION failed: {e}")))?;
    }

    let payload = build_serial_hello_payload(&config.name, config.vcpu_count, config.memory_mb);
    guest_mem
        .write_slice(&payload, GuestAddress(REAL_MODE_LOAD_ADDR))
        .map_err(|e| VmError::Hypervisor(format!("Failed to write guest payload: {e}")))?;

    // Measure actual kernel-reported RSS of the guest RAM mapping via /proc/self/smaps.
    refresh_guest_rss(host_addr_usize, config.memory_mb, stats);

    let mut vcpu_fd = vm_fd
        .create_vcpu(0)
        .map_err(|e| VmError::Hypervisor(format!("KVM_CREATE_VCPU failed: {e}")))?;

    let mut sregs = vcpu_fd
        .get_sregs()
        .map_err(|e| VmError::Hypervisor(format!("KVM_GET_SREGS failed: {e}")))?;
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
        .map_err(|e| VmError::Hypervisor(format!("KVM_SET_SREGS failed: {e}")))?;

    let mut regs = vcpu_fd
        .get_regs()
        .map_err(|e| VmError::Hypervisor(format!("KVM_GET_REGS failed: {e}")))?;
    regs.rip = REAL_MODE_LOAD_ADDR;
    regs.rflags = 0x2;
    vcpu_fd
        .set_regs(&regs)
        .map_err(|e| VmError::Hypervisor(format!("KVM_SET_REGS failed: {e}")))?;

    console.emit_log(
        LogLevel::Info,
        format!(
            "vCPU0 initialized in 16-bit real mode (RIP=0x{:04x}). Entering KVM_RUN loop.",
            REAL_MODE_LOAD_ADDR
        ),
    );

    let mut serial_line_buf: Vec<u8> = Vec::with_capacity(128);
    let mut logged_initial_hlt = false;
    let mut last_rss_refresh = Instant::now();

    while !control.stop_requested.load(Ordering::Acquire) {
        if control.wait_if_paused() {
            break;
        }

        if last_rss_refresh.elapsed() >= Duration::from_millis(500) {
            refresh_guest_rss(host_addr_usize, config.memory_mb, stats);
            last_rss_refresh = Instant::now();
        }

        let step_start = Instant::now();
        let exit = vcpu_fd
            .run()
            .map_err(|e| VmError::Hypervisor(format!("KVM_RUN failed: {e}")))?;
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
                        flush_serial_buffer(&mut serial_line_buf, console, display);
                    }
                }
            }
            VcpuExit::IoIn(port, data) => {
                stats.io_exits.fetch_add(1, Ordering::Relaxed);
                if port == COM1_LSR_PORT {
                    // THRE (0x20) | TEMT (0x40), plus DR (0x01) when RX FIFO has key bytes.
                    let lsr = if input.has_data() { 0x61 } else { 0x60 };
                    for byte in data.iter_mut() {
                        *byte = lsr;
                    }
                } else if port == COM1_DATA_PORT {
                    for byte in data.iter_mut() {
                        *byte = input.pop_byte().unwrap_or(0x00);
                    }
                } else {
                    for byte in data.iter_mut() {
                        *byte = 0x00;
                    }
                }
            }
            VcpuExit::Hlt => {
                flush_serial_buffer(&mut serial_line_buf, console, display);
                if !logged_initial_hlt {
                    logged_initial_hlt = true;
                    console.emit_log(
                        LogLevel::Info,
                        "Guest vCPU idle at HLT (listening for COM1 keyboard input).",
                    );
                }
                // Wait until keyboard input arrives, pause/stop is requested, or 100ms passes.
                control.wait_while_halted(input, Duration::from_millis(100));
            }
            VcpuExit::Shutdown => {
                flush_serial_buffer(&mut serial_line_buf, console, display);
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

    flush_serial_buffer(&mut serial_line_buf, console, display);
    stats.estimated_memory_used_mb.store(0, Ordering::Relaxed);
    control.set_state(VmState::Stopped);
    console.emit_log(LogLevel::Info, "VM vCPU loop exited cleanly.");
    Ok(())
}

fn flush_serial_buffer(
    buf: &mut Vec<u8>,
    console: &ConsoleChannel,
    display: &VirtualDisplay,
) {
    if buf.is_empty() {
        return;
    }
    let text = String::from_utf8_lossy(buf).into_owned();
    buf.clear();
    display.write_text(&text);
    console.emit_serial(text);
}

/// Reads actual resident memory (RSS) in MiB for the guest's `mmap` VMA from `/proc/self/smaps`.
fn refresh_guest_rss(host_addr: usize, max_mb: u64, stats: &VmRuntimeStats) {
    let rss_mb = measure_mapping_rss_mb(host_addr)
        .unwrap_or(1)
        .min(max_mb.max(1));
    stats
        .estimated_memory_used_mb
        .store(rss_mb, Ordering::Relaxed);
}

fn measure_mapping_rss_mb(target_addr: usize) -> Option<u64> {
    let smaps = fs::read_to_string("/proc/self/smaps").ok()?;
    let mut in_target_vma = false;

    for line in smaps.lines() {
        if let Some((range, _)) = line.split_once(' ')
            && let Some((start_hex, end_hex)) = range.split_once('-')
            && let (Ok(start), Ok(end)) = (
                usize::from_str_radix(start_hex, 16),
                usize::from_str_radix(end_hex, 16),
            )
        {
            in_target_vma = target_addr >= start && target_addr < end;
            continue;
        }

        if in_target_vma && let Some(rest) = line.strip_prefix("Rss:") {
            let kb: u64 = rest.split_whitespace().next()?.parse().ok()?;
            return Some(if kb == 0 { 0 } else { kb.div_ceil(1024) });
        }
    }
    None
}

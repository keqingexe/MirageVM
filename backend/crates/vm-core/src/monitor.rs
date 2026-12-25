use std::path::Path;
use std::sync::Mutex;

use chrono::Utc;
use sysinfo::{Disks, System};

use crate::models::HostResources;

/// Monitors host system CPU, memory, and disk availability (Linux / CachyOS / PikaOS).
pub struct HostMonitor {
    system: Mutex<System>,
}

impl Default for HostMonitor {
    fn default() -> Self {
        Self::new()
    }
}

impl HostMonitor {
    pub fn new() -> Self {
        let mut system = System::new_all();
        system.refresh_cpu_usage();
        system.refresh_memory();
        Self {
            system: Mutex::new(system),
        }
    }

    /// Collects a fresh snapshot of host CPU, RAM, and disk resources.
    pub fn snapshot(&self, storage_path: &Path) -> HostResources {
        let mut sys = self.system.lock().expect("HostMonitor mutex poisoned");
        sys.refresh_cpu_usage();
        sys.refresh_memory();

        let os_name = System::name().unwrap_or_else(|| "Linux".into());
        let os_version = System::long_os_version().unwrap_or_else(|| "Unknown".into());
        let kernel_version = System::kernel_version().unwrap_or_else(|| "Unknown".into());
        let cpu_brand = sys
            .cpus()
            .first()
            .map(|c| c.brand().trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "Unknown CPU".into());
        let cpu_logical_cores = sys.cpus().len();
        let cpu_usage_percent = sys.global_cpu_usage();

        // sysinfo v0.33 returns memory in bytes.
        let memory_total_mb = sys.total_memory() / (1024 * 1024);
        let memory_available_mb = sys.available_memory() / (1024 * 1024);
        let memory_used_mb = memory_total_mb.saturating_sub(memory_available_mb);

        let (disk_total_gb, disk_available_gb) = disk_space_for(storage_path);

        HostResources {
            os_name,
            os_version,
            kernel_version,
            cpu_brand,
            cpu_logical_cores,
            cpu_usage_percent,
            memory_total_mb,
            memory_used_mb,
            memory_available_mb,
            disk_total_gb,
            disk_available_gb,
            timestamp: Utc::now(),
        }
    }
}

fn disk_space_for(target: &Path) -> (u64, u64) {
    let disks = Disks::new_with_refreshed_list();
    let canonical = target.canonicalize().unwrap_or_else(|_| target.to_path_buf());

    // Pick the disk with the longest matching mount point prefix.
    let best = disks
        .list()
        .iter()
        .filter(|d| canonical.starts_with(d.mount_point()))
        .max_by_key(|d| d.mount_point().as_os_str().len());

    if let Some(disk) = best {
        const GB: u64 = 1024 * 1024 * 1024;
        return (disk.total_space() / GB, disk.available_space() / GB);
    }
    (0, 0)
}

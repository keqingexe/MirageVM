//! What this computer can offer a VM. Only used to set limits in the New VM form.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Host {
    pub cores: u32,
    pub memory_mib: u32,
}

impl Host {
    pub fn detect() -> Self {
        let cores = std::thread::available_parallelism().map_or(1, |n| n.get() as u32);
        let memory_mib = std::fs::read_to_string("/proc/meminfo")
            .ok()
            .and_then(|meminfo| total_memory_mib(&meminfo))
            // Practically unreachable on Linux. Low enough to be safe on any desktop.
            .unwrap_or(4096);
        Self { cores, memory_mib }
    }
}

fn total_memory_mib(meminfo: &str) -> Option<u32> {
    let line = meminfo
        .lines()
        .find_map(|line| line.strip_prefix("MemTotal:"))?;
    let kib: u64 = line.trim().strip_suffix("kB")?.trim().parse().ok()?;
    u32::try_from(kib / 1024).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_total_memory() {
        let meminfo = "MemTotal:       16116332 kB\nMemFree:          935936 kB\n";
        assert_eq!(total_memory_mib(meminfo), Some(15738));
    }

    #[test]
    fn rejects_unexpected_meminfo() {
        assert_eq!(total_memory_mib(""), None);
        assert_eq!(total_memory_mib("MemTotal: lots"), None);
    }
}

//! MirageVM Slint UI crate placeholder.
//!
//! Owned by the frontend developer (see `CLAUDE.md`).
//! Add `slint` + `slint-build` here and call `vm_core::VmManager` directly.

use std::sync::Arc;
use vm_core::VmManager;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let manager = Arc::new(VmManager::new(None)?);
    let kvm = manager.check_kvm();
    let host = manager.host_resources();

    println!(
        "MirageVM UI stub ready | KVM available: {} | Host: {} ({} cores, {} MB free RAM)",
        kvm.available, host.os_version, host.cpu_logical_cores, host.memory_available_mb
    );
    Ok(())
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

use std::time::Duration;

use uuid::Uuid;
use vm_core::{ConsoleStreamKind, CreateVmRequest, UpdateVmRequest, VmManager, VmState};

fn temp_data_dir() -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("miragevm-test-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn crud_and_persistence_roundtrip() {
    let dir = temp_data_dir();

    let manager = VmManager::new(Some(dir.clone())).unwrap();
    let created = manager
        .create_vm(CreateVmRequest {
            name: "Arch-Test".into(),
            vcpu_count: 2,
            memory_mb: 256,
            disk_size_gb: 8,
            iso_path: Some("/tmp/cachyos.iso".into()),
        })
        .unwrap();

    assert_eq!(created.state, VmState::Stopped);
    assert!(created.config.disk_path.exists());
    assert_eq!(manager.list_vms().len(), 1);

    let updated = manager
        .update_vm(
            created.config.id,
            UpdateVmRequest {
                memory_mb: Some(512),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(updated.config.memory_mb, 512);

    // Reload from disk to verify JSON persistence.
    drop(manager);
    let reloaded = VmManager::new(Some(dir.clone())).unwrap();
    let fetched = reloaded.get_vm(created.config.id).unwrap();
    assert_eq!(fetched.config.name, "Arch-Test");
    assert_eq!(fetched.config.memory_mb, 512);

    reloaded.delete_vm(created.config.id).unwrap();
    assert!(!created.config.disk_path.exists());
    assert!(reloaded.list_vms().is_empty());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn host_resources_snapshot_works() {
    let dir = temp_data_dir();
    let manager = VmManager::new(Some(dir.clone())).unwrap();
    let host = manager.host_resources();
    assert!(host.cpu_logical_cores >= 1);
    assert!(host.memory_total_mb > 0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn kvm_16bit_serial_boot_and_lifecycle() {
    let dir = temp_data_dir();
    let manager = VmManager::new(Some(dir.clone())).unwrap();

    let kvm = manager.check_kvm();
    if !kvm.available {
        eprintln!(
            "Skipping live KVM execution test (KVM unavailable: {:?})",
            kvm.error_message
        );
        let _ = std::fs::remove_dir_all(&dir);
        return;
    }

    let vm = manager
        .create_vm(CreateVmRequest {
            name: "KVM-Serial-MVP".into(),
            vcpu_count: 1,
            memory_mb: 32,
            disk_size_gb: 1,
            iso_path: None,
        })
        .unwrap();

    let started = manager.start_vm(vm.config.id).unwrap();
    assert_eq!(started.state, VmState::Running);

    // Wait briefly for the 16-bit guest payload to emit COM1 (0x3f8) output and execute HLT.
    let mut serial_output = String::new();
    for _ in 0..40 {
        std::thread::sleep(Duration::from_millis(25));
        let events = manager
            .get_console_events(vm.config.id, None, None)
            .unwrap();
        serial_output = events
            .iter()
            .filter(|e| e.kind == ConsoleStreamKind::Serial)
            .map(|e| e.data.as_str())
            .collect();
        if serial_output.contains("entering HLT") {
            break;
        }
    }

    assert!(
        serial_output.contains("MirageVM Hypervisor"),
        "Expected serial output from 0x3f8, got: {serial_output:?}"
    );
    assert!(serial_output.contains("Serial COM1 (0x3f8) initialized successfully."));

    let metrics = manager.vm_metrics(vm.config.id).unwrap();
    assert_eq!(metrics.state, VmState::Running);
    assert!(metrics.serial_bytes_emitted > 0);
    assert!(metrics.io_exits > 0);

    let paused = manager.pause_vm(vm.config.id).unwrap();
    assert_eq!(paused.state, VmState::Paused);

    let resumed = manager.resume_vm(vm.config.id).unwrap();
    assert_eq!(resumed.state, VmState::Running);

    let stopped = manager.stop_vm(vm.config.id).unwrap();
    assert_eq!(stopped.state, VmState::Stopped);

    manager.delete_vm(vm.config.id).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

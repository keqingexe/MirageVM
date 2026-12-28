use std::time::Duration;

use uuid::Uuid;
use vm_core::{
    ConsoleStreamKind, CreateVmRequest, KeyEvent, PointerEvent, UpdateVmRequest, VmManager,
    VmState, DISPLAY_HEIGHT, DISPLAY_WIDTH,
};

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
fn kvm_16bit_serial_boot_and_mpsc_subscription() {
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
            name: "KVM-Slint-MVP".into(),
            vcpu_count: 1,
            memory_mb: 32,
            disk_size_gb: 1,
            iso_path: None,
        })
        .unwrap();

    let rx = manager.subscribe_console(vm.config.id).unwrap();

    let started = manager.start_vm(vm.config.id).unwrap();
    assert_eq!(started.state, VmState::Running);

    // Collect live serial output via mpsc::Receiver (same path Slint UI uses).
    let mut serial_output = String::new();
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    while std::time::Instant::now() < deadline {
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(ev) if ev.kind == ConsoleStreamKind::Serial => {
                serial_output.push_str(&ev.data);
                if serial_output.contains("entering HLT") {
                    break;
                }
            }
            Ok(_) => {}
            Err(_) => {
                if serial_output.contains("entering HLT") {
                    break;
                }
            }
        }
    }

    assert!(
        serial_output.contains("MirageVM Hypervisor"),
        "Expected serial output from 0x3f8, got: {serial_output:?}"
    );
    assert!(serial_output.contains("Serial COM1 (0x3f8) TX/RX initialized successfully."));

    let metrics = manager.vm_metrics(vm.config.id).unwrap();
    assert_eq!(metrics.state, VmState::Running);
    assert!(metrics.serial_bytes_emitted > 0);
    assert!(metrics.io_exits > 0);

    // Verify virtual display framebuffer & end-to-end KVM COM1 RX keyboard echo.
    let fb1 = manager.vm_framebuffer(vm.config.id).unwrap().unwrap();
    assert_eq!(fb1.width, DISPLAY_WIDTH);
    assert_eq!(fb1.height, DISPLAY_HEIGHT);
    assert_eq!(fb1.rgba.len(), (DISPLAY_WIDTH * DISPLAY_HEIGHT * 4) as usize);

    let exits_before = metrics.io_exits;
    manager
        .send_key_event(
            vm.config.id,
            KeyEvent {
                text: "K".into(),
                pressed: true,
            },
        )
        .unwrap();
    manager
        .send_pointer_event(
            vm.config.id,
            PointerEvent {
                x: 100,
                y: 80,
                buttons: 1,
            },
        )
        .unwrap();

    // Wait briefly for the 16-bit KVM guest to wake from HLT, read 'K' from 0x3f8, and echo it.
    let mut echoed = false;
    let key_deadline = std::time::Instant::now() + Duration::from_secs(1);
    while std::time::Instant::now() < key_deadline {
        if let Ok(ev) = rx.recv_timeout(Duration::from_millis(50)) {
            if ev.kind == ConsoleStreamKind::Serial && ev.data.contains('K') {
                echoed = true;
                break;
            }
        }
    }
    assert!(echoed, "Expected 16-bit KVM guest to echo 'K' via COM1 0x3f8");

    let metrics_after = manager.vm_metrics(vm.config.id).unwrap();
    assert!(metrics_after.io_exits > exits_before);

    let fb2 = manager.vm_framebuffer(vm.config.id).unwrap().unwrap();
    assert!(fb2.revision > fb1.revision);

    let paused = manager.pause_vm(vm.config.id).unwrap();
    assert_eq!(paused.state, VmState::Paused);

    let resumed = manager.resume_vm(vm.config.id).unwrap();
    assert_eq!(resumed.state, VmState::Running);

    let stopped = manager.stop_vm(vm.config.id).unwrap();
    assert_eq!(stopped.state, VmState::Stopped);

    manager.delete_vm(vm.config.id).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

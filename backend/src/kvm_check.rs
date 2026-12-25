use std::fs::{self, OpenOptions};
use std::path::Path;

use kvm_ioctls::Kvm;

use crate::models::KvmStatus;

const KVM_DEVICE_PATH: &str = "/dev/kvm";

/// Checks whether `/dev/kvm` exists, is readable/writable, and reports KVM API capabilities.
pub fn check_kvm_status() -> KvmStatus {
    let cpu_virtualization_flag = detect_cpu_virt_flag();
    let device_path = KVM_DEVICE_PATH.to_string();
    let path = Path::new(KVM_DEVICE_PATH);

    if !path.exists() {
        let hint = match cpu_virtualization_flag.as_deref() {
            Some("vmx") => Some(
                "CPU supports Intel VT-x (vmx), but /dev/kvm is missing. Load kernel module: `sudo modprobe kvm_intel`."
                    .into(),
            ),
            Some("svm") => Some(
                "CPU supports AMD-V (svm), but /dev/kvm is missing. Load kernel module: `sudo modprobe kvm_amd`."
                    .into(),
            ),
            _ => Some(
                "Hardware virtualization (VT-x / AMD-V) appears disabled in BIOS/UEFI or unsupported on this host."
                    .into(),
            ),
        };

        return KvmStatus {
            available: false,
            device_path,
            device_exists: false,
            readable: false,
            writable: false,
            api_version: None,
            recommended_vcpus: None,
            max_vcpus: None,
            cpu_virtualization_flag,
            error_message: Some("/dev/kvm does not exist".into()),
            hint,
        };
    }

    let readable = OpenOptions::new().read(true).open(path).is_ok();
    let writable = OpenOptions::new().write(true).open(path).is_ok();

    if !readable || !writable {
        return KvmStatus {
            available: false,
            device_path,
            device_exists: true,
            readable,
            writable,
            api_version: None,
            recommended_vcpus: None,
            max_vcpus: None,
            cpu_virtualization_flag,
            error_message: Some("Insufficient permissions to access /dev/kvm".into()),
            hint: Some(
                "Add your user to the `kvm` group (`sudo usermod -aG kvm $USER`) and re-login."
                    .into(),
            ),
        };
    }

    match Kvm::new() {
        Ok(kvm) => {
            let api_version = kvm.get_api_version();
            let recommended_vcpus = Some(kvm.get_nr_vcpus());
            let max_vcpus = Some(kvm.get_max_vcpus());

            KvmStatus {
                available: true,
                device_path,
                device_exists: true,
                readable: true,
                writable: true,
                api_version: Some(api_version),
                recommended_vcpus,
                max_vcpus,
                cpu_virtualization_flag,
                error_message: None,
                hint: None,
            }
        }
        Err(err) => KvmStatus {
            available: false,
            device_path,
            device_exists: true,
            readable,
            writable,
            api_version: None,
            recommended_vcpus: None,
            max_vcpus: None,
            cpu_virtualization_flag,
            error_message: Some(format!("Failed to initialize KVM handle: {err}")),
            hint: Some("Verify KVM kernel modules are loaded and user has kvm group access.".into()),
        },
    }
}

/// Inspects `/proc/cpuinfo` for Intel `vmx` or AMD `svm` virtualization flags.
fn detect_cpu_virt_flag() -> Option<String> {
    let cpuinfo = fs::read_to_string("/proc/cpuinfo").ok()?;
    for line in cpuinfo.lines() {
        if line.starts_with("flags") {
            let flags = line.split(':').nth(1)?;
            for token in flags.split_whitespace() {
                if token == "vmx" || token == "svm" {
                    return Some(token.to_string());
                }
            }
        }
    }
    None
}

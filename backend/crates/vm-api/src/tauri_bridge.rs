//! Direct Rust functions designed for Tauri v2 `#[tauri::command]` bindings.
//!
//! A Tauri v2 frontend crate (`src-tauri`) can depend on `vm-api` (or `vm-core`),
//! manage `Arc<VmManager>` in `tauri::State`, and forward each command directly
//! to the functions in this module with zero boilerplate.

use std::sync::Arc;

use uuid::Uuid;
use vm_core::{
    ConsoleEvent, CreateVmRequest, ErrorDetail, HostResources, KvmStatus, UpdateVmRequest,
    VmManager, VmMetrics, VmSummary,
};

pub type CommandResult<T> = std::result::Result<T, ErrorDetail>;

pub fn cmd_check_kvm(manager: &Arc<VmManager>) -> CommandResult<KvmStatus> {
    Ok(manager.check_kvm())
}

pub fn cmd_get_host_resources(manager: &Arc<VmManager>) -> CommandResult<HostResources> {
    Ok(manager.host_resources())
}

pub fn cmd_list_vms(manager: &Arc<VmManager>) -> CommandResult<Vec<VmSummary>> {
    Ok(manager.list_vms())
}

pub fn cmd_get_vm(manager: &Arc<VmManager>, vm_id: Uuid) -> CommandResult<VmSummary> {
    manager.get_vm(vm_id).map_err(|e| e.to_detail())
}

pub fn cmd_create_vm(manager: &Arc<VmManager>, req: CreateVmRequest) -> CommandResult<VmSummary> {
    manager.create_vm(req).map_err(|e| e.to_detail())
}

pub fn cmd_update_vm(
    manager: &Arc<VmManager>,
    vm_id: Uuid,
    req: UpdateVmRequest,
) -> CommandResult<VmSummary> {
    manager.update_vm(vm_id, req).map_err(|e| e.to_detail())
}

pub fn cmd_delete_vm(manager: &Arc<VmManager>, vm_id: Uuid) -> CommandResult<()> {
    manager.delete_vm(vm_id).map_err(|e| e.to_detail())
}

pub fn cmd_start_vm(manager: &Arc<VmManager>, vm_id: Uuid) -> CommandResult<VmSummary> {
    manager.start_vm(vm_id).map_err(|e| e.to_detail())
}

pub fn cmd_stop_vm(manager: &Arc<VmManager>, vm_id: Uuid) -> CommandResult<VmSummary> {
    manager.stop_vm(vm_id).map_err(|e| e.to_detail())
}

pub fn cmd_pause_vm(manager: &Arc<VmManager>, vm_id: Uuid) -> CommandResult<VmSummary> {
    manager.pause_vm(vm_id).map_err(|e| e.to_detail())
}

pub fn cmd_resume_vm(manager: &Arc<VmManager>, vm_id: Uuid) -> CommandResult<VmSummary> {
    manager.resume_vm(vm_id).map_err(|e| e.to_detail())
}

pub fn cmd_get_vm_metrics(manager: &Arc<VmManager>, vm_id: Uuid) -> CommandResult<VmMetrics> {
    manager.vm_metrics(vm_id).map_err(|e| e.to_detail())
}

pub fn cmd_get_console_events(
    manager: &Arc<VmManager>,
    vm_id: Uuid,
    since_seq: Option<u64>,
    limit: Option<usize>,
) -> CommandResult<Vec<ConsoleEvent>> {
    manager
        .get_console_events(vm_id, since_seq, limit)
        .map_err(|e| e.to_detail())
}

pub fn cmd_clear_console(manager: &Arc<VmManager>, vm_id: Uuid) -> CommandResult<()> {
    manager.clear_console(vm_id).map_err(|e| e.to_detail())
}

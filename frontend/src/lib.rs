//! MirageVM's desktop UI.
//!
//! The window lives in `ui/*.slint`. This crate wires it up: it validates the New VM form, reads
//! the host's limits, opens the file picker, and turns clicks into [`backend::Request`]s. It never
//! runs a VM or touches disk images itself; that belongs to `vm-core`.

use std::rc::Rc;

use slint::{ComponentHandle, Model, ModelRc, PlatformError, SharedString, VecModel};

pub mod backend;
mod fonts;
pub mod host;
pub mod new_vm;
pub mod theme;

slint::include_modules!();

use backend::{Handler, Request};
use host::Host;

/// Creates the window. Without a handler it opens in its "backend not connected" state.
pub fn build(handler: Option<Handler>) -> Result<AppWindow, PlatformError> {
    let ui = build_on(Host::detect(), handler)?;
    if let Some(accent) = theme::desktop_accent() {
        theme::apply(&ui, accent);
    }
    Ok(ui)
}

/// Like [`build`], with the host's limits given instead of detected, and in the neutral theme.
pub fn build_on(host: Host, handler: Option<Handler>) -> Result<AppWindow, PlatformError> {
    let ui = AppWindow::new()?;
    ui.set_connected(handler.is_some());
    ui.set_host_cores(host.cores as i32);
    ui.set_host_memory_mib(host.memory_mib as i32);
    if let Some(family) = fonts::system_monospace() {
        ui.global::<Theme>().set_mono_family(family.into());
    }

    ui.on_open_new_vm({
        let ui = ui.as_weak();
        move || {
            let ui = ui.unwrap();
            ui.set_form(new_vm::defaults(host));
            ui.set_form_attempted(false);
            ui.set_dialog(Dialog::NewVm);
        }
    });
    ui.on_validate_form(move |form| new_vm::validate(&form, host).err().unwrap_or_default());
    ui.on_browse_iso({
        let ui = ui.as_weak();
        move || pick_iso(&ui.unwrap())
    });

    let send: Rc<Handler> = Rc::new(handler.unwrap_or_else(|| Box::new(|_, _| {})));
    ui.on_create_vm({
        let (ui, send) = (ui.as_weak(), send.clone());
        move || {
            let ui = ui.unwrap();
            if let Ok(vm) = new_vm::validate(&ui.get_form(), host) {
                ui.set_dialog(Dialog::None);
                send(&ui, Request::Create(vm));
            }
        }
    });

    let forward = |make: fn(String) -> Request| {
        let (ui, send) = (ui.as_weak(), send.clone());
        move |id: SharedString| send(&ui.unwrap(), make(id.into()))
    };
    ui.on_start_vm(forward(Request::Start));
    ui.on_pause_vm(forward(Request::Pause));
    ui.on_stop_vm(forward(Request::Stop));
    ui.on_delete_vm(forward(Request::Delete));

    Ok(ui)
}

/// Replaces the VM list, keeping the same VM selected if it's still there.
pub fn show_vms(ui: &AppWindow, vms: Vec<VmView>) {
    if update_in_place(&ui.get_vms(), &vms) {
        return;
    }
    let old_index = ui.get_selected();
    let selected = usize::try_from(old_index)
        .ok()
        .and_then(|index| ui.get_vms().row_data(index))
        .and_then(|old| vms.iter().position(|vm| vm.id == old.id))
        // The selected VM is gone: stay at the same place in the list.
        .unwrap_or_else(|| (old_index.max(0) as usize).min(vms.len().saturating_sub(1)));
    ui.set_vms(ModelRc::new(VecModel::from(vms)));
    ui.set_selected(selected as i32);
}

/// Updates the rows that differ, if these are the same VMs in the same order. A row that stays can
/// animate the change, while a new list would start out in its final state.
fn update_in_place(shown: &ModelRc<VmView>, vms: &[VmView]) -> bool {
    let same_vms =
        shown.row_count() == vms.len() && shown.iter().zip(vms).all(|(old, new)| old.id == new.id);
    if same_vms {
        for (index, vm) in vms.iter().enumerate() {
            if shown.row_data(index).as_ref() != Some(vm) {
                shown.set_row_data(index, vm.clone());
            }
        }
    }
    same_vms
}

/// Asks for an ISO through the desktop's own file dialog and puts the path into the form.
fn pick_iso(ui: &AppWindow) {
    let dialog = rfd::AsyncFileDialog::new()
        .set_title("Choose an ISO image")
        .add_filter("ISO images", &["iso", "ISO"])
        .add_filter("All files", &["*"])
        .set_parent(&ui.window().window_handle());
    let ui = ui.as_weak();
    let task = async move {
        let picked = dialog.pick_file().await;
        if let (Some(file), Some(ui)) = (picked, ui.upgrade()) {
            let mut form = ui.get_form();
            form.iso_path = file.path().to_string_lossy().as_ref().into();
            ui.set_form(form);
        }
    };
    // This only fails when no event loop is running, and then there was no click to react to.
    let _ = slint::spawn_local(task);
}

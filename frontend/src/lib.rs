//! MirageVM's desktop UI.
//!
//! The window lives in `ui/*.slint`. This crate wires it up: it validates what's typed into forms, reads
//! the host's limits, opens the file picker, applies the settings, and turns clicks into
//! [`backend::Request`]s. It never runs a VM or touches disk images itself; that belongs to `vm-core`.

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;

use slint::{Color, ComponentHandle, Model, ModelRc, PlatformError, SharedString, VecModel};

pub mod backend;
pub mod chart;
mod clock;
pub mod console;
mod fonts;
pub mod guest;
pub mod host;
pub mod new_vm;
pub mod settings;
pub mod theme;

slint::include_modules!();

use backend::{Backend, Handler, Request};
use host::Host;
use settings::Settings;

/// Creates the window for this backend, or one that says why there isn't any.
pub fn build(backend: Result<Backend, String>) -> Result<AppWindow, PlatformError> {
    let handler = backend.as_ref().ok().map(Backend::handler);
    let ui = build_on(Host::detect(), handler)?;
    use_settings(&ui, settings::path(), theme::desktop_accent);
    match backend {
        Ok(backend) => backend.attach(&ui),
        Err(problem) => ui.set_backend_problem(problem.into()),
    }
    Ok(ui)
}

/// The window on its own, with the host's limits given instead of detected, and in the neutral theme
/// until [`use_settings`] is called. Without a handler it opens in its "no backend" state.
pub fn build_on(host: Host, handler: Option<Handler>) -> Result<AppWindow, PlatformError> {
    let ui = AppWindow::new()?;
    ui.set_connected(handler.is_some());
    ui.set_host_cores(host.cores as i32);
    ui.set_host_memory_mib(host.memory_mib as i32);
    ui.set_pending(backend::pending());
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
    ui.on_validate_form({
        let ui = ui.as_weak();
        move |form| {
            let taken = names(&ui.unwrap(), None);
            let result = new_vm::validate(&form, host, &taken);
            result.err().unwrap_or_default()
        }
    });
    ui.on_browse_iso({
        let ui = ui.as_weak();
        move || pick_iso(&ui.unwrap(), AppWindow::get_form, AppWindow::set_form)
    });

    let send: Rc<Handler> = Rc::new(handler.unwrap_or_else(|| Box::new(|_, _| {})));
    ui.on_create_vm({
        let (ui, send) = (ui.as_weak(), send.clone());
        move || {
            let ui = ui.unwrap();
            if let Ok(vm) = new_vm::validate(&ui.get_form(), host, &names(&ui, None)) {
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
    ui.on_clear_console(forward(Request::ClearConsole));
    ui.on_console_text(|lines| console::plain_text(lines.iter()).into());

    use_hardware_form(&ui, host, send);
    use_filter(&ui);
    Ok(ui)
}

/// Wires up the Hardware tab, which edits the selected VM.
fn use_hardware_form(ui: &AppWindow, host: Host, send: Rc<Handler>) {
    let changes = move |ui: &AppWindow, form: &NewVmForm, vm: &VmView| {
        new_vm::changes(form, vm, host, &names(ui, Some(&vm.id)))
    };
    ui.on_reset_hardware({
        let ui = ui.as_weak();
        move || {
            let ui = ui.unwrap();
            let vm = selected_vm(&ui).unwrap_or_default();
            ui.set_hardware(new_vm::form_of(&vm));
        }
    });
    ui.on_hardware_errors({
        let ui = ui.as_weak();
        move |form, vm| changes(&ui.unwrap(), &form, &vm).err().unwrap_or_default()
    });
    ui.on_hardware_edited({
        let ui = ui.as_weak();
        move |form, vm| changes(&ui.unwrap(), &form, &vm) != Ok(Default::default())
    });
    ui.on_save_hardware({
        let ui = ui.as_weak();
        move || {
            let ui = ui.unwrap();
            let Some(vm) = selected_vm(&ui) else { return };
            if let Ok(changes) = changes(&ui, &ui.get_hardware(), &vm) {
                send(&ui, Request::Update(vm.id.into(), changes));
            }
        }
    });
    ui.on_browse_hardware_iso({
        let ui = ui.as_weak();
        move || {
            pick_iso(
                &ui.unwrap(),
                AppWindow::get_hardware,
                AppWindow::set_hardware,
            )
        }
    });
}

/// Wires up the search box above the list of VMs. The list itself shows `matches`, the places in `vms`
/// of those that fit, so `selected` means the same with and without a filter.
fn use_filter(ui: &AppWindow) {
    ui.on_filter_edited({
        let ui = ui.as_weak();
        move || refresh_matches(&ui.unwrap())
    });
    ui.on_match_of({
        let ui = ui.as_weak();
        move |index| {
            let position = ui.unwrap().get_matches().iter().position(|m| m == index);
            position.map_or(-1, |position| position as i32)
        }
    });
}

fn refresh_matches(ui: &AppWindow) {
    let filter = ui.get_filter().trim().to_lowercase();
    let fits = |vm: &VmView| {
        let status = ui.global::<Status>().invoke_label(vm.status);
        filter.is_empty()
            || vm.name.to_lowercase().contains(&filter)
            || status.to_lowercase().starts_with(&filter)
    };
    let vms = ui.get_vms();
    let matches: Vec<i32> = (0..)
        .zip(vms.iter())
        .filter_map(|(index, vm)| fits(&vm).then_some(index))
        .collect();
    // The rows that stay can go on animating only if the model does too.
    if !ui.get_matches().iter().eq(matches.iter().copied()) {
        ui.set_matches(ModelRc::new(VecModel::from(matches)));
    }
}

fn selected_vm(ui: &AppWindow) -> Option<VmView> {
    let index = usize::try_from(ui.get_selected()).ok()?;
    ui.get_vms().row_data(index)
}

/// The names of all VMs except for this one.
fn names(ui: &AppWindow, except: Option<&SharedString>) -> Vec<SharedString> {
    let others = ui.get_vms();
    let others = others.iter().filter(|vm| Some(&vm.id) != except);
    others.map(|vm| vm.name).collect()
}

/// Applies the settings in this file, and from then on every change made in the Settings dialog.
/// Without a file, changes last until the window closes.
pub fn use_settings(
    ui: &AppWindow,
    file: Option<PathBuf>,
    desktop_accent: impl Fn() -> Option<Color> + 'static,
) {
    let loaded = file
        .as_deref()
        .map_or(Ok(Settings::default()), settings::load);
    let saved = loaded.unwrap_or_else(|problem| {
        ui.set_settings_problem(problem.into());
        Settings::default()
    });
    let apply_accent = move |ui: &AppWindow, settings: Settings| {
        let accent = match settings.accent {
            AccentSource::System => {
                let accent = desktop_accent();
                ui.set_desktop_has_accent(accent.is_some());
                accent
            }
            AccentSource::Neutral => None,
            AccentSource::Custom => Some(settings.custom_accent),
        };
        theme::apply(ui, accent.unwrap_or(theme::NEUTRAL));
    };
    apply_accent(ui, saved);
    ui.global::<Theme>()
        .set_reduced_motion(saved.reduced_motion);

    let presets = theme::PRESETS.map(|(name, shade)| Swatch {
        name: name.into(),
        shade,
    });
    ui.set_accent_presets(ModelRc::new(VecModel::from(presets.to_vec())));
    ui.on_preset_hex(|index| theme::to_hex(theme::PRESETS[index as usize].1).into());
    ui.on_preset_of(|hex| {
        let color = theme::parse_hex(&hex);
        let preset = theme::PRESETS
            .iter()
            .position(|preset| Some(preset.1) == color);
        preset.map_or(-1, |index| index as i32)
    });
    ui.on_validate_accent(|hex| match theme::parse_hex(&hex) {
        Some(_) => SharedString::new(),
        None => "Enter six hex digits, such as #3584e4".into(),
    });

    let current = Rc::new(Cell::new(saved));
    ui.on_open_settings({
        let (ui, current) = (ui.as_weak(), current.clone());
        move || {
            let ui = ui.unwrap();
            // Drops a colour that was left unfinished last time.
            ui.set_settings(current.get().to_form());
            ui.set_dialog(Dialog::Settings);
        }
    });
    ui.on_settings_changed({
        let ui = ui.as_weak();
        move || {
            let ui = ui.unwrap();
            let old = current.get();
            let new = old.updated(&ui.get_settings());
            if new == old {
                return;
            }
            current.set(new);
            if (new.accent, new.custom_accent) != (old.accent, old.custom_accent) {
                apply_accent(&ui, new);
            }
            ui.global::<Theme>().set_reduced_motion(new.reduced_motion);
            let saved = file
                .as_deref()
                .map_or(Ok(()), |file| settings::save(file, &new));
            ui.set_settings_problem(saved.err().unwrap_or_default().into());
        }
    });
}

/// Replaces the VM list, keeping the same VM selected if it's still there.
pub fn show_vms(ui: &AppWindow, vms: Vec<VmView>) {
    let before = selected_vm(ui);
    if !update_in_place(&ui.get_vms(), &vms) {
        let old_index = ui.get_selected();
        let selected = before
            .as_ref()
            .and_then(|old| vms.iter().position(|vm| vm.id == old.id))
            // The selected VM is gone: stay at the same place in the list.
            .unwrap_or_else(|| (old_index.max(0) as usize).min(vms.len().saturating_sub(1)));
        ui.set_vms(ModelRc::new(VecModel::from(vms)));
        ui.set_selected(selected as i32);
    }
    refresh_matches(ui);
    // Usage changes all the time, but only a change of the configuration may touch what's being typed.
    let form = |vm: Option<VmView>| vm.as_ref().map(new_vm::form_of);
    if form(before) != form(selected_vm(ui)) {
        ui.invoke_reset_hardware();
    }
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

/// Asks for an ISO through the desktop's own file dialog and puts the path into a form.
fn pick_iso(ui: &AppWindow, get: fn(&AppWindow) -> NewVmForm, set: fn(&AppWindow, NewVmForm)) {
    let dialog = rfd::AsyncFileDialog::new()
        .set_title("Choose an ISO image")
        .add_filter("ISO images", &["iso", "ISO"])
        .add_filter("All files", &["*"])
        .set_parent(&ui.window().window_handle());
    let ui = ui.as_weak();
    let task = async move {
        let picked = dialog.pick_file().await;
        if let (Some(file), Some(ui)) = (picked, ui.upgrade()) {
            let mut form = get(&ui);
            form.iso_path = file.path().to_string_lossy().as_ref().into();
            set(&ui, form);
        }
    };
    // This only fails when no event loop is running, and then there was no click to react to.
    let _ = slint::spawn_local(task);
}

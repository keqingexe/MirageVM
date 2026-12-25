//! Runs the adapter in `src/backend.rs` against the real `vm-core`, in a directory of its own, and shows
//! the results in a window without a display server.

use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use slint::platform::{Platform, PlatformError, WindowAdapter};
use slint::{Model, SharedString};
use vm_ui::backend::{Backend, Handler, Request, Update, apply};
use vm_ui::host::Host;
use vm_ui::new_vm::{Changes, NewVm};
use vm_ui::{AppWindow, LineTone, VmStatus, VmView, build_on};

struct Headless(Rc<MinimalSoftwareWindow>);

impl Platform for Headless {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
        Ok(self.0.clone())
    }
}

/// A directory that's gone again after the test.
struct Dir(PathBuf);

impl Dir {
    fn new(test: &str) -> Self {
        let name = format!("miragevm-backend-{test}-{}", std::process::id());
        let dir = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct App {
    ui: AppWindow,
    updates: Receiver<Update>,
    handler: Handler,
}

impl App {
    /// Every test runs on its own thread, and Slint's platform is per thread.
    fn open(dir: &Dir) -> Self {
        let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        slint::platform::set_platform(Box::new(Headless(window))).unwrap();
        let host = Host {
            cores: 4,
            memory_mib: 8192,
        };
        let ui = build_on(host, Some(Box::new(|_, _| {}))).unwrap();
        let backend = Backend::open(Some(dir.0.clone())).unwrap();
        let handler = backend.handler();
        let (sender, updates) = mpsc::channel();
        let publish = move |update| sender.send(update).is_ok();
        apply(&ui, backend.spawn(publish).unwrap());
        Self {
            ui,
            updates,
            handler,
        }
    }

    fn send(&self, request: Request) {
        (self.handler)(&self.ui, request);
    }

    /// Shows updates as they come in, until the window looks as expected.
    fn until(&self, what: &str, expected: impl Fn(&AppWindow) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !expected(&self.ui) {
            let left = deadline.saturating_duration_since(Instant::now());
            let update = self.updates.recv_timeout(left);
            let notice = self.ui.get_notice();
            apply(
                &self.ui,
                update.unwrap_or_else(|_| panic!("never: {what} ({notice:?})")),
            );
        }
    }

    fn vms(&self) -> Vec<VmView> {
        self.ui.get_vms().iter().collect()
    }

    fn create(&self, name: &str) -> String {
        self.send(Request::Create(new_vm(name)));
        let has_it = |ui: &AppWindow| ui.get_vms().iter().any(|vm| vm.name == name);
        self.until("a new VM", has_it);
        let vm = self.vms().into_iter().find(|vm| vm.name == name);
        vm.unwrap().id.into()
    }

    fn until_status(&self, status: VmStatus) {
        self.until(&format!("{status:?}"), |ui| {
            ui.get_vms().iter().any(|vm| vm.status == status)
        });
    }
}

fn new_vm(name: &str) -> NewVm {
    NewVm {
        name: name.into(),
        cpu_cores: 2,
        memory_mib: 128,
        disk_gib: 1,
        iso_path: None,
    }
}

fn text(vm: &VmView) -> String {
    vm_ui::console::plain_text(vm.console_lines.iter())
}

fn has_notice(ui: &AppWindow) -> bool {
    !ui.get_notice().title.is_empty()
}

#[test]
fn vms_are_created_changed_and_deleted() {
    let dir = Dir::new("lifecycle");
    let app = App::open(&dir);
    assert!(app.vms().is_empty());
    app.until("the host", |ui| ui.get_host().known);
    assert!(app.ui.get_host().threads > 0 && !app.ui.get_host().kvm.is_empty());

    app.create("first");
    let id = app.create("second");
    assert_eq!(app.ui.get_selected(), 1, "a new VM is selected");
    let vm = &app.vms()[1];
    assert_eq!((vm.cpu_cores, vm.memory_mib, vm.disk_gib), (2, 128, 1));
    assert!(vm.disk_path.starts_with(&*dir.0.to_string_lossy()));
    assert_eq!(text(vm).matches("Created VM 'second'").count(), 1);

    app.send(Request::Update(
        id.clone(),
        Changes {
            name: Some("renamed".into()),
            memory_mib: Some(256),
            iso_path: Some(Some("/isos/debian.iso".into())),
            ..Default::default()
        },
    ));
    app.until("a new name", |ui| {
        ui.get_vms().iter().any(|vm| vm.name == "renamed")
    });
    let vm = &app.vms()[1];
    assert_eq!((vm.cpu_cores, vm.memory_mib), (2, 256));
    assert_eq!(vm.iso_path, "/isos/debian.iso");
    app.send(Request::Update(
        id.clone(),
        Changes {
            iso_path: Some(None),
            ..Default::default()
        },
    ));
    app.until("no ISO", |ui| {
        ui.get_vms().iter().all(|vm| vm.iso_path.is_empty())
    });

    // Another window finds them again.
    let reopened = Backend::open(Some(dir.0.clone())).unwrap();
    drop(reopened);

    app.send(Request::Delete(id));
    app.until("one VM", |ui| ui.get_vms().row_count() == 1);
    assert_eq!(app.vms()[0].name, "first");
    assert!(!has_notice(&app.ui), "{:?}", app.ui.get_notice());
}

#[test]
fn problems_are_reported_in_plain_words() {
    let dir = Dir::new("problems");
    let app = App::open(&dir);
    let id = app.create("vm");

    app.send(Request::Create(new_vm("VM")));
    app.until("a problem", has_notice);
    let notice = app.ui.get_notice();
    assert_eq!(notice.title, "Couldn't create VM");
    assert_eq!(notice.message, "There's already a VM called “VM”.");
    assert_eq!(notice.code, "VM_NAME_CONFLICT");

    app.send(Request::Pause(id.clone()));
    app.until("another problem", |ui| {
        ui.get_notice().code == "INVALID_STATE"
    });
    let notice = app.ui.get_notice();
    assert_eq!(notice.title, "Couldn't pause vm");
    assert_eq!(notice.message, "That isn't possible while it's stopped.");

    // The next thing that works out takes it off the screen.
    app.send(Request::ClearConsole(id));
    app.until("no problem", |ui| !has_notice(ui));
    assert_eq!(app.vms()[0].console_lines.row_count(), 0);

    // Someone else was faster. That's no reason to complain.
    app.send(Request::Delete("not an id".into()));
    app.create("after");
    assert!(!has_notice(&app.ui));
}

#[test]
fn a_damaged_list_of_vms_is_explained() {
    let dir = Dir::new("damaged");
    std::fs::write(dir.0.join("vms.json"), "{").unwrap();
    let problem = Backend::open(Some(dir.0.clone())).err().unwrap();
    assert!(problem.contains("vms.json"), "{problem}");
}

/// Boots `vm-core`'s built-in guest. Without KVM, checks what the window says about that instead.
#[test]
fn a_vm_runs() {
    let dir = Dir::new("runs");
    let app = App::open(&dir);
    app.until("the host", |ui| ui.get_host().known);
    let id = app.create("vm");

    app.send(Request::Start(id.clone()));
    if !app.ui.get_host().kvm_available {
        eprintln!("KVM isn't available, so this only checks the error");
        app.until("a problem", has_notice);
        assert_eq!(app.ui.get_notice().code, "KVM_UNAVAILABLE");
        return;
    }
    app.until_status(VmStatus::Running);
    app.until("serial output", |ui| {
        ui.get_vms()
            .iter()
            .any(|vm| text(&vm).contains("entering HLT"))
    });
    let vm = &app.vms()[0];
    let lines: Vec<_> = vm.console_lines.iter().collect();
    let serial = lines.iter().find(|line| line.text.starts_with("VM: vm"));
    assert_eq!(serial.unwrap().text, "VM: vm | vCPUs: 2 | RAM: 128 MB");
    let log = lines.iter().find(|line| line.text.starts_with("Opening"));
    assert_eq!(log.unwrap().lead_tone, LineTone::Info);

    app.until("usage", |ui| {
        ui.get_vms()
            .iter()
            .any(|vm| vm.serial_bytes > 0 && vm.uptime_seconds > 0)
    });
    app.until("a chart", |ui| {
        ui.get_vms()
            .iter()
            .any(|vm| vm.cpu_chart.line != SharedString::new())
    });

    // Twice, as with a double click.
    app.send(Request::Pause(id.clone()));
    app.send(Request::Pause(id.clone()));
    app.until_status(VmStatus::Paused);
    app.send(Request::Start(id.clone()));
    app.send(Request::Start(id.clone()));
    app.until_status(VmStatus::Running);
    app.send(Request::Stop(id));
    app.until_status(VmStatus::Stopped);
    assert!(!has_notice(&app.ui), "{:?}", app.ui.get_notice());
    let vm = &app.vms()[0];
    assert!(text(vm).contains("VM resumed by user request."));
    assert_eq!(vm.cpu_chart.line, "", "starts over next time");
}

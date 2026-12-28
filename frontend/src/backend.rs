//! The one place where the UI meets `vm-core`. No other file names the types in `API_SPEC.md`.
//!
//! [`connect`] opens the backend. From then on a worker thread owns it, because a call can take a while:
//! stopping a VM waits for its vCPU, and looking at the host's disks waits for the disks. The worker
//! receives a [`Request`] or a console event, does what's needed, and sends an [`Update`] to the UI
//! thread, where [`apply`] shows it.
//!
//! Console output is pushed by the backend. Usage has to be asked for, once a second and only while a VM
//! is active. With all VMs stopped the worker sleeps, except for a look at the host now and then.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};
use uuid::Uuid;
use vm_core::{
    ConsoleEvent, ConsoleStreamKind, CreateVmRequest, FramebufferSnapshot, HostResources, KeyEvent,
    KvmStatus, LogLevel, PointerEvent, UpdateVmRequest, VmError, VmManager, VmMetrics, VmState,
    VmSummary,
};

use crate::chart::{self, chart};
use crate::console::{self, Entry, Level, Source};
use crate::new_vm::{Changes, NewVm};
use crate::{
    AppWindow, ConsoleLine, Feed, HostView, Notice, Pending, Theme, VmDisplayWindow, VmStatus,
    VmView, clock, guest, show_vms,
};

/// Something the user asked for. The strings are [`crate::VmView::id`]s.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request {
    /// Also resumes a paused VM.
    Start(String),
    Pause(String),
    Stop(String),
    Delete(String),
    Create(NewVm),
    /// Only for a VM that isn't active.
    Update(String, Changes),
    ClearConsole(String),
}

/// Receives requests on the UI thread, so it must not block.
pub type Handler = Box<dyn Fn(&AppWindow, Request)>;

/// What `vm-core` accepts or stores but doesn't act on yet, or has no notion of. The Hardware tab says
/// so instead of offering controls that do nothing.
pub const PENDING: [(&str, &str); 6] = [
    (
        "Booting from the ISO or disk",
        "Both are saved with the VM. It still runs a built-in serial test instead.",
    ),
    (
        "More than one vCPU",
        "The number is saved, but only the first vCPU runs.",
    ),
    ("Network adapter", "vm-core has no network devices yet."),
    (
        "Graphics",
        "The guest's display only repeats its serial output so far.",
    ),
    (
        "Keyboard and mouse",
        "vm-core accepts input, but it doesn't reach the guest yet.",
    ),
    ("Firmware", "BIOS and UEFI aren't available yet."),
];

/// How often to ask for usage while a VM is active.
const USAGE_INTERVAL: Duration = Duration::from_secs(1);
/// How often to look at the host's memory, storage and KVM.
const HOST_INTERVAL: Duration = Duration::from_secs(15);
/// The shortest time between two updates, however fast a guest writes.
const FRAME: Duration = Duration::from_millis(16);

enum Message {
    Display(Box<dyn FnOnce(&VmManager) + Send>),
    Request(Request),
    Console(String, ConsoleEvent),
}

/// An open backend that isn't attached to a window yet.
pub struct Backend {
    manager: VmManager,
    sender: Sender<Message>,
    messages: Receiver<Message>,
}

/// Opens the backend in its default directory. The error is a message for the user.
pub fn connect() -> Result<Backend, String> {
    Backend::open(None)
}

impl Backend {
    pub fn open(data_dir: Option<PathBuf>) -> Result<Self, String> {
        let manager = VmManager::new(data_dir).map_err(|error| explain(&error))?;
        let (sender, messages) = mpsc::channel();
        Ok(Self {
            manager,
            sender,
            messages,
        })
    }

    pub fn handler(&self) -> Handler {
        let sender = self.sender.clone();
        Box::new(move |_, request| {
            // This only fails once the worker is gone, and it outlives the window.
            let _ = sender.send(Message::Request(request));
        })
    }

    /// Shows the backend's VMs in this window, and keeps it up to date for as long as it's open.
    pub fn attach(self, ui: &AppWindow) {
        attach_displays(ui, self.sender.clone());
        let weak = ui.as_weak();
        let publish = move |update| weak.upgrade_in_event_loop(|ui| apply(&ui, update)).is_ok();
        if let Some(first) = self.spawn(publish) {
            apply(ui, first);
        }
    }

    /// Starts the worker. It stops when `publish` returns false. The first update is returned, so
    /// that a new window starts out with its VMs.
    pub fn spawn(self, publish: impl Fn(Update) -> bool + Send + 'static) -> Option<Update> {
        let mut worker = Worker {
            manager: self.manager,
            sender: self.sender,
            messages: self.messages,
            vms: HashMap::new(),
            utc_offset: clock::utc_offset(),
        };
        let first = worker.report(Update::default());
        let thread = thread::Builder::new().name("mirage-backend".into());
        thread.spawn(move || worker.run(publish)).ok()?;
        Some(first)
    }
}

/// News for the window.
#[derive(Default)]
pub struct Update {
    vms: Vec<Report>,
    host: Option<(HostResources, KvmStatus)>,
    console: Vec<(String, Vec<Entry>)>,
    cleared: Vec<String>,
    notice: Option<Notice>,
    /// The VM to select, because it was just created.
    select: Option<String>,
    started: Vec<String>,
    utc_offset: i64,
}

/// Everything about one VM except its console.
struct Report {
    summary: VmSummary,
    /// Only while it's active.
    metrics: Option<VmMetrics>,
    cpu: Vec<f32>,
    memory: Vec<f32>,
}

/// What the worker remembers about a VM.
struct Watched {
    /// The newest event that was already in the console when the worker started to listen.
    known_seq: u64,
    state: VmState,
    /// The last minute, from 0 to 1.
    cpu: VecDeque<f32>,
    memory: VecDeque<f32>,
}

struct Worker {
    manager: VmManager,
    sender: Sender<Message>,
    messages: Receiver<Message>,
    vms: HashMap<String, Watched>,
    utc_offset: i64,
}

impl Worker {
    fn run(mut self, publish: impl Fn(Update) -> bool) {
        let mut next_usage = Instant::now();
        let mut next_host = Instant::now();
        loop {
            let is_active = |vm: &Watched| matches!(vm.state, VmState::Running | VmState::Paused);
            let wake = if self.vms.values().any(is_active) {
                next_usage.min(next_host)
            } else {
                next_host
            };
            let wait = wake.saturating_duration_since(Instant::now());
            let mut update = Update::default();
            match self.messages.recv_timeout(wait) {
                // Display traffic must not rebuild the VM list and charts at 30 Hz.
                Ok(Message::Display(task)) if Instant::now() < wake => {
                    task(&self.manager);
                    continue;
                }
                Ok(message) => {
                    self.handle(message, &mut update);
                    // Whatever else is waiting goes into the same update.
                    while let Ok(message) = self.messages.try_recv() {
                        self.handle(message, &mut update);
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            let now = Instant::now();
            if now >= next_usage {
                next_usage = now + USAGE_INTERVAL;
                self.sample();
            }
            if now >= next_host {
                next_host = now + HOST_INTERVAL;
                update.host = Some((self.manager.host_resources(), self.manager.check_kvm()));
            }
            if !publish(self.report(update)) {
                return;
            }
            thread::sleep(FRAME);
        }
    }

    fn handle(&mut self, message: Message, update: &mut Update) {
        match message {
            Message::Display(task) => task(&self.manager),
            Message::Console(id, event) => {
                // Without an entry it's the last words of a VM that was deleted.
                if self.vms.get(&id).is_some_and(|vm| event.seq > vm.known_seq) {
                    let entry = self.entry(event);
                    push_console(update, id, [entry]);
                }
            }
            Message::Request(request) => {
                match self.carry_out(request, update) {
                    Some(notice) => update.notice = Some(notice),
                    // A request that works out takes the last problem off the screen.
                    None => drop(update.notice.get_or_insert_default()),
                }
            }
        }
    }

    /// Returns what to tell the user if it didn't work.
    fn carry_out(&mut self, request: Request, update: &mut Update) -> Option<Notice> {
        let manager = &self.manager;
        let (action, name, result) = match request {
            Request::Create(vm) => {
                let result = manager.create_vm(CreateVmRequest {
                    name: vm.name.clone(),
                    vcpu_count: vm.cpu_cores,
                    memory_mb: vm.memory_mib.into(),
                    disk_size_gb: vm.disk_gib.into(),
                    iso_path: vm.iso_path.map(|path| path.to_string_lossy().into_owned()),
                });
                let result = result.map(|vm| update.select = Some(vm.config.id.to_string()));
                ("create", vm.name, result)
            }
            Request::Start(id) => {
                let vm = self.find(&id)?;
                let result = manager.start_vm(vm.config.id).map(drop);
                if result.is_ok() && vm.state != VmState::Paused {
                    update.started.push(id);
                }
                let action = if vm.state == VmState::Paused {
                    "resume"
                } else {
                    "start"
                };
                (
                    action,
                    vm.config.name,
                    unless_already(VmState::Running, result),
                )
            }
            Request::Pause(id) => {
                let vm = self.find(&id)?;
                let result = manager.pause_vm(vm.config.id).map(drop);
                (
                    "pause",
                    vm.config.name,
                    unless_already(VmState::Paused, result),
                )
            }
            Request::Stop(id) => {
                let vm = self.find(&id)?;
                (
                    "stop",
                    vm.config.name,
                    manager.stop_vm(vm.config.id).map(drop),
                )
            }
            Request::Delete(id) => {
                let vm = self.find(&id)?;
                ("delete", vm.config.name, manager.delete_vm(vm.config.id))
            }
            Request::Update(id, changes) => {
                let vm = self.find(&id)?;
                let result = manager.update_vm(
                    vm.config.id,
                    UpdateVmRequest {
                        name: changes.name,
                        vcpu_count: changes.cpu_cores,
                        memory_mb: changes.memory_mib.map(u64::from),
                        disk_size_gb: changes.disk_gib.map(u64::from),
                        // An empty path detaches the ISO.
                        iso_path: changes.iso_path.map(|path| {
                            path.map_or(String::new(), |path| path.to_string_lossy().into_owned())
                        }),
                    },
                );
                ("change", vm.config.name, result.map(drop))
            }
            Request::ClearConsole(id) => {
                let vm = self.find(&id)?;
                let result = manager.clear_console(vm.config.id);
                if result.is_ok() {
                    update.console.retain(|(other, _)| *other != id);
                    update.cleared.push(id);
                }
                ("clear the console of", vm.config.name, result)
            }
        };
        let error = result.err()?;
        let hint = match error {
            VmError::KvmUnavailable(_) => manager.check_kvm().hint,
            _ => None,
        };
        Some(Notice {
            title: slint::format!("Couldn't {action} {name}"),
            message: explain(&error).into(),
            hint: plain(hint).into(),
            code: error.code().into(),
        })
    }

    /// `None` if the VM is gone, and then there's nothing left to do to it.
    fn find(&self, id: &str) -> Option<VmSummary> {
        self.manager.get_vm(Uuid::parse_str(id).ok()?).ok()
    }

    /// Adds the present state of every VM to the update.
    fn report(&mut self, mut update: Update) -> Update {
        let summaries = self.manager.list_vms();
        let ids: Vec<String> = summaries
            .iter()
            .map(|vm| vm.config.id.to_string())
            .collect();
        self.vms.retain(|id, _| ids.contains(id));
        update.utc_offset = self.utc_offset;
        for (id, summary) in ids.into_iter().zip(summaries) {
            if !self.vms.contains_key(&id) {
                self.listen(&id, &summary, &mut update);
            }
            let Some(vm) = self.vms.get_mut(&id) else {
                continue;
            };
            if summary.state == VmState::Error && vm.state != VmState::Error {
                update.notice = Some(Notice {
                    title: slint::format!("{} ran into an error", summary.config.name),
                    message: summary.last_error.clone().unwrap_or_default().into(),
                    hint: SharedString::new(),
                    code: "HYPERVISOR_ERROR".into(),
                });
            }
            vm.state = summary.state;
            let is_active = matches!(summary.state, VmState::Running | VmState::Paused);
            if !is_active {
                vm.cpu.clear();
                vm.memory.clear();
            }
            let metrics = is_active.then(|| self.manager.vm_metrics(summary.config.id).ok());
            update.vms.push(Report {
                metrics: metrics.flatten(),
                cpu: vm.cpu.iter().copied().collect(),
                memory: vm.memory.iter().copied().collect(),
                summary,
            });
        }
        update
    }

    /// Follows the console of a VM that's new to the worker.
    fn listen(&mut self, id: &str, summary: &VmSummary, update: &mut Update) {
        let vm_id = summary.config.id;
        // In this order nothing gets lost in between. What arrives twice has a known number.
        let live = self.manager.subscribe_console(vm_id);
        let past = self.manager.get_console_events(vm_id, None, None);
        let past = past.unwrap_or_default();
        let watched = Watched {
            known_seq: past.last().map_or(0, |event| event.seq),
            state: summary.state,
            cpu: VecDeque::new(),
            memory: VecDeque::new(),
        };
        self.vms.insert(id.into(), watched);
        let past: Vec<Entry> = past.into_iter().map(|event| self.entry(event)).collect();
        push_console(update, id.into(), past);

        let Ok(live) = live else { return };
        let (id, sender) = (id.to_owned(), self.sender.clone());
        // Sleeps until there's output, and ends when the VM is deleted.
        let thread = thread::Builder::new().name("mirage-console".into());
        let _ = thread.spawn(move || {
            for event in live {
                if sender.send(Message::Console(id.clone(), event)).is_err() {
                    return;
                }
            }
        });
    }

    /// Adds the present usage of every running VM to its charts.
    fn sample(&mut self) {
        for summary in self.manager.list_vms() {
            let id = summary.config.id;
            let Some(vm) = self.vms.get_mut(&id.to_string()) else {
                continue;
            };
            if summary.state != VmState::Running {
                continue;
            }
            if let Ok(metrics) = self.manager.vm_metrics(id) {
                push_sample(&mut vm.cpu, cpu_share(&metrics));
                push_sample(&mut vm.memory, memory_share(&metrics));
            }
        }
    }

    fn entry(&self, event: ConsoleEvent) -> Entry {
        let source = match (event.kind, event.level) {
            (ConsoleStreamKind::Serial, _) => Source::Serial,
            (ConsoleStreamKind::SystemLog, level) => Source::Log(match level {
                Some(LogLevel::Debug) => Level::Debug,
                Some(LogLevel::Info) | None => Level::Info,
                Some(LogLevel::Warn) => Level::Warning,
                Some(LogLevel::Error) => Level::Error,
            }),
        };
        Entry {
            time: clock::time_of_day(event.timestamp.timestamp(), self.utc_offset),
            source,
            text: event.data,
        }
    }
}

fn push_console(update: &mut Update, id: String, entries: impl IntoIterator<Item = Entry>) {
    match update.console.iter_mut().find(|(other, _)| *other == id) {
        Some((_, known)) => known.extend(entries),
        None => update.console.push((id, entries.into_iter().collect())),
    }
}

fn push_sample(samples: &mut VecDeque<f32>, sample: f32) {
    samples.push_back(sample);
    if samples.len() > chart::SAMPLES {
        samples.pop_front();
    }
}

/// From 0 to 1. The backend counts 100% for each vCPU.
fn cpu_share(metrics: &VmMetrics) -> f32 {
    metrics.estimated_cpu_usage_percent / 100.0 / metrics.vcpu_count.max(1) as f32
}

fn memory_share(metrics: &VmMetrics) -> f32 {
    metrics.estimated_memory_used_mb as f32 / metrics.allocated_memory_mb.max(1) as f32
}

/// A second click on Start, before the window has caught up, isn't worth an error.
fn unless_already(wanted: VmState, result: Result<(), VmError>) -> Result<(), VmError> {
    match result {
        Err(VmError::InvalidState { current_state, .. }) if current_state == wanted.to_string() => {
            Ok(())
        }
        other => other,
    }
}

/// `vm-core`'s own messages contain ids and field names, which mean nothing to the user.
fn explain(error: &VmError) -> String {
    match error {
        VmError::VmNotFound(_) => "This VM doesn't exist any more.".into(),
        VmError::VmNameConflict(name) => format!("There's already a VM called “{name}”."),
        VmError::InvalidState { current_state, .. } => {
            format!(
                "That isn't possible while it's {}.",
                current_state.to_lowercase()
            )
        }
        VmError::KvmUnavailable(reason) => format!("KVM isn't available: {reason}."),
        VmError::InvalidConfig(reason) | VmError::Hypervisor(reason) | VmError::Storage(reason) => {
            reason.clone()
        }
        VmError::Io(error) => error.to_string(),
        VmError::Serialization(error) => format!("The list of VMs (vms.json) is damaged: {error}"),
    }
}

/// The backend's hints mark commands with backticks, as in Markdown.
fn plain(hint: Option<String>) -> String {
    hint.unwrap_or_default().replace('`', "")
}

/// Shows an update. Runs on the UI thread.
pub fn apply(ui: &AppWindow, update: Update) {
    let shown = ui.get_vms();
    let vms = update.vms.into_iter().map(|report| {
        let id = report.summary.config.id.to_string();
        // A console stays the same model for as long as its VM exists, and lines are added to it.
        let lines = shown.iter().find(|vm| vm.id == id.as_str());
        let lines = lines.map_or_else(
            || ModelRc::new(VecModel::<ConsoleLine>::default()),
            |vm| vm.console_lines,
        );
        view(report, id, lines, update.utc_offset)
    });
    show_vms(ui, vms.collect());
    ui.invoke_sync_displays();
    for id in update.started {
        ui.invoke_display_vm(id.into());
    }

    let console_of = |id: &str| {
        let vm = ui.get_vms().iter().find(|vm| vm.id == id);
        vm.map(|vm| vm.console_lines)
    };
    let edit = |id: &str, change: &dyn Fn(&VecModel<ConsoleLine>)| {
        let lines = console_of(id);
        let lines = lines
            .as_ref()
            .and_then(|lines| lines.as_any().downcast_ref());
        if let Some(lines) = lines {
            change(lines);
        }
    };
    for id in &update.cleared {
        edit(id, &|lines| lines.set_vec([]));
    }
    for (id, entries) in &update.console {
        edit(id, &|lines| console::append(lines, entries.clone()));
    }

    if let Some(id) = update.select
        && let Some(index) = ui.get_vms().iter().position(|vm| vm.id == id.as_str())
    {
        ui.invoke_reveal(index as i32);
    }
    if let Some((host, kvm)) = update.host {
        ui.set_host(host_view(host, kvm));
    }
    if let Some(notice) = update.notice {
        ui.set_notice(notice);
    }
}

fn view(report: Report, id: String, lines: ModelRc<ConsoleLine>, utc_offset: i64) -> VmView {
    let Report {
        summary, metrics, ..
    } = report;
    let config = summary.config;
    let shift = Duration::from_secs(utc_offset.unsigned_abs());
    let created = if utc_offset < 0 {
        config.created_at - shift
    } else {
        config.created_at + shift
    };
    let iso_path = config.iso_path.unwrap_or_default();
    let metric = |get: fn(&VmMetrics) -> u64| to_int(metrics.as_ref().map_or(0, get));
    VmView {
        id: id.into(),
        guest: guest::guess(&config.name, &iso_path),
        name: config.name.into(),
        status: match summary.state {
            VmState::Stopped => VmStatus::Stopped,
            VmState::Running => VmStatus::Running,
            VmState::Paused => VmStatus::Paused,
            VmState::Error => VmStatus::Error,
        },
        problem: summary.last_error.unwrap_or_default().into(),
        cpu_cores: to_int(config.vcpu_count.into()),
        memory_mib: to_int(config.memory_mb),
        disk_gib: to_int(config.disk_size_gb),
        disk_path: config.disk_path.to_string_lossy().as_ref().into(),
        iso_path: iso_path.into(),
        created: slint::format!("{}", created.format("%-d %b %Y, %H:%M")),
        usage: if metrics.is_some() {
            Feed::Live
        } else {
            Feed::Waiting
        },
        cpu_percent: metrics.as_ref().map_or(0.0, cpu_share) * 100.0,
        cpu_chart: chart(&report.cpu),
        memory_used_mib: metric(|metrics| metrics.estimated_memory_used_mb),
        memory_chart: chart(&report.memory),
        uptime_seconds: metric(|metrics| metrics.uptime_seconds),
        serial_bytes: metric(|metrics| metrics.serial_bytes_emitted),
        io_exits: metric(|metrics| metrics.io_exits),
        console: Feed::Live,
        console_lines: lines,
    }
}

fn host_view(host: HostResources, kvm: KvmStatus) -> HostView {
    let extension = match kvm.cpu_virtualization_flag.as_deref() {
        Some("vmx") => " · Intel VT-x",
        Some("svm") => " · AMD-V",
        _ => "",
    };
    HostView {
        known: true,
        system: host.os_version.into(),
        kernel: host.kernel_version.into(),
        processor: host.cpu_brand.into(),
        threads: to_int(host.cpu_logical_cores as u64),
        // `vm-core` runs in this process, so this is what it was built for too.
        architecture: std::env::consts::ARCH.into(),
        memory_used_mib: to_int(host.memory_used_mb),
        memory_total_mib: to_int(host.memory_total_mb),
        disk_free_gib: to_int(host.disk_available_gb),
        disk_total_gib: to_int(host.disk_total_gb),
        kvm_available: kvm.available,
        kvm: match kvm.api_version {
            Some(version) if kvm.available => slint::format!("API {version}{extension}"),
            _ => kvm.error_message.unwrap_or_default().into(),
        },
        kvm_hint: plain(kvm.hint).into(),
    }
}

/// Slint only has 32-bit integers.
fn to_int(value: u64) -> i32 {
    i32::try_from(value).unwrap_or(i32::MAX)
}

/// What the Hardware tab lists as not available yet.
pub fn pending() -> ModelRc<Pending> {
    let pending = PENDING.map(|(name, note)| Pending {
        name: name.into(),
        note: note.into(),
    });
    ModelRc::new(VecModel::from(pending.to_vec()))
}

struct Display {
    window: VmDisplayWindow,
    _timer: slint::Timer,
}

fn active_vm(ui: &AppWindow, id: &str) -> Option<VmView> {
    ui.get_vms()
        .iter()
        .find(|vm| vm.id == id && matches!(vm.status, VmStatus::Running | VmStatus::Paused))
}

fn window_error(ui: &AppWindow, error: slint::PlatformError) {
    ui.set_notice(Notice {
        title: "VM display unavailable".into(),
        message: error.to_string().into(),
        ..Default::default()
    });
}

fn attach_displays(ui: &AppWindow, sender: Sender<Message>) {
    let displays = Rc::new(RefCell::new(HashMap::<SharedString, Display>::new()));
    let open = displays.clone();
    let app = ui.as_weak();
    ui.on_sync_displays(move || {
        let Some(ui) = app.upgrade() else { return };
        open.borrow_mut().retain(|id, display| {
            if let Some(vm) = active_vm(&ui, id) {
                display.window.set_status(vm.status);
                true
            } else {
                if let Err(error) = display.window.hide() {
                    window_error(&ui, error);
                }
                false
            }
        });
    });

    let app = ui.as_weak();
    ui.on_display_vm(move |id| {
        let Some(ui) = app.upgrade() else { return };
        let Some(vm) = active_vm(&ui, &id) else {
            return;
        };
        if let Some(display) = displays.borrow().get(&id) {
            let window = &display.window;
            window.window().set_minimized(false);
            // Remap the same native window to request activation from the compositor.
            if let Err(error) = window.hide().and_then(|_| window.show()) {
                window_error(&ui, error);
            }
            return;
        }
        let Ok(vm_id) = Uuid::parse_str(&id) else {
            return;
        };
        let display = match Display::new(&ui, vm_id, vm, sender.clone()) {
            Ok(display) => display,
            Err(error) => return window_error(&ui, error),
        };
        let registry = Rc::downgrade(&displays);
        let key = id.clone();
        display.window.window().on_close_requested(move || {
            if let Some(open) = registry.upgrade() {
                open.borrow_mut().remove(&key);
            }
            slint::CloseRequestResponse::HideWindow
        });
        displays.borrow_mut().insert(id, display);
    });
}

fn display_error(error: VmError) -> Notice {
    Notice {
        title: "VM display error".into(),
        message: explain(&error).into(),
        code: error.code().into(),
        ..Default::default()
    }
}

fn send_input(
    sender: &Sender<Message>,
    window: &slint::Weak<VmDisplayWindow>,
    send: impl FnOnce(&VmManager) -> Result<(), VmError> + Send + 'static,
) {
    let target = window.clone();
    let task = Message::Display(Box::new(move |manager| {
        if let Err(error) = send(manager) {
            let _ =
                target.upgrade_in_event_loop(move |window| window.set_notice(display_error(error)));
        }
    }));
    if sender.send(task).is_err()
        && let Some(window) = window.upgrade()
    {
        window.set_notice(disconnected());
    }
}

fn disconnected() -> Notice {
    Notice {
        title: "VM display disconnected".into(),
        message: "The backend worker stopped.".into(),
        ..Default::default()
    }
}

impl Display {
    fn new(
        ui: &AppWindow,
        id: Uuid,
        vm: VmView,
        sender: Sender<Message>,
    ) -> Result<Self, slint::PlatformError> {
        let window = VmDisplayWindow::new()?;
        window.set_vm_name(vm.name);
        window.set_status(vm.status);
        let source = ui.global::<Theme>();
        let theme = window.global::<Theme>();
        theme.set_reduced_motion(source.get_reduced_motion());
        theme.set_surface_base(source.get_surface_base());
        theme.set_surface_console(source.get_surface_console());
        theme.set_surface_interactive(source.get_surface_interactive());
        theme.set_surface_overlay(source.get_surface_overlay());
        theme.set_accent_primary(source.get_accent_primary());

        let app = ui.as_weak();
        let weak = window.as_weak();
        window.on_toggle_pause(move || {
            if let (Some(ui), Some(window)) = (app.upgrade(), weak.upgrade()) {
                if window.get_status() == VmStatus::Paused {
                    ui.invoke_start_vm(id.to_string().into());
                } else {
                    ui.invoke_pause_vm(id.to_string().into());
                }
            }
        });
        let app = ui.as_weak();
        window.on_stop(move || {
            if let Some(ui) = app.upgrade() {
                ui.invoke_stop_vm(id.to_string().into());
            }
        });
        let weak = window.as_weak();
        let keys = sender.clone();
        window.on_send_key(move |text, pressed| {
            let event = KeyEvent {
                text: text.into(),
                pressed,
            };
            send_input(&keys, &weak, move |manager| {
                manager.send_key_event(id, event)
            });
        });

        let weak = window.as_weak();
        let pointer = sender.clone();
        window.on_send_pointer(move |x, y, w, h, buttons| {
            let Some(window) = weak.upgrade() else { return };
            let size = window.get_frame().size();
            if let Some((x, y)) = map_pointer(x, y, w, h, size.width, size.height) {
                let event = PointerEvent {
                    x,
                    y,
                    buttons: buttons as u8,
                };
                send_input(&pointer, &weak, move |manager| {
                    manager.send_pointer_event(id, event)
                });
            }
        });

        window.show()?;
        let timer = slint::Timer::default();
        let weak = window.as_weak();
        let (reply, frames) = mpsc::channel();
        let mut pending = false;
        let mut revision = None;
        timer.start(
            slint::TimerMode::Repeated,
            Duration::from_millis(33),
            move || {
                let Some(window) = weak.upgrade() else { return };
                if window.window().is_minimized() || !window.window().is_visible() {
                    return;
                }
                if pending {
                    let Ok(result) = frames.try_recv() else {
                        return;
                    };
                    match result {
                        Ok(Some(fb)) => upload_frame(&window, &mut revision, fb),
                        Ok(None) => {
                            if revision.take().is_some() {
                                window.set_frame(Default::default());
                            }
                        }
                        Err(error) => window.set_notice(display_error(error)),
                    }
                }
                let reply = reply.clone();
                pending = sender
                    .send(Message::Display(Box::new(move |manager| {
                        let _ = reply.send(manager.vm_framebuffer(id));
                    })))
                    .is_ok();
                if !pending {
                    window.set_notice(disconnected());
                }
            },
        );
        Ok(Self {
            window,
            _timer: timer,
        })
    }
}

fn upload_frame(window: &VmDisplayWindow, revision: &mut Option<u64>, fb: FramebufferSnapshot) {
    if !new_revision(revision, fb.revision) {
        return;
    }
    let buf = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(
        &fb.rgba, fb.width, fb.height,
    );
    window.set_frame(slint::Image::from_rgba8(buf));
}

fn new_revision(last: &mut Option<u64>, next: u64) -> bool {
    last.replace(next) != Some(next)
}

// Invert centered image-fit: contain, including the two margins on the unused axis.
fn map_pointer(x: f32, y: f32, w: f32, h: f32, width: u32, height: u32) -> Option<(u32, u32)> {
    if w <= 0. || h <= 0. || width == 0 || height == 0 {
        return None;
    }
    let scale = (w / width as f32).min(h / height as f32);
    let pixel = |pos: f32, extent: f32, count: u32| {
        let margin = (extent - count as f32 * scale) / 2.;
        (((pos - margin) / scale) as u32).min(count - 1)
    };
    Some((pixel(x, w, width), pixel(y, h, height)))
}

#[cfg(test)]
mod display_tests {
    use super::*;

    #[test]
    fn centered_contain_clamps_bars_and_drag_outside() {
        assert_eq!(
            map_pointer(240., 100., 1000., 400., 640, 400),
            Some((60, 100))
        );
        assert_eq!(
            map_pointer(10., 500., 1000., 400., 640, 400),
            Some((0, 399))
        );
        assert_eq!(
            map_pointer(640., 300., 1280., 1000., 640, 400),
            Some((320, 100))
        );
        assert_eq!(
            map_pointer(1280., 20., 1280., 1000., 640, 400),
            Some((639, 0))
        );
        assert_eq!(map_pointer(0., 0., 0., 400., 640, 400), None);
        assert_eq!(map_pointer(0., 0., 640., 400., 0, 0), None);
    }

    #[test]
    fn upload_first_even_zero_then_only_changes() {
        let mut last = None;
        assert!(new_revision(&mut last, 0));
        assert!(!new_revision(&mut last, 0));
        assert!(new_revision(&mut last, 9));
        assert!(!new_revision(&mut last, 9));
        assert!(new_revision(&mut last, 1));
    }
}

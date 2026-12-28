//! Drives the real window with key presses, without a display server.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use slint::platform::{
    Clipboard, Key, Platform, PlatformError, PointerEventButton, WindowAdapter, WindowEvent,
};
use slint::{
    Color, ComponentHandle, LogicalPosition, Model, ModelRc, PhysicalSize, Rgb8Pixel, SharedString,
    VecModel,
};
use vm_ui::backend::{Handler, Request};
use vm_ui::chart::chart;
use vm_ui::host::Host;
use vm_ui::new_vm::{Changes, NewVm};
use vm_ui::settings::{self, Settings};
use vm_ui::{
    AccentSource, AppWindow, ConsoleLine, Dialog, Feed, HostView, Notice, Tab, Theme, VmStatus,
    VmView, build_on, show_vms, theme, use_settings,
};

const SIZE: PhysicalSize = PhysicalSize {
    width: 1180,
    height: 780,
};
const HOST: Host = Host {
    cores: 4,
    memory_mib: 8192,
};

/// More than the longest animation in `ui/theme.slint`, in milliseconds.
const SETTLED: u64 = 300;

struct Headless {
    window: Rc<MinimalSoftwareWindow>,
    clock: Rc<Cell<Duration>>,
    clipboard: Rc<RefCell<String>>,
}

impl Platform for Headless {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
        Ok(self.window.clone())
    }

    /// Time only passes when a test says so, which makes animations reproducible.
    fn duration_since_start(&self) -> Duration {
        self.clock.get()
    }

    fn set_clipboard_text(&self, text: &str, clipboard: Clipboard) {
        if clipboard == Clipboard::DefaultClipboard {
            self.clipboard.replace(text.into());
        }
    }
}

/// What the window looked like at one moment.
struct Frame(Vec<Rgb8Pixel>);

impl Frame {
    /// The colours in one row of pixels.
    fn row(&self, y: usize, xs: std::ops::Range<usize>) -> &[Rgb8Pixel] {
        let start = y * SIZE.width as usize;
        &self.0[start + xs.start..start + xs.end]
    }

    /// From 0 to 255. The colours looked at are greys, so one channel tells enough.
    fn brightness(&self, x: usize, y: usize) -> u8 {
        self.row(y, x..x + 1)[0].g
    }

    /// How bright the VM's name above its details is.
    fn headline(&self) -> u8 {
        let pixels = (20..50).flat_map(|y| self.row(y, 352..460));
        pixels.map(|pixel| pixel.g).max().unwrap()
    }

    /// How many pixels wide the longest run of this colour in the cards at the top is.
    fn widest(&self, fill: Color) -> usize {
        let filled = |p: &&Rgb8Pixel| (p.r, p.g, p.b) == (fill.red(), fill.green(), fill.blue());
        let widths = (200..340).map(|y| self.row(y, 288..1160).iter().filter(filled).count());
        widths.max().unwrap()
    }
}

struct App {
    ui: AppWindow,
    window: Rc<MinimalSoftwareWindow>,
    clock: Rc<Cell<Duration>>,
    clipboard: Rc<RefCell<String>>,
    requests: Rc<RefCell<Vec<Request>>>,
}

impl App {
    /// Every test runs on its own thread, and Slint's platform is per thread.
    fn start(connected: bool) -> Self {
        let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        let clock = Rc::new(Cell::new(Duration::ZERO));
        let clipboard = Rc::new(RefCell::new(String::new()));
        let platform = Headless {
            window: window.clone(),
            clock: clock.clone(),
            clipboard: clipboard.clone(),
        };
        slint::platform::set_platform(Box::new(platform)).unwrap();
        let requests = Rc::new(RefCell::new(Vec::new()));
        let log = requests.clone();
        let handler: Handler = Box::new(move |_, request| log.borrow_mut().push(request));
        let ui = build_on(HOST, connected.then_some(handler)).unwrap();
        ui.show().unwrap();
        window.set_size(SIZE);
        window.dispatch_event(WindowEvent::WindowActiveChanged(true));
        let app = Self {
            ui,
            window,
            clock,
            clipboard,
            requests,
        };
        app.draw();
        app
    }

    fn with_vms(vms: Vec<VmView>) -> Self {
        let app = Self::start(true);
        show_vms(&app.ui, vms);
        app.draw();
        app
    }

    /// Lets some milliseconds pass, then draws the window.
    fn frame(&self, milliseconds: u64) -> Frame {
        let now = self.clock.get() + Duration::from_millis(milliseconds);
        self.clock.set(now);
        slint::platform::update_timers_and_animations();
        let mut pixels = vec![Rgb8Pixel::default(); (SIZE.width * SIZE.height) as usize];
        self.window.request_redraw();
        self.window.draw_if_needed(|renderer| {
            renderer.render(&mut pixels, SIZE.width as usize);
        });
        Frame(pixels)
    }

    /// Draws the window once every animation is over.
    fn draw(&self) -> Frame {
        // Dialogs come into being, and start to fade in, when the window is drawn.
        self.frame(0);
        self.frame(SETTLED)
    }

    /// A key press after which no time has passed yet.
    fn tap(&self, key: impl Into<SharedString>) {
        let text = key.into();
        self.window
            .dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        self.window
            .dispatch_event(WindowEvent::KeyReleased { text });
    }

    fn press(&self, key: impl Into<SharedString>) {
        self.tap(key);
        self.draw();
    }

    fn tab(&self, times: usize) {
        (0..times).for_each(|_| self.press(Key::Tab));
    }

    fn type_text(&self, text: &str) {
        text.chars().for_each(|c| self.press(c));
    }

    fn point(&self, (x, y): (f32, f32)) {
        let position = LogicalPosition::new(x, y);
        self.window
            .dispatch_event(WindowEvent::PointerMoved { position });
    }

    fn mouse_down(&self, (x, y): (f32, f32)) {
        self.window.dispatch_event(WindowEvent::PointerPressed {
            position: LogicalPosition::new(x, y),
            button: PointerEventButton::Left,
        });
    }

    fn mouse_up(&self, (x, y): (f32, f32)) {
        self.window.dispatch_event(WindowEvent::PointerReleased {
            position: LogicalPosition::new(x, y),
            button: PointerEventButton::Left,
        });
    }

    /// Presses at `from`, moves to `to` and releases there.
    fn drag(&self, from: (f32, f32), to: (f32, f32)) {
        self.point(from);
        self.mouse_down(from);
        self.point(to);
        self.mouse_up(to);
        self.draw();
    }

    fn click(&self, x: f32, y: f32) {
        self.drag((x, y), (x, y));
    }

    fn take_requests(&self) -> Vec<Request> {
        self.requests.take()
    }
}

fn vm(name: &str, status: VmStatus) -> VmView {
    VmView {
        id: name.into(),
        name: name.into(),
        status,
        ..Default::default()
    }
}

/// Tab stops before the toolbar: "New VM", the filter, then the VM list.
const TOOLBAR: usize = 3;
/// In the middle of the first row in the list of VMs. The next one is 52 pixels below.
const FIRST_ROW: (f32, f32) = (140.0, 158.0);
const SECOND_ROW: (f32, f32) = (140.0, 210.0);
const NEW_VM_BUTTON: (f32, f32) = (206.0, 30.0);

#[test]
fn creates_a_vm_from_the_keyboard() {
    let app = App::start(true);
    app.tab(1);
    app.press(" ");
    assert_eq!(app.ui.get_dialog(), Dialog::NewVm);

    // The name field has focus already. Next is the core count, where the arrow keys step.
    app.type_text("debian");
    app.tab(1);
    app.press(Key::UpArrow);
    app.press(Key::Return);

    assert_eq!(app.ui.get_dialog(), Dialog::None);
    let expected = NewVm {
        name: "debian".into(),
        cpu_cores: 3,
        memory_mib: 4096,
        disk_gib: 32,
        iso_path: None,
    };
    assert_eq!(app.take_requests(), [Request::Create(expected)]);
}

#[test]
fn stepping_stops_at_the_host_limits() {
    let app = App::start(true);
    app.ui.invoke_open_new_vm();
    app.draw();
    app.tab(1);
    (0..10).for_each(|_| app.press(Key::UpArrow));
    assert_eq!(app.ui.get_form().cpu_cores, "4");
    (0..10).for_each(|_| app.press(Key::DownArrow));
    assert_eq!(app.ui.get_form().cpu_cores, "1");
}

#[test]
fn an_invalid_form_stays_open_and_sends_nothing() {
    let app = App::start(true);
    app.ui.invoke_open_new_vm();
    app.draw();
    app.press(Key::Return);
    assert_eq!(app.ui.get_dialog(), Dialog::NewVm);
    assert!(app.ui.get_form_attempted());
    assert_eq!(app.take_requests(), []);

    app.press(Key::Escape);
    assert_eq!(app.ui.get_dialog(), Dialog::None);
}

#[test]
fn without_a_backend_nothing_can_be_created() {
    let app = App::start(false);
    app.ui.invoke_open_new_vm();
    app.draw();
    app.type_text("debian");
    app.press(Key::Return);
    assert_eq!(app.ui.get_dialog(), Dialog::NewVm);
    assert_eq!(app.take_requests(), []);
}

/// Presses the first `count` enabled toolbar buttons. Disabled ones aren't tab stops.
fn press_toolbar(status: VmStatus, count: usize) -> Vec<Request> {
    let app = App::with_vms(vec![vm("a", status)]);
    app.tab(TOOLBAR);
    for _ in 0..count {
        app.tab(1);
        app.press(" ");
    }
    app.take_requests()
}

#[test]
fn a_running_vm_can_be_paused_or_stopped() {
    let requests = press_toolbar(VmStatus::Running, 2);
    assert_eq!(
        requests,
        [Request::Pause("a".into()), Request::Stop("a".into())]
    );
}

#[test]
fn a_paused_vm_can_be_resumed_or_stopped() {
    let requests = press_toolbar(VmStatus::Paused, 2);
    assert_eq!(
        requests,
        [Request::Start("a".into()), Request::Stop("a".into())]
    );
}

#[test]
fn a_stopped_vm_can_be_started() {
    // Delete is next, but asks first. See below.
    assert_eq!(
        press_toolbar(VmStatus::Stopped, 1),
        [Request::Start("a".into())]
    );
}

#[test]
fn delete_asks_first() {
    let app = App::with_vms(vec![vm("a", VmStatus::Stopped)]);
    app.tab(TOOLBAR + 2);
    app.press(" ");
    assert_eq!(app.ui.get_dialog(), Dialog::DeleteVm);
    assert_eq!(app.take_requests(), []);

    // "Cancel" has focus. Tab stays inside the dialog: Delete, then back to Cancel.
    app.tab(2);
    app.press(" ");
    assert_eq!(app.ui.get_dialog(), Dialog::None);
    assert_eq!(app.take_requests(), []);

    app.ui.set_dialog(Dialog::DeleteVm);
    app.draw();
    app.tab(1);
    app.press(" ");
    assert_eq!(app.ui.get_dialog(), Dialog::None);
    assert_eq!(app.take_requests(), [Request::Delete("a".into())]);
}

#[test]
fn arrow_keys_move_through_the_list() {
    let vms = ["a", "b", "c"].map(|name| vm(name, VmStatus::Stopped));
    let app = App::with_vms(vms.to_vec());
    app.tab(3);
    let mut visited = Vec::new();
    for key in [
        Key::UpArrow,
        Key::DownArrow,
        Key::DownArrow,
        Key::DownArrow,
        Key::UpArrow,
    ] {
        app.press(key);
        visited.push(app.ui.get_selected());
    }
    assert_eq!(visited, [0, 1, 2, 2, 1]);
}

#[test]
fn updating_the_list_keeps_the_selection() {
    let list = |names: &[&str]| {
        names
            .iter()
            .map(|name| vm(name, VmStatus::Stopped))
            .collect()
    };
    let app = App::with_vms(list(&["a", "b", "c"]));
    app.ui.set_selected(1);

    show_vms(&app.ui, list(&["new", "a", "b", "c"]));
    assert_eq!(app.ui.get_selected(), 2, "follows b");
    show_vms(&app.ui, list(&["new", "a", "c"]));
    assert_eq!(app.ui.get_selected(), 2, "b is gone, so c takes its place");
    show_vms(&app.ui, list(&["new"]));
    assert_eq!(app.ui.get_selected(), 0);
    show_vms(&app.ui, vec![]);
    app.draw();
    show_vms(&app.ui, list(&["x"]));
    assert_eq!(app.ui.get_selected(), 0);
}

#[test]
fn works_with_the_mouse() {
    let app = App::with_vms(vec![vm("a", VmStatus::Stopped), vm("b", VmStatus::Stopped)]);
    app.click(SECOND_ROW.0, SECOND_ROW.1);
    assert_eq!(app.ui.get_selected(), 1);

    app.click(NEW_VM_BUTTON.0, NEW_VM_BUTTON.1);
    assert_eq!(app.ui.get_dialog(), Dialog::NewVm);

    // The memory slider sits just below the middle of the window.
    let slider_y = SIZE.height as f32 / 2.0 + 43.0;
    app.drag((400.0, slider_y), (1000.0, slider_y));
    assert_eq!(
        app.ui.get_form().memory_mib,
        "8192",
        "dragged past the right end"
    );
    app.drag((600.0, slider_y), (100.0, slider_y));
    assert_eq!(
        app.ui.get_form().memory_mib,
        "512",
        "dragged past the left end"
    );

    // The window behind the dialog doesn't react.
    app.click(FIRST_ROW.0, FIRST_ROW.1);
    assert_eq!(app.ui.get_selected(), 1);
    assert_eq!(app.ui.get_dialog(), Dialog::NewVm);
}

/// Checks that a value on its way from `before` to `after` is somewhere in between.
fn assert_between(what: &str, before: u8, during: u8, after: u8) {
    let (low, high) = (before.min(after), before.max(after));
    assert!(
        low < during && during < high,
        "{what} went {before}, {during}, {after}"
    );
}

#[test]
fn dialogs_fade_in_and_out() {
    let app = App::with_vms(vec![vm("a", VmStatus::Stopped)]);
    // An empty spot in the sidebar, which the backdrop darkens.
    let backdrop = |frame: Frame| frame.brightness(140, 700);
    let clear = backdrop(app.draw());

    for dialog in [Dialog::NewVm, Dialog::DeleteVm] {
        app.ui.set_dialog(dialog);
        assert_eq!(backdrop(app.frame(0)), clear);
        let opening = backdrop(app.frame(50));
        let open = backdrop(app.frame(SETTLED));
        assert_between("opening", clear, opening, open);

        app.tap(Key::Escape);
        assert_eq!(app.ui.get_dialog(), Dialog::None);
        assert_eq!(backdrop(app.frame(0)), open);
        assert_between("closing", open, backdrop(app.frame(50)), clear);
        assert_eq!(backdrop(app.draw()), clear);
    }
}

#[test]
fn a_closing_dialog_takes_no_more_input() {
    let app = App::with_vms(vec![vm("a", VmStatus::Stopped), vm("b", VmStatus::Stopped)]);
    app.ui.set_dialog(Dialog::DeleteVm);
    app.draw();
    app.tab(1);
    app.tap(" ");
    app.tap(" ");
    app.frame(50);
    app.tap(" ");
    assert_eq!(app.take_requests(), [Request::Delete("a".into())]);

    app.ui.invoke_open_new_vm();
    app.draw();
    app.type_text("debian");
    app.tap(Key::Return);
    app.tap(Key::Return);
    app.frame(50);
    app.tap(Key::Return);
    assert_eq!(app.take_requests().len(), 1);
}

#[test]
fn a_dialog_reopened_while_closing_works() {
    let app = App::start(true);
    app.ui.invoke_open_new_vm();
    app.draw();
    app.press(Key::Tab);
    app.tap(Key::Escape);
    app.frame(50);
    app.ui.invoke_open_new_vm();
    app.draw();
    assert_eq!(app.ui.get_dialog(), Dialog::NewVm);
    app.type_text("debian");
    assert_eq!(app.ui.get_form().name, "debian", "the name has focus again");
}

/// The list can change while the question is on screen.
#[test]
fn delete_means_the_vm_that_was_asked_about() {
    let app = App::with_vms(vec![vm("a", VmStatus::Stopped), vm("b", VmStatus::Stopped)]);
    app.ui.set_dialog(Dialog::DeleteVm);
    app.draw();
    show_vms(&app.ui, vec![vm("b", VmStatus::Stopped)]);
    app.draw();
    app.tab(1);
    app.press(" ");
    assert_eq!(app.take_requests(), [Request::Delete("a".into())]);
}

#[test]
fn details_fade_in_when_another_vm_is_selected() {
    let app = App::with_vms(vec![vm("a", VmStatus::Stopped), vm("b", VmStatus::Stopped)]);
    let shown = app.draw().headline();
    app.ui.set_selected(1);
    let start = app.frame(0).headline();
    assert!(start < shown / 2, "starts at {start} of {shown}");
    let during = app.frame(80).headline();
    assert_between("fading in", start, during, app.draw().headline());

    // News about the same VM doesn't make it flicker.
    show_vms(
        &app.ui,
        vec![vm("a", VmStatus::Stopped), vm("b", VmStatus::Running)],
    );
    assert_eq!(app.frame(0).headline(), shown);
}

#[test]
fn meters_glide_to_a_new_value() {
    let app = App::with_vms(vec![vm("a", VmStatus::Stopped)]);
    let used = |gib| {
        app.ui.set_host(HostView {
            disk_total_gib: 100,
            disk_free_gib: 100 - gib,
            ..Default::default()
        })
    };
    let fill = app.ui.global::<Theme>().get_disk();
    used(20);
    let low = app.draw().widest(fill);
    used(80);
    assert_eq!(app.frame(0).widest(fill), low);
    let during = app.frame(60).widest(fill);
    let high = app.draw().widest(fill);
    assert!(low < during && during < high, "{low}, {during}, {high}");
    assert!((high as f32 / low as f32 - 4.0).abs() < 0.2);
}

/// Every resource has a colour of its own, and is drawn in it only while there's something to show.
#[test]
fn usage_is_charted_while_a_vm_runs() {
    let usage = |status| VmView {
        usage: Feed::Live,
        cpu_percent: 50.0,
        cpu_chart: chart(&[0.5; 60]),
        memory_mib: 100,
        memory_used_mib: 25,
        memory_chart: chart(&[0.25; 60]),
        ..vm("a", status)
    };
    let app = App::with_vms(vec![usage(VmStatus::Running)]);
    let theme = app.ui.global::<Theme>();
    let hues = [theme.get_cpu(), theme.get_memory()];
    let frame = app.draw();
    for hue in hues {
        assert!(frame.widest(hue) > 150, "{} wide", frame.widest(hue));
    }
    show_vms(&app.ui, vec![usage(VmStatus::Stopped)]);
    let frame = app.draw();
    for hue in hues {
        // What's left is the icon.
        assert!(frame.widest(hue) < 20, "{} wide", frame.widest(hue));
    }
}

#[test]
fn buttons_and_rows_respond_to_the_mouse() {
    let app = App::with_vms(vec![vm("a", VmStatus::Stopped), vm("b", VmStatus::Stopped)]);
    // Inside "New VM" and inside the second row, both clear of any text.
    for (x, y) in [(166, 24), (225, 192)] {
        let mouse = (x as f32, y as f32);
        let look = |ms| app.frame(ms).brightness(x, y);
        let rest = look(SETTLED);
        app.point(mouse);
        assert_eq!(look(0), rest);
        let (during, hovered) = (look(50), look(SETTLED));
        assert_between("hover", rest, during, hovered);
        app.mouse_down(mouse);
        app.frame(0);
        let (during, pressed) = (look(50), look(SETTLED));
        assert_between("press", hovered, during, pressed);
        assert!(pressed > hovered && hovered > rest);
        app.point((700.0, 40.0));
        app.mouse_up((700.0, 40.0));
        app.frame(0);
        assert_eq!(look(SETTLED), rest);
    }
}

/// A press shrinks a button, but not the area that reacts to the mouse.
#[test]
fn a_click_on_the_edge_of_a_button_counts() {
    let app = App::start(true);
    let edge = (251.0, 30.0);
    app.point(edge);
    app.mouse_down(edge);
    app.draw();
    app.mouse_up(edge);
    app.draw();
    assert_eq!(app.ui.get_dialog(), Dialog::NewVm);
}

/// Anything that keeps moving would redraw the window, and drain the battery, for nothing.
#[test]
fn nothing_moves_when_idle() {
    let app = App::with_vms(vec![vm("a", VmStatus::Running), vm("b", VmStatus::Stopped)]);
    let idle = |what: &str| assert!(!app.window.has_active_animations(), "{what}");
    idle("the main window");
    app.ui.set_selected(1);
    app.frame(0);
    app.frame(50);
    assert!(app.window.has_active_animations(), "the details fade in");
    app.draw();
    idle("another VM");
    app.ui.set_dialog(Dialog::DeleteVm);
    app.draw();
    idle("a dialog");
    app.press(Key::Escape);
    app.draw();
    idle("a closed dialog");
}

/// Rows that stay in place can animate a change, and keep reacting to the mouse during it.
#[test]
fn updating_vms_keeps_their_rows() {
    let list = |status| vec![vm("a", status), vm("b", VmStatus::Stopped)];
    let app = App::with_vms(list(VmStatus::Stopped));
    let rows = app.ui.get_vms();
    show_vms(&app.ui, list(VmStatus::Running));
    assert!(app.ui.get_vms() == rows);
    assert_eq!(rows.row_data(0).unwrap().status, VmStatus::Running);
}

/// WCAG 2 contrast ratio.
fn contrast(a: Color, b: Color) -> f32 {
    let (a, b) = (theme::luminance(a) + 0.05, theme::luminance(b) + 0.05);
    a.max(b) / a.min(b)
}

/// `top` painted over `bottom` at the given opacity, as the state layers and status tints are.
fn over(top: Color, opacity: f32, bottom: Color) -> Color {
    let mix = |t: u8, b: u8| (t as f32 * opacity + b as f32 * (1.0 - opacity)).round() as u8;
    Color::from_rgb_u8(
        mix(top.red(), bottom.red()),
        mix(top.green(), bottom.green()),
        mix(top.blue(), bottom.blue()),
    )
}

/// Checks every pairing the components use. The opacities are the ones in `ui/`.
fn assert_wcag_aa(t: &Theme, scheme: &str) {
    const PRESSED: f32 = 0.16;
    let tint_opacity = t.get_tint_opacity();
    let text = |what: &str, front, back| {
        let ratio = contrast(front, back);
        assert!(ratio >= 4.5, "{scheme}: {what} is {ratio:.2}:1");
    };
    let shape = |what: &str, front, back| {
        let ratio = contrast(front, back);
        assert!(ratio >= 3.0, "{scheme}: {what} is {ratio:.2}:1");
    };
    // At rest and pressed, when the button's own text colour is laid over it.
    let button = |what: &str, content, back| {
        text(what, content, back);
        text(what, content, over(content, PRESSED, back));
    };

    let surfaces = [
        ("console", t.get_surface_console()),
        ("sidebar", t.get_surface_sidebar()),
        ("base", t.get_surface_base()),
        ("elevated", t.get_surface_elevated()),
        ("overlay", t.get_surface_overlay()),
    ];
    for (name, surface) in surfaces {
        text(&format!("text on {name}"), t.get_text(), surface);
        text(&format!("muted on {name}"), t.get_text_muted(), surface);
        text(&format!("dim on {name}"), t.get_text_dim(), surface);
        shape(&format!("focus on {name}"), t.get_accent_primary(), surface);
    }

    let statuses = [
        ("Running", t.get_running()),
        ("Paused", t.get_paused()),
        ("Stopped", t.get_stopped()),
        ("Error", t.get_danger()),
    ];
    let (base, elevated) = (t.get_surface_base(), t.get_surface_elevated());
    for (name, tint) in statuses {
        // The sidebar's row, at rest, under the mouse, pressed and selected.
        for back in [
            t.get_surface_sidebar(),
            elevated,
            t.get_surface_interactive(),
            t.get_surface_selected(),
        ] {
            shape(&format!("{name} dot"), tint, back);
        }
        let pill = over(tint, tint_opacity, base);
        text(&format!("{name} pill"), tint, pill);
    }

    // Badges, on the sidebar's rows, next to a VM's name, and in cards.
    let guests = [
        t.get_guest_blue(),
        t.get_guest_cyan(),
        t.get_guest_indigo(),
        t.get_guest_violet(),
        t.get_guest_pink(),
        t.get_guest_orange(),
        t.get_stopped(),
    ];
    for tint in guests {
        for back in [t.get_surface_sidebar(), base, t.get_surface_selected()] {
            shape("guest badge", tint, over(tint, tint_opacity, back));
        }
    }
    for (name, tint) in [
        ("cpu", t.get_cpu()),
        ("memory", t.get_memory()),
        ("disk", t.get_disk()),
    ] {
        shape(
            &format!("{name} badge"),
            tint,
            over(tint, tint_opacity, elevated),
        );
        shape(&format!("{name} chart"), tint, elevated);
        shape(&format!("{name} meter"), tint, base);
    }

    // The console's colours, as in `ui/console.slint`.
    let console = t.get_surface_console();
    for (name, ink) in [
        ("ok", t.get_running()),
        ("info", t.get_guest_blue()),
        ("warning", t.get_paused()),
        ("error", t.get_danger()),
        ("kernel time", over(t.get_text_dim(), 0.85, console)),
    ] {
        text(&format!("console {name}"), ink, console);
    }
    shape(
        "console clock",
        over(t.get_text_dim(), 0.7, console),
        console,
    );

    let (container, on_container) = (t.get_accent_container(), t.get_accent_on_container());
    button("New VM", on_container, container);
    text("selected name", on_container, t.get_surface_selected());
    // Options side by side, and a switch.
    button("option", t.get_text_muted(), t.get_surface_base());
    button("option", t.get_text(), t.get_surface_base());
    shape("switch off", t.get_text_muted(), t.get_surface_base());
    shape(
        "switch on",
        t.get_accent_on_primary(),
        t.get_accent_primary(),
    );
    text("tooltip", t.get_text(), t.get_surface_interactive());
    let notice = over(container, 0.55, t.get_surface_overlay());
    text("notice", on_container, notice);
    button("filled", t.get_accent_on_primary(), t.get_accent_primary());
    button("tonal", t.get_text(), t.get_surface_interactive());
    button("text", t.get_accent_primary(), t.get_surface_overlay());
    button("text", t.get_accent_primary(), t.get_surface_elevated());
    let delete = over(t.get_danger(), 0.24, base);
    shape("pressed delete", t.get_danger(), delete);
    let problem = over(t.get_danger(), 0.1, base);
    text("problem", t.get_text(), problem);
    shape("problem icon", t.get_danger(), problem);
    button("danger-filled", t.get_on_danger(), t.get_danger());
    text("error", t.get_danger(), t.get_surface_overlay());
    let stepper = over(t.get_text(), 0.2, t.get_surface_base());
    text("pressed stepper", t.get_text(), stepper);

    let border = t.get_border_strong();
    shape("dialog field border", border, t.get_surface_overlay());
    shape("card field border", border, elevated);
    shape("field border", border, base);
    let filter = over(border, 0.8, t.get_surface_sidebar());
    shape("filter border", filter, t.get_surface_sidebar());

    // Layers can be told apart: each is clearly lighter than the one below.
    let layers = surfaces.map(|(_, surface)| theme::luminance(surface));
    assert!(layers.is_sorted_by(|a, b| b > a), "{scheme}: {layers:?}");
}

fn themed_surfaces(t: &Theme) -> [Color; 7] {
    [
        t.get_surface_console(),
        t.get_surface_base(),
        t.get_surface_sidebar(),
        t.get_surface_elevated(),
        t.get_surface_overlay(),
        t.get_surface_interactive(),
        t.get_border_subtle(),
    ]
}

/// The difference between a colour's strongest and weakest channel. Zero for a pure grey.
fn cast(color: Color) -> u8 {
    let channels = [color.red(), color.green(), color.blue()];
    channels.iter().max().unwrap() - channels.iter().min().unwrap()
}

#[test]
fn the_fallback_theme_is_neutral_and_readable() {
    let app = App::start(true);
    let t = app.ui.global::<Theme>();
    assert_wcag_aa(&t, "fallback");
    for color in themed_surfaces(&t).into_iter().chain([
        t.get_accent_primary(),
        t.get_accent_on_primary(),
        t.get_accent_container(),
        t.get_accent_on_container(),
        t.get_surface_selected(),
    ]) {
        assert_eq!(cast(color), 0, "{color:?}");
    }
}

#[test]
fn any_desktop_accent_is_readable_on_near_neutral_surfaces() {
    let app = App::start(true);
    let t = app.ui.global::<Theme>();
    let hues = (0..360).step_by(10).flat_map(|hue| {
        [(1.0, 1.0), (1.0, 0.3), (0.3, 1.0)]
            .map(|(saturation, value)| Color::from_hsva(hue as f32, saturation, value, 1.0))
    });
    let extremes = [
        Color::from_rgb_u8(0, 0, 0),
        Color::from_rgb_u8(255, 255, 255),
    ];
    for accent in hues.chain(extremes) {
        theme::apply(&app.ui, accent);
        assert_wcag_aa(&t, &format!("{accent:?}"));
        for surface in themed_surfaces(&t) {
            assert!(cast(surface) <= 4, "{accent:?} gives {surface:?}");
        }
    }
}

#[test]
fn the_accent_reaches_the_theme() {
    let app = App::start(true);
    let t = app.ui.global::<Theme>();
    theme::apply(&app.ui, Color::from_rgb_u8(232, 203, 45));
    let gold = t.get_accent_primary();
    assert!(gold.red() > gold.blue() + 40, "{gold:?}");
    theme::apply(&app.ui, Color::from_rgb_u8(53, 132, 228));
    let blue = t.get_accent_primary();
    assert!(blue.blue() > blue.red() + 40, "{blue:?}");
}

/// `ui/theme.slint` spells the fallback out. It has to stay the same scheme, just without colour.
#[test]
fn a_grey_accent_gives_the_fallback_theme() {
    let app = App::start(true);
    let t = app.ui.global::<Theme>();
    let tokens = || {
        let accents = [
            t.get_border_strong(),
            t.get_surface_selected(),
            t.get_accent_primary(),
            t.get_accent_on_primary(),
            t.get_accent_container(),
            t.get_accent_on_container(),
        ];
        themed_surfaces(&t)
            .into_iter()
            .chain(accents)
            .collect::<Vec<_>>()
    };
    let fallback = tokens();
    theme::apply(&app.ui, Color::from_rgb_u8(128, 128, 128));
    assert_eq!(tokens(), fallback);
}

/// A settings file in a directory of its own, which is gone again after the test.
struct SettingsFile(PathBuf);

impl SettingsFile {
    fn new(test: &str) -> Self {
        let name = format!("miragevm-ui-{test}-{}", std::process::id());
        let dir = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&dir);
        Self(dir)
    }

    fn path(&self) -> PathBuf {
        self.0.join("miragevm/config.toml")
    }

    fn load(&self) -> Settings {
        settings::load(&self.path()).unwrap()
    }
}

impl Drop for SettingsFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const DESKTOP_ACCENT: Color = Color::from_rgb_u8(173, 152, 42);

impl App {
    /// A window that keeps its settings in `file`, on a desktop with a golden accent.
    fn with_settings(file: &SettingsFile) -> Self {
        let app = Self::start(true);
        use_settings(&app.ui, Some(file.path()), || Some(DESKTOP_ACCENT));
        app.draw();
        app
    }

    fn accent(&self) -> Color {
        self.ui.global::<Theme>().get_accent_primary()
    }
}

/// In the middle of the settings button, below the VM list.
const SETTINGS_BUTTON: (f32, f32) = (238.0, 756.0);

#[test]
fn settings_open_from_the_sidebar() {
    let file = SettingsFile::new("open");
    let app = App::with_settings(&file);
    app.click(SETTINGS_BUTTON.0, SETTINGS_BUTTON.1);
    assert_eq!(app.ui.get_dialog(), Dialog::Settings);
    app.press(Key::Escape);
    assert_eq!(app.ui.get_dialog(), Dialog::None);

    // From the keyboard it comes after the filter and "New VM", which is there twice.
    app.tab(4);
    app.press(" ");
    assert_eq!(app.ui.get_dialog(), Dialog::Settings);
    assert!(!file.path().exists(), "nothing was changed");
}

#[test]
fn the_settings_button_shows_its_name() {
    let app = App::start(true);
    // To the right of the button.
    let near = |frame: Frame| {
        let pixels = (746..766).flat_map(|y| frame.row(y, 266..320));
        pixels.map(|pixel| pixel.g).max().unwrap()
    };
    let before = near(app.draw());
    app.point(SETTINGS_BUTTON);
    assert_eq!(near(app.draw()), before, "too early");
    let after = near(app.frame(1000));
    assert!(after > before + 100, "went from {before} to {after}");
    app.point((700.0, 300.0));
    assert_eq!(near(app.draw()), before);
}

#[test]
fn the_accent_source_applies_at_once_and_is_remembered() {
    let file = SettingsFile::new("source");
    let app = App::with_settings(&file);
    assert_eq!(app.accent(), theme::accent_primary(DESKTOP_ACCENT));
    app.ui.invoke_open_settings();
    app.draw();

    // The row of sources has focus.
    app.press(Key::RightArrow);
    assert_eq!(cast(app.accent()), 0, "neutral");
    assert_eq!(file.load().accent, AccentSource::Neutral);

    app.press(Key::RightArrow);
    let blue = theme::PRESETS[0].1;
    assert_eq!(app.accent(), blue);
    assert_eq!(file.load().accent, AccentSource::Custom);

    // Next are the swatches.
    app.tab(1);
    app.press(Key::RightArrow);
    let teal = theme::PRESETS[1].1;
    assert_eq!(app.accent(), teal);
    assert_eq!(file.load().custom_accent, teal);

    // The next window starts where this one ended.
    use_settings(&app.ui, None, || None);
    assert_eq!(cast(app.accent()), 0);
    use_settings(&app.ui, Some(file.path()), || None);
    assert_eq!(app.accent(), teal);
}

#[test]
fn a_hex_accent_applies_once_it_is_complete() {
    let file = SettingsFile::new("hex");
    let app = App::with_settings(&file);
    app.ui.invoke_open_settings();
    app.draw();
    app.press(Key::RightArrow);
    app.press(Key::RightArrow);
    app.tab(2);
    let before = app.accent();
    (0..7).for_each(|_| app.press(Key::Backspace));
    app.type_text("#e0304");
    assert_eq!(app.ui.get_settings().custom_accent, "#e0304");
    assert_eq!(app.accent(), before);
    app.type_text("0");
    let red = Color::from_rgb_u8(0xe0, 0x30, 0x40);
    assert_eq!(app.accent(), theme::accent_primary(red));
    assert_eq!(file.load().custom_accent, red);

    // What's left unfinished is gone the next time.
    app.press(Key::Backspace);
    app.press(Key::Escape);
    app.ui.invoke_open_settings();
    assert_eq!(app.ui.get_settings().custom_accent, "#e03040");
}

#[test]
fn settings_work_with_the_mouse() {
    let file = SettingsFile::new("mouse");
    let app = App::with_settings(&file);
    app.ui.invoke_open_settings();
    app.draw();
    let accent = |app: &App| app.ui.get_settings().accent;
    // The dialog is 512px wide inside. Its top doesn't move when it grows.
    let (left, segments_y) = (334.0, 322.0);
    app.click(left + 256.0, segments_y);
    assert_eq!(accent(&app), AccentSource::Neutral);
    app.click(left + 430.0, segments_y);
    assert_eq!(accent(&app), AccentSource::Custom);
    app.click(left + 80.0, segments_y);
    assert_eq!(accent(&app), AccentSource::System);
    assert_eq!(file.load().accent, AccentSource::System);
}

#[test]
fn a_desktop_without_an_accent_is_neutral() {
    let app = App::start(true);
    use_settings(&app.ui, None, || None);
    assert_eq!(cast(app.accent()), 0);
    assert!(!app.ui.get_desktop_has_accent());
}

#[test]
fn reduced_motion_switches_animations_off() {
    let file = SettingsFile::new("motion");
    let app = App::with_settings(&file);
    app.ui.invoke_open_settings();
    app.draw();
    app.tab(1);
    app.press(" ");
    assert!(file.load().reduced_motion);

    // An empty spot in the sidebar, which the backdrop darkens. It's either clear or it isn't.
    let backdrop = |ms| app.frame(ms).brightness(140, 700);
    let open = backdrop(0);
    app.tap(Key::Escape);
    app.frame(0);
    let clear = backdrop(0);
    assert!(clear > open);
    assert!(!app.window.has_active_animations());
    for dialog in [Dialog::NewVm, Dialog::DeleteVm, Dialog::Settings] {
        app.ui.set_dialog(dialog);
        app.frame(0);
        assert_eq!(backdrop(0), open, "{dialog:?} is there at once");
        app.tap(Key::Escape);
        app.frame(0);
        assert_eq!(backdrop(0), clear, "{dialog:?} is gone at once");
    }

    app.ui.invoke_open_settings();
    app.draw();
    app.tab(1);
    app.press(" ");
    assert!(!file.load().reduced_motion);
    app.tap(Key::Escape);
    app.frame(0);
    assert_between("closing", open, backdrop(50), clear);
}

#[test]
fn a_problem_with_the_settings_file_is_shown() {
    let file = SettingsFile::new("problem");
    std::fs::create_dir_all(file.path().parent().unwrap()).unwrap();
    std::fs::write(file.path(), "accent = ").unwrap();
    let app = App::with_settings(&file);
    assert_ne!(app.ui.get_settings_problem(), "");

    // Changes still apply, and saving works again once the file is fixed.
    app.ui.invoke_open_settings();
    app.draw();
    app.press(Key::RightArrow);
    assert_eq!(cast(app.accent()), 0);
    assert_ne!(app.ui.get_settings_problem(), "");
    std::fs::write(file.path(), "").unwrap();
    app.press(Key::LeftArrow);
    assert_eq!(app.ui.get_settings_problem(), "");
    assert_eq!(file.load(), Settings::default());
}

#[test]
fn every_preset_is_readable() {
    let app = App::start(true);
    let t = app.ui.global::<Theme>();
    for (name, preset) in theme::PRESETS {
        theme::apply(&app.ui, preset);
        assert_wcag_aa(&t, name);
        // The check mark on a swatch is drawn in the current theme, whichever swatch it's on.
        for (other, shade) in theme::PRESETS {
            let ratio = contrast(t.get_accent_on_primary(), shade);
            assert!(ratio >= 4.5, "{name} on {other} is {ratio:.2}:1");
        }
    }
}

#[test]
fn the_filter_narrows_the_list() {
    let app = App::with_vms(vec![
        vm("debian", VmStatus::Running),
        vm("arch", VmStatus::Stopped),
        vm("Debian-old", VmStatus::Stopped),
    ]);
    let matches = |app: &App| app.ui.get_matches().iter().collect::<Vec<_>>();
    assert_eq!(matches(&app), [0, 1, 2]);
    app.tab(2);
    app.type_text("DEB");
    assert_eq!(matches(&app), [0, 2]);
    assert_eq!(app.ui.get_selected(), 0);

    // The arrow keys and the mouse skip what isn't listed.
    app.tab(1);
    app.press(Key::DownArrow);
    assert_eq!(app.ui.get_selected(), 2);
    app.press(Key::UpArrow);
    assert_eq!(app.ui.get_selected(), 0);
    app.click(SECOND_ROW.0, SECOND_ROW.1);
    assert_eq!(app.ui.get_selected(), 2);

    // It goes on applying when the list changes, also to a VM's state.
    app.ui.set_filter("running".into());
    app.ui.invoke_filter_edited();
    assert_eq!(matches(&app), [0]);
    show_vms(
        &app.ui,
        vec![
            vm("debian", VmStatus::Stopped),
            vm("new", VmStatus::Running),
        ],
    );
    assert_eq!(matches(&app), [1]);

    // A new VM shows up even if it doesn't fit.
    app.ui.invoke_reveal(0);
    app.draw();
    assert_eq!((app.ui.get_selected(), matches(&app)), (0, vec![0, 1]));
    assert_eq!(app.ui.get_filter(), "");
}

#[test]
fn escape_empties_the_filter() {
    let app = App::with_vms(vec![vm("a", VmStatus::Stopped), vm("b", VmStatus::Stopped)]);
    app.tab(2);
    app.type_text("b");
    assert_eq!(app.ui.get_matches().row_count(), 1);
    app.press(Key::Escape);
    assert_eq!(app.ui.get_filter(), "");
    assert_eq!(app.ui.get_matches().row_count(), 2);
}

/// In the middle of the tabs under the header.
const TABS: [(f32, f32); 3] = [(334.0, 107.0), (450.0, 107.0), (566.0, 107.0)];

#[test]
fn tabs_switch_the_page() {
    let app = App::with_vms(vec![vm("a", VmStatus::Stopped)]);
    let clicked = [2, 1, 0].map(|index: usize| {
        app.click(TABS[index].0, TABS[index].1);
        app.ui.get_tab()
    });
    assert_eq!(clicked, [Tab::Hardware, Tab::Console, Tab::Overview]);

    // Start and Delete come first. Then the tabs are a single stop, with the arrow keys inside.
    app.tab(TOOLBAR + 3);
    app.press(Key::RightArrow);
    assert_eq!(app.ui.get_tab(), Tab::Console);
    app.press(Key::RightArrow);
    app.press(Key::RightArrow);
    assert_eq!(app.ui.get_tab(), Tab::Hardware);
    app.press(Key::LeftArrow);
    assert_eq!(app.ui.get_tab(), Tab::Console);
}

fn configured(name: &str, status: VmStatus) -> VmView {
    VmView {
        cpu_cores: 2,
        memory_mib: 2048,
        disk_gib: 20,
        ..vm(name, status)
    }
}

/// Opens the Hardware tab from the keyboard, so that the tabs have focus.
fn open_hardware(vms: Vec<VmView>) -> App {
    let display = matches!(vms[0].status, VmStatus::Running | VmStatus::Paused);
    let app = App::with_vms(vms);
    app.tab(TOOLBAR + 3 + usize::from(display));
    app.press(Key::RightArrow);
    app.press(Key::RightArrow);
    assert_eq!(app.ui.get_tab(), Tab::Hardware);
    app
}

#[test]
fn hardware_can_be_changed_while_a_vm_is_off() {
    let app = open_hardware(vec![configured("a", VmStatus::Stopped)]);
    // Past the name, to the CPUs.
    app.tab(2);
    app.press(Key::Return);
    assert_eq!(app.take_requests(), [], "nothing to save yet");
    app.press(Key::UpArrow);
    app.press(Key::Return);
    let changes = Changes {
        cpu_cores: Some(3),
        ..Default::default()
    };
    assert_eq!(app.take_requests(), [Request::Update("a".into(), changes)]);

    // Usage and other news don't undo what's being typed, but a new configuration does.
    show_vms(
        &app.ui,
        vec![VmView {
            console: Feed::Live,
            ..configured("a", VmStatus::Stopped)
        }],
    );
    app.draw();
    assert_eq!(app.ui.get_hardware().cpu_cores, "3");
    show_vms(
        &app.ui,
        vec![VmView {
            cpu_cores: 4,
            ..configured("a", VmStatus::Stopped)
        }],
    );
    assert_eq!(app.ui.get_hardware().cpu_cores, "4");
}

#[test]
fn wrong_hardware_is_not_saved() {
    let vms = vec![
        configured("a", VmStatus::Stopped),
        configured("b", VmStatus::Stopped),
    ];
    let app = open_hardware(vms);
    let mut form = app.ui.get_hardware();
    form.name = "B".into();
    app.ui.set_hardware(form);
    app.draw();
    app.tab(1);
    app.press(Key::Return);
    assert_eq!(app.take_requests(), []);

    // Another VM brings its own values.
    app.ui.set_selected(1);
    app.draw();
    assert_eq!(app.ui.get_hardware().name, "b");
}

#[test]
fn hardware_is_read_only_while_a_vm_runs() {
    let app = open_hardware(vec![configured("a", VmStatus::Running)]);
    let mut form = app.ui.get_hardware();
    form.cpu_cores = "3".into();
    app.ui.set_hardware(form);
    app.draw();
    // No field comes after the tabs, only the settings button. Then it starts over with "New VM".
    app.tab(2);
    app.press(" ");
    assert_eq!(app.ui.get_dialog(), Dialog::NewVm);
    assert_eq!(app.take_requests(), []);
}

fn console_of(lines: &[&str]) -> ModelRc<ConsoleLine> {
    let lines = lines.iter().map(|text| ConsoleLine {
        time: "10:00:00".into(),
        text: (*text).into(),
        ..Default::default()
    });
    ModelRc::new(VecModel::from_iter(lines))
}

#[test]
fn the_console_can_be_copied_and_cleared() {
    let app = App::with_vms(vec![VmView {
        console_lines: console_of(&["one", "two"]),
        ..vm("a", VmStatus::Stopped)
    }]);
    app.tab(TOOLBAR + 3);
    app.press(Key::RightArrow);
    assert_eq!(app.ui.get_tab(), Tab::Console);
    // Past the switch for automatic scrolling.
    app.tab(2);
    app.press(" ");
    assert_eq!(*app.clipboard.borrow(), "10:00:00  one\n10:00:00  two\n");
    app.tab(1);
    app.press(" ");
    assert_eq!(app.take_requests(), [Request::ClearConsole("a".into())]);
}

/// The lowest line is brighter than the background if the console has scrolled to it.
#[test]
fn the_console_follows_new_output_until_told_not_to() {
    let lines = Rc::new(VecModel::<ConsoleLine>::default());
    let app = App::with_vms(vec![VmView {
        console_lines: lines.clone().into(),
        ..vm("a", VmStatus::Running)
    }]);
    app.ui.set_tab(Tab::Console);
    app.draw();
    let write = |text: &str, times: usize| {
        for _ in 0..times {
            lines.push(ConsoleLine {
                text: text.into(),
                ..Default::default()
            });
        }
        app.draw();
        app.draw()
    };
    let bright = |frame: &Frame| {
        let pixels = (700..750).flat_map(|y| frame.row(y, 380..440));
        pixels.map(|pixel| pixel.g).max().unwrap() > 128
    };
    assert!(!bright(&write("", 100)));
    assert!(bright(&write("MMMMMMMM", 2)), "follows");

    // A turn of the wheel up, and it stays where it is.
    app.window.dispatch_event(WindowEvent::PointerScrolled {
        position: LogicalPosition::new(700.0, 500.0),
        delta_x: 0.0,
        delta_y: 300.0,
    });
    assert!(!bright(&app.draw()));
    assert!(!bright(&write("MMMMMMMM", 2)), "stays");

    // The switch goes back to the end.
    app.click(1040.0, 172.0);
    app.draw();
    assert!(bright(&app.draw()), "follows again");
}

#[test]
fn problems_show_up_until_they_are_dismissed() {
    let app = App::with_vms(vec![vm("a", VmStatus::Stopped)]);
    // Where the toast's border and background are, away from any text.
    let corner = |frame: Frame| frame.brightness(780, 750);
    let without = corner(app.draw());
    app.ui.set_notice(Notice {
        title: "Couldn't start a".into(),
        message: "KVM isn't available.".into(),
        hint: "".into(),
        code: "KVM_UNAVAILABLE".into(),
    });
    app.frame(0);
    let during = corner(app.frame(50));
    let shown = corner(app.frame(SETTLED));
    assert_between("the toast", without, during, shown);
    assert!(!app.window.has_active_animations());

    // It doesn't cover up what can be done about it.
    app.tab(TOOLBAR + 1);
    app.press(" ");
    assert_eq!(app.take_requests(), [Request::Start("a".into())]);

    // Its button is in the upper right corner.
    app.click(1134.0, 702.0);
    assert_eq!(app.ui.get_notice(), Notice::default());
    assert_eq!(corner(app.draw()), without);
}

#[test]
fn display_toolbar_targets_the_active_vm() {
    let app = App::with_vms(vec![vm("a", VmStatus::Running)]);
    let opened = Rc::new(RefCell::new(Vec::new()));
    let log = opened.clone();
    app.ui.on_display_vm(move |id| log.borrow_mut().push(id));
    app.tab(TOOLBAR + 3);
    app.press(" ");
    assert_eq!(&*opened.borrow(), &["a"]);
    assert!(app.take_requests().is_empty());
}

#[test]
fn display_forwards_keys_and_combined_mouse_buttons() {
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(Headless {
        window: window.clone(),
        clock: Default::default(),
        clipboard: Default::default(),
    }))
    .unwrap();
    let display = vm_ui::VmDisplayWindow::new().unwrap();
    display.set_status(VmStatus::Running);
    display.set_frame(slint::Image::from_rgba8(slint::SharedPixelBuffer::new(
        640, 400,
    )));
    let keys = Rc::new(RefCell::new(Vec::new()));
    let log = keys.clone();
    display.on_send_key(move |text, pressed| log.borrow_mut().push((text, pressed)));
    let buttons = Rc::new(RefCell::new(Vec::new()));
    let log = buttons.clone();
    display.on_send_pointer(move |_, _, _, _, mask| log.borrow_mut().push(mask));
    display.show().unwrap();
    window.set_size(PhysicalSize::new(960, 688));
    window.dispatch_event(WindowEvent::WindowActiveChanged(true));
    window.dispatch_event(WindowEvent::KeyPressed { text: "a".into() });
    window.dispatch_event(WindowEvent::KeyReleased { text: "a".into() });
    assert_eq!(*keys.borrow(), [("a".into(), true), ("a".into(), false)]);
    let position = LogicalPosition::new(200., 200.);
    window.dispatch_event(WindowEvent::PointerMoved { position });
    let order = [
        PointerEventButton::Left,
        PointerEventButton::Right,
        PointerEventButton::Middle,
    ];
    for button in order {
        window.dispatch_event(WindowEvent::PointerPressed { position, button });
    }
    for button in order {
        window.dispatch_event(WindowEvent::PointerReleased { position, button });
    }
    // Slint can synthesize a move after releasing the pointer grab.
    buttons.borrow_mut().dedup();
    assert_eq!(*buttons.borrow(), [0, 1, 3, 7, 6, 4, 0]);
}

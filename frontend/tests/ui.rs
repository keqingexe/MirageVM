//! Drives the real window with key presses, without a display server.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use slint::platform::{
    Key, Platform, PlatformError, PointerEventButton, WindowAdapter, WindowEvent,
};
use slint::{
    Color, ComponentHandle, LogicalPosition, Model, PhysicalSize, Rgb8Pixel, SharedString,
};
use vm_ui::backend::{Handler, Request};
use vm_ui::host::Host;
use vm_ui::new_vm::NewVm;
use vm_ui::settings::{self, Settings};
use vm_ui::{
    AccentSource, AppWindow, Dialog, Feed, Theme, VmStatus, VmView, build_on, show_vms, theme,
    use_settings,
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
}

impl Platform for Headless {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
        Ok(self.window.clone())
    }

    /// Time only passes when a test says so, which makes animations reproducible.
    fn duration_since_start(&self) -> Duration {
        self.clock.get()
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
        let pixels = (100..140).flat_map(|y| self.row(y, 304..600));
        pixels.map(|pixel| pixel.g).max().unwrap()
    }

    /// How many pixels wide the filled part of the processor meter is.
    fn meter(&self, fill: Color) -> usize {
        let filled = |p: &&Rgb8Pixel| (p.r, p.g, p.b) == (fill.red(), fill.green(), fill.blue());
        let widths = (150..330).map(|y| self.row(y, 304..720).iter().filter(filled).count());
        widths.max().unwrap()
    }
}

struct App {
    ui: AppWindow,
    window: Rc<MinimalSoftwareWindow>,
    clock: Rc<Cell<Duration>>,
    requests: Rc<RefCell<Vec<Request>>>,
}

impl App {
    /// Every test runs on its own thread, and Slint's platform is per thread.
    fn start(connected: bool) -> Self {
        let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        let clock = Rc::new(Cell::new(Duration::ZERO));
        let platform = Headless {
            window: window.clone(),
            clock: clock.clone(),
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

/// Tab stops before the toolbar: "New VM", then the VM list.
const TOOLBAR: usize = 2;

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
    app.tab(2);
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
    let new_vm_button = (140.0, 90.0);
    let second_row = (140.0, 230.0);
    let app = App::with_vms(vec![vm("a", VmStatus::Stopped), vm("b", VmStatus::Stopped)]);
    app.click(second_row.0, second_row.1);
    assert_eq!(app.ui.get_selected(), 1);

    app.click(new_vm_button.0, new_vm_button.1);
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
    let first_row = (140.0, 166.0);
    app.click(first_row.0, first_row.1);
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
    let usage = |cpu_percent| VmView {
        usage: Feed::Live,
        cpu_percent,
        ..vm("a", VmStatus::Running)
    };
    let app = App::with_vms(vec![usage(20.0)]);
    let fill = app.ui.global::<Theme>().get_meter();
    let low = app.draw().meter(fill);
    show_vms(&app.ui, vec![usage(80.0)]);
    assert_eq!(app.frame(0).meter(fill), low);
    let during = app.frame(60).meter(fill);
    let high = app.draw().meter(fill);
    assert!(low < during && during < high, "{low}, {during}, {high}");
    assert!((high as f32 / low as f32 - 4.0).abs() < 0.2);
}

#[test]
fn buttons_and_rows_respond_to_the_mouse() {
    let app = App::with_vms(vec![vm("a", VmStatus::Stopped), vm("b", VmStatus::Stopped)]);
    // Inside "New VM" and inside the second row, both clear of any text.
    for (x, y) in [(60, 90), (250, 230)] {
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
    let edge = (17.0, 90.0);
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
    const STATUS_TINT: f32 = 0.14;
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
        ("base", t.get_surface_base()),
        ("sidebar", t.get_surface_sidebar()),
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
    ];
    for (name, tint) in statuses {
        let row = [t.get_surface_sidebar(), t.get_surface_overlay()];
        let active = [t.get_surface_interactive(), t.get_surface_selected()];
        for back in row.into_iter().chain(active) {
            text(&format!("{name} in the list"), tint, back);
        }
        let pill = over(tint, STATUS_TINT, t.get_surface_base());
        text(&format!("{name} pill"), tint, pill);
    }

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
    button("danger", t.get_danger(), t.get_surface_base());
    button("danger-filled", t.get_on_danger(), t.get_danger());
    text("error", t.get_danger(), t.get_surface_overlay());
    let stepper = over(t.get_text(), 0.2, t.get_surface_base());
    text("pressed stepper", t.get_text(), stepper);

    for meter in [t.get_meter(), t.get_meter_paused(), t.get_meter_critical()] {
        shape("meter", meter, t.get_surface_interactive());
    }
    shape(
        "field border",
        t.get_border_strong(),
        t.get_surface_overlay(),
    );
    shape("field border", t.get_border_strong(), t.get_surface_base());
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
        t.get_meter(),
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
            t.get_meter(),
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
const SETTINGS_BUTTON: (f32, f32) = (32.0, 752.0);

#[test]
fn settings_open_from_the_sidebar() {
    let file = SettingsFile::new("open");
    let app = App::with_settings(&file);
    app.click(SETTINGS_BUTTON.0, SETTINGS_BUTTON.1);
    assert_eq!(app.ui.get_dialog(), Dialog::Settings);
    app.press(Key::Escape);
    assert_eq!(app.ui.get_dialog(), Dialog::None);

    // From the keyboard, it's the last stop, after "New VM" in the sidebar and in the empty window.
    app.tab(3);
    app.press(" ");
    assert_eq!(app.ui.get_dialog(), Dialog::Settings);
    assert!(!file.path().exists(), "nothing was changed");
}

#[test]
fn the_settings_button_shows_its_name() {
    let app = App::start(true);
    // To the right of the button.
    let near = |frame: Frame| {
        let pixels = (740..764).flat_map(|y| frame.row(y, 56..110));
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
    let (left, segments_y) = (334.0, 326.0);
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

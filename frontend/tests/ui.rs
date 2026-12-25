//! Drives the real window with key presses, without a display server.

use std::cell::RefCell;
use std::rc::Rc;

use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use slint::platform::{
    Key, Platform, PlatformError, PointerEventButton, WindowAdapter, WindowEvent,
};
use slint::{Color, ComponentHandle, LogicalPosition, PhysicalSize, Rgb8Pixel, SharedString};
use vm_ui::backend::{Handler, Request};
use vm_ui::host::Host;
use vm_ui::new_vm::NewVm;
use vm_ui::{AppWindow, Dialog, Theme, VmStatus, VmView, build_on, show_vms, theme};

const SIZE: PhysicalSize = PhysicalSize {
    width: 1180,
    height: 780,
};
const HOST: Host = Host {
    cores: 4,
    memory_mib: 8192,
};

struct Headless(Rc<MinimalSoftwareWindow>);

impl Platform for Headless {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
        Ok(self.0.clone())
    }
}

struct App {
    ui: AppWindow,
    window: Rc<MinimalSoftwareWindow>,
    requests: Rc<RefCell<Vec<Request>>>,
}

impl App {
    /// Every test runs on its own thread, and Slint's platform is per thread.
    fn start(connected: bool) -> Self {
        let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        slint::platform::set_platform(Box::new(Headless(window.clone()))).unwrap();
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

    /// Conditional elements such as dialogs come into being when the window is drawn.
    fn draw(&self) {
        slint::platform::update_timers_and_animations();
        let mut pixels = vec![Rgb8Pixel::default(); (SIZE.width * SIZE.height) as usize];
        self.window.request_redraw();
        self.window.draw_if_needed(|renderer| {
            renderer.render(&mut pixels, SIZE.width as usize);
        });
    }

    fn press(&self, key: impl Into<SharedString>) {
        let text = key.into();
        self.window
            .dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        self.window
            .dispatch_event(WindowEvent::KeyReleased { text });
        self.draw();
    }

    fn tab(&self, times: usize) {
        (0..times).for_each(|_| self.press(Key::Tab));
    }

    fn type_text(&self, text: &str) {
        text.chars().for_each(|c| self.press(c));
    }

    /// Presses at `from`, moves to `to` and releases there.
    fn drag(&self, from: (f32, f32), to: (f32, f32)) {
        let button = PointerEventButton::Left;
        let at = |(x, y)| LogicalPosition::new(x, y);
        self.window
            .dispatch_event(WindowEvent::PointerMoved { position: at(from) });
        self.window.dispatch_event(WindowEvent::PointerPressed {
            position: at(from),
            button,
        });
        self.window
            .dispatch_event(WindowEvent::PointerMoved { position: at(to) });
        self.window.dispatch_event(WindowEvent::PointerReleased {
            position: at(to),
            button,
        });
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
        for back in row.into_iter().chain([t.get_surface_selected()]) {
            text(&format!("{name} in the list"), tint, back);
        }
        let pill = over(tint, STATUS_TINT, t.get_surface_base());
        text(&format!("{name} pill"), tint, pill);
    }

    let (container, on_container) = (t.get_accent_container(), t.get_accent_on_container());
    button("New VM", on_container, container);
    text("selected name", on_container, t.get_surface_selected());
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
    text("pressed stepper", t.get_text_muted(), stepper);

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

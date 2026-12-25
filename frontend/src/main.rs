fn main() -> Result<(), slint::PlatformError> {
    use slint::ComponentHandle;

    // Lets the desktop match the window to its launcher entry. Not fatal if it's unsupported.
    let _ = slint::set_xdg_app_id("miragevm");
    let backend = vm_ui::backend::Backend::open();
    let ui = vm_ui::build(backend.as_ref().map(|b| b.handler()))?;
    let _poller = backend.map(|b| b.attach(&ui));
    ui.run()
}

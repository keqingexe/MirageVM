fn main() -> Result<(), slint::PlatformError> {
    use slint::ComponentHandle;

    // Lets the desktop match the window to its launcher entry. Not fatal if it's unsupported.
    let _ = slint::set_xdg_app_id("miragevm");
    vm_ui::build(vm_ui::backend::connect())?.run()
}

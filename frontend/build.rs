fn main() {
    // Only the scrollbars and text context menus come from Slint's stock widgets. The rest is
    // drawn in `ui/`, so the style is pinned to dark instead of following the desktop.
    let config = slint_build::CompilerConfiguration::new().with_style("material-dark".into());
    slint_build::compile_with_config("ui/app.slint", config).expect("the Slint UI should compile");
}

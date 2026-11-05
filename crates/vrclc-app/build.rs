fn main() {
    // Slint's own style, so the app looks the same on every distro and desktop.
    let config = slint_build::CompilerConfiguration::new().with_style("fluent".into());
    slint_build::compile_with_config("ui/main.slint", config).expect("Slint UI failed to compile");
}

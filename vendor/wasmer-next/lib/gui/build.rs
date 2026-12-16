fn main() {
    println!("cargo::rerun-if-changed=src/native/retained_surface.m");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos")
        && std::env::var_os("CARGO_FEATURE_WINIT").is_some()
        && std::env::var_os("CARGO_FEATURE_SURFACE").is_some()
    {
        cc::Build::new()
            .file("src/native/retained_surface.m")
            .flag("-fobjc-arc")
            .compile("wasmer_gui_retained_surface");
        for framework in ["AppKit", "QuartzCore", "Metal", "CoreGraphics"] {
            println!("cargo::rustc-link-lib=framework={framework}");
        }
    }
}

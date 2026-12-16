fn main() {
    println!("cargo::rerun-if-changed=src/iosurface.m");
    println!("cargo::rerun-if-changed=src/presentation_feedback.m");

    #[cfg(feature = "iosurface")]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        cc::Build::new()
            .file("src/iosurface.m")
            .file("src/presentation_feedback.m")
            .flag("-fobjc-arc")
            .compile("wasmer_gui_surface_iosurface");
        for framework in [
            "CoreGraphics",
            "Foundation",
            "IOSurface",
            "Metal",
            "QuartzCore",
        ] {
            println!("cargo::rustc-link-lib=framework={framework}");
        }
    }
}

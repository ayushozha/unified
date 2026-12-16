fn main() {
    println!("cargo:rerun-if-changed=src/vt_helper.m");
    cc::Build::new()
        .compiler("/usr/bin/clang")
        .file("src/vt_helper.m")
        .flag("-fobjc-arc")
        .flag("-Wno-unused-parameter")
        .compile("vt_helper");
    for framework in [
        "VideoToolbox",
        "CoreMedia",
        "CoreVideo",
        "CoreFoundation",
        "Foundation",
        "IOSurface",
        "Metal",
    ] {
        println!("cargo:rustc-link-lib=framework={framework}");
    }
}

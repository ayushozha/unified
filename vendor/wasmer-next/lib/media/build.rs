use std::env;
use std::path::PathBuf;
use std::process::Command;

fn run(command: &mut Command) {
    let result = command
        .status()
        .unwrap_or_else(|error| panic!("cannot run {command:?}: {error}"));
    assert!(result.success(), "{command:?} failed with {result}");
}

fn main() {
    if env::var_os("CARGO_FEATURE_APPLE_HOST").is_none()
        || env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos")
    {
        return;
    }
    let arch = match env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
        Ok("aarch64") => "arm64",
        Ok("x86_64") => "x86_64",
        other => panic!("unsupported Apple architecture {other:?}"),
    };
    let output = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo sets OUT_DIR"));
    let library = output.join("libwasmer_media_apple.a");
    let mut archive = Command::new("xcrun");
    archive.args(["--sdk", "macosx", "ar", "rcs"]).arg(&library);
    println!("cargo:rerun-if-changed=native/apple/media_apple.h");
    println!("cargo:rerun-if-changed=native/apple/bitstream.h");
    println!("cargo:rerun-if-changed=native/coreaudio/output.h");
    println!("cargo:rerun-if-env-changed=MACOSX_DEPLOYMENT_TARGET");
    let deployment = env::var("MACOSX_DEPLOYMENT_TARGET").unwrap_or_else(|_| "12.0".into());
    for (source, object, objc) in [
        ("native/apple/media_apple.m", "media_apple.o", true),
        ("native/apple/audio_apple.c", "audio_apple.o", false),
        ("native/coreaudio/output.c", "coreaudio.o", false),
    ] {
        println!("cargo:rerun-if-changed={source}");
        let object = output.join(object);
        let mut compile = Command::new("xcrun");
        compile.args([
            "--sdk", "macosx", "clang", "-arch", arch, "-O2", "-Wall", "-Wextra",
        ]);
        compile.arg(format!("-mmacosx-version-min={deployment}"));
        if objc {
            compile.arg("-fobjc-arc");
        }
        run(compile.args(["-c", source, "-o"]).arg(&object));
        archive.arg(object);
    }
    // ar rcs retains old members when their object filenames change.
    if library.exists() {
        std::fs::remove_file(&library).expect("remove previous Apple media archive");
    }
    run(&mut archive);
    println!("cargo:rustc-link-search=native={}", output.display());
    println!("cargo:rustc-link-lib=static=wasmer_media_apple");
    for framework in [
        "Foundation",
        "CoreFoundation",
        "CoreAudio",
        "CoreMedia",
        "CoreVideo",
        "IOSurface",
        "Metal",
        "VideoToolbox",
        "AudioToolbox",
    ] {
        println!("cargo:rustc-link-lib=framework={framework}");
    }
}

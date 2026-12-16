pub fn main() {
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        // The CLI drives WASIX on the main thread, where RUST_MIN_STACK has no effect.
        println!("cargo:rustc-link-arg-bins=/STACK:8388608");
    }

    let reproducible_build = std::env::var("WASMER_REPRODUCIBLE_BUILD")
        .is_ok_and(|value| matches!(value.as_str(), "1" | "true"));

    if reproducible_build {
        // Avoid using the current time in reproducible builds.
        println!("cargo:rustc-env=WASMER_BUILD_DATE=UNKNOWN");
    } else {
        let date = jiff::Timestamp::now().strftime("%Y-%m-%d");
        println!("cargo:rustc-env=WASMER_BUILD_DATE={date}");
    }
    println!("cargo:rustc-env=WASMER_REPRODUCIBLE_BUILD={reproducible_build}");
}

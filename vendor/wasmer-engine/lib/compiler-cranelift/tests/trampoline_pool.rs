//! This process must not share a global Rayon registry with unrelated tests.
#![cfg(all(feature = "std", not(target_arch = "wasm32")))]

use std::num::NonZero;
use wasmer_compiler::EngineBuilder;
use wasmer_compiler_cranelift::Cranelift;

#[test]
fn ordinary_compilation_leaves_global_pool_configuration_to_the_embedder() {
    let mut config = Cranelift::new();
    config.num_threads(NonZero::new(1).unwrap());
    config.enable_fuel_metering(true);
    let engine = EngineBuilder::new(config).engine();
    let wasm = include_bytes!("../../../benches/mods/counter.wasm");
    engine.validate(wasm).expect("valid module");
    engine.compile(wasm).expect("compile with a private pool");

    // Rayon permits global initialization exactly once in a process.
    rayon::ThreadPoolBuilder::new()
        .num_threads(1)
        .build_global()
        .expect("the compiler must not have initialized the global registry");
}

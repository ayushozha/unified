//! Compilation settings shared by the native package build and the runtime.
use wasmer::{
    Engine, MemoryStyle, Pages,
    sys::{BaseTunables, Cranelift, EngineBuilder, NativeEngineExt},
};

pub(super) const MAX_MODULE: usize = 8 << 20;

pub(super) fn engine(pages: Pages) -> Engine {
    let mut compiler = Cranelift::default();
    compiler.enable_fuel_metering(true);
    compiler.enable_host_interrupts(true);
    let mut engine: Engine = EngineBuilder::new(compiler).into();
    engine.set_tunables(
        BaseTunables::new()
            .with_memory_style(MemoryStyle::Dynamic {
                offset_guard_size: 0,
            })
            .with_cow_memory(pages),
    );
    engine
}

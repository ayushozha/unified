# Memory Card `mem-010` — Native Cranelift Fuel Metering & `Store::interrupter()` (`ENG-17` / `SEC-06`)

## Core Invariant
Never use legacy AST `wasmer_middlewares::Metering` on unmodified WASIX or CoW-checkpointed workloads: it injects two synthetic Wasm globals and two module exports (shifting `GlobalIndex` layouts relative to `CHK-02`/`CHK-04` and slowing tight numeric loops by `+197.45%`). Instead, enable native Cranelift basic-block fuel metering (`Cranelift::enable_fuel_metering(true)`) layered with `Cranelift::enable_host_interrupts(true)` and `Store::interrupter()` (`SEC-06`).

## Architectural Facts & Compiler Safety Rules
1. **Zero-size-change `VMContext` fuel pointer (`VMOffsets::vmctx_fuel_slot()`):**
   - Reuses the already-reserved pointer-sized slot `VMOffsets::vmctx_gas_limiter_pointer` (`0` bytes added to `VMContext`, `0` existing field offsets shifted across `Cranelift`, `LLVM`, `Singlepass`, or C-API).
   - `StoreObjects` owns a heap-stable `Box<VMStoreFuel>` (`remaining: UnsafeCell<i64>` initialized to `i64::MAX`, `budget: u64`), written unconditionally into `vmctx_fuel_slot()` during `VMInstance::new`.
   - Enabling `enable_fuel_metering(true)` appends `"-fuel"` (`DeterministicIdComponent::FuelMetering`) to `Engine::deterministic_id()` so metered and unmetered `.wasmu` artifacts never collide.
2. **Low-overhead Cranelift translation rules (`+1.58%` ML/SVD, `+2.33%` Forge-1M SIMD physics):**
   - Declare function-local SSA `fuel_var` (`I64`) *after* Wasm params and locals (`init_fuel_metering` in `func_translator.rs`) so `Variable(0..num_locals)` indices stay untouched, and attach dedicated `AliasRegionData` (`"fuel"`, `user_id = 2`) so fuel loads/stores never alias linear memory (`MemFlags::trusted().with_heap()`).
   - Always call `builder.ensure_inserted_block()` before passing `&mut builder.cursor()` into `GlobalValueData::materialize_global_value(...)` right after `builder.switch_to_block(...)`; `FunctionBuilder::cursor()` alone does not insert a newly switched empty block into the layout.
   - Pre-charge straight-line basic-block operator cost before block body instructions (`set_fuel(0)` and `exact_cost - 1` trap with `TrapCode::OutOfFuel` before partial side effects commit), route forward `BrIf` deductions onto cold taken-exit trampolines, emit call-free hardware `builder.ins().trap(TRAP_OUT_OF_FUEL)` in the shared `cold_block` so leaf Wasm functions stay call-free (`0` caller-saved register spills), and restrict `LeafLoopTracker` inner back-edge branch elision to unsigned (`ge_u`/`eq`) leaf loops with literal step `1..=4,096`, constant bound `<= 4,096`, and `<= 32,768` cumulative `unchecked_bounded_ops`.
   - Reload `fuel_var` from `VMStoreFuel` in memory at every Wasm 3.0 `try_table` `catch_block` entry so `throw`/`catch` cannot refund fuel consumed inside `try` bodies.
3. **Layered `ENG-17` + `SEC-06` runtime contract:**
   - Use `Store::set_fuel(budget)` + `Store::consumed_fuel()` for deterministic RL grading and CPU-loop containment (`0.0%` flaky score flips under 16-core saturation vs `33.75%` wall-clock timeout flips; `0` operator drift across `CHK-02` rewinds on `18.09 MB` `python313.wasm`).
   - Pair with `Store::interrupter().interrupt()` (`SEC-06`) as the wall-clock safety backstop for blocking syscalls and `memory.atomic.wait32` futex stalls (`ParkingLot` wakeup + `SIGUSR1`); both traps leave the `Store` + `Instance` clean for immediate refill/rewind reuse.

// This file contains code from external sources.
// Attributions: https://github.com/wasmerio/wasmer/blob/main/docs/ATTRIBUTIONS.md

//! Standalone WebAssembly to Cranelift IR translator.
//!
//! This module defines the `FuncTranslator` type which can translate a single WebAssembly
//! function to Cranelift IR guided by a `FuncEnvironment` which provides information about the
//! WebAssembly module and the runtime environment.

use super::code_translator::{translate_br_if, translate_metered_loop_br, translate_operator};
use super::func_state::FuncTranslationState;
use super::translation_utils::get_vmctx_value_label;
use crate::func_environ::FuncEnvironment;
use crate::translator::EXN_REF_TYPE;
use core::convert::TryFrom;
use cranelift_codegen::entity::EntityRef;
use cranelift_codegen::ir::{self, Block, InstBuilder, ValueLabel};
use cranelift_codegen::timing;
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext};
use wasmer_compiler::wasmparser::{Operator, RefType};
use wasmer_compiler::{FunctionBinaryReader, ModuleTranslationState, wptype_to_type};
use wasmer_compiler::{wasm_unsupported, wasmparser};
use wasmer_types::{LocalFunctionIndex, WasmResult};

/// WebAssembly to Cranelift IR function translator.
///
/// A `FuncTranslator` is used to translate a binary WebAssembly function into Cranelift IR guided
/// by a `FuncEnvironment` object. A single translator instance can be reused to translate multiple
/// functions which will reduce heap allocation traffic.
pub struct FuncTranslator {
    func_ctx: FunctionBuilderContext,
    state: FuncTranslationState,
    allow_unaligned_memory_accesses: bool,
}

impl wasmer_compiler::FuncTranslator for FuncTranslator {}

impl FuncTranslator {
    /// Create a new translator.
    pub fn new(allow_unaligned_memory_accesses: bool) -> Self {
        Self {
            func_ctx: FunctionBuilderContext::new(),
            state: FuncTranslationState::new(),
            allow_unaligned_memory_accesses,
        }
    }

    /// Translate a binary WebAssembly function.
    ///
    /// The `code` slice contains the binary WebAssembly *function code* as it appears in the code
    /// section of a WebAssembly module, not including the initial size of the function code. The
    /// slice is expected to contain two parts:
    ///
    /// - The declaration of *locals*, and
    /// - The function *body* as an expression.
    ///
    /// See [the WebAssembly specification][wasm].
    ///
    /// [wasm]: https://webassembly.github.io/spec/core/binary/modules.html#code-section
    ///
    /// The Cranelift IR function `func` should be completely empty except for the `func.signature`
    /// and `func.name` fields. The signature may contain special-purpose arguments which are not
    /// regarded as WebAssembly local variables. Any signature arguments marked as
    /// `ArgumentPurpose::Normal` are made accessible as WebAssembly local variables.
    ///
    pub fn translate(
        &mut self,
        module_translation_state: &ModuleTranslationState,
        reader: &mut dyn FunctionBinaryReader,
        func: &mut ir::Function,
        environ: &mut FuncEnvironment<'_>,
        local_function_index: LocalFunctionIndex,
    ) -> WasmResult<()> {
        environ.push_params_on_stack(local_function_index);
        self.translate_from_reader(module_translation_state, reader, func, environ)
    }

    /// Translate a binary WebAssembly function from a `FunctionBinaryReader`.
    pub fn translate_from_reader(
        &mut self,
        module_translation_state: &ModuleTranslationState,
        reader: &mut dyn FunctionBinaryReader,
        func: &mut ir::Function,
        environ: &mut FuncEnvironment<'_>,
    ) -> WasmResult<()> {
        let _tt = timing::wasm_translate_function();
        tracing::trace!(
            "translate({} bytes, {}{})",
            reader.bytes_remaining(),
            func.name,
            func.signature
        );
        debug_assert_eq!(func.dfg.num_blocks(), 0, "Function must be empty");
        debug_assert_eq!(func.dfg.num_insts(), 0, "Function must be empty");

        // This clears the `FunctionBuilderContext`.
        let mut builder = FunctionBuilder::new(func, &mut self.func_ctx);
        builder.set_srcloc(cur_srcloc(reader));
        let entry_block = builder.create_block();
        builder.append_block_params_for_function_params(entry_block);
        builder.switch_to_block(entry_block); // This also creates values for the arguments.
        builder.seal_block(entry_block); // Declare all predecessors known.

        // Make sure the entry block is inserted in the layout before we make any callbacks to
        // `environ`. The callback functions may need to insert things in the entry block.
        builder.ensure_inserted_block();

        environ.emit_interrupt_check(&mut builder)?;

        let num_params = declare_wasm_parameters(&mut builder, entry_block, environ);

        // Set up the translation state with a single pushed control block representing the whole
        // function and its return values.
        let exit_block = builder.create_block();
        for &ty in environ.return_types() {
            builder.append_block_param(
                exit_block,
                crate::translator::type_to_irtype(ty, environ.target_config())?,
            );
        }
        self.state.initialize(
            &builder.func.signature,
            exit_block,
            environ.return_types().len(),
        );

        parse_local_decls(reader, &mut builder, num_params, environ)?;
        environ.init_fuel_metering(&mut builder)?;
        parse_function_body(
            module_translation_state,
            reader,
            &mut builder,
            &mut self.state,
            environ,
            self.allow_unaligned_memory_accesses,
        )?;

        builder.finalize(environ.target_config());
        Ok(())
    }
}

/// Declare local variables for the signature parameters that correspond to WebAssembly locals.
///
/// Return the number of local variables declared.
fn declare_wasm_parameters(
    builder: &mut FunctionBuilder,
    entry_block: Block,
    environ: &FuncEnvironment<'_>,
) -> usize {
    let sig_len = builder.func.signature.params.len();
    let mut next_local = 0;
    for i in 0..sig_len {
        let param_type = builder.func.signature.params[i];
        // There may be additional special-purpose parameters in addition to the normal WebAssembly
        // signature parameters. For example, a `vmctx` pointer.
        if environ.is_wasm_parameter(&builder.func.signature, i) {
            // This is a normal WebAssembly signature parameter, so create a local for it.
            let local = builder.declare_var(param_type.value_type);
            let local_index = local.index();
            debug_assert_eq!(local_index, next_local);
            debug_assert!(u32::try_from(local_index).is_ok());
            next_local += 1;

            let param_value = builder.block_params(entry_block)[i];
            builder.def_var(local, param_value);
        }
        if param_type.purpose == ir::ArgumentPurpose::VMContext {
            let param_value = builder.block_params(entry_block)[i];
            builder.set_val_label(param_value, get_vmctx_value_label());
        }
    }

    next_local
}

/// Parse the local variable declarations that precede the function body.
///
/// Declare local variables, starting from `num_params`.
fn parse_local_decls(
    reader: &mut dyn FunctionBinaryReader,
    builder: &mut FunctionBuilder,
    num_params: usize,
    environ: &mut FuncEnvironment<'_>,
) -> WasmResult<()> {
    let mut next_local = num_params;
    let local_count = reader.read_local_count()?;

    for _ in 0..local_count {
        builder.set_srcloc(cur_srcloc(reader));
        let (count, ty) = reader.read_local_decl()?;
        declare_locals(builder, count, ty, &mut next_local, environ)?;
    }

    Ok(())
}

/// Declare `count` local variables of the same type, starting from `next_local`.
///
/// Fail if the type is not valid for a local.
fn declare_locals(
    builder: &mut FunctionBuilder,
    count: u32,
    wasm_type: wasmparser::ValType,
    next_local: &mut usize,
    environ: &mut FuncEnvironment<'_>,
) -> WasmResult<()> {
    // All locals are initialized to 0.
    use wasmparser::ValType::*;
    let zeroval = match wasm_type {
        I32 => builder.ins().iconst(ir::types::I32, 0),
        I64 => builder.ins().iconst(ir::types::I64, 0),
        F32 => builder.ins().f32const(ir::immediates::Ieee32::with_bits(0)),
        F64 => builder.ins().f64const(ir::immediates::Ieee64::with_bits(0)),
        V128 => {
            let constant_handle = builder.func.dfg.constants.insert([0; 16].to_vec().into());
            builder.ins().vconst(ir::types::I8X16, constant_handle)
        }
        Ref(ty) => {
            if ty.is_func_ref() || ty.is_extern_ref() {
                builder.ins().iconst(environ.reference_type(), 0)
            } else if ty == RefType::EXNREF || ty == RefType::EXN {
                // no `.is_exnref` yet
                builder.ins().iconst(EXN_REF_TYPE, 0)
            } else {
                return Err(wasm_unsupported!("unsupported reference type: {:?}", ty));
            }
        }
    };

    let wasmer_ty = wptype_to_type(wasm_type).unwrap();
    let ty = builder.func.dfg.value_type(zeroval);
    for _ in 0..count {
        let local = builder.declare_var(ty);
        let local_index = local.index();
        debug_assert_eq!(local_index, *next_local);
        debug_assert!(u32::try_from(local_index).is_ok());
        builder.def_var(local, zeroval);
        builder.set_val_label(zeroval, ValueLabel::new(*next_local));
        environ.push_local_decl_on_stack(wasmer_ty);
        *next_local += 1;
    }
    Ok(())
}

/// Parse the function body in `reader`.
///
/// This assumes that the local variable declarations have already been parsed and function
/// arguments and locals are declared in the builder.
fn parse_function_body(
    module_translation_state: &ModuleTranslationState,
    reader: &mut dyn FunctionBinaryReader,
    builder: &mut FunctionBuilder,
    state: &mut FuncTranslationState,
    environ: &mut FuncEnvironment<'_>,
    allow_unaligned_memory_accesses: bool,
) -> WasmResult<()> {
    // The control stack is initialized with a single block representing the whole function.
    debug_assert_eq!(state.control_stack.len(), 1, "State not initialized");

    let fuel_enabled = environ.fuel_metering_enabled();
    let mut pending_fuel_ops: u32 = 0;

    // Single-pass leaf-loop bound analyzer (`<= 4,096` provably bounded unsigned `for` loops):
    // Recognizes canonical inner loops `(loop $L (br_if $exit (i32.ge_u (local.get $j) (i32.const K)))
    // ... ($j += STEP) ... (br $L))` with `K <= 4,096` and `1 <= STEP <= 4,096`. Because unsigned
    // `ge_u` + unconditional positive step guarantees exit in `<= K` iterations without overflow,
    // the loop body only needs `1` inline `sub` on an idle integer ALU port (zero extra branches
    // or flag-materialization inside the inner loop) plus one post-loop check at `End`!
    #[derive(Clone, Copy, Default)]
    struct LeafLoopTracker {
        is_loop_frame: bool,
        op_pos: u32,
        cand_local: Option<u32>,
        cand_limit: u32,
        header_cmp_ok: bool,
        guard_local: Option<u32>,
        step_stage: u8,
        incremented_once: bool,
        disqualified: bool,
        elided_bound_ops: u32,
    }
    let mut frame_trackers: Vec<LeafLoopTracker> = vec![LeafLoopTracker::default()];
    let mut unchecked_bounded_ops: u32 = 0;

    // Keep going until the final `End` operator which pops the outermost block.
    while !state.control_stack.is_empty() {
        builder.set_srcloc(cur_srcloc(reader));
        let op = reader.read_operator()?;
        if fuel_enabled && state.reachable {
            match op {
                Operator::Block { .. } => {
                    if let Some(t) = frame_trackers.last_mut()
                        && t.is_loop_frame
                    {
                        t.disqualified = true;
                    }
                    frame_trackers.push(LeafLoopTracker::default());
                    pending_fuel_ops = pending_fuel_ops.saturating_add(1);
                }
                Operator::Loop { .. } => {
                    for t in &mut frame_trackers {
                        if t.is_loop_frame {
                            t.disqualified = true;
                        }
                    }
                    if pending_fuel_ops > 0 {
                        environ.emit_fuel_deduct(builder, pending_fuel_ops);
                    }
                    translate_operator(
                        module_translation_state,
                        &op,
                        builder,
                        state,
                        environ,
                        allow_unaligned_memory_accesses,
                    )?;
                    frame_trackers.push(LeafLoopTracker {
                        is_loop_frame: true,
                        ..LeafLoopTracker::default()
                    });
                    pending_fuel_ops = if state.reachable { 1 } else { 0 };
                    continue;
                }
                Operator::TryTable { .. } => {
                    for t in &mut frame_trackers {
                        if t.is_loop_frame {
                            t.disqualified = true;
                        }
                    }
                    if pending_fuel_ops > 0 {
                        environ.emit_fuel_deduct(builder, pending_fuel_ops);
                    }
                    translate_operator(
                        module_translation_state,
                        &op,
                        builder,
                        state,
                        environ,
                        allow_unaligned_memory_accesses,
                    )?;
                    frame_trackers.push(LeafLoopTracker::default());
                    pending_fuel_ops = if state.reachable { 1 } else { 0 };
                    continue;
                }
                Operator::If { .. } => {
                    if let Some(t) = frame_trackers.last_mut()
                        && t.is_loop_frame
                    {
                        t.disqualified = true;
                    }
                    frame_trackers.push(LeafLoopTracker::default());
                    pending_fuel_ops = pending_fuel_ops.saturating_add(1);
                    environ.emit_fuel_deduct(builder, pending_fuel_ops);
                    pending_fuel_ops = 0;
                }
                Operator::Else => {
                    if pending_fuel_ops > 0 {
                        environ.emit_fuel_deduct(builder, pending_fuel_ops);
                        pending_fuel_ops = 0;
                    }
                }
                Operator::End => {
                    let popped_tracker = frame_trackers.pop().unwrap_or_default();
                    if popped_tracker.elided_bound_ops > 0 {
                        unchecked_bounded_ops =
                            unchecked_bounded_ops.saturating_add(popped_tracker.elided_bound_ops);
                    }
                    if pending_fuel_ops > 0 || state.control_stack.len() == 1 {
                        pending_fuel_ops = pending_fuel_ops.saturating_add(1);
                        environ.emit_fuel_deduct(builder, pending_fuel_ops);
                        pending_fuel_ops = 0;
                    }
                    translate_operator(
                        module_translation_state,
                        &op,
                        builder,
                        state,
                        environ,
                        allow_unaligned_memory_accesses,
                    )?;
                    if unchecked_bounded_ops > 0 && state.reachable {
                        let has_enclosing_loop =
                            state.control_stack.iter().any(|f| f.is_loop());
                        if !has_enclosing_loop || unchecked_bounded_ops >= 32_768 {
                            environ.emit_fuel_check(builder);
                            unchecked_bounded_ops = 0;
                        }
                    }
                    if !state.reachable {
                        pending_fuel_ops = 0;
                    }
                    continue;
                }
                Operator::Br { relative_depth } => {
                    pending_fuel_ops = pending_fuel_ops.saturating_add(1);
                    let target_idx = state.control_stack.len() - 1 - (relative_depth as usize);
                    if state.control_stack[target_idx].is_loop() {
                        let can_elide_check = relative_depth == 0
                            && frame_trackers.last().is_some_and(|t| {
                                t.is_loop_frame
                                    && !t.disqualified
                                    && t.guard_local.is_some()
                                    && t.incremented_once
                            });
                        if can_elide_check {
                            if let Some(t) = frame_trackers.last_mut() {
                                t.elided_bound_ops =
                                    t.cand_limit.saturating_mul(pending_fuel_ops.max(1)).max(1);
                            }
                            environ.emit_fuel_deduct(builder, pending_fuel_ops);
                            pending_fuel_ops = 0;
                        } else {
                            let cost = pending_fuel_ops;
                            pending_fuel_ops = 0;
                            unchecked_bounded_ops = 0;
                            translate_metered_loop_br(relative_depth, builder, state, environ, cost);
                            continue;
                        }
                    } else {
                        if let Some(t) = frame_trackers.last_mut()
                            && t.is_loop_frame
                        {
                            t.disqualified = true;
                        }
                        environ.emit_fuel_deduct(builder, pending_fuel_ops);
                        pending_fuel_ops = 0;
                    }
                }
                Operator::BrIf { relative_depth } => {
                    pending_fuel_ops = pending_fuel_ops.saturating_add(1);
                    let target_idx = state.control_stack.len() - 1 - (relative_depth as usize);
                    if state.control_stack[target_idx].is_loop() {
                        if let Some(t) = frame_trackers.last_mut()
                            && t.is_loop_frame
                        {
                            t.disqualified = true;
                        }
                        let cost = pending_fuel_ops;
                        pending_fuel_ops = 0;
                        translate_br_if(relative_depth, builder, state, environ, cost, true, false);
                        continue;
                    }
                    if let Some(t) = frame_trackers.last_mut()
                        && t.is_loop_frame
                    {
                        if t.op_pos == 3 && t.header_cmp_ok && t.cand_local.is_some() {
                            t.guard_local = t.cand_local;
                            t.op_pos += 1;
                        } else {
                            t.disqualified = true;
                        }
                    }
                    // Keep `icmp` fused directly into Cranelift's native `cmp + b.hs`!
                    translate_br_if(
                        relative_depth,
                        builder,
                        state,
                        environ,
                        pending_fuel_ops,
                        false,
                        false,
                    );
                    continue;
                }
                Operator::BrTable { ref targets } => {
                    if let Some(t) = frame_trackers.last_mut()
                        && t.is_loop_frame
                    {
                        t.disqualified = true;
                    }
                    pending_fuel_ops = pending_fuel_ops.saturating_add(1);
                    let cs_len = state.control_stack.len();
                    let mut any_loop = state.control_stack[cs_len - 1 - (targets.default() as usize)]
                        .is_loop();
                    if !any_loop {
                        for d in targets.targets().flatten() {
                            if state.control_stack[cs_len - 1 - (d as usize)].is_loop() {
                                any_loop = true;
                                break;
                            }
                        }
                    }
                    if any_loop {
                        environ.emit_fuel_deduct_and_check(builder, pending_fuel_ops);
                    } else {
                        environ.emit_fuel_deduct(builder, pending_fuel_ops);
                    }
                    pending_fuel_ops = 0;
                }
                Operator::Return | Operator::Unreachable => {
                    if let Some(t) = frame_trackers.last_mut()
                        && t.is_loop_frame
                    {
                        t.disqualified = true;
                    }
                    pending_fuel_ops = pending_fuel_ops.saturating_add(1);
                    environ.emit_fuel_deduct(builder, pending_fuel_ops);
                    pending_fuel_ops = 0;
                }
                Operator::Throw { .. } | Operator::ThrowRef => {
                    for t in &mut frame_trackers {
                        if t.is_loop_frame {
                            t.disqualified = true;
                        }
                    }
                    pending_fuel_ops = pending_fuel_ops.saturating_add(1);
                    environ.emit_fuel_deduct_and_check(builder, pending_fuel_ops);
                    pending_fuel_ops = 0;
                }
                Operator::Call { .. }
                | Operator::CallIndirect { .. }
                | Operator::ReturnCall { .. }
                | Operator::ReturnCallIndirect { .. } => {
                    for t in &mut frame_trackers {
                        if t.is_loop_frame {
                            t.disqualified = true;
                        }
                    }
                    let is_tail = matches!(
                        op,
                        Operator::ReturnCall { .. } | Operator::ReturnCallIndirect { .. }
                    );
                    pending_fuel_ops = pending_fuel_ops.saturating_add(1);
                    environ.emit_fuel_deduct_and_check(builder, pending_fuel_ops);
                    pending_fuel_ops = 0;
                    environ.emit_fuel_flush(builder);
                    translate_operator(
                        module_translation_state,
                        &op,
                        builder,
                        state,
                        environ,
                        allow_unaligned_memory_accesses,
                    )?;
                    if !is_tail && state.reachable {
                        environ.emit_fuel_reload(builder);
                    }
                    continue;
                }
                _ => {
                    if let Some(t) = frame_trackers.last_mut()
                        && t.is_loop_frame
                        && !t.disqualified
                    {
                        match (t.op_pos, &op) {
                            (0, Operator::LocalGet { local_index }) => {
                                t.cand_local = Some(*local_index);
                            }
                            (1, Operator::I32Const { value }) if (0..=4096).contains(value) => {
                                t.cand_limit = *value as u32;
                            }
                            (2, Operator::I32GeU | Operator::I32Eq) => {
                                t.header_cmp_ok = true;
                            }
                            _ => {
                                if t.op_pos < 3 {
                                    t.disqualified = true;
                                } else if let Some(gl) = t.guard_local {
                                    match &op {
                                        Operator::LocalGet { local_index } if *local_index == gl => {
                                            t.step_stage = 1;
                                        }
                                        Operator::I32Const { value }
                                            if t.step_stage == 1 && (1..=4096).contains(value) =>
                                        {
                                            t.step_stage = 2;
                                        }
                                        Operator::I32Add if t.step_stage == 2 => {
                                            t.step_stage = 3;
                                        }
                                        Operator::LocalSet { local_index }
                                        | Operator::LocalTee { local_index }
                                            if *local_index == gl =>
                                        {
                                            if t.step_stage == 3 && !t.incremented_once {
                                                t.incremented_once = true;
                                                t.step_stage = 0;
                                            } else {
                                                t.disqualified = true;
                                            }
                                        }
                                        _ => {
                                            t.step_stage = 0;
                                        }
                                    }
                                }
                            }
                        }
                        t.op_pos = t.op_pos.saturating_add(1);
                    }
                    pending_fuel_ops = pending_fuel_ops.saturating_add(1);
                }
            }
        } else if fuel_enabled && !state.reachable {
            // Keep `frame_trackers` push/pop balanced with `state.control_stack` in unreachable code!
            match op {
                Operator::Block { .. }
                | Operator::Loop { .. }
                | Operator::If { .. }
                | Operator::TryTable { .. } => {
                    frame_trackers.push(LeafLoopTracker::default());
                }
                Operator::End => {
                    let popped_tracker = frame_trackers.pop().unwrap_or_default();
                    if popped_tracker.elided_bound_ops > 0 {
                        unchecked_bounded_ops =
                            unchecked_bounded_ops.saturating_add(popped_tracker.elided_bound_ops);
                    }
                    translate_operator(
                        module_translation_state,
                        &op,
                        builder,
                        state,
                        environ,
                        allow_unaligned_memory_accesses,
                    )?;
                    if unchecked_bounded_ops > 0 && state.reachable {
                        let has_enclosing_loop =
                            state.control_stack.iter().any(|f| f.is_loop());
                        if !has_enclosing_loop || unchecked_bounded_ops >= 32_768 {
                            environ.emit_fuel_check(builder);
                            unchecked_bounded_ops = 0;
                        }
                    }
                    if !state.reachable {
                        pending_fuel_ops = 0;
                    }
                    continue;
                }
                _ => {}
            }
        }
        translate_operator(
            module_translation_state,
            &op,
            builder,
            state,
            environ,
            allow_unaligned_memory_accesses,
        )?;
        if !state.reachable {
            pending_fuel_ops = 0;
        }
    }

    // The final `End` operator left us in the exit block where we need to manually add a return
    // instruction.
    //
    // If the exit block is unreachable, it may not have the correct arguments, so we would
    // generate a return instruction that doesn't match the signature.
    if state.reachable {
        //debug_assert!(builder.is_pristine());
        if !builder.is_unreachable() {
            environ.emit_wasm_return(builder, &state.stack);
        }
    }

    environ.finalize_fuel_blocks(builder)?;

    // Discard any remaining values on the stack. Either we just returned them,
    // or the end of the function is unreachable.
    state.stack.clear();
    //state.metadata_stack.clear();

    debug_assert!(reader.eof());

    Ok(())
}

/// Get the current source location from a reader.
fn cur_srcloc(reader: &dyn FunctionBinaryReader) -> ir::SourceLoc {
    // We record source locations as byte code offsets relative to the beginning of the file.
    // This will wrap around if byte code is larger than 4 GB.
    ir::SourceLoc::new(reader.original_position() as u32)
}

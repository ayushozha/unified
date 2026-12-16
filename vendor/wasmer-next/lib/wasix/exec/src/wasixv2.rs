//! The native `wasixv2` guest ABI: the generated import table, `_start`, the thread entry, the
//! riscv32-shaped signal frame and the vfork return export.

use std::{any::Any, sync::Arc};

use wasmer::{
    Function, FunctionEnv, Global, Imports, Instance, Module, RuntimeError, StoreMut, Value,
};
use wlk_syscalls::{
    Control, GuestEntries, LocalFuture, SignalFrame, Syscalls, TaskId, ThreadRegisters, ThreadStart,
};

use crate::{
    ExecEnv, ExecError, ImportEnv,
    abi::{Abi, AbiInstance, Entry, EntryReturn, Role, Sigreturn, VforkResume},
    asyncify, fork, generated, process, signal, thread,
};

/// The `wasixv2` ABI: modules that import from [`crate::IMPORT_MODULE`] and have no ABI
/// descriptor this host refuses ([`crate::descriptor`]).
pub struct Wasixv2;

/// A source-backed selection; compiled-only entry points stay conservative.
struct AnalyzedWasixv2(crate::table_analysis::TableAnalysis);

impl Wasixv2 {
    pub fn analyzed<S: Syscalls + Control + Send + Sync + 'static>(
        analysis: crate::table_analysis::TableAnalysis,
    ) -> Arc<dyn Abi<S>> {
        Arc::new(AnalyzedWasixv2(analysis))
    }
}

impl<S: Syscalls + Control + Send + Sync + 'static> Abi<S> for AnalyzedWasixv2 {
    fn name(&self) -> &'static str {
        generated::IMPORT_MODULE
    }
    fn matches(&self, module: &Module) -> bool {
        <Wasixv2 as Abi<S>>::matches(&Wasixv2, module)
    }
    fn matches_image(&self, image: &[u8]) -> bool {
        <Wasixv2 as Abi<S>>::matches_image(&Wasixv2, image)
    }
    fn imports(
        &self,
        store: &mut StoreMut<'_>,
        env: &FunctionEnv<ExecEnv<S>>,
        module: &Module,
    ) -> Imports {
        <Wasixv2 as Abi<S>>::imports(&Wasixv2, store, env, module)
    }
    fn bind(
        &self,
        instance: &Instance,
        store: &mut StoreMut<'_>,
        _task: TaskId,
        role: Role,
    ) -> Result<Arc<dyn AbiInstance<S>>, ExecError> {
        bind_v2(instance, store, role, self.0.static_table)
    }
    fn low_guard(&self) -> bool {
        true
    }
}

fn bind_v2<S: Syscalls + Control + Send + Sync + 'static>(
    instance: &Instance,
    store: &mut StoreMut<'_>,
    role: Role,
    cacheable: bool,
) -> Result<Arc<dyn AbiInstance<S>>, ExecError> {
    let exports = &instance.exports;
    crate::exports::check_declared(instance.module())?;
    let entry = match role {
        Role::Process => exports.get_function(generated::guest_exports::START.name)?,
        Role::Thread => exports.get_function(thread::THREAD_ENTRY)?,
    };
    Ok(Arc::new(Wasixv2Instance {
        entries: crate::exports::guest_entries(instance.module()),
        entry: entry.clone(),
        table: crate::function::TableMetadata::bind(instance, store).with_cacheability(cacheable),
        signal: signal::SignalExports::new(instance),
        vfork_return: exports.get_function(process::VFORK_RETURN).ok().cloned(),
    }))
}

/// Whether the ABI descriptor sections of a module are acceptable; logs why not.
fn descriptor_accepted<'a>(sections: impl Iterator<Item = &'a [u8]>) -> bool {
    match crate::descriptor::check(generated::ABI_SECTION, sections) {
        Ok(()) => true,
        Err(err) => {
            tracing::warn!(%err, "refusing a wasixv2 module");
            false
        }
    }
}

/// Why the `wasixv2` module `module` is refused for its ABI descriptor; `None` for an accepted
/// one or a module of another ABI.
pub(crate) fn refused_descriptor(module: &Module) -> Option<crate::descriptor::DescriptorError> {
    module
        .imports()
        .any(|import| import.module() == generated::IMPORT_MODULE)
        .then(|| {
            let sections = module
                .custom_sections(generated::ABI_SECTION)
                .collect::<Vec<_>>();
            crate::descriptor::check(generated::ABI_SECTION, sections.iter().map(|s| &**s)).err()
        })
        .flatten()
}

/// Checks the ABI descriptor of the image `wasm`, if it is a `wasixv2` module, on its bytes:
/// a compiled [`Module`] keeps one custom section of each name, so only the image shows
/// duplicates.
pub fn check_image_descriptor(wasm: &[u8]) -> Result<(), crate::descriptor::DescriptorError> {
    match is_wasixv2_module(wasm) {
        true => {
            crate::descriptor::check(generated::ABI_SECTION, image_descriptors(wasm).into_iter())
        }
        false => Ok(()),
    }
}

/// The contents of the ABI descriptor sections of `wasm`; a malformed module has none.
fn image_descriptors(wasm: &[u8]) -> Vec<&[u8]> {
    use wasmparser::{Parser, Payload};

    Parser::new(0)
        .parse_all(wasm)
        .map_while(Result::ok)
        .filter_map(|payload| match payload {
            Payload::CustomSection(s) if s.name() == generated::ABI_SECTION => Some(s.data()),
            _ => None,
        })
        .collect()
}

/// Whether `wasm` targets the `wasixv2` ABI: it imports something from the `wasixv2` module. Only
/// the import section is parsed; a malformed module is `false`.
pub fn is_wasixv2_module(wasm: &[u8]) -> bool {
    use wasmparser::{Parser, Payload};

    for payload in Parser::new(0).parse_all(wasm) {
        match payload {
            Ok(Payload::ImportSection(imports)) => {
                return imports
                    .into_imports()
                    .any(|import| import.is_ok_and(|i| i.module == generated::IMPORT_MODULE));
            }
            // Sections are ordered, so the imports are behind us once code-related ones start.
            Ok(Payload::FunctionSection(_) | Payload::CodeSectionStart { .. }) | Err(_) => {
                return false;
            }
            Ok(_) => {}
        }
    }
    false
}

impl<S> Abi<S> for Wasixv2
where
    S: Syscalls + Control + Send + Sync + 'static,
{
    fn name(&self) -> &'static str {
        generated::IMPORT_MODULE
    }

    fn matches(&self, module: &Module) -> bool {
        module
            .imports()
            .any(|import| import.module() == generated::IMPORT_MODULE)
            && descriptor_accepted(
                module
                    .custom_sections(generated::ABI_SECTION)
                    .collect::<Vec<_>>()
                    .iter()
                    .map(|s| &**s),
            )
    }

    fn matches_image(&self, image: &[u8]) -> bool {
        is_wasixv2_module(image) && descriptor_accepted(image_descriptors(image).into_iter())
    }

    fn imports(
        &self,
        store: &mut StoreMut<'_>,
        env: &FunctionEnv<ExecEnv<S>>,
        module: &Module,
    ) -> Imports {
        let mut imports = generated::imports(store, env, module);
        if asyncify::instrumented(module) {
            fork::imports(store, env, &mut imports);
        } else {
            fork::unsupported_imports(store, env, &mut imports);
        }
        imports
    }

    fn bind(
        &self,
        instance: &Instance,
        _store: &mut StoreMut<'_>,
        _task: TaskId,
        role: Role,
    ) -> Result<Arc<dyn AbiInstance<S>>, ExecError> {
        bind_v2(instance, _store, role, false)
    }

    fn for_analyzed_image(
        &self,
        _: &Module,
        analysis: crate::table_analysis::TableAnalysis,
    ) -> Option<Arc<dyn Abi<S>>> {
        Some(Self::analyzed(analysis))
    }

    /// libc2 keeps nothing below its stack, and wasixcc links stack-first.
    fn low_guard(&self) -> bool {
        true
    }
}

pub(crate) struct Wasixv2Instance {
    table: crate::function::TableMetadata,
    /// `_start` of a process image, `wasixv2_thread_start` of a thread.
    entry: Function,
    signal: signal::SignalExports,
    /// `wasixv2_vfork_return(pid)`, which libc exports to unwind to the vfork point.
    vfork_return: Option<Function>,
    /// The entries the image exports, for the kernel's checks before a spawn or vfork.
    entries: GuestEntries,
}

impl Wasixv2Instance {
    /// Points a new task's `__stack_pointer` at the top of its stack and its `__tls_base` at
    /// its TLS block, before its entry runs: the guest entry then needs no memory to find them.
    fn set_thread_registers<S: Send + Sync + 'static>(
        &self,
        entry: &Entry<'_, S>,
        registers: ThreadRegisters,
    ) -> Result<(), RuntimeError> {
        entry.with_env(|mut env| {
            let stack_pointer = env.data().stack_pointer.clone();
            let globals = [
                (stack_pointer.as_ref(), Some(registers.stack_pointer)),
                (self.signal.tls_base.as_ref(), registers.tls_base),
            ];
            for (global, value) in globals {
                if let (Some(global), Some(value)) = (global, value) {
                    global.set(&mut env, Value::I32(value as i32))?;
                }
            }
            Ok(())
        })?
    }
}

impl<S: Control + Send + Sync + 'static> AbiInstance<S> for Wasixv2Instance {
    fn guest_entries(&self) -> GuestEntries {
        self.entries
    }
    fn tls_base(&self) -> Option<&Global> {
        self.signal.tls_base.as_ref()
    }
    fn function_table(&self) -> Option<&wasmer::Table> {
        self.table.table()
    }
    fn function_cacheable(&self, _: u32) -> bool {
        self.table.cacheable()
    }
    fn start<'a>(&'a self, entry: &'a Entry<'a, S>) -> LocalFuture<'a, Result<(), RuntimeError>> {
        Box::pin(async move { entry.call("_start", &self.entry, &[]).await.map(drop) })
    }

    // The guest must end with `exit_group`; Linux faults a process whose entry returns.
    fn on_entry_return(&self) -> EntryReturn {
        EntryReturn::Fault
    }

    fn start_thread<'a>(
        &'a self,
        entry: &'a Entry<'a, S>,
        tid: i32,
        start: ThreadStart,
    ) -> LocalFuture<'a, Result<(), RuntimeError>> {
        let args = [Value::I32(tid), Value::I32(start.arg as i32)];
        Box::pin(async move {
            if let Some(registers) = start.registers {
                self.set_thread_registers(entry, registers)?;
            }
            entry
                .call(thread::THREAD_ENTRY, &self.entry, &args)
                .await
                .map(drop)
        })
    }

    fn on_thread_return(&self) -> EntryReturn {
        EntryReturn::Fault
    }

    fn deliver_signal<'a>(
        &'a self,
        env: &'a ImportEnv<'_, S>,
        frame: &'a SignalFrame,
        restart: bool,
    ) -> LocalFuture<'a, Result<Sigreturn, RuntimeError>> {
        Box::pin(async move {
            let (mask, restart) = signal::deliver(env, &self.signal, frame, restart).await?;
            Ok(Sigreturn {
                mask: Some(mask),
                restart,
            })
        })
    }

    fn vfork_resume<'a>(
        &'a self,
        env: &'a ImportEnv<'_, S>,
        _child: TaskId,
        pid: i32,
    ) -> LocalFuture<'a, VforkResume> {
        Box::pin(async move {
            VforkResume::Unwind(process::vfork_return(env, self.vfork_return.as_ref(), pid).await)
        })
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

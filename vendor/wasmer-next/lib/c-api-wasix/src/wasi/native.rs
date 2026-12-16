//! The WASI environment of a native store. Configuration and the process stay outside the store.

#[cfg(test)]
use super::canonical::validate_preopens;
#[cfg(test)]
use super::{ConfigurationError, get_wasi_version, wasi_version_t};
use super::{
    canonical::{self, Bootstrap, Capture},
    entry, exit_trap,
    layer::Layer,
};
use crate::wasm_c_api::{
    externals::ExternOrigin,
    store::{CallOutcome, StoreRef},
};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::Arc,
};
use wasix_exec::{ExecError, HostCallHandoff, HostEnvironment, OwnedEntryWaiter};
use wasix_runtime::{EmbeddingProcess, MachineSyscalls};
use wasmer_api::{
    AsStoreMut, Function, Imports, Instance, Memory, Module, RuntimeError, SharedStore, StoreMut,
    Value,
};

/// Marks a WASI import of a native Store, to bind its memory before instantiation.
pub(super) struct Origin(pub(super) HostEnvironment<MachineSyscalls>);

impl ExternOrigin for Origin {
    fn prebind_memory(&self, store: &mut StoreMut<'_>, memory: &Memory) {
        self.0.prebind_memory(store, memory);
    }
}

pub(crate) struct NativeWasi {
    layer: Rc<Layer>,
    endpoint: Rc<Endpoint>,
    stdout: Option<Arc<Capture>>,
    stderr: Option<Arc<Capture>>,
}

/// What the store's layer knows of one WASI environment.
pub(super) struct Endpoint {
    process: RefCell<Option<EmbeddingProcess>>,
    env: HostEnvironment<MachineSyscalls>,
    /// The environment was deleted.
    closed: Cell<bool>,
    /// An `exec` replaced the image the environment was initialized with.
    replaced: Cell<bool>,
    handoff: RefCell<Option<HostCallHandoff>>,
    selected_start: RefCell<Option<Function>>,
}

impl NativeWasi {
    pub(super) fn new(
        store: &StoreRef,
        args: Vec<String>,
        env: Vec<(String, Vec<u8>)>,
        preopens: Vec<(String, String)>,
        capture_stdout: bool,
        capture_stderr: bool,
    ) -> anyhow::Result<Self> {
        let layer = Layer::of(store)?;
        let Bootstrap {
            process,
            environment,
            input,
            descriptors,
            stdout,
            stderr,
        } = canonical::bootstrap(
            store,
            &layer,
            args,
            env,
            preopens,
            capture_stdout,
            capture_stderr,
        )?;
        let shared = layer
            .store()
            .ok_or_else(|| anyhow::anyhow!("the store is gone"))?;
        // If the preparation below fails, dropping this retires the environment.
        let result = Self {
            layer: layer.clone(),
            endpoint: Rc::new(Endpoint {
                process: RefCell::new(Some(process)),
                env: environment,
                closed: Cell::new(false),
                replaced: Cell::new(false),
                handoff: RefCell::new(None),
                selected_start: RefCell::new(None),
            }),
            stdout,
            stderr,
        };
        // The layer does not know the endpoint until its startup preparation succeeded.
        layer.run(async {
            let process = result
                .endpoint
                .process
                .borrow()
                .as_ref()
                .and_then(EmbeddingProcess::wasix1)
                .cloned()
                .ok_or_else(|| anyhow::anyhow!("process owner is closed"))?;
            process
                .configure_and_prepare_startup(&shared, &result.endpoint.env, input, descriptors)
                .await
                .map_err(anyhow::Error::from)
        })??;
        layer.register(&result.endpoint);
        Ok(result)
    }

    pub(super) fn import_object(
        &self,
        store: &mut StoreMut<'_>,
        module: &Module,
    ) -> anyhow::Result<Imports> {
        canonical::import_object(&self.endpoint.env, store, module)
    }

    pub(super) fn environment(&self) -> &HostEnvironment<MachineSyscalls> {
        &self.endpoint.env
    }

    pub(super) fn initialize(
        &self,
        store: &mut StoreMut<'_>,
        instance: &Instance,
    ) -> anyhow::Result<()> {
        if self.endpoint.closed.get() || self.endpoint.replaced.get() {
            anyhow::bail!("WASI environment is retired or its image was replaced");
        }
        canonical::initialize(
            &self.endpoint.env,
            &self.endpoint.process,
            &self.endpoint.selected_start,
            store,
            instance,
        )
    }

    pub(super) fn read(&self, stderr: bool, buffer: &mut [u8]) -> isize {
        if self.endpoint.closed.get() {
            crate::error::update_last_error("WASI environment is closed");
            return -1;
        }
        let capture = if stderr { &self.stderr } else { &self.stdout };
        match capture {
            Some(capture) => capture.read(buffer) as isize,
            None => {
                crate::error::update_last_error("the stream is inherited, not captured");
                -1
            }
        }
    }

    pub(super) fn close(&mut self) {
        if self.endpoint.closed.replace(true) {
            return;
        }
        let handoff = self.endpoint.handoff.borrow().clone();
        if let Some(handoff) = handoff {
            // The call that continues the `exec` owns the process and retires the image.
            handoff.cancel();
            return;
        }
        let process = self.endpoint.process.borrow_mut().take();
        if let Some(mut process) = process {
            process.close();
        }
        // Inside a call of the store, the retirement waits for the call to return.
        if let Some(store) = self.layer.store() {
            self.layer
                .run_or_defer(Box::pin(retire(self.endpoint.env.clone(), store)));
        }
    }
}

impl Drop for NativeWasi {
    fn drop(&mut self) {
        self.close();
    }
}

/// Deactivates `environment` and drains its loader scope, which closes that scope.
async fn retire(environment: HostEnvironment<MachineSyscalls>, store: SharedStore) {
    let scope = environment.loader_cleanup().clone();
    scope
        .run(async {
            // This runs outside every call of the store, so the store is free.
            let _ = store.try_with(|mut store| environment.deactivate(&mut store));
        })
        .await;
}

/// How an `exec` goes on after the image that called it.
enum Successor {
    /// A worker runs the new image, unless it could not be started.
    Worker(Result<OwnedEntryWaiter, ExecError>),
    /// Another task of the process took the new image over.
    Detached,
}

impl Endpoint {
    pub(super) fn is_open(&self) -> bool {
        !self.closed.get()
    }

    /// Whether `function` is the start function this environment was initialized with.
    fn is_initialized_start(&self, store: &mut StoreMut<'_>, function: &Function) -> bool {
        !self.closed.get()
            && !self.replaced.get()
            && self.env.is_initialized()
            && store.objects_mut().id() == self.env.store_id()
            && self
                .selected_start
                .borrow()
                .as_ref()
                .is_some_and(|selected| selected == function)
    }

    /// Goes on with the `exec` that ended a call of this environment's guest: retires the
    /// old image, runs the new one, and gives the error that the call ends with.
    async fn continue_exec(
        self: Rc<Self>,
        store: SharedStore,
        handoff: HostCallHandoff,
    ) -> RuntimeError {
        self.replaced.set(true);
        *self.handoff.borrow_mut() = Some(handoff.clone());
        // The new image starts once the old one is retired.
        let (retired, predecessor) = tokio::sync::oneshot::channel::<()>();
        // Deleting the environment cancels the `exec`, before the claim and after it.
        if self.closed.get() {
            handoff.cancel();
        }
        let claimed = handoff.claim();
        if self.closed.get() {
            handoff.cancel();
        }
        let successor = match &claimed {
            Err(_) => None,
            Ok(()) if handoff.is_detached() => Some(Successor::Detached),
            Ok(()) if self.closed.get() => Some(Successor::Worker(Err(ExecError::Dropped))),
            Ok(()) => Some(Successor::Worker(handoff.start(Box::pin(async move {
                let _ = predecessor.await;
            })))),
        };
        retire(self.env.clone(), store).await;
        let _ = retired.send(());
        let result = match successor {
            None => {
                handoff.cancel();
                handoff.retire().await;
                return claimed.expect_err("no successor without a failed claim");
            }
            Some(Successor::Worker(Ok(waiter))) => tokio::join!(waiter, handoff.retire()).0,
            Some(Successor::Worker(Err(error))) => {
                handoff.cancel();
                handoff.retire().await;
                Err(error)
            }
            Some(Successor::Detached) => tokio::join!(handoff.wait_detached(), handoff.retire()).0,
        };
        // The process is over: its registration is disarmed, not retired again.
        let process = self.process.borrow_mut().take();
        if let Some(mut process) = process {
            process.released();
        }
        match result {
            Ok(status) => exit_trap(status),
            Err(error) => RuntimeError::user(Box::new(error)),
        }
    }
}

/// An outermost `wasm_func_call` of `function` on a store with the WASI environments
/// `endpoints`. It runs as an async call, so that the guest's WASI imports can wait.
pub(super) async fn call(
    store: SharedStore,
    endpoints: Vec<Rc<Endpoint>>,
    function: Function,
    params: Vec<Value>,
) -> CallOutcome {
    let starts = store
        .try_with(|mut store| {
            endpoints
                .iter()
                .filter(|endpoint| endpoint.is_initialized_start(&mut store, &function))
                .cloned()
                .collect::<Vec<_>>()
        })
        .map_err(|busy| RuntimeError::new(busy.to_string()))?;
    let result = if starts.is_empty() {
        function.call_async(&mut store.clone(), &params).await
    } else {
        // A start function runs as a host entry of its environments, which carries out
        // the unwinds and rewinds an instrumented guest asks for.
        let environments = starts.iter().map(|start| start.env.clone()).collect();
        let scope = entry::Scope::open(environments, store.clone());
        let result = scope.call(&function, &params).await;
        scope.finish().await;
        result
    };
    let error = match result {
        Ok(values) => return Ok(values),
        Err(error) => error,
    };
    if wasix_exec::is_call_handoff(&error) {
        for endpoint in &endpoints {
            let handoff = store
                .try_with(|mut store| endpoint.env.call_handoff(&mut store, &error))
                .ok()
                .flatten();
            if let Some(handoff) = handoff {
                return Err(endpoint.clone().continue_exec(store, handoff).await);
            }
        }
    }
    Err(wasix_exec::thread_exit_status(&error)
        .map(exit_trap)
        .unwrap_or(error))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wasm_c_api::{engine::wasm_engine_new, store::wasm_store_new};

    fn native_backend(environment: &super::super::wasi_env_t) -> &NativeWasi {
        let super::super::WasiBackend::Native(native) = &environment.inner;
        native
    }

    #[test]
    fn duplicate_announced_aliases_fail_before_any_directory_is_mounted() {
        let engine = wasm_engine_new();
        let store = unsafe { wasm_store_new(Some(&engine)) }.unwrap();
        let error = NativeWasi::new(
            &store.inner,
            vec!["duplicates".into()],
            vec![],
            vec![
                ("same".into(), "a directory that does not exist".into()),
                ("same".into(), ".".into()),
            ],
            false,
            false,
        )
        .err()
        .expect("duplicate aliases must fail before mounting the missing directory");
        assert!(matches!(
            error.downcast_ref::<ConfigurationError>(),
            Some(ConfigurationError::Filesystem(message))
                if message == "Found duplicate entry for alias `same`"
        ));
        validate_preopens(&[
            ("same".into(), ".".into()),
            ("same/".into(), ".".into()),
            ("same/.".into(), ".".into()),
        ])
        .expect("distinct legacy aliases remain accepted even when paths normalize equally");
    }

    #[test]
    fn native_config_preserves_lossy_keys_raw_values_order_and_preopen_kinds() {
        use super::super::{
            wasi_config_arg, wasi_config_env, wasi_config_mapdir, wasi_config_new,
            wasi_config_preopen_dir,
        };
        use std::ffi::CString;

        let program = CString::new("program").unwrap();
        let invalid = CString::new(vec![0xff]).unwrap();
        let normalized = CString::new("\u{fffd}").unwrap();
        let other = CString::new("other").unwrap();
        let first = CString::new(vec![0xfe]).unwrap();
        let replacement = CString::new(vec![0x80]).unwrap();
        let root = CString::new("/").unwrap();
        let alias = CString::new("////").unwrap();
        let missing = CString::new("/missing-capi-config-directory").unwrap();
        let mut config = unsafe { wasi_config_new(program.as_ptr()) }.unwrap();
        unsafe {
            wasi_config_arg(&mut config, invalid.as_ptr());
            wasi_config_env(&mut config, invalid.as_ptr(), first.as_ptr());
            wasi_config_env(&mut config, other.as_ptr(), first.as_ptr());
            wasi_config_env(&mut config, normalized.as_ptr(), replacement.as_ptr());
            assert!(wasi_config_preopen_dir(&mut config, root.as_ptr()));
            assert!(wasi_config_mapdir(
                &mut config,
                alias.as_ptr(),
                missing.as_ptr()
            ));
        }
        assert_eq!(config.args, ["program", "\u{fffd}"]);
        assert_eq!(
            config.env,
            [
                ("\u{fffd}".to_owned(), vec![0x80]),
                ("other".to_owned(), vec![0xfe])
            ]
        );
        assert_eq!(config.preopens[0].announced(), "/");
        assert!(config.preopens[0].alias.is_none());
        assert_eq!(config.preopens[1].announced(), "");
        assert_eq!(config.preopens[1].alias.as_deref(), Some(""));
        // Config creation never opens or validates the host directory.
        assert_eq!(config.preopens[1].host, "/missing-capi-config-directory");
        assert!(unsafe { wasi_config_new(invalid.as_ptr()) }.is_none());
    }

    #[test]
    fn native_version_detection_uses_the_first_recognized_function_namespace() {
        let store = wasmer_api::Store::default();
        let module = Module::new(
            &store,
            r#"(module
            (import "wasix_64v1" "memory" (memory 1))
            (import "wasi_unstable" "g" (global i32))
            (import "other" "ignore" (func))
            (import "wasi_snapshot_preview1" "first" (func))
            (import "wasi_unstable" "later" (func)))"#,
        )
        .unwrap();
        assert_eq!(get_wasi_version(&module), Some(wasi_version_t::SNAPSHOT1));
        let memory_only = Module::new(
            &store,
            r#"(module
            (import "wasi_unstable" "memory" (memory 1))
            (import "wasix_32v1" "g" (global i32)))"#,
        )
        .unwrap();
        assert_eq!(get_wasi_version(&memory_only), None);
    }

    #[test]
    fn native_exit_trap_preserves_legacy_status_and_message_bytes() {
        assert_eq!(exit_trap(0).message(), "WASI exited with code: ExitCode::0");
        assert_eq!(
            exit_trap(257).message(),
            "WASI exited with code: ExitCode::1"
        );
        assert_eq!(
            exit_trap(-1).message(),
            "WASI exited with code: ExitCode::65535"
        );
    }

    /// Public constructor/getter/initialize/copy/call with DIFFERENT real
    /// allocations. The observation guest deliberately has NO memory: all its
    /// imports use the environment's explicit current local selection, while
    /// process_vm_* independently resolves that process's remote attachment.
    #[test]
    #[ignore = "needs the engine's host-memory API: wasmerio/wasmer-engine#49"]
    fn public_remote_memory_selection_uses_distinct_shared_backings_and_preserves_private_boundary()
    {
        use super::super::{
            wasi_config_new, wasi_env_delete, wasi_env_initialize_instance, wasi_env_new,
            wasi_get_imports,
        };
        use crate::wasm_c_api::{
            externals::{
                wasm_extern_t, wasm_extern_vec_t, wasm_func_call, wasm_func_copy, wasm_func_t,
                wasm_memory_copy, wasm_memory_data, wasm_memory_data_size, wasm_memory_t,
            },
            instance::{wasm_instance_new, wasm_instance_t},
            module::{wasm_module_new, wasm_module_t},
            store::wasm_store_t,
            types::{wasm_byte_vec_t, wasm_valkind_enum},
            value::{wasm_val_inner, wasm_val_t, wasm_val_vec_t},
        };
        use std::ffi::CString;
        use wasix_exec::{Abi, Wasixv2};
        fn module(store: &mut wasm_store_t, source: &str) -> Box<wasm_module_t> {
            let bytes: wasm_byte_vec_t = wat::parse_str(source).unwrap().into();
            unsafe { wasm_module_new(Some(store), Some(&bytes)) }.unwrap()
        }
        fn function(store: &wasm_store_t, instance: &wasm_instance_t, name: &str) -> wasm_func_t {
            wasm_func_t {
                extern_: wasm_extern_t::new(
                    store.inner.clone(),
                    instance
                        .inner
                        .exports
                        .get_function(name)
                        .unwrap()
                        .clone()
                        .into(),
                ),
            }
        }
        fn call(function: &mut wasm_func_t) -> i32 {
            let args: wasm_val_vec_t = Vec::<wasm_val_t>::new().into();
            let mut results: wasm_val_vec_t = vec![wasm_val_t {
                kind: wasm_valkind_enum::WASM_I32 as u8,
                of: wasm_val_inner { int32_t: -12345 },
            }]
            .into();
            let trap = unsafe { wasm_func_call(Some(function), Some(&args), &mut results) };
            assert!(
                trap.is_none(),
                "{:?}",
                trap.as_ref().map(|trap| trap.inner.message())
            );
            assert_eq!(
                results.as_slice()[0].kind,
                wasm_valkind_enum::WASM_I32 as u8
            );
            unsafe { results.as_slice()[0].of.int32_t }
        }
        fn byte(pointer: *mut u8, address: usize) -> u8 {
            // SAFETY: every offset is explicitly bounded by this fixture's
            // public memory-data-size result; no guest runs concurrently.
            unsafe { pointer.add(address).read() }
        }
        fn put(pointer: *mut u8, address: usize, bytes: &[u8]) {
            // SAFETY: same checked stable allocation and exclusive host phase.
            unsafe {
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), pointer.add(address), bytes.len());
            }
        }
        fn iov(pointer: *mut u8, address: usize, base: u32) {
            put(pointer, address, &base.to_le_bytes());
            put(pointer, address + 4, &1u32.to_le_bytes());
        }
        let engine = wasm_engine_new();
        let mut store = unsafe { wasm_store_new(Some(&engine)) }.unwrap();
        let config =
            unsafe { wasi_config_new(CString::new("remote-selection").unwrap().as_ptr()) }.unwrap();
        let mut environment = unsafe { wasi_env_new(Some(&mut store), config) }.unwrap();
        // Initial private P, different private Q, then real shared A and B.
        let profiles = [(1, false), (2, false), (1, true), (2, true)];
        let mut instances = Vec::new();
        let mut memories = Vec::new();
        let mut pointers = Vec::new();
        for (index, (pages, shared)) in profiles.iter().copied().enumerate() {
            let module = module(
                &mut store,
                &format!(
                    r#"(module
                (import "env" "memory" (memory {pages} 3 {}))
                (import "wasix_32v1" "proc_id" (func (param i32) (result i32)))
                (export "memory" (memory 0))
                (func (export "identity") (result i32) i32.const {}))"#,
                    if shared { "shared" } else { "" },
                    17 + index
                ),
            );
            let mut imports: wasm_extern_vec_t = Vec::<Option<Box<wasm_extern_t>>>::new().into();
            assert!(unsafe {
                wasi_get_imports(
                    Some(&store),
                    Some(&mut environment),
                    Some(&module),
                    &mut imports,
                )
            });
            let mut memory = imports
                .as_slice()
                .iter()
                .flatten()
                .find_map(|value| wasm_memory_t::try_from(value))
                .map(|value| unsafe { wasm_memory_copy(value) })
                .unwrap();
            store
                .inner
                .with_mut(|mut store| {
                    let store = &mut store;
                    assert_eq!(
                        memory.extern_.memory().as_shared(store).is_some(),
                        shared,
                        "sharedness is real engine metadata"
                    );
                })
                .unwrap();
            let pointer = unsafe { wasm_memory_data(Some(&mut memory)) };
            assert!(!pointer.is_null());
            assert_eq!(
                unsafe { wasm_memory_data_size(Some(&memory)) },
                pages as usize * 65536
            );
            assert!(
                !pointers.contains(&pointer),
                "every profile owns a different allocation"
            );
            put(pointer, 0x400, &[31 + index as u8]);
            if pages == 2 {
                put(pointer, 65536 + 0x400, &[71 + index as u8]);
            }
            let mut trap = std::ptr::null_mut();
            let instance = unsafe {
                wasm_instance_new(
                    Some(&mut store),
                    Some(&module),
                    Some(&imports),
                    Some(&mut trap),
                )
            }
            .unwrap();
            assert!(trap.is_null());
            pointers.push(pointer);
            memories.push(memory);
            instances.push(instance);
        }
        assert!(unsafe {
            wasi_env_initialize_instance(&mut environment, &mut store, &mut instances[0])
        });
        let probe = module(
            &mut store,
            r#"(module
            (import "wasixv2" "getpid" (func $pid (result i32)))
            (import "wasixv2" "process_vm_readv" (func $read (param i32 i32 i32 i32 i32 i32) (result i32)))
            (import "wasixv2" "process_vm_writev" (func $write (param i32 i32 i32 i32 i32 i32) (result i32)))
            (func (export "pid") (result i32) call $pid)
            (func (export "read") (result i32)
                call $pid i32.const 256 i32.const 1 i32.const 264 i32.const 1 i32.const 0 call $read)
            (func (export "write") (result i32)
                call $pid i32.const 256 i32.const 1 i32.const 264 i32.const 1 i32.const 0 call $write))"#,
        );
        assert_eq!(probe.inner.imports().memories().count(), 0);
        let reference = store.inner.clone();
        // Test observation only: use the EXISTING core ABI over this EXACT
        // environment. No public C import namespace, kernel process, or memory
        // selection is added, and the probe is never initialized as a WASI image.
        let probe_imports: wasm_extern_vec_t = store
            .inner
            .with_mut(|mut store| {
                let store = &mut store;
                let native = native_backend(&environment);
                let imports =
                    Wasixv2.imports(store, native.environment().environment(), &probe.inner);
                probe
                    .inner
                    .imports()
                    .map(|import| {
                        Some(Box::new(wasm_extern_t::new(
                            reference.clone(),
                            imports.get_export(import.module(), import.name()).unwrap(),
                        )))
                    })
                    .collect::<Vec<_>>()
                    .into()
            })
            .unwrap();
        let mut trap = std::ptr::null_mut();
        let observation = unsafe {
            wasm_instance_new(
                Some(&mut store),
                Some(&probe),
                Some(&probe_imports),
                Some(&mut trap),
            )
        }
        .unwrap();
        assert!(trap.is_null());
        let mut pid = wasm_func_copy(&function(&store, &observation, "pid"));
        let mut read = wasm_func_copy(&function(&store, &observation, "read"));
        let mut write = wasm_func_copy(&function(&store, &observation, "write"));
        let mut old_a = wasm_func_copy(&function(&store, &instances[2], "identity"));
        let process = call(&mut pid);
        assert!(process > 0);
        let store_id = store
            .inner
            .with_mut(|mut store| store.objects_mut().id())
            .unwrap();
        // (explicit LOCAL selection, expected REMOTE selection): private Q
        // never registers; every real shared A/B/A selection does.
        for (phase, (local, remote)) in [(0, 0), (1, 0), (2, 2), (3, 3), (2, 2), (1, 2), (3, 3)]
            .into_iter()
            .enumerate()
        {
            assert!(unsafe {
                wasi_env_initialize_instance(&mut environment, &mut store, &mut instances[local])
            });
            assert_eq!(
                call(&mut old_a),
                19,
                "an old function does not reselect memory by origin"
            );
            assert_eq!(call(&mut pid), process);
            assert_eq!(
                store
                    .inner
                    .with_mut(|mut store| store.objects_mut().id())
                    .unwrap(),
                store_id
            );
            for (index, &pointer) in pointers.iter().enumerate() {
                put(pointer, 0x300, &[101 + index as u8]);
                put(pointer, 0x401, &[111 + index as u8]);
            }
            let selected = pointers[local];
            iov(selected, 0x100, 0x300);
            iov(selected, 0x108, 0x400);
            assert_eq!(call(&mut read), 1, "phase {phase}");
            for (index, &pointer) in pointers.iter().enumerate() {
                assert_eq!(
                    byte(pointer, 0x300),
                    if index == local {
                        31 + remote as u8
                    } else {
                        101 + index as u8
                    },
                    "only selected local memory receives the remote byte; phase {phase}"
                );
            }
            let written = 151 + phase as u8;
            put(selected, 0x301, &[written]);
            iov(selected, 0x100, 0x301);
            iov(selected, 0x108, 0x401);
            assert_eq!(call(&mut write), 1);
            for (index, &pointer) in pointers.iter().enumerate() {
                assert_eq!(
                    byte(pointer, 0x401),
                    if index == remote {
                        written
                    } else {
                        111 + index as u8
                    },
                    "only the captured remote allocation is written; phase {phase}"
                );
            }
            iov(selected, 0x100, 0x300);
            iov(selected, 0x108, 65536 + 0x400);
            let long = profiles[remote].0 == 2;
            assert_eq!(
                call(&mut read),
                if long { 1 } else { -14 },
                "remote bounds follow real selected backing, never another instance's size; phase {phase}"
            );
            if long {
                assert_eq!(byte(selected, 0x300), 71 + remote as u8);
            }
        }
        // Public retirement is unchanged; neither the memoryless observation
        // instance nor copied function handles acquire a new process/MM.
        wasi_env_delete(Some(environment));
        drop(memories);
    }

    #[test]
    fn foreign_instance_metadata_is_rejected_before_attachment_and_selection_survives() {
        let engine = wasm_engine_new();
        let store = unsafe { wasm_store_new(Some(&engine)) }.unwrap();
        let env = NativeWasi::new(
            &store.inner,
            vec!["identity".into()],
            vec![],
            vec![],
            false,
            false,
        )
        .unwrap();
        let source = wat::parse_str(
            r#"(module
                (memory (export "arbitrarily_named_memory") 1)
                (global (export "__wasix_exec_table_stable") i32 (i32.const 1)))"#,
        )
        .unwrap();
        let mut foreign_store = wasmer_api::Store::default();
        let foreign_module = Module::new(&foreign_store, &source).unwrap();
        let foreign = Instance::new(&mut foreign_store, &foreign_module, &Imports::new()).unwrap();
        let local = store
            .inner
            .with_mut(|mut store| {
                let store = &mut store;
                let module = Module::new(store, &source).unwrap();
                Instance::new(store, &module, &Imports::new()).unwrap()
            })
            .unwrap();
        store
            .inner
            .with_mut(|mut store| {
                let store = &mut store;
                env.initialize(store, &local).unwrap();
                let error = env.initialize(store, &foreign).unwrap_err();
                assert!(
                    error
                        .to_string()
                        .contains("instance belongs to another Store")
                );
                // A failed foreign attachment does not prevent explicit reselection.
                env.initialize(store, &local).unwrap();
            })
            .unwrap();
    }
}

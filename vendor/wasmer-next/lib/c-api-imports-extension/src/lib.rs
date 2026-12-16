//! Gives guests that import `wasm_c_api_v0` their imports, as an instance extension: on the
//! WASIX v2 execution lifecycle, or any other that runs [`InstanceExtension`]s.

use std::sync::Arc;

use wasmer_api::{Imports, Instance, Memory, Module, RuntimeError, StoreMut};
use wasmer_c_api_imports::{WasmCapiInstantiationState, provides_wasm_c_api_import};
use wasmer_extension::{CommandScope, InstanceAttachment, InstanceContext, InstanceExtension};

pub use wasmer_c_api_imports::WasmCapiRuntimeHooks;

/// A [`WasmCapiRuntimeHooks`] as an [`InstanceExtension`].
// A newtype because neither the trait nor the hooks are local to this crate.
#[derive(Clone, Debug, Default)]
pub struct WasmCapiExtension(WasmCapiRuntimeHooks);

impl WasmCapiExtension {
    /// Wraps `hooks` for a runtime's instantiation.
    pub fn new(hooks: WasmCapiRuntimeHooks) -> Self {
        Self(hooks)
    }

    /// The extension of one command, whose guests compile the modules they hand
    /// `wasm_module_new` as the command's own are compiled: on its engines and through its
    /// module cache ([`CommandScope::compiler`]).
    pub fn for_command(scope: &mut CommandScope) -> Self {
        let compiler = scope.compiler();
        Self(
            WasmCapiRuntimeHooks::new().with_resolve_module_sync(move |bytes| {
                compiler
                    .compile(&bytes)
                    .map_err(|error| RuntimeError::user(error).into())
            }),
        )
    }
}

impl From<WasmCapiRuntimeHooks> for WasmCapiExtension {
    fn from(hooks: WasmCapiRuntimeHooks) -> Self {
        Self(hooks)
    }
}

impl InstanceExtension for WasmCapiExtension {
    fn preserves_table_signatures(&self) -> bool {
        // The engine C-API binding retains the caller's table only for callback lookup.
        // It never puts that table (or the original instance) in its guest handle map:
        // wasm_table_set/grow and guest-created instances can access only separately
        // created/imported handle-map tables. Keep this invariant when updating the
        // engine's c-api-imports dependency; exposing the caller's table must revoke this.
        true
    }

    fn provides_import(&self, namespace: &str, name: &str) -> bool {
        provides_wasm_c_api_import(namespace, name)
    }

    fn prepare_imports(
        &self,
        module: &Module,
        store: &mut StoreMut<'_>,
        _context: &Arc<dyn InstanceContext>,
        imports: &mut Imports,
    ) -> Result<Option<Box<dyn InstanceAttachment>>, RuntimeError> {
        let state = self
            .0
            .add_imports(module, store, imports)
            .map_err(|error| RuntimeError::user(error.into()))?;
        Ok((!state.is_empty()).then(|| Box::new(Attachment(state)) as Box<dyn InstanceAttachment>))
    }
}

struct Attachment(WasmCapiInstantiationState);

impl InstanceAttachment for Attachment {
    fn configure(
        &mut self,
        _module: &Module,
        store: &mut StoreMut<'_>,
        instance: &Instance,
        memory: &Memory,
    ) -> Result<(), RuntimeError> {
        self.0
            .configure_instance(store, instance, Some(memory))
            .map_err(|error| RuntimeError::user(error.into()))
    }

    fn deactivate(&mut self, store: &mut StoreMut<'_>) {
        self.0.deactivate(store);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    use wasix_runtime::{Machine, ProcessConfig, Stdio};

    const WASIX_GUEST: &str = r#"(module
                (import "wasi_snapshot_preview1" "proc_exit" (func $proc_exit (param i32)))
                (import "wasm_c_api_v0" "wasm_engine_new" (func $wasm_engine_new (result i32)))
                (import "wasm_c_api_v0" "wasm_store_new" (func $wasm_store_new (param i32) (result i32)))
                (import "wasm_c_api_v0" "wasm_module_validate" (func $wasm_module_validate (param i32 i32) (result i32)))
                (import "wasm_c_api_v0" "wasm_module_new" (func $wasm_module_new (param i32 i32) (result i32)))

                (memory (export "memory") 1)
                ;; wasm_byte_vec_t { size: 8, data: 32 }
                (data (i32.const 16) "\08\00\00\00\20\00\00\00")
                ;; Empty wasm module: \0asm + version 1.
                (data (i32.const 32) "\00asm\01\00\00\00")

                (func (export "_start")
                    (local $engine i32)
                    (local $store i32)
                    (local $module i32)

                    (local.set $engine (call $wasm_engine_new))
                    (if (i32.eqz (local.get $engine))
                        (then (call $proc_exit (i32.const 10))))

                    (local.set $store (call $wasm_store_new (local.get $engine)))
                    (if (i32.eqz (local.get $store))
                        (then (call $proc_exit (i32.const 11))))

                    (if (i32.eqz (call $wasm_module_validate (local.get $store) (i32.const 16)))
                        (then (call $proc_exit (i32.const 12))))

                    (local.set $module (call $wasm_module_new (local.get $store) (i32.const 16)))
                    (if (i32.eqz (local.get $module))
                        (then (call $proc_exit (i32.const 13))))
                )
            )"#;

    #[tokio::test]
    async fn original_wasix_c_api_guest_runs_on_v2() {
        tokio::task::LocalSet::new()
            .run_until(async {
                let engine = wasmer_api::Engine::default();
                let calls = Arc::new(AtomicUsize::new(0));
                let hooks = WasmCapiRuntimeHooks::new().with_resolve_module_sync({
                    let calls = calls.clone();
                    move |bytes| {
                        calls.fetch_add(1, Ordering::SeqCst);
                        Ok(Module::new(&engine, bytes)?)
                    }
                });
                let machine = Machine::builder()
                    .instantiation_hook(Arc::new(WasmCapiExtension::new(hooks)))
                    .build();
                let wasm = wat::parse_str(WASIX_GUEST).unwrap();
                for _ in 0..2 {
                    assert_eq!(machine.run_process(&wasm, config()).await.unwrap(), 0);
                }
                assert_eq!(calls.load(Ordering::SeqCst), 2);
            })
            .await;
    }

    /// The caller's callback table never enters the C-API object handle map. Even an active
    /// binding can mutate its own tables without invalidating the caller's cached signature.
    fn reflection_guest(active: bool) -> Vec<u8> {
        let imports = if active {
            r#"
          (import "wasm_c_api_v0" "wasm_engine_new" (func $engine (result i32)))
          (import "wasm_c_api_v0" "wasm_store_new" (func $store (param i32) (result i32)))
          (import "wasm_c_api_v0" "wasm_valtype_new" (func $valtype (param i32) (result i32)))
          (import "wasm_c_api_v0" "wasm_tabletype_new" (func $tabletype (param i32 i32) (result i32)))
          (import "wasm_c_api_v0" "wasm_table_new" (func $table (param i32 i32 i32) (result i32)))
          (import "wasm_c_api_v0" "wasm_table_set" (func $set (param i32 i32 i32) (result i32)))
          (import "wasm_c_api_v0" "wasm_table_grow" (func $grow (param i32 i32 i32) (result i32)))
          (import "wasm_c_api_v0" "wasm_table_size" (func $size (param i32) (result i32)))"#
        } else {
            ""
        };
        let calls = if active {
            r#"
          (i32.store (i32.const 1024) (i32.const 2))
          (i32.store (i32.const 1028) (i32.const 4))
          (local.set $table (call $table (call $store (call $engine))
            (call $tabletype (call $valtype (i32.const 129)) (i32.const 1024)) (i32.const 0)))
          (call $check (call $set (local.get $table) (i32.const 1) (i32.const 0)) (i32.const 1) (i32.const 11))
          (call $check (call $grow (local.get $table) (i32.const 1) (i32.const 0)) (i32.const 1) (i32.const 12))
          (call $check (call $size (local.get $table)) (i32.const 3) (i32.const 13))"#
        } else {
            ""
        };
        wat::parse_str(format!(r#"(module
          {imports}
          (import "wasixv2" "reflect_signature" (func $reflect (param i32 i32 i32 i32 i32 i32 i32) (result i32)))
          (import "wasixv2" "exit_group" (func $exit (param i32)))
          (type $signature (func (result i32)))
          (memory (export "memory") 1)
          (table (export "__indirect_function_table") 2 funcref)
          (elem (i32.const 1) $target)
          (func $target (result i32) (i32.const 17))
          (func $check (param $got i32) (param $expected i32) (param $error i32)
            (if (i32.ne (local.get $got) (local.get $expected)) (then (call $exit (local.get $error)))))
          (func $probe (result i32)
            (call $check (call $reflect (i32.const 1) (i32.const 0) (i32.const 0)
              (i32.const 0) (i32.const 0) (i32.const 512) (i32.const 12)) (i32.const -75) (i32.const 14))
            (i32.load (i32.const 512)))
          (func (export "_start") (local $table i32) (local $cacheable i32)
            (local.set $cacheable (call $probe))
            {calls}
            (call $check (call_indirect (type $signature) (i32.const 1)) (i32.const 17) (i32.const 15))
            (call $check (call $probe) (local.get $cacheable) (i32.const 16))
            (call $exit (local.get $cacheable))))"#)).unwrap()
    }

    #[tokio::test]
    async fn c_api_tables_do_not_invalidate_guest_signature_caches() {
        struct Unknown;
        impl InstanceExtension for Unknown {
            fn prepare_imports(
                &self,
                _: &Module,
                _: &mut StoreMut<'_>,
                _: &Arc<dyn InstanceContext>,
                _: &mut Imports,
            ) -> Result<Option<Box<dyn InstanceAttachment>>, RuntimeError> {
                Ok(None)
            }
        }
        tokio::task::LocalSet::new()
            .run_until(async {
                for active in [false, true] {
                    for unknown in [false, true] {
                        let mut builder = Machine::builder()
                            .instantiation_hook(Arc::new(WasmCapiExtension::default()));
                        if unknown {
                            builder = builder.instantiation_hook(Arc::new(Unknown));
                        }
                        let machine = builder.build();
                        let status = machine
                            .run_process(&reflection_guest(active), config())
                            .await
                            .unwrap();
                        assert_eq!(
                            status,
                            i32::from(!unknown),
                            "active={active}, unknown={unknown}"
                        );
                    }
                }
            })
            .await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn sdk_byte_commands_keep_analysis_with_the_cli_c_api_extension() -> wasmer_sdk::Result<()>
    {
        use wasmer_sdk::{CacheConfig, Wasmer, WasmerConfig};
        let state = tempfile::TempDir::new().unwrap();
        let client = Wasmer::with_config(WasmerConfig {
            cache: CacheConfig {
                root: state.path().to_owned(),
                ..Default::default()
            },
            ..WasmerConfig::default()
        })?;
        let sandbox = client
            .sandboxes()
            .create()
            .extension_per_command(WasmCapiExtension::for_command)
            .await?;
        for active in [false, true] {
            let output = sandbox
                .command_wasm("reflection", reflection_guest(active))
                .output()
                .await?;
            assert_eq!(output.status.code(), 1, "{output:?}");
        }
        sandbox.close().await?;
        client.shutdown().await
    }

    fn config() -> ProcessConfig {
        ProcessConfig {
            args: vec!["wasm-c-api".into()],
            env: vec![],
            stdio: Stdio::from_fns(|_| {}, |_| {}),
        }
    }

    /// The modules a guest hands `wasm_module_new` go to what the command's runtime bound
    /// its scope's compiler to.
    #[tokio::test]
    async fn a_commands_extension_compiles_with_the_commands_compiler() {
        tokio::task::LocalSet::new()
            .run_until(async {
                let mut scope = CommandScope::new();
                let extension = WasmCapiExtension::for_command(&mut scope);
                let engine = wasmer_api::Engine::default();
                let calls = Arc::new(AtomicUsize::new(0));
                let counted = calls.clone();
                scope.into_requests().compiler.bind(move |bytes| {
                    counted.fetch_add(1, Ordering::SeqCst);
                    Ok(Module::new(&engine, bytes)?)
                });
                let machine = Machine::builder()
                    .instantiation_hook(Arc::new(extension))
                    .build();
                let wasm = wat::parse_str(WASIX_GUEST).unwrap();
                assert_eq!(machine.run_process(&wasm, config()).await.unwrap(), 0);
                assert_eq!(calls.load(Ordering::SeqCst), 1);
            })
            .await;
    }

    /// A guest whose runtime bound no compiler gets no module, and says so with its status.
    #[tokio::test]
    async fn a_command_without_a_compiler_compiles_nothing() {
        tokio::task::LocalSet::new()
            .run_until(async {
                let extension = WasmCapiExtension::for_command(&mut CommandScope::new());
                let machine = Machine::builder()
                    .instantiation_hook(Arc::new(extension))
                    .build();
                let wasm = wat::parse_str(WASIX_GUEST).unwrap();
                assert_eq!(machine.run_process(&wasm, config()).await.unwrap(), 13);
            })
            .await;
    }

    /// As an embedder gives it to a sandbox: each command compiles what its guest hands the
    /// C API through its own loader.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_sandbox_gives_its_commands_the_c_api() -> wasmer_sdk::Result<()> {
        use wasmer_sdk::{CacheConfig, Wasmer, WasmerConfig};

        let state = tempfile::TempDir::new().unwrap();
        let client = Wasmer::with_config(WasmerConfig {
            cache: CacheConfig {
                root: state.path().to_owned(),
                ..Default::default()
            },
            ..WasmerConfig::default()
        })?;
        let guest = client
            .packages()
            .load(wat::parse_str(WASIX_GUEST).unwrap())
            .await?;
        let sandbox = client
            .sandboxes()
            .create()
            .package(guest.clone())
            .extension_per_command(WasmCapiExtension::for_command)
            .await?;
        for _ in 0..2 {
            let output = sandbox.command(guest.clone()).output().await?;
            assert_eq!(output.status.code(), 0, "{output:?}");
        }
        sandbox.close().await?;

        // The SDK gives no command the C API by itself.
        let bare = client.sandboxes().create().package(guest.clone()).await?;
        let refused = bare.command(guest).output().await;
        assert!(
            !matches!(&refused, Ok(output) if output.status.code() == 0),
            "{refused:?}"
        );
        bare.close().await?;
        client.shutdown().await
    }

    #[tokio::test]
    async fn imported_memory_is_bound_before_engine_start() {
        tokio::task::LocalSet::new()
            .run_until(async {
                let machine = Machine::builder()
                    .instantiation_hook(Arc::new(WasmCapiExtension::default()))
                    .build();
                let wasm = wat::parse_str(
                    r#"(module
                (import "env" "memory" (memory 1 1))
                (import "wasm_c_api_v0" "wasm_byte_vec_new" (func $new (param i32 i32 i32)))
                (import "wasi_snapshot_preview1" "proc_exit" (func $exit (param i32)))
                (data (i32.const 16) "\ff\ff\ff\ff\ff\ff\ff\ff")
                (func $init (call $new (i32.const 16) (i32.const 0) (i32.const 0)))
                (start $init)
                (func (export "_start")
                    (call $exit (i32.or (i32.load (i32.const 16)) (i32.load (i32.const 20))))))"#,
                )
                .unwrap();
                assert_eq!(machine.run_process(&wasm, config()).await.unwrap(), 0);
            })
            .await;
    }
}

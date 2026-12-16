//! Plain WebAssembly: a module with no system interface, which runs with instance
//! extensions alone.

use std::sync::Arc;

use wasmer::{AsStoreMut, Imports, Instance, InstantiationError, Module, RuntimeError, Store};

use crate::{InstanceAttachment, InstanceContext, InstanceExtension, PendingWork};

/// An instance of a module that is not a WASIX or WASI program (`wasix::Wasix::runs_module`
/// tells which a module is). Its imports come from instance extensions, and its embedder
/// calls its exports itself.
#[must_use = "close the instance once its last call returned, so its extensions let go of it"]
pub struct PlainInstance {
    instance: Instance,
    attachments: Attachments,
}

impl PlainInstance {
    /// Instantiates `module` in `store` with the imports of `extensions`, in their order, and
    /// gives each extension the instance and its memory, the export `memory`.
    ///
    /// A start function runs as the module is instantiated, before the extensions have the
    /// instance: one that calls an extension's import finds it without the instance's memory.
    ///
    /// # Errors
    ///
    /// Returns the engine's error. An extension that fails, or that replaces an import an earlier
    /// extension made, is [`InstantiationError::Start`].
    #[allow(clippy::result_large_err)] // the engine's own error, returned once per instance
    pub fn new(
        store: &mut Store,
        module: &Module,
        extensions: &[Arc<dyn InstanceExtension>],
    ) -> Result<Self, InstantiationError> {
        let mut attachments = Attachments::default();
        match attachments.instantiate(store, module, extensions) {
            Ok(instance) => Ok(Self {
                instance,
                attachments,
            }),
            Err(error) => {
                attachments.deactivate(store);
                Err(error)
            }
        }
    }

    /// The instance, to call its exports.
    #[must_use]
    pub fn instance(&self) -> &Instance {
        &self.instance
    }

    /// Lets the extensions go of the instance, the last one first.
    pub fn close(mut self, store: &mut Store) {
        self.attachments.deactivate(store);
    }
}

/// What the extensions prepared for one instance, in their order.
#[derive(Default)]
struct Attachments(Vec<Box<dyn InstanceAttachment>>);

impl Attachments {
    #[allow(clippy::result_large_err)] // the engine's own error, returned once per instance
    fn instantiate(
        &mut self,
        store: &mut Store,
        module: &Module,
        extensions: &[Arc<dyn InstanceExtension>],
    ) -> Result<Instance, InstantiationError> {
        let context: Arc<dyn InstanceContext> = Arc::new(Unattended);
        let mut imports = Imports::new();
        for extension in extensions {
            let earlier = imports.clone();
            let attachment = extension
                .prepare_imports(module, &mut store.as_store_mut(), &context, &mut imports)
                .map_err(InstantiationError::Start)?;
            self.0.extend(attachment);
            if earlier.into_iter().any(|((namespace, name), value)| {
                imports.get_export(&namespace, &name).as_ref() != Some(&value)
            }) {
                return Err(InstantiationError::Start(RuntimeError::new(
                    "an instance extension replaced an earlier import",
                )));
            }
        }
        let instance = Instance::new(store, module, &imports)?;
        // As every runtime of extensions does: an instance without memory has nothing to give them.
        if let Ok(memory) = instance.exports.get_memory("memory") {
            for attachment in &mut self.0 {
                attachment
                    .configure(module, &mut store.as_store_mut(), &instance, memory)
                    .map_err(InstantiationError::Start)?;
            }
        }
        Ok(instance)
    }

    fn deactivate(&mut self, store: &mut Store) {
        for mut attachment in self.0.drain(..).rev() {
            attachment.deactivate(&mut store.as_store_mut());
        }
    }
}

/// The context of an instance nothing runs but its embedder's own calls: no signal and no
/// kill ever reaches it, and nothing limits its memory below what it declares.
struct Unattended;

impl InstanceContext for Unattended {
    fn pending_work(&self, _store: &mut wasmer::StoreMut<'_>) -> Arc<dyn PendingWork> {
        Arc::new(Never)
    }

    fn memory_limit(&self, _store: &mut wasmer::StoreMut<'_>) -> Option<u64> {
        None
    }
}

struct Never;

impl PendingWork for Never {
    fn is_pending(&self) -> bool {
        false
    }
}

#[cfg(all(test, feature = "sys"))]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use wasmer::{Function, FunctionEnv, FunctionEnvMut, Memory, StoreMut, Value};

    type Events = Arc<Mutex<Vec<&'static str>>>;

    /// Provides `host.peek`, which reads the first byte of the instance's memory.
    struct Peek {
        events: Events,
        replace: bool,
    }
    struct State(Option<Memory>);
    struct Attachment(FunctionEnv<State>, Events);

    impl InstanceExtension for Peek {
        fn provides_import(&self, namespace: &str, name: &str) -> bool {
            (namespace, name) == ("host", "peek")
        }

        fn prepare_imports(
            &self,
            _: &Module,
            store: &mut StoreMut<'_>,
            context: &Arc<dyn InstanceContext>,
            imports: &mut Imports,
        ) -> Result<Option<Box<dyn InstanceAttachment>>, RuntimeError> {
            assert!(!context.pending_work(store).is_pending());
            assert_eq!(context.memory_limit(store), None);
            if imports.get_export("host", "peek").is_some() && !self.replace {
                return Ok(None);
            }
            self.events.lock().unwrap().push("prepare");
            let env = FunctionEnv::new(store, State(None));
            let peek = |env: FunctionEnvMut<State>| -> Result<i32, RuntimeError> {
                let memory = env.data().0.clone();
                let memory = memory.ok_or_else(|| RuntimeError::new("not configured"))?;
                let mut byte = [0];
                memory
                    .view(&env)
                    .read(0, &mut byte)
                    .map_err(|error| RuntimeError::new(error.to_string()))?;
                Ok(byte[0].into())
            };
            imports.define(
                "host",
                "peek",
                Function::new_typed_with_env(store, &env, peek),
            );
            Ok(Some(Box::new(Attachment(env, self.events.clone()))))
        }
    }

    impl InstanceAttachment for Attachment {
        fn configure(
            &mut self,
            _: &Module,
            store: &mut StoreMut<'_>,
            _: &Instance,
            memory: &Memory,
        ) -> Result<(), RuntimeError> {
            self.0.as_mut(store).0 = Some(memory.clone());
            self.1.lock().unwrap().push("configure");
            Ok(())
        }

        fn deactivate(&mut self, store: &mut StoreMut<'_>) {
            self.0.as_mut(store).0 = None;
            self.1.lock().unwrap().push("deactivate");
        }
    }

    fn extensions(events: &Events, replace: &[bool]) -> Vec<Arc<dyn InstanceExtension>> {
        replace
            .iter()
            .map(|&replace| {
                Arc::new(Peek {
                    events: events.clone(),
                    replace,
                }) as Arc<dyn InstanceExtension>
            })
            .collect()
    }

    fn module(store: &Store, wat: &str) -> Module {
        Module::new(store, wat::parse_str(wat).unwrap()).unwrap()
    }

    const PEEKS: &str = r#"(module
        (import "host" "peek" (func $peek (result i32)))
        (memory (export "memory") 1)
        (data (i32.const 0) "\2a")
        (func (export "answer") (result i32) (call $peek)))"#;

    #[test]
    fn a_module_runs_with_the_imports_of_its_extensions_alone() {
        let mut store = Store::default();
        let module = module(&store, PEEKS);
        let events = Events::default();
        let plain =
            PlainInstance::new(&mut store, &module, &extensions(&events, &[false])).unwrap();
        let answer = plain.instance().exports.get_function("answer").unwrap();
        assert_eq!(*answer.call(&mut store, &[]).unwrap(), [Value::I32(42)]);
        plain.close(&mut store);
        assert_eq!(
            *events.lock().unwrap(),
            ["prepare", "configure", "deactivate"]
        );
    }

    #[test]
    fn a_failed_instantiation_lets_the_extensions_go_of_what_they_prepared() {
        let mut store = Store::default();
        let events = Events::default();

        // The second extension replaces what the first one made.
        let peeks = module(&store, PEEKS);
        let replaced = PlainInstance::new(&mut store, &peeks, &extensions(&events, &[false, true]));
        assert!(matches!(replaced, Err(InstantiationError::Start(_))));
        assert_eq!(
            std::mem::take(&mut *events.lock().unwrap()),
            ["prepare", "prepare", "deactivate", "deactivate"]
        );

        // No extension provides `host.other`.
        let unknown = module(
            &store,
            r#"(module
                (import "host" "peek" (func (result i32)))
                (import "host" "other" (func)))"#,
        );
        let unlinked = PlainInstance::new(&mut store, &unknown, &extensions(&events, &[false]));
        assert!(matches!(unlinked, Err(InstantiationError::Link(_))));
        assert_eq!(*events.lock().unwrap(), ["prepare", "deactivate"]);
    }
}

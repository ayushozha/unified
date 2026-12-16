//! The GUI as an instance extension.

use std::sync::Arc;

use wasmer::{FunctionEnv, Imports, Instance, Memory, Module, RuntimeError, StoreMut};
use wasmer_extension::{InstanceAttachment, InstanceContext, InstanceExtension};

use crate::env::GuiEnv;
use crate::{GUI_MODULE_NAME, GuiExtension, GuiInstantiationState};

/// Lets embedders register the extension with what instantiates their guests,
/// such as a WASIX v2 machine (`MachineBuilder::instantiation_hook`). It asks
/// them for the imports of every instance it creates: the main module, each
/// thread, each side module.
impl InstanceExtension for GuiExtension {
    fn provides_import(&self, namespace: &str, _name: &str) -> bool {
        // Any name: one this build does not know is given a stub.
        namespace == GUI_MODULE_NAME
    }

    fn prepare_imports(
        &self,
        module: &Module,
        store: &mut StoreMut<'_>,
        context: &Arc<dyn InstanceContext>,
        imports: &mut Imports,
    ) -> Result<Option<Box<dyn InstanceAttachment>>, RuntimeError> {
        let state = self
            .add_imports(module, store, imports)
            .map_err(runtime_error)?;
        let Some(env) = state.env.clone() else {
            return Ok(None);
        };
        // A program that imports no `sched_yield` of its own (its runtime gives it only what it
        // imports) still has its signals let in where it waits.
        if env.as_ref(store).system_yield.is_none() {
            let system_yield = context.system_yield(store);
            env.as_mut(store).system_yield = system_yield;
        }
        let context = Arc::clone(context);
        env.as_mut(store).pending_work = Some(Box::new(move |store: &mut StoreMut<'_>| {
            context.pending_work(store)
        }));
        Ok(Some(Box::new(Attachment {
            extension: self.clone(),
            env,
        })))
    }
}

/// The GUI half of one instance, from its imports to its end.
struct Attachment {
    extension: GuiExtension,
    env: FunctionEnv<GuiEnv>,
}

impl InstanceAttachment for Attachment {
    fn configure(
        &mut self,
        module: &Module,
        store: &mut StoreMut<'_>,
        instance: &Instance,
        memory: &Memory,
    ) -> Result<(), RuntimeError> {
        let state = GuiInstantiationState {
            env: Some(self.env.clone()),
        };
        self.extension
            .configure_instance(module, store, instance, Some(memory), state)
            .map_err(runtime_error)
    }

    fn deactivate(&mut self, store: &mut StoreMut<'_>) {
        self.env.as_mut(store).release();
    }
}

fn runtime_error(error: anyhow::Error) -> RuntimeError {
    match error.downcast::<RuntimeError>() {
        Ok(error) => error,
        Err(error) => RuntimeError::new(format!("{error:#}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::GuiCtx;

    #[test]
    fn declares_the_imports_of_its_module_and_no_others() {
        let extension = GuiCtx::default().extension();
        let provides =
            |namespace, name| InstanceExtension::provides_import(&extension, namespace, name);
        assert!(provides("wasmer_gui_v0", "wguiCreateInstance"));
        assert!(provides("wasmer_gui_v0", "wguiFromTheFuture"));
        assert!(!provides("wasmer_gui_v9", "wguiCreateInstance"));
        assert!(!provides("wasixv2", "sched_yield"));
    }
}

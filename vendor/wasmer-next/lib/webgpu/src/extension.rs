//! WebGPU as an instance extension.

use std::sync::Arc;

use wasmer::{FunctionEnv, Imports, Instance, Memory, Module, RuntimeError, StoreMut};
use wasmer_extension::{InstanceAttachment, InstanceContext, InstanceExtension};

use crate::env::WebGpuEnv;
use crate::{WebGpuExtension, WebGpuInstantiationState};

/// Lets embedders register the extension with what instantiates their guests,
/// such as a WASIX v2 machine (`MachineBuilder::instantiation_hook`). It asks
/// them for the imports of every instance it creates: the main module, each
/// thread, each side module.
impl InstanceExtension for WebGpuExtension {
    fn provides_import(&self, namespace: &str, name: &str) -> bool {
        crate::provides_import(namespace, name)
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
        #[cfg(not(target_arch = "wasm32"))]
        {
            let context = Arc::clone(context);
            env.as_mut(store).pending_work = Some(Box::new(move |store: &mut StoreMut<'_>| {
                context.pending_work(store)
            }));
        }
        #[cfg(target_arch = "wasm32")]
        let _ = context;
        Ok(Some(Box::new(Attachment {
            extension: self.clone(),
            env,
        })))
    }
}

/// The WebGPU half of one instance, from its imports to its end.
struct Attachment {
    extension: WebGpuExtension,
    env: FunctionEnv<WebGpuEnv>,
}

impl InstanceAttachment for Attachment {
    fn configure(
        &mut self,
        module: &Module,
        store: &mut StoreMut<'_>,
        instance: &Instance,
        memory: &Memory,
    ) -> Result<(), RuntimeError> {
        let state = WebGpuInstantiationState {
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
    use crate::WebGpuCtx;

    #[test]
    fn declares_exactly_the_imports_it_provides() {
        let extension = WebGpuCtx::default().extension();
        let provides =
            |namespace, name| InstanceExtension::provides_import(&extension, namespace, name);
        assert!(provides("wasmer_webgpu_v0", "wgpuCreateInstance"));
        assert!(provides(
            "wasmer_webgpu_v0",
            "wgpuRetainedPresentationRequest"
        ));
        assert!(!provides("wasmer_webgpu_v0", "wgpuFromTheFuture"));
        assert!(!provides("wasmer_webgpu_v9", "wgpuCreateInstance"));
        assert!(!provides("wasixv2", "sched_yield"));
    }
}

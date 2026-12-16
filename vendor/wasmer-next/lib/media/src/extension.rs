//! Media as an instance extension.

use std::sync::Arc;

use wasmer::{Imports, Instance, Memory, Module, RuntimeError, StoreMut};
use wasmer_extension::{InstanceAttachment, InstanceContext, InstanceExtension};

use crate::abi;
use crate::runtime::{register, Handler, Registration};

/// Gives guests their media imports.
///
/// Register it with what instantiates the guests, such as a WASIX v2 machine's builder
/// (`MachineBuilder::instantiation_hook`). All its guests share the handler: use one
/// extension per application.
#[derive(Clone)]
pub struct MediaExtension {
    handler: Arc<dyn Handler>,
}

impl MediaExtension {
    /// An extension whose guests call `handler`.
    pub fn new(handler: Arc<dyn Handler>) -> Self {
        Self { handler }
    }
}

impl InstanceExtension for MediaExtension {
    fn provides_import(&self, namespace: &str, _name: &str) -> bool {
        // Any name: one this build does not know is given a stub.
        namespace == abi::IMPORT_MODULE
    }

    fn prepare_imports(
        &self,
        module: &Module,
        store: &mut StoreMut<'_>,
        context: &Arc<dyn InstanceContext>,
        imports: &mut Imports,
    ) -> Result<Option<Box<dyn InstanceAttachment>>, RuntimeError> {
        let Some(registration) = register(store, module, imports, Arc::clone(&self.handler), None)?
        else {
            return Ok(None);
        };
        let context = Arc::clone(context);
        let system_yield = context.system_yield(store);
        registration.set_system_yield(store, system_yield);
        registration.set_pending_work(store, Box::new(move |store| context.pending_work(store)));
        Ok(Some(Box::new(Attachment(registration))))
    }
}

/// The media half of one instance, from its imports to its end.
struct Attachment(Registration);

impl InstanceAttachment for Attachment {
    fn configure(
        &mut self,
        _module: &Module,
        store: &mut StoreMut<'_>,
        _instance: &Instance,
        memory: &Memory,
    ) -> Result<(), RuntimeError> {
        self.0.bind_memory(store, memory.clone());
        Ok(())
    }

    fn deactivate(&mut self, store: &mut StoreMut<'_>) {
        self.0.release(store);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::Disabled;

    #[test]
    fn declares_the_imports_of_its_module_and_no_others() {
        let extension = MediaExtension::new(Arc::new(Disabled));
        let provides =
            |namespace, name| InstanceExtension::provides_import(&extension, namespace, name);
        assert!(provides("wasmer_media_v0", "wmediaCreateInstance"));
        assert!(provides("wasmer_media_v0", "wmediaFuture"));
        assert!(!provides("wasmer_media_v9", "wmediaCreateInstance"));
        assert!(!provides("wasixv2", "sched_yield"));
    }
}

//! Host aborts: a [`RuntimeError`] that ends a guest invocation for host control flow.

use std::{error::Error, fmt};

use wasmer::RuntimeError;

/// The source of a host abort, wrapping the error the host aborted with.
#[derive(Debug)]
pub struct Abort(Box<dyn Error + Send + Sync>);

impl Abort {
    /// The error the host aborted with, if it is a `T`.
    pub fn downcast_ref<T: Error + 'static>(&self) -> Option<&T> {
        self.0.downcast_ref()
    }
}

impl fmt::Display for Abort {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl Error for Abort {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        Some(self.0.as_ref())
    }
}

/// Creates the [`RuntimeError`] that aborts the current guest invocation with `error`.
pub fn host_abort(error: Box<dyn Error + Send + Sync>) -> RuntimeError {
    // `user` records the Wasm frames that are on the stack, on the backends that have them.
    RuntimeError::user(Box::new(Abort(error)))
}

/// Whether `error` is a host abort.
pub fn is_host_abort(error: &RuntimeError) -> bool {
    error.is::<Abort>()
}

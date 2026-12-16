//! The call loop for an embedder that makes its own calls into WebAssembly.

use std::future::Future;

use wasmer::{Function, RuntimeError, Value};

use crate::Asyncify;

/// How a call goes on once the guest has unwound to the host.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unwound {
    /// Rewind the stack that the header at this address describes, by
    /// calling the function again.
    Rewind {
        /// Address of the header in linear memory.
        header: u64,
    },
    /// End the call with the guest unwound. The call returns what the
    /// function returned while it unwound.
    Finish,
}

/// What an embedder does for [`Asyncify::call_with`].
///
/// The embedder makes every call into WebAssembly itself, so the loop does
/// not depend on how it reaches its store: it may call asynchronously, or
/// through an entry path of its own. Its host functions start an unwind with
/// `asyncify_start_unwind` and end a rewind with `asyncify_stop_rewind`; the
/// loop makes the two calls in between.
pub trait AsyncifyHost {
    /// What a host function leaves for the call when it starts an unwind.
    type Unwind;

    /// Calls `function` with `args`. `function` is the function of the call
    /// and, unless the host makes those calls itself in
    /// [`AsyncifyHost::stop_unwind`] and [`AsyncifyHost::start_rewind`],
    /// `asyncify_stop_unwind` or `asyncify_start_rewind`.
    fn invoke(
        &mut self,
        function: &Function,
        args: &[Value],
    ) -> impl Future<Output = Result<Box<[Value]>, RuntimeError>>;

    /// Takes what a host function left when it started an unwind during the
    /// call of the function that just returned, if one did.
    fn take_unwind(&mut self) -> impl Future<Output = Result<Option<Self::Unwind>, RuntimeError>>;

    /// Runs once the guest has unwound to the host and `asyncify_stop_unwind`
    /// has returned, and says how the call goes on. An error ends the call.
    fn unwound(
        &mut self,
        unwind: Self::Unwind,
    ) -> impl Future<Output = Result<Unwound, RuntimeError>>;

    /// Calls `asyncify_stop_unwind`, once the guest has unwound to the host.
    ///
    /// The default calls it through [`AsyncifyHost::invoke`]. A host that
    /// makes typed calls overrides this and calls
    /// [`Asyncify::stop_unwind_typed`].
    fn stop_unwind(
        &mut self,
        asyncify: &Asyncify,
    ) -> impl Future<Output = Result<(), RuntimeError>> {
        async move {
            let function = asyncify.stop_unwind_function();
            self.invoke(&function, &[]).await.map(drop)
        }
    }

    /// Calls `asyncify_start_rewind` with the address of the header of the
    /// stack to rewind. The function of the call is called again after it.
    ///
    /// The default calls it through [`AsyncifyHost::invoke`]. A host that
    /// makes typed calls overrides this and calls
    /// [`Asyncify::start_rewind_typed`].
    fn start_rewind(
        &mut self,
        asyncify: &Asyncify,
        header: u64,
    ) -> impl Future<Output = Result<(), RuntimeError>> {
        async move {
            let header = asyncify
                .header_ptr(header)
                .map_err(|err| RuntimeError::new(err.to_string()))?;
            let function = asyncify.start_rewind_function();
            self.invoke(&function, &[header]).await.map(drop)
        }
    }

    /// Runs when a call of the function failed. Returns the address of the
    /// header of a stack to rewind instead, as a `longjmp` does, or the error
    /// that ends the call, which is `error` unless the embedder recovers.
    fn failed(&mut self, error: RuntimeError) -> impl Future<Output = Result<u64, RuntimeError>> {
        async move { Err(error) }
    }
}

impl Asyncify {
    /// Calls `function` through `host`, and completes the unwinds that host
    /// functions start during the call.
    ///
    /// After each call of the function, an unwind that
    /// [`AsyncifyHost::take_unwind`] reports is stopped and handed to
    /// [`AsyncifyHost::unwound`]. To rewind, the loop starts the rewind and
    /// calls the function again, until a call returns without an unwind.
    pub async fn call_with<H: AsyncifyHost>(
        &self,
        host: &mut H,
        function: &Function,
        args: &[Value],
    ) -> Result<Box<[Value]>, RuntimeError> {
        loop {
            let result = host.invoke(function, args).await;
            if let Some(values) = self.settle(host, result).await? {
                return Ok(values);
            }
        }
    }

    /// The step of [`Asyncify::call_with`] after one call of the function,
    /// for an embedder whose loop is its own.
    ///
    /// `result` is what the call returned. Returns the values the whole call
    /// ends with, `None` when a rewind was started and the function has to be
    /// called again, or the error the whole call ends with.
    pub async fn settle<H: AsyncifyHost>(
        &self,
        host: &mut H,
        result: Result<Box<[Value]>, RuntimeError>,
    ) -> Result<Option<Box<[Value]>>, RuntimeError> {
        let header = match result {
            Ok(values) => {
                let Some(unwind) = host.take_unwind().await? else {
                    return Ok(Some(values));
                };
                host.stop_unwind(self).await?;
                match host.unwound(unwind).await? {
                    Unwound::Rewind { header } => header,
                    Unwound::Finish => return Ok(Some(values)),
                }
            }
            Err(error) => host.failed(error).await?,
        };
        host.start_rewind(self, header).await?;
        Ok(None)
    }
}

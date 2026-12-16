//! The host's end of a connection to a guest program's server
//! ([`crate::SandboxCore::connect`]).

use std::{
    future::Future,
    io,
    pin::pin,
    sync::{
        Arc, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
};

use futures::future::{Either, select};
use tokio::{
    io::{AsyncWriteExt, ReadHalf, WriteHalf},
    sync::{Mutex, Notify},
};
use wasmer_sdk::net::GuestStream;

use crate::{SdkError, checked_read_size, read_stream, runtime::RuntimeContext};

/// Tells the calls that wait on a connection that it was closed, so that a read or a
/// write the guest never answers does not keep it.
#[derive(Debug, Default)]
struct Closed {
    closed: AtomicBool,
    told: Notify,
}

impl Closed {
    fn close(&self) {
        self.closed.store(true, Ordering::Release);
        self.told.notify_waiters();
    }

    /// Runs `work` until the connection is closed: `None` then.
    async fn until<T>(&self, work: impl Future<Output = T>) -> Option<T> {
        let mut told = pin!(self.told.notified());
        // Waiting before the look, so a close between the two is not missed.
        told.as_mut().enable();
        if self.closed.load(Ordering::Acquire) {
            return None;
        }
        match select(pin!(work), told).await {
            Either::Left((done, _)) => Some(done),
            Either::Right(_) => None,
        }
    }
}

/// A connection to a TCP server that a program of a sandbox listens with. Its two halves
/// are read and written as a process's `stdout` and `stdin` are.
#[derive(Debug, uniffi::Object)]
pub struct GuestStreamCore {
    context: Arc<RuntimeContext>,
    reader: Arc<Mutex<Option<ReadHalf<GuestStream>>>>,
    writer: Arc<Mutex<Option<WriteHalf<GuestStream>>>>,
    /// What was read off the connection for a caller that has not taken it yet.
    kept: Arc<std::sync::Mutex<Option<Vec<u8>>>>,
    closed: Arc<Closed>,
}

impl GuestStreamCore {
    pub(crate) fn new(context: Arc<RuntimeContext>, stream: GuestStream) -> Self {
        let (reader, writer) = tokio::io::split(stream);
        Self {
            context,
            reader: Arc::new(Mutex::new(Some(reader))),
            writer: Arc::new(Mutex::new(Some(writer))),
            kept: Arc::default(),
            closed: Arc::default(),
        }
    }
}

#[uniffi::export]
impl GuestStreamCore {
    /// Reads what the guest wrote next, `max_bytes` at most, and keeps it for
    /// [`Self::take_read`]. `false` at the end of what the guest writes, and once the
    /// connection is closed.
    ///
    /// A read is these two calls because the other language can cancel a call that has
    /// read already, and the bytes of a result nobody takes are lost. Kept here, they
    /// are the next read's: it finds them and reads no more.
    pub async fn read(&self, max_bytes: u64) -> Result<bool, SdkError> {
        let max_bytes = checked_read_size(max_bytes)?;
        let (reader, kept) = (Arc::clone(&self.reader), Arc::clone(&self.kept));
        let closed = Arc::clone(&self.closed);
        self.context
            .until_dropped(async move {
                let read = closed.until(read_stream(&reader, &kept, max_bytes));
                read.await.unwrap_or(Ok(false))
            })
            .await
    }

    /// The bytes [`Self::read`] kept, once. `None` when another call took them.
    pub fn take_read(&self) -> Option<Vec<u8>> {
        self.kept
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }

    /// Writes all of `bytes`, waiting for the guest to read while the connection is full.
    pub async fn write(&self, bytes: Vec<u8>) -> Result<(), SdkError> {
        let (writer, closed) = (Arc::clone(&self.writer), Arc::clone(&self.closed));
        self.context
            .until_dropped(async move {
                let written = closed.until(async {
                    let mut writer = writer.lock().await;
                    let writer = writer.as_mut().ok_or_else(ended)?;
                    writer.write_all(&bytes).await
                });
                written.await.unwrap_or_else(|| Err(ended()))
            })
            .await
    }

    /// Ends what the host writes: the guest reads the end of it, and can still answer.
    pub async fn close_write(&self) -> Result<(), SdkError> {
        let (writer, closed) = (Arc::clone(&self.writer), Arc::clone(&self.closed));
        self.context
            .until_dropped(async move {
                let ending = closed.until(async {
                    let mut writer = writer.lock().await.take();
                    match writer.as_mut() {
                        Some(writer) => writer.shutdown().await,
                        None => Ok(()),
                    }
                });
                ending.await.unwrap_or(Ok(()))
            })
            .await
    }

    /// Closes the connection, whatever waits on it: a read ends, and a write fails.
    pub async fn close(&self) -> Result<(), SdkError> {
        // Told first: the calls that wait hold the halves, and let go of them now.
        self.closed.close();
        let (reader, writer) = (Arc::clone(&self.reader), Arc::clone(&self.writer));
        let kept = Arc::clone(&self.kept);
        self.context
            .io(async move {
                drop(reader.lock().await.take());
                drop(writer.lock().await.take());
                kept.lock().unwrap_or_else(PoisonError::into_inner).take();
                Ok(())
            })
            .await
    }
}

/// What writing to a connection whose writing has ended fails with.
fn ended() -> io::Error {
    io::Error::new(io::ErrorKind::BrokenPipe, "the connection is closed")
}

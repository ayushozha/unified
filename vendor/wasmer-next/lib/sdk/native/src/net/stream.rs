//! The host's end of a connection it opened to a guest program's server
//! ([`crate::Sandbox::connect`]).

use std::{
    fmt, io,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll, Waker},
};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use wlk_abi::Errno;
use wlk_vnet::{BackendStream, MemoryStream, Shutdown};
use wlk_wait::{PollMask, WaitEntry, WaitQueue, WaitRegistration};

/// A connection to a TCP server that a program in a sandbox listens with, made by
/// [`crate::Sandbox::connect`].
///
/// It reads what the program writes and writes what the program reads, with no host
/// port in between. [`AsyncWriteExt::shutdown`](tokio::io::AsyncWriteExt::shutdown) ends
/// the host's writing: the program reads the end of the stream and can still answer.
/// Dropping the stream closes the connection.
pub struct GuestStream {
    stream: Arc<MemoryStream>,
    /// Woken when the stream's readiness changes.
    queue: WaitQueue,
    /// The task that waits to read, and the one that waits to write.
    reading: Option<WaitRegistration>,
    writing: Option<WaitRegistration>,
}

impl GuestStream {
    pub(crate) fn new(stream: Arc<MemoryStream>, queue: WaitQueue) -> Self {
        Self {
            stream,
            queue,
            reading: None,
            writing: None,
        }
    }

    /// Repeats `attempt` until it answers something other than `EAGAIN`, with the task on
    /// the queue in between.
    fn poll<T>(
        queue: &WaitQueue,
        waiting: &mut Option<WaitRegistration>,
        cx: &Context<'_>,
        mut attempt: impl FnMut() -> Result<T, Errno>,
    ) -> Poll<io::Result<T>> {
        let mut done = attempt();
        if matches!(done, Err(Errno::EAGAIN)) {
            // On the queue before the second look, so a wake between the two is not lost.
            *waiting = Some(queue.add(Arc::new(Wake(cx.waker().clone()))));
            done = attempt();
            if matches!(done, Err(Errno::EAGAIN)) {
                return Poll::Pending;
            }
        }
        *waiting = None;
        Poll::Ready(done.map_err(io_error))
    }
}

impl fmt::Debug for GuestStream {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GuestStream")
            .field("guest", &self.stream.peer_addr())
            .finish_non_exhaustive()
    }
}

impl AsyncRead for GuestStream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        if buffer.remaining() == 0 {
            return Poll::Ready(Ok(()));
        }
        let Self {
            stream,
            queue,
            reading,
            ..
        } = self.get_mut();
        let unfilled = buffer.initialize_unfilled();
        let read =
            std::task::ready!(Self::poll(queue, reading, cx, || stream.read(unfilled, false)))?;
        buffer.advance(read);
        Poll::Ready(Ok(()))
    }
}

impl AsyncWrite for GuestStream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        data: &[u8],
    ) -> Poll<io::Result<usize>> {
        if data.is_empty() {
            return Poll::Ready(Ok(0));
        }
        let Self {
            stream,
            queue,
            writing,
            ..
        } = self.get_mut();
        Self::poll(queue, writing, cx, || stream.write(data))
    }

    /// Nothing is held back: what was written is the guest's to read.
    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(match self.stream.shutdown(Shutdown::Write) {
            // The connection is over already, which is all a shutdown asks for.
            Ok(()) | Err(Errno::ENOTCONN) => Ok(()),
            Err(errno) => Err(io_error(errno)),
        })
    }
}

/// Wakes a task when the queue it is on is woken.
struct Wake(Waker);

impl WaitEntry for Wake {
    fn wake(&self, _: PollMask) -> bool {
        self.0.wake_by_ref();
        true
    }
}

/// What a connection's end answered, as the error a host stream gives for it.
pub(crate) fn io_error(errno: Errno) -> io::Error {
    let kind = match errno {
        Errno::ECONNRESET => io::ErrorKind::ConnectionReset,
        Errno::ECONNABORTED => io::ErrorKind::ConnectionAborted,
        Errno::ECONNREFUSED => io::ErrorKind::ConnectionRefused,
        Errno::EPIPE => io::ErrorKind::BrokenPipe,
        Errno::ENOTCONN => io::ErrorKind::NotConnected,
        Errno::ETIMEDOUT => io::ErrorKind::TimedOut,
        _ => io::ErrorKind::Other,
    };
    io::Error::new(
        kind,
        format!("the connection to the guest failed: {errno:?}"),
    )
}

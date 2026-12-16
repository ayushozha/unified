//! The parts of HTTP/1.1 that the SDK's server and its client share. The server answers
//! a guest's requests for the `routes` layer (`routes_layer::server`); the client sends
//! a request to a guest's server for [`crate::Sandbox::fetch`] (`fetch`).
//!
//! Both work on one end of a connection that is in memory, read and written as futures
//! ([`Io`]). A message's head is read across as many reads as it takes ([`Reader`]), and
//! its body is read as it is asked for, framed by a length, in chunks, or by the
//! connection's end ([`Decoder`]). A message is written whole by [`write_message`].
//! Nothing here reads a clock or names an executor.

use super::provider_net::TaskWake;
use crate::{Error, net::Body};
use bytes::{Buf, Bytes, BytesMut};
use futures::{StreamExt, future::poll_fn};
use http::{HeaderMap, HeaderName, HeaderValue, Version, header};
use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
    task::Poll,
};
use wlk_abi::Errno;
use wlk_vnet::{BackendStream, MemoryStream};
use wlk_wait::WaitQueue;

/// The longest head read: the first line and the headers.
pub(super) const MAX_HEAD: usize = 64 * 1024;

/// The most headers a message has.
pub(super) const MAX_HEADERS: usize = 100;

/// How much is read from the guest at a time.
pub(super) const READ_CHUNK: usize = 16 * 1024;

/// The longest size line of a chunk, with its extensions.
const MAX_CHUNK_LINE: usize = 4 * 1024;

/// How many times in a row a connection is read or written without a wait before its
/// task lets the thread's other tasks run. A guest that always has more to read would
/// keep the thread otherwise.
const EAGER_TURNS: u32 = 64;

/// One end of a connection, as futures: the SDK's end of a connection with the guest,
/// which is in memory. A policy that holds a connection reads the guest's first bytes
/// through one too, and writes them on.
pub(super) struct Io<S: ?Sized = MemoryStream> {
    pub(super) stream: Arc<S>,
    /// Woken when the stream's readiness changes.
    queue: WaitQueue,
    /// How many attempts in a row were answered without a wait.
    eager: AtomicU32,
}

impl<S: BackendStream + ?Sized> Io<S> {
    pub(super) fn new(stream: Arc<S>, queue: WaitQueue) -> Arc<Self> {
        Arc::new(Self {
            stream,
            queue,
            eager: AtomicU32::new(0),
        })
    }

    /// Repeats `attempt` until it answers something other than `EAGAIN`, waiting on the
    /// queue in between.
    pub(super) async fn ready<T>(
        &self,
        mut attempt: impl FnMut() -> std::result::Result<T, Errno>,
    ) -> std::result::Result<T, Errno> {
        // Before the attempt, so nothing it answered is held while the task steps aside.
        if self.eager.fetch_add(1, Ordering::Relaxed) >= EAGER_TURNS {
            self.eager.store(0, Ordering::Relaxed);
            step_aside().await;
        }
        let mut registration = None;
        poll_fn(|cx| {
            match attempt() {
                Err(Errno::EAGAIN) => {}
                done => return Poll::Ready(done),
            }
            // On the queue before the second look, so a wake between the two is not lost.
            drop(registration.replace(self.queue.add(Arc::new(TaskWake(cx.waker().clone())))));
            match attempt() {
                Err(Errno::EAGAIN) => {
                    self.eager.store(0, Ordering::Relaxed);
                    Poll::Pending
                }
                done => Poll::Ready(done),
            }
        })
        .await
    }

    pub(super) async fn write_all(&self, data: &[u8]) -> std::result::Result<(), Errno> {
        self.send(data, false).await
    }

    /// Writes all of `data` corked: it waits, and wakes nobody, until a write that is not
    /// corked, [`Io::push`], or the room the connection has is full.
    pub(super) async fn cork(&self, data: &[u8]) -> std::result::Result<(), Errno> {
        self.send(data, true).await
    }

    /// Sends what was corked.
    pub(super) fn push(&self) {
        self.stream.push();
    }

    async fn send(&self, mut data: &[u8], more: bool) -> std::result::Result<(), Errno> {
        while !data.is_empty() {
            let written = self
                .ready(|| match self.stream.write_more(data, more, usize::MAX) {
                    // Corked bytes take room, so with none left they go, and the write
                    // waits for the other end to read, as any write does.
                    Err(Errno::EAGAIN) if self.stream.corked_len() > 0 => {
                        self.stream.push();
                        Err(Errno::EAGAIN)
                    }
                    written => written,
                })
                .await?;
            data = &data[written..];
        }
        Ok(())
    }
}

/// Lets the thread's other tasks run once.
async fn step_aside() {
    let mut stepped = false;
    poll_fn(|cx| {
        if stepped {
            return Poll::Ready(());
        }
        stepped = true;
        cx.waker().wake_by_ref();
        Poll::Pending
    })
    .await;
}

/// What the guest sent, read as it is needed.
pub(super) struct Reader {
    io: Arc<Io>,
    /// Bytes read and not used yet.
    pub(super) buffer: BytesMut,
    /// How much of the buffer's start was searched for the end of what is read next, a
    /// head or a line, and has none. A head or a line that comes a byte at a time is then
    /// searched once and not once per byte.
    searched: usize,
}

impl Reader {
    pub(super) fn new(io: Arc<Io>) -> Self {
        Self {
            io,
            buffer: BytesMut::new(),
            searched: 0,
        }
    }

    /// Reads more into the buffer. `Ok(0)` is the end of what the guest sends.
    pub(super) async fn fill(&mut self) -> std::result::Result<usize, Errno> {
        let Self { io, buffer, .. } = self;
        // Each attempt leaves the buffer whole, so dropping this future loses nothing.
        io.ready(|| {
            let filled = buffer.len();
            // Room for what the guest has sent, which the stream in memory knows, and one
            // byte when it has sent nothing, to read the end or `EAGAIN` with: an attempt
            // does not clear 16 KiB for a guest that sends a little at a time.
            let room = io.stream.input_len().clamp(1, READ_CHUNK);
            buffer.resize(filled + room, 0);
            let read = io.stream.read(&mut buffer[filled..], false);
            buffer.truncate(filled + read.as_ref().map_or(0, |read| *read));
            read
        })
        .await
    }

    /// Reads the next head, across as many reads as it takes.
    pub(super) async fn head(&mut self) -> std::result::Result<Read, Errno> {
        loop {
            if let Some(end) = self.head_end() {
                return Ok(Read::Head(self.take(end)));
            }
            if self.buffer.len() > MAX_HEAD {
                return Ok(Read::TooLong);
            }
            if self.fill().await? == 0 {
                return Ok(Read::End {
                    partial: !self.buffer.is_empty(),
                });
            }
        }
    }

    /// Takes `length` bytes off the start of the buffer.
    pub(super) fn take(&mut self, length: usize) -> BytesMut {
        self.searched = 0;
        self.buffer.split_to(length)
    }

    /// Takes the next line, without its CRLF, once all of it arrived. `Err` when the
    /// line is longer than `longest`.
    fn line(&mut self, longest: usize) -> std::result::Result<Option<BytesMut>, ()> {
        // One byte back, for a CRLF that came in two reads.
        let from = self.searched.saturating_sub(1);
        let end = self.buffer[from..]
            .windows(2)
            .position(|pair| pair == b"\r\n")
            .map(|at| from + at);
        match end {
            Some(end) if end > longest => Err(()),
            Some(end) => {
                let line = self.take(end);
                self.buffer.advance(2);
                Ok(Some(line))
            }
            None if self.buffer.len() > longest + 1 => Err(()),
            None => {
                self.searched = self.buffer.len();
                Ok(None)
            }
        }
    }

    /// Where the head at the start of the buffer ends, once all of it arrived: after its
    /// first empty line.
    fn head_end(&mut self) -> Option<usize> {
        // The empty lines before a head, which HTTP lets a peer send, are not its end.
        loop {
            match &self.buffer[..] {
                [b'\n', ..] => drop(self.take(1)),
                [b'\r', b'\n', ..] => drop(self.take(2)),
                _ => break,
            }
        }
        let bytes = &self.buffer[..];
        // Two bytes back, for an empty line that came in more than one read.
        let mut at = self.searched.saturating_sub(2);
        while at + 1 < bytes.len() {
            if bytes[at] == b'\n' {
                match bytes[at + 1..] {
                    [b'\n', ..] => return Some(at + 2),
                    [b'\r', b'\n', ..] => return Some(at + 3),
                    _ => {}
                }
            }
            at += 1;
        }
        self.searched = bytes.len();
        None
    }
}

/// How reading a head ended.
pub(super) enum Read {
    /// All of it, up to and with its empty line.
    Head(BytesMut),
    /// More than [`MAX_HEAD`] came without its end.
    TooLong,
    /// The other end sends nothing more. `partial` is whether it sent part of a head.
    End { partial: bool },
}

/// The headers of a parsed head, or `None` when one is not a header.
pub(super) fn header_map(headers: &[httparse::Header<'_>]) -> Option<HeaderMap> {
    let mut map = HeaderMap::with_capacity(headers.len());
    for header in headers {
        let name = HeaderName::from_bytes(header.name.as_bytes()).ok()?;
        map.append(name, HeaderValue::from_bytes(header.value).ok()?);
    }
    Some(map)
}

/// The version of a parsed head.
pub(super) fn version(minor: Option<u8>) -> Version {
    match minor {
        Some(0) => Version::HTTP_10,
        _ => Version::HTTP_11,
    }
}

/// Whether `name` frames a message or speaks of its connection. The side that writes the
/// message owns those, and writes them itself rather than take them from its caller.
pub(super) fn frames(name: &HeaderName) -> bool {
    matches!(
        name.as_str(),
        "connection"
            | "content-length"
            | "transfer-encoding"
            | "upgrade"
            | "trailer"
            | "keep-alive"
    )
}

/// Adds a header's line to a head that is being written.
pub(super) fn header_line(head: &mut Vec<u8>, name: &str, value: &[u8]) {
    head.extend_from_slice(name.as_bytes());
    head.extend_from_slice(b": ");
    head.extend_from_slice(value);
    head.extend_from_slice(b"\r\n");
}

/// How a message's body is told from what follows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Sent {
    /// The message has no body.
    None,
    Length(u64),
    Chunked,
    /// The body ends with the connection: all an HTTP/1.0 client reads without a length.
    UntilClose,
}

impl Sent {
    /// Adds the header that says how the body is framed, where one does.
    pub(super) fn header(self, head: &mut Vec<u8>) {
        match self {
            Self::Length(length) => {
                header_line(head, "content-length", length.to_string().as_bytes());
            }
            Self::Chunked => header_line(head, "transfer-encoding", b"chunked"),
            Self::None | Self::UntilClose => {}
        }
    }
}

/// Why a message was not written whole.
pub(super) enum Unsent {
    /// The body failed.
    Body(Error),
    /// The body ended this many bytes short of its length.
    Short(u64),
    /// The other end stopped reading: it closed or reset the connection.
    Gone,
}

impl From<Errno> for Unsent {
    fn from(_: Errno) -> Self {
        Self::Gone
    }
}

/// Writes a message: `head`, then `body` as `sent` frames it. All of it is written corked
/// and goes when the body has to be waited for, when the connection's room is full, and
/// at the end, whole or not: a head and a body that is all there reach the other end at
/// once, and so does each chunk with its frame.
pub(super) async fn write_message<S: BackendStream + ?Sized>(
    io: &Io<S>,
    head: &[u8],
    body: Body,
    sent: Sent,
) -> std::result::Result<(), Unsent> {
    let written = write_corked(io, head, body, sent).await;
    io.push();
    written
}

async fn write_corked<S: BackendStream + ?Sized>(
    io: &Io<S>,
    head: &[u8],
    mut body: Body,
    sent: Sent,
) -> std::result::Result<(), Unsent> {
    io.cork(head).await?;
    match sent {
        Sent::None => {}
        Sent::Length(mut left) => {
            while left > 0 {
                let chunk = next_chunk(io, &mut body).await.ok_or(Unsent::Short(left))?;
                let chunk = chunk.map_err(Unsent::Body)?;
                let part = usize::try_from(left).unwrap_or(usize::MAX).min(chunk.len());
                io.cork(&chunk[..part]).await?;
                left -= part as u64;
            }
        }
        Sent::Chunked => {
            while let Some(chunk) = next_chunk(io, &mut body).await {
                let chunk = chunk.map_err(Unsent::Body)?;
                // An empty chunk would end the body.
                if !chunk.is_empty() {
                    io.cork(format!("{:x}\r\n", chunk.len()).as_bytes()).await?;
                    io.cork(&chunk).await?;
                    io.cork(b"\r\n").await?;
                }
            }
            io.cork(b"0\r\n\r\n").await?;
        }
        Sent::UntilClose => {
            while let Some(chunk) = next_chunk(io, &mut body).await {
                io.cork(&chunk.map_err(Unsent::Body)?).await?;
            }
        }
    }
    Ok(())
}

/// The body's next chunk. What was corked goes first when the body has none yet.
async fn next_chunk<S: BackendStream + ?Sized>(
    io: &Io<S>,
    body: &mut Body,
) -> Option<crate::Result<Bytes>> {
    poll_fn(|cx| {
        let next = body.poll_next_unpin(cx);
        if next.is_pending() {
            io.push();
        }
        next
    })
    .await
}

/// The elements of a header that is a list, over every line of it.
pub(super) fn list<'a>(
    headers: &'a HeaderMap,
    name: &HeaderName,
) -> impl Iterator<Item = &'a [u8]> {
    headers
        .get_all(name)
        .into_iter()
        .flat_map(|value| value.as_bytes().split(|byte| *byte == b','))
        .map(<[u8]>::trim_ascii)
}

/// A message's `Content-Length`: `Ok(None)` without one, `Err` when it is not a number or
/// is given twice with different values.
pub(super) fn content_length(headers: &HeaderMap) -> std::result::Result<Option<u64>, ()> {
    let mut length = None;
    for element in list(headers, &header::CONTENT_LENGTH) {
        if element.is_empty() || !element.iter().all(u8::is_ascii_digit) {
            return Err(());
        }
        let value = std::str::from_utf8(element)
            .ok()
            .and_then(|digits| digits.parse::<u64>().ok())
            .ok_or(())?;
        if length.is_some_and(|length| length != value) {
            return Err(());
        }
        length = Some(value);
    }
    Ok(length)
}

/// Where the reading of a message's body stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Decode {
    /// This much of a body with a length is still to come.
    Length(u64),
    /// A chunk's size line is next.
    Size,
    /// This much of a chunk is still to come.
    Chunk(u64),
    /// The CRLF that ends a chunk is next.
    ChunkEnd,
    /// The trailer section is next, of which this much was read.
    Trailers(usize),
    /// The body is all the guest sends until it ends the connection.
    ToEnd,
    /// The whole body was read: the next message follows.
    Done,
    /// The body cannot be read further, and neither can what follows it.
    Broken,
}

/// A message's body being read off the connection.
pub(super) struct Decoder {
    pub(super) reader: Reader,
    pub(super) state: Decode,
    /// Whose body it is, for what an error says: `request` or `response`.
    pub(super) of: &'static str,
}

impl Decoder {
    /// The body's next bytes. `Ok(None)` is its end.
    pub(super) async fn next(&mut self) -> io::Result<Option<Bytes>> {
        let step = self.step().await;
        if step.is_err() {
            self.state = Decode::Broken;
        }
        step
    }

    // The state moves only after an await returned, so dropping this future part way
    // leaves the body where it was.
    async fn step(&mut self) -> io::Result<Option<Bytes>> {
        loop {
            match self.state {
                Decode::Done => return Ok(None),
                Decode::Broken => return Err(cut_short(self.of)),
                Decode::Length(0) => self.state = Decode::Done,
                Decode::ToEnd => {
                    if self.reader.buffer.is_empty()
                        && self
                            .reader
                            .fill()
                            .await
                            .map_err(|errno| failed(self.of, errno))?
                            == 0
                    {
                        self.state = Decode::Done;
                    } else {
                        let all = self.reader.buffer.len();
                        return Ok(Some(self.reader.take(all).freeze()));
                    }
                }
                Decode::Chunk(0) => self.state = Decode::ChunkEnd,
                Decode::Length(left) => {
                    let bytes = self.take(left).await?;
                    self.state = Decode::Length(left - bytes.len() as u64);
                    return Ok(Some(bytes));
                }
                Decode::Chunk(left) => {
                    let bytes = self.take(left).await?;
                    self.state = Decode::Chunk(left - bytes.len() as u64);
                    return Ok(Some(bytes));
                }
                Decode::Size => {
                    let line = self.line(MAX_CHUNK_LINE).await?;
                    // Extensions follow the size after `;`, and mean nothing here.
                    let digits = line[..]
                        .split(|byte| *byte == b';')
                        .next()
                        .unwrap_or_default();
                    let size = std::str::from_utf8(digits.trim_ascii())
                        .ok()
                        .filter(|digits| digits.bytes().all(|digit| digit.is_ascii_hexdigit()))
                        .and_then(|digits| u64::from_str_radix(digits, 16).ok())
                        .ok_or_else(|| garbled(self.of))?;
                    self.state = match size {
                        0 => Decode::Trailers(0),
                        size => Decode::Chunk(size),
                    };
                }
                Decode::ChunkEnd => {
                    if !self.line(0).await?.is_empty() {
                        return Err(garbled(self.of));
                    }
                    self.state = Decode::Size;
                }
                // Trailers are read and dropped.
                Decode::Trailers(read) => {
                    let line = self.line(MAX_HEAD.saturating_sub(read)).await?;
                    self.state = match line.len() {
                        0 => Decode::Done,
                        length => Decode::Trailers(read + length + 2),
                    };
                }
            }
        }
    }

    /// The next bytes the guest sent, `most` of them at most and one at least.
    async fn take(&mut self, most: u64) -> io::Result<Bytes> {
        let of = self.of;
        if self.reader.buffer.is_empty()
            && self
                .reader
                .fill()
                .await
                .map_err(|errno| failed(of, errno))?
                == 0
        {
            return Err(cut_short(of));
        }
        let length = usize::try_from(most)
            .unwrap_or(usize::MAX)
            .min(self.reader.buffer.len());
        Ok(self.reader.take(length).freeze())
    }

    /// The next line, without its CRLF, which is `longest` bytes at most.
    async fn line(&mut self, longest: usize) -> io::Result<BytesMut> {
        let of = self.of;
        loop {
            if let Some(line) = self.reader.line(longest).map_err(|()| garbled(of))? {
                return Ok(line);
            }
            if self
                .reader
                .fill()
                .await
                .map_err(|errno| failed(of, errno))?
                == 0
            {
                return Err(cut_short(of));
            }
        }
    }
}

fn cut_short(of: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::UnexpectedEof,
        format!("the guest closed the connection before the end of the {of}'s body"),
    )
}

fn garbled(of: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("the {of}'s chunked body cannot be read"),
    )
}

fn failed(of: &str, errno: Errno) -> io::Error {
    io::Error::other(format!("reading the {of}'s body failed: {errno:?}"))
}

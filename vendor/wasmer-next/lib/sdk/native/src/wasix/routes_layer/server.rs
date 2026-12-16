//! The `routes` layer's HTTP/1.1 server: one guest connection, served a request at a
//! time.
//!
//! The server is small on purpose, and the same code wherever the SDK runs: it reads no
//! clock and names no executor. It parses a request's head with `httparse` and does the
//! rest itself:
//!
//! - a head is read across as many reads as it takes, and refused past [`MAX_HEAD`];
//! - bodies are framed by `Content-Length` or in chunks, in both directions, and move as
//!   streams, so nothing holds a whole body;
//! - `Expect: 100-continue` is answered when the request's body is first read;
//! - a connection's requests are served one after another, until `Connection: close` or
//!   the guest stops;
//! - a guest that shuts its write side after its request is still answered, and one that
//!   closes its socket or resets the connection has its answer dropped;
//! - a response that cannot be finished ends in a reset, so no guest takes the part of a
//!   body for the whole.
//!
//! It never switches protocols: `Upgrade` is ignored, as HTTP allows.

use super::forward;
pub(in crate::wasix) use crate::wasix::http1::Io;
use crate::{
    Error, Result,
    net::{Answer, Body, Request, Response},
    wasix::http1::{
        Decode, Decoder, MAX_HEADERS, Read, Reader, Sent, content_length, frames, header_line,
        header_map, list, version, write_message,
    },
};
use bytes::Bytes;
use futures::{
    FutureExt,
    channel::oneshot,
    future::{Either, select},
};
use http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, Version, header};
use std::{future::Future, io, panic::AssertUnwindSafe, pin::pin, sync::Arc};
use wasmer_package::http::HttpClient;
use wlk_abi::Errno;
use wlk_vnet::{BackendStream, Shutdown, StreamState};

/// How much of a request's body the server reads past, when the answer left it unread, to
/// serve the connection's next request. With more left, or with a body in chunks, whose
/// length nobody knows, the connection is closed instead.
const SKIP_LIMIT: u64 = 256 * 1024;

/// What tells a guest that waits for it to send its request's body.
const CONTINUE: &[u8] = b"HTTP/1.1 100 Continue\r\n\r\n";

impl<S: BackendStream + ?Sized> Io<S> {
    /// Reads what the guest sent. `Ok(0)` is the end of it.
    pub(super) async fn read(&self, buffer: &mut [u8]) -> std::result::Result<usize, Errno> {
        self.ready(|| self.stream.read(buffer, false)).await
    }
}

impl Io {
    /// Resolves once the connection is gone: the guest reset it or closed its socket, and
    /// reads nothing more. A guest that only shut its write side still reads.
    pub(in crate::wasix) async fn gone(&self) {
        let gone = || {
            if self.stream.state() == StreamState::Closed || self.stream.peer_closed() {
                Ok(())
            } else {
                Err(Errno::EAGAIN)
            }
        };
        let _ = self.ready(gone).await;
    }

    /// Runs `work` for as long as the connection lasts.
    async fn while_open<T>(&self, work: impl Future<Output = T>) -> Option<T> {
        match select(pin!(work), pin!(self.gone())).await {
            Either::Left((done, _)) => Some(done),
            Either::Right(_) => None,
        }
    }
}

/// Shuts the connection when its server ends, however that is. An answer that still
/// holds the request's body then reads its end instead of waiting.
struct Hangup(Arc<Io>);

impl Drop for Hangup {
    fn drop(&mut self) {
        // A connection that was reset is over already, and a write side shut after the
        // reset would have the guest read an end before it reads the reset.
        if self.0.stream.state() != StreamState::Closed {
            let _ = self.0.stream.shutdown(Shutdown::Both);
        }
    }
}

/// What a connection is served with: the route the guest connected to.
pub(super) struct Route {
    /// The name the guest resolved.
    pub(super) name: String,
    pub(super) port: u16,
    pub(super) answer: Answer,
    /// The client's HTTP client, which sends a string route's requests.
    pub(super) http: Arc<dyn HttpClient + Send + Sync>,
}

/// Serves the connection until the guest is done with it.
pub(super) async fn serve(io: Arc<Io>, route: Route) {
    let _hangup = Hangup(io.clone());
    let mut reader = Reader::new(io.clone());
    loop {
        let head = match read_head(&mut reader).await {
            Ok(Next::Request(head)) => head,
            Ok(Next::Refused(refusal)) => {
                refuse(&io, refusal).await;
                return;
            }
            Ok(Next::End) | Err(_) => return,
        };
        let Some(next) = exchange(&io, reader, head, &route).await else {
            return;
        };
        reader = next;
    }
}

/// Serves one request. Returns the connection's reader when another request may follow;
/// otherwise the connection is over, and closed as far as it should be.
async fn exchange(io: &Arc<Io>, reader: Reader, head: Head, route: &Route) -> Option<Reader> {
    let request = (|| {
        let framing = request_framing(&head)?;
        let waits = expects_continue(&head)? && framing != Framing::None;
        let uri = request_uri(&head.target, &route.name, route.port).ok_or(Refusal(
            StatusCode::BAD_REQUEST,
            "the request's target cannot be read",
        ))?;
        Ok((framing, waits, uri))
    })();
    let (framing, waits, uri) = match request {
        Ok(request) => request,
        Err(refusal) => {
            refuse(io, refusal).await;
            return None;
        }
    };
    let mut close = wants_close(&head);
    let version = head.version;
    let head_only = head.method == Method::HEAD;
    let (awaited, go_ahead) = waits.then(go_ahead).unzip();
    let (body, unread) = match framing {
        Framing::None => (Body::empty(), Unread::Here(reader)),
        Framing::Length(length) => upload(reader, Decode::Length(length), awaited),
        Framing::Chunked => upload(reader, Decode::Size, awaited),
    };
    let mut request = Request::new(body);
    *request.method_mut() = head.method;
    *request.uri_mut() = uri;
    *request.version_mut() = version;
    *request.headers_mut() = head.headers;

    // A guest that is gone has no use for the answer: the future is dropped, which is how
    // a function learns of it.
    let (answer, untold) = io
        .while_open(answered(io, route, request, go_ahead))
        .await??;
    let response = answer.unwrap_or_else(plain);
    let unread = unread.look();
    if let Some(tell) = untold {
        if matches!(unread, Unread::Held(_)) {
            // The answer keeps the body, to read it as its response is read: the guest
            // is told to send it while it still can be, before the response.
            io.while_open(io.write_all(CONTINUE)).await?.ok()?;
            let _ = tell.send(());
        } else {
            // Nothing reads the body. The guest may send it or not, so what follows the
            // response cannot be told from a body.
            close = true;
        }
    }
    // The connection goes on past a body that was read to its end, or that little is
    // left of. A body known by now to be neither ends it, and the response says so.
    close |= matches!(&unread, Unread::Back(decoder) if !decoder.nearly_read());
    let written = io
        .while_open(write_response(io, response, version, head_only, &mut close))
        .await?;
    if written.is_err() {
        // The response is cut short, and a guest that reads a body to the connection's
        // end would take the part for the whole.
        io.stream.reset();
        return None;
    }
    if close {
        linger(io).await;
        return None;
    }
    let next = match unread.look() {
        Unread::Here(reader) => Some(reader),
        Unread::Back(decoder) if decoder.nearly_read() => skip(decoder).await,
        // An answer that still holds the body keeps the connection's reader with it.
        Unread::Back(_) | Unread::Held(_) => None,
    };
    if next.is_none() {
        linger(io).await;
    }
    next
}

/// A route's answer, and the go-ahead its guest still waits for, if it does.
type Answered = (
    std::result::Result<Response, StatusCode>,
    Option<oneshot::Sender<()>>,
);

/// The route's answer to `request`. A guest that waits for the go-ahead is given it when
/// the answer first reads the request's body. `None` when the guest could not be told:
/// the connection is of no more use.
async fn answered(
    io: &Io,
    route: &Route,
    request: Request,
    go_ahead: Option<GoAhead>,
) -> Option<Answered> {
    let mut call = pin!(answer(route, request));
    let Some(GoAhead { asked, tell }) = go_ahead else {
        return Some((call.await, None));
    };
    match select(call.as_mut(), asked).await {
        Either::Left((answer, _)) => Some((answer, Some(tell))),
        Either::Right((Ok(()), _)) => {
            io.write_all(CONTINUE).await.ok()?;
            let _ = tell.send(());
            Some((call.await, None))
        }
        // The answer let go of the body before it read any of it.
        Either::Right((Err(_), _)) => Some((call.await, Some(tell))),
    }
}

/// The route's answer to `request`, or the status the server answers with in its place.
async fn answer(route: &Route, request: Request) -> std::result::Result<Response, StatusCode> {
    match &route.answer {
        Answer::Handler(handler) => {
            // A function that panics fails its request, not the client's services.
            let call = AssertUnwindSafe(async { handler(request).await });
            match call.catch_unwind().await {
                Ok(Ok(response)) => Ok(response),
                Ok(Err(_)) | Err(_) => Err(StatusCode::INTERNAL_SERVER_ERROR),
            }
        }
        Answer::Forward(base) => forward::send(&*route.http, base, request).await,
    }
}

/// The response the server gives when a route has none: `500` for a function that
/// failed, `502` for a request that could not be sent on, `400` for one whose path
/// leaves the route's URL.
fn plain(status: StatusCode) -> Response {
    let text = match status {
        StatusCode::BAD_REQUEST => "the request's path leaves the route's URL\n",
        StatusCode::BAD_GATEWAY => "the route could not send the request on\n",
        _ => "the route's function failed\n",
    };
    let mut response = Response::new(Body::from(text));
    *response.status_mut() = status;
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    response
}

/// Why a request is refused before anything answers it: the status, and a line that says
/// why.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Refusal(StatusCode, &'static str);

/// Answers a request that cannot be served, and closes the connection: where the
/// request ends is not known.
async fn refuse(io: &Io, Refusal(status, why): Refusal) {
    let head = format!(
        "HTTP/1.1 {} {}\r\ncontent-type: text/plain; charset=utf-8\r\ncontent-length: {}\r\n\
         connection: close\r\n\r\n{why}\n",
        status.as_u16(),
        status.canonical_reason().unwrap_or_default(),
        why.len() + 1,
    );
    if io.write_all(head.as_bytes()).await.is_ok() {
        linger(io).await;
    }
}

/// Closes this end and waits for the guest's, reading what the guest still sends.
/// Dropping the connection with the guest's bytes unread would reset it, and the guest
/// could lose the end of the response: a guest that sends a long body to its end before
/// it reads would never see why the body was refused. Reading costs the host no more
/// than sending costs the guest.
async fn linger(io: &Io) {
    let _ = io.stream.shutdown(Shutdown::Write);
    let mut unread = [0; 4096];
    while matches!(io.read(&mut unread).await, Ok(read) if read > 0) {}
}

/// A request's head.
struct Head {
    method: Method,
    /// The request line's target, as the guest wrote it.
    target: String,
    version: Version,
    headers: HeaderMap,
}

enum Next {
    Request(Head),
    /// The guest is done with the connection.
    End,
    Refused(Refusal),
}

/// Reads the next request's head, across as many reads as it takes.
async fn read_head(reader: &mut Reader) -> std::result::Result<Next, Errno> {
    Ok(match reader.head().await? {
        Read::Head(head) => match parse_head(&head) {
            Ok(head) => Next::Request(head),
            Err(refusal) => Next::Refused(refusal),
        },
        Read::TooLong => Next::Refused(Refusal(
            StatusCode::REQUEST_HEADER_FIELDS_TOO_LARGE,
            "the request's head is too long",
        )),
        Read::End { .. } => Next::End,
    })
}

const UNREADABLE: Refusal = Refusal(StatusCode::BAD_REQUEST, "the request cannot be read");

/// Parses `bytes`, which are a whole head: all of it up to and with its empty line.
fn parse_head(bytes: &[u8]) -> std::result::Result<Head, Refusal> {
    let mut headers = [httparse::EMPTY_HEADER; MAX_HEADERS];
    let mut request = httparse::Request::new(&mut headers);
    match request.parse(bytes) {
        Ok(httparse::Status::Complete(_)) => {}
        Err(httparse::Error::TooManyHeaders) => {
            return Err(Refusal(
                StatusCode::REQUEST_HEADER_FIELDS_TOO_LARGE,
                "the request has too many headers",
            ));
        }
        // A whole head that reads as part of one is no head.
        Ok(httparse::Status::Partial) | Err(_) => return Err(UNREADABLE),
    }
    let method = request.method.unwrap_or_default().as_bytes();
    Ok(Head {
        method: Method::from_bytes(method).map_err(|_| UNREADABLE)?,
        target: request.path.unwrap_or_default().to_owned(),
        version: version(request.version),
        headers: header_map(request.headers).ok_or(UNREADABLE)?,
    })
}

/// The request as a route's answer sees it: `http://name/path?query`, whichever form
/// the guest wrote the target in.
fn request_uri(target: &str, name: &str, port: u16) -> Option<Uri> {
    let absolute;
    let path = if target.starts_with('/') {
        target
    } else {
        absolute = target.parse::<Uri>().ok()?;
        absolute.scheme()?;
        absolute.path_and_query()?.as_str()
    };
    let authority = if port == 80 {
        name.to_owned()
    } else {
        format!("{name}:{port}")
    };
    Uri::builder()
        .scheme("http")
        .authority(authority)
        .path_and_query(path)
        .build()
        .ok()
}

/// Whether the guest asked for the connection to end with this request.
fn wants_close(head: &Head) -> bool {
    let says = |token: &str| {
        list(&head.headers, &header::CONNECTION)
            .any(|element| element.eq_ignore_ascii_case(token.as_bytes()))
    };
    if head.version == Version::HTTP_10 {
        !says("keep-alive")
    } else {
        says("close")
    }
}

/// Whether the guest waits for `100 Continue` before it sends the request's body.
fn expects_continue(head: &Head) -> std::result::Result<bool, Refusal> {
    match head.headers.get(header::EXPECT) {
        None => Ok(false),
        // HTTP/1.0 has no interim responses.
        Some(_) if head.version == Version::HTTP_10 => Ok(false),
        Some(value) if value.as_bytes().eq_ignore_ascii_case(b"100-continue") => Ok(true),
        Some(_) => Err(Refusal(
            StatusCode::EXPECTATION_FAILED,
            "the request expects what a route does not do",
        )),
    }
}

/// How a request's body is told from what follows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Framing {
    None,
    Length(u64),
    Chunked,
}

fn request_framing(head: &Head) -> std::result::Result<Framing, Refusal> {
    let length = content_length(&head.headers).map_err(|()| {
        Refusal(
            StatusCode::BAD_REQUEST,
            "the request's `Content-Length` cannot be read",
        )
    })?;
    let mut codings = list(&head.headers, &header::TRANSFER_ENCODING);
    let Some(coding) = codings.next() else {
        return Ok(match length {
            None | Some(0) => Framing::None,
            Some(length) => Framing::Length(length),
        });
    };
    // Two framings is how one request is passed off as two.
    if length.is_some() || head.version == Version::HTTP_10 {
        return Err(Refusal(
            StatusCode::BAD_REQUEST,
            "the request's `Transfer-Encoding` comes with a second framing",
        ));
    }
    if codings.next().is_some() || !coding.eq_ignore_ascii_case(b"chunked") {
        return Err(Refusal(
            StatusCode::NOT_IMPLEMENTED,
            "the request's `Transfer-Encoding` is not `chunked`",
        ));
    }
    Ok(Framing::Chunked)
}

impl Decoder {
    /// Whether the body was read to its end, or so little is left of it that reading past
    /// it costs less than the guest's next connection.
    fn nearly_read(&self) -> bool {
        match self.state {
            Decode::Done => true,
            Decode::Length(left) => left <= SKIP_LIMIT,
            // What is left of a body in chunks is not known.
            _ => false,
        }
    }
}

fn untold() -> io::Error {
    io::Error::other(
        "the guest waited to be told to send the request's body, and the response began \
         before the body was read",
    )
}

/// Reads past what is left of a request's body.
async fn skip(mut decoder: Decoder) -> Option<Reader> {
    loop {
        match decoder.next().await {
            Ok(Some(_)) => {}
            Ok(None) => return Some(decoder.reader),
            Err(_) => return None,
        }
    }
}

/// Where the connection's reader is while a request is answered.
enum Unread {
    /// The request has no body: the reader never left.
    Here(Reader),
    /// With the request's body, which returns it when the answer lets go of the body.
    Held(oneshot::Receiver<Decoder>),
    /// The answer let go of the body, read this far.
    Back(Decoder),
}

impl Unread {
    /// The same, with a body the answer let go of meanwhile taken back.
    fn look(self) -> Self {
        match self {
            Self::Held(mut returned) => match returned.try_recv() {
                Ok(Some(decoder)) => Self::Back(decoder),
                _ => Self::Held(returned),
            },
            settled => settled,
        }
    }
}

/// The body's end of the go-ahead a guest waits for before it sends a request's body
/// (`Expect: 100-continue`). The body asks for it when it is first read, and is read on
/// once the server wrote it: only the connection's own task writes to the guest, so the
/// go-ahead and the response never mix.
struct Awaited {
    ask: Option<oneshot::Sender<()>>,
    told: oneshot::Receiver<()>,
}

/// The server's end of the go-ahead.
struct GoAhead {
    asked: oneshot::Receiver<()>,
    tell: oneshot::Sender<()>,
}

fn go_ahead() -> (Awaited, GoAhead) {
    let (ask, asked) = oneshot::channel();
    let (tell, told) = oneshot::channel();
    let awaited = Awaited {
        ask: Some(ask),
        told,
    };
    (awaited, GoAhead { asked, tell })
}

/// A request's body, as its answer reads it.
struct Upload {
    decoder: Option<Decoder>,
    back: Option<oneshot::Sender<Decoder>>,
    /// Set while the guest waits for `100 Continue` before it sends the body.
    awaited: Option<Awaited>,
    failed: bool,
}

impl Upload {
    async fn next(&mut self) -> Option<Result<Bytes>> {
        if self.failed {
            return None;
        }
        if let Some(awaited) = &mut self.awaited {
            if let Some(ask) = awaited.ask.take() {
                let _ = ask.send(());
            }
            let told = (&mut awaited.told).await;
            self.awaited = None;
            // The response began first, or the connection ended: the guest may never
            // send the body.
            if told.is_err() {
                self.failed = true;
                return Some(Err(Error::Io(untold())));
            }
        }
        match self.decoder.as_mut()?.next().await {
            Ok(bytes) => bytes.map(Ok),
            Err(error) => {
                self.failed = true;
                Some(Err(Error::Io(error)))
            }
        }
    }
}

impl Drop for Upload {
    fn drop(&mut self) {
        if let (Some(decoder), Some(back)) = (self.decoder.take(), self.back.take()) {
            let _ = back.send(decoder);
        }
    }
}

/// The request's body for its answer, and where the connection's reader comes back.
fn upload(reader: Reader, state: Decode, awaited: Option<Awaited>) -> (Body, Unread) {
    let (back, returned) = oneshot::channel();
    let upload = Upload {
        decoder: Some(Decoder {
            reader,
            state,
            of: "request",
        }),
        back: Some(back),
        awaited,
        failed: false,
    };
    let chunks = futures::stream::unfold(upload, |mut upload| async move {
        let chunk = upload.next().await?;
        Some((chunk, upload))
    });
    (Body::from_stream(chunks), Unread::Held(returned))
}

/// Writes `response`. `close` is whether the connection ends with it, which the response
/// can add to. `Err` leaves the connection of no more use.
async fn write_response(
    io: &Io,
    response: Response,
    version: Version,
    head_only: bool,
    close: &mut bool,
) -> std::result::Result<(), ()> {
    let (parts, body) = response.into_parts();
    let status = parts.status;
    let bodiless = head_only
        || status.is_informational()
        || status == StatusCode::NO_CONTENT
        || status == StatusCode::NOT_MODIFIED;
    // What the response says, then what its body is known to be.
    let length = content_length(&parts.headers)
        .ok()
        .flatten()
        .or(body.length().filter(|length| !head_only || *length > 0));
    let sent = match length {
        _ if bodiless => Sent::None,
        Some(length) => Sent::Length(length),
        None if version == Version::HTTP_11 => Sent::Chunked,
        None => Sent::UntilClose,
    };
    // An interim status is not a response a route gives: nothing can follow it.
    *close |= sent == Sent::UntilClose || status.is_informational();

    let mut head = Vec::with_capacity(256);
    head.extend_from_slice(b"HTTP/1.1 ");
    head.extend_from_slice(status.as_str().as_bytes());
    head.push(b' ');
    head.extend_from_slice(status.canonical_reason().unwrap_or_default().as_bytes());
    head.extend_from_slice(b"\r\n");
    for (name, value) in &parts.headers {
        // The server frames the response and owns the connection.
        if !frames(name) {
            header_line(&mut head, name.as_str(), value.as_bytes());
        }
    }
    match (sent, length) {
        // The length a `GET` would have, for a `HEAD`.
        (Sent::None, Some(length)) if head_only => {
            header_line(&mut head, "content-length", length.to_string().as_bytes());
        }
        _ => sent.header(&mut head),
    }
    if *close {
        header_line(&mut head, "connection", b"close");
    } else if version == Version::HTTP_10 {
        header_line(&mut head, "connection", b"keep-alive");
    }
    head.extend_from_slice(b"\r\n");
    // A body that fails or ends short of its length cannot be made whole.
    write_message(io, &head, body, sent).await.map_err(drop)
}

#[cfg(test)]
mod tests;

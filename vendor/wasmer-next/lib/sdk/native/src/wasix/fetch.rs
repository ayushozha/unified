//! The HTTP/1.1 client of [`crate::Sandbox::fetch`]: one request to a guest program's
//! server, over a connection of its own.
//!
//! It is as small as the `routes` layer's server, whose parts it shares (`http1`), and
//! the same code wherever the SDK runs:
//!
//! - the request's body is written with its length when that is known before it is read,
//!   and in chunks otherwise;
//! - the response's head is read while the request's body is still being written, so a
//!   server that answers before it read the whole request is heard, and neither side
//!   waits on a full buffer for the other;
//! - the response's body is read as it is asked for, framed by `Content-Length`, in
//!   chunks, or by the connection's end;
//! - the connection carries the one request (`Connection: close`), and is closed when
//!   the response's body was read to its end or is dropped;
//! - interim responses are read past, and a redirect is returned as it is.
//!
//! It never switches protocols.

use super::http1::{
    Decode, Decoder, Io, MAX_HEADERS, Read, Reader, Sent, Unsent, content_length, frames,
    header_line, header_map, list, version, write_message,
};
use crate::{
    Error, Result,
    net::{Body, Request, Response, io_error},
    runner::GuestEnd,
};
use bytes::Bytes;
use futures::{Stream, future::poll_fn};
use http::{HeaderMap, HeaderName, Method, StatusCode, Version, header};
use std::{future::Future, pin::Pin, pin::pin, sync::Arc, task::Poll};

/// The guest port `request` goes to: its URL's, or 80.
///
/// # Errors
///
/// Returns [`Error::InvalidArgument`] for a URL that is not `http://HOST[:PORT]/...`.
pub(crate) fn port(request: &Request) -> Result<u16> {
    let uri = request.uri();
    let invalid = |why: &str| Error::InvalidArgument {
        message: format!("`fetch`: `{uri}` {why}"),
    };
    if uri.scheme_str() != Some("http") {
        return Err(invalid(
            "is not an `http://` URL: a guest's server is sent plain HTTP",
        ));
    }
    let authority = uri.authority().map_or("", |authority| authority.as_str());
    let host = uri.host().unwrap_or_default();
    if host.is_empty() {
        return Err(invalid("names no host, as in `http://localhost:8080/`"));
    }
    if authority.contains('@') {
        return Err(invalid("names a user, which a guest's server is not sent"));
    }
    // What follows the host is a port, which `http` reads only when it is one.
    match (uri.port_u16(), authority.len() > host.len()) {
        (Some(0), _) => Err(invalid("names port 0, which no server listens on")),
        (Some(port), _) => Ok(port),
        (None, true) => Err(invalid("names a port that is none: 1 to 65535")),
        (None, false) => Ok(80),
    }
}

/// Sends `request` over `end`, a new connection to the guest's server, and returns the
/// response once its head arrived. The response's body reads the rest off the connection.
pub(crate) async fn exchange(end: GuestEnd, request: Request) -> Result<Response> {
    let io = Io::new(end.stream, end.queue);
    let (parts, body) = request.into_parts();
    // What the request says, then what its body is known to be.
    let length = content_length(&parts.headers)
        .ok()
        .flatten()
        .or(body.length());
    let sent = match length {
        Some(0) if !expects_body(&parts.method) => Sent::None,
        Some(length) => Sent::Length(length),
        None => Sent::Chunked,
    };
    let head_only = parts.method == Method::HEAD;
    let mut upload: Option<Upload> = Some(Box::pin(send(
        io.clone(),
        request_head(&parts, sent),
        body,
        sent,
    )));
    let mut reader = Reader::new(io);
    let head = {
        let mut reading = pin!(final_head(&mut reader));
        poll_fn(|cx| {
            if let Some(sending) = upload.as_mut()
                && let Poll::Ready(sent) = sending.as_mut().poll(cx)
            {
                upload = None;
                // Without its body there is no request to answer.
                if let Err(Stopped::Body(error)) = sent {
                    return Poll::Ready(Err(error));
                }
                // A server that stopped reading may have answered first: its answer, or
                // its absence, is what the caller hears.
            }
            reading.as_mut().poll(cx)
        })
        .await?
    };

    let state = response_framing(head_only, &head)?;
    let mut response = Response::new(match state {
        Decode::Done => Body::empty(),
        state => Body::from_stream(download(
            Decoder {
                reader,
                state,
                of: "response",
            },
            upload,
        )),
    });
    *response.status_mut() = head.status;
    *response.version_mut() = head.version;
    *response.headers_mut() = head.headers;
    // The body is given as its bytes, and the connection is not the caller's.
    for name in [
        header::CONNECTION,
        header::TRANSFER_ENCODING,
        header::TRAILER,
        HeaderName::from_static("keep-alive"),
    ] {
        response.headers_mut().remove(name);
    }
    Ok(response)
}

/// Whether a request with this method says how long its body is when it has none.
fn expects_body(method: &Method) -> bool {
    [Method::POST, Method::PUT, Method::PATCH].contains(method)
}

/// The request's head: its line, its headers and the empty line.
fn request_head(parts: &http::request::Parts, sent: Sent) -> Vec<u8> {
    let mut head = Vec::with_capacity(256);
    head.extend_from_slice(parts.method.as_str().as_bytes());
    head.push(b' ');
    // The path may be empty, before a query too: `http://localhost:8080?page=2`.
    let target = parts
        .uri
        .path_and_query()
        .map_or("", |target| target.as_str());
    if !target.starts_with('/') {
        head.push(b'/');
    }
    head.extend_from_slice(target.as_bytes());
    head.extend_from_slice(b" HTTP/1.1\r\n");
    // The name the caller wrote in the URL, unless the request names another.
    match parts.headers.get(header::HOST) {
        Some(host) => header_line(&mut head, "host", host.as_bytes()),
        None => {
            let host = parts.uri.host().unwrap_or_default();
            match parts.uri.port() {
                Some(port) => header_line(&mut head, "host", format!("{host}:{port}").as_bytes()),
                None => header_line(&mut head, "host", host.as_bytes()),
            }
        }
    }
    for (name, value) in &parts.headers {
        // The client frames the request and owns the connection, and waits for no
        // go-ahead before it sends the body.
        if !frames(name) && ![header::HOST, header::TE, header::EXPECT].contains(name) {
            header_line(&mut head, name.as_str(), value.as_bytes());
        }
    }
    sent.header(&mut head);
    header_line(&mut head, "connection", b"close");
    head.extend_from_slice(b"\r\n");
    head
}

/// Why a request was not sent whole.
enum Stopped {
    /// The request's body failed, or ended short of the length the request gave.
    Body(Error),
    /// The guest's server stopped reading: it closed or reset the connection.
    Connection,
}

type Upload = Pin<Box<dyn Future<Output = std::result::Result<(), Stopped>> + Send>>;

/// Writes the request: `head`, then `body` as `sent` frames it.
async fn send(
    io: Arc<Io>,
    head: Vec<u8>,
    body: Body,
    sent: Sent,
) -> std::result::Result<(), Stopped> {
    write_message(&io, &head, body, sent)
        .await
        .map_err(|unsent| match unsent {
            Unsent::Body(error) => Stopped::Body(error),
            Unsent::Short(left) => Stopped::Body(failed(format!(
                "the request's body ended {left} bytes short of its `Content-Length`"
            ))),
            Unsent::Gone => Stopped::Connection,
        })
}

/// A response's head.
struct Head {
    status: StatusCode,
    version: Version,
    headers: HeaderMap,
}

/// Reads the head of the response the request is answered with, past any interim one.
async fn final_head(reader: &mut Reader) -> Result<Head> {
    loop {
        let head = read_head(reader).await?;
        if head.status == StatusCode::SWITCHING_PROTOCOLS {
            return Err(failed(
                "the guest's server switched protocols, which `fetch` does not do",
            ));
        }
        if !head.status.is_informational() {
            return Ok(head);
        }
    }
}

/// Reads one head, across as many reads as it takes.
async fn read_head(reader: &mut Reader) -> Result<Head> {
    match reader.head().await {
        Ok(Read::Head(head)) => parse_head(&head),
        Ok(Read::TooLong) => Err(failed("the response's head is too long")),
        Ok(Read::End { partial: false }) => Err(failed(
            "the guest's server closed the connection before it answered",
        )),
        Ok(Read::End { partial: true }) => Err(failed(
            "the guest's server closed the connection in the middle of the response's head",
        )),
        Err(errno) => Err(failed(io_error(errno).to_string())),
    }
}

/// Parses `bytes`, which are a whole head: all of it up to and with its empty line.
fn parse_head(bytes: &[u8]) -> Result<Head> {
    let unreadable = || failed("the guest's server sent a response that cannot be read");
    let mut headers = [httparse::EMPTY_HEADER; MAX_HEADERS];
    let mut parsed = httparse::Response::new(&mut headers);
    if !matches!(parsed.parse(bytes), Ok(httparse::Status::Complete(_))) {
        return Err(unreadable());
    }
    let status = parsed
        .code
        .and_then(|code| StatusCode::from_u16(code).ok())
        .ok_or_else(unreadable)?;
    Ok(Head {
        status,
        version: version(parsed.version),
        headers: header_map(parsed.headers).ok_or_else(unreadable)?,
    })
}

/// How the response's body is told from the connection's end: where its reading starts.
fn response_framing(head_only: bool, head: &Head) -> Result<Decode> {
    if head_only || head.status == StatusCode::NO_CONTENT || head.status == StatusCode::NOT_MODIFIED
    {
        return Ok(Decode::Done);
    }
    let mut codings = list(&head.headers, &header::TRANSFER_ENCODING);
    if let Some(coding) = codings.next() {
        if codings.next().is_some() || !coding.eq_ignore_ascii_case(b"chunked") {
            return Err(failed(
                "the response's `Transfer-Encoding` is not `chunked`",
            ));
        }
        return Ok(Decode::Size);
    }
    match content_length(&head.headers) {
        Err(()) => Err(failed("the response's `Content-Length` cannot be read")),
        Ok(Some(0)) => Ok(Decode::Done),
        Ok(Some(length)) => Ok(Decode::Length(length)),
        // All a server sends without a length, and then ends the connection.
        Ok(None) => Ok(Decode::ToEnd),
    }
}

/// The response's body, read off the connection as it is asked for. While the request's
/// body is still being sent, reading the response sends it on, and a request's body that
/// fails then fails the response's: its server was not sent the request it answers.
/// Dropping the stream drops the connection's last end, which closes it.
fn download(
    decoder: Decoder,
    upload: Option<Upload>,
) -> impl Stream<Item = Result<Bytes>> + Send + 'static {
    futures::stream::unfold(Some((decoder, upload)), |state| async move {
        let (mut decoder, mut upload) = state?;
        let next = {
            let mut chunk = pin!(decoder.next());
            poll_fn(|cx| {
                if let Some(sending) = upload.as_mut()
                    && let Poll::Ready(sent) = sending.as_mut().poll(cx)
                {
                    upload = None;
                    if let Err(Stopped::Body(error)) = sent {
                        return Poll::Ready(Err(error));
                    }
                }
                chunk
                    .as_mut()
                    .poll(cx)
                    .map_err(|error| failed(error.to_string()))
            })
            .await
        };
        match next {
            Ok(Some(bytes)) => Some((Ok(bytes), Some((decoder, upload)))),
            Ok(None) => None,
            Err(error) => Some((Err(error), None)),
        }
    })
}

fn failed(message: impl Into<String>) -> Error {
    Error::Fetch {
        message: message.into(),
    }
}

#[cfg(test)]
mod tests;

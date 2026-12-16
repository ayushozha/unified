//! Tests of the HTTP/1.1 server, driven from the guest's end of an in-memory connection.

use super::*;
use crate::wasix::http1::MAX_HEAD;
use futures::StreamExt;
use futures::future::BoxFuture;
use http::HeaderName;
use std::{
    net::SocketAddr,
    sync::{
        Mutex as SyncMutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use wasmer_package::http::{HttpRequest, HttpResponse, HttpStreamRequest, HttpStreamResponse};
use wlk_vnet::MemoryStream;
use wlk_wait::WaitQueue;

/// A test that waits longer than this has hung.
async fn soon<T>(work: impl Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(10), work)
        .await
        .expect("the server did not answer")
}

/// An HTTP client that reaches nothing.
#[derive(Debug)]
struct NoHttp;

impl HttpClient for NoHttp {
    fn request(&self, _: HttpRequest) -> BoxFuture<'_, anyhow::Result<HttpResponse>> {
        Box::pin(async { anyhow::bail!("no network") })
    }
}

/// The guest's end of a connection the server serves.
struct Guest {
    io: Arc<Io>,
    stream: Arc<MemoryStream>,
    /// Bytes read and not used yet.
    read: Vec<u8>,
    served: tokio::task::JoinHandle<()>,
}

fn connect_with(answer: Answer, http: Arc<dyn HttpClient + Send + Sync>) -> Guest {
    let peer = SocketAddr::from(([250, 0, 0, 1], 80));
    let queues = [WaitQueue::new(), WaitQueue::new()];
    let [guest, server] =
        MemoryStream::pair([SocketAddr::from(([0, 0, 0, 0], 0)), peer], queues.clone());
    let route = Route {
        name: "api.local".into(),
        port: 80,
        answer,
        http,
    };
    let [guest_queue, server_queue] = queues;
    Guest {
        io: Io::new(guest.clone(), guest_queue),
        stream: guest,
        read: Vec::new(),
        served: tokio::spawn(serve(Io::new(server, server_queue), route)),
    }
}

/// A connection to a route answered by `function`.
fn connect<F, R>(function: F) -> Guest
where
    F: Fn(Request) -> R + Send + Sync + 'static,
    R: Future<Output = Result<Response>> + Send + 'static,
{
    let answer = Answer::Handler(Arc::new(move |request| {
        let answer: BoxFuture<'static, Result<Response>> = Box::pin(function(request));
        answer
    }));
    connect_with(answer, Arc::new(NoHttp))
}

/// What a guest read of one response.
#[derive(Debug)]
struct Answered {
    status: u16,
    /// The head's lines after the status line, lower case.
    headers: Vec<String>,
    body: Vec<u8>,
}

impl Answered {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find_map(|line| line.strip_prefix(name)?.strip_prefix(": "))
    }

    fn text(&self) -> &str {
        std::str::from_utf8(&self.body).unwrap()
    }
}

impl Guest {
    async fn send(&self, bytes: impl AsRef<[u8]>) {
        soon(self.io.write_all(bytes.as_ref())).await.unwrap();
    }

    /// Reads more. `false` at the end of what the server sends.
    async fn more(&mut self) -> bool {
        let mut chunk = [0; 4096];
        let read = soon(self.io.read(&mut chunk)).await.unwrap_or(0);
        self.read.extend_from_slice(&chunk[..read]);
        read > 0
    }

    /// Takes what was read up to and with `end`, reading until it is there.
    async fn through(&mut self, end: &[u8]) -> Vec<u8> {
        loop {
            if let Some(at) = self
                .read
                .windows(end.len())
                .position(|window| window == end)
            {
                return self.read.drain(..at + end.len()).collect();
            }
            assert!(self.more().await, "the server closed before {end:?}");
        }
    }

    async fn exactly(&mut self, length: usize) -> Vec<u8> {
        while self.read.len() < length {
            assert!(self.more().await, "the server closed before {length} bytes");
        }
        self.read.drain(..length).collect()
    }

    /// Reads one response's head: its status and its header lines.
    async fn head(&mut self) -> Answered {
        let head = String::from_utf8(self.through(b"\r\n\r\n").await).unwrap();
        let mut lines = head.trim_end().split("\r\n");
        let status = lines.next().unwrap();
        assert!(status.starts_with("HTTP/1.1 "), "{status}");
        Answered {
            status: status[9..12].parse().unwrap(),
            headers: lines.map(str::to_ascii_lowercase).collect(),
            body: Vec::new(),
        }
    }

    /// Reads one response, its body by the framing its head names.
    async fn response(&mut self) -> Answered {
        let mut answered = self.head().await;
        if answered.header("transfer-encoding") == Some("chunked") {
            loop {
                let line = self.through(b"\r\n").await;
                let size = std::str::from_utf8(&line[..line.len() - 2]).unwrap();
                let size = usize::from_str_radix(size, 16).unwrap();
                let chunk = self.exactly(size + 2).await;
                assert_eq!(&chunk[size..], b"\r\n");
                if size == 0 {
                    break;
                }
                answered.body.extend_from_slice(&chunk[..size]);
            }
        } else if let Some(length) = answered.header("content-length") {
            answered.body = self.exactly(length.parse().unwrap()).await;
        }
        answered
    }

    /// Everything the server still sends, to the end of the connection.
    async fn rest(&mut self) -> Vec<u8> {
        while self.more().await {}
        std::mem::take(&mut self.read)
    }

    /// Whether the server closed its side with nothing more sent.
    async fn closed(&mut self) -> bool {
        self.rest().await.is_empty()
    }
}

/// What a function answers with `body`.
#[allow(clippy::unnecessary_wraps)]
fn text(body: impl Into<Body>) -> Result<Response> {
    Ok(Response::new(body.into()))
}

/// A response whose body is `request`'s, chunk for chunk.
async fn echo(request: Request) -> Result<Response> {
    Ok(Response::new(request.into_body()))
}

#[tokio::test]
async fn requests_of_one_connection_are_answered_in_turn() {
    let mut guest = connect(|request| async move {
        let host = request.headers().get(header::HOST);
        let host = host.map_or("no host", |host| host.to_str().unwrap());
        text(format!("{} {} for {host}", request.method(), request.uri()))
    });
    guest
        .send("GET /a HTTP/1.1\r\nHost: api.local\r\n\r\n")
        .await;
    let first = guest.response().await;
    assert_eq!(first.status, 200);
    assert_eq!(first.text(), "GET http://api.local/a for api.local");
    assert_eq!(first.header("content-length"), Some("36"));
    assert_eq!(first.header("connection"), None);

    // Two requests sent together are still two requests.
    guest
        .send("GET /b?x=1 HTTP/1.1\r\nHost: other\r\n\r\nDELETE http://ignored/c HTTP/1.1\r\n\r\n")
        .await;
    assert_eq!(
        guest.response().await.text(),
        "GET http://api.local/b?x=1 for other"
    );
    // The route is the connection's, whatever the request says its host is.
    assert_eq!(
        guest.response().await.text(),
        "DELETE http://api.local/c for no host"
    );
}

#[tokio::test]
async fn a_head_is_read_across_reads_and_refused_past_the_limit() {
    let mut guest = connect(|request| async move { text(request.uri().path().to_owned()) });
    for byte in b"GET /slow HTTP/1.1\r\nHost: api.local\r\nX-One: 1\r\n\r\n" {
        guest.send([*byte]).await;
        tokio::task::yield_now().await;
    }
    assert_eq!(guest.response().await.text(), "/slow");

    guest.send("GET /long HTTP/1.1\r\nX-Long: ").await;
    guest.send(vec![b'a'; MAX_HEAD + 2]).await;
    let refused = guest.response().await;
    assert_eq!(refused.status, 431);
    assert_eq!(refused.header("connection"), Some("close"));
    assert!(guest.closed().await);
}

#[tokio::test]
async fn bodies_are_framed_by_length_and_in_chunks_both_ways() {
    let mut guest = connect(echo);
    guest
        .send("POST /up HTTP/1.1\r\nContent-Length: 11\r\n\r\nhello ")
        .await;
    guest.send("world").await;
    let echoed = guest.response().await;
    // A body that is a stream has no length to give: it goes in chunks.
    assert_eq!(echoed.header("transfer-encoding"), Some("chunked"));
    assert_eq!(echoed.header("content-length"), None);
    assert_eq!(echoed.text(), "hello world");

    guest
        .send(
            "POST /up HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n\
             5\r\nhello\r\n1;ext=1\r\n \r\n5 \r\nworld\r\n0\r\nX-Trailer: 1\r\n\r\n",
        )
        .await;
    assert_eq!(guest.response().await.text(), "hello world");

    // What follows a chunked body is the next request.
    guest
        .send("POST /up HTTP/1.1\r\nContent-Length: 2\r\n\r\nok")
        .await;
    assert_eq!(guest.response().await.text(), "ok");
}

#[tokio::test]
async fn a_large_body_moves_without_being_held() {
    // Far more than the connection's buffers hold: it moves only if both sides stream.
    const LENGTH: usize = 8 * 1024 * 1024;
    let mut guest = connect(echo);
    guest
        .send(format!(
            "POST /big HTTP/1.1\r\nContent-Length: {LENGTH}\r\n\r\n"
        ))
        .await;
    let writer = guest.io.clone();
    let upload = tokio::spawn(async move {
        let block: Vec<u8> = (0..=255).cycle().take(64 * 1024).collect();
        for _ in 0..LENGTH / block.len() {
            writer.write_all(&block).await.unwrap();
        }
    });
    let echoed = guest.response().await;
    soon(upload).await.unwrap();
    assert_eq!(echoed.body.len(), LENGTH);
    assert!(
        echoed
            .body
            .iter()
            .enumerate()
            .all(|(at, byte)| usize::from(*byte) == at % 256)
    );
}

#[tokio::test]
async fn the_go_ahead_is_sent_when_the_body_is_read() {
    let mut guest = connect(|request| async move {
        if request.uri().path() == "/refuse" {
            let mut refused = Response::new(Body::from("too big"));
            *refused.status_mut() = StatusCode::PAYLOAD_TOO_LARGE;
            return Ok(refused);
        }
        text(request.into_body().bytes().await?)
    });
    guest
        .send("PUT /take HTTP/1.1\r\nContent-Length: 4\r\nExpect: 100-continue\r\n\r\n")
        .await;
    assert_eq!(
        guest.through(b"\r\n\r\n").await,
        b"HTTP/1.1 100 Continue\r\n\r\n"
    );
    guest.send("data").await;
    assert_eq!(guest.response().await.text(), "data");

    // An answer that never reads the body sends no go-ahead, and the guest may or may
    // not send the body: the connection ends with the response.
    guest
        .send("PUT /refuse HTTP/1.1\r\nContent-Length: 4\r\nExpect: 100-continue\r\n\r\n")
        .await;
    let refused = guest.response().await;
    assert_eq!(refused.status, 413);
    assert_eq!(refused.header("connection"), Some("close"));
    assert!(guest.closed().await);

    // An answer that keeps the body, to read it as its response is read, has read none
    // of it when the response begins. The guest is told before the response, the one
    // time it can be.
    let mut kept = connect(echo);
    kept.send("PUT / HTTP/1.1\r\nContent-Length: 4\r\nExpect: 100-continue\r\n\r\n")
        .await;
    assert_eq!(
        kept.through(b"\r\n\r\n").await,
        b"HTTP/1.1 100 Continue\r\n\r\n"
    );
    kept.send("data").await;
    let echoed = kept.response().await;
    assert_eq!(echoed.text(), "data");
    assert_eq!(echoed.header("connection"), None);
    kept.send("GET / HTTP/1.1\r\n\r\n").await;
    assert_eq!(kept.response().await.status, 200);
}

#[tokio::test]
async fn a_head_comes_a_byte_at_a_time_and_after_empty_lines() {
    let mut guest = connect(|request| async move { text(request.uri().path().to_owned()) });
    for byte in b"\r\n\nGET /slow HTTP/1.1\r\nHost: api.local\r\n\r\n" {
        guest.send([*byte]).await;
    }
    assert_eq!(guest.response().await.text(), "/slow");
    // Lines that end without a CR are read as they are everywhere.
    guest.send("GET /bare HTTP/1.1\nHost: api.local\n\n").await;
    assert_eq!(guest.response().await.text(), "/bare");
    guest
        .send("GET /mixed HTTP/1.1\r\nHost: api.local\n\r\n")
        .await;
    assert_eq!(guest.response().await.text(), "/mixed");
}

#[tokio::test]
async fn a_guest_that_shut_its_write_side_is_still_answered() {
    let mut guest = connect(|request| async move { text(request.into_body().bytes().await?) });
    guest
        .send("POST / HTTP/1.1\r\nContent-Length: 3\r\n\r\nabc")
        .await;
    guest.stream.shutdown(Shutdown::Write).unwrap();
    assert_eq!(guest.response().await.text(), "abc");
    assert!(guest.closed().await);
    soon(guest.served).await.unwrap();
}

#[tokio::test]
async fn the_connection_ends_when_either_side_says_so() {
    let mut guest = connect(|_| async { text("bye") });
    guest
        .send("GET / HTTP/1.1\r\nConnection: close\r\n\r\n")
        .await;
    let last = guest.response().await;
    assert_eq!(last.header("connection"), Some("close"));
    assert_eq!(last.text(), "bye");
    assert!(guest.closed().await);

    // HTTP/1.0 ends the connection unless the guest asks to keep it.
    let mut old = connect(echo);
    old.send("POST / HTTP/1.0\r\nConnection: keep-alive\r\nContent-Length: 2\r\n\r\nhi")
        .await;
    let streamed = old.head().await;
    // HTTP/1.0 reads no chunks, so a stream ends with the connection.
    assert_eq!(streamed.header("transfer-encoding"), None);
    assert_eq!(streamed.header("connection"), Some("close"));
    assert_eq!(old.rest().await, b"hi");

    let mut kept = connect(|_| async { text("kept") });
    kept.send("GET / HTTP/1.0\r\nConnection: keep-alive\r\n\r\n")
        .await;
    assert_eq!(
        kept.response().await.header("connection"),
        Some("keep-alive")
    );
    kept.send("GET / HTTP/1.0\r\n\r\n").await;
    assert_eq!(kept.response().await.header("connection"), Some("close"));
    assert!(kept.closed().await);
}

#[tokio::test]
async fn a_body_the_answer_left_is_skipped_when_it_is_small() {
    let mut guest = connect(|request| async move { text(request.uri().path().to_owned()) });
    guest
        .send("POST /first HTTP/1.1\r\nContent-Length: 6\r\n\r\nunreadGET /second HTTP/1.1\r\n\r\n")
        .await;
    assert_eq!(guest.response().await.text(), "/first");
    assert_eq!(guest.response().await.text(), "/second");

    // Reading megabytes to reach the next request costs more than a new connection.
    guest
        .send(format!(
            "POST /big HTTP/1.1\r\nContent-Length: {}\r\n\r\n",
            SKIP_LIMIT + 1
        ))
        .await;
    let big = guest.response().await;
    assert_eq!(big.text(), "/big");
    // The response says so, and the guest sends its next request elsewhere.
    assert_eq!(big.header("connection"), Some("close"));
    assert!(guest.closed().await);

    // How much is left of a body in chunks is not known.
    let mut chunked = connect(|request| async move { text(request.uri().path().to_owned()) });
    chunked
        .send("POST /chunks HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n0\r\n\r\n")
        .await;
    let left = chunked.response().await;
    assert_eq!(left.text(), "/chunks");
    assert_eq!(left.header("connection"), Some("close"));
    assert!(chunked.closed().await);
}

#[tokio::test]
async fn a_response_with_no_body_has_none() {
    let mut guest = connect(|request| async move {
        let mut response = Response::new(Body::from("four"));
        if request.uri().path() == "/empty" {
            *response.status_mut() = StatusCode::NO_CONTENT;
        }
        Ok(response)
    });
    guest.send("HEAD /page HTTP/1.1\r\n\r\n").await;
    let head = guest.head().await;
    // The length a `GET` would have, and no body.
    assert_eq!(
        (head.status, head.header("content-length")),
        (200, Some("4"))
    );

    guest.send("GET /empty HTTP/1.1\r\n\r\n").await;
    let empty = guest.head().await;
    assert_eq!((empty.status, empty.header("content-length")), (204, None));

    guest.send("GET /page HTTP/1.1\r\n\r\n").await;
    assert_eq!(guest.response().await.text(), "four");
}

#[tokio::test]
async fn the_response_is_framed_by_the_server() {
    let mut guest = connect(|request| async move {
        let mut response = Response::new(Body::from_stream(futures::stream::iter([
            Ok(Bytes::from_static(b"12345")),
            Ok(Bytes::new()),
            Ok(Bytes::from_static(b"678")),
        ])));
        let headers = response.headers_mut();
        headers.insert(header::CONNECTION, HeaderValue::from_static("upgrade"));
        headers.insert(header::TRANSFER_ENCODING, HeaderValue::from_static("gzip"));
        headers.insert("x-kept", HeaderValue::from_static("yes"));
        if request.uri().path() == "/length" {
            headers.insert(header::CONTENT_LENGTH, HeaderValue::from_static("8"));
        }
        Ok(response)
    });
    guest.send("GET /length HTTP/1.1\r\n\r\n").await;
    let by_length = guest.response().await;
    assert_eq!(by_length.text(), "12345678");
    assert_eq!(by_length.header("transfer-encoding"), None);
    assert_eq!(by_length.header("connection"), None);
    assert_eq!(by_length.header("x-kept"), Some("yes"));

    guest.send("GET /chunks HTTP/1.1\r\n\r\n").await;
    let in_chunks = guest.response().await;
    assert_eq!(in_chunks.header("transfer-encoding"), Some("chunked"));
    assert_eq!(in_chunks.text(), "12345678");
}

#[tokio::test]
async fn what_was_written_reaches_the_guest_while_the_body_waits() {
    let (more, chunks) = futures::channel::mpsc::unbounded::<Result<Bytes>>();
    let chunks = Arc::new(SyncMutex::new(Some(chunks)));
    let mut guest = connect(move |_| {
        let chunks = chunks.lock().unwrap().take().unwrap();
        async move { Ok(Response::new(Body::from_stream(chunks))) }
    });
    guest.send("GET / HTTP/1.1\r\n\r\n").await;
    // The head is not held for a body that has nothing yet, nor a chunk for the next.
    let head = guest.head().await;
    assert_eq!(head.header("transfer-encoding"), Some("chunked"));
    more.unbounded_send(Ok(Bytes::from_static(b"tick")))
        .unwrap();
    assert_eq!(guest.through(b"tick\r\n").await, b"4\r\ntick\r\n");
    drop(more);
    assert_eq!(guest.through(b"0\r\n\r\n").await, b"0\r\n\r\n");
}

#[tokio::test]
async fn a_body_that_fails_cuts_the_response_short() {
    async fn cut(_: Request) -> Result<Response> {
        Ok(Response::new(Body::from_stream(futures::stream::iter([
            Ok(Bytes::from_static(b"start")),
            Err(Error::Io(io::Error::other("the source failed"))),
        ]))))
    }
    let mut guest = connect(cut);
    guest.send("GET / HTTP/1.1\r\n\r\n").await;
    assert_eq!(guest.head().await.status, 200);
    // No last chunk: the guest can tell the body did not end.
    let rest = guest.rest().await;
    assert!(b"5\r\nstart\r\n".starts_with(&rest), "{rest:?}");
    assert_eq!(guest.stream.state(), StreamState::Closed);

    // A guest that reads a body to the connection's end has only the end to go by, so
    // the connection ends in a reset and not in a close.
    let old = connect(cut);
    old.send("GET / HTTP/1.0\r\n\r\n").await;
    let mut chunk = [0; 64];
    let ended = loop {
        match soon(old.io.read(&mut chunk)).await {
            Ok(0) => break Ok(()),
            Ok(_) => {}
            Err(errno) => break Err(errno),
        }
    };
    assert_eq!(ended, Err(Errno::ECONNRESET));
}

#[tokio::test]
async fn a_function_that_fails_or_panics_answers_500() {
    let mut guest = connect(|request| async move {
        match request.uri().path() {
            "/error" => Err(Error::Io(io::Error::other("a secret detail"))),
            "/panic" => panic!("the function panicked"),
            _ => text("fine"),
        }
    });
    for path in ["/error", "/panic"] {
        guest.send(format!("GET {path} HTTP/1.1\r\n\r\n")).await;
        let failed = guest.response().await;
        assert_eq!(failed.status, 500);
        assert!(!failed.text().contains("secret"), "{}", failed.text());
    }
    // The connection outlives the failure.
    guest.send("GET /fine HTTP/1.1\r\n\r\n").await;
    assert_eq!(guest.response().await.text(), "fine");
}

#[tokio::test]
async fn requests_that_cannot_be_served_are_refused() {
    let refused = |request: &'static str| async move {
        let mut guest = connect(|_| async { text("served") });
        guest.send(request).await;
        let response = guest.response().await;
        assert_eq!(response.header("connection"), Some("close"), "{request}");
        assert!(guest.closed().await, "{request}");
        response.status
    };
    assert_eq!(refused("not http\r\n\r\n").await, 400);
    assert_eq!(
        refused("GET / HTTP/1.1\r\nBad Header: 1\r\n\r\n").await,
        400
    );
    assert_eq!(refused("OPTIONS * HTTP/1.1\r\n\r\n").await, 400);
    assert_eq!(
        refused("POST / HTTP/1.1\r\nContent-Length: 1, 2\r\n\r\n").await,
        400
    );
    assert_eq!(
        refused("POST / HTTP/1.1\r\nContent-Length: -1\r\n\r\n").await,
        400
    );
    let both = "POST / HTTP/1.1\r\nContent-Length: 3\r\nTransfer-Encoding: chunked\r\n\r\n";
    assert_eq!(refused(both).await, 400);
    let gzip = "POST / HTTP/1.1\r\nTransfer-Encoding: gzip, chunked\r\n\r\n";
    assert_eq!(refused(gzip).await, 501);
    assert_eq!(
        refused("GET / HTTP/1.1\r\nExpect: a-miracle\r\n\r\n").await,
        417
    );
    let headers = "X: 1\r\n".repeat(MAX_HEADERS + 1);
    let many: &'static str = format!("GET / HTTP/1.1\r\n{headers}\r\n").leak();
    assert_eq!(refused(many).await, 431);
}

#[tokio::test]
async fn a_chunked_body_that_cannot_be_read_fails_the_request() {
    let mut guest = connect(|request| async move {
        match request.into_body().bytes().await {
            Ok(_) => text("read"),
            Err(error) => text(format!("failed: {error}")),
        }
    });
    guest
        .send("POST / HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\nzz\r\n")
        .await;
    let answered = guest.response().await;
    assert!(
        answered.text().starts_with("failed: "),
        "{}",
        answered.text()
    );
    // Where the next request starts is unknown.
    assert!(guest.closed().await);
}

#[tokio::test]
async fn a_guest_that_goes_away_drops_the_answer() {
    // A reset, as a program that is killed leaves behind; and a socket closed with the
    // answer still to come, which nobody reads then.
    for reset in [true, false] {
        goes_away(reset).await;
    }
}

async fn goes_away(reset: bool) {
    struct Dropped(Arc<AtomicBool>);
    impl Drop for Dropped {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }
    let dropped = Arc::new(AtomicBool::new(false));
    let entered = Arc::new(tokio::sync::Notify::new());
    let (flag, started) = (dropped.clone(), entered.clone());
    let guest = connect(move |_| {
        let (flag, started) = (flag.clone(), started.clone());
        async move {
            let _dropped = Dropped(flag);
            started.notify_one();
            futures::future::pending::<Result<Response>>().await
        }
    });
    guest.send("GET /never HTTP/1.1\r\n\r\n").await;
    soon(entered.notified()).await;
    if reset {
        let mut linger = 1i32.to_le_bytes().to_vec();
        linger.extend(0i32.to_le_bytes());
        let (level, option) = (
            wlk_abi::SocketLevel::SOL_SOCKET.0,
            wlk_abi::SocketOption::SO_LINGER.0,
        );
        guest.stream.set_option(level, option, &linger).unwrap();
    }
    let Guest {
        io, stream, served, ..
    } = guest;
    drop((io, stream));
    soon(served).await.unwrap();
    assert!(dropped.load(Ordering::SeqCst), "reset: {reset}");
}

/// A request as an [`Upstream`] was asked it: the method, the URL, the headers, the body.
type Asked = (Method, String, HeaderMap, Vec<u8>);

/// An HTTP client that records what it is asked and answers from a script.
#[derive(Debug, Default)]
struct Upstream {
    streams: bool,
    asked: SyncMutex<Vec<Asked>>,
}

impl Upstream {
    fn answer() -> (StatusCode, HeaderMap, Vec<u8>) {
        let mut headers = HeaderMap::new();
        headers.insert("x-upstream", HeaderValue::from_static("yes"));
        headers.insert(header::CONNECTION, HeaderValue::from_static("x-private"));
        headers.insert("x-private", HeaderValue::from_static("hop"));
        (StatusCode::CREATED, headers, b"from upstream".to_vec())
    }
}

impl HttpClient for Upstream {
    fn request(&self, request: HttpRequest) -> BoxFuture<'_, anyhow::Result<HttpResponse>> {
        self.asked.lock().unwrap().push((
            request.method,
            request.url.to_string(),
            request.headers,
            request.body.unwrap_or_default(),
        ));
        let (status, headers, body) = Self::answer();
        Box::pin(async move {
            Ok(HttpResponse {
                body: Some(body),
                redirected: false,
                status,
                headers,
            })
        })
    }

    fn request_stream(
        &self,
        request: HttpStreamRequest,
    ) -> std::result::Result<
        BoxFuture<'_, anyhow::Result<HttpStreamResponse>>,
        Box<HttpStreamRequest>,
    > {
        if !self.streams {
            return Err(Box::new(request));
        }
        Ok(Box::pin(async move {
            let mut sent = Vec::new();
            if let Some(mut body) = request.body {
                while let Some(chunk) = body.next().await {
                    sent.extend_from_slice(&chunk?);
                }
            }
            self.asked.lock().unwrap().push((
                request.method,
                request.url.to_string(),
                request.headers,
                sent,
            ));
            let (status, headers, body) = Self::answer();
            // In pieces, as a body that arrives does.
            let pieces: Vec<_> = body
                .chunks(4)
                .map(|piece| Ok(Bytes::copy_from_slice(piece)))
                .collect();
            Ok(HttpStreamResponse {
                status,
                headers,
                body: futures::stream::iter(pieces).boxed(),
            })
        }))
    }
}

#[tokio::test]
async fn a_string_route_sends_the_request_on() {
    for streams in [false, true] {
        let upstream = Arc::new(Upstream {
            streams,
            ..Upstream::default()
        });
        let base = "https://mirror.example/debian/".parse().unwrap();
        let mut guest = connect_with(Answer::Forward(base), upstream.clone());
        guest
            .send(
                "POST /dists/stable?arch=wasm HTTP/1.1\r\nHost: deb.debian.org\r\n\
                 Connection: keep-alive, X-Mine\r\nX-Mine: hop\r\nAccept: text/plain\r\n\
                 Expect: 100-continue\r\nContent-Length: 4\r\n\r\n",
            )
            .await;
        assert_eq!(
            guest.through(b"\r\n\r\n").await,
            b"HTTP/1.1 100 Continue\r\n\r\n"
        );
        guest.send("body").await;
        let answered = guest.response().await;
        assert_eq!(answered.status, 201);
        assert_eq!(answered.text(), "from upstream");
        assert_eq!(answered.header("x-upstream"), Some("yes"));
        // What spoke of the upstream's own connection stays there.
        assert_eq!(answered.header("x-private"), None);

        let (method, url, headers, body) = upstream.asked.lock().unwrap()[0].clone();
        assert_eq!(method, Method::POST);
        assert_eq!(url, "https://mirror.example/debian/dists/stable?arch=wasm");
        assert_eq!(body, b"body");
        let mut names: Vec<_> = headers.keys().map(HeaderName::as_str).collect();
        names.sort_unstable();
        assert_eq!(names, ["accept", "content-length"], "streams: {streams}");

        // The connection serves the next request.
        guest.send("GET / HTTP/1.1\r\n\r\n").await;
        assert_eq!(guest.response().await.status, 201);
        let again = upstream.asked.lock().unwrap()[1].1.clone();
        assert_eq!(again, "https://mirror.example/debian/");
    }
}

#[tokio::test]
async fn a_string_route_sends_nothing_outside_its_url() {
    let upstream = Arc::new(Upstream::default());
    let base = "https://mirror.example/debian/".parse().unwrap();
    let mut guest = connect_with(Answer::Forward(base), upstream.clone());
    for path in ["/../secret", "/%2e%2e/secret", "/dists/../../secret"] {
        guest.send(format!("GET {path} HTTP/1.1\r\n\r\n")).await;
        assert_eq!(guest.response().await.status, 400, "{path}");
    }
    assert!(upstream.asked.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_string_route_that_reaches_nothing_answers_502() {
    let base = "http://nowhere.example".parse().unwrap();
    let mut guest = connect_with(Answer::Forward(base), Arc::new(NoHttp));
    guest.send("GET / HTTP/1.1\r\n\r\n").await;
    let answered = guest.response().await;
    assert_eq!(answered.status, 502);
    assert!(!answered.text().contains("nowhere"), "{}", answered.text());
}

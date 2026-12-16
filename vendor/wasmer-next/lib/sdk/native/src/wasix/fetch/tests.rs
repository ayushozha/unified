//! Tests of the HTTP/1.1 client, answered from the guest's end of an in-memory connection.

use super::*;
use crate::wasix::http1::MAX_HEAD;
use futures::StreamExt;
use http::HeaderValue;
use std::{net::SocketAddr, time::Duration};
use wlk_vnet::{BackendStream, MemoryStream, Shutdown};
use wlk_wait::WaitQueue;

/// A test that waits longer than this has hung.
async fn soon<T>(work: impl Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(10), work)
        .await
        .expect("the exchange did not move on")
}

/// The guest's end of a connection: what a server in the sandbox reads and writes.
struct Server {
    io: Arc<Io>,
    /// Bytes read and not used yet.
    read: Vec<u8>,
}

/// A connection, as its two ends: the host's, which a request is sent over, and the
/// guest's.
fn connection() -> (GuestEnd, Server) {
    let queues = [WaitQueue::new(), WaitQueue::new()];
    let [guest, host] = MemoryStream::pair(
        [
            SocketAddr::from(([127, 0, 0, 1], 8080)),
            SocketAddr::from(([127, 0, 0, 1], 49152)),
        ],
        queues.clone(),
    );
    let [guest_queue, host_queue] = queues;
    let end = GuestEnd {
        stream: host,
        queue: host_queue,
    };
    let server = Server {
        io: Io::new(guest, guest_queue),
        read: Vec::new(),
    };
    (end, server)
}

impl Server {
    async fn send(&self, bytes: impl AsRef<[u8]>) {
        soon(self.io.write_all(bytes.as_ref())).await.unwrap();
    }

    /// Reads more. `false` at the end of what the client sends.
    async fn more(&mut self) -> bool {
        let mut chunk = [0; 4096];
        let read = soon(self.io.ready(|| self.io.stream.read(&mut chunk, false)))
            .await
            .unwrap_or(0);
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
            assert!(self.more().await, "the client closed before {end:?}");
        }
    }

    async fn exactly(&mut self, length: usize) -> Vec<u8> {
        while self.read.len() < length {
            assert!(self.more().await, "the client closed before {length} bytes");
        }
        self.read.drain(..length).collect()
    }

    /// Reads one request's head: its line, and its header lines in lower case.
    async fn head(&mut self) -> (String, Vec<String>) {
        let head = String::from_utf8(self.through(b"\r\n\r\n").await).unwrap();
        let mut lines = head.trim_end().split("\r\n");
        let line = lines.next().unwrap().to_owned();
        (line, lines.map(str::to_ascii_lowercase).collect())
    }

    /// Ends the connection, as a server does after a response it gave no length for.
    fn close(self) {
        let _ = self.io.stream.shutdown(Shutdown::Both);
    }
}

fn request(method: Method, url: &str, body: impl Into<Body>) -> Request {
    let mut request = Request::new(body.into());
    *request.method_mut() = method;
    *request.uri_mut() = url.parse().unwrap();
    request
}

fn get(url: &str) -> Request {
    request(Method::GET, url, Body::empty())
}

/// The message of the `Error::Fetch` that `result` failed with.
fn failure<T>(result: Result<T>) -> String {
    match result {
        Err(Error::Fetch { message }) => message,
        Err(other) => panic!("failed with {other:?}"),
        Ok(_) => panic!("did not fail"),
    }
}

#[tokio::test]
async fn a_request_is_sent_with_its_length_and_answered_by_a_length() {
    let (end, mut server) = connection();
    let mut asked = request(
        Method::POST,
        "http://app.local:8080/submit?draft=1",
        "hello",
    );
    let headers = asked.headers_mut();
    headers.insert("x-token", HeaderValue::from_static("abc"));
    // What describes the connection is the client's to say.
    headers.insert(header::CONNECTION, HeaderValue::from_static("keep-alive"));
    headers.insert(header::EXPECT, HeaderValue::from_static("100-continue"));
    let (response, ()) = tokio::join!(soon(exchange(end, asked)), async {
        let (line, headers) = server.head().await;
        assert_eq!(line, "POST /submit?draft=1 HTTP/1.1");
        assert_eq!(
            headers,
            [
                "host: app.local:8080",
                "x-token: abc",
                "content-length: 5",
                "connection: close",
            ]
        );
        assert_eq!(server.exactly(5).await, b"hello");
        server
            .send("HTTP/1.1 201 Created\r\nContent-Length: 2\r\nX-Made: yes\r\nConnection: close\r\n\r\nok")
            .await;
    });
    let response = response.unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    assert_eq!(response.headers()["x-made"], "yes");
    assert_eq!(response.headers()["content-length"], "2");
    assert!(!response.headers().contains_key(header::CONNECTION));
    assert_eq!(soon(response.into_body().bytes()).await.unwrap(), "ok");
}

#[tokio::test]
async fn a_request_without_a_body_says_nothing_of_one_unless_its_method_has_one() {
    for (method, lines) in [
        (Method::GET, vec!["host: localhost", "connection: close"]),
        (
            Method::POST,
            vec!["host: localhost", "content-length: 0", "connection: close"],
        ),
    ] {
        let (end, mut server) = connection();
        let asked = request(method, "http://localhost", Body::empty());
        let (response, ()) = tokio::join!(soon(exchange(end, asked)), async {
            let (line, headers) = server.head().await;
            // A URL without a path asks for the root.
            assert!(line.ends_with(" / HTTP/1.1"), "{line}");
            assert_eq!(headers, lines);
            server.send("HTTP/1.1 204 No Content\r\n\r\n").await;
        });
        assert_eq!(response.unwrap().status(), StatusCode::NO_CONTENT);
    }
}

#[tokio::test]
async fn a_query_without_a_path_is_asked_of_the_root() {
    let (end, mut server) = connection();
    let asked = get("http://localhost:8080?page=2");
    let (response, ()) = tokio::join!(soon(exchange(end, asked)), async {
        let (line, headers) = server.head().await;
        assert_eq!(line, "GET /?page=2 HTTP/1.1");
        assert_eq!(headers, ["host: localhost:8080", "connection: close"]);
        server.send("HTTP/1.1 204 No Content\r\n\r\n").await;
    });
    assert_eq!(response.unwrap().status(), StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn a_body_of_unknown_length_is_sent_in_chunks() {
    let (end, mut server) = connection();
    let chunks = futures::stream::iter(["hello ", "", "world"].map(|chunk| Ok(Bytes::from(chunk))));
    let mut asked = request(
        Method::PUT,
        "http://localhost/file",
        Body::from_stream(chunks),
    );
    // The name a request gives is the one the server reads.
    asked
        .headers_mut()
        .insert(header::HOST, HeaderValue::from_static("files.local"));
    let (response, ()) = tokio::join!(soon(exchange(end, asked)), async {
        let (_, headers) = server.head().await;
        assert_eq!(
            headers,
            [
                "host: files.local",
                "transfer-encoding: chunked",
                "connection: close"
            ]
        );
        assert_eq!(
            server.through(b"0\r\n\r\n").await,
            b"6\r\nhello \r\n5\r\nworld\r\n0\r\n\r\n"
        );
        server
            .send("HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n")
            .await;
    });
    assert_eq!(response.unwrap().status(), StatusCode::OK);
}

#[tokio::test]
async fn a_response_in_chunks_is_read_as_its_bytes() {
    let (end, mut server) = connection();
    let (response, ()) = tokio::join!(soon(exchange(end, get("http://localhost:3000/"))), async {
        server.head().await;
        server
            .send("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nTrailer: x-sum\r\n\r\n4\r\nwi")
            .await;
    });
    let response = response.unwrap();
    // The body is given as its bytes, so the headers do not say it comes in chunks.
    assert!(!response.headers().contains_key(header::TRANSFER_ENCODING));
    assert!(!response.headers().contains_key(header::TRAILER));
    let (body, ()) = tokio::join!(soon(response.into_body().bytes()), async {
        server
            .send("ki\r\n5;note=1\r\npedia\r\n0\r\nx-sum: 9\r\n\r\n")
            .await;
    });
    assert_eq!(body.unwrap(), "wikipedia");
}

#[tokio::test]
async fn a_response_without_a_length_ends_with_the_connection() {
    let (end, mut server) = connection();
    let (response, ()) = tokio::join!(soon(exchange(end, get("http://localhost/"))), async {
        server.head().await;
        server
            .send("HTTP/1.0 200 OK\r\nServer: old\r\n\r\nall of ")
            .await;
    });
    let response = response.unwrap();
    assert_eq!(response.version(), Version::HTTP_10);
    let (body, ()) = tokio::join!(soon(response.into_body().bytes()), async {
        server.send("it").await;
        server.close();
    });
    assert_eq!(body.unwrap(), "all of it");
}

#[tokio::test]
async fn a_response_that_has_no_body_is_not_waited_for_one() {
    for (method, head) in [
        (
            Method::HEAD,
            "HTTP/1.1 200 OK\r\nContent-Length: 120\r\n\r\n",
        ),
        (
            Method::GET,
            "HTTP/1.1 304 Not Modified\r\nETag: \"a\"\r\n\r\n",
        ),
        (Method::GET, "HTTP/1.1 204 No Content\r\n\r\n"),
        (Method::GET, "HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n"),
    ] {
        let (end, mut server) = connection();
        let asked = request(method, "http://localhost/", Body::empty());
        let (response, ()) = tokio::join!(soon(exchange(end, asked)), async {
            server.head().await;
            server.send(head).await;
        });
        // The server keeps its end open, and the body ends all the same.
        let body = soon(response.unwrap().into_body().bytes()).await.unwrap();
        assert!(body.is_empty(), "{head}");
        // With the response the client let go of the connection.
        assert!(!server.more().await, "{head}");
    }
}

#[tokio::test]
async fn interim_responses_are_read_past_and_a_redirect_is_returned() {
    let (end, mut server) = connection();
    let (response, ()) = tokio::join!(soon(exchange(end, get("http://localhost/old"))), async {
        server.head().await;
        server
            .send(
                "HTTP/1.1 103 Early Hints\r\nLink: </a.css>\r\n\r\n\
                 HTTP/1.1 100 Continue\r\n\r\n\
                 HTTP/1.1 302 Found\r\nLocation: /new\r\nContent-Length: 0\r\n\r\n",
            )
            .await;
    });
    let response = response.unwrap();
    assert_eq!(response.status(), StatusCode::FOUND);
    assert_eq!(response.headers()[header::LOCATION], "/new");
    assert!(!response.headers().contains_key(header::LINK));
}

#[tokio::test]
async fn what_is_not_a_response_fails_the_request_and_says_why() {
    for (sent, why) in [
        ("", "closed the connection before it answered"),
        (
            "HTTP/1.1 200 OK\r\nContent-Le",
            "in the middle of the response's head",
        ),
        (
            "SSH-2.0-OpenSSH_9.6\r\n\r\n",
            "a response that cannot be read",
        ),
        (
            "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\n\r\n",
            "switched protocols",
        ),
        (
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: gzip\r\n\r\n",
            "`Transfer-Encoding` is not `chunked`",
        ),
        (
            "HTTP/1.1 200 OK\r\nContent-Length: 1\r\nContent-Length: 2\r\n\r\n",
            "`Content-Length` cannot be read",
        ),
    ] {
        let (end, mut server) = connection();
        let (response, ()) = tokio::join!(soon(exchange(end, get("http://localhost/"))), async {
            server.head().await;
            server.send(sent).await;
            server.close();
        });
        let message = failure(response);
        assert!(message.contains(why), "{sent:?}: {message}");
    }

    // A head that never ends is read no further than a head may be long.
    let (end, mut server) = connection();
    let (response, ()) = tokio::join!(soon(exchange(end, get("http://localhost/"))), async {
        server.head().await;
        let line = format!("X-Fill: {}\r\n", "a".repeat(1000));
        let _ = soon(server.io.write_all(b"HTTP/1.1 200 OK\r\n")).await;
        for _ in 0..(MAX_HEAD / line.len() + 2) {
            if soon(server.io.write_all(line.as_bytes())).await.is_err() {
                break;
            }
        }
    });
    assert!(failure(response).contains("head is too long"));
}

#[tokio::test]
async fn a_body_cut_short_fails_where_it_is_read() {
    for sent in [
        "HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\nhalf",
        "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n4\r\nhalf\r\n",
        "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nxyz\r\n",
    ] {
        let (end, mut server) = connection();
        let (response, ()) = tokio::join!(soon(exchange(end, get("http://localhost/"))), async {
            server.head().await;
            server.send(sent).await;
            server.close();
        });
        // The head arrived, so the request has its response.
        let body = soon(response.unwrap().into_body().bytes()).await;
        let message = failure(body);
        assert!(message.contains("response's"), "{sent:?}: {message}");
    }
}

#[tokio::test]
async fn a_server_that_answers_before_it_read_the_request_is_heard() {
    let (end, mut server) = connection();
    // More than the connection holds, so the client cannot finish writing it.
    let asked = request(
        Method::POST,
        "http://localhost/upload",
        vec![b'u'; 4 * 1024 * 1024],
    );
    let (response, ()) = tokio::join!(soon(exchange(end, asked)), async {
        server.head().await;
        server
            .send("HTTP/1.1 413 Content Too Large\r\nContent-Length: 9\r\n\r\ntoo large")
            .await;
    });
    let response = response.unwrap();
    assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(
        soon(response.into_body().bytes()).await.unwrap(),
        "too large"
    );
    // The body's end let go of the connection, with what was left to send.
    while server.more().await {}
}

#[tokio::test]
async fn a_response_is_read_while_the_request_is_still_sent() {
    let (end, mut server) = connection();
    // Both more than the connection holds in either direction: a server that sends back
    // what it reads stops when the client does not read, and the client when it does not.
    let sent: Vec<u8> = (0..3 * 1024 * 1024).map(|at| (at % 251) as u8).collect();
    let asked = request(Method::POST, "http://localhost/echo", sent.clone());
    let length = sent.len();
    let echo = async {
        server.head().await;
        server
            .send(format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {length}\r\n\r\n"
            ))
            .await;
        let mut left = length;
        while left > 0 {
            if server.read.is_empty() {
                assert!(server.more().await, "the client closed with {left} to send");
            }
            let part = std::mem::take(&mut server.read);
            left -= part.len();
            server.send(part).await;
        }
    };
    let client = async {
        let response = soon(exchange(end, asked)).await.unwrap();
        soon(response.into_body().bytes()).await.unwrap()
    };
    let (received, ()) = tokio::join!(client, echo);
    assert_eq!(received.len(), sent.len());
    assert!(received == sent, "the bytes came back changed");
}

#[tokio::test]
async fn a_request_whose_body_fails_is_not_answered() {
    let (end, mut server) = connection();
    let broken = futures::stream::iter([
        Ok(Bytes::from("part")),
        Err(Error::InvalidArgument {
            message: "the file went away".to_owned(),
        }),
    ]);
    let asked = request(Method::POST, "http://localhost/", Body::from_stream(broken));
    let (response, ()) = tokio::join!(soon(exchange(end, asked)), async {
        server.head().await;
        // The body never gets its last chunk, so the server sees a request cut short.
        while server.more().await {}
        assert!(!server.read.ends_with(b"0\r\n\r\n"));
    });
    assert!(
        matches!(response, Err(Error::InvalidArgument { message }) if message.contains("went away"))
    );

    // A body shorter than the length the request gave cannot be made whole.
    let (end, mut server) = connection();
    let mut asked = request(Method::POST, "http://localhost/", "short");
    asked
        .headers_mut()
        .insert(header::CONTENT_LENGTH, HeaderValue::from_static("50"));
    let (response, ()) = tokio::join!(soon(exchange(end, asked)), async {
        let (_, headers) = server.head().await;
        assert!(headers.contains(&"content-length: 50".to_owned()));
        while server.more().await {}
    });
    assert!(failure(response).contains("45 bytes short"));

    // A body that fails once the server began to answer fails the response's body: the
    // server waits for the rest of a request it is never sent.
    let (end, mut server) = connection();
    let (parts, body) = futures::channel::mpsc::unbounded();
    parts.unbounded_send(Ok(Bytes::from("part"))).unwrap();
    let asked = request(Method::POST, "http://localhost/", Body::from_stream(body));
    let (response, ()) = tokio::join!(soon(exchange(end, asked)), async {
        server.head().await;
        server
            .send("HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\nearly")
            .await;
    });
    let mut answered = response.unwrap().into_body();
    assert_eq!(soon(answered.next()).await.unwrap().unwrap(), "early");
    parts
        .unbounded_send(Err(Error::InvalidArgument {
            message: "the file went away".to_owned(),
        }))
        .unwrap();
    assert!(matches!(
        soon(answered.next()).await,
        Some(Err(Error::InvalidArgument { message })) if message.contains("went away")
    ));
    assert!(soon(answered.next()).await.is_none());
}

#[test]
fn the_url_picks_the_guest_port() {
    assert_eq!(port(&get("http://localhost:3000/a")).unwrap(), 3000);
    assert_eq!(port(&get("http://anything.at.all/")).unwrap(), 80);
    assert_eq!(port(&get("http://[::1]:8080/")).unwrap(), 8080);
    assert_eq!(port(&get("http://[::1]/")).unwrap(), 80);
    for (url, why) in [
        ("https://localhost/", "not an `http://` URL"),
        ("/only/a/path", "not an `http://` URL"),
        ("http://localhost:0/", "port 0"),
        // A port that cannot be read is not the default one.
        ("http://localhost:99999/", "a port that is none"),
        ("http://localhost:80a0/", "a port that is none"),
        ("http://localhost:/", "a port that is none"),
        ("http://admin:secret@localhost:8080/", "names a user"),
    ] {
        match port(&get(url)) {
            Err(Error::InvalidArgument { message }) => {
                assert!(message.contains(why), "{url}: {message}");
            }
            other => panic!("{url}: {other:?}"),
        }
    }
}

/// A request is sent from whatever task its caller runs, on any thread.
#[test]
fn an_exchange_can_move_between_threads() {
    fn sendable<T: Send>(_: &T) {}
    let (end, _server) = connection();
    sendable(&exchange(end, get("http://localhost/")));
}

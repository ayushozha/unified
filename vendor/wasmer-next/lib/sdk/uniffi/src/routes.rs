//! The routes of a sandbox's network, and the functions of the other language that answer
//! them. The requests and responses of [`crate::SandboxCore::fetch`] are the same records.

use std::{fmt, sync::Arc};

use futures::StreamExt;
use wasmer_sdk::net::{Body, BodyRoom, Network, Request, Response};

use crate::{
    SdkError,
    policy::{Word, word},
};

/// One header of a request or a response. A name may be given more than once.
#[derive(Clone, Debug, uniffi::Record)]
pub struct HttpHeader {
    pub name: String,
    pub value: String,
}

/// A guest's request to a routed name, or the host's to a guest's server.
#[derive(Clone, Debug, uniffi::Record)]
pub struct RouteRequest {
    pub method: String,
    /// `http://HOST[:PORT]/path?query`, with the name the guest connected to. In a
    /// request to a guest's server the port is the guest's, and the name its `Host`.
    pub url: String,
    pub headers: Vec<HttpHeader>,
    pub body: Vec<u8>,
}

/// The answer to a [`RouteRequest`]: a function's, or a guest's server's.
#[derive(Clone, Debug, uniffi::Record)]
pub struct RouteResponse {
    pub status: u16,
    pub headers: Vec<HttpHeader>,
    pub body: Vec<u8>,
}

/// Where the answer to one request goes. The first of `respond` and `fail` counts.
#[derive(Debug, uniffi::Object)]
pub struct RouteReply(Word<Result<RouteResponse, String>>);

#[uniffi::export]
impl RouteReply {
    pub fn respond(&self, response: RouteResponse) {
        self.0.say(Ok(response));
    }

    /// The function failed, and the guest is answered `500`.
    pub fn fail(&self, message: String) {
        self.0.say(Err(message));
    }
}

/// A function of the other language that answers a route's requests.
#[uniffi::export(with_foreign)]
pub trait RouteHandler: Send + Sync {
    /// Starts answering `request` and returns without waiting for the answer, which goes
    /// to `reply`. The number it returns names the call to [`Self::cancel`].
    fn start(&self, request: RouteRequest, reply: Arc<RouteReply>) -> u64;

    /// Nobody waits for the answer of `call` anymore: the guest closed its connection, or
    /// the sandbox closed. The call may have been answered already.
    fn cancel(&self, call: u64);
}

/// What answers a route: a URL its requests are sent on to, or a function.
#[derive(Clone, uniffi::Enum)]
pub enum RouteTarget {
    Url { url: String },
    Handler { handler: Arc<dyn RouteHandler> },
}

impl fmt::Debug for RouteTarget {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Url { url } => write!(formatter, "Url({url:?})"),
            Self::Handler { .. } => formatter.write_str("Handler"),
        }
    }
}

/// One route of a `routes` layer. `host` is a name, or `*.name` for the names under it,
/// with `:PORT` when the route is not for port 80.
#[derive(Clone, Debug, uniffi::Record)]
pub struct Route {
    pub host: String,
    pub target: RouteTarget,
}

/// `network` with `routes` around it.
pub(crate) fn routed(network: Network, routes: Vec<Route>) -> Network {
    let room = BodyRoom::default();
    routes
        .into_iter()
        .fold(network, |network, route| match route.target {
            RouteTarget::Url { url } => network.route(route.host, url),
            RouteTarget::Handler { handler } => {
                let room = room.clone();
                network.route_fn(route.host, move |request| {
                    answer(handler.clone(), request, room.clone())
                })
            }
        })
}

/// Answers `request` with `handler`, which is given the body `room` has room for.
async fn answer(
    handler: Arc<dyn RouteHandler>,
    request: Request,
    room: BodyRoom,
) -> wasmer_sdk::Result<Response> {
    // Kept until the function answered: the body is the function's until then.
    let whole = match room.read(request).await? {
        Ok(whole) => whole,
        Err(refused) => return Ok(refused),
    };
    let request = RouteRequest {
        method: whole.head.method.to_string(),
        url: whole.head.uri.to_string(),
        headers: headers(&whole.head.headers),
        body: whole.body,
    };
    let start = |reply| handler.start(request, Arc::new(RouteReply(reply)));
    match word(start, |call| handler.cancel(call)).await {
        Some(Ok(answer)) => response(answer),
        Some(Err(message)) => Err(failed(message)),
        None => Err(failed("the route's function ended without an answer")),
    }
}

fn failed(message: impl Into<String>) -> wasmer_sdk::Error {
    wasmer_sdk::Error::Task {
        message: message.into(),
    }
}

fn response(answer: RouteResponse) -> wasmer_sdk::Result<Response> {
    let mut response = Response::new(Body::from(answer.body));
    *response.status_mut() = http::StatusCode::from_u16(answer.status)
        .map_err(|_| failed(format!("{} is not an HTTP status", answer.status)))?;
    for given in &answer.headers {
        let (name, value) = header(given).map_err(failed)?;
        response.headers_mut().append(name, value);
    }
    Ok(response)
}

/// The headers of a request or a response, one for each value of a name.
fn headers(headers: &http::HeaderMap) -> Vec<HttpHeader> {
    headers
        .iter()
        .map(|(name, value)| HttpHeader {
            name: name.to_string(),
            value: String::from_utf8_lossy(value.as_bytes()).into_owned(),
        })
        .collect()
}

/// A header the other language gave, or why it is none.
fn header(given: &HttpHeader) -> Result<(http::HeaderName, http::HeaderValue), String> {
    let name = http::HeaderName::try_from(given.name.as_str())
        .map_err(|_| format!("`{}` is not a header's name", given.name))?;
    let value = http::HeaderValue::try_from(given.value.as_str())
        .map_err(|_| format!("`{}` has a value no header holds", given.name))?;
    Ok((name, value))
}

/// The request [`crate::SandboxCore::fetch`] sends to a guest's server.
pub(crate) fn request(asked: RouteRequest) -> Result<Request, SdkError> {
    let invalid = |why: String| SdkError::invalid_argument(format!("`fetch`: {why}"));
    let mut request = Request::new(Body::from(asked.body));
    *request.method_mut() = http::Method::from_bytes(asked.method.as_bytes())
        .map_err(|_| invalid(format!("`{}` is not an HTTP method", asked.method)))?;
    *request.uri_mut() = asked
        .url
        .parse()
        .map_err(|_| invalid(format!("`{}` is not a URL", asked.url)))?;
    for given in &asked.headers {
        let (name, value) = header(given).map_err(invalid)?;
        request.headers_mut().append(name, value);
    }
    Ok(request)
}

/// What a guest's server answered, with its body read whole. The guest decides how long
/// the body is, so one past `limit` fails the request instead of being held.
pub(crate) async fn fetched(response: Response, limit: usize) -> wasmer_sdk::Result<RouteResponse> {
    let (head, mut body) = response.into_parts();
    let mut whole = Vec::new();
    while let Some(chunk) = body.next().await {
        let chunk = chunk?;
        if whole.len() + chunk.len() > limit {
            return Err(wasmer_sdk::Error::Fetch {
                message: format!(
                    "the response's body is longer than the {limit} bytes that are held whole"
                ),
            });
        }
        whole.extend_from_slice(&chunk);
    }
    Ok(RouteResponse {
        status: head.status.as_u16(),
        headers: headers(&head.headers),
        body: whole,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    };

    /// Room for a body of `body` bytes, and for bodies of `bodies` bytes together.
    fn room(body: usize, bodies: usize) -> BodyRoom {
        BodyRoom::new(body, bodies)
    }

    /// A handler that keeps what it was asked and answers when the test says so.
    #[derive(Default)]
    struct Kept {
        asked: Mutex<Vec<(RouteRequest, Arc<RouteReply>)>>,
        cancelled: AtomicU64,
    }

    impl RouteHandler for Kept {
        fn start(&self, request: RouteRequest, reply: Arc<RouteReply>) -> u64 {
            let mut asked = self.asked.lock().unwrap();
            asked.push((request, reply));
            asked.len() as u64
        }

        fn cancel(&self, call: u64) {
            self.cancelled.store(call, Ordering::SeqCst);
        }
    }

    fn post(body: Body) -> Request {
        let mut request = Request::new(body);
        *request.method_mut() = http::Method::POST;
        *request.uri_mut() = "http://api.local/v1?x=1".parse().unwrap();
        request
            .headers_mut()
            .insert("x-token", http::HeaderValue::from_static("abc"));
        request
    }

    #[tokio::test]
    async fn a_function_is_given_the_request_and_its_answer_goes_to_the_guest() {
        let kept = Arc::new(Kept::default());
        let chunks = futures::stream::iter([Ok("hel".into()), Ok("lo".into())]);
        let request = post(Body::from_stream(chunks));
        let answering = tokio::spawn(answer(kept.clone(), request, room(5, 5)));
        let (request, reply) = loop {
            if let Some(asked) = kept.asked.lock().unwrap().pop() {
                break asked;
            }
            tokio::task::yield_now().await;
        };
        assert_eq!(request.method, "POST");
        assert_eq!(request.url, "http://api.local/v1?x=1");
        assert_eq!(request.body, b"hello");
        let [header] = &request.headers[..] else {
            panic!("one header was sent: {:?}", request.headers);
        };
        assert_eq!((&*header.name, &*header.value), ("x-token", "abc"));

        let cookie = |value: &str| HttpHeader {
            name: "Set-Cookie".into(),
            value: value.into(),
        };
        reply.respond(RouteResponse {
            status: 201,
            headers: vec![cookie("a=1"), cookie("b=2")],
            body: b"made".to_vec(),
        });
        // Only the first answer counts.
        reply.fail("late".into());
        let response = answering.await.unwrap().unwrap();
        assert_eq!(response.status(), 201);
        let cookies: Vec<_> = response.headers().get_all("set-cookie").iter().collect();
        assert_eq!(cookies, ["a=1", "b=2"]);
        assert_eq!(&response.into_body().bytes().await.unwrap()[..], b"made");
        // A call that was answered is not cancelled.
        assert_eq!(kept.cancelled.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn a_body_past_the_limit_is_refused_without_calling_the_function() {
        let kept = Arc::new(Kept::default());
        let response = answer(kept.clone(), post(Body::from("hello!")), room(5, 9))
            .await
            .unwrap();
        assert_eq!(response.status(), 413);

        // A body that says it is too long is refused before any of it is read.
        let read = Arc::new(AtomicU64::new(0));
        let counted = read.clone();
        let chunks = futures::stream::poll_fn(move |_| {
            counted.fetch_add(1, Ordering::SeqCst);
            std::task::Poll::Ready(Some(Ok("hello!".into())))
        });
        let mut request = post(Body::from_stream(chunks));
        let length = http::HeaderValue::from_static("6");
        request.headers_mut().insert("content-length", length);
        let response = answer(kept.clone(), request, room(5, 9)).await.unwrap();
        assert_eq!(response.status(), 413);
        assert_eq!(read.load(Ordering::SeqCst), 0);
        assert!(kept.asked.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn the_bodies_held_together_have_a_limit_too() {
        let kept = Arc::new(Kept::default());
        let room = room(5, 8);
        let first = tokio::spawn(answer(
            kept.clone(),
            post(Body::from("hello")),
            room.clone(),
        ));
        while kept.asked.lock().unwrap().is_empty() {
            tokio::task::yield_now().await;
        }
        // The first function has not answered, so its body is still held.
        let second = answer(kept.clone(), post(Body::from("hello")), room.clone());
        assert_eq!(second.await.unwrap().status(), 503);
        assert_eq!(room.held(), 5);

        // An answer gives the room back.
        let (_, reply) = kept.asked.lock().unwrap().pop().unwrap();
        reply.fail("done".into());
        assert!(first.await.unwrap().is_err());
        assert_eq!(room.held(), 0);
        let third = tokio::spawn(answer(kept.clone(), post(Body::from("hello")), room));
        while kept.asked.lock().unwrap().is_empty() {
            tokio::task::yield_now().await;
        }
        third.abort();
    }

    #[tokio::test]
    async fn a_function_that_fails_or_answers_what_is_no_response_is_an_error() {
        let kept = Arc::new(Kept::default());
        let answer_of = |status: u16, name: Option<&str>| {
            Some(Ok(RouteResponse {
                status,
                headers: name
                    .map(|name| HttpHeader {
                        name: name.into(),
                        value: "x".into(),
                    })
                    .into_iter()
                    .collect(),
                body: Vec::new(),
            }))
        };
        let answers = [
            Some(Err("ValueError: no".to_owned())),
            answer_of(20, None),
            answer_of(200, Some("not a name")),
            // The function went away with its reply.
            None,
        ];
        for given in answers {
            let answering = tokio::spawn(answer(kept.clone(), post(Body::empty()), room(5, 5)));
            let (_, reply) = loop {
                if let Some(asked) = kept.asked.lock().unwrap().pop() {
                    break asked;
                }
                tokio::task::yield_now().await;
            };
            match given {
                Some(Ok(response)) => reply.respond(response),
                Some(Err(message)) => reply.fail(message),
                None => {}
            }
            drop(reply);
            assert!(answering.await.unwrap().is_err());
        }
    }

    #[tokio::test]
    async fn a_fetch_is_a_request_made_of_the_record_and_a_response_read_whole() {
        let header = |name: &str, value: &str| HttpHeader {
            name: name.into(),
            value: value.into(),
        };
        let asked = |method: &str, url: &str, headers: Vec<HttpHeader>| RouteRequest {
            method: method.into(),
            url: url.into(),
            headers,
            body: b"hello".to_vec(),
        };
        let accept = vec![header("Accept", "text/plain"), header("accept", "*/*")];
        let made = request(asked("PUT", "http://app.local:8080/v1?x=1", accept)).unwrap();
        assert_eq!(made.method(), http::Method::PUT);
        assert_eq!(made.uri(), "http://app.local:8080/v1?x=1");
        let accepted: Vec<_> = made.headers().get_all("accept").iter().collect();
        assert_eq!(accepted, ["text/plain", "*/*"]);
        assert_eq!(&made.into_body().bytes().await.unwrap()[..], b"hello");

        let refused = [
            (
                asked("NOT A METHOD", "http://app.local/", Vec::new()),
                "is not an HTTP method",
            ),
            (
                asked("GET", "http://app local/", Vec::new()),
                "is not a URL",
            ),
            (
                asked("GET", "http://app.local/", vec![header("not a name", "x")]),
                "is not a header's name",
            ),
            (
                asked("GET", "http://app.local/", vec![header("x-line", "a\nb")]),
                "has a value no header holds",
            ),
        ];
        for (asked, why) in refused {
            let Err(SdkError::Failure { code, message }) = request(asked) else {
                panic!("a request was made of what is none: {why}");
            };
            assert_eq!(code, "INVALID_ARGUMENT", "{message}");
            assert!(
                message.starts_with("`fetch`: ") && message.contains(why),
                "{message}"
            );
        }

        let answered = || {
            let chunks = futures::stream::iter([Ok("hel".into()), Ok("lo".into())]);
            let mut response = Response::new(Body::from_stream(chunks));
            *response.status_mut() = http::StatusCode::CREATED;
            for cookie in ["a=1", "b=2"] {
                let cookie = http::HeaderValue::from_static(cookie);
                response.headers_mut().append("set-cookie", cookie);
            }
            response
        };
        let whole = fetched(answered(), 5).await.unwrap();
        assert_eq!((whole.status, &whole.body[..]), (201, &b"hello"[..]));
        let cookies: Vec<_> = whole
            .headers
            .iter()
            .map(|sent| (&*sent.name, &*sent.value))
            .collect();
        assert_eq!(cookies, [("set-cookie", "a=1"), ("set-cookie", "b=2")]);
        // A guest's server decides how long its answer is, and the host how much it holds.
        let error = fetched(answered(), 4).await.unwrap_err();
        assert_eq!(error.code(), "FETCH_FAILED", "{error}");
    }

    #[tokio::test]
    async fn a_request_that_is_dropped_cancels_its_call() {
        let kept = Arc::new(Kept::default());
        let answering = tokio::spawn(answer(kept.clone(), post(Body::empty()), room(5, 5)));
        while kept.asked.lock().unwrap().is_empty() {
            tokio::task::yield_now().await;
        }
        answering.abort();
        assert!(answering.await.unwrap_err().is_cancelled());
        assert_eq!(kept.cancelled.load(Ordering::SeqCst), 1);
    }
}

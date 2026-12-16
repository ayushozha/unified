//! What a `routes` layer is made of: the names it answers HTTP for, and what answers.

use super::normalize_name;
use crate::{Error, Result};
use bytes::{Bytes, BytesMut};
use futures::{Stream, StreamExt, future::BoxFuture, stream::BoxStream};
use std::{
    fmt,
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    task::{Context, Poll},
};

/// The request a route's function is called with. Its URI is whole
/// (`http://api.local/path?q`), its headers are the guest's, and its body is the guest's
/// as it arrives.
pub type Request = http::Request<Body>;

/// What a route's function answers with. The layer frames the body: by the
/// `Content-Length` header when the response has one, by the body's length when it was
/// made from bytes, and in chunks otherwise.
pub type Response = http::Response<Body>;

/// An HTTP body: bytes read in chunks.
///
/// A body is a [`Stream`] of chunks. One made from bytes has one chunk; a request's body
/// yields the guest's bytes as they arrive, and waits for the guest when there are none.
pub struct Body(Chunks);

enum Chunks {
    /// One chunk, empty once it was read.
    Whole(Bytes),
    Stream(BoxStream<'static, Result<Bytes>>),
}

impl Body {
    /// A body with no bytes.
    #[must_use]
    pub fn empty() -> Self {
        Self(Chunks::Whole(Bytes::new()))
    }

    /// A body whose chunks come from `stream`. An error ends the body: in a response,
    /// the guest's connection is closed, so the guest sees that the body was cut short.
    pub fn from_stream(stream: impl Stream<Item = Result<Bytes>> + Send + 'static) -> Self {
        Self(Chunks::Stream(stream.boxed()))
    }

    /// Reads the body to its end.
    ///
    /// # Errors
    ///
    /// Returns the error the body ended with: for a request's body, that the guest closed
    /// the connection or sent a body that cannot be read.
    pub async fn bytes(mut self) -> Result<Bytes> {
        if let Chunks::Whole(whole) = &mut self.0 {
            return Ok(std::mem::take(whole));
        }
        let mut all = BytesMut::new();
        while let Some(chunk) = self.next().await {
            all.extend_from_slice(&chunk?);
        }
        Ok(all.freeze())
    }

    /// The body's length, when it is known before the body is read.
    pub(crate) fn length(&self) -> Option<u64> {
        match &self.0 {
            Chunks::Whole(whole) => Some(whole.len() as u64),
            Chunks::Stream(_) => None,
        }
    }
}

impl Stream for Body {
    type Item = Result<Bytes>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        match &mut self.0 {
            Chunks::Whole(whole) if whole.is_empty() => Poll::Ready(None),
            Chunks::Whole(whole) => Poll::Ready(Some(Ok(std::mem::take(whole)))),
            Chunks::Stream(stream) => stream.poll_next_unpin(cx),
        }
    }
}

impl Default for Body {
    fn default() -> Self {
        Self::empty()
    }
}

impl fmt::Debug for Body {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0 {
            Chunks::Whole(whole) => write!(f, "Body({} bytes)", whole.len()),
            Chunks::Stream(_) => f.write_str("Body(stream)"),
        }
    }
}

impl From<Bytes> for Body {
    fn from(bytes: Bytes) -> Self {
        Self(Chunks::Whole(bytes))
    }
}

impl From<Vec<u8>> for Body {
    fn from(bytes: Vec<u8>) -> Self {
        Bytes::from(bytes).into()
    }
}

impl From<String> for Body {
    fn from(text: String) -> Self {
        Bytes::from(text).into()
    }
}

impl From<&'static str> for Body {
    fn from(text: &'static str) -> Self {
        Bytes::from_static(text.as_bytes()).into()
    }
}

impl From<&'static [u8]> for Body {
    fn from(bytes: &'static [u8]) -> Self {
        Bytes::from_static(bytes).into()
    }
}

/// Room to read request bodies whole, for route functions that take a body as bytes, as
/// the Python and JavaScript ones do.
///
/// A guest decides how long a body is and how many requests it sends at once, so the room
/// bounds both: the length of one body, and what the bodies read and not yet answered
/// take together. Clones share that second bound.
#[derive(Clone, Debug)]
pub struct BodyRoom {
    /// The most of one body.
    body: usize,
    /// The most the bodies held take together.
    bodies: usize,
    held: Arc<AtomicUsize>,
}

impl BodyRoom {
    /// The most of one body in [`BodyRoom::default`]: 64 MiB.
    pub const BODY: usize = 64 * 1024 * 1024;
    /// The most the bodies held take together in [`BodyRoom::default`]: 256 MiB.
    pub const BODIES: usize = 256 * 1024 * 1024;

    /// Room for a body of `body` bytes, and for bodies of `bodies` bytes together.
    #[must_use]
    pub fn new(body: usize, bodies: usize) -> Self {
        Self {
            body,
            bodies,
            held: Arc::default(),
        }
    }

    /// The bytes of the bodies held now.
    #[must_use]
    pub fn held(&self) -> usize {
        self.held.load(Ordering::Relaxed)
    }

    /// Reads `request`'s body whole, or says what to answer instead.
    ///
    /// The answer instead is `413 Payload Too Large` for a body longer than one body may
    /// be, which is not read at all when its `Content-Length` says so, so a guest that
    /// waits to be told to send it never sends it. It is `503 Service Unavailable` when
    /// the bodies held would take more than they may together. A body read counts until
    /// its [`WholeRequest`] is dropped.
    ///
    /// # Errors
    ///
    /// Returns the error the body ended with.
    pub async fn read(
        &self,
        request: Request,
    ) -> Result<std::result::Result<WholeRequest, Response>> {
        let refused = |status| {
            let mut refused = Response::new(Body::empty());
            *refused.status_mut() = status;
            Ok(Err(refused))
        };
        let (head, mut body) = request.into_parts();
        let declared = head
            .headers
            .get(http::header::CONTENT_LENGTH)
            .and_then(|length| length.to_str().ok()?.parse::<u64>().ok());
        if declared.is_some_and(|length| length > self.body as u64) {
            return refused(http::StatusCode::PAYLOAD_TOO_LARGE);
        }
        let mut held = Held {
            all: self.held.clone(),
            bytes: 0,
        };
        let mut whole = Vec::new();
        while let Some(chunk) = body.next().await {
            let chunk = chunk?;
            if whole.len() + chunk.len() > self.body {
                return refused(http::StatusCode::PAYLOAD_TOO_LARGE);
            }
            if !held.add(chunk.len(), self.bodies) {
                return refused(http::StatusCode::SERVICE_UNAVAILABLE);
            }
            whole.extend_from_slice(&chunk);
        }
        Ok(Ok(WholeRequest {
            head,
            body: whole,
            _held: held,
        }))
    }
}

impl Default for BodyRoom {
    fn default() -> Self {
        Self::new(Self::BODY, Self::BODIES)
    }
}

/// A request whose body [`BodyRoom::read`] read whole. The body counts against the room
/// until this is dropped, so keep it until the function that is given the body answered.
#[derive(Debug)]
pub struct WholeRequest {
    /// The request's method, URI and headers.
    pub head: http::request::Parts,
    /// The request's body.
    pub body: Vec<u8>,
    _held: Held,
}

/// One request's part of the bodies held, given back when it is dropped.
#[derive(Debug)]
struct Held {
    all: Arc<AtomicUsize>,
    bytes: usize,
}

impl Held {
    /// Counts `more` bytes, and says whether the bodies held are still `most` at most.
    fn add(&mut self, more: usize, most: usize) -> bool {
        self.bytes += more;
        self.all.fetch_add(more, Ordering::Relaxed) + more <= most
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        self.all.fetch_sub(self.bytes, Ordering::Relaxed);
    }
}

/// A route's function, as the layer calls it.
pub(crate) type Handler =
    Arc<dyn Fn(Request) -> BoxFuture<'static, Result<Response>> + Send + Sync>;

/// What answers a route, as it was described.
#[derive(Clone)]
pub(crate) enum Target {
    /// Requests are sent on to this base URL.
    Forward(String),
    Handler(Handler),
}

/// One `routes` layer as it was described: keys and what answers them, in the order
/// given.
#[derive(Clone, Default)]
pub(crate) struct Routes(Vec<(String, Target)>);

impl Routes {
    pub(crate) fn push(&mut self, key: String, target: Target) {
        self.0.push((key, target));
    }

    /// Parses the keys and the URLs.
    pub(crate) fn compile(&self) -> Result<RouteTable> {
        let mut routes: Vec<Route> = Vec::with_capacity(self.0.len());
        for (key, target) in &self.0 {
            let (host, port) = parse_key(key)?;
            let answer = match target {
                Target::Forward(base) => Answer::Forward(parse_base(key, base)?),
                Target::Handler(handler) => Answer::Handler(handler.clone()),
            };
            // As in a map, a key given again replaces what it had.
            routes.retain(|route| route.host != host || route.port != port);
            routes.push(Route { host, port, answer });
        }
        Ok(RouteTable(routes))
    }
}

impl fmt::Debug for Routes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut map = f.debug_map();
        for (key, target) in &self.0 {
            match target {
                Target::Forward(base) => map.entry(key, base),
                Target::Handler(_) => map.entry(key, &format_args!("<function>")),
            };
        }
        map.finish()
    }
}

/// Reads a route's key: `name` or `*.name`, then `:port` (80 when left out).
fn parse_key(key: &str) -> Result<(Host, u16)> {
    let invalid = |why: &str| Error::InvalidArgument {
        message: format!("`Network::route`: `{key}` is not a route's host: {why}"),
    };
    let (host, port) = match key.rsplit_once(':') {
        Some((host, port)) => match port.parse::<u16>() {
            Ok(port) if port != 0 => (host, port),
            _ => return Err(invalid("the port is a number from 1 to 65535")),
        },
        None => (key, 80),
    };
    let (under, name) = match host.strip_prefix("*.") {
        Some(name) => (true, name),
        None => (false, host),
    };
    let name = normalize_name(name)
        .ok_or_else(|| invalid("a name is letters, digits, `-`, `_` and `.`"))?;
    // A route answers for a name, which the guest resolves to reach it.
    if name.split('.').all(|label| label.parse::<u64>().is_ok()) {
        return Err(invalid("it is an address, and a route is for a name"));
    }
    Ok(if under {
        (Host::Under(name), port)
    } else {
        (Host::Name(name), port)
    })
}

/// Reads the URL a string route sends requests on to.
fn parse_base(key: &str, base: &str) -> Result<url::Url> {
    let invalid = |why: &str| Error::InvalidArgument {
        message: format!("`Network::route`: `{base}` is not a URL to route `{key}` to: {why}"),
    };
    let url = url::Url::parse(base).map_err(|error| invalid(&error.to_string()))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(invalid("the scheme is `http` or `https`"));
    }
    if url.host_str().is_none() {
        return Err(invalid("it names no host"));
    }
    // The guest's path and query are added to the URL, so it has none of its own after
    // the path.
    if url.query().is_some() || url.fragment().is_some() {
        return Err(invalid("it ends with its path, with no `?` or `#`"));
    }
    Ok(url)
}

/// A layer's routes, parsed.
#[derive(Clone)]
pub(crate) struct RouteTable(Vec<Route>);

#[derive(Clone)]
struct Route {
    host: Host,
    port: u16,
    answer: Answer,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Host {
    /// A name, lower case, without the trailing dot.
    Name(String),
    /// `*.name`: every name under `name`, which itself is not included.
    Under(String),
}

impl Host {
    /// How much of `name` the host spells out, when it is about `name` at all: an exact
    /// name beats every `*.` pattern, and a longer pattern a shorter one.
    fn rank(&self, name: &str) -> Option<usize> {
        match self {
            Self::Name(exact) => (exact == name).then_some(usize::MAX),
            Self::Under(parent) => name
                .strip_suffix(parent.as_str())
                .is_some_and(|head| head.ends_with('.') && head.len() > 1)
                .then_some(parent.len()),
        }
    }
}

/// What answers a route.
#[derive(Clone)]
pub(crate) enum Answer {
    /// Requests are sent on to this base URL.
    Forward(url::Url),
    Handler(Handler),
}

impl fmt::Debug for RouteTable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut map = f.debug_map();
        for route in &self.0 {
            let key = format_args!("{:?}:{}", route.host, route.port);
            match &route.answer {
                Answer::Forward(base) => map.entry(&key, &base.as_str()),
                Answer::Handler(_) => map.entry(&key, &format_args!("<function>")),
            };
        }
        map.finish()
    }
}

impl RouteTable {
    /// The names routed by name, not by a `*.` pattern.
    pub(crate) fn names(&self) -> impl Iterator<Item = &str> {
        self.0.iter().filter_map(|route| match &route.host {
            Host::Name(name) => Some(name.as_str()),
            Host::Under(_) => None,
        })
    }

    /// Whether a route is for `name` (lower case, no trailing dot), on whatever port.
    pub(crate) fn routes_name(&self, name: &str) -> bool {
        self.0.iter().any(|route| route.host.rank(name).is_some())
    }

    /// What answers `name` on `port`: the route that spells out the most of the name.
    pub(crate) fn find(&self, name: &str, port: u16) -> Option<&Answer> {
        self.0
            .iter()
            .filter(|route| route.port == port)
            .filter_map(|route| Some((route.host.rank(name)?, &route.answer)))
            .max_by_key(|(rank, _)| *rank)
            .map(|(_, answer)| answer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(keys: &[(&str, &str)]) -> RouteTable {
        let mut routes = Routes::default();
        for (key, base) in keys {
            routes.push((*key).into(), Target::Forward((*base).into()));
        }
        routes.compile().unwrap()
    }

    fn base(answer: Option<&Answer>) -> Option<&str> {
        match answer? {
            Answer::Forward(url) => Some(url.as_str()),
            Answer::Handler(_) => Some("<function>"),
        }
    }

    #[test]
    fn a_key_is_a_name_or_its_subdomains_with_a_port() {
        let routes = table(&[
            ("Deb.Debian.org.", "https://mirror.example/debian"),
            ("api.local:8080", "http://127.0.0.1:9000"),
            ("*.example.org", "https://wild.example"),
            ("*.eu.example.org", "https://eu.example"),
            ("www.example.org", "https://www.example"),
        ]);
        assert_eq!(
            base(routes.find("deb.debian.org", 80)),
            Some("https://mirror.example/debian")
        );
        assert_eq!(base(routes.find("deb.debian.org", 443)), None);
        assert_eq!(
            base(routes.find("api.local", 8080)),
            Some("http://127.0.0.1:9000/")
        );
        assert_eq!(base(routes.find("api.local", 80)), None);
        // The route that spells out the most of the name answers.
        assert_eq!(
            base(routes.find("www.example.org", 80)),
            Some("https://www.example/")
        );
        assert_eq!(
            base(routes.find("a.eu.example.org", 80)),
            Some("https://eu.example/")
        );
        assert_eq!(
            base(routes.find("a.example.org", 80)),
            Some("https://wild.example/")
        );
        assert_eq!(base(routes.find("example.org", 80)), None);

        assert!(routes.routes_name("api.local"));
        assert!(routes.routes_name("x.y.example.org"));
        assert!(!routes.routes_name("example.org"));
        assert_eq!(
            routes.names().collect::<Vec<_>>(),
            ["deb.debian.org", "api.local", "www.example.org"]
        );
    }

    #[test]
    fn a_key_given_again_replaces_what_it_had() {
        let routes = table(&[
            ("api.local", "http://first.example"),
            ("API.local:80", "http://second.example"),
        ]);
        assert_eq!(
            base(routes.find("api.local", 80)),
            Some("http://second.example/")
        );
        assert_eq!(routes.names().count(), 1);
    }

    #[test]
    fn a_bad_key_or_url_is_named_in_the_error() {
        let fails = |key: &str, base: &str| {
            let mut routes = Routes::default();
            routes.push(key.into(), Target::Forward(base.into()));
            match routes.compile() {
                Err(Error::InvalidArgument { message }) => message,
                _ => panic!("`{key}` to `{base}` compiled"),
            }
        };
        for key in [
            "",
            "*",
            "*.",
            "10.0.0.1",
            "a b",
            "api.local:0",
            "api.local:http",
            "[::1]",
        ] {
            let message = fails(key, "http://ok.example");
            assert!(message.contains(&format!("`{key}`")), "{message}");
        }
        for base in [
            "",
            "mirror.example",
            "ftp://mirror.example",
            "https://m.example/?a=1",
        ] {
            let message = fails("api.local", base);
            assert!(message.contains(&format!("`{base}`")), "{message}");
        }
    }

    fn post(body: Body) -> Request {
        let mut request = Request::new(body);
        *request.method_mut() = http::Method::POST;
        *request.uri_mut() = "http://api.local/v1".parse().unwrap();
        request
    }

    fn read(room: &BodyRoom, request: Request) -> std::result::Result<WholeRequest, u16> {
        futures::executor::block_on(room.read(request))
            .unwrap()
            .map_err(|refused| refused.status().as_u16())
    }

    #[test]
    fn a_body_is_read_whole_and_held_until_its_request_is_dropped() {
        let room = BodyRoom::new(5, 5);
        let chunks = futures::stream::iter([Ok("hel".into()), Ok("lo".into())]);
        let whole = read(&room, post(Body::from_stream(chunks))).unwrap();
        assert_eq!(whole.head.method, http::Method::POST);
        assert_eq!(whole.body, b"hello");
        assert_eq!(room.held(), 5);
        drop(whole);
        assert_eq!(room.held(), 0);
    }

    #[test]
    fn a_body_past_the_limit_is_refused_and_one_that_says_so_is_not_read() {
        let room = BodyRoom::new(5, 9);
        assert_eq!(read(&room, post(Body::from("hello!"))).unwrap_err(), 413);
        assert_eq!(room.held(), 0);

        let polled = Arc::new(AtomicUsize::new(0));
        let counted = polled.clone();
        let chunks = futures::stream::poll_fn(move |_| {
            counted.fetch_add(1, Ordering::SeqCst);
            Poll::Ready(Some(Ok("hello!".into())))
        });
        let mut request = post(Body::from_stream(chunks));
        let length = http::HeaderValue::from_static("6");
        request
            .headers_mut()
            .insert(http::header::CONTENT_LENGTH, length);
        assert_eq!(read(&room, request).unwrap_err(), 413);
        assert_eq!(polled.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn the_bodies_held_together_have_a_limit_and_clones_share_it() {
        let room = BodyRoom::new(5, 8);
        let first = read(&room, post(Body::from("hello"))).unwrap();
        assert_eq!(
            read(&room.clone(), post(Body::from("hello"))).unwrap_err(),
            503
        );
        assert_eq!(room.held(), 5);
        drop(first);
        let second = read(&room.clone(), post(Body::from("hello"))).unwrap();
        assert_eq!(room.held(), 5);
        drop(second);
        assert_eq!(room.held(), 0);
    }
}

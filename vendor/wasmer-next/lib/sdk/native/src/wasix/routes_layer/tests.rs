//! Tests of the routes layer over a backend that records what reaches it.

use super::*;
use crate::net::{Body, Network, Policy, Response};
use futures::future::BoxFuture;
use std::time::Duration;
use wasmer_package::http::{HttpRequest, HttpResponse};
use wlk_vnet::StreamState;

/// An HTTP client that reaches nothing.
#[derive(Debug)]
struct NoHttp;

impl HttpClient for NoHttp {
    fn request(&self, _: HttpRequest) -> BoxFuture<'_, anyhow::Result<HttpResponse>> {
        Box::pin(async { anyhow::bail!("no network") })
    }
}

/// A backend that answers names from a table and records what reaches it. `connect`
/// fails with `ECONNABORTED`, which no layer returns, so a test tells "reached the inner
/// backend" from "answered by the layer".
#[derive(Default)]
struct Inner {
    names: Mutex<HashMap<String, Vec<IpAddr>>>,
    asked: Mutex<Vec<Lookup>>,
    connected: Mutex<Vec<SocketAddr>>,
    sent: Arc<Mutex<Vec<SocketAddr>>>,
}

impl Inner {
    fn answer(&self, name: &str, addresses: &[&str]) {
        let addresses = addresses.iter().map(|ip| ip.parse().unwrap()).collect();
        self.names
            .lock()
            .unwrap()
            .insert(name.to_owned(), addresses);
    }
}

impl Backend for Inner {
    fn connect(&self, peer: SocketAddr, _: WaitQueue) -> Result<Arc<dyn BackendStream>, Errno> {
        self.connected.lock().unwrap().push(peer);
        Err(Errno::ECONNABORTED)
    }

    fn datagram(&self, _: Domain, _: WaitQueue) -> Result<Arc<dyn BackendDatagram>, Errno> {
        Ok(Arc::new(Endpoint(self.sent.clone())))
    }

    fn publish(
        &self,
        _: SocketAddr,
        _: u32,
        _: Arc<dyn InboundSink>,
    ) -> Result<Box<dyn Publication>, std::io::Error> {
        Err(std::io::ErrorKind::Unsupported.into())
    }

    fn lookup(&self, lookup: Lookup, done: LookupDone) {
        self.asked.lock().unwrap().push(lookup.clone());
        let Lookup::Name(name) = lookup else {
            return done(Err(LookupError::Failed));
        };
        done(match self.names.lock().unwrap().get(&name) {
            Some(addrs) => Ok(Found {
                answer: Answer::Addrs {
                    canonical: name,
                    addrs: addrs.clone(),
                },
                ttl: 30,
            }),
            None => Err(LookupError::NotFound { ttl: 5 }),
        });
    }
}

struct Endpoint(Arc<Mutex<Vec<SocketAddr>>>);

impl Pollable for Endpoint {
    fn poll(&self, _: Option<&mut PollTable<'_>>) -> PollMask {
        PollMask::OUT
    }
}

impl BackendDatagram for Endpoint {
    fn send_to(&self, data: &[u8], to: SocketAddr) -> Result<usize, Errno> {
        self.0.lock().unwrap().push(to);
        Ok(data.len())
    }

    fn connect(&self, _: Option<SocketAddr>) -> Result<(), Errno> {
        Ok(())
    }

    fn take_error(&self) -> Option<Errno> {
        None
    }

    fn recv_from(&self, _: &mut [u8], _: bool) -> Result<(usize, usize, SocketAddr), Errno> {
        Err(Errno::EAGAIN)
    }

    fn input_len(&self) -> usize {
        0
    }

    fn set_option(&self, _: i32, _: i32, _: &[u8]) -> Result<(), Errno> {
        Ok(())
    }

    fn take_queued_error(&self) -> Option<QueuedError> {
        None
    }

    fn attach(&self, _: Option<WaitQueue>) -> Result<(), Errno> {
        Ok(())
    }
}

fn host() -> RouteHost {
    RouteHost {
        addresses: Arc::default(),
        rules: None,
        http: Arc::new(NoHttp),
        services: Services::new().unwrap(),
        stop: Arc::default(),
    }
}

/// The one `routes` layer `network` describes, around `inner`.
fn layer(network: &Network, inner: &Arc<Inner>, host: &RouteHost) -> Arc<RoutesLayer> {
    let [crate::net::Layer::Routes(routes)] = &network.layers[..] else {
        panic!("the network is one routes layer");
    };
    let inner: Arc<dyn Backend> = inner.clone();
    let table = routes.compile().unwrap();
    RoutesLayer::new(inner.clone(), inner, table, host.clone(), true)
}

/// The backend `network`'s layers make around `inner`, stacked as a sandbox stacks them.
fn stacked(network: &Network, inner: &Arc<Inner>, host: &RouteHost) -> Arc<dyn Backend> {
    use crate::{net::Layer, wasix::machine::NetLayer};
    let layers: Vec<NetLayer> = network
        .layers
        .iter()
        .map(|layer| match layer {
            Layer::Policy(policy) => NetLayer::Policy(policy.compile().unwrap()),
            Layer::Routes(routes) => NetLayer::Routes(routes.compile().unwrap()),
        })
        .collect();
    crate::wasix::layered(inner.clone(), &layers, host)
}

fn routed() -> Network {
    Network::offline()
        .route("deb.debian.org", "https://mirror.example")
        .route_fn("api.local", |request| async move {
            Ok(Response::new(Body::from(format!(
                "answered {}",
                request.uri()
            ))))
        })
        .route("*.cdn.example:8080", "http://127.0.0.1:9000")
}

fn resolve(backend: &dyn Backend, lookup: Lookup) -> Result<Found, LookupError> {
    let (send, answer) = std::sync::mpsc::channel();
    backend.lookup(lookup, Box::new(move |found| send.send(found).unwrap()));
    answer.recv().unwrap()
}

fn addresses(backend: &dyn Backend, name: &str) -> Vec<IpAddr> {
    match resolve(backend, Lookup::Name(name.into())) {
        Ok(Found {
            answer: Answer::Addrs { addrs, .. },
            ..
        }) => addrs,
        other => panic!("`{name}` resolved to {other:?}"),
    }
}

fn address(backend: &dyn Backend, name: &str) -> IpAddr {
    addresses(backend, name)[0]
}

/// The addresses, parsed.
fn ips(addresses: &[&str]) -> Vec<IpAddr> {
    addresses.iter().map(|ip| ip.parse().unwrap()).collect()
}

async fn soon<T>(work: impl Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(10), work)
        .await
        .expect("the layer did not answer")
}

/// Reads the connection to its end.
async fn read_all(io: &server::Io<dyn BackendStream>) -> String {
    let mut all = Vec::new();
    let mut chunk = [0; 1024];
    loop {
        match soon(io.read(&mut chunk)).await {
            Ok(read) if read > 0 => all.extend_from_slice(&chunk[..read]),
            _ => return String::from_utf8(all).unwrap(),
        }
    }
}

#[test]
fn a_routed_name_resolves_to_an_address_of_the_layer() {
    let inner = Arc::new(Inner::default());
    inner.answer("example.org", &["93.184.216.34"]);
    let host = host();
    let routes = layer(&routed(), &inner, &host);

    let api = address(&*routes, "API.local.");
    let deb = address(&*routes, "deb.debian.org");
    assert_ne!(api, deb);
    for reserved in [api, deb] {
        assert!(matches!(reserved, IpAddr::V4(ip) if ip.octets()[..2] == [250, 0]));
    }
    // The answer does not change, and the inner backend is never asked.
    assert_eq!(address(&*routes, "api.local"), api);
    assert!(inner.asked.lock().unwrap().is_empty());

    // Each name under a `*.` pattern is a name of its own.
    let first = address(&*routes, "a.cdn.example");
    let second = address(&*routes, "b.cdn.example");
    assert_ne!(first, second);
    assert_eq!(
        resolve(&*routes, Lookup::Addr(first)).unwrap().answer,
        Answer::Name("a.cdn.example".into())
    );

    // Every other question is the inner backend's.
    assert_eq!(
        address(&*routes, "example.org"),
        "93.184.216.34".parse::<IpAddr>().unwrap()
    );
    assert_eq!(
        resolve(&*routes, Lookup::Name("cdn.example".into())),
        Err(LookupError::NotFound { ttl: 5 })
    );
    let mail = Lookup::Forward(b"a query for the name's other records".to_vec());
    assert_eq!(resolve(&*routes, mail.clone()), Err(LookupError::Failed));
    assert_eq!(inner.asked.lock().unwrap().last(), Some(&mail));
}

#[test]
fn the_exits_answers_have_no_address_of_the_block() {
    let inner = Arc::new(Inner::default());
    inner.answer(
        "mixed.test",
        &["250.0.0.1", "93.184.216.34", "::ffff:250.1.2.3"],
    );
    inner.answer("taken.test", &["250.1.255.254"]);
    // The addresses right before and after the block.
    inner.answer("near.test", &["249.255.255.255", "250.2.0.0"]);
    let host = host();
    let routes = layer(&routed(), &inner, &host);

    // In this sandbox such an address is a routed name's, and the guest would be sent
    // to that name's route.
    assert_eq!(addresses(&*routes, "mixed.test"), ips(&["93.184.216.34"]));
    assert_eq!(
        resolve(&*routes, Lookup::Name("taken.test".into())),
        Err(LookupError::Failed)
    );
    assert_eq!(
        addresses(&*routes, "near.test"),
        ips(&["249.255.255.255", "250.2.0.0"])
    );
}

#[test]
fn a_layer_around_another_passes_its_names_on() {
    let inner = Arc::new(Inner::default());
    let host = host();
    let network = Network::offline()
        .route("under.local", "http://a.example")
        .policy(Policy::new())
        .route("over.local", "http://b.example");
    let backend = stacked(&network, &inner, &host);
    let (under, over) = (
        address(&*backend, "under.local"),
        address(&*backend, "over.local"),
    );
    assert!(Reserved::holds(under) && Reserved::holds(over));
    assert_ne!(under, over);
    assert!(inner.asked.lock().unwrap().is_empty());
}

#[tokio::test]
async fn what_goes_on_is_decided_by_the_policies_around_the_layer() {
    let inner = Arc::new(Inner::default());
    inner.answer("db.corp", &["10.0.0.5"]);
    inner.answer("db.example", &["203.0.113.5"]);
    let host = host();
    let network = Network::offline()
        .route("db.corp", "http://a.example")
        .route("db.example", "http://b.example")
        .policy(Policy::new().deny(["private"]));
    let backend = stacked(&network, &inner, &host);

    // The policy sees the name's address in the sandbox, which is no private one, and
    // decides the real one all the same.
    let private = SocketAddr::new(address(&*backend, "db.corp"), 5432);
    let refused = backend.connect(private, WaitQueue::new()).unwrap();
    assert_eq!(refused.state(), StreamState::Closed);
    assert_eq!(refused.take_error(), Some(Errno::EPERM));
    assert!(inner.connected.lock().unwrap().is_empty());

    // What the policy has nothing against goes on.
    let public = SocketAddr::new(address(&*backend, "db.example"), 5432);
    let sent = backend.connect(public, WaitQueue::new()).unwrap();
    assert_eq!(sent.take_error(), Some(Errno::ECONNABORTED));
    assert_eq!(
        *inner.connected.lock().unwrap(),
        ["203.0.113.5:5432".parse::<SocketAddr>().unwrap()]
    );

    // A route itself is not the policy's to refuse by the name's real address: the
    // guest's request never reaches it.
    let routed = SocketAddr::new(address(&*backend, "db.corp"), 80);
    let served = backend.connect(routed, WaitQueue::new()).unwrap();
    assert_eq!(served.state(), StreamState::Established);
    drop(served);
    soon(host.services.close()).await.unwrap();
}

/// A sandbox's own rules that admit no private address and not the name `secret.corp`.
#[derive(Debug)]
struct NothingPrivate;

impl NetworkPolicy for NothingPrivate {
    fn allows_socket(&self, address: SocketAddr, _: PolicyDirection) -> bool {
        !matches!(address.ip(), IpAddr::V4(ip) if ip.is_private())
    }

    fn allows_domain(&self, domain: &str) -> bool {
        domain != "secret.corp"
    }

    fn resolved_domain(&self, _: &str, _: &[IpAddr]) {}
}

#[test]
fn what_goes_on_is_decided_by_the_sandboxs_own_rules() {
    let inner = Arc::new(Inner::default());
    inner.answer("db.corp", &["10.0.0.5"]);
    inner.answer("secret.corp", &["203.0.113.9"]);
    inner.answer("mixed.corp", &["10.0.0.6", "203.0.113.10"]);
    let host = RouteHost {
        rules: Some(Arc::new(NothingPrivate)),
        ..host()
    };
    let network = Network::offline()
        .route("db.corp", "http://a.example")
        .route("secret.corp", "http://b.example")
        .route("mixed.corp", "http://c.example");
    let routes = layer(&network, &inner, &host);
    for name in ["db.corp", "secret.corp"] {
        let peer = SocketAddr::new(address(&*routes, name), 5432);
        let refused = routes.connect(peer, WaitQueue::new()).unwrap();
        assert_eq!(refused.take_error(), Some(Errno::EPERM), "{name}");
    }
    assert!(inner.connected.lock().unwrap().is_empty());

    // Of a name's addresses, the connection goes to one the rules admit.
    let peer = SocketAddr::new(address(&*routes, "mixed.corp"), 5432);
    let onward = routes.connect(peer, WaitQueue::new()).unwrap();
    assert_eq!(onward.take_error(), Some(Errno::ECONNABORTED));
    let admitted: SocketAddr = "203.0.113.10:5432".parse().unwrap();
    assert_eq!(*inner.connected.lock().unwrap(), [admitted]);
}

#[test]
fn names_routed_by_name_have_an_address_however_many_a_pattern_learned() {
    let inner = Arc::new(Inner::default());
    let host = host();
    let network = Network::offline()
        .route("*.wild.example", "http://w.example")
        .route("named.example", "http://n.example");
    let routes = layer(&network, &inner, &host);
    // The pattern may still learn as many names as a layer remembers.
    for index in 0..ROUTED_NAMES {
        address(&*routes, &format!("n{index}.wild.example"));
    }
    address(&*routes, "named.example");
}

#[test]
fn layers_of_one_sandbox_never_share_an_address() {
    let inner = Arc::new(Inner::default());
    let host = host();
    let under = layer(
        &Network::offline().route("a.local", "http://a.example"),
        &inner,
        &host,
    );
    let over = layer(
        &Network::offline().route("b.local", "http://b.example"),
        &inner,
        &host,
    );
    assert_ne!(address(&*under, "a.local"), address(&*over, "b.local"));
}

#[test]
fn a_pattern_remembers_only_so_many_names() {
    let inner = Arc::new(Inner::default());
    let host = host();
    let routes = layer(
        &Network::offline().route("*.wild.example", "http://w.example"),
        &inner,
        &host,
    );
    for index in 0..ROUTED_NAMES {
        address(&*routes, &format!("n{index}.wild.example"));
    }
    assert_eq!(
        resolve(&*routes, Lookup::Name("one-more.wild.example".into())),
        Err(LookupError::Failed)
    );
    // A name it has keeps resolving.
    address(&*routes, "n0.wild.example");
}

#[tokio::test]
async fn a_connection_to_a_route_is_served() {
    let inner = Arc::new(Inner::default());
    let host = host();
    let routes = layer(&routed(), &inner, &host);
    let peer = SocketAddr::new(address(&*routes, "api.local"), 80);

    let queue = WaitQueue::new();
    let stream = routes.connect(peer, queue.clone()).unwrap();
    assert_eq!(stream.state(), StreamState::Established);
    assert_eq!(stream.peer_addr(), peer);
    let io = server::Io::new(stream, queue);
    soon(io.write_all(b"GET /v1?x=1 HTTP/1.1\r\nConnection: close\r\n\r\n"))
        .await
        .unwrap();
    let answered = read_all(&io).await;
    assert!(answered.starts_with("HTTP/1.1 200 OK\r\n"), "{answered}");
    assert!(
        answered.ends_with("\r\n\r\nanswered http://api.local/v1?x=1"),
        "{answered}"
    );
    assert!(inner.connected.lock().unwrap().is_empty());

    drop(io);
    soon(host.services.close()).await.unwrap();
}

#[tokio::test]
async fn a_port_without_a_route_goes_on_under_the_real_name() {
    let inner = Arc::new(Inner::default());
    inner.answer("deb.debian.org", &["2001:db8::1", "151.101.0.204"]);
    let host = host();
    let routes = layer(&routed(), &inner, &host);
    let reserved = address(&*routes, "deb.debian.org");

    // `https://deb.debian.org` is not routed: it is the real host's.
    let peer = SocketAddr::new(reserved, 443);
    let stream = routes.connect(peer, WaitQueue::new()).unwrap();
    assert_eq!(stream.peer_addr(), peer);
    assert_eq!(
        *inner.asked.lock().unwrap(),
        [Lookup::Name("deb.debian.org".into())]
    );
    assert_eq!(
        *inner.connected.lock().unwrap(),
        ["151.101.0.204:443".parse::<SocketAddr>().unwrap()]
    );
    // The connection is the inner backend's, with what became of it there.
    assert_eq!(stream.state(), StreamState::Closed);
    assert_eq!(stream.take_error(), Some(Errno::ECONNABORTED));

    // A name that exists only as a route has nowhere else to go.
    let api = SocketAddr::new(address(&*routes, "api.local"), 5432);
    let nowhere = routes.connect(api, WaitQueue::new()).unwrap();
    assert_eq!(nowhere.take_error(), Some(Errno::EHOSTUNREACH));
    assert_eq!(inner.connected.lock().unwrap().len(), 1);

    // A route with a port serves that port alone.
    let cdn = address(&*routes, "x.cdn.example");
    assert_eq!(
        routes
            .connect(SocketAddr::new(cdn, 8080), WaitQueue::new())
            .unwrap()
            .state(),
        StreamState::Established
    );
    assert_eq!(
        routes
            .connect(SocketAddr::new(cdn, 80), WaitQueue::new())
            .unwrap()
            .state(),
        StreamState::Closed
    );

    // An address that is no route's is the inner backend's as it is.
    let outside: SocketAddr = "93.184.216.34:80".parse().unwrap();
    assert_eq!(
        routes.connect(outside, WaitQueue::new()).err(),
        Some(Errno::ECONNABORTED)
    );
    assert_eq!(inner.connected.lock().unwrap().last(), Some(&outside));
}

#[test]
fn a_datagram_to_a_routed_name_reaches_no_network() {
    let inner = Arc::new(Inner::default());
    let host = host();
    let routes = layer(&routed(), &inner, &host);
    let reserved = SocketAddr::new(address(&*routes, "deb.debian.org"), 443);
    let outside: SocketAddr = "1.1.1.1:53".parse().unwrap();

    let socket = routes.datagram(Domain::Inet, WaitQueue::new()).unwrap();
    assert_eq!(socket.send_to(b"quic", reserved), Err(Errno::EHOSTUNREACH));
    assert_eq!(socket.connect(Some(reserved)), Err(Errno::EHOSTUNREACH));
    assert_eq!(socket.send_to(b"dns", outside), Ok(3));
    assert_eq!(*inner.sent.lock().unwrap(), [outside]);
}

#[tokio::test]
async fn a_sandbox_that_closes_ends_what_its_routes_serve() {
    let inner = Arc::new(Inner::default());
    let host = host();
    let never = Network::offline().route_fn("slow.local", |_| {
        futures::future::pending::<crate::Result<Response>>()
    });
    let routes = layer(&never, &inner, &host);
    let peer = SocketAddr::new(address(&*routes, "slow.local"), 80);

    let queue = WaitQueue::new();
    let io = server::Io::new(routes.connect(peer, queue.clone()).unwrap(), queue);
    soon(io.write_all(b"GET / HTTP/1.1\r\n\r\n")).await.unwrap();
    host.stop.stop();
    assert_eq!(read_all(&io).await, "");
    // Nothing of the connection is left for the client to wait on, though the guest's
    // end is still open.
    soon(host.services.close()).await.unwrap();

    // A client that closed serves nothing new.
    assert_eq!(
        routes.connect(peer, WaitQueue::new()).err(),
        Some(Errno::ECONNREFUSED)
    );
}

#[test]
fn offline_has_no_name_and_no_way_out() {
    let peer: SocketAddr = "93.184.216.34:80".parse().unwrap();
    assert_eq!(
        NoExit.connect(peer, WaitQueue::new()).err(),
        Some(Errno::ENETUNREACH)
    );
    assert_eq!(
        NoExit.datagram(Domain::Inet, WaitQueue::new()).err(),
        Some(Errno::ENETUNREACH)
    );
    assert_eq!(
        resolve(&NoExit, Lookup::Name("example.org".into())),
        Err(LookupError::NotFound { ttl: ROUTE_TTL })
    );
}

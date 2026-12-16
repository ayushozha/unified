//! WISP carries TCP and name lookups. The page owns the JS bridge. A pool
//! worker drives vnet so taking socket locks never parks the page.
use crossbeam_queue::ArrayQueue;
use futures::{
    FutureExt, StreamExt,
    future::{BoxFuture, LocalBoxFuture, select},
    stream::FuturesUnordered,
    task::AtomicWaker,
};
use js_sys::{Array, Promise, Reflect, Uint8Array};
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    future::{Future, poll_fn},
    io,
    net::SocketAddr,
    pin::pin,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    task::{Context, Poll},
};
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;
use wlk_abi::Errno;
use wlk_vnet::endpoint::{
    EndpointChoice, EndpointKind, EndpointProvider, EndpointQuery, EndpointSourceId, EndpointTarget,
};
use wlk_vnet::{
    Answer, Backend, BackendDatagram, BackendStream, Domain, Found, InboundSink, Lookup,
    LookupDone, LookupError, Publication, WaitQueue,
};
use wlk_vnet_web::{Capabilities, Command, Config, Event, Transport, WebBackend};

use crate::tasks::ThreadPool;

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(typescript_type = "object")]
    pub type Bridge;
    #[wasm_bindgen(method, js_name = setWakeCallback)]
    fn set_wake(this: &Bridge, callback: &js_sys::Function);
    #[wasm_bindgen(method)]
    fn resolve(this: &Bridge, name: &str) -> Promise;
    #[wasm_bindgen(method, js_name = connectTcp)]
    fn connect_tcp(this: &Bridge, local: &str, peer: &str) -> Promise;
    #[wasm_bindgen(method, catch, js_name = socketRead)]
    fn read(this: &Bridge, id: u32, max: u32) -> Result<JsValue, JsValue>;
    #[wasm_bindgen(method, catch, js_name = socketWrite)]
    fn write(this: &Bridge, id: u32, bytes: &[u8]) -> Result<usize, JsValue>;
    #[wasm_bindgen(method, js_name = socketCloseReason)]
    fn reason(this: &Bridge, id: u32) -> Option<u32>;
    #[wasm_bindgen(method, catch, js_name = socketClose)]
    fn close_socket(this: &Bridge, id: u32) -> Result<(), JsValue>;
    #[wasm_bindgen(method)]
    fn close(this: &Bridge);
}

pub(crate) struct Prepared {
    pub bridge: Bridge,
    pub loopback: bool,
}

thread_local! {
    static CREATING: Cell<Option<Prepared>> = const { Cell::new(None) };
}

// As for Node's published ports, scope the grant to one poll of creation.
// Several sandboxes can be starting concurrently on the same thread.
pub(crate) async fn creating<F: Future>(mut grant: Option<Prepared>, create: F) -> F::Output {
    let mut create = pin!(create);
    poll_fn(|cx| {
        let previous = CREATING.replace(grant.take());
        let result = create.as_mut().poll(cx);
        grant = CREATING.replace(previous);
        result
    })
    .await
}

pub(crate) fn open(pool: &ThreadPool, closed: BoxFuture<'static, ()>) -> Option<Arc<dyn Backend>> {
    let Prepared { bridge, loopback } = CREATING.take()?;
    let (backend, driver) = WebBackend::new(Config::default(), Capabilities::wisp(true)).ok()?;
    let channel = Arc::new(Channel::new());
    let worker = channel.clone();
    pool.spawn(Box::new(move || {
        Box::pin(async move {
            let _ = select(Box::pin(driver.run(&*worker)), closed).await;
        })
    }))
    .ok()?;
    wasm_bindgen_futures::spawn_local(serve(bridge, channel));
    Some(Arc::new(Network { backend, loopback }))
}

struct Network {
    backend: Arc<WebBackend>,
    loopback: bool,
}

impl Backend for Network {
    fn endpoint_namespace(&self) -> Option<Arc<dyn EndpointProvider>> {
        self.loopback
            .then(|| Arc::new(Loopback(self.backend.clone())) as _)
    }

    fn connect(&self, peer: SocketAddr, queue: WaitQueue) -> Result<Arc<dyn BackendStream>, Errno> {
        // The namespace can also translate the gateway alias to host loopback.
        if !self.loopback && peer.ip().to_canonical().is_loopback() {
            return Err(Errno::ECONNREFUSED);
        }
        self.backend.connect(peer, queue)
    }

    fn lookup(&self, lookup: Lookup, done: LookupDone) {
        self.backend.lookup(lookup, done);
    }

    fn datagram(
        &self,
        domain: Domain,
        queue: WaitQueue,
    ) -> Result<Arc<dyn BackendDatagram>, Errno> {
        self.backend.datagram(domain, queue)
    }

    fn publish(
        &self,
        _: SocketAddr,
        _: u32,
        _: Arc<dyn InboundSink>,
    ) -> io::Result<Box<dyn Publication>> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

struct Loopback(Arc<WebBackend>);

impl EndpointProvider for Loopback {
    fn select(&self, query: &EndpointQuery) -> Result<EndpointChoice, Errno> {
        if query.kind == EndpointKind::Stream && query.destination.ip().to_canonical().is_loopback()
        {
            Ok(EndpointChoice::Provider(EndpointTarget::new(())))
        } else {
            Ok(EndpointChoice::Namespace)
        }
    }
    fn connect(
        &self,
        _: EndpointTarget,
        _: EndpointSourceId,
        _: SocketAddr,
        peer: SocketAddr,
        queue: WaitQueue,
    ) -> Result<Arc<dyn BackendStream>, Errno> {
        self.0.connect(peer, queue)
    }
}

// There is one producer and one consumer in each direction. A bounded
// channel that parks a sender on a mutex can trap on the browser thread.
// Register before testing readiness so a concurrent wake cannot be lost.
struct Channel {
    commands: ArrayQueue<Command>,
    events: ArrayQueue<Event>,
    worker: AtomicWaker,
    page: AtomicWaker,
    closed: AtomicBool,
}

impl Channel {
    fn new() -> Self {
        Self {
            commands: ArrayQueue::new(16),
            events: ArrayQueue::new(16),
            worker: AtomicWaker::new(),
            page: AtomicWaker::new(),
            closed: AtomicBool::new(false),
        }
    }

    async fn command(&self) -> Option<Command> {
        poll_fn(|cx| {
            self.page.register(cx.waker());
            if self.closed.load(Ordering::Acquire) {
                return Poll::Ready(None);
            }
            let Some(command) = self.commands.pop() else {
                return Poll::Pending;
            };
            self.worker.wake();
            Poll::Ready(Some(command))
        })
        .await
    }

    async fn post(&self, event: Event) -> bool {
        let mut pending = Some(event);
        poll_fn(|cx| {
            self.page.register(cx.waker());
            if self.closed.load(Ordering::Acquire) {
                return Poll::Ready(false);
            }
            if let Err(event) = self.events.push(pending.take().unwrap()) {
                pending = Some(event);
                return Poll::Pending;
            }
            self.worker.wake();
            Poll::Ready(true)
        })
        .await
    }
}

impl Transport for &Channel {
    fn capabilities(&self) -> Capabilities {
        Capabilities::wisp(true)
    }
    fn poll_send(&mut self, cx: &mut Context<'_>, command: &Command) -> Poll<Result<(), Errno>> {
        self.worker.register(cx.waker());
        // The driver retains a blocked command, including its request id.
        if self.commands.is_full() {
            return Poll::Pending;
        }
        self.commands
            .push(command.clone())
            .map_err(|_| Errno::ENETDOWN)?;
        self.page.wake();
        Poll::Ready(Ok(()))
    }
    fn poll_recv(&mut self, cx: &mut Context<'_>) -> Poll<Result<Event, Errno>> {
        self.worker.register(cx.waker());
        let Some(event) = self.events.pop() else {
            return Poll::Pending;
        };
        self.page.wake();
        Poll::Ready(Ok(event))
    }
    fn poll_closed(&mut self, cx: &mut Context<'_>) -> Poll<Errno> {
        self.worker.register(cx.waker());
        if self.closed.load(Ordering::Acquire) {
            Poll::Ready(Errno::ENETDOWN)
        } else {
            Poll::Pending
        }
    }
    fn close(&mut self) {
        self.closed.store(true, Ordering::Release);
        self.page.wake();
        self.worker.wake();
    }
}

// Coalesce notifications while the guest or driver is busy. One read
// per turn lets other streams and command replies make progress.
#[derive(Clone)]
struct Ready {
    queued: Rc<RefCell<HashSet<(u32, bool)>>>,
    tx: tokio::sync::mpsc::UnboundedSender<(u32, bool)>,
}

impl Ready {
    fn push(&self, id: u32, writable: bool) {
        if self.queued.borrow_mut().insert((id, writable)) {
            let _ = self.tx.send((id, writable));
        }
    }
}

enum Reply {
    Connected {
        request: u64,
        socket: u64,
        id: Result<u32, Errno>,
    },
    Resolved(Event),
}

async fn connect(bridge: &Bridge, request: u64, socket: u64, peer: SocketAddr) -> Reply {
    let id = JsFuture::from(bridge.connect_tcp("0.0.0.0:0", &peer.to_string()))
        .await
        .and_then(|result| Reflect::get(&result, &"id".into()))
        .ok()
        .and_then(|id| id.as_f64())
        .map(|id| id as u32)
        .ok_or(Errno::ECONNREFUSED);
    Reply::Connected {
        request,
        socket,
        id,
    }
}

async fn resolve(bridge: &Bridge, request: u64, name: String) -> Reply {
    let result = JsFuture::from(bridge.resolve(&name))
        .await
        .map_err(|_| LookupError::Failed)
        .map(|values| Found {
            answer: Answer::Addrs {
                canonical: name,
                addrs: Array::from(&values)
                    .iter()
                    .filter_map(|value| value.as_string()?.parse().ok())
                    .collect(),
            },
            // The bridge caches its DoH answers according to their own TTL.
            ttl: 0,
        });
    Reply::Resolved(Event::Lookup { request, result })
}

fn read(bridge: &Bridge, ready: &Ready, id: u32, socket: u64) -> Option<Event> {
    match bridge.read(id, 64 * 1024) {
        Ok(data) if data.is_undefined() => None,
        Ok(data) if data.is_null() => Some(match bridge.reason(id) {
            Some(1 | 2) | None => Event::Eof { socket },
            Some(0x42) => Event::Reset {
                socket,
                error: Errno::EHOSTUNREACH,
            },
            Some(0x43 | 0x47) => Event::Reset {
                socket,
                error: Errno::ETIMEDOUT,
            },
            Some(0x41 | 0x44 | 0x48 | 0x49) => Event::Reset {
                socket,
                error: Errno::ECONNREFUSED,
            },
            _ => Event::Reset {
                socket,
                error: Errno::ECONNRESET,
            },
        }),
        Ok(data) => {
            ready.push(id, false);
            Some(Event::Data {
                socket,
                data: data.unchecked_into::<Uint8Array>().to_vec(),
            })
        }
        Err(_) => Some(Event::Reset {
            socket,
            error: Errno::ECONNRESET,
        }),
    }
}

// WISP ids are scoped to the JS bridge. vnet allocates its own ids
// before a connection exists. Never assume equal numbering or order.
#[derive(Default)]
struct Streams {
    by_socket: HashMap<u64, Option<u32>>,
    by_id: HashMap<u32, u64>,
}

impl Streams {
    fn finish(&mut self, bridge: &Bridge, ready: &Ready, reply: Reply) -> Event {
        match reply {
            Reply::Resolved(event) => event,
            Reply::Connected {
                request,
                socket,
                id,
            } => {
                let result = id.map(|id| {
                    // A pending connection can outlive the guest's file descriptor.
                    if let Some(slot) = self.by_socket.get_mut(&socket) {
                        *slot = Some(id);
                        self.by_id.insert(id, socket);
                        ready.push(id, false);
                    } else {
                        let _ = bridge.close_socket(id);
                    }
                });
                if result.is_err() {
                    self.by_socket.remove(&socket);
                }
                Event::Complete { request, result }
            }
        }
    }

    fn close(&mut self, bridge: &Bridge, socket: u64) {
        if let Some(Some(id)) = self.by_socket.remove(&socket) {
            self.by_id.remove(&id);
            let _ = bridge.close_socket(id);
        }
    }

    fn send(&self, bridge: &Bridge, request: u64, socket: u64, data: &[u8]) -> Event {
        let result = self
            .by_socket
            .get(&socket)
            .copied()
            .flatten()
            .and_then(|id| bridge.write(id, data).ok());
        match result {
            Some(0) => Event::SendError {
                request,
                socket,
                error: Errno::EAGAIN,
            },
            Some(amount) => Event::Sent {
                request,
                socket,
                amount,
            },
            None => Event::SendError {
                request,
                socket,
                error: Errno::EPIPE,
            },
        }
    }
}

async fn serve(bridge: Bridge, channel: Arc<Channel>) {
    enum Next {
        Command(Command),
        Reply(Reply),
        Wake(u32, bool),
    }
    let (tx, mut wakes) = tokio::sync::mpsc::unbounded_channel();
    let ready = Ready {
        queued: Rc::default(),
        tx,
    };
    let notify = ready.clone();
    let wake = Closure::<dyn FnMut(u32, String) -> bool>::new(move |id, event: String| {
        notify.push(id, event == "writable");
        true
    });
    bridge.set_wake(wake.as_ref().unchecked_ref());
    let mut pending = FuturesUnordered::<LocalBoxFuture<'_, Reply>>::new();
    let mut streams = Streams::default();
    loop {
        let next = futures::select! {
            command = channel.command().fuse() => match command {
                Some(command) => Next::Command(command),
                None => break,
            },
            reply = pending.select_next_some() => Next::Reply(reply),
            wake = wakes.recv().fuse() => match wake {
                Some((id, writable)) => Next::Wake(id, writable),
                None => break,
            },
        };
        let event = match next {
            Next::Command(command) => match command {
                Command::Connect {
                    request,
                    socket,
                    peer,
                } => {
                    streams.by_socket.insert(socket, None);
                    pending.push(connect(&bridge, request, socket, peer).boxed_local());
                    continue;
                }
                Command::Lookup {
                    request,
                    lookup: Lookup::Name(name),
                } => {
                    pending.push(resolve(&bridge, request, name).boxed_local());
                    continue;
                }
                Command::Send {
                    request,
                    socket,
                    data,
                } => streams.send(&bridge, request, socket, &data),
                Command::Close { socket } | Command::Reset { socket } => {
                    streams.close(&bridge, socket);
                    continue;
                }
                // WISP has no half-close. vnet enforces the local shutdown
                // and closes the remote stream after draining accepted data.
                Command::Shutdown { request, .. } => Event::Complete {
                    request,
                    result: Ok(()),
                },
                Command::SetOption {
                    request: Some(request),
                    ..
                } => Event::Complete {
                    request,
                    result: Err(Errno::EOPNOTSUPP),
                },
                // Capabilities::wisp excludes UDP, listeners, reverse DNS and
                // provider commands. Fail closed on a driver contract violation.
                _ => break,
            },
            Next::Reply(reply) => streams.finish(&bridge, &ready, reply),
            Next::Wake(id, writable) => {
                ready.queued.borrow_mut().remove(&(id, writable));
                let Some(&socket) = streams.by_id.get(&id) else {
                    continue;
                };
                if writable {
                    Event::Writable { socket }
                } else if let Some(event) = read(&bridge, &ready, id, socket) {
                    event
                } else {
                    continue;
                }
            }
        };
        if !channel.post(event).await {
            break;
        }
    }
    channel.as_ref().close();
    bridge.close();
}

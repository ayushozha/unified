//! The host network of a sandbox in Node.js: a kernel backend whose connections are
//! `node:net` sockets and whose resolver is `node:dns`.
//!
//! A guest's system calls run on the pool's workers, and a JavaScript object stays on the
//! thread that made it. So the backend a sandbox is given ([`NodeHost`]) only queues what
//! the sandbox's programs ask for, and one task on the main thread, where the client's
//! `NodeNetworkBridge` lives, does it ([`serve`]).
//!
//! A connection is an in-memory stream between the guest and that task, which copies
//! between its end of the stream and the `net.Socket`. Each connection waits for its own
//! guest and its own socket only, so a guest that leaves one connection unread holds up
//! no other.
//!
//! A published port is a `net.Server` or a `node:dgram` socket of the bridge. The kernel
//! asks for one and needs to know at once whether the host has the address, and Node
//! tells that later, on the main thread. So the addresses a sandbox publishes from the
//! start are bound before the sandbox is made ([`NodeNetwork::bind`]), and for one a
//! guest's `listen` or `bind` publishes, the guest's thread waits for the main thread
//! ([`NodeHost::bound`]).
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, VecDeque},
    future::{Future, poll_fn},
    io,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV6},
    pin::pin,
    rc::Rc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU32, AtomicUsize, Ordering},
    },
    task::{Poll, Waker},
};

use futures::{
    FutureExt, StreamExt,
    channel::oneshot,
    future::{BoxFuture, Either, Shared, select, try_join},
    stream::FuturesUnordered,
};
use js_sys::{Array, Promise, Reflect, Uint8Array};
use tokio::sync::mpsc;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;
use wlk_abi::Errno;
use wlk_vnet::{
    Answer, Backend, BackendDatagram, BackendStream, Domain, Found, InboundSink, Lookup,
    LookupDone, LookupError, MemoryStream, PendingStream, PollTable, Pollable, Publication,
    PublishedDatagram, Room, Shutdown, StreamState, WaitQueue,
};
use wlk_wait::{PollMask, WaitEntry};

use crate::worker_utils::GlobalScope;

/// For how many seconds an answer holds, and a name without one stays unknown.
/// `node:dns` tells neither, so these are what the kernel's own host resolver gives.
const FOUND_TTL: u32 = 30;
const NOT_FOUND_TTL: u32 = 5;
/// The lookups of one sandbox that wait for an answer at most. More fail at once.
const MAX_LOOKUPS: usize = 256;
/// The most taken from a guest or from a socket in one piece.
const PIECE: usize = 64 * 1024;
/// Pieces a connection copies in a row without a wait, before it lets the thread's other
/// work run.
const EAGER_TURNS: u32 = 64;
/// The connections a published listener holds for a guest whose own listener has no
/// room for them, whatever queue the guest asked for: Node takes a connection off the
/// host's queue as it arrives, so the queue is the bridge's. One more is reset.
const SOMAXCONN: u32 = 4096;
/// A published UDP socket holds datagrams each way until they count for this much. More
/// are dropped, as a socket whose buffer is full drops them.
const DATAGRAM_BYTES: usize = 1024 * 1024;
/// What a datagram that waits counts for beyond its bytes, so that empty ones count too.
const DATAGRAM_OVERHEAD: usize = 768;

thread_local! {
    /// Whether a bridge lives on this thread, which is then the one that binds.
    static BRIDGE_THREAD: Cell<bool> = const { Cell::new(false) };
    /// What was prepared for the sandbox that is being made on this thread.
    static CREATING: RefCell<Option<Arc<Prepared>>> = const { RefCell::new(None) };
}

#[wasm_bindgen]
extern "C" {
    /// The `NodeNetworkBridge` of `src/node-network.ts`, which holds a client's sockets on
    /// the main thread.
    pub type NodeNetworkBridge;
    #[wasm_bindgen(method, js_name = setWakeCallback)]
    fn set_wake_callback(this: &NodeNetworkBridge, callback: Option<&js_sys::Function>);
    #[wasm_bindgen(method)]
    fn resolve(this: &NodeNetworkBridge, host: &str) -> Promise;
    #[wasm_bindgen(method)]
    fn reverse(this: &NodeNetworkBridge, address: &str) -> Promise;
    #[wasm_bindgen(method, catch, js_name = openTcp)]
    fn open_tcp(this: &NodeNetworkBridge, peer: &str) -> Result<u32, JsValue>;
    #[wasm_bindgen(method, js_name = socketConnected)]
    fn socket_connected(this: &NodeNetworkBridge, socket: u32) -> Option<bool>;
    #[wasm_bindgen(method, js_name = socketError)]
    fn socket_error(this: &NodeNetworkBridge, socket: u32) -> Option<String>;
    #[wasm_bindgen(method, js_name = socketRead)]
    fn socket_read(this: &NodeNetworkBridge, socket: u32, maximum: u32) -> JsValue;
    #[wasm_bindgen(method, catch, js_name = socketWrite)]
    fn socket_write(this: &NodeNetworkBridge, socket: u32, bytes: &[u8]) -> Result<u32, JsValue>;
    #[wasm_bindgen(method, js_name = socketFlush)]
    fn socket_flush(this: &NodeNetworkBridge, socket: u32) -> bool;
    #[wasm_bindgen(method, js_name = socketEnd)]
    fn socket_end(this: &NodeNetworkBridge, socket: u32);
    #[wasm_bindgen(method, js_name = socketFinish)]
    fn socket_finish(this: &NodeNetworkBridge, socket: u32);
    #[wasm_bindgen(method, js_name = socketClose)]
    fn socket_close(this: &NodeNetworkBridge, socket: u32);
    #[wasm_bindgen(method, js_name = socketReset)]
    fn socket_reset(this: &NodeNetworkBridge, socket: u32);
    /// An object whose `id` is the listener's number.
    #[wasm_bindgen(method, catch, js_name = listenTcp)]
    fn listen_tcp(
        this: &NodeNetworkBridge,
        address: &str,
        backlog: u32,
        group: u32,
    ) -> Result<JsValue, JsValue>;
    /// `undefined` while the host binds, then the address, or `null` for a failure.
    #[wasm_bindgen(method, js_name = listenerBound)]
    fn listener_bound(this: &NodeNetworkBridge, listener: u32) -> JsValue;
    #[wasm_bindgen(method, js_name = listenerError)]
    fn listener_error(this: &NodeNetworkBridge, listener: u32) -> Option<String>;
    #[wasm_bindgen(method, js_name = listenerReadable)]
    fn listener_readable(this: &NodeNetworkBridge, listener: u32) -> bool;
    /// An object with the socket's `id`, and its `local` and `peer` addresses.
    #[wasm_bindgen(method, catch, js_name = listenerAccept)]
    fn listener_accept(this: &NodeNetworkBridge, listener: u32) -> Result<JsValue, JsValue>;
    #[wasm_bindgen(method, js_name = listenerClose)]
    fn listener_close(this: &NodeNetworkBridge, listener: u32);
    #[wasm_bindgen(method, catch, js_name = bindUdp)]
    fn bind_udp(this: &NodeNetworkBridge, address: &str, group: u32) -> Result<u32, JsValue>;
    #[wasm_bindgen(method, js_name = datagramBound)]
    fn datagram_bound(this: &NodeNetworkBridge, socket: u32) -> JsValue;
    #[wasm_bindgen(method, js_name = datagramError)]
    fn datagram_error(this: &NodeNetworkBridge, socket: u32) -> Option<String>;
    /// The bytes of a datagram and its sender, or `undefined`.
    #[wasm_bindgen(method, js_name = datagramReceive)]
    fn datagram_receive(this: &NodeNetworkBridge, socket: u32) -> JsValue;
    /// Fails for a datagram `node:dgram` does not take.
    #[wasm_bindgen(method, catch, js_name = datagramSend)]
    fn datagram_send(
        this: &NodeNetworkBridge,
        socket: u32,
        bytes: &[u8],
        to: &str,
    ) -> Result<(), JsValue>;
    #[wasm_bindgen(method, js_name = datagramClose)]
    fn datagram_close(this: &NodeNetworkBridge, socket: u32);
    #[wasm_bindgen(method, js_name = closeGroup)]
    fn close_group(this: &NodeNetworkBridge, group: u32);
}

/// What a published port carries.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Transport {
    Tcp,
    Udp,
}

/// A listener or a UDP socket of the bridge that the host has bound.
#[derive(Clone, Copy)]
struct Bound {
    number: u32,
    /// The host address it has.
    local: SocketAddr,
}

/// What a sandbox's host network is given when the sandbox is made: the number its
/// listeners and UDP sockets have at the bridge, and the ones bound for it already.
#[derive(Default)]
pub(crate) struct Prepared {
    /// 0 when nothing was prepared: what the sandbox binds then closes with its
    /// publication, and at the latest with the client.
    group: u32,
    bound: Mutex<Vec<(Transport, SocketAddr, Bound)>>,
}

/// Runs `create`, the creation of a sandbox, so that the host network it opens on this
/// thread is given `prepared`.
pub(crate) async fn creating<F: Future>(prepared: Arc<Prepared>, create: F) -> F::Output {
    let mut create = pin!(create);
    poll_fn(|cx| {
        // Another sandbox may be made on this thread meanwhile, between two polls.
        let before = CREATING.with(|creating| creating.replace(Some(prepared.clone())));
        let polled = create.as_mut().poll(cx);
        CREATING.with(|creating| creating.replace(before));
        polled
    })
    .await
}

/// Completes when a sandbox closes.
type Closed = Shared<BoxFuture<'static, ()>>;

/// Opens the host network of each sandbox of one client.
#[derive(Clone)]
pub(crate) struct NodeNetwork {
    jobs: mpsc::UnboundedSender<Job>,
    /// The number the last sandbox was given at the bridge.
    groups: Arc<AtomicU32>,
}

impl NodeNetwork {
    /// Serves a client's sandboxes from `bridge`, on this thread, which is the bridge's.
    /// The task ends when [`Serving::end`] is called or the [`Serving`] is dropped.
    pub(crate) fn start(bridge: NodeNetworkBridge) -> (Self, Serving) {
        let (jobs, queued) = mpsc::unbounded_channel();
        BRIDGE_THREAD.set(true);
        let serving = Serving::start(move |stopped| async move {
            let sockets = Rc::new(Sockets {
                node: bridge,
                waiting: RefCell::default(),
            });
            let wake = {
                let sockets = sockets.clone();
                Closure::<dyn FnMut(u32)>::new(move |socket| sockets.wake(socket))
            };
            sockets
                .node
                .set_wake_callback(Some(wake.as_ref().unchecked_ref()));
            {
                let serving = pin!(serve(queued, |job: Job| job.run(sockets.clone())));
                // Stopped, or the client was dropped without a stop.
                let _ = select(serving, stopped).await;
            }
            // The bridge keeps no function of a client that is gone.
            sockets.node.set_wake_callback(None);
            drop(wake);
        });
        let groups = Arc::default();
        (Self { jobs, groups }, serving)
    }

    /// The host network of one sandbox, which ends what it runs when `closed` completes.
    /// It is given what [`creating`] holds for the sandbox that is made on this thread.
    pub(crate) fn open(&self, closed: BoxFuture<'static, ()>) -> Arc<dyn Backend> {
        let prepared = CREATING.with(|creating| creating.borrow().clone());
        Arc::new(NodeHost {
            jobs: self.jobs.clone(),
            closed: closed.shared(),
            lookups: Arc::default(),
            prepared: prepared.unwrap_or_default(),
        })
    }

    /// A number at the bridge for a sandbox that is about to be made.
    pub(crate) fn prepare(&self) -> Arc<Prepared> {
        Arc::new(Prepared {
            group: self.groups.fetch_add(1, Ordering::Relaxed) + 1,
            bound: Mutex::default(),
        })
    }

    /// Binds `host` for the sandbox of `prepared`, which publishes it once it is made.
    /// Call this on the bridge's thread. A host address that is taken fails here.
    pub(crate) async fn bind(
        &self,
        prepared: &Prepared,
        transport: Transport,
        host: SocketAddr,
    ) -> io::Result<()> {
        let (reply, answer) = oneshot::channel();
        let job = Job::Bind {
            transport,
            host,
            group: prepared.group,
            reply,
            closed: None,
        };
        self.jobs.send(job).map_err(|_| gone())?;
        let bound = answer.await.map_err(|_| gone())??;
        let mut held = prepared.bound.lock().unwrap();
        held.push((transport, host, bound));
        Ok(())
    }

    /// Closes the listeners and the UDP sockets of the sandbox of `prepared`. The host
    /// has their addresses free again when this returns.
    pub(crate) async fn release(&self, prepared: &Prepared) {
        let (done, released) = oneshot::channel();
        let group = prepared.group;
        // Without the task, the client closed, and the bridge with all it held.
        if self.jobs.send(Job::Release { group, done }).is_ok() {
            let _ = released.await;
        }
    }
}

/// The client closed, or the sandbox did.
fn gone() -> io::Error {
    io::ErrorKind::ConnectionAborted.into()
}

/// A task that serves a client's sandboxes, for the thread it runs on.
pub(crate) struct Serving {
    stop: RefCell<Option<oneshot::Sender<()>>>,
    ended: RefCell<Option<oneshot::Receiver<()>>>,
}

impl Serving {
    /// Runs the task that `task` makes, on this thread. What `task` is given completes
    /// when [`Serving::end`] is called or the [`Serving`] is dropped: the task ends then.
    pub(crate) fn start<F>(task: impl FnOnce(oneshot::Receiver<()>) -> F) -> Self
    where
        F: Future<Output = ()> + 'static,
    {
        let (stop, stopped) = oneshot::channel();
        let (done, ended) = oneshot::channel();
        let task = task(stopped);
        wasm_bindgen_futures::spawn_local(async move {
            task.await;
            let _ = done.send(());
        });
        Self {
            stop: RefCell::new(Some(stop)),
            ended: RefCell::new(Some(ended)),
        }
    }

    /// Ends the task and what it still runs, and returns once it has let go of the
    /// bridge.
    pub(crate) async fn end(&self) {
        drop(self.stop.borrow_mut().take());
        let ended = self.ended.borrow_mut().take();
        if let Some(ended) = ended {
            let _ = ended.await;
        }
    }
}

/// One sandbox's host network: it queues what the sandbox's programs ask for.
struct NodeHost {
    jobs: mpsc::UnboundedSender<Job>,
    closed: Closed,
    /// The lookups that wait for an answer.
    lookups: Arc<AtomicUsize>,
    prepared: Arc<Prepared>,
}

impl NodeHost {
    /// The listener or the UDP socket this sandbox publishes at `host`: the one bound
    /// before the sandbox was made, or one the bridge's thread binds now. This thread,
    /// a guest's in `listen` or `bind`, waits until the host has the address or has not.
    fn bound(&self, transport: Transport, host: SocketAddr) -> io::Result<Bound> {
        let prepared = {
            let mut held = self.prepared.bound.lock().unwrap();
            let at = held
                .iter()
                .position(|(carries, at, _)| (*carries, *at) == (transport, host));
            at.map(|at| held.swap_remove(at).2)
        };
        if let Some(bound) = prepared {
            return Ok(bound);
        }
        // The bridge's thread is the one that would answer.
        if BRIDGE_THREAD.get() {
            return Err(io::ErrorKind::Unsupported.into());
        }
        let (reply, answer) = oneshot::channel();
        let job = Job::Bind {
            transport,
            host,
            group: self.prepared.group,
            reply,
            closed: Some(self.closed.clone()),
        };
        self.jobs.send(job).map_err(|_| gone())?;
        futures::executor::block_on(answer).unwrap_or_else(|_| Err(gone()))
    }
}

impl Backend for NodeHost {
    fn connect(&self, peer: SocketAddr, wq: WaitQueue) -> Result<Arc<dyn BackendStream>, Errno> {
        // The guest's socket sets its options while it waits for the connection.
        let stream = PendingStream::keeping_options(peer, wq.clone());
        let job = Job::Connect {
            peer,
            queue: wq,
            stream: Connecting(stream.clone()),
            closed: self.closed.clone(),
        };
        // Nothing takes the job once the client is closed.
        self.jobs.send(job).map_err(|_| Errno::ENETUNREACH)?;
        Ok(stream)
    }

    fn datagram(&self, _: Domain, _: WaitQueue) -> Result<Arc<dyn BackendDatagram>, Errno> {
        Err(Errno::ENETUNREACH)
    }

    fn publish_datagram(&self, host: SocketAddr) -> io::Result<PublishedDatagram> {
        let bound = self.bound(Transport::Udp, host)?;
        let endpoint = Arc::new(Datagram(Arc::new(Carried {
            address: bound.local,
            state: Mutex::default(),
        })));
        let job = Job::Datagrams {
            socket: bound.number,
            carried: endpoint.0.clone(),
            closed: self.closed.clone(),
        };
        self.jobs.send(job).map_err(|_| gone())?;
        Ok((endpoint, Box::new(Published::at(bound.local))))
    }

    /// The guest's `backlog` is its own listener's. What that has no room for waits at
    /// the bridge ([`SOMAXCONN`]).
    fn publish(
        &self,
        host: SocketAddr,
        _backlog: u32,
        sink: Arc<dyn InboundSink>,
    ) -> io::Result<Box<dyn Publication>> {
        let bound = self.bound(Transport::Tcp, host)?;
        let (stop, stopped) = oneshot::channel();
        let job = Job::Accept {
            listener: bound.number,
            sink,
            stopped,
            closed: self.closed.clone(),
        };
        self.jobs.send(job).map_err(|_| gone())?;
        Ok(Box::new(Published {
            host: bound.local,
            _stop: Some(stop),
        }))
    }

    fn lookup(&self, lookup: Lookup, done: LookupDone) {
        let waiting = self.lookups.fetch_add(1, Ordering::AcqRel);
        let asked = Asked {
            done: Some(done),
            waiting: self.lookups.clone(),
        };
        // `node:dns` asks the host's resolver, which takes a name or an address and
        // sends no message of the guest's.
        if waiting >= MAX_LOOKUPS || matches!(lookup, Lookup::Forward(_)) {
            return;
        }
        // A job that nothing takes is dropped here, and its lookup fails with it.
        let _ = self.jobs.send(Job::Lookup {
            lookup,
            asked,
            closed: self.closed.clone(),
        });
    }
}

/// A published port. A listener stops when this is dropped, and a UDP socket when its
/// endpoint is.
struct Published {
    host: SocketAddr,
    _stop: Option<oneshot::Sender<()>>,
}

impl Published {
    fn at(host: SocketAddr) -> Self {
        Self { host, _stop: None }
    }
}

impl Publication for Published {
    fn host_addr(&self) -> SocketAddr {
        self.host
    }
}

/// A lookup to answer. One that is dropped without an answer has failed.
struct Asked {
    done: Option<LookupDone>,
    waiting: Arc<AtomicUsize>,
}

impl Asked {
    fn answer(mut self, answer: Result<Found, LookupError>) {
        if let Some(done) = self.done.take() {
            done(answer);
        }
    }
}

impl Drop for Asked {
    fn drop(&mut self) {
        self.waiting.fetch_sub(1, Ordering::AcqRel);
        if let Some(done) = self.done.take() {
            done(Err(LookupError::Failed));
        }
    }
}

/// A connection to make. One that is dropped before it was made was aborted: the client
/// or the sandbox closed first.
struct Connecting(Arc<PendingStream>);

impl Drop for Connecting {
    fn drop(&mut self) {
        // Only the first completion counts.
        self.0.complete(Err(Errno::ECONNABORTED));
    }
}

/// What a sandbox's backend asks the main thread to do.
enum Job {
    Connect {
        peer: SocketAddr,
        /// The guest socket's queue.
        queue: WaitQueue,
        stream: Connecting,
        closed: Closed,
    },
    Lookup {
        lookup: Lookup,
        asked: Asked,
        closed: Closed,
    },
    /// Bind a listener or a UDP socket on the host, and tell how it went.
    Bind {
        transport: Transport,
        host: SocketAddr,
        group: u32,
        reply: oneshot::Sender<io::Result<Bound>>,
        /// `None` before the sandbox is made.
        closed: Option<Closed>,
    },
    /// Give a guest the connections a listener takes, until the publication is dropped.
    Accept {
        listener: u32,
        sink: Arc<dyn InboundSink>,
        stopped: oneshot::Receiver<()>,
        closed: Closed,
    },
    /// Carry datagrams between a UDP socket and a guest, until the guest's endpoint is
    /// dropped.
    Datagrams {
        socket: u32,
        carried: Arc<Carried>,
        closed: Closed,
    },
    /// Close what the bridge holds for one sandbox.
    Release {
        group: u32,
        done: oneshot::Sender<()>,
    },
}

impl Job {
    /// Runs until the job is done or its sandbox closes.
    async fn run(self, sockets: Rc<Sockets>) {
        match self {
            Self::Connect {
                peer,
                queue,
                stream,
                closed,
            } => {
                let connection = pin!(sockets.connection(peer, queue, &stream.0));
                let _ = select(connection, closed).await;
            }
            Self::Lookup {
                lookup,
                asked,
                closed,
            } => {
                let found = pin!(sockets.look_up(lookup));
                if let Either::Left((answer, _)) = select(found, closed).await {
                    asked.answer(answer);
                }
            }
            Self::Bind {
                transport,
                host,
                group,
                reply,
                closed,
            } => {
                let binding = pin!(sockets.bind(transport, host, group));
                let bound = match closed {
                    Some(closed) => match select(binding, closed).await {
                        Either::Left((bound, _)) => bound,
                        Either::Right(_) => return,
                    },
                    None => binding.await,
                };
                // Nobody waits for it any more.
                if let Err(Ok(bound)) = reply.send(bound) {
                    drop(sockets.held(transport, bound.number));
                }
            }
            Self::Accept {
                listener,
                sink,
                stopped,
                closed,
            } => {
                let accepting = pin!(sockets.accept(listener, &*sink, stopped));
                let _ = select(accepting, closed).await;
            }
            Self::Datagrams {
                socket,
                carried,
                closed,
            } => {
                let carrying = pin!(sockets.datagrams(socket, &carried));
                let _ = select(carrying, closed).await;
            }
            Self::Release { group, done } => {
                sockets.node.close_group(group);
                let _ = done.send(());
            }
        }
    }
}

/// Runs each thing that is queued until it is done, with `run`, until nothing can queue
/// more: the client and its sandboxes are gone.
pub(crate) async fn serve<J, F>(mut queued: mpsc::UnboundedReceiver<J>, run: impl Fn(J) -> F)
where
    F: Future<Output = ()>,
{
    let mut running = FuturesUnordered::new();
    loop {
        let next = poll_fn(|cx| {
            while let Poll::Ready(Some(())) = running.poll_next_unpin(cx) {}
            queued.poll_recv(cx)
        });
        let Some(job) = next.await else { return };
        running.push(run(job));
    }
}

/// A client's bridge and the tasks that wait for its sockets.
struct Sockets {
    node: NodeNetworkBridge,
    /// Who waits for something to happen to a socket, under the socket's number.
    waiting: RefCell<HashMap<u32, Vec<Waker>>>,
}

impl Sockets {
    /// Something happened to `socket`: the bridge calls this.
    fn wake(&self, socket: u32) {
        let waiting = self.waiting.borrow_mut().remove(&socket);
        for waker in waiting.into_iter().flatten() {
            waker.wake();
        }
    }

    /// Wakes `waker` when something happens to the socket or the listener `number`. The
    /// bridge calls on this thread, so nothing happens between a look and this.
    fn wait(&self, number: u32, waker: &Waker) {
        let mut waiting = self.waiting.borrow_mut();
        let waiting = waiting.entry(number).or_default();
        if !waiting.iter().any(|known| known.will_wake(waker)) {
            waiting.push(waker.clone());
        }
    }

    fn socket(&self, number: u32) -> Socket<'_> {
        Socket {
            sockets: self,
            number,
            finished: Cell::new(false),
            eager: Cell::new(0),
        }
    }

    /// The listener or the UDP socket `number`, which closes when this is dropped.
    fn held(&self, transport: Transport, number: u32) -> Held<'_> {
        Held {
            sockets: self,
            transport,
            number,
        }
    }

    /// Binds `host` and returns once the host has it, or has not.
    async fn bind(&self, transport: Transport, host: SocketAddr, group: u32) -> io::Result<Bound> {
        let address = host.to_string();
        // Node refused to start it.
        let refused = |_| bind_error("EINVAL");
        let number = match transport {
            Transport::Tcp => {
                let listener = self.node.listen_tcp(&address, SOMAXCONN, group);
                let listener = listener.map_err(refused)?;
                let number = Reflect::get(&listener, &JsValue::from_str("id")).ok();
                let number = number.and_then(|number| number.as_f64());
                number.ok_or_else(|| bind_error("EINVAL"))? as u32
            }
            Transport::Udp => self.node.bind_udp(&address, group).map_err(refused)?,
        };
        let held = self.held(transport, number);
        let bound = poll_fn(|cx| {
            let bound = match transport {
                Transport::Tcp => self.node.listener_bound(number),
                Transport::Udp => self.node.datagram_bound(number),
            };
            if bound.is_undefined() {
                self.wait(number, cx.waker());
                return Poll::Pending;
            }
            Poll::Ready(bound.as_string().and_then(|local| local.parse().ok()))
        })
        .await;
        let Some(local) = bound else {
            let code = match transport {
                Transport::Tcp => self.node.listener_error(number),
                Transport::Udp => self.node.datagram_error(number),
            };
            return Err(bind_error(code.as_deref().unwrap_or("EIO")));
        };
        // Whoever is told of it closes it from here on.
        std::mem::forget(held);
        Ok(Bound { number, local })
    }

    /// Gives `sink` the connections `listener` takes, until `stopped` completes: the
    /// publication was dropped. The connections it gave outlive the listener.
    async fn accept(
        &self,
        listener: u32,
        sink: &dyn InboundSink,
        mut stopped: oneshot::Receiver<()>,
    ) {
        let mut carried = FuturesUnordered::new();
        let listening = self.held(Transport::Tcp, listener);
        loop {
            let mut registrations = Vec::new();
            let room = poll_fn(|cx| {
                while let Poll::Ready(Some(())) = carried.poll_next_unpin(cx) {}
                // The sandbox closed, and the bridge's listener with it.
                let open = self.node.listener_bound(listener).is_string();
                if !open || stopped.poll_unpin(cx).is_ready() {
                    return Poll::Ready(None);
                }
                if !self.node.listener_readable(listener) {
                    self.wait(listener, cx.waker());
                    return Poll::Pending;
                }
                // A connection waits. The guest takes it once its listener has room.
                registrations.clear();
                let mut register = |queue: &WaitQueue, _: PollMask| {
                    registrations.push(queue.add(Arc::new(TaskWake(cx.waker().clone()))));
                };
                let interest = PollMask::IN | PollMask::OUT | PollMask::ERR | PollMask::HUP;
                match sink.poll_room(Some(&mut PollTable::new(interest, &mut register))) {
                    Room::Full => Poll::Pending,
                    room => Poll::Ready(Some(room)),
                }
            })
            .await;
            drop(registrations);
            let Some(room) = room else { break };
            let Some((socket, local, peer)) = self.accepted(listener) else {
                continue;
            };
            let socket = self.socket(socket);
            // No program of the sandbox listens on the port.
            if room == Room::Gone {
                socket.reset();
                continue;
            }
            let [theirs, ours] = [WaitQueue::new(), WaitQueue::new()];
            let [stream, stream_end] =
                MemoryStream::pair([local, peer], [theirs.clone(), ours.clone()]);
            // The listener went, or filled, since the look.
            if !sink.incoming(stream, theirs) {
                socket.reset();
                continue;
            }
            let guest = Guest {
                stream: stream_end,
                queue: ours,
            };
            carried.push(self.carry(socket, guest));
        }
        drop(listening);
        while carried.next().await.is_some() {}
    }

    /// The next connection `listener` took: its socket, the host address it came to and
    /// the one it came from.
    fn accepted(&self, listener: u32) -> Option<(u32, SocketAddr, SocketAddr)> {
        let accepted = self.node.listener_accept(listener).ok()?;
        let field = |name: &str| Reflect::get(&accepted, &JsValue::from_str(name)).ok();
        let number = field("id")?.as_f64()? as u32;
        let address = |name: &str| field(name)?.as_string()?.parse().ok();
        let (Some(local), Some(peer)) = (address("local"), address("peer")) else {
            self.node.socket_close(number);
            return None;
        };
        Some((number, local, peer))
    }

    /// Carries datagrams between the UDP socket `socket` and a guest, until the guest's
    /// endpoint is dropped.
    async fn datagrams(&self, socket: u32, carried: &Carried) {
        let _bound = self.held(Transport::Udp, socket);
        poll_fn(|cx| {
            // Asked for before the look, so what the guest sends next wakes this.
            let (sending, dropped) = carried.outgoing(cx.waker());
            for (data, to) in sending {
                // One the host does not take is lost, as any datagram may be.
                let _ = self.node.datagram_send(socket, &data, &to.to_string());
            }
            // The guest's endpoint is gone, or the sandbox closed and the bridge's
            // socket with it.
            if dropped || !self.node.datagram_bound(socket).is_string() {
                return Poll::Ready(());
            }
            loop {
                let received = self.node.datagram_receive(socket);
                if received.is_undefined() {
                    break;
                }
                let received = Array::from(&received);
                let from = received.get(1).as_string();
                let from = from.and_then(|from| from.parse().ok());
                if let (Ok(data), Some(from)) = (received.get(0).dyn_into::<Uint8Array>(), from) {
                    carried.incoming(data.to_vec(), from);
                }
            }
            self.wait(socket, cx.waker());
            Poll::Pending
        })
        .await;
    }

    /// Carries a connection until both ends are done with it.
    async fn carry(&self, socket: Socket<'_>, guest: Guest) {
        match try_join(socket.upload(&guest), socket.download(&guest)).await {
            // The socket closes once it has sent what the guest wrote.
            Ok(_) => socket.finish(),
            Err(Broken::Socket) => guest.stream.reset(),
            Err(Broken::Guest) => {}
        }
    }

    /// Connects to `peer` and carries the connection until both ends are done with it.
    async fn connection(&self, peer: SocketAddr, queue: WaitQueue, stream: &PendingStream) {
        let Ok(socket) = self.node.open_tcp(&peer.to_string()) else {
            return stream.complete(Err(Errno::ENETUNREACH));
        };
        let socket = self.socket(socket);
        if !socket
            .on(|| self.node.socket_connected(socket.number))
            .await
        {
            let error = self.node.socket_error(socket.number);
            return stream.complete(Err(error.map_or(Errno::ECONNREFUSED, |code| errno(&code))));
        }
        // The backend is not told the guest's own address.
        let unspecified: IpAddr = match peer {
            SocketAddr::V4(_) => Ipv4Addr::UNSPECIFIED.into(),
            SocketAddr::V6(_) => Ipv6Addr::UNSPECIFIED.into(),
        };
        let ours = WaitQueue::new();
        let [theirs, stream_end] = MemoryStream::pair(
            [SocketAddr::new(unspecified, 0), peer],
            [queue, ours.clone()],
        );
        // A guest that gave up meanwhile takes no stream: its end closes here, and the
        // copies below end as for any guest that closed.
        stream.complete(Ok(theirs));
        let guest = Guest {
            stream: stream_end,
            queue: ours,
        };
        self.carry(socket, guest).await;
    }

    async fn look_up(&self, lookup: Lookup) -> Result<Found, LookupError> {
        let answer = match lookup {
            Lookup::Name(name) => {
                let found = settled(self.node.resolve(&name)).await?;
                let addrs = Array::from(&found)
                    .iter()
                    .filter_map(|address| address.as_string()?.parse().ok())
                    .collect();
                // `node:dns` does not tell a name's canonical name.
                Answer::Addrs {
                    canonical: name,
                    addrs,
                }
            }
            Lookup::Addr(address) => {
                let found = settled(self.node.reverse(&address.to_string())).await?;
                Answer::Name(
                    found
                        .as_string()
                        .ok_or(LookupError::NotFound { ttl: NOT_FOUND_TTL })?,
                )
            }
            Lookup::Forward(_) => return Err(LookupError::Failed),
        };
        Ok(Found {
            answer,
            ttl: FOUND_TTL,
        })
    }
}

/// What `node:dns` settled a promise with. The host's resolver has no entry
/// (`ENOTFOUND`), or it could not tell.
async fn settled(promise: Promise) -> Result<JsValue, LookupError> {
    JsFuture::from(promise).await.map_err(|error| {
        let code = Reflect::get(&error, &JsValue::from_str("code")).ok();
        match code.and_then(|code| code.as_string()).as_deref() {
            Some("ENOTFOUND") => LookupError::NotFound { ttl: NOT_FOUND_TTL },
            _ => LookupError::Failed,
        }
    })
}

/// Why the host did not bind an address, from the code `node:net` or `node:dgram` gave.
fn bind_error(code: &str) -> io::Error {
    use io::ErrorKind as Kind;
    let (kind, why) = match code {
        "EADDRINUSE" => (Kind::AddrInUse, "the address is in use"),
        "EACCES" | "EPERM" => (Kind::PermissionDenied, "the host does not permit it"),
        "EADDRNOTAVAIL" => (Kind::AddrNotAvailable, "the host has no such address"),
        "EAFNOSUPPORT" => (Kind::Unsupported, "the host has no such kind of address"),
        _ => (Kind::Other, "the host could not bind it"),
    };
    io::Error::new(kind, format!("{why} ({code})"))
}

/// The error of a `node:net` socket, as the guest reads it.
fn errno(code: &str) -> Errno {
    match code {
        "ECONNREFUSED" => Errno::ECONNREFUSED,
        "ECONNRESET" => Errno::ECONNRESET,
        "ECONNABORTED" => Errno::ECONNABORTED,
        "ETIMEDOUT" => Errno::ETIMEDOUT,
        "EHOSTUNREACH" | "EHOSTDOWN" => Errno::EHOSTUNREACH,
        "ENETUNREACH" => Errno::ENETUNREACH,
        "ENETDOWN" => Errno::ENETDOWN,
        "EADDRNOTAVAIL" => Errno::EADDRNOTAVAIL,
        "EACCES" | "EPERM" => Errno::EACCES,
        "EPIPE" => Errno::EPIPE,
        _ => Errno::EIO,
    }
}

/// What a socket received.
enum Received {
    Piece(Vec<u8>),
    /// The end of what the peer sent, or of the socket: [`Socket::download`] asks which.
    End,
}

/// Which end broke a connection.
enum Broken {
    /// The socket failed: the guest reads a reset.
    Socket,
    /// The guest reset the connection: the socket closes at once.
    Guest,
}

/// One socket of the bridge, which closes when this is dropped.
struct Socket<'a> {
    sockets: &'a Sockets,
    number: u32,
    /// Whether the socket was left to close by itself ([`Socket::finish`]).
    finished: Cell<bool>,
    /// How many pieces were copied in a row without a wait.
    eager: Cell<u32>,
}

impl Socket<'_> {
    fn node(&self) -> &NodeNetworkBridge {
        &self.sockets.node
    }

    /// Repeats `attempt` after each thing that happens to the socket, until it answers.
    async fn on<T>(&self, mut attempt: impl FnMut() -> Option<T>) -> T {
        poll_fn(|cx| {
            if let Some(done) = attempt() {
                return Poll::Ready(done);
            }
            self.sockets.wait(self.number, cx.waker());
            self.eager.set(0);
            Poll::Pending
        })
        .await
    }

    /// Repeats `attempt` until it answers something other than `EAGAIN`, waiting for the
    /// guest in between.
    async fn guest<T>(
        &self,
        guest: &Guest,
        mut attempt: impl FnMut() -> Result<T, Errno>,
    ) -> Result<T, Errno> {
        // A guest and a socket that are both always ready would keep this thread, which
        // is the one JavaScript's own events run on. A task that wakes itself runs again
        // before them, so wait for a timer.
        if self.eager.get() >= EAGER_TURNS {
            self.eager.set(0);
            GlobalScope::current().delay(0).await;
        }
        self.eager.set(self.eager.get() + 1);
        let mut registration = None;
        poll_fn(|cx| {
            match attempt() {
                Err(Errno::EAGAIN) => {}
                done => return Poll::Ready(done),
            }
            // On the queue before the second look, so a wake between the two is not lost.
            let entry = Arc::new(TaskWake(cx.waker().clone()));
            drop(registration.replace(guest.queue.add(entry)));
            match attempt() {
                Err(Errno::EAGAIN) => {
                    self.eager.set(0);
                    Poll::Pending
                }
                done => Poll::Ready(done),
            }
        })
        .await
    }

    /// Sends what the guest writes, then the end of it.
    async fn upload(&self, guest: &Guest) -> Result<(), Broken> {
        let mut piece = vec![0; PIECE];
        loop {
            // Node takes every write and keeps what the socket cannot send yet, so wait
            // while it keeps some.
            self.on(|| self.node().socket_flush(self.number).then_some(()))
                .await;
            let read = self.guest(guest, || guest.stream.read(&mut piece, false));
            match read.await {
                Ok(0) => {
                    self.node().socket_end(self.number);
                    return Ok(());
                }
                Ok(count) => self
                    .node()
                    .socket_write(self.number, &piece[..count])
                    .map_err(|_| Broken::Socket)?,
                // The guest reset the connection.
                Err(_) => return Err(Broken::Guest),
            };
        }
    }

    /// Gives the guest what the socket receives, then the end of it.
    async fn download(&self, guest: &Guest) -> Result<(), Broken> {
        loop {
            let received = {
                let received = pin!(self.on(|| self.received()));
                let gone = pin!(self.guest(guest, || guest.gone()));
                match select(received, gone).await {
                    Either::Left((received, _)) => received,
                    // The guest closed its socket and reads nothing more.
                    Either::Right(_) => return Ok(()),
                }
            };
            let Received::Piece(piece) = received else {
                if self.node().socket_error(self.number).is_some() {
                    return Err(Broken::Socket);
                }
                let _ = guest.stream.shutdown(Shutdown::Write);
                return Ok(());
            };
            let mut rest = &piece[..];
            while !rest.is_empty() {
                match self.guest(guest, || guest.stream.write(rest)).await {
                    Ok(written) => rest = &rest[written..],
                    // The guest closed its socket.
                    Err(_) => return Ok(()),
                }
            }
        }
    }

    /// What the socket received, or `None` for nothing yet.
    fn received(&self) -> Option<Received> {
        let piece = self.node().socket_read(self.number, PIECE as u32);
        if piece.is_undefined() {
            return None;
        }
        Some(match piece.dyn_into::<Uint8Array>() {
            Ok(piece) => Received::Piece(piece.to_vec()),
            Err(_) => Received::End,
        })
    }

    /// Leaves the socket to send what was written and close.
    fn finish(&self) {
        self.finished.set(true);
        self.node().socket_finish(self.number);
    }

    /// Closes the socket with a reset.
    fn reset(&self) {
        self.finished.set(true);
        self.node().socket_reset(self.number);
    }
}

impl Drop for Socket<'_> {
    fn drop(&mut self) {
        self.sockets.waiting.borrow_mut().remove(&self.number);
        if !self.finished.get() {
            self.node().socket_close(self.number);
        }
    }
}

/// A listener or a UDP socket of the bridge, which closes when this is dropped.
struct Held<'a> {
    sockets: &'a Sockets,
    transport: Transport,
    number: u32,
}

impl Drop for Held<'_> {
    fn drop(&mut self) {
        self.sockets.waiting.borrow_mut().remove(&self.number);
        match self.transport {
            Transport::Tcp => self.sockets.node.listener_close(self.number),
            Transport::Udp => self.sockets.node.datagram_close(self.number),
        }
    }
}

/// A published UDP port, as a guest's socket holds it.
struct Datagram(Arc<Carried>);

/// What a published UDP port holds between a guest and the bridge's thread: the
/// datagrams that arrived wait for the guest, and the ones the guest sent wait for the
/// thread.
struct Carried {
    /// The host address of the socket.
    address: SocketAddr,
    state: Mutex<Datagrams>,
}

#[derive(Default)]
struct Datagrams {
    received: VecDeque<(Vec<u8>, SocketAddr)>,
    received_bytes: usize,
    sending: VecDeque<(Vec<u8>, SocketAddr)>,
    sending_bytes: usize,
    /// The guest found no room to send: its queue is woken when there is some.
    refused: bool,
    /// The only sender the guest's socket hears, once it is connected.
    peer: Option<SocketAddr>,
    /// The guest socket's queue. Without a socket, what arrives is dropped.
    queue: Option<WaitQueue>,
    /// Wakes the task that carries the datagrams.
    carrier: Option<Waker>,
    /// The guest's endpoint is gone.
    dropped: bool,
}

/// `address` with an IPv4 address written as one, and not as the IPv6 address that
/// stands for it.
fn canonical(address: SocketAddr) -> SocketAddr {
    SocketAddr::new(address.ip().to_canonical(), address.port())
}

impl Carried {
    /// `to` as the host's socket addresses it: one bound to an IPv6 address reaches an
    /// IPv4 address through the IPv6 address that stands for it. `None` for an IPv6
    /// address and an IPv4 socket.
    fn host_address(&self, to: SocketAddr) -> Option<SocketAddr> {
        match (self.address, canonical(to)) {
            (SocketAddr::V6(_), SocketAddr::V4(to)) => {
                Some(SocketAddrV6::new(to.ip().to_ipv6_mapped(), to.port(), 0, 0).into())
            }
            (SocketAddr::V4(_), SocketAddr::V6(_)) => None,
            (_, to) => Some(to),
        }
    }

    /// A datagram arrived.
    fn incoming(&self, data: Vec<u8>, from: SocketAddr) {
        let mut state = self.state.lock().unwrap();
        let heard = state.queue.is_some() && state.peer.is_none_or(|peer| peer == canonical(from));
        if !heard || state.received_bytes >= DATAGRAM_BYTES {
            return;
        }
        state.received_bytes += data.len() + DATAGRAM_OVERHEAD;
        state.received.push_back((data, from));
        let queue = state.queue.clone();
        drop(state);
        if let Some(queue) = queue {
            queue.wake(PollMask::IN | PollMask::RDNORM);
        }
    }

    /// What the guest sent since the last call, and whether its endpoint is gone.
    /// `carrier` is woken when either changes.
    fn outgoing(&self, carrier: &Waker) -> (VecDeque<(Vec<u8>, SocketAddr)>, bool) {
        let mut state = self.state.lock().unwrap();
        state.carrier = Some(carrier.clone());
        state.sending_bytes = 0;
        let sending = std::mem::take(&mut state.sending);
        let refused = std::mem::take(&mut state.refused);
        let queue = state.queue.clone().filter(|_| refused);
        let dropped = state.dropped;
        drop(state);
        if let Some(queue) = queue {
            queue.wake(PollMask::OUT | PollMask::WRNORM);
        }
        (sending, dropped)
    }
}

impl Drop for Datagram {
    fn drop(&mut self) {
        let mut state = self.0.state.lock().unwrap();
        state.dropped = true;
        let carrier = state.carrier.take();
        drop(state);
        if let Some(carrier) = carrier {
            carrier.wake();
        }
    }
}

impl Pollable for Datagram {
    fn poll(&self, _: Option<&mut PollTable<'_>>) -> PollMask {
        let mut state = self.0.state.lock().unwrap();
        let mut mask = PollMask::empty();
        if state.sending_bytes < DATAGRAM_BYTES {
            mask |= PollMask::OUT | PollMask::WRNORM;
        } else {
            state.refused = true;
        }
        if !state.received.is_empty() {
            mask |= PollMask::IN | PollMask::RDNORM;
        }
        mask
    }
}

impl BackendDatagram for Datagram {
    fn send_to(&self, data: &[u8], to: SocketAddr) -> Result<usize, Errno> {
        let to = self.0.host_address(to).ok_or(Errno::EAFNOSUPPORT)?;
        // `node:dgram` sends to no port 0.
        if to.port() == 0 {
            return Err(Errno::EINVAL);
        }
        if data.len() > if to.is_ipv4() { 65507 } else { 65527 } {
            return Err(Errno::EMSGSIZE);
        }
        let mut state = self.0.state.lock().unwrap();
        // The same question `poll` asks, so that a sender it lets through is not refused.
        if state.sending_bytes >= DATAGRAM_BYTES {
            state.refused = true;
            return Err(Errno::EAGAIN);
        }
        state.sending_bytes += data.len() + DATAGRAM_OVERHEAD;
        state.sending.push_back((data.to_vec(), to));
        let carrier = state.carrier.take();
        drop(state);
        if let Some(carrier) = carrier {
            carrier.wake();
        }
        Ok(data.len())
    }

    fn connect(&self, peer: Option<SocketAddr>) -> Result<(), Errno> {
        if peer.is_some_and(|peer| self.0.host_address(peer).is_none()) {
            return Err(Errno::EAFNOSUPPORT);
        }
        self.0.state.lock().unwrap().peer = peer.map(canonical);
        Ok(())
    }

    /// `node:dgram` does not tell what became of a datagram.
    fn take_error(&self) -> Option<Errno> {
        None
    }

    fn recv_from(&self, buf: &mut [u8], peek: bool) -> Result<(usize, usize, SocketAddr), Errno> {
        let mut state = self.0.state.lock().unwrap();
        let (data, from) = state.received.front().ok_or(Errno::EAGAIN)?;
        let count = data.len().min(buf.len());
        buf[..count].copy_from_slice(&data[..count]);
        let received = (count, data.len(), *from);
        if !peek {
            state.received_bytes -= received.1 + DATAGRAM_OVERHEAD;
            state.received.pop_front();
        }
        Ok(received)
    }

    fn input_len(&self) -> usize {
        let state = self.0.state.lock().unwrap();
        state.received.front().map_or(0, |(data, _)| data.len())
    }

    /// Another socket of the guest takes the port, or none does. What the last one sent
    /// still leaves.
    fn attach(&self, queue: Option<WaitQueue>) -> Result<(), Errno> {
        let mut state = self.0.state.lock().unwrap();
        let before = std::mem::take(&mut *state);
        *state = Datagrams {
            sending: before.sending,
            sending_bytes: before.sending_bytes,
            carrier: before.carrier,
            queue,
            ..Datagrams::default()
        };
        Ok(())
    }
}

/// The task's end of its connection with a guest.
struct Guest {
    stream: Arc<MemoryStream>,
    /// Woken when the stream's readiness changes.
    queue: WaitQueue,
}

impl Guest {
    /// Whether the guest reset the connection or closed its socket, and so reads nothing
    /// more. A guest that only shut its write side still reads.
    fn gone(&self) -> Result<(), Errno> {
        if self.stream.state() == StreamState::Closed || self.stream.peer_closed() {
            Ok(())
        } else {
            Err(Errno::EAGAIN)
        }
    }
}

/// Wakes a task when the queue it is on is woken.
struct TaskWake(Waker);

impl WaitEntry for TaskWake {
    fn wake(&self, _: PollMask) -> bool {
        self.0.wake_by_ref();
        true
    }
}

//! The JavaScript functions of a sandbox's network: a policy's `resolve` and `connect`,
//! and the routes that are functions.
//!
//! A JavaScript function stays on the thread that made it, and the SDK asks a network's
//! functions from the pool's workers, through closures that are `Send`. So what those
//! closures hold ([`Calls`]) only queues a call and where its answer goes, and one task on
//! the client's thread makes it ([`Functions::start`]): it calls the sandbox's
//! `NetworkFunctions` object of `src/network-functions.ts`, which runs the function and
//! checks what it returned, and sends on what that object's promise settles with.
//!
//! A call whose answer nobody waits for anymore (the policy's timeout passed, the guest
//! closed its connection, the sandbox closed) is cancelled in JavaScript, which settles
//! its promise at once. Nothing of the call stays on this thread then.
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    future::Future,
    net::IpAddr,
    pin::pin,
    rc::Rc,
    sync::Arc,
};

use bytes::Bytes;
use futures::{
    channel::oneshot,
    future::{Either, select},
};
use js_sys::{Array, Promise, Uint8Array};
use serde::Deserialize;
use tokio::sync::mpsc;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;
use wasmer_sdk::net::{
    Body, BodyRoom, ConnectVerdict, Connection, Question, Request, ResolveVerdict, Response,
};

use crate::node_network::{Serving, serve};

#[wasm_bindgen]
extern "C" {
    /// The `NetworkFunctions` of `src/network-functions.ts`: the functions of one
    /// sandbox's network, on the thread that created the sandbox. Each call has a number,
    /// and each promise settles with a value: a function that fails is answered for.
    #[derive(Clone)]
    pub type NetworkFunctions;
    /// Settles with `true`, `false`, or the addresses that answer the question.
    #[wasm_bindgen(method)]
    fn resolve(this: &NetworkFunctions, call: u32, function: u32, name: &str) -> Promise;
    /// Settles with `true`, `false`, or `{ host, port }`.
    #[wasm_bindgen(method)]
    fn connect(
        this: &NetworkFunctions,
        call: u32,
        function: u32,
        transport: &str,
        address: &str,
        port: u16,
        name: Option<String>,
        name_source: Option<String>,
    ) -> Promise;
    /// Settles with `[status, headers, streamed]`, or with why the function failed.
    /// `streamed` says that the response has a body, which [`NetworkFunctions::read`]
    /// reads, and that the call goes on until the body's end.
    #[wasm_bindgen(method)]
    fn request(
        this: &NetworkFunctions,
        call: u32,
        function: u32,
        method: &str,
        url: &str,
        headers: &Array,
        body: &[u8],
    ) -> Promise;
    /// Settles with the next bytes of a response's body, with `null` at its end, or with
    /// why the body failed.
    #[wasm_bindgen(method)]
    fn read(this: &NetworkFunctions, call: u32) -> Promise;
    /// Nobody waits for `call` anymore: its promise settles, and its request is aborted.
    #[wasm_bindgen(method)]
    fn cancel(this: &NetworkFunctions, call: u32);
}

/// The functions of each sandbox's network that still has closures.
type Table = Rc<RefCell<HashMap<u32, NetworkFunctions>>>;

/// The client's side of its sandboxes' functions, on the client's thread.
pub(crate) struct Functions {
    queue: mpsc::UnboundedSender<Message>,
    table: Table,
    /// The number of the last network that was given functions.
    last: Cell<u32>,
}

impl Functions {
    /// Makes the calls of a client's sandboxes on this thread, which is the one their
    /// functions live on. The task ends when [`Serving::end`] is called or the
    /// [`Serving`] is dropped.
    pub(crate) fn start() -> (Self, Serving) {
        let (queue, queued) = mpsc::unbounded_channel();
        let table = Table::default();
        let serving = Serving::start({
            let table = table.clone();
            move |stopped| async move {
                {
                    let calls = Cell::new(0_u32);
                    let made = pin!(serve(queued, |message| {
                        calls.set(calls.get().wrapping_add(1));
                        make(table.clone(), calls.get(), message)
                    }));
                    // Stopped, or the client and its sandboxes are gone. The calls that
                    // still wait are dropped here, which cancels them.
                    let _ = select(made, stopped).await;
                }
                table.borrow_mut().clear();
            }
        });
        let functions = Self {
            queue,
            table,
            last: Cell::new(0),
        };
        (functions, serving)
    }

    /// Keeps `functions` for one sandbox's network, until the [`Calls`] are dropped, which
    /// the closures of that network hold, or the sandbox closes ([`Kept::release`]).
    pub(crate) fn of(&self, functions: NetworkFunctions) -> (Arc<Calls>, Kept) {
        let network = self.last.get().wrapping_add(1);
        self.last.set(network);
        // Nothing takes the functions out again once the client is closed.
        if !self.queue.is_closed() {
            self.table.borrow_mut().insert(network, functions);
        }
        let calls = Calls {
            network,
            queue: self.queue.clone(),
            room: BodyRoom::default(),
        };
        let kept = Kept {
            table: self.table.clone(),
            network,
        };
        (Arc::new(calls), kept)
    }
}

/// The functions kept for one sandbox's network, for the thread that keeps them.
pub(crate) struct Kept {
    table: Table,
    network: u32,
}

impl Kept {
    /// Lets go of the functions: the sandbox has closed, and calls them no more. A closed
    /// sandbox may hold its network's closures for as long as JavaScript holds it.
    pub(crate) fn release(&self) {
        self.table.borrow_mut().remove(&self.network);
    }
}

/// The functions of one sandbox's network, for the closures the SDK calls on whatever
/// thread. Dropped, the client's thread lets go of the functions.
pub(crate) struct Calls {
    network: u32,
    queue: mpsc::UnboundedSender<Message>,
    /// Room for the bodies of the requests held for the route functions: a guest that
    /// sends more than one body may have is answered `413`, and one that makes the host
    /// hold more than the bodies together may is answered `503`.
    room: BodyRoom,
}

impl Drop for Calls {
    fn drop(&mut self) {
        let _ = self.queue.send(Message::Gone(self.network));
    }
}

impl Calls {
    /// Queues a call and waits for its answer. `None` when it has none: its function is
    /// gone, or the client closed.
    async fn ask<V>(&self, asked: impl FnOnce(oneshot::Sender<V>) -> Asked) -> Option<V> {
        let (reply, answered) = oneshot::channel();
        let call = Message::Call {
            network: self.network,
            asked: asked(reply),
        };
        self.queue.send(call).ok()?;
        answered.await.ok()
    }

    /// The word of a policy's `resolve` function on `question`.
    pub(crate) async fn resolve(
        self: Arc<Self>,
        function: u32,
        question: Question,
    ) -> ResolveVerdict {
        let asked = |reply| Asked::Resolve {
            function,
            question,
            reply,
        };
        self.ask(asked).await.unwrap_or(ResolveVerdict::Refuse)
    }

    /// The word of a policy's `connect` function on `connection`.
    pub(crate) async fn connect(
        self: Arc<Self>,
        function: u32,
        connection: Connection,
    ) -> ConnectVerdict {
        let asked = |reply| Asked::Connect {
            function,
            connection,
            reply,
        };
        self.ask(asked).await.unwrap_or(ConnectVerdict::Refuse)
    }

    /// The answer of a route's function to `request`, whose body is read whole first.
    pub(crate) async fn request(
        self: Arc<Self>,
        function: u32,
        request: Request,
    ) -> wasmer_sdk::Result<Response> {
        // Kept until the function answered: the body is the function's until then.
        let whole = match self.room.read(request).await? {
            Ok(whole) => whole,
            Err(refused) => return Ok(refused),
        };
        let sent = Sent {
            method: whole.head.method.to_string(),
            url: whole.head.uri.to_string(),
            headers: whole
                .head
                .headers
                .iter()
                .map(|(name, value)| (name.to_string(), byte_string(value.as_bytes())))
                .collect(),
            body: whole.body,
        };
        let asked = |reply| Asked::Request {
            function,
            sent,
            reply,
        };
        match self.ask(asked).await {
            Some(answer) => answer,
            None => Err(failed("the route's function is gone")),
        }
    }
}

/// What the closures of a network tell the client's thread.
enum Message {
    Call {
        network: u32,
        asked: Asked,
    },
    /// The network's closures are gone, and nothing calls its functions again.
    Gone(u32),
}

/// A call to make, and where its answer goes. Dropped without one, a question or a
/// connection is refused, and a request is answered `500`.
enum Asked {
    Resolve {
        function: u32,
        question: Question,
        reply: oneshot::Sender<ResolveVerdict>,
    },
    Connect {
        function: u32,
        connection: Connection,
        reply: oneshot::Sender<ConnectVerdict>,
    },
    Request {
        function: u32,
        sent: Sent,
        reply: oneshot::Sender<wasmer_sdk::Result<Response>>,
    },
}

/// A guest's request, as JavaScript is given it.
struct Sent {
    method: String,
    /// `http://HOST[:PORT]/path?query`, with the name the guest connected to.
    url: String,
    /// The value of each is a byte string: a character for each of the header's bytes.
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

/// A call that JavaScript is not done with. Dropped before [`Pending::done`], the call is
/// cancelled there.
struct Pending<'a> {
    functions: &'a NetworkFunctions,
    call: u32,
    live: Cell<bool>,
}

impl Pending<'_> {
    /// What `promise` settles with. `None` when `gone` completes first: nobody waits for
    /// the call anymore, and it is cancelled.
    async fn settled(&self, promise: Promise, gone: impl Future) -> Option<JsValue> {
        let settled = pin!(JsFuture::from(promise));
        match select(settled, pin!(gone)).await {
            Either::Left((word, _)) => word.ok(),
            Either::Right((_, settled)) => {
                self.cancel();
                // Cancelled, the promise settles at once. Waiting for that lets go of the
                // closures this thread gave the promise.
                let _ = settled.await;
                None
            }
        }
    }

    fn cancel(&self) {
        if self.live.replace(false) {
            self.functions.cancel(self.call);
        }
    }

    /// JavaScript has answered the call and keeps nothing of it.
    fn done(&self) {
        self.live.set(false);
    }
}

impl Drop for Pending<'_> {
    fn drop(&mut self) {
        self.cancel();
    }
}

/// Does what `message` says, under the number `call`.
async fn make(table: Table, call: u32, message: Message) {
    let (network, asked) = match message {
        Message::Call { network, asked } => (network, asked),
        Message::Gone(network) => {
            table.borrow_mut().remove(&network);
            return;
        }
    };
    // A call that came after the client closed is dropped, which answers it.
    let Some(functions) = table.borrow().get(&network).cloned() else {
        return;
    };
    let pending = Pending {
        functions: &functions,
        call,
        live: Cell::new(true),
    };
    match asked {
        Asked::Resolve {
            function,
            question,
            mut reply,
        } => {
            let promise = functions.resolve(call, function, &question.name);
            let word = pending.settled(promise, reply.cancellation()).await;
            pending.done();
            if let Some(word) = word {
                let _ = reply.send(resolved(&word));
            }
        }
        Asked::Connect {
            function,
            connection,
            mut reply,
        } => {
            let promise = functions.connect(
                call,
                function,
                connection.transport.as_str(),
                &connection.address.to_string(),
                connection.port,
                connection.name,
                connection
                    .name_source
                    .map(|source| source.as_str().to_owned()),
            );
            let word = pending.settled(promise, reply.cancellation()).await;
            pending.done();
            if let Some(word) = word {
                let _ = reply.send(connected(word));
            }
        }
        Asked::Request {
            function,
            sent,
            reply,
        } => answer(&pending, function, sent, reply).await,
    }
}

/// Asks a route's function for its response to the request `sent`, and gives the guest
/// the response's body as the function's stream gives it.
async fn answer(
    pending: &Pending<'_>,
    function: u32,
    sent: Sent,
    mut reply: oneshot::Sender<wasmer_sdk::Result<Response>>,
) {
    let (functions, call) = (pending.functions, pending.call);
    let headers: Array = sent
        .headers
        .iter()
        .map(|(name, value)| Array::of2(&name.into(), &value.into()))
        .collect();
    let promise = functions.request(
        call,
        function,
        &sent.method,
        &sent.url,
        &headers,
        &sent.body,
    );
    // JavaScript has its own copy of the request by now.
    drop(sent);
    let Some(head) = pending.settled(promise, reply.cancellation()).await else {
        return;
    };
    let (mut response, streamed) = match answered(&head) {
        Ok(answer) => answer,
        Err(why) => {
            let _ = reply.send(Err(failed(why)));
            return;
        }
    };
    if !streamed {
        pending.done();
        let _ = reply.send(Ok(response));
        return;
    }
    // One piece waits here while the guest reads the one before it, so a guest that
    // reads slowly slows the function's body down and holds none of it.
    let (pieces, mut body) = mpsc::channel(1);
    *response.body_mut() =
        Body::from_stream(futures::stream::poll_fn(move |cx| body.poll_recv(cx)));
    if reply.send(Ok(response)).is_err() {
        return;
    }
    loop {
        // The body is dropped when the guest has all it reads of it, or is gone.
        let read = pending.settled(functions.read(call), pieces.closed());
        let Some(piece) = read.await else {
            return;
        };
        let piece = match piece.dyn_into::<Uint8Array>() {
            Ok(piece) if piece.length() == 0 => continue,
            Ok(piece) => Ok(Bytes::from(piece.to_vec())),
            Err(end) if end.is_null() => {
                pending.done();
                return;
            }
            // The guest's connection is reset, so it does not take the part of the body
            // for the whole.
            Err(why) => Err(failed(
                why.as_string()
                    .unwrap_or_else(|| "the response's body failed".to_owned()),
            )),
        };
        let last = piece.is_err();
        if pieces.send(piece).await.is_err() || last {
            return;
        }
    }
}

/// A `resolve` function's word, as its object settled it.
fn resolved(word: &JsValue) -> ResolveVerdict {
    if let Some(pass) = word.as_bool() {
        return pass.into();
    }
    let Some(addresses) = word.dyn_ref::<Array>() else {
        return ResolveVerdict::Refuse;
    };
    let read: Option<Vec<IpAddr>> = addresses
        .iter()
        .map(|address| address.as_string()?.parse().ok())
        .collect();
    read.map_or_else(
        || {
            // The object does not read addresses, so the function hears of it here.
            web_sys::console::error_2(
                &"a policy's `resolve` function answered with what is not a list of IP addresses:"
                    .into(),
                addresses,
            );
            ResolveVerdict::Refuse
        },
        ResolveVerdict::Answer,
    )
}

/// A `connect` function's word, as its object settled it.
fn connected(word: JsValue) -> ConnectVerdict {
    /// Where a connection goes instead. A part left out is the guest's own.
    #[derive(Deserialize)]
    struct To {
        host: Option<String>,
        port: Option<u16>,
    }
    if let Some(pass) = word.as_bool() {
        return pass.into();
    }
    match serde_wasm_bindgen::from_value(word) {
        Ok(To { host, port }) => ConnectVerdict::To { host, port },
        Err(_) => ConnectVerdict::Refuse,
    }
}

/// The response a route's function answered with, without its body, and whether it has
/// one to read. `Err` says why there is none.
fn answered(head: &JsValue) -> Result<(Response, bool), String> {
    let Some(head) = head.dyn_ref::<Array>() else {
        return Err(head
            .as_string()
            .unwrap_or_else(|| "the route's function has no answer".to_owned()));
    };
    let status = head.get(0).as_f64().unwrap_or_default();
    let unknown = || format!("{status} is not an HTTP status");
    if status.fract() != 0.0 || !(100.0..1000.0).contains(&status) {
        return Err(unknown());
    }
    let mut response = Response::new(Body::empty());
    *response.status_mut() = http::StatusCode::from_u16(status as u16).map_err(|_| unknown())?;
    for header in Array::from(&head.get(1)).iter() {
        let header = Array::from(&header);
        let name = header.get(0).as_string().unwrap_or_default();
        let value = header.get(1).as_string().unwrap_or_default();
        // A header's value in JavaScript is a byte string.
        let value: Option<Vec<u8>> = value
            .chars()
            .map(|byte| u8::try_from(u32::from(byte)).ok())
            .collect();
        let value = value
            .and_then(|value| http::HeaderValue::from_bytes(&value).ok())
            .ok_or_else(|| format!("`{name}` has a value no header holds"))?;
        let name = http::HeaderName::try_from(name.as_str())
            .map_err(|_| format!("`{name}` is not a header's name"))?;
        response.headers_mut().append(name, value);
    }
    Ok((response, head.get(2).is_truthy()))
}

/// A header's bytes as JavaScript holds a header's value: a character for each byte.
pub(crate) fn byte_string(bytes: &[u8]) -> String {
    bytes.iter().copied().map(char::from).collect()
}

fn failed(message: impl Into<String>) -> wasmer_sdk::Error {
    wasmer_sdk::Error::Task {
        message: message.into(),
    }
}

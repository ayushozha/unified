//! The functions of the other language that a `policy` layer asks about what its lists
//! leave open.

use std::{
    fmt,
    net::IpAddr,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use tokio::sync::oneshot;
use wasmer_sdk::net::{ConnectVerdict, Connection, Policy, Question, ResolveVerdict, Sniff};

/// The lists of one `policy` layer. Without an `allow` list, what `deny` does not match
/// goes through, or to the layer's functions when it has them.
#[derive(Clone, Debug, uniffi::Record)]
pub struct PolicyLists {
    pub allow: Option<Vec<String>>,
    pub deny: Vec<String>,
}

/// The functions of one `policy` layer, which decide what its lists leave open.
#[derive(Clone, Default, uniffi::Record)]
pub struct PolicyFunctions {
    /// Asked about each DNS question.
    pub resolve: Option<Arc<dyn ResolveHandler>>,
    /// Asked about each TCP connection and UDP flow.
    pub connect: Option<Arc<dyn ConnectHandler>>,
    /// How long a function may take, in milliseconds, before what it was asked about is
    /// refused: 10 seconds when not given.
    pub timeout_ms: Option<u64>,
    /// The ports whose TCP connections `connect` is asked about with the host name the
    /// guest writes first: 443 as TLS and 80 as HTTP when not given, and none when empty.
    pub sniff: Option<Vec<SniffedPort>>,
}

/// A port whose TCP connections are held for the host name the guest writes first.
#[derive(Clone, Debug, uniffi::Record)]
pub struct SniffedPort {
    pub port: u16,
    pub protocol: SniffProtocol,
}

/// What a guest's first bytes on a port are read as.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum SniffProtocol {
    /// A TLS `ClientHello`, which names its server (SNI).
    Tls,
    /// An HTTP/1 request, which names its `Host`.
    Http,
}

impl fmt::Debug for PolicyFunctions {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PolicyFunctions")
            .field("resolve", &self.resolve.is_some())
            .field("connect", &self.connect.is_some())
            .field("timeout_ms", &self.timeout_ms)
            .field("sniff", &self.sniff)
            .finish()
    }
}

/// A guest's DNS question.
#[derive(Clone, Debug, uniffi::Record)]
pub struct PolicyQuestion {
    /// The name asked about, in lower case and without the trailing dot.
    pub name: String,
}

/// A guest's TCP connection, or what one of its UDP sockets sends to one address and port.
#[derive(Clone, Debug, uniffi::Record)]
pub struct PolicyConnection {
    /// `tcp` or `udp`.
    pub transport: String,
    /// The IP address the guest connects or sends to.
    pub address: String,
    pub port: u16,
    /// The host name the connection is for, when the policy knows it.
    pub name: Option<String>,
    /// How `name` is known: `tls` or `http` when the guest wrote it on a sniffed port,
    /// `dns` when the guest was answered with `address` for it.
    pub name_source: Option<String>,
}

/// A `resolve` function's word on a question.
#[derive(Clone, Debug, uniffi::Enum)]
pub enum ResolveAnswer {
    /// The network under the policy resolves the name.
    Pass,
    Refuse,
    /// These IP addresses are the name's.
    Addresses {
        addresses: Vec<String>,
    },
}

/// A `connect` function's word on a connection.
#[derive(Clone, Debug, uniffi::Enum)]
pub enum ConnectAnswer {
    /// The network under the policy makes the connection.
    Pass,
    Refuse,
    /// The connection is made to `host`, a name or an IP address, and `port` instead.
    /// A part left out is the guest's own.
    To {
        host: Option<String>,
        port: Option<u16>,
    },
}

/// Where a function's word goes: the first one counts. The routes' replies use it too.
#[derive(Debug)]
pub(crate) struct Word<V>(Mutex<Option<oneshot::Sender<V>>>);

impl<V> Word<V> {
    pub(crate) fn say(&self, word: V) {
        let waiting = self.0.lock().unwrap_or_else(PoisonError::into_inner).take();
        if let Some(waiting) = waiting {
            // Nobody may wait anymore: the function took too long, or the sandbox closed.
            let _ = waiting.send(word);
        }
    }
}

/// Where the word on one question goes. Dropped without one, the question is refused.
#[derive(Debug, uniffi::Object)]
pub struct ResolveReply(Word<ResolveAnswer>);

#[uniffi::export]
impl ResolveReply {
    pub fn answer(&self, answer: ResolveAnswer) {
        self.0.say(answer);
    }
}

/// Where the word on one connection goes. Dropped without one, the connection is refused.
#[derive(Debug, uniffi::Object)]
pub struct ConnectReply(Word<ConnectAnswer>);

#[uniffi::export]
impl ConnectReply {
    pub fn answer(&self, answer: ConnectAnswer) {
        self.0.say(answer);
    }
}

/// A function of the other language that decides DNS questions.
#[uniffi::export(with_foreign)]
pub trait ResolveHandler: Send + Sync {
    /// Starts deciding about `question` and returns without waiting for the word, which
    /// goes to `reply`. The number it returns names the call to [`Self::cancel`].
    fn start(&self, question: PolicyQuestion, reply: Arc<ResolveReply>) -> u64;

    /// Nobody waits for the word of `call` anymore: it took too long, or the sandbox
    /// closed. The call may have been answered already.
    fn cancel(&self, call: u64);
}

/// A function of the other language that decides connections.
#[uniffi::export(with_foreign)]
pub trait ConnectHandler: Send + Sync {
    /// Starts deciding about `connection` and returns without waiting for the word, which
    /// goes to `reply`. The number it returns names the call to [`Self::cancel`].
    fn start(&self, connection: PolicyConnection, reply: Arc<ConnectReply>) -> u64;

    /// Nobody waits for the word of `call` anymore: it took too long, or the sandbox
    /// closed. The call may have been answered already.
    fn cancel(&self, call: u64);
}

/// The SDK's policy of `lists` and `functions`.
pub(crate) fn policy(lists: PolicyLists, functions: PolicyFunctions) -> Policy {
    let mut policy = Policy::new().deny(lists.deny);
    if let Some(allow) = lists.allow {
        policy = policy.allow(allow);
    }
    // A function of the other language runs where that language runs its functions, so
    // each is one that answers later: the kernel never waits for it.
    if let Some(handler) = functions.resolve {
        policy = policy.on_resolve_async(move |question| resolve(handler.clone(), question));
    }
    if let Some(handler) = functions.connect {
        policy = policy.on_connect_async(move |connection| connect(handler.clone(), connection));
    }
    if let Some(timeout) = functions.timeout_ms {
        policy = policy.timeout(Duration::from_millis(timeout));
    }
    if let Some(ports) = functions.sniff {
        policy = policy.sniff(ports.into_iter().map(|sniffed| {
            let protocol = match sniffed.protocol {
                SniffProtocol::Tls => Sniff::Tls,
                SniffProtocol::Http => Sniff::Http,
            };
            (sniffed.port, protocol)
        }));
    }
    policy
}

/// Cancels a call that is dropped before its word came.
struct Call<C: Fn(u64)> {
    cancel: C,
    waiting: Option<u64>,
}

impl<C: Fn(u64)> Drop for Call<C> {
    fn drop(&mut self) {
        if let Some(call) = self.waiting {
            (self.cancel)(call);
        }
    }
}

/// The word of the call that `start` begins, or `None` when its function went away
/// without one. `start` only hands the question over: the function runs where the other
/// language runs its functions, and this task is free while it does. A call that is
/// dropped before its word came is cancelled.
pub(crate) async fn word<V>(start: impl FnOnce(Word<V>) -> u64, cancel: impl Fn(u64)) -> Option<V> {
    let (reply, said) = oneshot::channel();
    let mut call = Call {
        waiting: Some(start(Word(Mutex::new(Some(reply))))),
        cancel,
    };
    let word = said.await.ok();
    call.waiting = None;
    word
}

async fn resolve(handler: Arc<dyn ResolveHandler>, question: Question) -> ResolveVerdict {
    let question = PolicyQuestion {
        name: question.name,
    };
    let start = |reply| handler.start(question, Arc::new(ResolveReply(reply)));
    match word(start, |call| handler.cancel(call)).await {
        Some(ResolveAnswer::Pass) => ResolveVerdict::Pass,
        // An address that cannot be read is a function that failed.
        Some(ResolveAnswer::Addresses { addresses }) => addresses
            .iter()
            .map(|address| address.parse::<IpAddr>())
            .collect::<Result<Vec<_>, _>>()
            .map_or(ResolveVerdict::Refuse, ResolveVerdict::Answer),
        Some(ResolveAnswer::Refuse) | None => ResolveVerdict::Refuse,
    }
}

async fn connect(handler: Arc<dyn ConnectHandler>, connection: Connection) -> ConnectVerdict {
    let connection = PolicyConnection {
        transport: connection.transport.as_str().to_owned(),
        address: connection.address.to_string(),
        port: connection.port,
        name: connection.name,
        name_source: connection
            .name_source
            .map(|source| source.as_str().to_owned()),
    };
    let start = |reply| handler.start(connection, Arc::new(ConnectReply(reply)));
    match word(start, |call| handler.cancel(call)).await {
        Some(ConnectAnswer::Pass) => ConnectVerdict::Pass,
        Some(ConnectAnswer::To { host, port }) => ConnectVerdict::To { host, port },
        Some(ConnectAnswer::Refuse) | None => ConnectVerdict::Refuse,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use wasmer_sdk::net::{NameSource, Transport};

    /// Handlers that keep what they were asked and answer when the test says so.
    #[derive(Default)]
    struct Kept {
        questions: Mutex<Vec<(PolicyQuestion, Arc<ResolveReply>)>>,
        connections: Mutex<Vec<(PolicyConnection, Arc<ConnectReply>)>>,
        /// The calls that were cancelled.
        cancelled: AtomicU64,
    }

    impl ResolveHandler for Kept {
        fn start(&self, question: PolicyQuestion, reply: Arc<ResolveReply>) -> u64 {
            let mut asked = self.questions.lock().unwrap();
            asked.push((question, reply));
            asked.len() as u64
        }

        fn cancel(&self, _: u64) {
            self.cancelled.fetch_add(1, Ordering::SeqCst);
        }
    }

    impl ConnectHandler for Kept {
        fn start(&self, connection: PolicyConnection, reply: Arc<ConnectReply>) -> u64 {
            let mut asked = self.connections.lock().unwrap();
            asked.push((connection, reply));
            asked.len() as u64
        }

        fn cancel(&self, _: u64) {
            self.cancelled.fetch_add(1, Ordering::SeqCst);
        }
    }

    async fn taken<T>(asked: &Mutex<Vec<T>>) -> T {
        loop {
            if let Some(asked) = asked.lock().unwrap().pop() {
                break asked;
            }
            tokio::task::yield_now().await;
        }
    }

    fn question(name: &str) -> Question {
        let mut question = Question::default();
        question.name = name.to_owned();
        question
    }

    #[tokio::test]
    async fn a_resolve_function_is_given_the_question_and_its_word_is_the_verdict() {
        let kept = Arc::new(Kept::default());
        let addresses = |addresses: &[&str]| ResolveAnswer::Addresses {
            addresses: addresses
                .iter()
                .map(|&address| address.to_owned())
                .collect(),
        };
        let answer = |addresses: &[&str]| {
            ResolveVerdict::Answer(addresses.iter().map(|a| a.parse().unwrap()).collect())
        };
        let words = [
            (Some(ResolveAnswer::Pass), ResolveVerdict::Pass),
            (Some(ResolveAnswer::Refuse), ResolveVerdict::Refuse),
            (
                Some(addresses(&["10.0.0.5", "fd00::5"])),
                answer(&["10.0.0.5", "fd00::5"]),
            ),
            (Some(addresses(&[])), answer(&[])),
            (
                Some(addresses(&["10.0.0.5", "db.internal"])),
                ResolveVerdict::Refuse,
            ),
            // The function went away with its reply.
            (None, ResolveVerdict::Refuse),
        ];
        for (word, verdict) in words {
            let asking = tokio::spawn(resolve(kept.clone(), question("db.internal")));
            let (asked, reply) = taken(&kept.questions).await;
            assert_eq!(asked.name, "db.internal");
            if let Some(word) = word {
                reply.answer(word);
                // Only the first word counts.
                reply.answer(ResolveAnswer::Pass);
            }
            drop(reply);
            assert_eq!(asking.await.unwrap(), verdict);
        }
        // A call that was answered is not cancelled.
        assert_eq!(kept.cancelled.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn a_connect_function_is_given_the_connection_and_its_word_is_the_verdict() {
        let kept = Arc::new(Kept::default());
        let mut connection = Connection::new(Transport::Udp, "2001:db8::1".parse().unwrap(), 53);
        connection.name = Some("dns.test".to_owned());
        connection.name_source = Some(NameSource::Dns);
        let to = |host: Option<&str>, port| ConnectAnswer::To {
            host: host.map(str::to_owned),
            port,
        };
        let words = [
            (Some(ConnectAnswer::Pass), ConnectVerdict::Pass),
            (Some(ConnectAnswer::Refuse), ConnectVerdict::Refuse),
            (
                Some(to(Some("relay.test"), Some(5353))),
                ConnectVerdict::to("relay.test", 5353),
            ),
            (Some(to(None, Some(5353))), ConnectVerdict::port(5353)),
            (None, ConnectVerdict::Refuse),
        ];
        for (word, verdict) in words {
            let asking = tokio::spawn(connect(kept.clone(), connection.clone()));
            let (asked, reply) = taken(&kept.connections).await;
            assert_eq!(
                (&*asked.transport, &*asked.address, asked.port),
                ("udp", "2001:db8::1", 53)
            );
            assert_eq!(asked.name.as_deref(), Some("dns.test"));
            assert_eq!(asked.name_source.as_deref(), Some("dns"));
            if let Some(word) = word {
                reply.answer(word);
            }
            drop(reply);
            assert_eq!(asking.await.unwrap(), verdict);
        }

        let unnamed = Connection::new(Transport::Tcp, "192.0.2.1".parse().unwrap(), 443);
        let asking = tokio::spawn(connect(kept.clone(), unnamed));
        let (asked, reply) = taken(&kept.connections).await;
        assert_eq!(
            (&*asked.transport, &*asked.address, asked.port),
            ("tcp", "192.0.2.1", 443)
        );
        assert_eq!((asked.name, asked.name_source), (None, None));
        reply.answer(ConnectAnswer::Pass);
        assert_eq!(asking.await.unwrap(), ConnectVerdict::Pass);
    }

    #[tokio::test]
    async fn a_word_nobody_waits_for_anymore_cancels_its_call() {
        let kept = Arc::new(Kept::default());
        let asking = tokio::spawn(resolve(kept.clone(), question("slow.test")));
        let (_, reply) = taken(&kept.questions).await;
        asking.abort();
        assert!(asking.await.unwrap_err().is_cancelled());
        assert_eq!(kept.cancelled.load(Ordering::SeqCst), 1);
        // A word that comes after that goes nowhere.
        reply.answer(ResolveAnswer::Pass);

        let connection = Connection::new(Transport::Tcp, "192.0.2.1".parse().unwrap(), 443);
        let asking = tokio::spawn(connect(kept.clone(), connection));
        let (_, reply) = taken(&kept.connections).await;
        asking.abort();
        assert!(asking.await.unwrap_err().is_cancelled());
        assert_eq!(kept.cancelled.load(Ordering::SeqCst), 2);
        reply.answer(ConnectAnswer::Pass);
    }
}

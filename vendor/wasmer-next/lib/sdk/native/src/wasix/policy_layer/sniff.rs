//! Sniffing ([`crate::net::Policy::sniff`]): a TCP connection on a sniffed port that
//! reaches the `connect` function is open for the guest at once ([`HeldStream`]), and
//! decided when what the guest sends first has named the host it is for, or cannot.
//!
//! The name is what the guest wrote, so it stands for nothing by itself: the `connect`
//! function is told it only when this policy answered the name with the address the guest
//! connects to. The connection goes to that address, or where the function sends it, as
//! any other does.

use super::{
    Decisions, Turn, Way, at_once,
    held::HeldStream,
    names::{Sniffed, Sniffer},
    reach, word,
};
use crate::{
    net::{Ask, ConnectVerdict, NameSource, Sniff, Transport},
    wasix::routes_layer::server::Io,
};
use futures::future::{Either, select};
use std::{
    net::SocketAddr,
    pin::pin,
    sync::{
        Arc, Weak,
        atomic::{AtomicBool, Ordering},
    },
};
use wlk_abi::Errno;
use wlk_vnet::{Backend, BackendStream, MemoryStream, StreamState};
use wlk_wait::WaitQueue;

/// The most of what a guest sends first that is read for a name. A TLS record holds 16 KiB
/// at most, and a hello is rarely more than one.
const SNIFFED_BYTES: usize = 16 * 1024 + 512;

/// How much is read from the guest at a time.
const CHUNK: usize = 4096;

/// One connection that is held while it is decided.
struct Sniffing {
    inner: Arc<dyn Backend>,
    decisions: Arc<Decisions>,
    /// The guest's stream, for as long as the guest has it.
    held: Weak<HeldStream>,
    /// The layer's end of what the guest writes.
    end: Arc<MemoryStream>,
    io: Arc<Io>,
    /// Set when the guest waits for the connection itself.
    hurried: Arc<AtomicBool>,
    peer: SocketAddr,
    wq: WaitQueue,
    protocol: Sniff,
}

/// Resets the guest's connection unless it was opened: a refusal, a connection that
/// cannot be made and a sandbox that closes all end it the same way.
struct Reset(Option<Arc<MemoryStream>>);

impl Drop for Reset {
    fn drop(&mut self) {
        if let Some(end) = &self.0 {
            end.reset();
        }
    }
}

/// A stream to `peer` that is open at once, and decided on the client's runtime.
pub(super) fn hold(
    inner: &Arc<dyn Backend>,
    decisions: &Arc<Decisions>,
    peer: SocketAddr,
    wq: WaitQueue,
    protocol: Sniff,
) -> Result<Arc<dyn BackendStream>, Errno> {
    // A held connection is one more word the layer awaits.
    let turn: Turn = decisions.turn().ok_or(Errno::ENOBUFS)?;
    let queue = WaitQueue::new();
    let (held, end, hurried) = HeldStream::new(peer, wq.clone(), queue.clone());
    // From here, so a connection whose task never runs is reset too.
    let reset = Reset(Some(end.clone()));
    let sniffing = Sniffing {
        inner: inner.clone(),
        decisions: decisions.clone(),
        held: Arc::downgrade(&held),
        io: Io::new(end.clone(), queue),
        end,
        hurried,
        peer,
        wq,
        protocol,
    };
    let stop = decisions.work.stop.clone();
    let work = async move {
        let _turn = turn;
        // Looked at first, so the function is not called once the sandbox has closed.
        select(pin!(stop.stopped()), pin!(sniffing.run(reset))).await;
        Ok(())
    };
    // A client that is closing decides nothing new.
    decisions
        .work
        .services
        .cleanup(work)
        .map_err(|_| Errno::EPERM)?;
    Ok(held)
}

impl Sniffing {
    async fn run(self, mut reset: Reset) {
        let mut sent = Vec::new();
        let name = self.name(&mut sent).await;
        // A guest that gave the connection up before it sent anything needs none made.
        if self.held.strong_count() == 0 && sent.is_empty() && self.end.input_len() == 0 {
            return;
        }
        // What a guest wrote before it closed its socket is still sent on. With the
        // guest gone nothing of its own ends that work, so it gets as long as a name is
        // waited for.
        let left = async {
            self.io.gone().await;
            let rules = &self.decisions.rules;
            self.decisions.work.services.sleep(rules.sniff_wait).await;
        };
        select(pin!(self.send_on(name, sent, &mut reset)), pin!(left)).await;
    }

    /// Decides the connection, makes it, and gives it what the guest wrote.
    async fn send_on(&self, name: Option<String>, mut sent: Vec<u8>, reset: &mut Reset) {
        let Some(to) = self.decide(name).await else {
            return;
        };
        let Ok(stream) = self.inner.connect(to, self.wq.clone()) else {
            return;
        };
        // The connection wakes the socket's queue, as it would for the socket.
        let onward = Io::<dyn BackendStream>::new(stream.clone(), self.wq.clone());
        let connected = onward
            .ready(|| match stream.state() {
                StreamState::Connecting => Err(Errno::EAGAIN),
                StreamState::Established => Ok(true),
                StreamState::Closed => Ok(false),
            })
            .await;
        if connected != Ok(true) {
            return;
        }
        // From here the guest writes no more until the connection is open, so what its
        // end holds now is the last of what goes on before that. The guest's stream is
        // not kept meanwhile: a guest that closes its socket is seen to.
        if let Some(held) = self.held.upgrade() {
            held.stop_writes();
        }
        if self.rest(&mut sent).is_err() || onward.write_all(&sent).await.is_err() {
            return;
        }
        // A guest that closed its socket meanwhile had what it wrote sent, and the
        // connection ends here, with `stream`.
        if let Some(held) = self.held.upgrade() {
            held.open(stream);
            reset.0 = None;
        }
    }

    /// Reads what the guest sends first into `sent` until it names a host or cannot.
    async fn name(&self, sent: &mut Vec<u8>) -> Option<String> {
        let mut sniffer = match self.protocol {
            Sniff::Tls => Sniffer::tls(),
            Sniff::Http => Sniffer::http(),
        };
        let rules = &self.decisions.rules;
        let wait = self.decisions.work.services.sleep(rules.sniff_wait);
        let read = async {
            let mut chunk = vec![0; CHUNK];
            loop {
                match sniffer.look(sent) {
                    Sniffed::Name(name) => return Some(name),
                    Sniffed::Nothing => return None,
                    Sniffed::More if sent.len() >= SNIFFED_BYTES => return None,
                    Sniffed::More => {}
                }
                let most = CHUNK.min(SNIFFED_BYTES - sent.len());
                let read = self.io.ready(|| {
                    if self.hurried.load(Ordering::Acquire) {
                        return Ok(0);
                    }
                    self.end.read(&mut chunk[..most], false)
                });
                match read.await {
                    // The guest sends no more.
                    Ok(0) | Err(_) => return None,
                    Ok(count) => sent.extend_from_slice(&chunk[..count]),
                }
            }
        };
        match select(pin!(read), wait).await {
            Either::Left((name, _)) => name,
            // A guest that waits to be spoken to first names nothing.
            Either::Right(_) => None,
        }
    }

    /// Reads what else the guest wrote into `sent`.
    fn rest(&self, sent: &mut Vec<u8>) -> Result<(), Errno> {
        let mut chunk = vec![0; CHUNK];
        loop {
            match self.end.read(&mut chunk, false) {
                Ok(0) | Err(Errno::EAGAIN) => return Ok(()),
                Ok(count) => sent.extend_from_slice(&chunk[..count]),
                Err(errno) => return Err(errno),
            }
        }
    }

    /// Where the connection goes, or `None` when it is refused.
    async fn decide(&self, sniffed: Option<String>) -> Option<SocketAddr> {
        let decisions = &self.decisions;
        let now = decisions.now();
        let mut connection = decisions.connection(Transport::Tcp, self.peer, now);
        // The lists decided about the address when the guest connected; a name the
        // guest wrote only tells the function which of the address's names it is for.
        if let Some(name) = sniffed.filter(|name| decisions.answered(self.peer.ip(), name, now)) {
            connection.name = Some(name);
            connection.name_source = Some(match self.protocol {
                Sniff::Tls => NameSource::Tls,
                Sniff::Http => NameSource::Http,
            });
        }
        let verdict = match decisions.rules.connect.as_ref()? {
            Ask::Now(function) => at_once(ConnectVerdict::Refuse, || function(&connection)),
            Ask::Later(function) => {
                let over = decisions.work.services.sleep(decisions.rules.timeout);
                let function = function.clone();
                word(async move { function(connection).await }, over)
                    .await
                    .unwrap_or(ConnectVerdict::Refuse)
            }
        };
        match decisions.way(Transport::Tcp, self.peer, verdict) {
            Way::Refused => None,
            Way::Address(to) => Some(to),
            Way::Name(name, port) => {
                let (found, answer) = tokio::sync::oneshot::channel();
                reach(
                    decisions,
                    &self.inner,
                    Transport::Tcp,
                    name,
                    port,
                    move |to| {
                        let _ = found.send(to);
                    },
                );
                answer.await.ok()?.ok()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::net::IpAddr;
    use wlk_vnet::PolicyDirection;

    use super::super::{
        PolicyLayer, WAITS,
        names::tests::hello,
        tests::{Asked, Inner, SOON, built, eventually, name, never, peer},
    };
    use super::*;
    use crate::net::{Connection, Policy};
    use std::{
        sync::Mutex,
        time::{Duration, Instant},
    };
    use wlk_vnet::NetworkPolicy;

    /// A layer that sniffs the ports a policy sniffs unless it says.
    fn sniffing(policy: Policy) -> (Arc<Inner>, Arc<PolicyLayer>) {
        let (inner, layer, _) = built(policy, None, |_| {});
        inner.accepts.store(true, Ordering::Relaxed);
        (inner, layer)
    }

    /// A policy whose `connect` function says `verdict`, and what it was asked.
    fn asking(verdict: impl Into<ConnectVerdict>) -> (Asked<Connection>, Policy) {
        let (asked, verdict) = (Asked::<Connection>::default(), verdict.into());
        let connections = asked.clone();
        let policy = Policy::new().on_connect(move |connection| {
            connections.lock().unwrap().push(connection.clone());
            verdict.clone()
        });
        (asked, policy)
    }

    /// The guest's stream of a connection to `to`, which is open and held.
    fn held(layer: &PolicyLayer, to: &str) -> Arc<dyn BackendStream> {
        let stream = layer.connect(peer(to), WaitQueue::new()).expect("held");
        assert_eq!(stream.state(), StreamState::Established);
        stream
    }

    /// The next `count` bytes that arrive at `stream`, or fewer when it ends before.
    fn arrived(stream: &dyn BackendStream, count: usize) -> Result<Vec<u8>, Errno> {
        let (mut all, mut chunk) = (Vec::new(), vec![0; count]);
        let deadline = Instant::now() + SOON;
        while all.len() < count {
            match stream.read(&mut chunk[..count - all.len()], false) {
                Ok(0) => break,
                Ok(read) => all.extend_from_slice(&chunk[..read]),
                Err(Errno::EAGAIN) => {
                    assert!(Instant::now() < deadline, "nothing arrived");
                    std::thread::sleep(Duration::from_millis(1));
                }
                Err(errno) => return Err(errno),
            }
        }
        Ok(all)
    }

    /// The other end of the one connection the inner backend made.
    fn server(inner: &Inner) -> Arc<MemoryStream> {
        eventually("a connection was made", || {
            !inner.servers.lock().unwrap().is_empty()
        });
        let servers = inner.servers.lock().unwrap();
        assert_eq!(servers.len(), 1);
        servers[0].clone()
    }

    /// Waits until the layer holds nothing, and says where connections were made to.
    fn made(inner: &Inner, layer: &PolicyLayer) -> Vec<SocketAddr> {
        eventually("the layer decided", || {
            layer.decisions.waits.available_permits() == WAITS
        });
        inner.connected.lock().unwrap().clone()
    }

    const NOWHERE: [SocketAddr; 0] = [];

    const REQUEST: &[u8] = b"POST /v1 HTTP/1.1\r\nHost: Api.Example.org:80\r\n\r\nbody";

    #[test]
    fn a_held_connection_is_asked_about_by_the_name_the_guest_writes() {
        for (port, source, first) in [
            (443, NameSource::Tls, hello("api.example.org")),
            (80, NameSource::Http, REQUEST.to_vec()),
        ] {
            let (asked, policy) = asking(true);
            let (inner, layer) = sniffing(policy);
            inner.answer("api.example.org", &["2001:db8::7", "198.51.100.7"]);
            assert!(name(&layer, "api.example.org").is_ok());

            let to = format!("198.51.100.7:{port}");
            let stream = held(&layer, &to);
            assert_eq!(stream.peer_addr(), peer(&to));
            // Nothing is asked before the guest has written.
            std::thread::sleep(Duration::from_millis(20));
            assert!(asked.lock().unwrap().is_empty());
            assert!(inner.connected.lock().unwrap().is_empty());

            // The name comes in two pieces.
            let (begins, ends) = first.split_at(first.len() / 2);
            assert_eq!(stream.write(begins), Ok(begins.len()));
            std::thread::sleep(Duration::from_millis(20));
            assert!(asked.lock().unwrap().is_empty());
            assert_eq!(stream.write(ends), Ok(ends.len()));

            // The connection is made, and is given what the guest wrote.
            let server = server(&inner);
            assert_eq!(arrived(&*server, first.len()).unwrap(), first);
            let asked = asked.lock().unwrap().clone();
            assert_eq!(asked.len(), 1);
            assert_eq!(asked[0].address, peer(&to).ip());
            assert_eq!(asked[0].port, port);
            assert_eq!(asked[0].name.as_deref(), Some("api.example.org"));
            assert_eq!(asked[0].name_source, Some(source));
            assert_eq!(made(&inner, &layer), [peer(&to)]);

            // From then on the guest and the server speak to each other.
            eventually("the guest may write again", || {
                stream.write(b"more") == Ok(4)
            });
            assert_eq!(arrived(&*server, 4).unwrap(), b"more");
            assert_eq!(server.write(b"answer"), Ok(6));
            assert_eq!(arrived(&*stream, 6).unwrap(), b"answer");
            assert_eq!(stream.peer_addr(), peer(&to));
        }
    }

    #[test]
    fn the_name_the_guest_writes_picks_one_of_the_names_of_the_address() {
        let (asked, policy) = asking(true);
        let (inner, layer) = sniffing(policy);
        inner.answer("api.example.org", &["198.51.100.7", "198.51.100.8"]);
        inner.answer("cdn.example.org", &["198.51.100.8"]);
        assert!(name(&layer, "api.example.org").is_ok());
        assert!(name(&layer, "cdn.example.org").is_ok());

        // Both names have the address, the other one last.
        let stream = held(&layer, "198.51.100.8:443");
        let first = hello("api.example.org");
        assert_eq!(stream.write(&first), Ok(first.len()));

        assert_eq!(arrived(&*server(&inner), first.len()).unwrap(), first);
        assert_eq!(made(&inner, &layer), [peer("198.51.100.8:443")]);
        let asked = asked.lock().unwrap();
        assert_eq!(asked[0].name.as_deref(), Some("api.example.org"));
        assert_eq!(asked[0].name_source, Some(NameSource::Tls));
        // The names were resolved once each, by the guest.
        assert_eq!(inner.asked.lock().unwrap().len(), 2);
    }

    #[test]
    fn a_name_the_address_was_not_answered_for_is_not_told() {
        let (asked, policy) = asking(true);
        let (inner, layer) = sniffing(policy);
        inner.answer("api.example.org", &["198.51.100.7"]);
        inner.answer("other.example.org", &["203.0.113.40"]);
        assert!(name(&layer, "api.example.org").is_ok());

        // The guest's word makes the connection no other name's: it goes where the
        // guest connected, and the function is told what the address was answered for.
        let stream = held(&layer, "198.51.100.7:443");
        let first = hello("other.example.org");
        assert_eq!(stream.write(&first), Ok(first.len()));

        assert_eq!(made(&inner, &layer), [peer("198.51.100.7:443")]);
        let asked = asked.lock().unwrap();
        assert_eq!(asked[0].name.as_deref(), Some("api.example.org"));
        assert_eq!(asked[0].name_source, Some(NameSource::Dns));
        // The written name is not resolved.
        assert_eq!(inner.asked.lock().unwrap().len(), 1);
    }

    #[test]
    fn the_lists_decide_by_the_address_and_not_by_a_written_name() {
        // The name on the `allow` list was not answered with the address, so the function
        // decides.
        let (asked, policy) = asking(false);
        let (inner, layer) = sniffing(policy.allow(["api.example.org:443"]));
        let stream = held(&layer, "203.0.113.9:443");
        let first = hello("api.example.org");
        assert_eq!(stream.write(&first), Ok(first.len()));
        assert_eq!(arrived(&*stream, 1), Err(Errno::ECONNRESET));
        assert_eq!(made(&inner, &layer), NOWHERE);
        assert_eq!(asked.lock().unwrap().len(), 1);

        // Nor does a name on the `deny` list refuse the address the guest connected to.
        let (asked, policy) = asking(true);
        let (inner, layer) = sniffing(policy.deny(["*.example.org"]));
        let stream = held(&layer, "203.0.113.9:443");
        assert_eq!(stream.write(&first), Ok(first.len()));
        assert_eq!(arrived(&*server(&inner), first.len()).unwrap(), first);
        assert_eq!(made(&inner, &layer), [peer("203.0.113.9:443")]);
        assert_eq!(asked.lock().unwrap()[0].name, None);
        assert!(inner.asked.lock().unwrap().is_empty());
    }

    #[test]
    fn a_refusal_resets_a_held_connection() {
        let (asked, policy) = asking(false);
        let (inner, layer) = sniffing(policy);
        inner.answer("api.example.org", &["198.51.100.7"]);
        let stream = held(&layer, "203.0.113.9:443");
        let first = hello("api.example.org");
        assert_eq!(stream.write(&first), Ok(first.len()));

        assert_eq!(arrived(&*stream, 1), Err(Errno::ECONNRESET));
        assert_eq!(stream.state(), StreamState::Closed);
        assert_eq!(made(&inner, &layer), NOWHERE);
        assert_eq!(asked.lock().unwrap().len(), 1);
        // A name nobody let through is not resolved either.
        assert!(inner.asked.lock().unwrap().is_empty());
    }

    #[test]
    fn a_written_name_is_not_resolved() {
        let (asked, policy) = asking(true);
        let (inner, layer) = sniffing(policy);
        let stream = held(&layer, "203.0.113.9:443");
        let first = hello("nowhere.example.org");
        assert_eq!(stream.write(&first), Ok(first.len()));
        assert_eq!(arrived(&*server(&inner), first.len()).unwrap(), first);
        assert_eq!(made(&inner, &layer), [peer("203.0.113.9:443")]);
        assert_eq!(asked.lock().unwrap()[0].name, None);
        assert!(inner.asked.lock().unwrap().is_empty());
    }

    #[test]
    fn a_connection_that_cannot_be_made_resets() {
        let (_, policy) = asking(true);
        let (inner, layer) = sniffing(policy);
        inner.accepts.store(false, Ordering::Relaxed);
        let stream = held(&layer, "203.0.113.9:443");
        assert_eq!(stream.write(b"hi"), Ok(2));
        assert_eq!(arrived(&*stream, 1), Err(Errno::ECONNRESET));
        assert_eq!(made(&inner, &layer), [peer("203.0.113.9:443")]);
    }

    #[test]
    fn the_function_sends_a_held_connection_somewhere_else() {
        for (verdict, reaches) in [
            (ConnectVerdict::to("relay.test", 3128), "203.0.113.77:3128"),
            (ConnectVerdict::host("192.0.2.1"), "192.0.2.1:443"),
            // Another port of the address the guest connected to.
            (ConnectVerdict::port(8443), "203.0.113.9:8443"),
        ] {
            let (_, policy) = asking(verdict);
            let (inner, layer) = sniffing(policy);
            inner.answer("api.example.org", &["198.51.100.7"]);
            inner.answer("relay.test", &["203.0.113.77"]);
            let stream = held(&layer, "203.0.113.9:443");
            let first = hello("api.example.org");
            assert_eq!(stream.write(&first), Ok(first.len()));
            assert_eq!(arrived(&*server(&inner), first.len()).unwrap(), first);
            assert_eq!(made(&inner, &layer), [peer(reaches)]);
        }
    }

    #[test]
    fn what_names_no_host_is_asked_about_without_a_name() {
        for (port, first) in [
            (443, &b"SSH-2.0-guest\r\n"[..]),
            (443, &hello("203.0.113.9")[..]),
            (80, &b"\x16\x03\x01\x00\x05hello"[..]),
            (80, &b"GET / HTTP/1.1\r\nHost: 203.0.113.9\r\n\r\n"[..]),
            (80, &b"GET / HTTP/1.0\r\n\r\n"[..]),
        ] {
            let (asked, policy) = asking(true);
            let (inner, layer) = sniffing(policy);
            let to = format!("203.0.113.9:{port}");
            let stream = held(&layer, &to);
            assert_eq!(stream.write(first), Ok(first.len()));

            assert_eq!(arrived(&*server(&inner), first.len()).unwrap(), first);
            assert_eq!(made(&inner, &layer), [peer(&to)]);
            let asked = asked.lock().unwrap();
            assert_eq!((&asked[0].name, asked[0].name_source), (&None, None));
        }
    }

    #[test]
    fn without_a_name_written_the_name_the_address_was_answered_for_stands() {
        let (asked, policy) = asking(true);
        let (inner, layer) = sniffing(policy);
        inner.answer("api.example.org", &["198.51.100.7"]);
        assert!(name(&layer, "api.example.org").is_ok());

        let stream = held(&layer, "198.51.100.7:443");
        assert_eq!(stream.write(b"SSH-2.0-guest\r\n"), Ok(15));
        assert_eq!(made(&inner, &layer), [peer("198.51.100.7:443")]);
        let asked = asked.lock().unwrap();
        assert_eq!(asked[0].name.as_deref(), Some("api.example.org"));
        assert_eq!(asked[0].name_source, Some(NameSource::Dns));
    }

    #[test]
    fn a_guest_that_waits_to_be_spoken_to_is_decided_after_the_wait() {
        let wait = Duration::from_millis(100);
        let (asked, policy) = asking(true);
        let (inner, layer, _) = built(policy, None, |rules| rules.sniff_wait = wait);
        inner.accepts.store(true, Ordering::Relaxed);
        let began = Instant::now();
        let stream = held(&layer, "203.0.113.9:443");

        let server = server(&inner);
        // Not before the guest had its time to speak first.
        assert!(began.elapsed() >= wait);
        assert_eq!(made(&inner, &layer), [peer("203.0.113.9:443")]);
        assert_eq!(asked.lock().unwrap()[0].name, None);
        assert_eq!(server.write(b"220 ready\r\n"), Ok(11));
        assert_eq!(arrived(&*stream, 11).unwrap(), b"220 ready\r\n");
        assert_eq!(stream.write(b"EHLO"), Ok(4));
        assert_eq!(arrived(&*server, 4).unwrap(), b"EHLO");
    }

    #[test]
    fn what_the_guest_writes_while_the_function_decides_follows_in_order() {
        let gate = Arc::new(tokio::sync::Semaphore::new(0));
        let (asked, waits) = (Arc::new(AtomicBool::new(false)), gate.clone());
        let entered = asked.clone();
        let function = move |_| {
            entered.store(true, Ordering::Release);
            let waits = waits.clone();
            async move {
                waits.acquire().await.unwrap().forget();
                true
            }
        };
        let (inner, layer) = sniffing(Policy::new().on_connect_async(function));
        inner.answer("api.example.org", &["198.51.100.7"]);
        let stream = held(&layer, "203.0.113.9:80");
        assert_eq!(stream.write(REQUEST), Ok(REQUEST.len()));
        // The function is asked once the name was read, so what the guest writes from
        // here is what the layer reads when the connection is made.
        eventually("the function was asked", || asked.load(Ordering::Acquire));
        assert_eq!(stream.write(b" and more"), Ok(9));
        // The guest ends what it sends, and still reads.
        assert_eq!(stream.shutdown(wlk_vnet::Shutdown::Write), Ok(()));
        assert!(inner.connected.lock().unwrap().is_empty());
        gate.add_permits(1);

        let server = server(&inner);
        let all = [REQUEST, b" and more"].concat();
        // One more byte is asked for than there is, so the end is read too.
        assert_eq!(arrived(&*server, all.len() + 1).unwrap(), all);
        assert_eq!(server.write(b"answer"), Ok(6));
        assert_eq!(arrived(&*stream, 6).unwrap(), b"answer");
    }

    #[test]
    fn a_function_that_takes_too_long_or_fails_resets() {
        let fails = |_: &Connection| -> bool { panic!("no word") };
        for policy in [
            Policy::new()
                .on_connect_async(never)
                .timeout(Duration::from_millis(50)),
            Policy::new().on_connect(fails),
        ] {
            let (inner, layer) = sniffing(policy);
            let stream = held(&layer, "203.0.113.9:443");
            assert_eq!(stream.write(b"hi"), Ok(2));
            assert_eq!(arrived(&*stream, 1), Err(Errno::ECONNRESET));
            assert_eq!(made(&inner, &layer), NOWHERE);
        }
    }

    #[test]
    fn a_guest_that_closes_before_it_writes_has_no_connection_made() {
        let (asked, policy) = asking(true);
        let (inner, layer) = sniffing(policy);
        drop(held(&layer, "203.0.113.9:443"));
        assert_eq!(made(&inner, &layer), NOWHERE);
        assert!(asked.lock().unwrap().is_empty());
    }

    #[test]
    fn what_a_guest_wrote_before_it_closed_is_sent_on() {
        let (_, policy) = asking(true);
        let (inner, layer) = sniffing(policy);
        let stream = held(&layer, "203.0.113.9:80");
        assert_eq!(stream.write(REQUEST), Ok(REQUEST.len()));
        drop(stream);

        let server = server(&inner);
        // The request, and then the end of the connection.
        assert_eq!(arrived(&*server, REQUEST.len() + 1).unwrap(), REQUEST);
        assert_eq!(made(&inner, &layer), [peer("203.0.113.9:80")]);
    }

    #[test]
    fn a_sandbox_that_closes_resets_what_is_held() {
        let (asked, policy) = asking(true);
        let (inner, layer, stop) = built(policy, None, |_| {});
        inner.accepts.store(true, Ordering::Relaxed);
        let stream = held(&layer, "203.0.113.9:443");
        stop.stop();
        assert_eq!(arrived(&*stream, 1), Err(Errno::ECONNRESET));
        assert_eq!(made(&inner, &layer), NOWHERE);

        // A connection held after that is reset without a word asked. Its task may have
        // run by the time `connect` returns, so nothing is written to it here.
        let stream = layer.connect(peer("203.0.113.9:443"), WaitQueue::new());
        assert_eq!(arrived(&*stream.expect("held"), 1), Err(Errno::ECONNRESET));
        assert_eq!(made(&inner, &layer), NOWHERE);
        assert!(asked.lock().unwrap().is_empty());
    }

    #[test]
    fn a_held_connection_is_one_of_the_words_a_layer_awaits() {
        let (_, policy) = asking(true);
        let (inner, layer) = sniffing(policy);
        // It is one for as long as it is held.
        let stream = held(&layer, "203.0.113.9:443");
        assert_eq!(layer.decisions.waits.available_permits(), WAITS - 1);
        assert_eq!(stream.write(b"hi"), Ok(2));
        assert_eq!(made(&inner, &layer), [peer("203.0.113.9:443")]);

        // And none is held past the layer's bound.
        let waits = layer.decisions.waits.clone();
        let taken = waits.try_acquire_many_owned(WAITS as u32).unwrap();
        let refused = layer.connect(peer("203.0.113.9:443"), WaitQueue::new());
        assert_eq!(refused.err(), Some(Errno::ENOBUFS));
        drop(taken);
        assert_eq!(made(&inner, &layer).len(), 1);
    }

    #[test]
    fn a_connection_that_is_refused_later_resets() {
        let (_, policy) = asking(true);
        let (inner, layer) = sniffing(policy);
        inner.waits.store(true, Ordering::Relaxed);
        let stream = held(&layer, "203.0.113.9:443");
        assert_eq!(stream.write(b"hi"), Ok(2));
        eventually("the connection began", || {
            !inner.waiting.lock().unwrap().is_empty()
        });
        // The guest still writes while its connection is made.
        assert_eq!(stream.write(b"more"), Ok(4));
        let waiting = inner.waiting.lock().unwrap()[0].clone();
        waiting.complete(Err(Errno::ECONNREFUSED));
        assert_eq!(arrived(&*stream, 1), Err(Errno::ECONNRESET));
        assert_eq!(made(&inner, &layer), [peer("203.0.113.9:443")]);
    }

    #[test]
    fn a_guest_that_closed_its_socket_is_worked_for_only_so_long() {
        let wait = Duration::from_millis(50);
        let (_, policy) = asking(true);
        let (inner, layer, _) = built(policy, None, |rules| rules.sniff_wait = wait);
        inner.waits.store(true, Ordering::Relaxed);
        let stream = held(&layer, "203.0.113.9:443");
        assert_eq!(stream.write(b"hi"), Ok(2));
        eventually("the connection began", || {
            !inner.waiting.lock().unwrap().is_empty()
        });
        // While the guest has its socket, its connection is waited for.
        std::thread::sleep(wait * 4);
        assert_eq!(layer.decisions.waits.available_permits(), WAITS - 1);
        // Once it closed it, not for long: the connection that was begun is dropped.
        drop(stream);
        assert_eq!(made(&inner, &layer), [peer("203.0.113.9:443")]);
        let waiting = inner.waiting.lock().unwrap().pop().unwrap();
        eventually("the connection was given up", || {
            Arc::strong_count(&waiting) == 1
        });
    }

    /// A sandbox's own rules that admit no private address and not the name
    /// `secret.corp`, and the names whose addresses they were told.
    #[derive(Debug, Default)]
    struct NothingPrivate(Mutex<Vec<String>>);

    impl NetworkPolicy for NothingPrivate {
        fn allows_socket(&self, address: SocketAddr, _: PolicyDirection) -> bool {
            !matches!(address.ip(), IpAddr::V4(ip) if ip.is_private())
        }

        fn allows_domain(&self, domain: &str) -> bool {
            domain != "secret.corp"
        }

        fn resolved_domain(&self, domain: &str, _: &[IpAddr]) {
            self.0.lock().unwrap().push(domain.to_owned());
        }
    }

    #[test]
    fn where_the_function_sends_a_connection_is_asked_of_the_sandboxs_own_rules() {
        for (verdict, reaches) in [
            // A name the rules refuse is not resolved.
            (ConnectVerdict::host("secret.corp"), None),
            (ConnectVerdict::host("inside.example.org"), None),
            (ConnectVerdict::to("10.0.0.6", 443), None),
            (
                ConnectVerdict::host("both.example.org"),
                Some("198.51.100.7:443"),
            ),
        ] {
            let rules = Arc::new(NothingPrivate::default());
            let (_, policy) = asking(verdict);
            let (inner, layer, _) = built(policy, Some(rules.clone()), |_| {});
            inner.accepts.store(true, Ordering::Relaxed);
            inner.answer("secret.corp", &["198.51.100.9"]);
            inner.answer("inside.example.org", &["10.0.0.5"]);
            inner.answer("both.example.org", &["10.0.0.5", "198.51.100.7"]);

            let stream = held(&layer, "203.0.113.9:443");
            let first = hello("api.example.org");
            assert_eq!(stream.write(&first), Ok(first.len()));
            match reaches {
                Some(to) => {
                    assert_eq!(arrived(&*server(&inner), first.len()).unwrap(), first);
                    assert_eq!(made(&inner, &layer), [peer(to)]);
                    assert_eq!(*rules.0.lock().unwrap(), ["both.example.org"]);
                }
                None => {
                    assert_eq!(arrived(&*stream, 1), Err(Errno::ECONNRESET));
                    assert_eq!(made(&inner, &layer), NOWHERE);
                }
            }
        }
    }

    #[test]
    fn only_what_reaches_the_function_on_a_sniffed_port_is_held() {
        // `ECONNABORTED` is the inner backend's word: the connection went to it at once.
        let reached = |policy: Policy, to: &str| {
            let (inner, layer, _) = built(policy, None, |_| {});
            let stream = layer.connect(peer(to), WaitQueue::new());
            assert_eq!(stream.err(), Some(Errno::ECONNABORTED), "{to}");
            assert_eq!(*inner.connected.lock().unwrap(), [peer(to)]);
        };
        // No function to ask.
        reached(Policy::new(), "203.0.113.9:443");
        // The lists decide.
        reached(asking(false).1.allow(["203.0.113.0/24"]), "203.0.113.9:443");
        // Another port than the sniffed ones.
        reached(asking(true).1, "203.0.113.9:8443");
        reached(
            asking(true).1.sniff([(8443, Sniff::Tls)]),
            "203.0.113.9:443",
        );
        reached(asking(true).1.sniff([]), "203.0.113.9:80");

        // The ports a policy names are the sniffed ones.
        let (asked, policy) = asking(true);
        let (inner, layer) = sniffing(policy.sniff([(8443, Sniff::Tls), (8080, Sniff::Http)]));
        inner.answer("api.example.org", &["198.51.100.7"]);
        assert!(name(&layer, "api.example.org").is_ok());
        let stream = held(&layer, "198.51.100.7:8443");
        let first = hello("api.example.org");
        assert_eq!(stream.write(&first), Ok(first.len()));
        assert_eq!(made(&inner, &layer), [peer("198.51.100.7:8443")]);
        assert_eq!(asked.lock().unwrap()[0].name_source, Some(NameSource::Tls));
    }
}

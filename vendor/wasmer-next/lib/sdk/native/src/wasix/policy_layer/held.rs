//! A connection that is open for the guest before the policy has decided where it goes,
//! so that the name it is for can be read from what the guest sends first.
//!
//! Until then the guest holds one end of a connection in memory, and the layer reads the
//! other. Once the real connection exists and has been given what the guest wrote, the
//! guest's calls go to it directly.

use std::{
    net::SocketAddr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
use wlk_abi::{Errno, SocketLevel, SocketOption};
use wlk_vnet::{BackendStream, MemoryStream, Shutdown, StreamState, TcpOptionPolicy};
use wlk_wait::{PollMask, PollTable, Pollable, WaitQueue};

pub(super) struct HeldStream {
    state: Mutex<State>,
    /// What the guest connected to, and is told its peer is wherever the connection goes.
    peer: SocketAddr,
    /// The socket's queue.
    wq: WaitQueue,
    /// The queue of the layer's end.
    queue: WaitQueue,
    /// Set when the guest waits for the connection itself: nothing more comes to read a
    /// name from.
    hurried: Arc<AtomicBool>,
}

enum State {
    Held {
        /// The guest's end of the connection in memory.
        guest: Arc<MemoryStream>,
        /// Whether the guest may still write to it. It may not while the last of what it
        /// wrote is sent on, so that nothing is written behind that.
        writes: bool,
        /// The options set so far, each under its level and name, for the connection to
        /// come.
        options: Vec<(i32, i32, Vec<u8>)>,
        /// The sides the guest shut, for the connection to come: reads, then writes.
        shut: [bool; 2],
    },
    Open(Arc<dyn BackendStream>),
}

impl HeldStream {
    /// The guest's stream to `peer`, the layer's end of what it writes, whose readiness
    /// wakes `queue`, and what says that the guest waits ([`Self::hurried`]). `wq` is the
    /// socket's queue.
    pub(super) fn new(
        peer: SocketAddr,
        wq: WaitQueue,
        queue: WaitQueue,
    ) -> (Arc<Self>, Arc<MemoryStream>, Arc<AtomicBool>) {
        let [guest, layer] = MemoryStream::pair([peer, peer], [wq.clone(), queue.clone()]);
        let hurried = Arc::new(AtomicBool::new(false));
        let held = Arc::new(Self {
            state: Mutex::new(State::Held {
                guest,
                writes: true,
                options: Vec::new(),
                shut: [false; 2],
            }),
            peer,
            wq,
            queue,
            hurried: hurried.clone(),
        });
        (held, layer, hurried)
    }

    /// Takes no more from the guest until the connection is open: what it wrote so far
    /// is all the layer's end has to read.
    pub(super) fn stop_writes(&self) {
        if let State::Held { guest, writes, .. } = &mut *self.state.lock().unwrap() {
            *writes = false;
            // What the guest holds back for a fuller segment is part of it.
            guest.push();
        }
    }

    /// The connection is `stream` from now on. It is given the options set and the sides
    /// shut meanwhile.
    pub(super) fn open(&self, stream: Arc<dyn BackendStream>) {
        {
            let mut state = self.state.lock().unwrap();
            if let State::Held { options, shut, .. } = &mut *state {
                // Under the lock, so an option set from now on is set after these.
                for (level, name, value) in std::mem::take(options) {
                    let _ = stream.set_option(level, name, &value);
                }
                let how = match *shut {
                    [true, true] => Some(Shutdown::Both),
                    [true, false] => Some(Shutdown::Read),
                    [false, true] => Some(Shutdown::Write),
                    [false, false] => None,
                };
                if let Some(how) = how {
                    let _ = stream.shutdown(how);
                }
                *state = State::Open(stream);
            }
        }
        self.wq.wake(PollMask::empty());
    }

    /// The stream the guest's calls go to now.
    fn stream(&self) -> Arc<dyn BackendStream> {
        match &*self.state.lock().unwrap() {
            State::Held { guest, .. } => guest.clone(),
            State::Open(stream) => stream.clone(),
        }
    }

    /// The connection, once it is open.
    fn open_stream(&self) -> Option<Arc<dyn BackendStream>> {
        match &*self.state.lock().unwrap() {
            State::Held { .. } => None,
            State::Open(stream) => Some(stream.clone()),
        }
    }

    /// Writes with `write` to the stream the guest's calls go to. A write to the
    /// connection in memory is made under the lock, so that none lands in it after
    /// [`Self::stop_writes`].
    fn write_with(
        &self,
        write: impl FnOnce(&dyn BackendStream) -> Result<usize, Errno>,
    ) -> Result<usize, Errno> {
        let state = self.state.lock().unwrap();
        match &*state {
            // A guest that was asked to wait is told so, until the connection it waits
            // for is known never to come: then its write fails as any other does.
            State::Held { guest, writes, .. }
                if !writes && guest.state() != StreamState::Closed =>
            {
                Err(Errno::EAGAIN)
            }
            State::Held { guest, .. } => write(&**guest),
            State::Open(stream) => {
                let stream = stream.clone();
                drop(state);
                write(&*stream)
            }
        }
    }
}

impl Pollable for HeldStream {
    fn poll(&self, table: Option<&mut PollTable<'_>>) -> PollMask {
        let state = self.state.lock().unwrap();
        match &*state {
            State::Held { guest, writes, .. } => {
                let mask = guest.poll(table);
                if *writes {
                    mask
                } else {
                    mask & !(PollMask::OUT | PollMask::WRNORM)
                }
            }
            State::Open(stream) => {
                let stream = stream.clone();
                drop(state);
                stream.poll(table)
            }
        }
    }
}

impl BackendStream for HeldStream {
    fn tcp_option_policy(&self) -> Option<TcpOptionPolicy> {
        self.open_stream()
            .and_then(|stream| stream.tcp_option_policy())
    }

    fn async_options(&self) -> bool {
        self.open_stream()
            .is_some_and(|stream| stream.async_options())
    }

    fn start_options(
        &self,
        options: Vec<(i32, i32, Vec<u8>)>,
        done: Box<dyn FnOnce(Result<(), Errno>) + Send>,
    ) -> Result<(), Errno> {
        match self.open_stream() {
            Some(stream) => stream.start_options(options, done),
            None => Err(Errno::EAGAIN),
        }
    }

    fn provider_local_addr(&self) -> Option<Result<SocketAddr, Errno>> {
        self.open_stream()
            .and_then(|stream| stream.provider_local_addr())
    }

    fn state(&self) -> StreamState {
        self.stream().state()
    }

    fn tcp_established(&self) -> bool {
        self.stream().tcp_established()
    }

    fn read(&self, buffer: &mut [u8], peek: bool) -> Result<usize, Errno> {
        self.stream().read(buffer, peek)
    }

    fn write(&self, data: &[u8]) -> Result<usize, Errno> {
        self.write_with(|stream| stream.write(data))
    }

    fn write_more(&self, data: &[u8], more: bool, mss: usize) -> Result<usize, Errno> {
        self.write_with(|stream| stream.write_more(data, more, mss))
    }

    // An urgent byte is not read with the rest, so it waits for the connection, and the
    // connection no longer waits for a name.
    fn write_urgent(&self, data: &[u8]) -> Result<usize, Errno> {
        let mut state = self.state.lock().unwrap();
        match &mut *state {
            // The connection will never come: the write fails as on any reset stream.
            State::Held { guest, .. } if guest.state() == StreamState::Closed => {
                guest.write_urgent(data)
            }
            State::Held { writes, .. } => {
                *writes = false;
                drop(state);
                self.hurried.store(true, Ordering::Release);
                self.queue.wake(PollMask::empty());
                Err(Errno::EAGAIN)
            }
            State::Open(stream) => {
                let stream = stream.clone();
                drop(state);
                stream.write_urgent(data)
            }
        }
    }

    fn read_urgent(&self, peek: bool) -> Result<u8, Errno> {
        self.stream().read_urgent(peek)
    }

    fn at_mark(&self) -> bool {
        self.stream().at_mark()
    }

    fn shutdown(&self, how: Shutdown) -> Result<(), Errno> {
        let mut state = self.state.lock().unwrap();
        match &mut *state {
            State::Held { guest, shut, .. } => {
                shut[0] |= matches!(how, Shutdown::Read | Shutdown::Both);
                shut[1] |= matches!(how, Shutdown::Write | Shutdown::Both);
                // The layer's end reads the end of what the guest wrote.
                guest.shutdown(how)
            }
            State::Open(stream) => {
                let stream = stream.clone();
                drop(state);
                stream.shutdown(how)
            }
        }
    }

    fn take_error(&self) -> Option<Errno> {
        self.stream().take_error()
    }

    fn peer_addr(&self) -> SocketAddr {
        self.peer
    }

    fn input_len(&self) -> usize {
        self.stream().input_len()
    }

    fn output_len(&self) -> usize {
        self.stream().output_len()
    }

    fn corked_len(&self) -> usize {
        self.stream().corked_len()
    }

    fn push(&self) {
        self.stream().push();
    }

    // Under one lock with the state, so no option is set between the connection's coming
    // and the kept options'.
    fn set_option(&self, level: i32, name: i32, value: &[u8]) -> Result<(), Errno> {
        let mut state = self.state.lock().unwrap();
        match &mut *state {
            State::Held { guest, options, .. } => {
                // How the guest's socket closes holds for the connection in memory too:
                // one that lingers for no time resets it, which gives the wait up. The
                // rest is kept for the connection to come, and how much the one in
                // memory holds stays as it is.
                if (level, name) == (SocketLevel::SOL_SOCKET.0, SocketOption::SO_LINGER.0) {
                    let _ = guest.set_option(level, name, value);
                }
                match options
                    .iter_mut()
                    .find(|set| (set.0, set.1) == (level, name))
                {
                    Some(set) => set.2 = value.to_vec(),
                    None => options.push((level, name, value.to_vec())),
                }
                Ok(())
            }
            State::Open(stream) => {
                let stream = stream.clone();
                drop(state);
                stream.set_option(level, name, value)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn peer() -> SocketAddr {
        SocketAddr::from(([192, 0, 2, 1], 443))
    }

    fn held() -> (Arc<HeldStream>, Arc<MemoryStream>, Arc<AtomicBool>) {
        HeldStream::new(peer(), WaitQueue::new(), WaitQueue::new())
    }

    /// The real connection: the end the layer opens the held stream with, and its server.
    fn real() -> [Arc<MemoryStream>; 2] {
        let any = SocketAddr::from(([0, 0, 0, 0], 0));
        MemoryStream::pair([any, any], [WaitQueue::new(), WaitQueue::new()])
    }

    fn read(stream: &dyn BackendStream) -> Result<Vec<u8>, Errno> {
        let mut buffer = [0; 64];
        let count = stream.read(&mut buffer, false)?;
        Ok(buffer[..count].to_vec())
    }

    #[test]
    fn a_held_stream_is_open_and_keeps_what_the_guest_writes() {
        let (held, end, _) = held();
        assert_eq!(held.state(), StreamState::Established);
        assert_eq!(held.peer_addr(), peer());
        assert!(held.poll(None).contains(PollMask::OUT));
        assert_eq!(read(&*held), Err(Errno::EAGAIN));
        assert_eq!(held.write(b"hello"), Ok(5));
        assert_eq!(read(&*end), Ok(b"hello".to_vec()));

        // Once its writes stop, the guest waits to write, and is not told it can.
        held.stop_writes();
        assert_eq!(held.write(b"more"), Err(Errno::EAGAIN));
        assert!(!held.poll(None).contains(PollMask::OUT));
        assert_eq!(read(&*end), Err(Errno::EAGAIN));

        // Open, its calls are the connection's.
        let [stream, server] = real();
        held.open(stream);
        assert!(held.poll(None).contains(PollMask::OUT));
        assert_eq!(held.write(b"more"), Ok(4));
        assert_eq!(read(&*server), Ok(b"more".to_vec()));
        assert_eq!(server.write(b"answer"), Ok(6));
        assert_eq!(read(&*held), Ok(b"answer".to_vec()));
        assert_eq!(held.peer_addr(), peer());
    }

    #[test]
    fn what_the_guest_held_back_is_read_when_its_writes_stop() {
        let (held, end, _) = held();
        assert_eq!(held.write_more(b"cork", true, 1460), Ok(4));
        assert_eq!(read(&*end), Err(Errno::EAGAIN));
        held.stop_writes();
        assert_eq!(read(&*end), Ok(b"cork".to_vec()));
    }

    #[test]
    fn the_connection_is_given_the_options_of_the_wait() {
        let (held, _end, _) = held();
        let linger = [1i32.to_le_bytes(), 0i32.to_le_bytes()].concat();
        let (level, name) = (SocketLevel::SOL_SOCKET.0, SocketOption::SO_LINGER.0);
        held.set_option(level, name, &linger).unwrap();
        let [stream, server] = real();
        held.open(stream);
        // An end that lingers for no time resets its connection when it closes.
        drop(held);
        assert_eq!(read(&*server), Err(Errno::ECONNRESET));
    }

    #[test]
    fn the_connection_is_shut_as_the_guest_shut_it_meanwhile() {
        let (held, end, _) = held();
        assert_eq!(held.write(b"bye"), Ok(3));
        held.shutdown(Shutdown::Write).unwrap();
        // The layer's end reads the end of what the guest wrote.
        assert_eq!(read(&*end), Ok(b"bye".to_vec()));
        assert_eq!(read(&*end), Ok(Vec::new()));

        let [stream, server] = real();
        assert_eq!(read(&*server), Err(Errno::EAGAIN));
        held.open(stream);
        assert_eq!(read(&*server), Ok(Vec::new()));
        // It still reads.
        assert_eq!(server.write(b"answer"), Ok(6));
        assert_eq!(read(&*held), Ok(b"answer".to_vec()));
    }

    #[test]
    fn an_urgent_byte_waits_for_the_connection() {
        let (held, end, hurried) = held();
        assert_eq!(held.write_urgent(b"!"), Err(Errno::EAGAIN));
        assert!(hurried.load(Ordering::Acquire));
        assert!(!held.poll(None).contains(PollMask::OUT));
        assert_eq!(read(&*end), Err(Errno::EAGAIN));
        let [stream, server] = real();
        held.open(stream);
        assert_eq!(held.write_urgent(b"!"), Ok(1));
        assert_eq!(server.read_urgent(false), Ok(b'!'));
    }

    #[test]
    fn a_guest_that_closes_ends_what_the_layer_reads() {
        let (held, end, _) = held();
        assert_eq!(held.write(b"last"), Ok(4));
        drop(held);
        assert_eq!(read(&*end), Ok(b"last".to_vec()));
        assert_eq!(read(&*end), Ok(Vec::new()));
        assert!(end.peer_closed());
    }

    #[test]
    fn a_guest_asked_to_wait_is_told_when_its_connection_never_comes() {
        // Its writes were stopped for the connection, or by an urgent byte.
        let stops: [fn(&HeldStream); 2] = [HeldStream::stop_writes, |held| {
            assert_eq!(held.write_urgent(b"!"), Err(Errno::EAGAIN));
        }];
        for stop in stops {
            let (held, end, _) = held();
            stop(&held);
            assert_eq!(held.write(b"more"), Err(Errno::EAGAIN));
            end.reset();
            // Not `EAGAIN`, which a guest that blocks in its write would wait on for ever.
            assert_eq!(held.write(b"more"), Err(Errno::ECONNRESET));
            assert!(matches!(held.write_urgent(b"!"), Err(errno) if errno != Errno::EAGAIN));
            assert_eq!(held.state(), StreamState::Closed);
        }
    }

    #[test]
    fn a_reset_reaches_the_guest_before_the_connection_opens() {
        let (held, end, _) = held();
        end.reset();
        assert_eq!(read(&*held), Err(Errno::ECONNRESET));
        assert_eq!(held.state(), StreamState::Closed);
    }
}

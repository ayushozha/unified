//! A reserved TCP factory attempt. It enters ordinary Remote state before the unlocked
//! factory call, so concurrent connect/listen/disconnect retain existing socket semantics.
//!
//! A backend that wraps another uses it the same way, for a connection it can only make
//! once something else is known (a name's address, say): it returns the pending stream
//! from `connect` and completes it with the inner backend's stream. The socket set its
//! options on the pending stream by then, so that one keeps them for the stream to come
//! ([`PendingStream::keeping_options`]).
use crate::{BackendStream, PollMask, PollTable, Pollable, Shutdown, StreamState, WaitQueue};
use std::{
    net::SocketAddr,
    sync::{Arc, Mutex},
};
use wlk_abi::Errno;
enum State {
    /// With the options kept so far, each under its level and name.
    Waiting(Vec<(i32, i32, Vec<u8>)>),
    Ready(Arc<dyn BackendStream>),
    Failed(Option<Errno>),
}
/// A stream that is `Connecting` until [`PendingStream::complete`] gives it the stream it
/// stands for, or the error it failed with.
pub struct PendingStream {
    state: Mutex<State>,
    peer: SocketAddr,
    wq: WaitQueue,
    /// Whether the options set while waiting are kept for the stream.
    keeps_options: bool,
}
impl PendingStream {
    /// `peer` is what the socket connected to; `wq` is the socket's queue, woken when the
    /// stream completes.
    pub fn new(peer: SocketAddr, wq: WaitQueue) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(State::Waiting(Vec::new())),
            peer,
            wq,
            keeps_options: false,
        })
    }
    /// As [`Self::new`], for a stream whose socket has set its options by the time the
    /// stream comes: an option set while waiting is kept, and set on the stream the wait
    /// ends with. Without this it is dropped, which suits a socket that sets its options
    /// itself once it has the stream.
    pub fn keeping_options(peer: SocketAddr, wq: WaitQueue) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(State::Waiting(Vec::new())),
            peer,
            wq,
            keeps_options: true,
        })
    }
    fn stream(&self) -> Result<Arc<dyn BackendStream>, Errno> {
        match &*self.state.lock().unwrap() {
            State::Waiting(_) => Err(Errno::EAGAIN),
            State::Ready(s) => Ok(s.clone()),
            State::Failed(e) => Err(e.unwrap_or(Errno::ECONNABORTED)),
        }
    }
    /// Ends the wait. Only the first call counts.
    pub fn complete(&self, result: Result<Arc<dyn BackendStream>, Errno>) {
        {
            let mut state = self.state.lock().unwrap();
            if let State::Waiting(options) = &mut *state {
                let options = std::mem::take(options);
                *state = match result {
                    Ok(s) => {
                        // Under the lock, so an option set from now on is set after these.
                        for (level, name, value) in options {
                            let _ = s.set_option(level, name, &value);
                        }
                        State::Ready(s)
                    }
                    Err(e) => State::Failed(Some(e)),
                };
            }
        }
        self.wq.wake(PollMask::empty());
    }
}
impl Pollable for PendingStream {
    fn poll(&self, table: Option<&mut PollTable<'_>>) -> PollMask {
        match self.stream() {
            Ok(s) => s.poll(table),
            Err(Errno::EAGAIN) => PollMask::empty(),
            Err(_) => PollMask::ERR | PollMask::HUP | PollMask::OUT,
        }
    }
}
impl BackendStream for PendingStream {
    fn tcp_option_policy(&self) -> Option<crate::TcpOptionPolicy> {
        self.stream()
            .ok()
            .and_then(|stream| stream.tcp_option_policy())
    }
    fn async_options(&self) -> bool {
        self.stream().is_ok_and(|stream| stream.async_options())
    }
    fn start_options(
        &self,
        options: Vec<(i32, i32, Vec<u8>)>,
        done: Box<dyn FnOnce(Result<(), Errno>) + Send>,
    ) -> Result<(), Errno> {
        self.stream()?.start_options(options, done)
    }
    fn provider_local_addr(&self) -> Option<Result<SocketAddr, Errno>> {
        self.stream()
            .ok()
            .and_then(|stream| stream.provider_local_addr())
    }
    fn state(&self) -> StreamState {
        match self.stream() {
            Ok(s) => s.state(),
            Err(Errno::EAGAIN) => StreamState::Connecting,
            Err(_) => StreamState::Closed,
        }
    }
    fn tcp_established(&self) -> bool {
        self.stream().is_ok_and(|s| s.tcp_established())
    }
    fn read(&self, b: &mut [u8], peek: bool) -> Result<usize, Errno> {
        self.stream()?.read(b, peek)
    }
    fn write(&self, b: &[u8]) -> Result<usize, Errno> {
        self.stream()?.write(b)
    }
    fn write_more(&self, b: &[u8], more: bool, mss: usize) -> Result<usize, Errno> {
        self.stream()?.write_more(b, more, mss)
    }
    fn write_urgent(&self, b: &[u8]) -> Result<usize, Errno> {
        self.stream()?.write_urgent(b)
    }
    fn read_urgent(&self, peek: bool) -> Result<u8, Errno> {
        self.stream()?.read_urgent(peek)
    }
    fn at_mark(&self) -> bool {
        self.stream().is_ok_and(|s| s.at_mark())
    }
    fn shutdown(&self, how: Shutdown) -> Result<(), Errno> {
        if let Ok(s) = self.stream() {
            return s.shutdown(how);
        }
        self.complete(Err(Errno::ECONNABORTED));
        Ok(())
    }
    fn take_error(&self) -> Option<Errno> {
        let mut state = self.state.lock().unwrap();
        match &mut *state {
            State::Failed(e) => e.take(),
            State::Ready(s) => {
                let s = s.clone();
                drop(state);
                s.take_error()
            }
            State::Waiting(_) => None,
        }
    }
    fn peer_addr(&self) -> SocketAddr {
        self.peer
    }
    fn input_len(&self) -> usize {
        self.stream().map_or(0, |s| s.input_len())
    }
    fn output_len(&self) -> usize {
        self.stream().map_or(0, |s| s.output_len())
    }
    fn corked_len(&self) -> usize {
        self.stream().map_or(0, |s| s.corked_len())
    }
    fn push(&self) {
        if let Ok(s) = self.stream() {
            s.push();
        }
    }
    // Under one lock with the state, so no option is set between the stream's coming and
    // the kept options'.
    fn set_option(&self, level: i32, name: i32, value: &[u8]) -> Result<(), Errno> {
        let mut state = self.state.lock().unwrap();
        match &mut *state {
            State::Waiting(_) if !self.keeps_options => Ok(()),
            State::Waiting(options) => {
                match options
                    .iter_mut()
                    .find(|set| (set.0, set.1) == (level, name))
                {
                    Some(set) => set.2 = value.to_vec(),
                    None => options.push((level, name, value.to_vec())),
                }
                Ok(())
            }
            State::Ready(s) => {
                let s = s.clone();
                drop(state);
                s.set_option(level, name, value)
            }
            State::Failed(e) => Err(e.unwrap_or(Errno::ECONNABORTED)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MemoryStream;
    use wlk_abi::{SocketLevel, SocketOption};

    /// Sets `SO_LINGER` to zero on `pending` while it waits, completes it with one end of a
    /// connection and closes it: what the other end reads says whether the option was kept,
    /// since an end that lingers for no time resets its connection when it closes.
    fn closes(pending: Arc<PendingStream>) -> Result<usize, Errno> {
        let any = SocketAddr::from(([0, 0, 0, 0], 0));
        let [stream, peer] = MemoryStream::pair([any, any], [WaitQueue::new(), WaitQueue::new()]);
        let linger = [1i32.to_le_bytes(), 0i32.to_le_bytes()].concat();
        let (level, name) = (SocketLevel::SOL_SOCKET.0, SocketOption::SO_LINGER.0);
        pending.set_option(level, name, &linger).unwrap();
        pending.complete(Ok(stream));
        drop(pending);
        peer.read(&mut [0; 8], false)
    }

    #[test]
    fn an_option_set_while_waiting_is_kept_when_asked() {
        let peer = SocketAddr::from(([192, 0, 2, 1], 80));
        let kept = PendingStream::keeping_options(peer, WaitQueue::new());
        assert_eq!(closes(kept), Err(Errno::ECONNRESET));
        let dropped = PendingStream::new(peer, WaitQueue::new());
        assert_eq!(closes(dropped), Ok(0));
    }
}

//! Opt-in, per-machine syscall and trajectory recording. Place a [`Recorder`]
//! inside [`wlk_syscalls::Layered`]. Calls capture scalar registers, **not**
//! arbitrary pointed-to memory. Attach permitted bytes with [`Recorder::step`].
//! Treat exports as sensitive. SHA-256 detects corruption, not forgery.

mod callback;
#[cfg(all(feature = "ledger", unix))]
pub mod ledger;
#[cfg(feature = "network")]
pub mod network;
mod operation;
pub use callback::{CallbackError, CallbackReplay, Divergence, Reply};
pub use operation::{Operation, Outcome};

use bincode::{BorrowDecode, Encode, config::standard, error::EncodeError};
use sha2::{Digest, Sha256};
use std::sync::Mutex;
use wlk_syscalls::{
    Caller, Layer, MaybeFuture, SysResult, Syscall, SyscallRet, Syscalls, TaskId, dispatch,
};

const MAGIC: &[u8] = b"WLKR\x01";
const DIGEST: usize = 32;

/// Both ceilings apply when recording and decoding. Bytes include header and digest.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub bytes: usize,
    pub events: u32,
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Error {
    Limit,
    Pending,
    Corrupt,
    Unsupported,
}

/// Entries and completions can interleave. `entry` is the zero-based index
/// of the corresponding Enter event. Decoded step payloads borrow the tape.
#[derive(Encode, BorrowDecode, Debug, PartialEq, Eq)]
pub enum Event<'a> {
    Enter {
        task: u32,
        operation: Operation,
        args: [u64; 6],
    },
    Exit {
        entry: u32,
        outcome: Outcome,
    },
    Step {
        task: u32,
        input: &'a [u8],
        output: &'a [u8],
        delta: &'a [u8],
    },
    HostCall {
        task: u32,
        name: &'a str,
        request_hash: [u8; 32],
    },
    HostReply {
        entry: u32,
        reply: Reply<&'a [u8]>,
    },
    #[cfg(feature = "network")]
    Socket(network::Frame<'a>),
}

struct State {
    limits: Limits,
    bytes: Vec<u8>,
    count: u32,
    pending: u32,
    failure: Option<Error>,
}

impl bincode::enc::write::Writer for State {
    fn write(&mut self, part: &[u8]) -> Result<(), EncodeError> {
        if part.len() > self.limits.bytes - DIGEST - self.bytes.len()
            || self.bytes.try_reserve(part.len()).is_err()
        {
            return Err(EncodeError::UnexpectedEnd);
        }
        self.bytes.extend_from_slice(part);
        Ok(())
    }
}

/// A full tape remains failed. No guest result is changed and partial
/// history cannot later be exported as a complete run.
pub struct Recorder(Mutex<State>);

impl Recorder {
    pub fn new(limits: Limits) -> Result<Self, Error> {
        if limits.bytes < MAGIC.len() + DIGEST {
            return Err(Error::Limit);
        }
        Ok(Self(Mutex::new(State {
            limits,
            bytes: MAGIC.to_vec(),
            count: 0,
            pending: 0,
            failure: None,
        })))
    }

    fn append(&self, event: Result<Event<'_>, Error>) -> Result<u32, Error> {
        let mut state = self.0.lock().map_err(|_| Error::Corrupt)?;
        if let Some(e) = state.failure {
            return Err(e);
        }
        let event = event.inspect_err(|e| state.failure = Some(*e))?;
        let index = state.count;
        if index >= state.limits.events
            || bincode::encode_into_writer(&event, &mut *state, standard()).is_err()
        {
            state.failure = Some(Error::Limit);
            return Err(Error::Limit);
        }
        // Reject a host operation before it can have a side effect when
        // even its shortest possible completion cannot fit. Larger replies
        // and concurrent fills still surface as an explicit AfterCall error.
        if matches!(event, Event::HostCall { .. }) {
            let end = Event::HostReply {
                entry: index,
                reply: Reply::Cancelled,
            };
            let mut size = bincode::enc::write::SizeWriter::default();
            if state.limits.events - index < 2
                || bincode::encode_into_writer(end, &mut size, standard()).is_err()
                || size.bytes_written > state.limits.bytes - DIGEST - state.bytes.len()
            {
                state.failure = Some(Error::Limit);
                return Err(Error::Limit);
            }
        }
        state.count += 1;
        match event {
            Event::Enter { .. } | Event::HostCall { .. } => state.pending += 1,
            Event::Exit { .. } | Event::HostReply { .. } => state.pending -= 1,
            #[cfg(feature = "network")]
            Event::Socket(_) => {}
            Event::Step { .. } => {}
        }
        Ok(index)
    }

    /// Append permitted application inputs, outputs and a state change.
    pub fn step(
        &self,
        task: TaskId,
        input: &[u8],
        output: &[u8],
        delta: &[u8],
    ) -> Result<(), Error> {
        self.append(Ok(Event::Step {
            task: task.0,
            input,
            output,
            delta,
        }))
        .map(|_| ())
    }

    /// Copy a consistent prefix between calls. Hash after releasing the lock.
    pub fn export(&self) -> Result<Vec<u8>, Error> {
        let mut bytes = Vec::new();
        {
            let state = self.0.lock().map_err(|_| Error::Corrupt)?;
            if let Some(e) = state.failure {
                return Err(e);
            }
            if state.pending != 0 {
                return Err(Error::Pending);
            }
            bytes
                .try_reserve_exact(state.bytes.len() + DIGEST)
                .map_err(|_| Error::Limit)?;
            bytes.extend_from_slice(&state.bytes);
        }
        bytes.extend_from_slice(&Sha256::digest(&bytes));
        Ok(bytes)
    }
}

struct Ticket<'a> {
    log: &'a Recorder,
    entry: u32,
    outcome: Outcome,
}

impl Drop for Ticket<'_> {
    fn drop(&mut self) {
        let _ = self.log.append(Ok(Event::Exit {
            entry: self.entry,
            outcome: self.outcome,
        }));
    }
}

impl<S: Syscalls> Layer<S> for Recorder {
    fn call<'a>(
        &'a self,
        caller: &'a Caller<'_>,
        call: Syscall,
        next: &'a S,
    ) -> MaybeFuture<'a, SysResult<SyscallRet>> {
        let event = Operation::of(call).map(|operation| Event::Enter {
            task: caller.task().0,
            operation,
            args: call.args(),
        });
        let Ok(entry) = self.append(event) else {
            return dispatch(next, caller, call);
        };
        let mut ticket = Ticket {
            log: self,
            entry,
            outcome: Outcome::Cancelled,
        };
        dispatch(next, caller, call).map(move |result| {
            ticket.outcome = result.into();
            drop(ticket);
            result
        })
    }
}

/// Validate the entire envelope and pairing before exposing any events.
pub fn decode(bytes: &[u8], limits: Limits) -> Result<Vec<Event<'_>>, Error> {
    if bytes.len() > limits.bytes {
        return Err(Error::Limit);
    }
    let end = bytes.len().checked_sub(DIGEST).ok_or(Error::Corrupt)?;
    let (data, hash) = bytes.split_at(end);
    let mut body = data.strip_prefix(MAGIC).ok_or(Error::Unsupported)?;
    if &Sha256::digest(data)[..] != hash {
        return Err(Error::Corrupt);
    }
    let mut events = Vec::new();
    #[derive(PartialEq, Eq)]
    enum Kind {
        Syscall,
        Host,
    }
    let mut open: Vec<Option<Kind>> = Vec::new();
    while !body.is_empty() {
        if events.len() >= limits.events as usize {
            return Err(Error::Limit);
        }
        let (event, used) = bincode::borrow_decode_from_slice::<Event, _>(body, standard())
            .map_err(|_| Error::Corrupt)?;
        let mut close = |entry: u32, kind: Kind| -> Result<(), Error> {
            match open.get_mut(entry as usize).and_then(Option::take) {
                Some(actual) if actual == kind => Ok(()),
                _ => Err(Error::Corrupt),
            }
        };
        let pending = match event {
            Event::Enter { .. } => Some(Kind::Syscall),
            Event::HostCall { .. } => Some(Kind::Host),
            Event::Exit { entry, .. } => {
                close(entry, Kind::Syscall)?;
                None
            }
            Event::HostReply { entry, .. } => {
                close(entry, Kind::Host)?;
                None
            }
            #[cfg(feature = "network")]
            Event::Socket(ref frame) => {
                frame.validate()?;
                None
            }
            Event::Step { .. } => None,
        };
        if let Event::Enter {
            operation: Operation::Linux(nr),
            args,
            ..
        } = event
            && Syscall::from_regs(nr, args).is_none()
        {
            return Err(Error::Unsupported);
        }
        open.try_reserve(1).map_err(|_| Error::Limit)?;
        events.try_reserve(1).map_err(|_| Error::Limit)?;
        open.push(pending);
        events.push(event);
        body = &body[used..];
    }
    if open.iter().any(Option::is_some) {
        return Err(Error::Corrupt);
    }
    Ok(events)
}

#[cfg(test)]
mod tests;

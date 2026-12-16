//! Record an explicitly authorized host call or replay a recorded result.
//! The caller owns argument encoding, admission policy and reply redaction.
use super::{Error, Event, Limits, Recorder, decode};
use bincode::{BorrowDecode, Encode};
use sha2::{Digest, Sha256};
use std::sync::Arc;
use wlk_syscalls::TaskId;

/// Return and exception bytes are opaque and may be empty.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Encode, BorrowDecode)]
pub enum Reply<B> {
    Value(B),
    Exception(B),
    Missing,
    Cancelled,
}

impl<B: AsRef<[u8]>> Reply<B> {
    pub fn as_bytes(&self) -> Reply<&[u8]> {
        match self {
            Self::Value(v) => Reply::Value(v.as_ref()),
            Self::Exception(e) => Reply::Exception(e.as_ref()),
            Self::Missing => Reply::Missing,
            Self::Cancelled => Reply::Cancelled,
        }
    }
}

/// Never automatically retry an `AfterCall` failure. The provider already ran.
#[derive(Debug, PartialEq, Eq)]
pub enum CallbackError {
    BeforeCall(Error),
    AfterCall { error: Error, reply: Reply<Vec<u8>> },
}

struct Pending<'a> {
    recorder: &'a Recorder,
    entry: u32,
    active: bool,
}

impl Drop for Pending<'_> {
    fn drop(&mut self) {
        if self.active {
            let _ = self.recorder.append(Ok(Event::HostReply {
                entry: self.entry,
                reply: Reply::Cancelled,
            }));
        }
    }
}

impl Recorder {
    /// Start only when polled. Request bytes are hashed before dispatch and
    /// never stored. A hash does not hide predictable values from guessing.
    pub async fn external_lookup<F>(
        &self,
        task: TaskId,
        name: &str,
        request: &[u8],
        invoke: impl FnOnce() -> F,
    ) -> Result<Reply<Vec<u8>>, CallbackError>
    where
        F: Future<Output = Reply<Vec<u8>>>,
    {
        let entry = self
            .append(Ok(Event::HostCall {
                task: task.0,
                name,
                request_hash: Sha256::digest(request).into(),
            }))
            .map_err(CallbackError::BeforeCall)?;
        let mut pending = Pending {
            recorder: self,
            entry,
            active: true,
        };
        let reply = invoke().await;
        pending.active = false;
        match self.append(Ok(Event::HostReply {
            entry,
            reply: reply.as_bytes(),
        })) {
            Ok(_) => Ok(reply),
            Err(error) => Err(CallbackError::AfterCall { error, reply }),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Divergence {
    Exhausted,
    WrongRequest,
    WrongCompletion,
    OutOfOrder,
}

/// A cursor over host events only. Clone it to branch without sharing a cursor.
/// Starts and completions are separate so overlapping calls finish in tape order.
#[derive(Clone)]
pub struct CallbackReplay<'a> {
    events: Arc<[Event<'a>]>,
    cursor: usize,
}

impl<'a> CallbackReplay<'a> {
    pub fn new(tape: &'a [u8], limits: Limits) -> Result<Self, Error> {
        Ok(Self {
            events: decode(tape, limits)?.into(),
            cursor: 0,
        })
    }

    fn next_host(&self) -> Option<(usize, &Event<'a>)> {
        self.events
            .iter()
            .enumerate()
            .skip(self.cursor)
            .find(|(_, e)| matches!(e, Event::HostCall { .. } | Event::HostReply { .. }))
    }

    /// Verify the complete request before advancing. No host function is accepted.
    pub fn start(&mut self, task: TaskId, name: &str, request: &[u8]) -> Result<u32, Divergence> {
        let (index, event) = self.next_host().ok_or(Divergence::Exhausted)?;
        let Event::HostCall {
            task: expected,
            name: tool,
            request_hash,
        } = event
        else {
            return Err(Divergence::OutOfOrder);
        };
        if *expected != task.0 || *tool != name || request_hash[..] != Sha256::digest(request)[..] {
            return Err(Divergence::WrongRequest);
        }
        self.cursor = index + 1;
        Ok(index as u32)
    }

    pub fn finish(&mut self, call: u32) -> Result<Reply<&'a [u8]>, Divergence> {
        let (index, event) = self.next_host().ok_or(Divergence::Exhausted)?;
        let Event::HostReply { entry, reply } = *event else {
            return Err(Divergence::OutOfOrder);
        };
        if entry != call {
            return Err(Divergence::WrongCompletion);
        }
        self.cursor = index + 1;
        Ok(reply)
    }

    pub fn is_finished(&self) -> bool {
        self.next_host().is_none()
    }
}

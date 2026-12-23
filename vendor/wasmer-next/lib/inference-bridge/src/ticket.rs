//! The world's side of a parked request.

use crate::{Error, dispatch::Shared, lock, wire::Choice};
use serde_json::value::RawValue;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};
use tokio::{
    sync::Notify,
    time::{Instant, timeout_at},
};

/// A function the model wants the world to run.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    /// JSON text from the model. It can be invalid.
    pub arguments: String,
}

/// A finished answer.
#[derive(Debug)]
pub struct Completion {
    /// Text not already returned by [`Ticket::next`].
    pub text: String,
    pub tool_calls: Vec<ToolCall>,
    /// The server's `logprobs` objects in order, one per chunk that had them.
    pub logprobs: Vec<Box<RawValue>>,
    pub finish_reason: String,
}

/// One HTTP call and the number of worlds still waiting on it.
#[derive(Default)]
pub(crate) struct Call {
    waiting: AtomicUsize,
    gone: Notify,
}

impl Call {
    pub fn is_abandoned(&self) -> bool {
        self.waiting.load(Ordering::Acquire) == 0
    }

    /// Resolves when a cancelled ticket was the last one waiting.
    pub async fn abandoned(&self) {
        while !self.is_abandoned() {
            self.gone.notified().await;
        }
    }
}

/// Where the answer collects until the world takes it.
#[derive(Default)]
pub(crate) struct Reply {
    state: Mutex<State>,
    changed: Notify,
}

#[derive(Default)]
struct State {
    text: String,
    tool_calls: Vec<ToolCall>,
    logprobs: Vec<Box<RawValue>>,
    bytes: usize,
    /// The world wants text before the answer is finished.
    reading: bool,
    done: Option<Result<String, Error>>,
    call: Option<Arc<Call>>,
}

impl State {
    /// Records the first outcome. Returns the call if this world was waiting on one.
    fn end(&mut self, outcome: Result<String, Error>) -> Option<Arc<Call>> {
        if self.done.is_some() {
            return None;
        }
        self.done = Some(outcome);
        let call = self.call.take()?;
        call.waiting.fetch_sub(1, Ordering::AcqRel);
        Some(call)
    }

    fn append(&mut self, choice: Choice, limit: usize) -> Result<(), Error> {
        let (content, parts) = match choice.delta {
            Some(delta) => (delta.content, delta.tool_calls.unwrap_or_default()),
            None => (choice.text, Vec::new()),
        };
        if let Some(text) = content {
            self.bytes += text.len();
            self.text.push_str(&text);
        }
        for (position, part) in parts.into_iter().enumerate() {
            let index = part.index.unwrap_or(position);
            if index == self.tool_calls.len() {
                self.bytes += size_of::<ToolCall>();
                self.tool_calls.push(ToolCall::default());
            }
            let Some(call) = self.tool_calls.get_mut(index) else {
                return Err(Error::Protocol("tool call out of order".into()));
            };
            let function = part.function;
            let (name, arguments) = function.map_or((None, None), |f| (f.name, f.arguments));
            for (field, value) in [
                (&mut call.id, part.id),
                (&mut call.name, name),
                (&mut call.arguments, arguments),
            ] {
                if let Some(value) = value {
                    self.bytes += value.len();
                    field.push_str(&value);
                }
            }
        }
        if let Some(logprobs) = choice.logprobs {
            self.bytes += logprobs.get().len();
            self.logprobs.push(logprobs);
        }
        if self.bytes > limit {
            return Err(Error::TooLarge);
        }
        Ok(())
    }

    fn clear(&mut self) {
        self.text = String::new();
        self.tool_calls = Vec::new();
        self.logprobs = Vec::new();
    }
}

impl Reply {
    pub fn is_done(&self) -> bool {
        lock(&self.state).done.is_some()
    }

    /// Joins an HTTP call. False if the world is already gone.
    pub fn attach(&self, call: &Arc<Call>) -> bool {
        let mut state = lock(&self.state);
        if state.done.is_some() {
            return false;
        }
        call.waiting.fetch_add(1, Ordering::AcqRel);
        state.call = Some(call.clone());
        true
    }

    /// Adds one chunk. An answer the world cannot use ends here with an error.
    pub fn append(&self, mut choice: Choice, limit: usize) {
        let mut state = lock(&self.state);
        if state.done.is_some() {
            return;
        }
        let finish = choice.finish_reason.take();
        if let Err(error) = state.append(choice, limit) {
            state.clear();
            state.end(Err(error));
        } else if let Some(reason) = finish {
            state.end(Ok(reason));
        }
        if state.done.is_some() || (state.reading && !state.text.is_empty()) {
            drop(state);
            self.changed.notify_one();
        }
    }

    pub fn fail(&self, error: Error) {
        lock(&self.state).end(Err(error));
        self.changed.notify_one();
    }

    fn cancel(&self, error: Error) {
        let mut state = lock(&self.state);
        state.clear();
        let call = state.end(Err(error));
        drop(state);
        if let Some(call) = call
            && call.is_abandoned()
        {
            call.gone.notify_one();
        }
    }
}

/// A parked request. Dropping it cancels the request.
#[must_use = "dropping a ticket cancels its request"]
pub struct Ticket {
    pub(crate) reply: Arc<Reply>,
    pub(crate) shared: Arc<Shared>,
    pub(crate) sequence: u64,
    pub(crate) deadline: Instant,
}

impl Ticket {
    /// The text that arrived since the last call, in order. `None` after the end.
    pub async fn next(&mut self) -> Result<Option<String>, Error> {
        loop {
            {
                let mut state = lock(&self.reply.state);
                if !state.text.is_empty() {
                    return Ok(Some(std::mem::take(&mut state.text)));
                }
                if let Some(outcome) = &state.done {
                    return outcome.clone().map(|_| None);
                }
                state.reading = true;
            }
            self.changed().await?;
        }
    }

    /// Park until the answer is complete.
    pub async fn wait(self) -> Result<Completion, Error> {
        loop {
            {
                let mut state = lock(&self.reply.state);
                state.reading = false;
                if let Some(outcome) = &state.done {
                    let finish_reason = outcome.clone()?;
                    return Ok(Completion {
                        text: std::mem::take(&mut state.text),
                        tool_calls: std::mem::take(&mut state.tool_calls),
                        logprobs: std::mem::take(&mut state.logprobs),
                        finish_reason,
                    });
                }
            }
            self.changed().await?;
        }
    }

    async fn changed(&self) -> Result<(), Error> {
        let changed = self.reply.changed.notified();
        if timeout_at(self.deadline, changed).await.is_err() {
            self.cancel(Error::Timeout);
            return Err(Error::Timeout);
        }
        Ok(())
    }

    fn cancel(&self, error: Error) {
        self.reply.cancel(error);
        self.shared.forget(self.sequence);
    }
}

impl Drop for Ticket {
    fn drop(&mut self) {
        self.cancel(Error::Closed);
    }
}

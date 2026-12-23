#![doc = include_str!("../README.md")]
#![forbid(unsafe_code)]

use std::{
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

mod dispatch;
mod request;
mod ticket;
mod wire;

pub use dispatch::Bridge;
pub use request::{Params, Request};
pub use ticket::{Completion, Ticket, ToolCall};

/// Why a world got no answer. Members of one shared call can receive the same error.
#[derive(Clone, Debug, thiserror::Error)]
pub enum Error {
    #[error("invalid bridge configuration: {0}")]
    Config(Arc<str>),
    #[error("invalid request: {0}")]
    Request(Arc<str>),
    /// The server never received the request.
    #[error("cannot reach the inference server: {0}")]
    Connect(Arc<str>),
    #[error("the inference server answered {status}: {body}")]
    Status { status: u16, body: Arc<str> },
    /// The server may have run the request, so it was not sent again.
    #[error("the answer was cut off: {0}")]
    Interrupted(Arc<str>),
    #[error("the inference server broke the protocol: {0}")]
    Protocol(Arc<str>),
    #[error("the answer is larger than max_response_bytes")]
    TooLarge,
    /// The deadline passed. The server may have run the request.
    #[error("the request timed out")]
    Timeout,
    #[error("the bridge was closed")]
    Closed,
}

/// Limits and address of one inference server.
#[derive(Clone)]
pub struct Config {
    /// Base URL including the version, such as `http://127.0.0.1:8000/v1`.
    pub url: String,
    /// Sent as a bearer token.
    pub api_key: Option<String>,
    /// Requests queued or running before `submit` waits.
    pub max_parked: usize,
    /// Prompts running on the server at once.
    pub max_in_flight: usize,
    /// Prompts in one HTTP call.
    pub max_batch: usize,
    /// Refusals (429, 503, failed connection) one request survives.
    pub max_retries: u32,
    /// Longest wait for a whole answer, counted from the end of `submit`.
    pub timeout: Duration,
    /// Largest answer kept for one world, measured as received.
    pub max_response_bytes: usize,
}

impl Config {
    pub fn new(url: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            api_key: None,
            max_parked: 65_536,
            max_in_flight: 256,
            max_batch: 32,
            max_retries: 8,
            timeout: Duration::from_secs(600),
            max_response_bytes: 4 << 20,
        }
    }
}

/// No code panics while holding these locks in a way that leaves broken state.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

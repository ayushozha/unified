//! Cooperating and competing agents, each in its own sandbox on one virtual switch.
//!
//! An [`Environment`] holds one [`World`] per agent and one for the referee, which owns the
//! shared state and is the only world that can set a reward. Worlds talk over ordinary
//! sockets, and each reaches only what a [`Grant`] names. With a seed, one world at a time
//! may send, in an order the seed fixes, so message order does not depend on the host.
//! See `README.md` for the guest protocol.

mod environment;
mod grants;
mod seat;

pub use environment::{AgentStep, Config, Environment, Step};
pub use grants::{Denial, DenialReason, Grant, Message, Transport};
pub use seat::{Fault, World};

/// The switch has a /24: the referee, then up to this many agents.
pub const MAX_AGENTS: usize = 253;
/// Where the guest library listens for messages from other worlds.
pub const SERVICE_PORT: u16 = 7000;
/// The referee's name, which no agent may take.
pub const REFEREE: &str = "referee";

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("invalid environment: {0}")]
    Config(String),
    #[error("invalid step: {0}")]
    Step(String),
    /// Without a referee there is no outcome. Reset to start again.
    #[error("the referee failed: {0}")]
    Referee(Fault),
    #[error("agent `{agent}` did not start: {fault}")]
    Start { agent: String, fault: Fault },
    #[error(transparent)]
    Sandbox(#[from] wasmer_sdk::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

//! The world: one resource with one lifecycle (`CTL-01`).
//!
//! [`WorldState`] and [`Verb`] define the states and the only legal moves
//! between them. [`WorldRecord`] is what a control API returns and a store
//! keeps: identity, state, and where the world's images are. Nothing here
//! depends on an engine; `wasmer-world-lifecycle` drives a real one.
//!
//! A driver calls [`WorldRecord::check`], does the work, and then commits it
//! with [`WorldRecord::apply`], so failed work leaves the state unchanged.
#![forbid(unsafe_code)]

mod hex;
mod record;
mod state;

pub use record::{
    ImageRef, MAX_REASON_BYTES, MAX_RECORD_BYTES, RECORD_VERSION, RecordError, Transition, WorldId,
    WorldRecord,
};
pub use state::{LifecycleError, Verb, WorldState};

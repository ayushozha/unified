//! Bounded host-side input for an episode. Queue ownership stays outside snapshots.
use crate::{Error, MAX_BATCH_SIZE, Step, World};
use crossbeam_queue::ArrayQueue;

mod timing;
pub use timing::{EventTiming, TimedEvent, TimedOutcome};

/// One operation on an episode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Reset(u64),
    Step(i32),
}

/// The client chooses the identifier. Duplicate identifiers are independent events.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Event {
    pub id: u64,
    pub command: Command,
}

/// Observable result of one committed event.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Outcome {
    Reset(i32),
    Step(Step),
}

impl Event {
    /// Run exactly one transaction. The identifier survives a guest failure.
    pub fn apply(self, world: &mut World) -> (u64, Result<Outcome, Error>) {
        let result = match self.command {
            Command::Reset(seed) => world.reset_episode(seed).map(Outcome::Reset),
            Command::Step(action) => world.step(action).map(Outcome::Step),
        };
        (self.id, result)
    }
}

/// Preallocated, nonblocking FIFO. Use a single consumer for one ordered episode.
/// Producers can share the queue via a reference or an Arc. Dropping the queue
/// discards pending work. A guest snapshot does not include the host queue.
pub struct EventQueue<T = Event>(ArrayQueue<T>);

impl EventQueue {
    /// Reserve between one and MAX_BATCH_SIZE ordinary entries.
    pub fn new(capacity: usize) -> Result<Self, Error> {
        Self::allocate(capacity)
    }

    /// Reserve the same number of timestamped entries as a plain queue.
    pub fn timed(capacity: usize) -> Result<EventQueue<TimedEvent>, Error> {
        EventQueue::allocate(capacity)
    }

    /// Consume one event without holding the queue during guest execution.
    /// Errors consume their event but leave the episode intact.
    pub fn process_next(&self, world: &mut World) -> Option<(u64, Result<Outcome, Error>)> {
        self.pop().map(|event| event.apply(world))
    }
}

impl<T> EventQueue<T> {
    fn allocate(capacity: usize) -> Result<Self, Error> {
        if !(1..=MAX_BATCH_SIZE).contains(&capacity) {
            return Err(Error::Config("event capacity outside the supported range"));
        }
        Ok(Self(ArrayQueue::new(capacity)))
    }

    /// Return the original event when full. Never evict an earlier submission.
    pub fn push(&self, event: T) -> Result<(), T> {
        self.0.push(event)
    }

    /// Transfer the next event to the caller, or return None if currently empty.
    pub fn pop(&self) -> Option<T> {
        self.0.pop()
    }
}

#[cfg(test)]
mod tests;

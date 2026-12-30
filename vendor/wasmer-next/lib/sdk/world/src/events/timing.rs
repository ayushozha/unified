use super::{Error, Event, EventQueue, Outcome, World};
use std::{
    sync::OnceLock,
    time::{Duration, Instant},
};

fn nanos(elapsed: Duration) -> u64 {
    elapsed.as_nanos().min(u128::from(u64::MAX)) as u64
}

fn now() -> u64 {
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    nanos(EPOCH.get_or_init(Instant::now).elapsed())
}

/// Retain this value across failed pushes so queue pressure counts toward latency.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TimedEvent {
    event: Event,
    arrival_ns: u64,
}

/// Times relative to one local process epoch. Equal readings are possible.
/// These are elapsed nanoseconds, not UTC or cross-process timestamps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EventTiming {
    pub arrival_ns: u64,
    pub start_ns: u64,
    pub finish_ns: u64,
}

impl EventTiming {
    pub fn wait_ns(&self) -> u64 {
        self.start_ns.saturating_sub(self.arrival_ns)
    }

    pub fn service_ns(&self) -> u64 {
        self.finish_ns.saturating_sub(self.start_ns)
    }

    pub fn elapsed_ns(&self) -> u64 {
        self.finish_ns.saturating_sub(self.arrival_ns)
    }
}

/// Both successful steps and failures carry the client's event ID and timing.
#[derive(Debug)]
pub struct TimedOutcome {
    pub id: u64,
    pub result: Result<Outcome, Error>,
    pub timing: EventTiming,
}

impl Event {
    /// Capture arrival before submission. Retries should reuse the returned value.
    pub fn timestamp(self) -> TimedEvent {
        TimedEvent {
            event: self,
            arrival_ns: now(),
        }
    }
}

impl TimedEvent {
    pub fn event(&self) -> Event {
        self.event
    }

    pub fn arrival_ns(&self) -> u64 {
        self.arrival_ns
    }

    pub fn apply(self, world: &mut World) -> TimedOutcome {
        let start_ns = now().max(self.arrival_ns);
        let (id, result) = self.event.apply(world);
        let finish_ns = now().max(start_ns);
        TimedOutcome {
            id,
            result,
            timing: EventTiming {
                arrival_ns: self.arrival_ns,
                start_ns,
                finish_ns,
            },
        }
    }
}

impl EventQueue<TimedEvent> {
    /// Return the next transaction with its full timing, even on a trap.
    pub fn process_next(&self, world: &mut World) -> Option<TimedOutcome> {
        self.pop().map(|event| event.apply(world))
    }
}

#[cfg(test)]
mod tests;

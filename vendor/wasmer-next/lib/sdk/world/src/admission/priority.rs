//! Caller-side wait queues. The lock covers selection, permit changes and wakeups.
use super::{Error, Limits, busy};
use std::{
    collections::VecDeque,
    io,
    sync::{Condvar, Mutex, MutexGuard, PoisonError},
    time::Instant,
};

/// Admission priority within one shared guard. Running guests are never preempted.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BatchPriority {
    /// FIFO within the normal queue, with bounded overtaking.
    Normal,
    /// FIFO within the urgent queue.
    Urgent,
}

#[derive(Debug, Default)]
struct Waiting {
    next: u64,
    normal: VecDeque<u64>,
    urgent: VecDeque<u64>,
    consecutive: usize,
}

impl Waiting {
    fn len(&self) -> usize {
        self.normal.len() + self.urgent.len()
    }

    fn queue(&mut self, priority: BatchPriority) -> &mut VecDeque<u64> {
        match priority {
            BatchPriority::Normal => &mut self.normal,
            BatchPriority::Urgent => &mut self.urgent,
        }
    }

    fn first(&self, burst: usize) -> Option<u64> {
        if self.normal.is_empty() || (!self.urgent.is_empty() && self.consecutive < burst) {
            self.urgent.front().copied()
        } else {
            self.normal.front().copied()
        }
    }
}

#[derive(Debug)]
pub(super) struct Queue {
    waiting: Mutex<Waiting>,
    changed: Condvar,
    capacity: usize,
    burst: usize,
}

impl Queue {
    pub(super) fn new(capacity: usize, burst: usize) -> Result<Self, Error> {
        if capacity == 0 || burst == 0 {
            return Err(Error::Config(
                "queue size and urgent burst must be positive",
            ));
        }
        Ok(Self {
            waiting: Mutex::default(),
            changed: Condvar::new(),
            capacity,
            burst,
        })
    }

    fn lock(&self) -> MutexGuard<'_, Waiting> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn len(&self) -> usize {
        self.lock().len()
    }

    pub(super) fn release(&self, limits: &Limits, lanes: usize) {
        let waiting = self.lock();
        limits.release(lanes);
        if waiting.len() != 0 {
            self.changed.notify_all();
        }
    }

    pub(super) fn acquire(
        &self,
        limits: &Limits,
        lanes: usize,
        wait: Option<(BatchPriority, Instant)>,
    ) -> Result<(), Error> {
        let mut pending = self.lock();
        if wait.is_some_and(|(_, end)| end <= Instant::now()) {
            return Err(expired());
        }
        if pending.len() == 0 && limits.try_take(lanes) {
            return Ok(());
        }
        let Some((priority, deadline)) = wait else {
            return Err(busy());
        };
        if lanes > limits.max_lanes || pending.len() >= self.capacity {
            return Err(busy());
        }
        let ticket = pending.next;
        pending.next = ticket
            .checked_add(1)
            .ok_or_else(|| Error::State("admission ticket overflow".into()))?;
        pending.queue(priority).push_back(ticket);
        loop {
            let now = Instant::now();
            if now >= deadline {
                pending.queue(priority).retain(|&id| id != ticket);
                if pending.normal.is_empty() {
                    pending.consecutive = 0;
                }
                self.changed.notify_all();
                return Err(expired());
            }
            if pending.first(self.burst) == Some(ticket) && limits.try_take(lanes) {
                pending.queue(priority).pop_front();
                pending.consecutive =
                    if priority == BatchPriority::Urgent && !pending.normal.is_empty() {
                        pending.consecutive + 1
                    } else {
                        0
                    };
                // More than one batch may now fit. Never hold the lock while
                // checking RSS, forking a world or executing a guest.
                self.changed.notify_all();
                return Ok(());
            }
            pending = self
                .changed
                .wait_timeout(pending, deadline - now)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }
}

pub(super) fn expired() -> Error {
    io::Error::new(io::ErrorKind::TimedOut, "pool admission deadline elapsed").into()
}

#[cfg(test)]
mod tests;

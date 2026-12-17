//! One sleeping timer per timed executor. Never transfer the Store to a peer.
use crate::Error;
use std::{
    sync::{Arc, Condvar, Mutex},
    thread::{Builder, JoinHandle},
    time::{Duration, Instant},
};

enum State {
    Idle,
    Running(Instant),
    Closed,
}

struct Schedule {
    request: State,
    next_check: Option<Instant>,
}

impl Schedule {
    fn needs_wake(&self, new: &State) -> bool {
        match new {
            State::Closed => true,
            State::Idle => false,
            State::Running(end) => self.next_check.is_none_or(|at| *end < at),
        }
    }
}

struct Timer {
    state: Mutex<Schedule>,
    changed: Condvar,
}

impl Timer {
    fn set(&self, new: State) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        // Several calls can finish before the timer wakes. Compare against
        // its actual scheduled check, not the previous request's cutoff.
        let wake = state.needs_wake(&new);
        state.request = new;
        if wake {
            self.changed.notify_one();
        }
    }
}

pub(super) struct Watchdog {
    timer: Arc<Timer>,
    thread: Option<JoinHandle<()>>,
}

impl Watchdog {
    #[cfg(unix)]
    pub(super) fn new(store: &wasmer::Store) -> Result<Self, Error> {
        let timer = Arc::new(Timer {
            state: Mutex::new(Schedule {
                request: State::Idle,
                next_check: None,
            }),
            changed: Condvar::new(),
        });
        let worker = timer.clone();
        let interrupt = store.interrupter();
        let thread = Builder::new()
            .name("world-deadline".into())
            .spawn(move || {
                let mut state = worker.state.lock().unwrap_or_else(|e| e.into_inner());
                loop {
                    state = match state.request {
                        State::Closed => break,
                        State::Idle => {
                            state.next_check = None;
                            worker
                                .changed
                                .wait(state)
                                .unwrap_or_else(|e| e.into_inner())
                        }
                        State::Running(end) => {
                            let mut remaining = end.saturating_duration_since(Instant::now());
                            if remaining.is_zero() {
                                // Keep the lock until the interrupt is submitted. A returning
                                // guest disarms under this lock before the Store can be reused.
                                interrupt.interrupt();
                                // A preempted caller might not have entered Wasm yet.
                                remaining = Duration::from_millis(1);
                                state.next_check = Instant::now().checked_add(remaining);
                            } else {
                                state.next_check = Some(end);
                            }
                            worker
                                .changed
                                .wait_timeout(state, remaining)
                                .unwrap_or_else(|e| e.into_inner())
                                .0
                        }
                    };
                }
            })?;
        Ok(Self {
            timer,
            thread: Some(thread),
        })
    }

    #[cfg(not(unix))]
    pub(super) fn new(_: &wasmer::Store) -> Result<Self, Error> {
        Err(Error::Config(
            "wall deadlines require native Unix interruption",
        ))
    }

    pub(super) fn arm(&self, limit: Duration, cutoff: Option<Instant>) -> Result<Armed<'_>, Error> {
        let now = Instant::now();
        let ceiling = now
            .checked_add(limit)
            .ok_or(Error::Config("deadline out of range"))?;
        let end = cutoff.map_or(ceiling, |value| value.min(ceiling));
        if end <= now {
            return Err(Error::Timeout);
        }
        self.timer.set(State::Running(end));
        Ok(Armed(&self.timer, end))
    }
}

impl Drop for Watchdog {
    fn drop(&mut self) {
        self.timer.set(State::Closed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

pub(super) struct Armed<'a>(&'a Timer, Instant);

impl Armed<'_> {
    pub(super) fn expired(&self) -> bool {
        Instant::now() >= self.1
    }
}

impl Drop for Armed<'_> {
    fn drop(&mut self) {
        self.0.set(State::Idle);
    }
}

#[test]
fn earlier_scheduled_check_covers_alternating_requests() {
    let now = Instant::now();
    let first = now + Duration::from_millis(50);
    let later = now + Duration::from_secs(1);
    let schedule = Schedule {
        request: State::Idle,
        next_check: Some(first),
    };
    assert!(!schedule.needs_wake(&State::Running(later)));
    assert!(!schedule.needs_wake(&State::Running(first)));
    assert!(schedule.needs_wake(&State::Running(now)));
    assert!(!schedule.needs_wake(&State::Idle));
    assert!(schedule.needs_wake(&State::Closed));
    let asleep = Schedule {
        request: State::Idle,
        next_check: None,
    };
    assert!(asleep.needs_wake(&State::Running(later)));
}

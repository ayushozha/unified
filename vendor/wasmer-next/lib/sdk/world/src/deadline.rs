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
    Cancelled(Instant),
    Closed,
}

struct Timer {
    state: Mutex<State>,
    changed: Condvar,
}

impl Timer {
    fn set(&self, new: State) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        // A disarmed worker may still be sleeping until its previous cutoff.
        // Wake it if the new cutoff moves earlier. An earlier check can stand.
        let wake = match (&*state, &new) {
            (_, State::Closed) | (State::Idle, State::Running(_)) => true,
            (State::Cancelled(old), State::Running(next)) => next < old,
            _ => false,
        };
        *state = new;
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
            state: Mutex::new(State::Idle),
            changed: Condvar::new(),
        });
        let worker = timer.clone();
        let interrupt = store.interrupter();
        let thread = Builder::new()
            .name("world-deadline".into())
            .spawn(move || {
                let mut state = worker.state.lock().unwrap_or_else(|e| e.into_inner());
                loop {
                    state = match *state {
                        State::Closed => break,
                        State::Idle | State::Cancelled(_) => {
                            *state = State::Idle;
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
        self.0.set(State::Cancelled(self.1));
    }
}

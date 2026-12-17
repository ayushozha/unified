use super::{Error, World};
use std::sync::{Arc, Mutex, MutexGuard};

/// Host-owned spending shared by all attached worlds and their descendants.
/// Neither a guest checkpoint nor an episode reset carries any credits.
#[derive(Clone)]
pub struct AgentBudget(Arc<Mutex<Balance>>);

pub(super) struct Balance {
    pub fuel: u64,
    pub calls: u64,
}

impl AgentBudget {
    /// Create an independent ledger. Zero means that no work can be admitted.
    pub fn new(fuel: u64, calls: u64) -> Self {
        Self(Arc::new(Mutex::new(Balance { fuel, calls })))
    }

    pub(super) fn lock(&self) -> Result<MutexGuard<'_, Balance>, Error> {
        self.0
            .lock()
            .map_err(|_| Error::Budget("ledger unavailable"))
    }

    // A previous guest can hold this lock throughout its call. Do not block
    // a request that carries its own deadline behind an unrelated job.
    pub(super) fn try_lock(&self) -> Result<MutexGuard<'_, Balance>, Error> {
        use std::sync::TryLockError;
        self.0.try_lock().map_err(|error| match error {
            TryLockError::WouldBlock => std::io::Error::from(std::io::ErrorKind::WouldBlock).into(),
            TryLockError::Poisoned(_) => Error::Budget("ledger unavailable"),
        })
    }

    /// Remaining instruction allowance and guest calls, in that order.
    pub fn remaining(&self) -> Result<(u64, u64), Error> {
        let balance = self.lock()?;
        Ok((balance.fuel, balance.calls))
    }
}

impl World {
    /// Charge each guest invocation, including seeded resets. Cannot be replaced.
    pub fn attach_budget(&mut self, budget: AgentBudget) -> Result<(), Error> {
        if self.budget.is_some() {
            return Err(Error::Config("world already has an agent budget"));
        }
        self.budget = Some(budget);
        Ok(())
    }
}

#[cfg(all(test, unix))]
#[test]
fn busy_budget_declines_call_until_without_charging() -> Result<(), Error> {
    use std::{
        io::ErrorKind,
        time::{Duration, Instant},
    };
    let mut world = World::builder(include_bytes!("../tests/fixtures/counter.wat").as_slice())
        .timeout(Duration::from_secs(2))
        .create()?;
    let budget = AgentBudget::new(10_000, 2);
    world.attach_budget(budget.clone())?;
    let held = budget.lock()?;
    let result = world.call_until("spin", &[], Instant::now() + Duration::from_secs(2));
    assert!(matches!(result,Err(Error::Io(e)) if e.kind() == ErrorKind::WouldBlock));
    drop(held);
    assert_eq!(budget.remaining()?, (10_000, 2));
    Ok(())
}

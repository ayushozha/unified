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

//! Metered turns for trusted benchmarks in one pre-booted Python world.
//! Only bytes cross the boundary. A faulted world is never issued again.
use super::{MultiInstanceWorldSnapshot, PooledPythonWorld, RuntimeError, ThreadWorldPool};
use std::ffi::CStr;

struct PythonTemplate {
    pool: ThreadWorldPool,
    world: PooledPythonWorld,
    baseline: MultiInstanceWorldSnapshot,
    handler: &'static CStr,
    ready: bool,
}

struct Turn<'a> {
    lane: &'a mut PythonTemplate,
    failed: bool,
}

impl PythonTemplate {
    fn capture(
        mut pool: ThreadWorldPool,
        mut world: PooledPythonWorld,
        handler: &'static CStr,
    ) -> Result<Self, RuntimeError> {
        // Store::set_fuel alone also succeeds for an unmetered module.
        pool.store.set_fuel(i64::MAX as u64);
        let (rc, _) = pool.try_exec_python(&mut world, "pass")?;
        if rc != 0 || pool.store.consumed_fuel() == 0 {
            return Err(RuntimeError::new("a metered Python image is required"));
        }
        let baseline = pool.snapshot_multi_instance(&world);
        Ok(Self {
            pool,
            world,
            baseline,
            handler,
            ready: true,
        })
    }

    fn turn<T>(
        &mut self,
        fuel: u64,
        run: impl FnOnce(&mut Turn<'_>) -> Result<T, RuntimeError>,
    ) -> Result<T, RuntimeError> {
        if !self.ready || fuel == 0 {
            return Err(RuntimeError::new("invalid Python lane or fuel budget"));
        }
        // Leave the lane poisoned on traps, error returns, and unwinding,
        // including panics during the group restore.
        self.ready = false;
        self.pool.store.set_fuel(fuel);
        let mut turn = Turn {
            lane: self,
            failed: false,
        };
        let result = run(&mut turn)?;
        if turn.failed {
            return Err(RuntimeError::new("failed Python turn"));
        }
        self.pool
            .rewind_multi_instance(&mut self.world, &self.baseline);
        self.ready = true;
        Ok(result)
    }
}

impl Turn<'_> {
    fn feed(&mut self, input: &[u8], output: &mut [u8]) -> Result<usize, RuntimeError> {
        if self.failed {
            return Err(RuntimeError::new("failed Python turn"));
        }
        // The callback can catch a panic or ignore a Result. Both must
        // prevent further calls, even within this same turn.
        self.failed = true;
        let n =
            self.lane
                .pool
                .call_bytes(&mut self.lane.world, self.lane.handler, input, output)?;
        self.failed = false;
        Ok(n)
    }
}

#[cfg(test)]
mod tests;

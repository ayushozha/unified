use super::{BatchPriority, Error, PoolAdmission, Snapshot, Step, World};
use rayon::{ThreadPool, ThreadPoolBuilder, prelude::*};
use std::time::Instant;

mod placement;
pub use placement::WorkerPlacement;

/// Maximum number of independent environments in one pool.
pub const MAX_BATCH_SIZE: usize = 65_536;

/// A fixed number of independent environments on a bounded, persistent worker pool.
/// A failed operation preserves every lane. Results and failures follow input order.
pub struct Pool {
    worlds: Vec<World>,
    workers: ThreadPool,
    admission: Option<PoolAdmission>,
}

impl Pool {
    /// Fork the template at its current episode position. The template is unaffected.
    pub fn new(template: &World, size: usize, workers: Option<usize>) -> Result<Self, Error> {
        Self::build(template, size, workers, None, None)
    }

    /// Enforce a shared limit before pool construction and each operation.
    /// Saturation returns an I/O error of kind `WouldBlock` without waiting.
    pub fn with_admission(
        template: &World,
        size: usize,
        workers: Option<usize>,
        admission: PoolAdmission,
    ) -> Result<Self, Error> {
        Self::build(template, size, workers, Some(admission), None)
    }

    /// Create one dedicated worker thread per entry. Apply and verify each
    /// request before forking any worlds. Failure drops the new pool and
    /// releases the optional admission reservation without changing the caller.
    /// Linux CPU masks do not exclude other processes from those CPUs.
    pub fn with_placement(
        template: &World,
        size: usize,
        placements: &[WorkerPlacement],
        admission: Option<PoolAdmission>,
    ) -> Result<Self, Error> {
        Self::build(
            template,
            size,
            Some(placements.len()),
            admission,
            Some(placements),
        )
    }

    fn build(
        template: &World,
        size: usize,
        workers: Option<usize>,
        admission: Option<PoolAdmission>,
        placements: Option<&[WorkerPlacement]>,
    ) -> Result<Self, Error> {
        if !(1..=MAX_BATCH_SIZE).contains(&size) {
            return Err(Error::Config("batch size outside the supported range"));
        }
        // A shared quota must admit lanes in input order, including the last credit.
        let max = if template.budget.is_some() {
            1
        } else {
            size.min(std::thread::available_parallelism().map_or(1, usize::from))
        };
        let count = workers.unwrap_or(max);
        if !(1..=max).contains(&count) {
            return Err(Error::Config(
                "workers must fit the batch, host and shared budget",
            ));
        }
        let reservation = admission.as_ref().map(|a| a.reserve(size)).transpose()?;
        let workers = ThreadPoolBuilder::new()
            .num_threads(count)
            .build()
            .map_err(|e| Error::State(e.to_string()))?;
        if let Some(placements) = placements {
            placement::configure(&workers, placements)?;
        }
        let worlds = (0..size).map(|_| template.fork()).collect();
        drop(reservation);
        Ok(Self {
            workers,
            admission,
            worlds,
        })
    }

    /// Fixed number of lanes in each call.
    pub fn size(&self) -> usize {
        self.worlds.len()
    }

    /// Handles to every lane's committed state, in input order.
    pub fn snapshots(&self) -> Vec<Snapshot> {
        self.worlds.iter().map(World::snapshot).collect()
    }

    /// Number of threads available to this pool.
    pub fn workers(&self) -> usize {
        self.workers.current_num_threads()
    }

    fn apply<I: Sync, O: Send>(
        &mut self,
        inputs: &[I],
        wait: Option<(BatchPriority, Instant)>,
        operation: impl Fn(&mut World, &I) -> Result<O, Error> + Sync,
    ) -> Result<Vec<O>, Error> {
        if inputs.len() != self.size() {
            return Err(Error::Config("expected one input per environment"));
        }
        let _reservation = match &self.admission {
            Some(a) => Some(a.admit(inputs.len(), wait)?),
            None if wait.is_some() => return Err(Error::Config("pool admission not configured")),
            None => None,
        };
        // Indexed collection preserves ordering even when multiple lanes fail.
        let stage = |(lane, (world, input)): (usize, (&World, &I))| {
            let mut next = world.fork();
            operation(&mut next, input)
                .map(|output| (next, output))
                .map_err(|cause| Error::Batch {
                    lane,
                    source: Box::new(cause),
                })
        };
        let staged: Vec<_> = self.workers.install(|| {
            if self.workers() == 1 {
                self.worlds
                    .iter()
                    .zip(inputs)
                    .enumerate()
                    .map(stage)
                    .collect()
            } else {
                self.worlds
                    .par_iter()
                    .zip(inputs)
                    .enumerate()
                    .map(stage)
                    .collect()
            }
        });
        let (worlds, outputs) = staged
            .into_iter()
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .unzip();
        self.worlds = worlds;
        Ok(outputs)
    }

    /// Perform exactly one transition per environment.
    pub fn step_batch(&mut self, actions: &[i32]) -> Result<Vec<Step>, Error> {
        self.apply(actions, None, |world, action| world.step(*action))
    }

    /// Block the caller until the entire batch is admitted or its wait
    /// deadline passes. Requires a shared `PoolAdmission::with_priority`.
    /// Once admitted, guest execution uses its separate fuel and time limits.
    pub fn step_batch_queued(
        &mut self,
        actions: &[i32],
        priority: BatchPriority,
        admit_by: Instant,
    ) -> Result<Vec<Step>, Error> {
        self.apply(actions, Some((priority, admit_by)), |world, action| {
            world.step(*action)
        })
    }

    /// Reset seeded lanes. A missing seed leaves a lane untouched and returns None.
    pub fn reset_batch(&mut self, seeds: &[Option<u64>]) -> Result<Vec<Option<i32>>, Error> {
        self.apply(seeds, None, |world, seed| {
            seed.map(|s| world.reset_episode(s)).transpose()
        })
    }
}

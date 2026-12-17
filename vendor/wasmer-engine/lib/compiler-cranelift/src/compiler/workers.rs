//! Live compilers with the same thread count can share a Rayon queue.
//! Scratch buffers, callbacks and translated code remain local to each job.
use super::{CompileError, CraneliftCompiler};
use rayon::{ThreadPool, ThreadPoolBuilder};
use std::{
    collections::HashMap,
    num::NonZeroUsize,
    sync::{Arc, LazyLock, Mutex, Weak},
};

#[derive(Default)]
struct WorkerPools(Mutex<HashMap<NonZeroUsize, Weak<ThreadPool>>>);

impl WorkerPools {
    fn acquire(&self, width: NonZeroUsize) -> Result<Arc<ThreadPool>, CompileError> {
        let mut pools = self.0.lock().unwrap_or_else(|err| err.into_inner());
        if let Some(pool) = pools.get(&width).and_then(Weak::upgrade) {
            return Ok(pool);
        }
        // Serialize construction only. No guest code or job callbacks run here.
        pools.retain(|_, pool| pool.strong_count() != 0);
        let pool = ThreadPoolBuilder::new()
            .num_threads(width.get())
            .build()
            .map_err(|err| {
                CompileError::Resource(format!("cannot start compiler workers: {err}"))
            })?;
        let pool = Arc::new(pool);
        pools.insert(width, Arc::downgrade(&pool));
        Ok(pool)
    }
}

impl CraneliftCompiler {
    pub(super) fn worker_pool(&self) -> Result<&ThreadPool, CompileError> {
        static POOLS: LazyLock<WorkerPools> = LazyLock::new(WorkerPools::default);
        if let Some(pool) = self.workers.get() {
            return Ok(pool);
        }
        // A transient OS error must leave this compiler free to try again.
        let pool = POOLS.acquire(self.config.num_threads)?;
        Ok(self.workers.get_or_init(|| pool))
    }
}

#[cfg(test)]
mod tests;

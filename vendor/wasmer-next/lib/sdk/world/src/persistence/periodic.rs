//! Checkpoint an exclusive episode runner at committed step boundaries.

use crate::{Error, Step, World};
use std::{
    num::NonZeroU64,
    path::{Path, PathBuf, absolute},
};

/// One writer to a trusted, branch-specific file. Dropping the handle stops
/// automatic saves and leaves the last successful checkpoint on disk.
pub struct Checkpointed<'a> {
    world: &'a mut World,
    interval: NonZeroU64,
    path: PathBuf,
}

impl World {
    /// Save every Nth episode turn and every terminating or truncated turn.
    /// The interval is relative to the episode start, including after restore.
    /// Use a separate path for each concurrent runner. Existing files are replaced.
    pub fn checkpoint_every(
        &mut self,
        turns: u64,
        path: impl AsRef<Path>,
    ) -> Result<Checkpointed<'_>, Error> {
        let interval =
            NonZeroU64::new(turns).ok_or(Error::Config("checkpoint interval must be positive"))?;
        let path = path.as_ref();
        if path.file_name().is_none() {
            return Err(Error::Config("checkpoint path must name a file"));
        }
        Ok(Checkpointed {
            world: self,
            interval,
            path: absolute(path)?,
        })
    }
}

impl Checkpointed<'_> {
    /// Publish the step only after any required save succeeds. Guest work
    /// is still charged to the original budget if the file write fails.
    pub fn step(&mut self, action: i32) -> Result<Step, Error> {
        let mut next = self.world.fork();
        let result = next.step(action)?;
        if result.number.is_multiple_of(self.interval.get())
            || result.terminated
            || result.truncated
        {
            next.save(&self.path)?;
        }
        *self.world = next;
        Ok(result)
    }

    /// Save the current position now, for example before a host tool call.
    /// Does not reset the interval or perform the external action.
    pub fn flush(&self) -> Result<(), Error> {
        self.world.save(&self.path)
    }
}

#[cfg(test)]
mod tests;

#[cfg(all(test, target_os = "macos"))]
mod measure;

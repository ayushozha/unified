//! A single owner moves between an active world and a temporary checkpoint.

use crate::{AgentBudget, Error, Program, World};
use std::{fmt, path::Path};
use tempfile::TempPath;

/// The original owner is still usable when a suspend or resume fails.
#[derive(thiserror::Error)]
#[error("{error}")]
pub struct TransitionError<T> {
    /// Reason the transition could not complete.
    #[source]
    pub error: Error,
    /// The unchanged world or suspended handle. Retry or drop it explicitly.
    pub state: T,
}

impl<T> fmt::Debug for TransitionError<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TransitionError")
            .field("error", &self.error)
            .finish_non_exhaustive()
    }
}

/// A single-use local checkpoint with the original program and spending ledger.
/// Dropping the handle discards the checkpoint. Use [`World::save`] for durable files.
pub struct SuspendedWorld {
    program: Program,
    budget: Option<AgentBudget>,
    file: TempPath,
    digest: [u8; 32],
}

impl World {
    /// Move this branch to a compressed file in a trusted, private directory.
    /// The directory must remain available until the handle is resumed or dropped.
    /// Siblings and retained snapshots continue to own their memory.
    pub fn suspend(
        self,
        directory: impl AsRef<Path>,
    ) -> Result<SuspendedWorld, TransitionError<Self>> {
        match self.stage_checkpoint(directory.as_ref()) {
            Ok((file, digest)) => Ok(SuspendedWorld {
                program: self.program,
                budget: self.budget,
                file: file.into_temp_path(),
                digest,
            }),
            Err(error) => Err(TransitionError { error, state: self }),
        }
    }
}

impl SuspendedWorld {
    /// Recover this branch once. A failed read or identity check returns the handle.
    pub fn resume(self) -> Result<World, TransitionError<Self>> {
        let mut world = self.program.create();
        if let Err(error) = world.restore_checked(&self.file, Some(self.digest)) {
            return Err(TransitionError { error, state: self });
        }
        world.budget = self.budget;
        Ok(world)
    }
}

#[cfg(test)]
mod tests;

#[cfg(all(test, target_os = "macos"))]
mod measure;

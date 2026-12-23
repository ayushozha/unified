//! Drives a real engine world through the shared world lifecycle (`CTL-01`).
//!
//! [`World`] pairs a [`WorldRecord`] with the engine's [`WorldSlot`]. Each
//! method checks the state machine, makes the matching engine call, and
//! commits the transition only if the call succeeded.
//!
//! Unix only, because the engine's hibernation is.
#![cfg(unix)]
#![forbid(unsafe_code)]

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use wasmer::{
    CheckpointCompression, Engine, HibernateOptions, HibernationError, WakeOptions,
    WorldCheckpointArchive, WorldExecutor, WorldSlot,
};
pub use wlk_world_lifecycle as lifecycle;
use wlk_world_lifecycle::{ImageRef, LifecycleError, Transition, Verb, WorldId, WorldRecord};

const CHECKPOINT_EXTENSION: &str = "wchk";
const HIBERNATION_EXTENSION: &str = "whib";

/// Why an operation failed. The world keeps the state it had.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Lifecycle(#[from] LifecycleError),
    #[error("engine: {0}")]
    Engine(String),
    #[error(transparent)]
    Hibernation(#[from] HibernationError),
    #[error("world image: {0}")]
    Io(#[from] io::Error),
    /// The live state is not in this process. If its owner is gone, apply
    /// [`Transition::Fail`] to the record first.
    #[error("world {0} has live state that this process does not hold")]
    NotHeld(WorldId),
}

/// What the worlds of one host share: the engine, and a private directory for
/// their images. File names come from world ids, so ids must be unique in it.
pub struct WorldHost {
    engine: Engine,
    images: PathBuf,
}

impl WorldHost {
    pub fn new(engine: Engine, images: impl Into<PathBuf>) -> Arc<Self> {
        Arc::new(Self {
            engine,
            images: images.into(),
        })
    }

    fn path(&self, id: WorldId, extension: &str) -> PathBuf {
        self.images.join(id.to_string()).with_extension(extension)
    }
}

/// One world. `context` is opaque embedder state that travels with it.
pub struct World {
    host: Arc<WorldHost>,
    record: WorldRecord,
    /// Present exactly while the state is `Ready` or `Running`. During a run
    /// it is still the state from before the run.
    slot: Option<WorldSlot<Vec<u8>>>,
}

impl World {
    /// Create a world from the current state of `executor`.
    pub fn create(
        host: &Arc<WorldHost>,
        id: WorldId,
        executor: &WorldExecutor,
        context: Vec<u8>,
    ) -> Result<Self, Error> {
        Ok(Self {
            host: Arc::clone(host),
            record: WorldRecord::new(id),
            slot: Some(executor.checkpoint_slot(context).map_err(Error::Engine)?),
        })
    }

    /// Take over a stored world that has no live state: hibernated, failed or
    /// deleted. The caller must be its only owner.
    pub fn open(host: &Arc<WorldHost>, record: WorldRecord) -> Result<Self, Error> {
        use lifecycle::WorldState::{Migrating, Ready, Running};
        if matches!(record.state(), Ready | Running | Migrating) {
            return Err(Error::NotHeld(record.id()));
        }
        Ok(Self {
            host: Arc::clone(host),
            record,
            slot: None,
        })
    }

    /// The record to store after each operation. Until it is stored, a crash
    /// loses the operation: [`World::hibernate`] has already released the
    /// memory, and the older record does not name the new image.
    pub fn record(&self) -> &WorldRecord {
        &self.record
    }

    /// The embedder context, while the world is in memory.
    pub fn context(&self) -> Option<&[u8]> {
        self.slot.as_ref().map(|slot| slot.context().as_slice())
    }

    fn slot(&self) -> Result<&WorldSlot<Vec<u8>>, Error> {
        self.slot.as_ref().ok_or(Error::NotHeld(self.record.id()))
    }

    /// Mount the world on `executor` and start a run. The executor must hold
    /// the same modules as the one the world came from.
    pub fn run<'a>(&'a mut self, executor: &'a mut WorldExecutor) -> Result<Run<'a>, Error> {
        self.record.check(Verb::Run)?;
        let slot = self.slot()?;
        executor.mount_slot(slot).map_err(Error::Engine)?;
        let context = slot.context().clone();
        self.record.apply(Transition::Run)?;
        Ok(Run {
            world: self,
            executor,
            context,
        })
    }

    /// Start an independent child. It shares unchanged memory with this world.
    pub fn fork(&self, child: WorldId) -> Result<Self, Error> {
        let record = self.record.fork(child)?;
        let slot = self.slot()?;
        Ok(Self {
            host: Arc::clone(&self.host),
            record,
            slot: Some(slot.share_snapshot_with(slot.context().clone())),
        })
    }

    /// Write a durable checkpoint, replacing the previous one.
    pub fn checkpoint(&mut self) -> Result<(), Error> {
        self.record.check(Verb::Checkpoint)?;
        let archive = self
            .slot()?
            .save_checkpoint(
                &self.host.engine,
                CheckpointCompression::Lz4Fast,
                |context| Ok(context.clone()),
            )
            .map_err(Error::Engine)?;
        let path = self.host.path(self.record.id(), CHECKPOINT_EXTENSION);
        replace_file(&path, archive.as_bytes())?;
        let image = image_ref(&path, archive.header().world_state_digest)?;
        Ok(self.record.apply(Transition::Checkpoint(image))?)
    }

    /// Go back to the last checkpoint. Also recovers a failed world.
    pub fn restore(&mut self) -> Result<(), Error> {
        self.record.check(Verb::Restore)?;
        let image = self
            .record
            .checkpoint()
            .ok_or(LifecycleError::NoCheckpoint)?;
        let archive =
            WorldCheckpointArchive::load_from_file(&image.location).map_err(Error::Engine)?;
        if archive.header().world_state_digest != image.digest {
            return Err(Error::Engine("checkpoint file holds another state".into()));
        }
        let slot = archive
            .restore(&self.host.engine, None, |context| Ok(context.to_vec()))
            .map_err(Error::Engine)?;
        self.record.apply(Transition::Restore)?;
        self.slot = Some(slot);
        Ok(())
    }

    /// Move the world to disk and release its memory.
    pub fn hibernate(&mut self) -> Result<(), Error> {
        self.record.check(Verb::Hibernate)?;
        let path = self.host.path(self.record.id(), HIBERNATION_EXTENSION);
        let receipt = self.slot()?.hibernate_to_file(
            &self.host.engine,
            &path,
            HibernateOptions::default(),
            |context| Ok(context.clone()),
        )?;
        let image = image_ref(&path, receipt.world_state_digest)?;
        self.record.apply(Transition::Hibernate(image))?;
        self.slot = None;
        Ok(())
    }

    /// Bring a hibernated world back. Its memory loads from disk on demand.
    pub fn wake(&mut self) -> Result<(), Error> {
        self.record.check(Verb::Wake)?;
        let image = self
            .record
            .image()
            .ok_or(Error::NotHeld(self.record.id()))?;
        let options = WakeOptions {
            expected_world_state_digest: Some(image.digest),
            ..WakeOptions::default()
        };
        let slot =
            WorldSlot::wake_from_file(&self.host.engine, &image.location, &options, |context| {
                Ok(context.to_vec())
            })?;
        self.record.apply(Transition::Wake)?;
        self.slot = Some(slot);
        Ok(())
    }

    /// Report that the world can no longer be used as it is.
    pub fn fail(&mut self, reason: impl Into<String>) -> Result<(), Error> {
        self.record.apply(Transition::Fail(reason.into()))?;
        self.slot = None;
        Ok(())
    }

    /// Release the world's memory and remove its images from the host's
    /// directory. Safe to repeat after an error. Forks are not affected.
    pub fn delete(&mut self) -> Result<(), Error> {
        self.record.check(Verb::Delete)?;
        for extension in [CHECKPOINT_EXTENSION, HIBERNATION_EXTENSION] {
            match fs::remove_file(self.host.path(self.record.id(), extension)) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error.into()),
                _ => {}
            }
        }
        self.record.apply(Transition::Delete)?;
        self.slot = None;
        Ok(())
    }
}

/// A world mounted on an executor. [`Run::pause`] keeps what the guest did.
/// Dropping the run instead, after a trap for example, discards it, and the
/// world is `Ready` in the state it had before.
pub struct Run<'a> {
    world: &'a mut World,
    executor: &'a mut WorldExecutor,
    context: Vec<u8>,
}

impl Run<'_> {
    /// The executor to call the guest through.
    pub fn executor(&mut self) -> &mut WorldExecutor {
        self.executor
    }

    /// The embedder context, kept with the world by [`Run::pause`].
    pub fn context_mut(&mut self) -> &mut Vec<u8> {
        &mut self.context
    }

    /// The record to store while the guest runs.
    pub fn record(&self) -> &WorldRecord {
        &self.world.record
    }

    /// End the run and keep its result. On error the run is discarded.
    pub fn pause(mut self) -> Result<(), Error> {
        let slot = self
            .executor
            .checkpoint_slot(std::mem::take(&mut self.context))
            .map_err(Error::Engine)?;
        self.world.slot = Some(slot);
        // Dropping `self` now ends the run.
        Ok(())
    }
}

impl Drop for Run<'_> {
    fn drop(&mut self) {
        // A run borrows its world, so the state is still `Running` and this
        // transition is always legal.
        let ended = self.world.record.apply(Transition::Pause);
        debug_assert!(ended.is_ok());
    }
}

fn image_ref(path: &Path, digest: [u8; 32]) -> Result<ImageRef, Error> {
    let location = path
        .to_str()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "image path is not UTF-8"))?
        .to_owned();
    Ok(ImageRef { location, digest })
}

/// Replace `path` so that a crash leaves the old file or the new one, whole.
/// `WorldCheckpointArchive::save_to_file` writes in place, so it is not used.
fn replace_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let directory = path.parent().unwrap_or(Path::new("."));
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    file.persist(path).map_err(|error| error.error)?;
    File::open(directory)?.sync_all()
}

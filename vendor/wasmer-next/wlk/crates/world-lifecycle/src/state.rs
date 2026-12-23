use serde::{Deserialize, Serialize};
use std::fmt;

/// Where a world is in its life. A world is in exactly one state.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorldState {
    /// At rest in memory. The only state that can be run, checkpointed,
    /// forked or hibernated.
    Ready,
    /// Mounted on an executor. Guest code may be changing it.
    Running,
    /// Held only by its hibernation image; no process memory.
    Hibernated,
    /// Its image is moving to another host.
    Migrating,
    /// Its live state is lost. A checkpoint, if there is one, still works.
    Failed,
    /// Gone. No verb leaves this state.
    Deleted,
}

/// An operation on an existing world. Creating one is [`crate::WorldRecord::new`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Verb {
    Run,
    /// End a run and keep its result.
    Pause,
    Checkpoint,
    /// Start a child from this world, which itself does not change.
    Fork,
    Hibernate,
    Wake,
    /// Go back to the last checkpoint.
    Restore,
    Migrate,
    CompleteMigration,
    /// Report that the live state is lost, for example because its host died.
    Fail,
    Delete,
}

impl WorldState {
    pub const ALL: [Self; 6] = [
        Self::Ready,
        Self::Running,
        Self::Hibernated,
        Self::Migrating,
        Self::Failed,
        Self::Deleted,
    ];

    /// The state `verb` leads to, or an error if it is not legal here.
    /// This is the whole state machine.
    pub fn next(self, verb: Verb) -> Result<Self, LifecycleError> {
        use WorldState::*;
        match (self, verb) {
            (Ready, Verb::Run) => Ok(Running),
            (Running, Verb::Pause) => Ok(Ready),
            (Ready, Verb::Checkpoint | Verb::Fork) => Ok(Ready),
            (Ready, Verb::Hibernate) => Ok(Hibernated),
            (Hibernated, Verb::Wake) => Ok(Ready),
            (Ready | Failed, Verb::Restore) => Ok(Ready),
            (Hibernated, Verb::Migrate) => Ok(Migrating),
            (Migrating, Verb::CompleteMigration) => Ok(Hibernated),
            (Ready | Running | Hibernated | Migrating, Verb::Fail) => Ok(Failed),
            (Ready | Hibernated | Failed, Verb::Delete) => Ok(Deleted),
            (from, verb) => Err(LifecycleError::Illegal { verb, from }),
        }
    }
}

impl Verb {
    pub const ALL: [Self; 11] = [
        Self::Run,
        Self::Pause,
        Self::Checkpoint,
        Self::Fork,
        Self::Hibernate,
        Self::Wake,
        Self::Restore,
        Self::Migrate,
        Self::CompleteMigration,
        Self::Fail,
        Self::Delete,
    ];

    /// Whether the engine can do this today. Nothing moves a world between
    /// hosts yet, so records refuse the two migration verbs.
    pub fn is_implemented(self) -> bool {
        !matches!(self, Self::Migrate | Self::CompleteMigration)
    }
}

impl fmt::Display for WorldState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Ready => "ready",
            Self::Running => "running",
            Self::Hibernated => "hibernated",
            Self::Migrating => "migrating",
            Self::Failed => "failed",
            Self::Deleted => "deleted",
        })
    }
}

impl fmt::Display for Verb {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Run => "run",
            Self::Pause => "pause",
            Self::Checkpoint => "checkpoint",
            Self::Fork => "fork",
            Self::Hibernate => "hibernate",
            Self::Wake => "wake",
            Self::Restore => "restore",
            Self::Migrate => "migrate",
            Self::CompleteMigration => "complete the migration of",
            Self::Fail => "fail",
            Self::Delete => "delete",
        })
    }
}

/// Why a transition was refused. The world is unchanged.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum LifecycleError {
    #[error("cannot {verb} a world that is {from}")]
    Illegal { verb: Verb, from: WorldState },
    #[error("cannot {0} a world: not implemented")]
    Unimplemented(Verb),
    #[error("cannot restore a world that has no checkpoint")]
    NoCheckpoint,
    #[error("a fork needs an id other than its parent's")]
    SameId,
}

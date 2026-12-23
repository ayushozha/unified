use crate::{LifecycleError, Verb, WorldState, hex};
use serde::{Deserialize, Serialize};
use std::{fmt, str::FromStr};

/// Version written into every record. Raise it when the fields change.
pub const RECORD_VERSION: u16 = 1;

/// Largest encoded record. A record holds references, never world contents.
pub const MAX_RECORD_BYTES: usize = 64 * 1024;

/// Longest failure reason kept. A reason can quote guest output, which must not
/// be able to push a record over [`MAX_RECORD_BYTES`]; the rest is cut off.
pub const MAX_REASON_BYTES: usize = 1024;

/// A world's identity: 128 bits chosen by the caller, written as 32 lowercase
/// hex digits. Whoever stores the records must keep ids unique.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct WorldId(#[serde(with = "hex")] [u8; 16]);

impl WorldId {
    pub const fn from_bytes(bytes: [u8; 16]) -> Self {
        Self(bytes)
    }
}

impl fmt::Display for WorldId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&hex::encode(&self.0))
    }
}

impl fmt::Debug for WorldId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "WorldId({self})")
    }
}

impl FromStr for WorldId {
    type Err = RecordError;
    fn from_str(text: &str) -> Result<Self, RecordError> {
        hex::decode(text).map(Self).ok_or(RecordError::Invalid(
            "a world id is 32 lowercase hex digits",
        ))
    }
}

/// A stored image of a world and the digest of the state it holds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImageRef {
    /// Where the driver put the image, for example a file path.
    pub location: String,
    /// The engine's world state digest, checked when the image is loaded.
    #[serde(with = "hex")]
    pub digest: [u8; 32],
}

/// A completed operation, with what it adds to the record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Transition {
    Run,
    Pause,
    Checkpoint(ImageRef),
    Hibernate(ImageRef),
    Wake,
    Restore,
    Migrate,
    /// The image at its new location.
    CompleteMigration(ImageRef),
    /// Why the live state is lost.
    Fail(String),
    Delete,
}

impl Transition {
    pub fn verb(&self) -> Verb {
        match self {
            Self::Run => Verb::Run,
            Self::Pause => Verb::Pause,
            Self::Checkpoint(_) => Verb::Checkpoint,
            Self::Hibernate(_) => Verb::Hibernate,
            Self::Wake => Verb::Wake,
            Self::Restore => Verb::Restore,
            Self::Migrate => Verb::Migrate,
            Self::CompleteMigration(_) => Verb::CompleteMigration,
            Self::Fail(_) => Verb::Fail,
            Self::Delete => Verb::Delete,
        }
    }
}

/// Everything a control plane keeps about one world.
///
/// Fields are read-only: the state changes only through [`Self::apply`], and
/// deserialising through any format checks the same rules.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "Unchecked")]
pub struct WorldRecord {
    version: u16,
    id: WorldId,
    #[serde(skip_serializing_if = "Option::is_none")]
    parent: Option<WorldId>,
    state: WorldState,
    generation: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    checkpoint: Option<ImageRef>,
    #[serde(skip_serializing_if = "Option::is_none")]
    image: Option<ImageRef>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
}

impl WorldRecord {
    /// Create a world. It starts [`WorldState::Ready`].
    pub fn new(id: WorldId) -> Self {
        Self {
            version: RECORD_VERSION,
            id,
            parent: None,
            state: WorldState::Ready,
            generation: 0,
            checkpoint: None,
            image: None,
            reason: None,
        }
    }

    /// The record of a child forked from this world. The child has no
    /// checkpoint of its own yet.
    pub fn fork(&self, child: WorldId) -> Result<Self, LifecycleError> {
        self.check(Verb::Fork)?;
        if child == self.id {
            return Err(LifecycleError::SameId);
        }
        Ok(Self {
            parent: Some(self.id),
            ..Self::new(child)
        })
    }

    /// Whether `verb` could be applied now, and the state it would lead to.
    pub fn check(&self, verb: Verb) -> Result<WorldState, LifecycleError> {
        let next = self.state.next(verb)?;
        if !verb.is_implemented() {
            return Err(LifecycleError::Unimplemented(verb));
        }
        if verb == Verb::Restore && self.checkpoint.is_none() {
            return Err(LifecycleError::NoCheckpoint);
        }
        Ok(next)
    }

    /// Commit a completed operation. On error the record is unchanged.
    pub fn apply(&mut self, transition: Transition) -> Result<(), LifecycleError> {
        self.state = self.check(transition.verb())?;
        self.generation = self.generation.wrapping_add(1);
        // Both describe only the state being left; the arms below set them anew.
        self.image = None;
        self.reason = None;
        match transition {
            Transition::Checkpoint(image) => self.checkpoint = Some(image),
            Transition::Hibernate(image) | Transition::CompleteMigration(image) => {
                self.image = Some(image);
            }
            Transition::Fail(mut reason) => {
                reason.truncate(reason.floor_char_boundary(MAX_REASON_BYTES));
                self.reason = Some(reason);
            }
            Transition::Delete => self.checkpoint = None,
            Transition::Run
            | Transition::Pause
            | Transition::Wake
            | Transition::Restore
            | Transition::Migrate => {}
        }
        Ok(())
    }

    pub fn id(&self) -> WorldId {
        self.id
    }

    /// The world this one was forked from.
    pub fn parent(&self) -> Option<WorldId> {
        self.parent
    }

    pub fn state(&self) -> WorldState {
        self.state
    }

    /// Changes with every transition, so a store can refuse a stale write.
    /// Compare for equality only.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// The last checkpoint. It outlives hibernation and failure.
    pub fn checkpoint(&self) -> Option<&ImageRef> {
        self.checkpoint.as_ref()
    }

    /// The image that holds the world while it is hibernated or migrating.
    pub fn image(&self) -> Option<&ImageRef> {
        self.image.as_ref()
    }

    /// Why the world failed, while it is failed.
    pub fn reason(&self) -> Option<&str> {
        self.reason.as_deref()
    }

    pub fn to_json(&self) -> Result<Vec<u8>, RecordError> {
        let bytes = serde_json::to_vec(self)?;
        if bytes.len() > MAX_RECORD_BYTES {
            return Err(RecordError::TooLarge(bytes.len()));
        }
        Ok(bytes)
    }

    pub fn from_json(bytes: &[u8]) -> Result<Self, RecordError> {
        if bytes.len() > MAX_RECORD_BYTES {
            return Err(RecordError::TooLarge(bytes.len()));
        }
        serde_json::from_slice(bytes).map_err(|error| {
            // A newer record may fail on a field this version does not know.
            // Say that it is newer instead of calling it malformed.
            #[derive(Deserialize)]
            struct Probe {
                version: u16,
            }
            match serde_json::from_slice::<Probe>(bytes) {
                Ok(Probe { version }) if version != RECORD_VERSION => RecordError::Version(version),
                _ => RecordError::Json(error),
            }
        })
    }
}

/// The wire fields of a record before its rules are checked.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Unchecked {
    version: u16,
    id: WorldId,
    parent: Option<WorldId>,
    state: WorldState,
    generation: u64,
    checkpoint: Option<ImageRef>,
    image: Option<ImageRef>,
    reason: Option<String>,
}

impl TryFrom<Unchecked> for WorldRecord {
    type Error = RecordError;

    fn try_from(raw: Unchecked) -> Result<Self, RecordError> {
        use WorldState::{Deleted, Failed, Hibernated, Migrating};
        let invalid = |why| Err(RecordError::Invalid(why));
        if raw.version != RECORD_VERSION {
            return Err(RecordError::Version(raw.version));
        }
        if raw.parent == Some(raw.id) {
            return invalid("a world cannot be its own parent");
        }
        if raw.image.is_some() != matches!(raw.state, Hibernated | Migrating) {
            return invalid("a world has an image exactly while hibernated or migrating");
        }
        if raw.reason.is_some() != (raw.state == Failed) {
            return invalid("a world has a failure reason exactly while failed");
        }
        if raw.state == Deleted && raw.checkpoint.is_some() {
            return invalid("a deleted world has no checkpoint");
        }
        Ok(Self {
            version: raw.version,
            id: raw.id,
            parent: raw.parent,
            state: raw.state,
            generation: raw.generation,
            checkpoint: raw.checkpoint,
            image: raw.image,
            reason: raw.reason,
        })
    }
}

/// Why a record could not be written or read.
#[derive(Debug, thiserror::Error)]
pub enum RecordError {
    #[error("world record is {0} bytes; the limit is {MAX_RECORD_BYTES}")]
    TooLarge(usize),
    #[error("world record has version {0}; this build reads version {RECORD_VERSION}")]
    Version(u16),
    #[error("invalid world record: {0}")]
    Invalid(&'static str),
    #[error("malformed world record: {0}")]
    Json(#[from] serde_json::Error),
}

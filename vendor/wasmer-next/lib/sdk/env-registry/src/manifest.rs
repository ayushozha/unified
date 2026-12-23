use crate::{Error, PackageHash, io};
use semver::Version;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

/// The file an author writes, beside or above the modules it names.
const AUTHOR_FILE: &str = "environment.toml";
/// Longest name whose index path stays portable.
const MAX_NAME_BYTES: usize = 64;

/// What an environment is. An author names each module by path
/// (`Manifest<PathBuf>`); a package names it by the digest of its Wasm bytes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest<M = PackageHash> {
    pub name: String,
    pub version: Version,
    #[serde(default)]
    pub description: String,
    pub entrypoint: EntryPoint,
    /// Grades from its own memory, so the agent never shares a world with the answers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verifier: Option<Verifier>,
    pub observation: Space,
    pub action: Space,
    pub seed: SeedPolicy,
    pub limits: Limits,
    /// Host services the environment cannot run without, by name.
    #[serde(default)]
    pub capabilities: BTreeSet<String>,
    pub modules: BTreeMap<String, M>,
}

/// The module that is the environment, and how to drive it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EntryPoint {
    pub module: String,
    pub protocol: Protocol,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Protocol {
    /// Exports `reset(i64) -> i32` and `step(i32) -> (i32, f64, i32, i32)`,
    /// as driven by [`wasmer_world::World::reset_episode`] and
    /// [`wasmer_world::World::step`].
    Scalar,
}

/// The module and export that score an episode.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Verifier {
    pub module: String,
    pub export: String,
}

/// The values an observation or action can take.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Space {
    /// `n` integers counting up from `start`, as in Gymnasium's `Discrete`.
    Discrete {
        n: u64,
        #[serde(default)]
        start: i64,
    },
}

/// Who chooses the seed that makes an episode repeatable.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SeedPolicy {
    /// The caller must pass one for every episode.
    Caller,
    /// Every episode uses this one.
    Fixed(u64),
}

/// Part of the environment: another page or fuel limit can change an episode.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Limits {
    pub pages: u32,
    pub fuel: u64,
}

impl From<Limits> for wasmer_world::Limits {
    fn from(Limits { pages, fuel }: Limits) -> Self {
        Self { pages, fuel }
    }
}

impl Manifest<PathBuf> {
    /// Read `environment.toml` in `dir`.
    pub fn from_dir(dir: impl AsRef<Path>) -> Result<Self, Error> {
        let path = dir.as_ref().join(AUTHOR_FILE);
        let text = std::fs::read_to_string(&path).map_err(io(&path))?;
        toml::from_str(&text).map_err(|e| Error::Manifest(format!("{}: {e}", path.display())))
    }
}

impl<M: DeserializeOwned> Manifest<M> {
    pub(crate) fn from_json(json: &[u8]) -> Result<Self, Error> {
        serde_json::from_slice(json).map_err(|e| Error::Manifest(e.to_string()))
    }
}

impl<M> Manifest<M> {
    /// The seed to reset with, given what the caller asked for.
    pub fn seed(&self, requested: Option<u64>) -> Result<u64, Error> {
        match (self.seed, requested) {
            (SeedPolicy::Caller, Some(seed)) => Ok(seed),
            (SeedPolicy::Caller, None) => Err(Error::Seed("the environment needs a seed")),
            (SeedPolicy::Fixed(seed), None) => Ok(seed),
            (SeedPolicy::Fixed(seed), Some(asked)) if asked == seed => Ok(seed),
            (SeedPolicy::Fixed(_), Some(_)) => {
                Err(Error::Seed("the environment fixes its own seed"))
            }
        }
    }

    pub(crate) fn check(&self) -> Result<(), Error> {
        check_name(&self.name)?;
        let used = [&self.entrypoint.module]
            .into_iter()
            .chain(self.verifier.as_ref().map(|v| &v.module));
        for module in used {
            if !self.modules.contains_key(module) {
                return Err(Error::Manifest(format!("no module is named {module:?}")));
            }
        }
        for (what, space) in [("observation", self.observation), ("action", self.action)] {
            let Space::Discrete { n, start } = space;
            let last = i128::from(start) + i128::from(n) - 1;
            if n == 0 || i32::try_from(start).is_err() || i32::try_from(last).is_err() {
                return Err(Error::Manifest(format!(
                    "the {what} space must hold at least one value and fit the protocol's i32"
                )));
            }
        }
        Ok(())
    }
}

/// Names become file paths, some on filesystems that ignore case.
pub(crate) fn check_name(name: &str) -> Result<(), Error> {
    let valid = name.len() <= MAX_NAME_BYTES
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-');
    if valid {
        Ok(())
    } else {
        Err(Error::Manifest(format!(
            "{name:?} is not a name: start with a-z, then use a-z, 0-9 and -, \
             up to {MAX_NAME_BYTES} characters"
        )))
    }
}

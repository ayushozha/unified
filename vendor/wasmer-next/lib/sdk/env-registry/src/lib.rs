#![doc = include_str!("../README.md")]

mod manifest;
mod package;
mod registry;

pub use manifest::{EntryPoint, Limits, Manifest, Protocol, SeedPolicy, Space, Verifier};
pub use package::{Environment, Programs};
pub use registry::{Entry, Registry};
pub use semver::{Version, VersionReq};
pub use wasmer_config::package::PackageHash;

use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{}: {source}", path.display())]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("invalid environment manifest: {0}")]
    Manifest(String),
    #[error("invalid environment package: {0}")]
    Package(String),
    #[error("{} is corrupt: {reason}", path.display())]
    Corrupt { path: PathBuf, reason: String },
    #[error("no version of {name} matches {requirement}")]
    NotFound {
        name: String,
        requirement: VersionReq,
    },
    #[error("every version of {name} matching {requirement} is yanked; pin one with ={newest}")]
    Yanked {
        name: String,
        requirement: VersionReq,
        newest: Version,
    },
    #[error("{name} {version} is already published")]
    Duplicate { name: String, version: Version },
    #[error("the environment needs capabilities a world does not grant: {0}")]
    Capabilities(String),
    #[error("{0}")]
    Seed(&'static str),
    #[error(transparent)]
    World(#[from] wasmer_world::Error),
}

fn io(path: &Path) -> impl FnOnce(std::io::Error) -> Error + '_ {
    move |source| Error::Io {
        path: path.to_owned(),
        source,
    }
}

fn digest(bytes: &[u8]) -> PackageHash {
    PackageHash::from_sha256_bytes(Sha256::digest(bytes).into())
}

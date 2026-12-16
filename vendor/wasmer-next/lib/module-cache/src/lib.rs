//! Asynchronous caches for compiled modules, partitioned by engine and artifact format.
//!
//! A [`ModuleCache`] can be a stack of layers ([`Layered`]): a [`MemoryLayer`] in front of
//! [`ArtifactStore`]s such as the versioned [`FileSystemCache`] layout package execution uses.
//! Keys ([`CacheKey`]) come from a key builder (`wasix-load`).
//!
//! The engine's `wasmer-cache` crate is the separate, synchronous `Cache` API with Blake3
//! keys.

#![deny(missing_docs, trivial_numeric_casts, unused_extern_crates)]
#![warn(unused_import_braces)]
#![allow(clippy::new_without_default)]
#![warn(
    clippy::float_arithmetic,
    clippy::mut_mut,
    clippy::nonminimal_bool,
    clippy::map_unwrap_or,
    clippy::print_stdout,
    clippy::unicode_not_nfc,
    clippy::use_self
)]
#![cfg_attr(docsrs, feature(doc_cfg))]

#[cfg(feature = "filesystem")]
mod filesystem;
mod layered;
mod memory;
/// Compilation and download progress callbacks.
pub mod progress;
mod types;

#[cfg(feature = "filesystem")]
pub use self::filesystem::FileSystemCache;
pub use self::{
    layered::{Layered, Write},
    memory::{MemoryLayer, MemoryStore},
    types::{Artifact, ArtifactStore, CacheError, CacheKey, ModuleCache},
};
pub use wasmer_types::ModuleHash;

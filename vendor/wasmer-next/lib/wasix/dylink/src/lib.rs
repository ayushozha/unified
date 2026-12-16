//! Side-module metadata, link plans and loading for WASIX.
//!
//! Every module compiles from the bytes it was built with. Engine-free plans contain
//! relative addresses and indices. A store instantiates each module as built: the engine
//! runs its start function, and the loader calls the relocation helpers its linker exported.
//! The image owner connects the existing four imports and coordinates all-store publication;
//! libc calls constructors afterward. Managed runner scopes retain cleanup custody and
//! logically retire mappings before retained Rust metadata handles drop; see README.md
//! for the supported profiles, executor lifetime contract and deferred acceptance limits.

mod image;
#[cfg(any(feature = "sys", feature = "js"))]
mod runtime;
#[cfg(all(feature = "sys", not(target_arch = "wasm32")))]
pub use runtime::{
    DylinkCache, DylinkCacheConfig, DylinkCacheStats, compose_with_cache, prepare_side_for_prewarm,
};
#[cfg(any(feature = "sys", feature = "js"))]
pub use runtime::{GuestThread, LoadPolicy, Native, ThreadTls, compose};
mod metadata;
mod plan;
#[cfg(any(feature = "sys", feature = "js"))]
mod store;

pub use image::{is_dynamic, is_side_only};
pub use metadata::{Export, ExternType, Import, Module};
pub use plan::{
    BindingMode, BindingTarget, DeferredCheck, Fixup, FixupKind, Layout, Plan, PlanError,
};

#[cfg(test)]
mod tests;

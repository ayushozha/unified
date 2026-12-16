//! Wasmer C API library with WASI.
//!
//! This crate builds the product `libwasmer` C library: every `wasm_*` and
//! `wasmer_*` function of [`wasmer-c-api`], re-exported unchanged, plus the
//! non-standard `wasi_*` API running on the WASIX v2 kernel. The WASI
//! environment plugs into the C API's Stores through `wasmer-c-api`'s
//! `extensions` hooks, so `wasmer-c-api` itself depends on no WASIX crate.
//!
//! [`wasmer-c-api`]: https://github.com/wasmerio/wasmer-engine/tree/main/lib/c-api

#![doc(html_favicon_url = "https://wasmer.io/images/icons/favicon-32x32.png")]
#![doc(html_logo_url = "https://github.com/wasmerio.png?size=200")]
#![deny(
    dead_code,
    unused_imports,
    unused_variables,
    unused_unsafe,
    unreachable_patterns
)]
// Because this crate exposes a lot of C APIs which are unsafe by definition,
// we allow unsafe without explicit safety documentation for each of them.
#![allow(clippy::missing_safety_doc)]
#![allow(non_camel_case_types)]

// Also links every C API symbol of `wasmer-c-api` into this library.
pub use wasmer_c_api::*;

/// Private Rust macros.
#[cfg(feature = "wasi")]
#[macro_use]
mod macros;

#[cfg(feature = "wasi")]
pub mod unstable;
#[cfg(feature = "wasi")]
pub mod wasi;

//! Host import definitions for WASIX media guests.

pub mod abi;

#[cfg(feature = "wasmer-runtime")]
pub mod runtime;

#[cfg(feature = "wasmer-runtime")]
pub mod headless;

#[cfg(feature = "wasmer-runtime")]
mod wire;

#[cfg(feature = "wasmer-runtime")]
mod extension;

#[cfg(feature = "wasmer-runtime")]
pub use extension::MediaExtension;

#[cfg(all(feature = "js", target_arch = "wasm32"))]
pub mod browser;

#[cfg(all(feature = "apple-host", target_os = "macos"))]
#[path = "../native/apple/host.rs"]
pub mod apple;

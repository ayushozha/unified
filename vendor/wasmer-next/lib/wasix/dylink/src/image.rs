//! What an image's sections say about how it links, read without validating or compiling it.
use crate::PlanError;
use wasmparser::{Parser, Payload};

/// Whether `bytes` is a dynamically linked module: one with a `dylink.0` section.
pub fn is_dynamic(bytes: &[u8]) -> Result<bool, PlanError> {
    for payload in Parser::new(0).parse_all(bytes) {
        if let Payload::CustomSection(section) = payload?
            && section.name() == "dylink.0"
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether a dylink image lacks a command or reactor entry export.
/// A Wasm start section can initialize a shared library and does not count.
pub fn is_side_only(bytes: &[u8]) -> Result<bool, PlanError> {
    if !Parser::is_core_wasm(bytes) {
        return Ok(false);
    }
    let mut entry = false;
    for payload in Parser::new(0).parse_all(bytes) {
        if let Payload::ExportSection(section) = payload? {
            for export in section {
                entry |= matches!(export?.name, "_start" | "_initialize");
            }
        }
    }
    Ok(!entry && is_dynamic(bytes)?)
}

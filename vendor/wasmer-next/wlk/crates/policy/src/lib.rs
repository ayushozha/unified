//! Explicit package and launch permissions for offline WASIX environments.
//! A permitted package is trusted to execute its bundled guest code. Launch
//! names constrain the host API, not calls made inside the guest.

pub mod scope;

use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, fmt::Write};

/// The only network modes exposed by an offline manifest.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Network {
    #[default]
    Disabled,
    Loopback,
}

/// Wire limit for a named host tool, in UTF-8 bytes.
pub const MAX_TOOL_NAME_BYTES: usize = 128;

pub fn valid_tool_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= MAX_TOOL_NAME_BYTES && !name.contains('\0')
}

/// Missing permissions deny access. Archive identities are lowercase SHA-256.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Capabilities {
    package_sha256: BTreeSet<String>,
    commands: BTreeSet<String>,
    host_tools: BTreeSet<String>,
    stdin: bool,
    pub workspace: bool,
    pub network: Network,
}

impl Capabilities {
    /// Parse strict JSON. Reject unknown keys and unusable entrypoint names.
    pub fn from_json(json: &str) -> Result<Self, &'static str> {
        let manifest: Self =
            serde_json::from_str(json).map_err(|_| "invalid capability manifest")?;
        if manifest.package_sha256.iter().any(|id| {
            id.len() != 64
                || !id
                    .bytes()
                    .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        }) {
            return Err("expected lowercase package SHA-256 values");
        }
        if manifest.commands.iter().any(|name| {
            matches!(name.as_str(), "" | "." | "..")
                || !name
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"._+-".contains(&c))
        }) {
            return Err("expected a simple package command name");
        }
        if manifest
            .host_tools
            .iter()
            .any(|name| !valid_tool_name(name))
        {
            return Err("invalid host tool name");
        }
        Ok(manifest)
    }

    /// Check every supplied archive before exposing any of them to the loader.
    pub fn permits_package(&self, bytes: &[u8]) -> bool {
        let mut hex = String::with_capacity(64);
        for byte in Sha256::digest(bytes) {
            let _ = write!(hex, "{byte:02x}");
        }
        self.package_sha256.contains(&hex)
    }

    /// Exact names only. Wildcards never expand and replay requires the same grant.
    pub fn permits_tool(&self, name: &str) -> bool {
        self.host_tools.contains(name)
    }

    /// No path lookup, shell expansion or prefix matching is allowed here.
    pub fn permits_launch(&self, command: &str, with_input: bool) -> bool {
        self.commands.contains(command) && (!with_input || self.stdin)
    }
}

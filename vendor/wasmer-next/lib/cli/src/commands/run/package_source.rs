use std::path::{Path, PathBuf};

use anyhow::Error;
use wasmer_config::package::PackageSource;

/// CLI representation of a target to execute.
#[derive(Debug, Clone, PartialEq)]
pub enum CliPackageSource {
    /// A file on disk (`*.wasm`, `*.webc`, etc.).
    File(PathBuf),
    /// A directory containing a `wasmer.toml` file
    Dir(PathBuf),
    /// A package to be downloaded (a URL, package name, etc.)
    Package(PackageSource),
}

impl CliPackageSource {
    pub fn infer(s: &str) -> Result<CliPackageSource, Error> {
        let path = Path::new(s);
        if path.is_file() {
            return Ok(Self::File(path.to_path_buf()));
        } else if path.is_dir() {
            return Ok(Self::Dir(path.to_path_buf()));
        }

        if let Ok(pkg) = s.parse::<PackageSource>() {
            return Ok(Self::Package(pkg));
        }

        Err(anyhow::anyhow!(
            "Unable to resolve \"{s}\" as a URL, package name, or file on disk"
        ))
    }
}

impl std::fmt::Display for CliPackageSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::File(path) | Self::Dir(path) => {
                write!(f, "{}", path.display())
            }
            Self::Package(p) => write!(f, "{p}"),
        }
    }
}

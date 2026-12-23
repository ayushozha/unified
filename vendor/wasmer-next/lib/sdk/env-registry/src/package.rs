use crate::{Error, Manifest, PackageHash, digest, io};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    time::SystemTime,
};
use wasmer_package::{
    package::{MemoryDir, MemoryFile, MemoryNode, MemoryVolume, Package, Strictness},
    utils::from_bytes,
};
use wasmer_world::{Program, Type};
use webc::{Container, bytes::Bytes};

/// The volume every Wasmer package keeps its descriptive files in.
const VOLUME: &str = "metadata";
const MANIFEST_FILE: &str = "environment.json";

fn invalid(error: impl std::fmt::Display) -> Error {
    Error::Package(error.to_string())
}

impl Manifest<PathBuf> {
    /// Build the `.webc`, reading modules relative to `dir`. The same input
    /// always gives the same bytes.
    pub fn pack(&self, dir: impl AsRef<Path>) -> Result<Bytes, Error> {
        self.check()?;
        let mut modules = BTreeMap::new();
        let mut atoms = BTreeMap::new();
        for (name, source) in &self.modules {
            let path = dir.as_ref().join(source);
            let source = std::fs::read(&path).map_err(io(&path))?;
            let wasm = wat::parse_bytes(&source)
                .map_err(|e| Error::Package(format!("{}: {e}", path.display())))?;
            modules.insert(name.clone(), digest(&wasm));
            atoms.insert(name.clone(), (None, wasm.into_owned().into()));
        }
        let manifest = Manifest {
            name: self.name.clone(),
            version: self.version.clone(),
            description: self.description.clone(),
            entrypoint: self.entrypoint.clone(),
            verifier: self.verifier.clone(),
            observation: self.observation,
            action: self.action,
            seed: self.seed,
            limits: self.limits,
            capabilities: self.capabilities.clone(),
            modules,
        };
        let modified = SystemTime::UNIX_EPOCH;
        let file = MemoryFile {
            modified,
            data: serde_json::to_vec(&manifest).map_err(invalid)?,
        };
        let metadata = MemoryVolume {
            node: MemoryDir {
                modified,
                nodes: [(MANIFEST_FILE.to_owned(), MemoryNode::File(file))].into(),
            },
        };
        Package::from_in_memory(
            wasmer_config::package::Manifest::new_empty(),
            BTreeMap::new(),
            atoms,
            metadata,
            Strictness::Strict,
        )
        .map_err(invalid)?
        .serialize()
        .map_err(invalid)
    }
}

/// A decoded package whose modules match its manifest.
#[derive(Clone, Debug)]
pub struct Environment {
    manifest: Manifest,
    container: Container,
}

/// Compiled code for an environment and, apart from it, its verifier.
#[derive(Clone)]
pub struct Programs {
    pub environment: Program,
    pub verifier: Option<Program>,
}

impl Environment {
    /// Decode a `.webc` and check every module against the manifest.
    pub fn from_webc(webc: impl Into<Bytes>) -> Result<Self, Error> {
        let webc = webc.into();
        // `from_bytes` would also unpack a tarball.
        if !webc::is_webc(&webc[..]) {
            return Err(invalid("not a .webc file"));
        }
        let container = from_bytes(webc).map_err(invalid)?;
        let (json, _) = container
            .get_volume(VOLUME)
            .and_then(|volume| volume.read_file(MANIFEST_FILE))
            .ok_or_else(|| Error::Package(format!("no {MANIFEST_FILE}")))?;
        let manifest = Manifest::from_json(&json)?;
        manifest.check()?;
        let actual: BTreeMap<String, PackageHash> = container
            .atoms()
            .into_iter()
            .map(|(name, wasm)| (name, digest(&wasm)))
            .collect();
        if actual != manifest.modules {
            return Err(invalid("the modules differ from the manifest"));
        }
        Ok(Self {
            manifest,
            container,
        })
    }

    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    /// Compile for a world under the manifest's limits. Create as many worlds
    /// as needed from the result.
    pub fn compile(&self) -> Result<Programs, Error> {
        if !self.manifest.capabilities.is_empty() {
            let names: Vec<_> = self.manifest.capabilities.iter().cloned().collect();
            return Err(Error::Capabilities(names.join(", ")));
        }
        let environment = self.program(&self.manifest.entrypoint.module)?;
        let world = environment.create();
        for (export, parameter) in [("reset", Type::I64), ("step", Type::I32)] {
            if world.parameters(export)? != [parameter] {
                return Err(wasmer_world::Error::Signature.into());
            }
        }
        let verifier = self.manifest.verifier.as_ref().map(|verifier| {
            let program = self.program(&verifier.module)?;
            program.create().parameters(&verifier.export)?;
            Ok::<_, Error>(program)
        });
        Ok(Programs {
            environment,
            verifier: verifier.transpose()?,
        })
    }

    fn program(&self, module: &str) -> Result<Program, Error> {
        let wasm = self
            .container
            .get_atom(module)
            .ok_or_else(|| Error::Package(format!("no module {module:?}")))?;
        Ok(Program::compile(wasm, self.manifest.limits.into())?)
    }
}

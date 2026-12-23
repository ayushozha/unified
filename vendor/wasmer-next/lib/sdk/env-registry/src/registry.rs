use crate::{Environment, Error, PackageHash, digest, io, manifest::check_name};
use semver::{Comparator, Op, Version, VersionReq};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    fs::{self, File},
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
};
use webc::bytes::Bytes;

const FORMAT: u32 = 1;
const CONFIG: &str = "config.json";
const LOCK: &str = ".lock";
const INDEX: &str = "index";
const BLOBS: &str = "blobs/sha256";

#[derive(Serialize, Deserialize)]
struct Config {
    v: u32,
}

/// One published version: one line of an index file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub name: String,
    pub version: Version,
    /// SHA-256 of the whole package, which holds the manifest and every
    /// module. A signature over this digest covers all of them.
    pub digest: PackageHash,
    pub size: u64,
    pub yanked: bool,
}

/// A registry in a directory. Reading takes no lock and writes nothing.
#[derive(Clone, Debug)]
pub struct Registry {
    root: PathBuf,
}

impl Registry {
    /// Open a registry, creating an empty one if `root` holds none.
    pub fn create(root: impl Into<PathBuf>) -> Result<Self, Error> {
        let registry = Self { root: root.into() };
        fs::create_dir_all(&registry.root).map_err(io(&registry.root))?;
        let _lock = registry.lock()?;
        let config = registry.root.join(CONFIG);
        if !config.try_exists().map_err(io(&config))? {
            write(&config, &json(&Config { v: FORMAT })?)?;
        }
        Self::open(registry.root)
    }

    /// Open an existing registry.
    pub fn open(root: impl Into<PathBuf>) -> Result<Self, Error> {
        let root = root.into();
        let path = root.join(CONFIG);
        let text = fs::read(&path).map_err(io(&path))?;
        match serde_json::from_slice(&text) {
            Ok(Config { v: FORMAT }) => Ok(Self { root }),
            Ok(Config { v }) => Err(corrupt(&path, format!("unsupported format {v}"))),
            Err(e) => Err(corrupt(&path, e)),
        }
    }

    /// Publish a package built by [`Manifest::pack`](crate::Manifest::pack).
    /// A published version is never replaced, even once yanked.
    pub fn publish(&self, webc: impl Into<Bytes>) -> Result<Entry, Error> {
        let webc = webc.into();
        let environment = Environment::from_webc(webc.clone())?;
        match environment.compile() {
            // Only a host that grants the capabilities can compile it.
            Ok(_) | Err(Error::Capabilities(_)) => {}
            Err(e) => return Err(e),
        }
        let manifest = environment.manifest();
        let entry = Entry {
            name: manifest.name.clone(),
            version: manifest.version.clone(),
            digest: digest(&webc),
            size: webc.len() as u64,
            yanked: false,
        };
        let _lock = self.lock()?;
        let mut entries = self.versions(&entry.name)?;
        if position(&entries, &entry.version).is_some() {
            return Err(Error::Duplicate {
                name: entry.name,
                version: entry.version,
            });
        }
        // Blob first: a crash in between leaves an unused file, not a dangling entry.
        write(&self.blob_path(&entry.digest), &webc)?;
        entries.push(entry.clone());
        self.write_index(&entry.name, &entries)?;
        Ok(entry)
    }

    /// The newest version matching `requirement`. A yanked version is
    /// returned only when pinned exactly, as in `=1.2.3`.
    pub fn resolve(&self, name: &str, requirement: &VersionReq) -> Result<Entry, Error> {
        let pinned = matches!(
            requirement.comparators[..],
            [Comparator {
                op: Op::Exact,
                minor: Some(_),
                patch: Some(_),
                ..
            }]
        );
        let newest = self
            .versions(name)?
            .into_iter()
            .filter(|entry| requirement.matches(&entry.version))
            // Prefer any usable version to a newer yanked one.
            .max_by_key(|entry| (pinned || !entry.yanked, entry.version.clone()));
        match newest {
            Some(entry) if entry.yanked && !pinned => Err(Error::Yanked {
                name: entry.name,
                requirement: requirement.clone(),
                newest: entry.version,
            }),
            Some(entry) => Ok(entry),
            None => Err(Error::NotFound {
                name: name.to_owned(),
                requirement: requirement.clone(),
            }),
        }
    }

    /// Read, verify and decode a resolved version.
    pub fn load(&self, entry: &Entry) -> Result<Environment, Error> {
        let path = self.blob_path(&entry.digest);
        let mismatch = || corrupt(&path, "size or SHA-256 differs from the index");
        let file = File::open(&path).map_err(io(&path))?;
        if file.metadata().map_err(io(&path))?.len() != entry.size {
            return Err(mismatch());
        }
        // Hash and decode one private copy: a mapped file could change in between.
        let mut webc = Vec::with_capacity(entry.size as usize);
        file.take(entry.size)
            .read_to_end(&mut webc)
            .map_err(io(&path))?;
        if digest(&webc) != entry.digest {
            return Err(mismatch());
        }
        let environment = Environment::from_webc(webc)?;
        let manifest = environment.manifest();
        if manifest.name != entry.name || manifest.version != entry.version {
            return Err(corrupt(
                &path,
                format!("holds {} {}", manifest.name, manifest.version),
            ));
        }
        Ok(environment)
    }

    /// Hide a version from [`resolve`](Self::resolve), or show it again.
    /// Its package stays, so pinned users keep working.
    pub fn yank(&self, name: &str, version: &Version, yanked: bool) -> Result<(), Error> {
        let _lock = self.lock()?;
        let mut entries = self.versions(name)?;
        let index = position(&entries, version).ok_or_else(|| Error::NotFound {
            name: name.to_owned(),
            requirement: VersionReq {
                comparators: vec![Comparator {
                    op: Op::Exact,
                    major: version.major,
                    minor: Some(version.minor),
                    patch: Some(version.patch),
                    pre: version.pre.clone(),
                }],
            },
        })?;
        entries[index].yanked = yanked;
        self.write_index(name, &entries)
    }

    /// Every version of `name` in publishing order, yanked ones included.
    /// Empty if there are none.
    pub fn versions(&self, name: &str) -> Result<Vec<Entry>, Error> {
        check_name(name)?;
        let path = self.index_path(name);
        let text = match fs::read_to_string(&path) {
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            text => text.map_err(io(&path))?,
        };
        let entries: Vec<Entry> = text
            .lines()
            .map(serde_json::from_str)
            .collect::<Result<_, _>>()
            .map_err(|e| corrupt(&path, e))?;
        if entries.iter().any(|entry| entry.name != name) {
            return Err(corrupt(&path, "lists another environment"));
        }
        Ok(entries)
    }

    /// Every published name, sorted. This walks the index, so unlike the
    /// other reads it needs a directory listing.
    pub fn names(&self) -> Result<BTreeSet<String>, Error> {
        let mut names = BTreeSet::new();
        let mut pending = vec![self.root.join(INDEX)];
        while let Some(dir) = pending.pop() {
            let listing = match fs::read_dir(&dir) {
                Err(e) if e.kind() == ErrorKind::NotFound => continue,
                listing => listing.map_err(io(&dir))?,
            };
            for item in listing {
                let item = item.map_err(io(&dir))?;
                if item.file_type().map_err(io(&dir))?.is_dir() {
                    pending.push(item.path());
                } else if let Ok(name) = item.file_name().into_string()
                    // Skips the temporary file of a publish in progress.
                    && check_name(&name).is_ok()
                {
                    names.insert(name);
                }
            }
        }
        Ok(names)
    }

    /// Held until the returned file is dropped.
    fn lock(&self) -> Result<File, Error> {
        let path = self.root.join(LOCK);
        File::options()
            .create(true)
            .append(true)
            .open(&path)
            .and_then(|file| file.lock().map(|()| file))
            .map_err(io(&path))
    }

    /// Cargo's index layout: `1/a`, `2/ab`, `3/a/abc`, `ab/cd/abcd`.
    /// The name must have passed `check_name`, so it is ASCII and not empty.
    fn index_path(&self, name: &str) -> PathBuf {
        let index = self.root.join(INDEX);
        match name.len() {
            n @ (1 | 2) => index.join(n.to_string()),
            3 => index.join("3").join(&name[..1]),
            _ => index.join(&name[..2]).join(&name[2..4]),
        }
        .join(name)
    }

    /// The OCI image layout's blob path.
    fn blob_path(&self, digest: &PackageHash) -> PathBuf {
        let digest = digest.to_string();
        let (_, hex) = digest.split_once(':').unwrap_or_default();
        self.root.join(BLOBS).join(hex)
    }

    fn write_index(&self, name: &str, entries: &[Entry]) -> Result<(), Error> {
        let mut lines = Vec::new();
        for entry in entries {
            lines.extend(json(entry)?);
        }
        write(&self.index_path(name), &lines)
    }
}

/// Semantic versioning gives build metadata no precedence, so `1.0.0+a` and
/// `1.0.0+b` are one version.
fn position(entries: &[Entry], version: &Version) -> Option<usize> {
    entries
        .iter()
        .position(|entry| entry.version.cmp_precedence(version).is_eq())
}

fn corrupt(path: &Path, reason: impl ToString) -> Error {
    Error::Corrupt {
        path: path.to_owned(),
        reason: reason.to_string(),
    }
}

fn json(value: &impl Serialize) -> Result<Vec<u8>, Error> {
    let mut line = serde_json::to_vec(value).map_err(|e| Error::Manifest(e.to_string()))?;
    line.push(b'\n');
    Ok(line)
}

/// Replace `path` in one step, so a reader sees the old or the new content.
fn write(path: &Path, bytes: &[u8]) -> Result<(), Error> {
    let dir = path.parent().unwrap_or(Path::new("."));
    fs::create_dir_all(dir)
        .and_then(|()| {
            let mut builder = tempfile::Builder::new();
            // The default is private to the publishing user.
            #[cfg(unix)]
            builder.permissions(std::os::unix::fs::PermissionsExt::from_mode(0o644));
            let mut file = builder.tempfile_in(dir)?;
            file.write_all(bytes)?;
            file.as_file().sync_all()?;
            file.persist(path)?;
            // Make the rename itself durable. Windows cannot open a directory.
            #[cfg(unix)]
            File::open(dir)?.sync_all()?;
            Ok(())
        })
        .map_err(io(path))
}

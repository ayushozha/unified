//! Read-only filesystem driver over a webc package volume, after Linux's squashfs and erofs,
//! or over files given as byte buffers, such as a package's commands.
//!
//! With the optimized v3 reader, a directory's entries are parsed the first time it is looked up
//! or read, into a table shared by every node for it; lookups then binary-search the table, which
//! is in name order because v3 writes it from a `BTreeMap`. File data is a slice of the
//! container's buffer (an mmap or `Bytes`), so nothing is copied until a read fills the caller's
//! buffer.
//!
//! What the image does not record is fixed: every object belongs to root (uid and gid 0) unless
//! the embedder picks another owner, files and directories are `0755`, symlinks `0777`. Files are executable because v3 stores no mode
//! bits and packages carry programs and scripts; nothing can be written anyway. WebC modification
//! times use a legacy-compatible one-second fallback. Other timestamps, and those of trees built
//! directly from buffers, are the epoch where reported. Inode
//! numbers are handed out from a per-volume counter when a directory is first parsed (the root
//! is 1, its entries take the next consecutive numbers), so every object has exactly one
//! number for the mount's lifetime and no two objects share one.
//!
//! The image is untrusted: mounting walks its whole directory tree once and refuses an image
//! whose entries cannot be decoded, whose names are not valid file names, or whose directories
//! are shared or loop, as squashfs and erofs reject corrupt metadata instead of trusting it.

//!
//! [`PackageFs::from_files`] builds the same kind of tree from paths and buffers, with the
//! directories their paths imply; it is how a package tree's commands appear in `/bin`.
//! [`PackageFs::from_volume`] mounts a version-independent volume and reads it as it is used: a
//! directory's entries when it is first looked up or read, a file's bytes when it is first
//! opened. It keeps empty directories and symlinks and shares the volume's file buffers. Such a
//! volume is as untrusted as an image, and is checked where it is read: what it cannot give, or
//! gives malformed, is an I/O error for whoever reaches it. A WebC v2 or v3 volume is read at
//! the locations its directories list, which reaches an entry without searching for it from the
//! root; any other volume is read by path.

use std::{
    any::Any,
    borrow::Cow,
    collections::{BTreeMap, btree_map},
    panic::AssertUnwindSafe,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
    time::SystemTime,
};

use async_trait::async_trait;
use shared_buffer::OwnedBuffer;
use webc::v3::read::{
    DirEntry as WebcEntry, Directory, OwnedReader, OwnedReaderError, VolumeHeaderError,
    VolumeSection,
};
use webc::{Location, Metadata, PathSegment, PathSegments};
use wlk_abi::Errno;
use wlk_vfs::{
    AllocMode, Attr, ContentHash, ContentHashCell, Device, DirEntry, DirSink, FileType, Filesystem,
    FsInfo, FsResult, Handle, MAX_DIR_COOKIE, NAME_MAX, NewNode, Node, OpenOptions, PATH_MAX,
    RenameMode, SetAttr, SharedContents, StatFs, Timestamp, XattrSet,
};

#[cfg(test)]
mod tests;

/// `f_type` of `statfs`: "webc" in ASCII. No Linux filesystem uses it.
pub const WEBC_MAGIC: u32 = 0x7765_6263;
const BLOCK: u64 = 4096;
const ROOT_INO: u64 = 1;
const NANOS_PER_SECOND: u64 = 1_000_000_000;
const WEBC_MTIME_FALLBACK: Timestamp = Timestamp::new(1, 0);
const FILE_MODE: u32 = 0o755;
const DIR_MODE: u32 = 0o755;
const SYMLINK_MODE: u32 = 0o777;
/// The fewest header bytes a directory entry takes in a well-formed image: its offset, hash and
/// name length (the name itself is at least a byte more).
const MIN_ENTRY_SIZE: u64 = 8 + 32 + 8;

/// Why a volume cannot be mounted.
#[derive(Debug, thiserror::Error)]
pub enum PackageFsError {
    #[error(transparent)]
    Volume(#[from] OwnedReaderError),
    #[error("unable to read the volume's root directory")]
    Header(#[from] VolumeHeaderError),
    #[error("the volume is malformed: {0}")]
    Malformed(&'static str),
    #[error("\"{0}\" is not a relative path of names that are valid file names")]
    InvalidPath(String),
    #[error("\"{0}\" is given twice, or both as a file and as a directory")]
    Conflict(String),
    #[error("a directory has more entries than can be listed")]
    TooManyEntries,
    #[error("a path of {0} bytes is longer than PATH_MAX allows")]
    PathTooLong(usize),
}

/// One volume of a webc package, mounted read-only.
pub struct PackageFs {
    root: Arc<DirData>,
    root_mtime: Timestamp,
    vol: Arc<Volume>,
    owner: (u32, u32),
}

/// Keeps the volume's buffers alive for the `'static` borrows in the directory tables. Everything
/// holding such a borrow also holds an `Arc` of this, declared after the borrow so it drops last.
struct Volume {
    // Never read: it owns the header bytes that `Directory<'static>` and names point into.
    // `None` for a tree built from buffers, which own their data, and for a
    // version-independent volume, which its directories hold.
    _section: Option<VolumeSection>,
    /// In bytes. Zero for a version-independent volume, whose size only reading all of it
    /// would tell.
    size: u64,
    /// The next inode number to hand out.
    next_ino: AtomicU64,
}

impl PackageFs {
    /// Mounts the volume `name` of `reader` (for example `"atom"`, or a name from the
    /// manifest's `fs` annotation). Shares the reader's buffer.
    pub fn new(reader: &OwnedReader, name: &str) -> Result<Self, PackageFsError> {
        Self::with_owner(reader, name, 0, 0)
    }

    /// Like [`PackageFs::new`], with every object owned by `uid` and `gid` instead of root, so
    /// that an overlay copying them up gives that user files it can change.
    pub fn with_owner(
        reader: &OwnedReader,
        name: &str,
        uid: u32,
        gid: u32,
    ) -> Result<Self, PackageFsError> {
        // webc adds the span's start and length unchecked.
        let span = reader.index().volumes.get(name).map(|entry| entry.span);
        if span.is_some_and(|span| span.start.checked_add(span.len).is_none()) {
            return Err(PackageFsError::Malformed(
                "the volume lies outside the file",
            ));
        }
        let size = span.map_or(0, |span| span.len) as u64;
        let section = reader.get_volume(name)?;
        let root = section.root()?;
        // SAFETY: `root` borrows the header bytes inside `section`'s `OwnedBuffer`, which are
        // reference-counted heap or mmap memory that does not move with the `VolumeSection`.
        // `section` lives in the `Volume` every node holds an `Arc` of, so the bytes outlive
        // every `Directory<'static>` and `&'static str` derived from them, none of which escape
        // this crate.
        let root = unsafe { std::mem::transmute::<Directory<'_>, Directory<'static>>(root) };
        validate(&root, size)?;
        let root_mtime = v3_mtime(root.timestamps()).ok_or(PackageFsError::Malformed(
            "the root's modification time cannot be represented",
        ))?;
        let vol = Arc::new(Volume {
            _section: Some(section),
            size,
            next_ino: AtomicU64::new(ROOT_INO + 1),
        });
        let root = Arc::new(DirData::new(Source::Header(root), vol.clone()));
        Ok(Self {
            root,
            root_mtime,
            vol,
            owner: (uid, gid),
        })
    }

    /// Reuses the same read-only tree and shared file owners in another mount,
    /// where files report the supplied uid and gid.
    pub fn for_owner(&self, uid: u32, gid: u32) -> Self {
        Self {
            root: self.root.clone(),
            root_mtime: self.root_mtime,
            vol: self.vol.clone(),
            owner: (uid, gid),
        }
    }

    /// A read-only tree of the regular files `files`, each a relative path (such as
    /// `bin/ls`) and its contents, with the directories the paths imply. Every object is
    /// owned by `uid` and `gid` and has the modes a volume's do. Shares the buffers. Fails
    /// when a path has a component that is not a valid file name (empty, `.`, `..`, with a
    /// NUL, or longer than `NAME_MAX`), when a path is longer than a path argument may be
    /// (`PATH_MAX` with its NUL), when one path is given twice or both as a file and as a
    /// directory, or when a directory would have more entries than `getdents` can number.
    pub fn from_files(
        files: impl IntoIterator<Item = (String, OwnedBuffer)>,
        uid: u32,
        gid: u32,
    ) -> Result<Self, PackageFsError> {
        Self::from_shared_files(
            files
                .into_iter()
                .map(|(path, data)| (path, Arc::new(data), None)),
            uid,
            gid,
        )
    }

    /// Like [`Self::from_files`], retaining the supplied owner for each file so
    /// opens of the same bytes can share one identity across filesystem trees. Each file
    /// may come with the SHA-256 its source records for it ([`SharedContents::hash`]).
    pub fn from_shared_files(
        files: impl IntoIterator<Item = (String, Arc<OwnedBuffer>, Option<[u8; 32]>)>,
        uid: u32,
        gid: u32,
    ) -> Result<Self, PackageFsError> {
        let mut tree = Tree::default();
        let mut size = 0;
        for (path, data, sha256) in files {
            size += data.len() as u64;
            tree.insert(
                &path,
                TreeEntry::File(FileData {
                    bytes: Bytes::Held(data),
                    hash: ContentHash::cell(sha256),
                }),
                Timestamp::default(),
            )?;
        }
        Self::from_tree(tree, Timestamp::default(), size, uid, gid)
    }

    /// Mounts any WebC volume, including in-memory and v2 volumes, and reads it as it is
    /// used: a directory's entries the first time it is looked up or read, a file's bytes the
    /// first time it is opened. Shares file buffers and keeps empty directories and symlinks
    /// without following them. Only a root that is not a directory fails the mount. What the
    /// volume cannot read, a length that differs from the one its directory lists, an invalid
    /// or duplicate name, and a path as long as [`PackageFs::from_files`] refuses fail the
    /// directory or the file they are in with `EIO` when it is reached, as a provider's panic
    /// does where panics unwind. The volume's size is unknown: `statfs` reports no blocks.
    ///
    /// A volume with locations ([`webc::Volume::root`]: WebC v2 and v3) is read at them, so
    /// reaching an entry does not search for it from the root, and an entry it cannot decode
    /// fails its directory. Any other volume is read by path, where errors its provider
    /// suppresses internally cannot be detected.
    pub fn from_volume(volume: &webc::Volume, uid: u32, gid: u32) -> Result<Self, PackageFsError> {
        let root = std::panic::catch_unwind(AssertUnwindSafe(|| {
            (volume.metadata(PathSegments::ROOT), volume.root())
        }))
        .map_err(|_| PackageFsError::Malformed("a volume operation panicked"))?;
        let (Some(root @ Metadata::Dir { .. }), location) = root else {
            return Err(PackageFsError::Malformed("the root is not a directory"));
        };
        let vol = Arc::new(Volume {
            _section: None,
            size: 0,
            next_ino: AtomicU64::new(ROOT_INO + 1),
        });
        let source = Source::Volume {
            volume: volume.clone(),
            at: location.map_or(Place::Path(PathSegments::ROOT), Place::Location),
            len: 0,
        };
        Ok(Self {
            root: Arc::new(DirData::new(source, vol.clone())),
            root_mtime: webc_mtime(root),
            vol,
            owner: (uid, gid),
        })
    }

    fn from_tree(
        tree: Tree,
        root_mtime: Timestamp,
        size: u64,
        uid: u32,
        gid: u32,
    ) -> Result<Self, PackageFsError> {
        let vol = Arc::new(Volume {
            _section: None,
            size,
            next_ino: AtomicU64::new(ROOT_INO + 1),
        });
        let root = tree.build(&vol)?;
        Ok(Self {
            root,
            root_mtime,
            vol,
            owner: (uid, gid),
        })
    }
}

/// A tree's entries while they are collected.
#[derive(Default)]
struct Tree(BTreeMap<String, (TreeEntry, Timestamp)>);

enum TreeEntry {
    Dir(Tree),
    File(FileData),
}

impl Tree {
    fn insert(
        &mut self,
        path: &str,
        item: TreeEntry,
        mtime: Timestamp,
    ) -> Result<(), PackageFsError> {
        // The bound on the length bounds the depth, which building and dropping the tree
        // recurse through.
        if path.len() >= PATH_MAX {
            return Err(PackageFsError::PathTooLong(path.len()));
        }
        let invalid = || PackageFsError::InvalidPath(path.to_string());
        let conflict = || PackageFsError::Conflict(path.to_string());
        let names: Vec<&str> = path.split('/').collect();
        if !names.iter().all(|name| valid_name(name)) {
            return Err(invalid());
        }
        let (file, dirs) = names.split_last().ok_or_else(invalid)?;
        let mut dir = self;
        for name in dirs {
            let entry = dir
                .0
                .entry(name.to_string())
                .or_insert_with(|| (TreeEntry::Dir(Tree::default()), Timestamp::default()));
            dir = match &mut entry.0 {
                TreeEntry::Dir(tree) => tree,
                TreeEntry::File(_) => return Err(conflict()),
            };
        }
        match dir.0.entry(file.to_string()) {
            btree_map::Entry::Vacant(entry) => {
                entry.insert((item, mtime));
                Ok(())
            }
            btree_map::Entry::Occupied(_) => Err(conflict()),
        }
    }

    /// The directory's table, its entries numbered consecutively before those of its
    /// subdirectories, as a parsed volume numbers them. Iterative, so a deep tree cannot
    /// exhaust the stack: directories are numbered in depth-first order, then built from the
    /// deepest up.
    fn build(self, vol: &Arc<Volume>) -> Result<Arc<DirData>, PackageFsError> {
        enum Slot {
            File(FileData),
            /// The index of the subdirectory's table in `tables`.
            Dir(usize),
        }
        let mut tables: Vec<Vec<(String, u64, Slot, Timestamp)>> = Vec::new();
        // A directory to number, and where its parent's table names it.
        let mut pending = vec![(self, None::<(usize, usize)>)];
        while let Some((tree, parent)) = pending.pop() {
            if tree.0.len() as u64 > MAX_DIR_COOKIE {
                return Err(PackageFsError::TooManyEntries);
            }
            let table = tables.len();
            if let Some((at, entry)) = parent {
                tables[at][entry].2 = Slot::Dir(table);
            }
            let first = vol
                .next_ino
                .fetch_add(tree.0.len() as u64, Ordering::Relaxed);
            let mut entries = Vec::with_capacity(tree.0.len());
            let mut subdirs = Vec::new();
            for (i, (ino, (name, (entry, mtime)))) in (first..).zip(tree.0).enumerate() {
                match entry {
                    TreeEntry::File(data) => entries.push((name, ino, Slot::File(data), mtime)),
                    TreeEntry::Dir(sub) => {
                        entries.push((name, ino, Slot::Dir(usize::MAX), mtime));
                        subdirs.push((sub, Some((table, i))));
                    }
                }
            }
            tables.push(entries);
            // The first subdirectory is numbered next, as a recursive walk would.
            pending.extend(subdirs.into_iter().rev());
        }
        // A subdirectory's table comes after its parent's, so building from the end finds
        // every subdirectory built.
        let mut built: Vec<Option<Arc<DirData>>> = (0..tables.len()).map(|_| None).collect();
        for (at, entries) in tables.into_iter().enumerate().rev() {
            let mut subdirs = 0;
            let entries = entries
                .into_iter()
                .map(|(name, ino, slot, mtime)| {
                    let kind = match slot {
                        Slot::File(data) => Kind::File(data),
                        Slot::Dir(table) => {
                            subdirs += 1;
                            Kind::Dir(built[table].take().expect("built before its parent"))
                        }
                    };
                    Child {
                        name: Cow::Owned(name),
                        ino,
                        mtime,
                        kind,
                    }
                })
                .collect::<Vec<_>>();
            let children = Children {
                entries: entries.into_boxed_slice(),
                subdirs,
            };
            built[at] = Some(Arc::new(DirData {
                source: None,
                children: OnceLock::from(Ok(children)),
                vol: vol.clone(),
            }));
        }
        Ok(built[0].take().expect("the root is built"))
    }
}

#[async_trait(?Send)]
impl Filesystem for PackageFs {
    fn info(&self) -> FsInfo {
        FsInfo {
            name: "webc",
            magic: WEBC_MAGIC,
            name_max: NAME_MAX,
            read_only: true,
            dev: None,
            has_btime: false,
            stable: true,
        }
    }

    fn root(&self) -> Arc<dyn Node> {
        Arc::new(PackageNode {
            kind: Kind::Dir(self.root.clone()),
            ino: ROOT_INO,
            mtime: self.root_mtime,
            vol: self.vol.clone(),
            owner: self.owner,
        })
    }

    async fn statfs(&self) -> FsResult<StatFs> {
        // Like squashfs: the image's size, nothing free. The object count is unknown without
        // walking the whole tree, as is the size of a version-independent volume.
        Ok(StatFs {
            block_size: BLOCK as u32,
            blocks: self.vol.size.div_ceil(BLOCK),
            blocks_free: 0,
            blocks_avail: 0,
            files: 0,
            files_free: 0,
            name_max: NAME_MAX as u32,
            fragment_size: BLOCK as u32,
        })
    }
}

/// A directory and, once parsed, its entries.
struct DirData {
    /// Where its entries are, `None` for one built with them.
    source: Option<Source>,
    children: OnceLock<Result<Children, Errno>>,
    vol: Arc<Volume>,
}

/// Where a directory's entries are read from, the first time it is looked up or read.
enum Source {
    /// A directory of a v3 volume's header.
    Header(Directory<'static>),
    /// The directory at `at` of a version-independent volume. `len` is its path's length as
    /// [`PackageFs::from_files`] counts it: the names, and a byte between each two.
    Volume {
        volume: webc::Volume,
        at: Place,
        len: usize,
    },
}

/// Where a version-independent volume has an entry.
enum Place {
    /// Where the header of a WebC v2 or v3 volume keeps it, which reads it without searching
    /// for it from the root.
    Location(Location),
    /// Its path, in a volume without locations.
    Path(PathSegments),
}

/// An entry as a version-independent volume lists it: its name, the SHA-256 the volume records
/// for it, what it is, and where.
type Listed = (PathSegment, Option<[u8; 32]>, Metadata, Place);

impl Place {
    /// The entries of the directory here.
    fn read_dir(&self, volume: &webc::Volume) -> FsResult<Vec<Listed>> {
        Ok(match self {
            Place::Location(location) => provided(|| volume.read_dir_at(location))?
                .into_iter()
                .map(|entry| {
                    let at = Place::Location(entry.location);
                    (entry.name, entry.hash, entry.metadata, at)
                })
                .collect(),
            Place::Path(path) => provided(|| volume.read_dir(path))?
                .into_iter()
                .map(|(name, sha256, metadata)| {
                    let at = Place::Path(path.join(name.clone()));
                    (name, sha256, metadata, at)
                })
                .collect(),
        })
    }

    /// The bytes of the file here.
    fn read_file(&self, volume: &webc::Volume) -> FsResult<OwnedBuffer> {
        match self {
            Place::Location(location) => provided(|| volume.read_file_at(location)),
            Place::Path(path) => provided(|| volume.read_file(path)).map(|(data, _)| data),
        }
    }

    /// The target of the symlink here.
    fn read_link(&self, volume: &webc::Volume) -> FsResult<String> {
        match self {
            Place::Location(location) => provided(|| volume.read_link_at(location)),
            Place::Path(path) => provided(|| volume.read_link(path)).map(|(target, _)| target),
        }
    }
}

struct Children {
    /// In byte order of the names.
    entries: Box<[Child]>,
    subdirs: u32,
}

struct Child {
    /// Borrowed from the volume header, or owned for a built tree or a version-independent
    /// volume.
    name: Cow<'static, str>,
    ino: u64,
    mtime: Timestamp,
    kind: Kind,
}

#[derive(Clone)]
enum Kind {
    Dir(Arc<DirData>),
    File(FileData),
    Symlink(Cow<'static, str>),
}

impl Kind {
    fn file_type(&self) -> FileType {
        match self {
            Kind::Dir(_) => FileType::Directory,
            Kind::File(_) => FileType::Regular,
            Kind::Symlink(_) => FileType::Symlink,
        }
    }
}

impl DirData {
    fn new(source: Source, vol: Arc<Volume>) -> Self {
        Self {
            source: Some(source),
            children: OnceLock::new(),
            vol,
        }
    }

    fn children(&self) -> FsResult<&Children> {
        self.children
            .get_or_init(|| self.parse())
            .as_ref()
            .map_err(|e| *e)
    }

    fn parse(&self) -> FsResult<Children> {
        // A built directory has its table from the start, so only volume directories get here.
        match self.source.as_ref().ok_or(Errno::EIO)? {
            Source::Header(dir) => self.parse_header(dir),
            Source::Volume { volume, at, len } => self.parse_volume(volume, at, *len),
        }
    }

    fn parse_header(&self, dir: &Directory<'static>) -> FsResult<Children> {
        let mut entries = Vec::new();
        let mut subdirs = 0;
        // Mounting decoded every directory already, so this cannot fail on the same bytes.
        let parsed = decode(dir).map_err(|_| Errno::EIO)?;
        // Each entry gets its number exactly once.
        let first = self
            .vol
            .next_ino
            .fetch_add(parsed.len() as u64, Ordering::Relaxed);
        for (ino, (name, hash, entry)) in (first..).zip(parsed) {
            let mtime = v3_mtime(entry.timestamps()).ok_or(Errno::EIO)?;
            let kind = match entry {
                WebcEntry::Dir(dir) => {
                    subdirs += 1;
                    let dir = DirData::new(Source::Header(dir), self.vol.clone());
                    Kind::Dir(Arc::new(dir))
                }
                WebcEntry::File(file) => {
                    Kind::File(FileData::new(file.bytes().clone(), Some(hash)))
                }
                WebcEntry::Symlink(link) => Kind::Symlink(Cow::Borrowed(link.target())),
            };
            entries.push(Child {
                name: Cow::Borrowed(name),
                ino,
                mtime,
                kind,
            });
        }
        Ok(Children {
            entries: entries.into_boxed_slice(),
            subdirs,
        })
    }

    /// The entries `volume` lists for its directory at `at`, checked as [`decode`] checks a
    /// header's: nothing has read them before. A file's bytes stay in the volume until the
    /// file is opened.
    fn parse_volume(&self, volume: &webc::Volume, at: &Place, len: usize) -> FsResult<Children> {
        let mut listed = at.read_dir(volume)?;
        if listed.len() as u64 > MAX_DIR_COOKIE
            || listed.iter().any(|(name, ..)| !valid_name(name.as_str()))
        {
            return Err(Errno::EIO);
        }
        if !listed.is_sorted_by(|a, b| a.0.as_str() < b.0.as_str()) {
            listed.sort_unstable_by(|a, b| a.0.as_str().cmp(b.0.as_str()));
            if listed.windows(2).any(|pair| pair[0].0 == pair[1].0) {
                return Err(Errno::EIO);
            }
        }
        let first = self
            .vol
            .next_ino
            .fetch_add(listed.len() as u64, Ordering::Relaxed);
        let mut entries = Vec::with_capacity(listed.len());
        let mut subdirs = 0;
        for (ino, (name, sha256, metadata, at)) in (first..).zip(listed) {
            // The bound on a path's length bounds the depth, which dropping the tree recurses
            // through, even when a provider repeats a directory forever.
            let len = len + usize::from(len != 0) + name.as_str().len();
            if len >= PATH_MAX {
                return Err(Errno::EIO);
            }
            let kind = match metadata {
                Metadata::Dir { .. } => {
                    subdirs += 1;
                    let volume = volume.clone();
                    let source = Source::Volume { volume, at, len };
                    Kind::Dir(Arc::new(DirData::new(source, self.vol.clone())))
                }
                Metadata::File { length, .. } => {
                    Kind::File(FileData::of_volume(volume.clone(), at, length, sha256))
                }
                Metadata::Symlink { target_length, .. } => {
                    let target = at.read_link(volume)?;
                    if target.len() != target_length {
                        return Err(Errno::EIO);
                    }
                    Kind::Symlink(Cow::Owned(target))
                }
            };
            entries.push(Child {
                name: Cow::Owned(name.as_str().to_owned()),
                ino,
                mtime: webc_mtime(metadata),
                kind,
            });
        }
        Ok(Children {
            entries: entries.into_boxed_slice(),
            subdirs,
        })
    }
}

/// What `read` gives of a version-independent volume, whose provider is as untrusted as an
/// image: a miss is an I/O error, as a panic is where panics unwind.
fn provided<T>(read: impl FnOnce() -> Option<T>) -> FsResult<T> {
    std::panic::catch_unwind(AssertUnwindSafe(read))
        .ok()
        .flatten()
        .ok_or(Errno::EIO)
}

type Entries = Vec<(&'static str, [u8; 32], WebcEntry<'static>)>;

/// The entries of `dir` in name order, checked: each decodes, and each name is a single valid
/// file name that occurs once.
fn decode(dir: &Directory<'static>) -> Result<Entries, &'static str> {
    // webc 12 panics on some malformed entries instead of failing: a file whose data starts
    // past its end slices the data section backwards, and a header number above `usize::MAX`
    // on a 32-bit host. Contain that as a malformed image; it only works where panics unwind,
    // so webc itself must check these.
    let decoded = std::panic::catch_unwind(AssertUnwindSafe(|| {
        dir.entries().collect::<Result<Entries, _>>()
    }));
    let mut entries = decoded
        .map_err(|_| "an entry lies outside the volume")?
        .map_err(|_| "an entry cannot be decoded")?;
    if entries.iter().any(|(name, ..)| !valid_name(name)) {
        return Err("an entry's name is not a file name");
    }
    if entries.len() as u64 > MAX_DIR_COOKIE {
        return Err("a directory has too many entries");
    }
    // The writer emits names in order; a foreign image that does not still gets lookups.
    if !entries.is_sorted_by(|a, b| a.0 < b.0) {
        entries.sort_unstable_by(|a, b| a.0.cmp(b.0));
        if entries.windows(2).any(|pair| pair[0].0 == pair[1].0) {
            return Err("a directory has a name twice");
        }
    }
    Ok(entries)
}

/// A name a directory entry may have (what `getname` and `lookup` accept).
fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= NAME_MAX
        && name != "."
        && name != ".."
        && !name.bytes().any(|b| b == b'/' || b == 0)
}

/// Decodes every directory under `root` once. A tree has at most one entry per
/// `MIN_ENTRY_SIZE` bytes of a `volume_size`-byte volume; more means directories are shared or
/// loop, which would make the tree unbounded.
fn validate(root: &Directory<'static>, volume_size: u64) -> Result<(), PackageFsError> {
    let mut budget = volume_size / MIN_ENTRY_SIZE;
    let mut pending = vec![root.clone()];
    while let Some(dir) = pending.pop() {
        let entries = decode(&dir).map_err(PackageFsError::Malformed)?;
        budget = budget
            .checked_sub(entries.len() as u64)
            .ok_or(PackageFsError::Malformed("directories are shared or loop"))?;
        pending.extend(
            entries
                .into_iter()
                .filter_map(|(_, _, entry)| entry.into_dir()),
        );
    }
    Ok(())
}

fn v3_mtime(timestamps: webc::v3::Timestamps) -> Option<Timestamp> {
    let modified = timestamps
        .modified
        .duration_since(SystemTime::UNIX_EPOCH)
        .ok()?;
    if modified.is_zero() {
        return Some(WEBC_MTIME_FALLBACK);
    }
    Some(Timestamp::new(
        modified.as_secs().try_into().ok()?,
        modified.subsec_nanos(),
    ))
}

/// Legacy path metadata and the initial cached descriptor stat used one second for
/// missing or epoch WebC mtimes.
fn webc_mtime(metadata: Metadata) -> Timestamp {
    let mtime = metadata.timestamps().map_or(0, |times| times.modified());
    if mtime == 0 {
        return WEBC_MTIME_FALLBACK;
    }
    Timestamp::new(
        (mtime / NANOS_PER_SECOND) as i64,
        (mtime % NANOS_PER_SECOND) as u32,
    )
}

/// A file, directory or symlink of the volume.
pub struct PackageNode {
    kind: Kind,
    ino: u64,
    mtime: Timestamp,
    vol: Arc<Volume>,
    owner: (u32, u32),
}

impl PackageNode {
    fn dir(&self) -> FsResult<&Arc<DirData>> {
        match &self.kind {
            Kind::Dir(dir) => Ok(dir),
            _ => Err(Errno::ENOTDIR),
        }
    }
}

#[async_trait(?Send)]
impl Node for PackageNode {
    fn ino(&self) -> u64 {
        self.ino
    }

    fn file_type(&self) -> FileType {
        self.kind.file_type()
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    async fn getattr(&self) -> FsResult<Attr> {
        let (mode, nlink, size) = match &self.kind {
            Kind::Dir(dir) => (DIR_MODE, 2 + dir.children()?.subdirs, BLOCK),
            Kind::File(file) => (FILE_MODE, 1, file.len()),
            Kind::Symlink(target) => (SYMLINK_MODE, 1, target.len() as u64),
        };
        let epoch = Timestamp::default();
        Ok(Attr {
            ino: self.ino,
            file_type: self.kind.file_type(),
            mode,
            nlink,
            uid: self.owner.0,
            gid: self.owner.1,
            rdev: Device::default(),
            size,
            blocks: size.div_ceil(512),
            blksize: BLOCK as u32,
            atime: epoch,
            mtime: self.mtime,
            ctime: epoch,
            btime: None,
            dev: None,
        })
    }

    async fn setattr(&self, _attr: &SetAttr) -> FsResult<Attr> {
        Err(Errno::EROFS)
    }

    async fn lookup(&self, name: &[u8]) -> FsResult<Arc<dyn Node>> {
        let children = self.dir()?.children()?;
        let index = children
            .entries
            .binary_search_by(|c| c.name.as_bytes().cmp(name))
            .map_err(|_| Errno::ENOENT)?;
        let child = &children.entries[index];
        Ok(Arc::new(PackageNode {
            kind: child.kind.clone(),
            ino: child.ino,
            mtime: child.mtime,
            vol: self.vol.clone(),
            owner: self.owner,
        }))
    }

    async fn create(&self, _name: &[u8], _new: &NewNode<'_>) -> FsResult<Arc<dyn Node>> {
        self.dir()?;
        Err(Errno::EROFS)
    }

    async fn create_unnamed(
        &self,
        _new: &NewNode<'_>,
        _options: OpenOptions,
    ) -> FsResult<(Arc<dyn Node>, Box<dyn Handle>)> {
        Err(Errno::EROFS)
    }

    async fn link(&self, _name: &[u8], _target: &Arc<dyn Node>) -> FsResult<()> {
        self.dir()?;
        Err(Errno::EROFS)
    }

    async fn unlink(&self, _name: &[u8]) -> FsResult<()> {
        self.dir()?;
        Err(Errno::EROFS)
    }

    async fn rmdir(&self, _name: &[u8]) -> FsResult<()> {
        self.dir()?;
        Err(Errno::EROFS)
    }

    async fn rename(
        &self,
        _name: &[u8],
        _new_dir: &Arc<dyn Node>,
        _new_name: &[u8],
        _mode: RenameMode,
    ) -> FsResult<()> {
        self.dir()?;
        Err(Errno::EROFS)
    }

    async fn readlink(&self) -> FsResult<Vec<u8>> {
        match &self.kind {
            Kind::Symlink(target) => Ok(target.as_bytes().to_vec()),
            _ => Err(Errno::EINVAL),
        }
    }

    async fn open(&self, options: OpenOptions) -> FsResult<Box<dyn Handle>> {
        if options.write {
            return Err(Errno::EROFS);
        }
        Ok(match &self.kind {
            Kind::Dir(dir) => Box::new(DirHandle(dir.clone())),
            Kind::File(file) => Box::new(FileHandle {
                data: file.data()?.clone(),
                hash: file.hash.clone(),
            }),
            Kind::Symlink(_) => return Err(Errno::ELOOP),
        })
    }

    async fn getxattr(&self, _name: &[u8]) -> FsResult<Vec<u8>> {
        Err(Errno::ENODATA)
    }

    async fn setxattr(&self, _name: &[u8], _value: &[u8], _how: XattrSet) -> FsResult<()> {
        Err(Errno::EROFS)
    }

    async fn listxattr(&self) -> FsResult<Vec<Vec<u8>>> {
        Ok(Vec::new())
    }

    async fn removexattr(&self, _name: &[u8]) -> FsResult<()> {
        Err(Errno::EROFS)
    }
}

/// A regular file's bytes and the SHA-256 its source records for them, if any.
#[derive(Clone)]
struct FileData {
    bytes: Bytes,
    hash: ContentHashCell,
}

#[derive(Clone)]
enum Bytes {
    /// A slice of the container's buffer, or a buffer the tree was built with.
    Held(Arc<OwnedBuffer>),
    /// Still in a version-independent volume, until the file is first opened.
    Volume(Arc<VolumeFile>),
}

/// A file of a version-independent volume.
struct VolumeFile {
    volume: webc::Volume,
    at: Place,
    /// The length the file's directory lists for it.
    length: usize,
    data: OnceLock<Result<Arc<OwnedBuffer>, Errno>>,
}

impl FileData {
    fn new(data: OwnedBuffer, sha256: Option<[u8; 32]>) -> Self {
        let (bytes, hash) = (Bytes::Held(Arc::new(data)), ContentHash::cell(sha256));
        Self { bytes, hash }
    }

    fn of_volume(volume: webc::Volume, at: Place, length: usize, sha256: Option<[u8; 32]>) -> Self {
        let file = VolumeFile {
            volume,
            at,
            length,
            data: OnceLock::new(),
        };
        Self {
            bytes: Bytes::Volume(Arc::new(file)),
            hash: ContentHash::cell(sha256),
        }
    }

    fn len(&self) -> u64 {
        match &self.bytes {
            Bytes::Held(data) => data.len() as u64,
            Bytes::Volume(file) => file.length as u64,
        }
    }

    /// The file's bytes. A volume's are read once, and must be as long as its directory
    /// listed.
    fn data(&self) -> FsResult<&Arc<OwnedBuffer>> {
        let file = match &self.bytes {
            Bytes::Held(data) => return Ok(data),
            Bytes::Volume(file) => file,
        };
        let read = || {
            let data = file.at.read_file(&file.volume)?;
            match data.len() == file.length {
                true => Ok(Arc::new(data)),
                false => Err(Errno::EIO),
            }
        };
        file.data.get_or_init(read).as_ref().map_err(|e| *e)
    }
}

/// An open regular file.
struct FileHandle {
    data: Arc<OwnedBuffer>,
    hash: ContentHashCell,
}

#[async_trait(?Send)]
impl Handle for FileHandle {
    async fn read_at(&self, buf: &mut [u8], offset: u64) -> FsResult<usize> {
        let data = self.data.as_slice();
        let Some(rest) = usize::try_from(offset).ok().and_then(|o| data.get(o..)) else {
            return Ok(0);
        };
        let n = rest.len().min(buf.len());
        buf[..n].copy_from_slice(&rest[..n]);
        Ok(n)
    }

    /// The buffer itself: a volume never changes.
    async fn shared_contents(&self) -> Option<SharedContents> {
        Some(SharedContents {
            bytes: self.data.clone(),
            hash: self.hash.clone(),
        })
    }

    async fn write_at(&self, _data: &[u8], _offset: u64) -> FsResult<usize> {
        Err(Errno::EROFS)
    }

    async fn append(&self, _data: &[u8]) -> FsResult<(u64, usize)> {
        Err(Errno::EROFS)
    }

    async fn allocate(&self, _mode: AllocMode, _offset: u64, _len: u64) -> FsResult<()> {
        Err(Errno::EROFS)
    }

    async fn set_size(&self, _size: u64) -> FsResult<()> {
        Err(Errno::EROFS)
    }
}

/// An open directory. Cookies are positions in the name-ordered table, which never changes.
struct DirHandle(Arc<DirData>);

#[async_trait(?Send)]
impl Handle for DirHandle {
    async fn readdir(&self, cookie: u64, sink: &mut dyn DirSink) -> FsResult<()> {
        let entries = &self.0.children()?.entries;
        let start = usize::try_from(cookie).unwrap_or(usize::MAX);
        for (i, child) in entries.iter().enumerate().skip(start) {
            let entry = DirEntry {
                name: child.name.as_bytes(),
                ino: child.ino,
                file_type: child.kind.file_type(),
                next: i as u64 + 1,
            };
            if !sink.push(entry) {
                break;
            }
        }
        Ok(())
    }
}

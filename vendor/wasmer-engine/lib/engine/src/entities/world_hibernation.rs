//! Scale-to-zero hibernation images for [`WorldSlot`]s (`AGT-21`).
//!
//! [`WorldSlot::hibernate_to_file`] writes a world to a `.whib` file: a small
//! authenticated header (identity, globals, tables and embedder context)
//! followed by raw linear memory at a 64 KiB aligned offset. All-zero 4 KiB
//! chunks are left as file holes. After the caller drops the slot, the world
//! holds no memory in the process.
//!
//! [`WorldSlot::wake_from_file`] verifies the header and maps the memory region
//! `MAP_PRIVATE` without reading it, so wake cost depends on the metadata size,
//! not the heap size. Pages fault in from the page cache or disk on first
//! touch; guest writes stay private and never reach the file.
//!
//! An image is immutable: each hibernation writes a new file and renames it
//! into place. Keep image directories private to the worker. The header
//! digest detects corruption but does not authenticate origin; use SEC-14
//! encryption for untrusted storage.

use std::fs::{self, File, OpenOptions};
use std::os::unix::fs::{FileExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use wasmer_types::Pages;
use wasmer_vm::CowMemoryBuffer;

use super::world_checkpoint::{
    ByteReader, decode_instance_group, encode_instance_group, is_all_zero_4k,
    write_len_prefixed_str, write_u64_usize,
};
use crate::{CHECKPOINT_CHUNK_SIZE, Engine, WorldSlot};

/// 8-byte magic of a [`WorldSlot`] hibernation image (`.whib`).
pub const WORLD_HIBERNATION_MAGIC: [u8; 8] = *b"WHIBIMG\0";

/// Current hibernation image format version.
pub const WORLD_HIBERNATION_FORMAT_VERSION: u16 = 1;

/// Alignment of the memory region inside the image (one Wasm page, a multiple
/// of every supported host page size).
pub const HIBERNATION_MEMORY_ALIGNMENT: u64 = 65_536;

const ENDIANNESS_LITTLE: u8 = b'L';
const DIGEST_LEN: usize = 32;
const MAX_WASM32_PAGES: u32 = 65_536;
const MAX_HEADER_STRING_BYTES: usize = 2_048;
const FIRST_READ_BYTES: usize = 64 * 1024;
const VERIFY_READ_BYTES: usize = 1 << 20;
// Smaller zero runs are not worth a system call each.
const MIN_HOLE_BYTES: usize = 16 * 1024;
/// Default bound on group plus context metadata read during wake.
pub const DEFAULT_MAX_HIBERNATION_METADATA_BYTES: usize = 256 << 20;

/// Why a hibernation or wake failed. The original image is never modified.
#[derive(Debug)]
pub enum HibernationError {
    /// A file system call failed.
    Io {
        /// Path involved.
        path: PathBuf,
        /// Underlying error.
        source: std::io::Error,
    },
    /// The file is shorter than its header says.
    Truncated {
        /// Bytes the header requires.
        expected: u64,
        /// Bytes present on disk.
        actual: u64,
    },
    /// The header, metadata or memory do not match their recorded digests or bounds.
    Corrupt(String),
    /// The image was made for a different architecture or engine.
    Incompatible(String),
    /// The image is valid but is not the world the caller expected.
    StateMismatch {
        /// Digest the caller expected.
        expected: [u8; 32],
        /// Digest recorded in the image.
        found: [u8; 32],
    },
    /// Mapping or allocating linear memory failed.
    Memory(String),
    /// The embedder context could not be encoded or decoded.
    Context(String),
}

impl std::fmt::Display for HibernationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io { path, source } => {
                write!(f, "hibernation I/O on `{}`: {source}", path.display())
            }
            Self::Truncated { expected, actual } => {
                write!(
                    f,
                    "hibernation image truncated: needs {expected} bytes, found {actual}"
                )
            }
            Self::Corrupt(msg) => write!(f, "hibernation image corrupt: {msg}"),
            Self::Incompatible(msg) => write!(f, "hibernation image incompatible: {msg}"),
            Self::StateMismatch { .. } => write!(f, "hibernation image holds a different world"),
            Self::Memory(msg) => write!(f, "hibernation memory mapping failed: {msg}"),
            Self::Context(msg) => write!(f, "hibernation context: {msg}"),
        }
    }
}

impl std::error::Error for HibernationError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}

fn io_error(path: &Path) -> impl FnOnce(std::io::Error) -> HibernationError + '_ {
    move |source| HibernationError::Io {
        path: path.to_path_buf(),
        source,
    }
}

/// Options for [`WorldSlot::hibernate_to_file`].
#[derive(Clone, Copy, Debug)]
pub struct HibernateOptions {
    /// `fsync` the image and its directory before returning. Default `true`.
    pub durable: bool,
    /// Ask the kernel not to keep the written pages cached, so the idle world
    /// also leaves the page cache. The next wake then reads from disk.
    /// Default `false`.
    pub drop_page_cache: bool,
}

impl Default for HibernateOptions {
    fn default() -> Self {
        Self {
            durable: true,
            drop_page_cache: false,
        }
    }
}

/// How much of an image [`WorldSlot::wake_from_file`] checks before mapping it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WakeVerification {
    /// Header and metadata digest, exact file length, architecture, engine and
    /// the expected world digest. Memory pages are not read (the fast path).
    #[default]
    Metadata,
    /// Everything in `Metadata`, plus a digest of the whole memory region read
    /// with `pread` (pages enter the page cache, not this process's memory).
    Full,
}

/// Options for [`WorldSlot::wake_from_file`].
#[derive(Clone, Copy, Debug)]
pub struct WakeOptions {
    /// Refuse the image unless it holds exactly this world.
    pub expected_world_state_digest: Option<[u8; 32]>,
    /// Integrity checks to run before mapping.
    pub verification: WakeVerification,
    /// Reserve this many pages instead of the recorded reservation (never fewer than used).
    pub reservation_override: Option<Pages>,
    /// Refuse images whose globals, tables and context exceed this many bytes.
    pub max_metadata_bytes: usize,
    /// Ask the OS to start reading the memory region into the page cache in
    /// the background when waking. It does not make pages resident in this
    /// process; it only shortens first-touch faults when the image is cold.
    pub prefetch: bool,
}

impl Default for WakeOptions {
    fn default() -> Self {
        Self {
            expected_world_state_digest: None,
            verification: WakeVerification::Metadata,
            reservation_override: None,
            max_metadata_bytes: DEFAULT_MAX_HIBERNATION_METADATA_BYTES,
            prefetch: true,
        }
    }
}

/// What the host keeps for a hibernated world. Hold `world_state_digest` so a
/// wake can refuse a valid image of another world.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HibernationReceipt {
    /// Final image path.
    pub path: PathBuf,
    /// Digest binding memory, globals, tables and context.
    pub world_state_digest: [u8; 32],
    /// `BLAKE3` of the raw linear memory region.
    pub memory_digest: [u8; 32],
    /// Committed Wasm pages.
    pub used_pages: Pages,
    /// Logical file length in bytes.
    pub file_bytes: u64,
    /// Header plus metadata bytes before the memory region.
    pub header_bytes: u64,
    /// Non-zero 4 KiB chunks written (the rest are holes).
    pub non_zero_chunks: u64,
}

/// Parsed and verified header of a hibernation image.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HibernationHeader {
    /// Committed Wasm pages.
    pub used_pages: Pages,
    /// Recorded reservation.
    pub reservation_pages: Pages,
    /// Host architecture that wrote the image.
    pub arch: String,
    /// [`Engine::deterministic_id`] of the writer.
    pub engine_deterministic_id: String,
    /// Byte offset of the memory region.
    pub memory_offset: u64,
    /// Byte length of the memory region.
    pub memory_bytes: u64,
    /// `BLAKE3` of the memory region.
    pub memory_digest: [u8; 32],
    /// Digest binding memory, globals, tables and context.
    pub world_state_digest: [u8; 32],
}

struct ParsedImage {
    header: HibernationHeader,
    group: Vec<u8>,
    context: Vec<u8>,
}

fn state_digest(
    used_pages: Pages,
    memory_digest: &[u8; 32],
    group: &[u8],
    context: &[u8],
) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"wasmer-world-hibernate-v1\0");
    hasher.update(&used_pages.pages().to_le_bytes());
    hasher.update(memory_digest);
    hasher.update(blake3::hash(group).as_bytes());
    hasher.update(blake3::hash(context).as_bytes());
    *hasher.finalize().as_bytes()
}

fn align_up(value: u64) -> Option<u64> {
    value
        .checked_add(HIBERNATION_MEMORY_ALIGNMENT - 1)
        .map(|v| v / HIBERNATION_MEMORY_ALIGNMENT * HIBERNATION_MEMORY_ALIGNMENT)
}

fn corrupt(msg: impl Into<String>) -> HibernationError {
    HibernationError::Corrupt(msg.into())
}

fn temp_path(path: &Path) -> Result<PathBuf, HibernationError> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let name = path.file_name().ok_or_else(|| {
        HibernationError::Context(format!("`{}` has no file name", path.display()))
    })?;
    let mut tmp = std::ffi::OsString::from(".");
    tmp.push(name);
    tmp.push(format!(
        ".{}.{}.tmp",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    Ok(path.with_file_name(tmp))
}

/// Write `memory` into `file` at `offset`, leaving all-zero chunks as holes,
/// and return (`BLAKE3` of the whole region, non-zero chunk count).
fn write_sparse_memory(
    file: &File,
    path: &Path,
    memory: &[u8],
    offset: u64,
) -> Result<([u8; 32], u64), HibernationError> {
    // Hash on a second thread while this one writes: the two are independent
    // and each takes about as long as the other for a 32 MiB heap.
    std::thread::scope(|scope| {
        let hashing = scope.spawn(|| *blake3::hash(memory).as_bytes());
        let non_zero = write_non_zero_runs(file, path, memory, offset)?;
        let digest = hashing
            .join()
            .map_err(|_| HibernationError::Memory("memory hashing thread panicked".to_string()))?;
        Ok((digest, non_zero))
    })
}

/// Write the non-zero 4 KiB runs of `memory` at `offset` and make sure the
/// zero runs of at least `MIN_HOLE_BYTES` occupy no disk blocks.
fn write_non_zero_runs(
    file: &File,
    path: &Path,
    memory: &[u8],
    offset: u64,
) -> Result<u64, HibernationError> {
    let mut non_zero = 0u64;
    let mut run: Option<usize> = None;
    let flush = |start: usize, end: usize| -> Result<(), HibernationError> {
        file.write_all_at(&memory[start..end], offset + start as u64)
            .map_err(io_error(path))
    };
    let mut hole: Option<usize> = None;
    let punch = |start: usize, end: usize| -> Result<(), HibernationError> {
        if end - start < MIN_HOLE_BYTES {
            return Ok(());
        }
        wasmer_vm::ensure_hole(file, offset + start as u64, (end - start) as u64)
            .map_err(io_error(path))
    };
    for (i, chunk) in memory
        .as_chunks::<CHECKPOINT_CHUNK_SIZE>()
        .0
        .iter()
        .enumerate()
    {
        let at = i * CHECKPOINT_CHUNK_SIZE;
        if is_all_zero_4k(chunk) {
            if let Some(start) = run.take() {
                flush(start, at)?;
            }
            hole.get_or_insert(at);
        } else {
            if let Some(start) = hole.take() {
                punch(start, at)?;
            }
            non_zero += 1;
            run.get_or_insert(at);
        }
    }
    if let Some(start) = run {
        flush(start, memory.len())?;
    }
    if let Some(start) = hole {
        punch(start, memory.len())?;
    }
    Ok(non_zero)
}

fn sync_dir(path: &Path) -> Result<(), HibernationError> {
    let dir = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    File::open(dir)
        .and_then(|d| d.sync_all())
        .map_err(io_error(dir))
}

fn read_exact_at(
    file: &File,
    path: &Path,
    buf: &mut [u8],
    at: u64,
) -> Result<(), HibernationError> {
    file.read_exact_at(buf, at).map_err(io_error(path))
}

fn parse_image(
    file: &File,
    path: &Path,
    max_metadata_bytes: usize,
) -> Result<ParsedImage, HibernationError> {
    let file_len = file.metadata().map_err(io_error(path))?.len();
    let first_len = usize::try_from(file_len.min(FIRST_READ_BYTES as u64))
        .map_err(|_| corrupt("file length overflow"))?;
    let mut buf = vec![0u8; first_len];
    read_exact_at(file, path, &mut buf, 0)?;
    // Any read past the bytes we hold means the file is shorter than its header.
    let short = |need: u64| HibernationError::Truncated {
        expected: need,
        actual: file_len,
    };
    if buf.len() < 8 || buf[..8] != WORLD_HIBERNATION_MAGIC {
        return Err(if buf.len() < 8 {
            short(8)
        } else {
            corrupt("bad magic")
        });
    }
    let mut r = ByteReader::new(&buf);
    let fixed = (|| -> Result<_, String> {
        let _ = r.read_exact(8)?;
        let version = r.read_u16()?;
        let endian = r.read_u8()?;
        let _flags = r.read_u8()?;
        let used = r.read_u32()?;
        let reserved = r.read_u32()?;
        let arch = r.read_len_prefixed_str(MAX_HEADER_STRING_BYTES)?;
        let engine = r.read_len_prefixed_str(MAX_HEADER_STRING_BYTES)?;
        let memory_offset = r.read_u64_usize()? as u64;
        let memory_bytes = r.read_u64_usize()? as u64;
        let group_len = r.read_u64_usize()?;
        let context_len = r.read_u64_usize()?;
        let memory_digest = r.read_array_32()?;
        let world_digest = r.read_array_32()?;
        Ok((
            version,
            endian,
            used,
            reserved,
            arch,
            engine,
            memory_offset,
            memory_bytes,
            group_len,
            context_len,
            memory_digest,
            world_digest,
        ))
    })();
    let (
        version,
        endian,
        used,
        reserved,
        arch,
        engine,
        memory_offset,
        memory_bytes,
        group_len,
        context_len,
        memory_digest,
        world_state_digest,
    ) = fixed.map_err(|e| {
        if (buf.len() as u64) < file_len {
            corrupt(e)
        } else {
            short(FIRST_READ_BYTES as u64)
        }
    })?;
    let fixed_end = r.pos();
    if version != WORLD_HIBERNATION_FORMAT_VERSION {
        return Err(HibernationError::Incompatible(format!(
            "format version {version}, expected {WORLD_HIBERNATION_FORMAT_VERSION}"
        )));
    }
    if endian != ENDIANNESS_LITTLE {
        return Err(corrupt("unsupported endianness tag"));
    }
    if used > MAX_WASM32_PAGES || reserved > MAX_WASM32_PAGES || used > reserved {
        return Err(corrupt(format!("invalid page counts {used}/{reserved}")));
    }
    let used_pages = Pages::try_from_pages(used).map_err(|e| corrupt(e.to_string()))?;
    let reservation_pages = Pages::try_from_pages(reserved).map_err(|e| corrupt(e.to_string()))?;
    if memory_bytes != used_pages.bytes().0 as u64 {
        return Err(corrupt("memory length does not match used pages"));
    }
    let metadata = group_len
        .checked_add(context_len)
        .filter(|&m| m <= max_metadata_bytes)
        .ok_or_else(|| corrupt("metadata exceeds configured limit"))?;
    let header_end = (fixed_end as u64)
        .checked_add(metadata as u64)
        .and_then(|v| v.checked_add(DIGEST_LEN as u64))
        .ok_or_else(|| corrupt("header length overflow"))?;
    if !memory_offset.is_multiple_of(HIBERNATION_MEMORY_ALIGNMENT)
        || align_up(header_end) != Some(memory_offset)
    {
        return Err(corrupt("memory offset does not follow the header"));
    }
    let expected_len = memory_offset
        .checked_add(memory_bytes)
        .ok_or_else(|| corrupt("file length overflow"))?;
    if file_len < expected_len {
        return Err(short(expected_len));
    }
    if file_len > expected_len {
        return Err(corrupt(format!(
            "{} unexpected trailing bytes",
            file_len - expected_len
        )));
    }
    let header_len = usize::try_from(header_end).map_err(|_| corrupt("header too large"))?;
    if header_len > buf.len() {
        let old = buf.len();
        buf.resize(header_len, 0);
        read_exact_at(file, path, &mut buf[old..], old as u64)?;
    }
    let body = header_len - DIGEST_LEN;
    if blake3::hash(&buf[..body]).as_bytes() != &buf[body..header_len] {
        return Err(corrupt("header digest mismatch"));
    }
    let group = buf[fixed_end..fixed_end + group_len].to_vec();
    let context = buf[fixed_end + group_len..body].to_vec();
    if state_digest(used_pages, &memory_digest, &group, &context) != world_state_digest {
        return Err(corrupt("world digest does not match its parts"));
    }
    Ok(ParsedImage {
        header: HibernationHeader {
            used_pages,
            reservation_pages,
            arch,
            engine_deterministic_id: engine,
            memory_offset,
            memory_bytes,
            memory_digest,
            world_state_digest,
        },
        group,
        context,
    })
}

fn verify_memory_region(
    file: &File,
    path: &Path,
    header: &HibernationHeader,
) -> Result<(), HibernationError> {
    let mut hasher = blake3::Hasher::new();
    let mut buf = vec![0u8; VERIFY_READ_BYTES];
    let mut done = 0u64;
    while done < header.memory_bytes {
        let n = usize::try_from((header.memory_bytes - done).min(VERIFY_READ_BYTES as u64))
            .map_err(|_| corrupt("read size overflow"))?;
        read_exact_at(file, path, &mut buf[..n], header.memory_offset + done)?;
        hasher.update(&buf[..n]);
        done += n as u64;
    }
    if hasher.finalize().as_bytes() != &header.memory_digest {
        return Err(corrupt("memory digest mismatch"));
    }
    Ok(())
}

/// Fully verify a hibernation image without mapping it: header, metadata,
/// length and a digest of every memory byte.
pub fn verify_hibernation_image(
    path: impl AsRef<Path>,
) -> Result<HibernationHeader, HibernationError> {
    let path = path.as_ref();
    let file = File::open(path).map_err(io_error(path))?;
    let parsed = parse_image(&file, path, DEFAULT_MAX_HIBERNATION_METADATA_BYTES)?;
    verify_memory_region(&file, path, &parsed.header)?;
    Ok(parsed.header)
}

impl<C> WorldSlot<C> {
    /// Write this world to an immutable hibernation image at `path`.
    ///
    /// The image is written to a private temporary file in the same directory
    /// and renamed into place, so a crash never leaves a partial image at
    /// `path`. Drop the slot afterwards to release its memory; wake it with
    /// [`WorldSlot::wake_from_file`].
    pub fn hibernate_to_file(
        &self,
        engine: &Engine,
        path: impl AsRef<Path>,
        options: HibernateOptions,
        encode_ctx: impl FnOnce(&C) -> Result<Vec<u8>, String>,
    ) -> Result<HibernationReceipt, HibernationError> {
        let path = path.as_ref();
        let context = encode_ctx(self.context()).map_err(HibernationError::Context)?;
        let group = encode_instance_group(self.group());
        let used_pages = self.used_pages();
        let reservation_pages = self.reservation_pages().max(used_pages);
        let memory = self.memory().as_slice();
        if !memory.len().is_multiple_of(CHECKPOINT_CHUNK_SIZE) {
            return Err(HibernationError::Memory(
                "memory length is not chunk aligned".into(),
            ));
        }

        let mut header = Vec::with_capacity(256 + group.len() + context.len());
        let fixed = (|| -> Result<(), String> {
            header.extend_from_slice(&WORLD_HIBERNATION_MAGIC);
            header.extend_from_slice(&WORLD_HIBERNATION_FORMAT_VERSION.to_le_bytes());
            header.push(ENDIANNESS_LITTLE);
            header.push(0);
            header.extend_from_slice(&used_pages.pages().to_le_bytes());
            header.extend_from_slice(&reservation_pages.pages().to_le_bytes());
            write_len_prefixed_str(&mut header, std::env::consts::ARCH)?;
            write_len_prefixed_str(&mut header, &engine.deterministic_id())?;
            Ok(())
        })();
        fixed.map_err(HibernationError::Context)?;
        // Offsets and digests are patched in after the memory is written.
        let lengths_at = header.len();
        header.resize(lengths_at + 4 * 8 + 2 * DIGEST_LEN, 0);
        header.extend_from_slice(&group);
        header.extend_from_slice(&context);
        let header_end = header.len() as u64 + DIGEST_LEN as u64;
        let memory_offset =
            align_up(header_end).ok_or_else(|| corrupt("header length overflow"))?;
        let memory_bytes = memory.len() as u64;

        let tmp = temp_path(path)?;
        let result = (|| -> Result<HibernationReceipt, HibernationError> {
            let file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&tmp)
                .map_err(io_error(&tmp))?;
            if options.drop_page_cache {
                wasmer_vm::drop_file_cache(&file).map_err(io_error(&tmp))?;
            }
            file.set_len(memory_offset + memory_bytes)
                .map_err(io_error(&tmp))?;
            let (memory_digest, non_zero_chunks) =
                write_sparse_memory(&file, &tmp, memory, memory_offset)?;
            let world_state_digest = state_digest(used_pages, &memory_digest, &group, &context);

            let mut lengths = Vec::with_capacity(4 * 8 + 2 * DIGEST_LEN);
            for v in [
                memory_offset as usize,
                memory_bytes as usize,
                group.len(),
                context.len(),
            ] {
                write_u64_usize(&mut lengths, v).map_err(HibernationError::Context)?;
            }
            lengths.extend_from_slice(&memory_digest);
            lengths.extend_from_slice(&world_state_digest);
            header[lengths_at..lengths_at + lengths.len()].copy_from_slice(&lengths);
            let mac = blake3::hash(&header);
            header.extend_from_slice(mac.as_bytes());
            file.write_all_at(&header, 0).map_err(io_error(&tmp))?;
            if options.durable {
                file.sync_all().map_err(io_error(&tmp))?;
            }
            if options.drop_page_cache {
                wasmer_vm::drop_file_cache(&file).map_err(io_error(&tmp))?;
            }
            Ok(HibernationReceipt {
                path: path.to_path_buf(),
                world_state_digest,
                memory_digest,
                used_pages,
                file_bytes: memory_offset + memory_bytes,
                header_bytes: memory_offset,
                non_zero_chunks,
            })
        })()
        .and_then(|receipt| {
            fs::rename(&tmp, path).map_err(io_error(path))?;
            if options.durable {
                sync_dir(path)?;
            }
            Ok(receipt)
        });
        if result.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        result
    }

    /// Wake a world from a hibernation image by mapping its memory on demand.
    ///
    /// Verification runs before any memory is reserved. The returned slot's
    /// memory is a private mapping of the file: touching a page faults it in,
    /// writes never reach the file. The file must stay unmodified while the
    /// slot, or any slot or working memory mounted from it, is alive.
    pub fn wake_from_file(
        engine: &Engine,
        path: impl AsRef<Path>,
        options: &WakeOptions,
        decode_ctx: impl FnOnce(&[u8]) -> Result<C, String>,
    ) -> Result<Self, HibernationError> {
        let path = path.as_ref();
        let file = File::open(path).map_err(io_error(path))?;
        let parsed = parse_image(&file, path, options.max_metadata_bytes)?;
        let header = &parsed.header;
        if header.arch != std::env::consts::ARCH {
            return Err(HibernationError::Incompatible(format!(
                "image architecture `{}`, host `{}`",
                header.arch,
                std::env::consts::ARCH
            )));
        }
        let engine_id = engine.deterministic_id();
        if header.engine_deterministic_id != engine_id {
            return Err(HibernationError::Incompatible(format!(
                "image engine `{}`, host engine `{engine_id}`",
                header.engine_deterministic_id
            )));
        }
        if let Some(expected) = options.expected_world_state_digest
            && expected != header.world_state_digest
        {
            return Err(HibernationError::StateMismatch {
                expected,
                found: header.world_state_digest,
            });
        }
        if options.verification == WakeVerification::Full {
            verify_memory_region(&file, path, header)?;
        }
        let group = decode_instance_group(&parsed.group).map_err(HibernationError::Corrupt)?;
        let context = decode_ctx(&parsed.context).map_err(HibernationError::Context)?;
        let reservation = options
            .reservation_override
            .unwrap_or(header.reservation_pages)
            .max(header.used_pages);
        if options.prefetch {
            // Only a hint: when it fails, pages still fault in on demand.
            let _ =
                wasmer_vm::prefetch_file_range(&file, header.memory_offset, header.memory_bytes);
        }
        let memory = CowMemoryBuffer::map_file_private(
            Arc::new(file),
            header.memory_offset,
            header.used_pages,
            reservation,
        )
        .map_err(|e| HibernationError::Memory(e.to_string()))?;
        Ok(Self::new(Arc::new(memory), group, context))
    }
}

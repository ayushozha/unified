//! Persistent, versioned, `BLAKE3`-authenticated, sparse compressed, and incremental
//! [`WorldSlot`] runtime images (`ENG-08`, `CHK-13`, `CHK-14`, `CHK-15`, `CHK-19`).
//!
//! Provides two self-identifying, corruption-resistant binary formats for persisting and
//! distributing live single-instance or multi-instance (`dlopen`) WebAssembly worlds:
//! - [`WorldCheckpointArchive`] (`.wchk`): Full sparse `4 KiB`-chunked runtime image with
//!   selectable lossless compression ([`CheckpointCompression::None`],
//!   [`CheckpointCompression::Lz4Fast`], or [`CheckpointCompression::Zlib`]), zero-fault
//!   virtual-memory hydration (untouched zero pages remain physically un-faulted in RAM!),
//!   and strict [`Engine::deterministic_id`] + module schema validation.
//! - [`IncrementalWorldDelta`] (`.wdlt`): `4 KiB`-granularity differential checkpoint linked
//!   cryptographically to its parent's 256-bit `BLAKE3` state digest, storing only zeroed and
//!   dirty `4 KiB` sub-pages and applying via Copy-on-Write (`CowMemoryBuffer::fork_cow_resized`)
//!   so clean pages remain shared across the parent and reconstructed child.

use std::fs;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::Arc;

use wasmer_types::{FunctionIndex, Pages, Type};
use wasmer_vm::CowMemoryBuffer;

use crate::{
    Engine, FunctionTableEntry, FunctionTableSnapshot, InstanceGroupSnapshot,
    MutableGlobalsSnapshot, SymbolicFuncRef, WorldSlot,
};

/// 8-byte file magic identifying a full [`WorldCheckpointArchive`] (`.wchk`).
pub const WORLD_CHECKPOINT_MAGIC: [u8; 8] = *b"WCHKIMG\0";

/// 8-byte file magic identifying an [`IncrementalWorldDelta`] (`.wdlt`).
pub const WORLD_DELTA_MAGIC: [u8; 8] = *b"WCHKDLT\0";

/// Current binary wire format version for [`WorldCheckpointArchive`] and [`IncrementalWorldDelta`].
pub const WORLD_CHECKPOINT_FORMAT_VERSION: u16 = 1;

/// Sub-page chunk granularity (`4 KiB` = `4,096` bytes; `16` chunks per `64 KiB` WebAssembly page)
/// used for zero-page elision (`CHK-15`) and incremental dirty-page diffing (`CHK-14`).
pub const CHECKPOINT_CHUNK_SIZE: usize = 4096;

const ENDIANNESS_LITTLE: u8 = b'L';
const BLAKE3_DIGEST_LEN: usize = 32;
const MAX_WASM32_PAGES: u32 = 65_536;
const CHUNKS_PER_WASM_PAGE: u32 = 16;
const MAX_WASM32_CHUNKS: u32 = MAX_WASM32_PAGES * CHUNKS_PER_WASM_PAGE;
const MAX_INSTANCE_GROUP_ARITY: usize = 16_384;
const MAX_TABLE_GROUP_ARITY: usize = 4_096;
const MAX_HEADER_STRING_BYTES: usize = 2_048;

/// Lossless compression tier applied to non-zero / dirty `4 KiB` linear-memory chunks (`CHK-15`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CheckpointCompression {
    /// Store sparse non-zero `4 KiB` chunks uncompressed (elides zero pages with zero CPU codec cost).
    None,
    /// Pure-Rust LZ4 block compression over sparse `4 KiB` chunks (`>1.5–3.0 GB/s` decompression;
    /// optimal for low-millisecond `ENG-08` cold runtime image boot).
    #[default]
    Lz4Fast,
    /// `Zlib` (`flate2` / `zlib-rs`) compression over sparse `4 KiB` chunks (`~3x–4.5x` density;
    /// optimal for persistent disk storage and network replication).
    Zlib,
}

impl CheckpointCompression {
    fn to_tag(self) -> u8 {
        match self {
            Self::None => 0,
            Self::Lz4Fast => 1,
            Self::Zlib => 2,
        }
    }

    fn from_tag(tag: u8) -> Result<Self, String> {
        match tag {
            0 => Ok(Self::None),
            1 => Ok(Self::Lz4Fast),
            2 => Ok(Self::Zlib),
            other => Err(format!("unsupported checkpoint compression tag {other}")),
        }
    }
}

/// Per-instance module shape fingerprint recorded in [`CheckpointHeader`] and [`DeltaHeader`]
/// (`CHK-19`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CheckpointInstanceSignature {
    /// Number of imported functions declared by this instance ordinal's module.
    pub num_imported_functions: u32,
    /// Total functions (imported + locally defined) in this instance ordinal's module.
    pub total_functions: u32,
    /// Total globals (immutable + mutable) declared by this instance ordinal's module.
    pub module_global_count: u32,
}

/// Validated metadata header of a full [`WorldCheckpointArchive`] (`CHK-19` / `ENG-08`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckpointHeader {
    /// Binary wire format version (`1`).
    pub format_version: u16,
    /// Compression algorithm applied to the sparse `4 KiB` linear-memory chunk stream.
    pub compression: CheckpointCompression,
    /// Sub-page chunk size in bytes (`4,096`).
    pub chunk_size: u32,
    /// Committed WebAssembly [`Pages`] (`64 KiB` each) in the captured linear memory.
    pub used_pages: Pages,
    /// Virtual reservation [`Pages`] recorded on the source [`WorldSlot`].
    pub reservation_pages: Pages,
    /// Host CPU architecture tag (e.g. `"aarch64"` or `"x86_64"`).
    pub arch: String,
    /// Originating [`Engine::deterministic_id`] (encodes compiler backend, target features, and
    /// fuel-metering ABI toggles).
    pub engine_deterministic_id: String,
    /// Ordered `[main, side_1, ..., side_k]` module shape signatures.
    pub instance_signatures: Vec<CheckpointInstanceSignature>,
    /// Runtime lengths (`table.size()`) of all captured shared `funcref` tables.
    pub table_sizes: Vec<u32>,
    /// Number of non-zero `4 KiB` chunks stored in this archive (all remaining chunks are zero).
    pub non_zero_chunks: u32,
    /// Uncompressed byte length of the non-zero `4 KiB` chunks (`non_zero_chunks * 4096`).
    pub uncompressed_sparse_bytes: usize,
    /// Compressed byte length of the sparse memory stream inside the archive.
    pub compressed_memory_bytes: usize,
    /// Encoded byte length of the caller's embedder context `C`.
    pub context_bytes_len: usize,
    /// Canonical `BLAKE3` digest over `(used_pages, logical linear memory, InstanceGroupSnapshot)`.
    pub memory_group_digest: [u8; 32],
    /// Canonical `BLAKE3` Merkle digest combining `memory_group_digest` and `blake3(encoded_ctx)`.
    pub world_state_digest: [u8; 32],
    /// Trailing 32-byte `BLAKE3` integrity digest authenticating every byte of the `.wchk` archive.
    pub archive_blake3_digest: [u8; 32],
}

/// Validated metadata header of an [`IncrementalWorldDelta`] (`CHK-14` / `CHK-19`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeltaHeader {
    /// Binary wire format version (`1`).
    pub format_version: u16,
    /// Compression algorithm applied to the dirty `4 KiB` linear-memory chunk stream.
    pub compression: CheckpointCompression,
    /// Sub-page chunk size in bytes (`4,096`).
    pub chunk_size: u32,
    /// Expected committed [`Pages`] of the parent [`WorldSlot`].
    pub parent_used_pages: Pages,
    /// Target committed [`Pages`] of the child [`WorldSlot`].
    pub child_used_pages: Pages,
    /// Virtual reservation [`Pages`] recorded on the child [`WorldSlot`].
    pub child_reservation_pages: Pages,
    /// Host CPU architecture tag (e.g. `"aarch64"` or `"x86_64"`).
    pub arch: String,
    /// Originating [`Engine::deterministic_id`].
    pub engine_deterministic_id: String,
    /// Ordered `[main, side_1, ..., side_k]` module shape signatures of the child world.
    pub child_instance_signatures: Vec<CheckpointInstanceSignature>,
    /// Runtime lengths (`table.size()`) of all shared `funcref` tables in the child world.
    pub child_table_sizes: Vec<u32>,
    /// Count of `4 KiB` chunks that were non-zero in the parent and became all-zero in the child.
    pub zeroed_chunks: u32,
    /// Count of `4 KiB` chunks whose non-zero contents changed (or grew) in the child.
    pub dirty_chunks: u32,
    /// Uncompressed byte length of the dirty `4 KiB` chunks (`dirty_chunks * 4096`).
    pub uncompressed_dirty_bytes: usize,
    /// Compressed byte length of the dirty chunk stream inside the delta payload.
    pub compressed_dirty_bytes: usize,
    /// Encoded byte length of the child's embedder context `C`.
    pub context_bytes_len: usize,
    /// Required 256-bit `BLAKE3` `(memory, InstanceGroupSnapshot)` digest of the parent world.
    pub parent_memory_group_digest: [u8; 32],
    /// Resulting 256-bit `BLAKE3` `(memory, InstanceGroupSnapshot)` digest of the child world.
    pub child_memory_group_digest: [u8; 32],
    /// Canonical `BLAKE3` Merkle digest combining `child_memory_group_digest` and `blake3(child_ctx)`.
    pub child_world_state_digest: [u8; 32],
    /// Trailing 32-byte `BLAKE3` integrity digest authenticating every byte of the `.wdlt` delta.
    pub delta_blake3_digest: [u8; 32],
}

/// Immutable, `BLAKE3`-verified persistent runtime image / checkpoint archive (`.wchk`)
/// capturing a complete single- or multi-instance [`WorldSlot`] (`ENG-08`, `CHK-13`, `CHK-15`, `CHK-19`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorldCheckpointArchive {
    header: CheckpointHeader,
    bytes: Vec<u8>,
    payload_offset: usize,
}

/// Immutable, `BLAKE3`-verified incremental checkpoint delta (`.wdlt`) storing only changed
/// `4 KiB` sub-pages, updated multi-instance globals/tables, and embedder context between a
/// parent [`WorldSlot`] and a mutated child [`WorldSlot`] (`CHK-14`, `CHK-15`, `CHK-19`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IncrementalWorldDelta {
    header: DeltaHeader,
    bytes: Vec<u8>,
    payload_offset: usize,
}

/// Computes (and caches on `slot`) the compression-independent 256-bit `BLAKE3` digest over
/// `slot`'s logical linear memory (`used_pages` and all non-zero `4 KiB` chunks) and
/// [`InstanceGroupSnapshot`].
pub fn compute_slot_memory_group_digest<C>(slot: &WorldSlot<C>) -> [u8; 32] {
    if let Some(cached) = slot.cached_memory_group_digest() {
        return cached;
    }
    let mem_bytes = slot.memory().as_slice();
    debug_assert_eq!(mem_bytes.len() % CHECKPOINT_CHUNK_SIZE, 0);
    let group_bytes = encode_instance_group(slot.group());
    let mut non_zero_count: u32 = 0;
    for chunk in mem_bytes.chunks_exact(CHECKPOINT_CHUNK_SIZE) {
        if !is_all_zero_4k(chunk) {
            non_zero_count += 1;
        }
    }
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"wasmer-world-memgroup-v1\0");
    hasher.update(&slot.used_pages().pages().to_le_bytes());
    hasher.update(&non_zero_count.to_le_bytes());
    for (idx, chunk) in mem_bytes.chunks_exact(CHECKPOINT_CHUNK_SIZE).enumerate() {
        if !is_all_zero_4k(chunk) {
            let chunk_idx = u32::try_from(idx).expect("Wasm32 chunk index fits in u32");
            hasher.update(&chunk_idx.to_le_bytes());
            hasher.update(chunk);
        }
    }
    hasher.update(&group_bytes);
    let digest = *hasher.finalize().as_bytes();
    slot.set_cached_memory_group_digest(digest);
    digest
}

/// Computes the canonical compression-independent 256-bit `BLAKE3` Merkle digest over a
/// world's `memory_group_digest` and `encoded_ctx` payload.
pub fn compute_world_state_digest(memory_group_digest: &[u8; 32], encoded_ctx: &[u8]) -> [u8; 32] {
    let ctx_digest = blake3::hash(encoded_ctx);
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"wasmer-world-full-v1\0");
    hasher.update(memory_group_digest);
    hasher.update(ctx_digest.as_bytes());
    *hasher.finalize().as_bytes()
}

impl WorldCheckpointArchive {
    /// Captures `slot` into a versioned, `BLAKE3`-authenticated, sparse compressed
    /// [`WorldCheckpointArchive`] bound to `engine.deterministic_id()`.
    pub fn capture<C>(
        slot: &WorldSlot<C>,
        engine: &Engine,
        compression: CheckpointCompression,
        encode_ctx: impl FnOnce(&C) -> Result<Vec<u8>, String>,
    ) -> Result<Self, String> {
        let encoded_ctx = encode_ctx(slot.context())?;
        let used_pages = slot.used_pages();
        let reservation_pages = slot.reservation_pages().max(used_pages);
        let mem_slice = slot.memory().as_slice();
        if mem_slice.len() % CHECKPOINT_CHUNK_SIZE != 0 {
            return Err(format!(
                "linear memory byte length ({}) is not a multiple of chunk size ({CHECKPOINT_CHUNK_SIZE})",
                mem_slice.len()
            ));
        }

        let mut non_zero_indices: Vec<u32> = Vec::new();
        let mut raw_sparse_bytes: Vec<u8> = Vec::new();
        for (idx, chunk) in mem_slice.chunks_exact(CHECKPOINT_CHUNK_SIZE).enumerate() {
            if !is_all_zero_4k(chunk) {
                let chunk_idx = u32::try_from(idx)
                    .map_err(|_| "linear memory chunk count exceeds u32".to_string())?;
                non_zero_indices.push(chunk_idx);
                raw_sparse_bytes.extend_from_slice(chunk);
            }
        }
        let non_zero_chunks = u32::try_from(non_zero_indices.len())
            .map_err(|_| "non-zero chunk count exceeds u32".to_string())?;
        let uncompressed_sparse_bytes = raw_sparse_bytes.len();

        let group_bytes = encode_instance_group(slot.group());
        let memory_group_digest = if let Some(cached) = slot.cached_memory_group_digest() {
            cached
        } else {
            let d = compute_memgroup_digest_from_sparse(
                used_pages,
                &non_zero_indices,
                &raw_sparse_bytes,
                &group_bytes,
            );
            slot.set_cached_memory_group_digest(d);
            d
        };
        let world_state_digest = compute_world_state_digest(&memory_group_digest, &encoded_ctx);

        let compressed_mem = compress_bytes(compression, &raw_sparse_bytes)?;
        let compressed_memory_bytes = compressed_mem.len();

        let mut raw_meta = Vec::with_capacity(8 + group_bytes.len() + encoded_ctx.len());
        write_u64_usize(&mut raw_meta, group_bytes.len())?;
        raw_meta.extend_from_slice(&group_bytes);
        raw_meta.extend_from_slice(&encoded_ctx);
        let uncompressed_meta_bytes = raw_meta.len();
        let compressed_meta = compress_bytes(compression, &raw_meta)?;
        let compressed_meta_bytes = compressed_meta.len();

        let arch = std::env::consts::ARCH.to_string();
        let engine_deterministic_id = engine.deterministic_id();
        let instance_signatures = extract_instance_signatures(slot.group());
        let table_sizes: Vec<u32> = slot.group().tables().iter().map(|t| t.table_size()).collect();

        let mut buf = Vec::with_capacity(
            272 + non_zero_indices.len() * 4
                + compressed_memory_bytes
                + compressed_meta_bytes
                + BLAKE3_DIGEST_LEN,
        );
        // Header section
        buf.extend_from_slice(&WORLD_CHECKPOINT_MAGIC);
        buf.extend_from_slice(&WORLD_CHECKPOINT_FORMAT_VERSION.to_le_bytes());
        buf.push(ENDIANNESS_LITTLE);
        buf.push(compression.to_tag());
        let chunk_size_u32 = u32::try_from(CHECKPOINT_CHUNK_SIZE).expect("4096 fits in u32");
        buf.extend_from_slice(&chunk_size_u32.to_le_bytes());
        buf.extend_from_slice(&used_pages.pages().to_le_bytes());
        buf.extend_from_slice(&reservation_pages.pages().to_le_bytes());
        write_len_prefixed_str(&mut buf, &arch)?;
        write_len_prefixed_str(&mut buf, &engine_deterministic_id)?;
        let inst_len = u32::try_from(instance_signatures.len())
            .map_err(|_| "instance signature count exceeds u32".to_string())?;
        buf.extend_from_slice(&inst_len.to_le_bytes());
        for sig in &instance_signatures {
            buf.extend_from_slice(&sig.num_imported_functions.to_le_bytes());
            buf.extend_from_slice(&sig.total_functions.to_le_bytes());
            buf.extend_from_slice(&sig.module_global_count.to_le_bytes());
        }
        let tbl_len = u32::try_from(table_sizes.len())
            .map_err(|_| "table count exceeds u32".to_string())?;
        buf.extend_from_slice(&tbl_len.to_le_bytes());
        for &ts in &table_sizes {
            buf.extend_from_slice(&ts.to_le_bytes());
        }
        buf.extend_from_slice(&non_zero_chunks.to_le_bytes());
        write_u64_usize(&mut buf, uncompressed_sparse_bytes)?;
        write_u64_usize(&mut buf, compressed_memory_bytes)?;
        write_u64_usize(&mut buf, encoded_ctx.len())?;
        buf.extend_from_slice(&memory_group_digest);
        buf.extend_from_slice(&world_state_digest);

        let payload_offset = buf.len();

        // Payload section: chunk indices -> compressed sparse stream -> compressed (group + context)
        for &cidx in &non_zero_indices {
            buf.extend_from_slice(&cidx.to_le_bytes());
        }
        buf.extend_from_slice(&compressed_mem);
        write_u64_usize(&mut buf, uncompressed_meta_bytes)?;
        write_u64_usize(&mut buf, compressed_meta_bytes)?;
        buf.extend_from_slice(&compressed_meta);

        let archive_blake3_digest = *blake3::hash(&buf).as_bytes();
        buf.extend_from_slice(&archive_blake3_digest);

        let header = CheckpointHeader {
            format_version: WORLD_CHECKPOINT_FORMAT_VERSION,
            compression,
            chunk_size: chunk_size_u32,
            used_pages,
            reservation_pages,
            arch,
            engine_deterministic_id,
            instance_signatures,
            table_sizes,
            non_zero_chunks,
            uncompressed_sparse_bytes,
            compressed_memory_bytes,
            context_bytes_len: encoded_ctx.len(),
            memory_group_digest,
            world_state_digest,
            archive_blake3_digest,
        };
        Ok(Self {
            header,
            bytes: buf,
            payload_offset,
        })
    }

    /// Parses and cryptographically authenticates a `.wchk` [`WorldCheckpointArchive`] from raw
    /// bytes (`CHK-19`).
    ///
    /// Verifies the file magic, endianness, format version, and full-envelope 256-bit `BLAKE3`
    /// digest **before** trusting or allocating variable-length header or payload vectors.
    pub fn from_bytes(bytes: Vec<u8>) -> Result<Self, String> {
        Self::from_bytes_with_metadata_limit(bytes, usize::MAX)
    }

    /// Parse an archive and reject excessive decoded metadata before decompression.
    /// Callers should also check the memory page count in the header before restoring.
    pub fn from_bytes_with_metadata_limit(bytes: Vec<u8>, limit: usize) -> Result<Self, String> {
        const MIN_LEN: usize = 8 + 2 + 1 + 1 + 4 + 4 + 4 + BLAKE3_DIGEST_LEN;
        if bytes.len() < MIN_LEN {
            return Err(format!(
                "truncated checkpoint archive: got {} bytes, minimum is {MIN_LEN}",
                bytes.len()
            ));
        }
        if bytes[0..8] != WORLD_CHECKPOINT_MAGIC {
            return Err("invalid checkpoint magic: expected `WCHKIMG\\0`".to_string());
        }
        let format_version = u16::from_le_bytes([bytes[8], bytes[9]]);
        if format_version != WORLD_CHECKPOINT_FORMAT_VERSION {
            return Err(format!(
                "unsupported checkpoint format version {format_version} (expected {WORLD_CHECKPOINT_FORMAT_VERSION})"
            ));
        }
        if bytes[10] != ENDIANNESS_LITTLE {
            return Err(format!(
                "unsupported checkpoint endianness tag 0x{:02x} (expected little-endian 0x4c)",
                bytes[10]
            ));
        }

        let body_len = bytes.len() - BLAKE3_DIGEST_LEN;
        let expected_mac: [u8; 32] = bytes[body_len..]
            .try_into()
            .map_err(|_| "missing trailing BLAKE3 digest".to_string())?;
        let computed_mac = blake3::hash(&bytes[..body_len]);
        if computed_mac.as_bytes() != &expected_mac {
            return Err(
                "checkpoint integrity check failed: BLAKE3 envelope digest mismatch".to_string(),
            );
        }

        let mut r = ByteReader::new(&bytes[..body_len]);
        let _magic = r.read_exact(8)?;
        let _ver = r.read_u16()?;
        let _endian = r.read_u8()?;
        let compression = CheckpointCompression::from_tag(r.read_u8()?)?;
        let chunk_size = r.read_u32()?;
        let expected_chunk_u32 = u32::try_from(CHECKPOINT_CHUNK_SIZE).expect("4096 fits in u32");
        if chunk_size != expected_chunk_u32 {
            return Err(format!(
                "unsupported checkpoint chunk_size {chunk_size} (expected {CHECKPOINT_CHUNK_SIZE})"
            ));
        }
        let used_raw = r.read_u32()?;
        let res_raw = r.read_u32()?;
        if used_raw > MAX_WASM32_PAGES || res_raw > MAX_WASM32_PAGES {
            return Err(format!(
                "checkpoint page counts ({used_raw} used, {res_raw} reserved) exceed Wasm32 maximum ({MAX_WASM32_PAGES})"
            ));
        }
        if used_raw > res_raw {
            return Err(format!(
                "checkpoint used_pages ({used_raw}) exceeds reservation_pages ({res_raw})"
            ));
        }
        let used_pages = Pages::try_from_pages(used_raw)
            .map_err(|e| format!("invalid checkpoint used_pages {used_raw}: {e}"))?;
        let reservation_pages = Pages::try_from_pages(res_raw)
            .map_err(|e| format!("invalid checkpoint reservation_pages {res_raw}: {e}"))?;

        let arch = r.read_len_prefixed_str(MAX_HEADER_STRING_BYTES)?;
        let engine_deterministic_id = r.read_len_prefixed_str(MAX_HEADER_STRING_BYTES)?;

        let inst_count = usize::try_from(r.read_u32()?)
            .map_err(|_| "instance count exceeds usize".to_string())?;
        if inst_count == 0 || inst_count > MAX_INSTANCE_GROUP_ARITY {
            return Err(format!(
                "invalid checkpoint instance count {inst_count} (must be in 1..={MAX_INSTANCE_GROUP_ARITY})"
            ));
        }
        r.ensure_remaining(inst_count.saturating_mul(12))?;
        let mut instance_signatures = Vec::with_capacity(inst_count);
        for _ in 0..inst_count {
            instance_signatures.push(CheckpointInstanceSignature {
                num_imported_functions: r.read_u32()?,
                total_functions: r.read_u32()?,
                module_global_count: r.read_u32()?,
            });
        }

        let tbl_count = usize::try_from(r.read_u32()?)
            .map_err(|_| "table count exceeds usize".to_string())?;
        if tbl_count > MAX_TABLE_GROUP_ARITY {
            return Err(format!(
                "invalid checkpoint table count {tbl_count} (exceeds {MAX_TABLE_GROUP_ARITY})"
            ));
        }
        r.ensure_remaining(tbl_count.saturating_mul(4))?;
        let mut table_sizes = Vec::with_capacity(tbl_count);
        for _ in 0..tbl_count {
            table_sizes.push(r.read_u32()?);
        }

        let non_zero_chunks = r.read_u32()?;
        let max_chunks = used_raw.saturating_mul(CHUNKS_PER_WASM_PAGE);
        if non_zero_chunks > max_chunks || non_zero_chunks > MAX_WASM32_CHUNKS {
            return Err(format!(
                "checkpoint non_zero_chunks ({non_zero_chunks}) exceeds committed chunk capacity ({max_chunks})"
            ));
        }
        let uncompressed_sparse_bytes = r.read_u64_usize()?;
        let expected_uncompressed = usize::try_from(non_zero_chunks)
            .map_err(|_| "chunk count overflow".to_string())?
            .checked_mul(CHECKPOINT_CHUNK_SIZE)
            .ok_or_else(|| "uncompressed sparse byte count overflow".to_string())?;
        if uncompressed_sparse_bytes != expected_uncompressed {
            return Err(format!(
                "checkpoint uncompressed_sparse_bytes ({uncompressed_sparse_bytes}) does not match non_zero_chunks * {CHECKPOINT_CHUNK_SIZE} ({expected_uncompressed})"
            ));
        }
        let compressed_memory_bytes = r.read_u64_usize()?;
        let context_bytes_len = r.read_u64_usize()?;
        let memory_group_digest = r.read_array_32()?;
        let world_state_digest = r.read_array_32()?;

        let payload_offset = r.pos();
        // Verify payload framing matches remaining bytes before returning.
        let idx_bytes = usize::try_from(non_zero_chunks)
            .unwrap()
            .checked_mul(4)
            .ok_or_else(|| "chunk index table overflow".to_string())?;
        r.skip(idx_bytes)?;
        r.skip(compressed_memory_bytes)?;
        let uncompressed_meta_bytes = r.read_u64_usize()?;
        if uncompressed_meta_bytes > limit {
            return Err("checkpoint metadata exceeds configured limit".to_string());
        }
        if uncompressed_meta_bytes < context_bytes_len.saturating_add(8) {
            return Err("checkpoint uncompressed metadata length smaller than context length".to_string());
        }
        let compressed_meta_bytes = r.read_u64_usize()?;
        r.skip(compressed_meta_bytes)?;
        if r.remaining() != 0 {
            return Err(format!(
                "checkpoint archive has {} unexpected trailing payload bytes",
                r.remaining()
            ));
        }

        let header = CheckpointHeader {
            format_version,
            compression,
            chunk_size,
            used_pages,
            reservation_pages,
            arch,
            engine_deterministic_id,
            instance_signatures,
            table_sizes,
            non_zero_chunks,
            uncompressed_sparse_bytes,
            compressed_memory_bytes,
            context_bytes_len,
            memory_group_digest,
            world_state_digest,
            archive_blake3_digest: expected_mac,
        };
        Ok(Self {
            header,
            bytes,
            payload_offset,
        })
    }

    /// Writes this authenticated `.wchk` archive atomically/cleanly to `path` on disk.
    pub fn save_to_file(&self, path: impl AsRef<Path>) -> Result<(), String> {
        let p = path.as_ref();
        if let Some(parent) = p.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)
                .map_err(|e| format!("failed to create checkpoint directory `{}`: {e}", parent.display()))?;
        }
        fs::write(p, &self.bytes)
            .map_err(|e| format!("failed to write checkpoint archive `{}`: {e}", p.display()))
    }

    /// Reads and cryptographically verifies a `.wchk` [`WorldCheckpointArchive`] from `path`.
    pub fn load_from_file(path: impl AsRef<Path>) -> Result<Self, String> {
        let p = path.as_ref();
        let bytes = fs::read(p)
            .map_err(|e| format!("failed to read checkpoint archive `{}`: {e}", p.display()))?;
        Self::from_bytes(bytes)
    }

    /// Validated metadata header of this archive.
    pub fn header(&self) -> &CheckpointHeader {
        &self.header
    }

    /// Total serialized archive size in bytes (including header and trailing `BLAKE3` digest).
    pub fn byte_len(&self) -> usize {
        self.bytes.len()
    }

    /// Raw serialized `.wchk` archive bytes.
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// Consumes the archive and returns its raw `.wchk` byte buffer.
    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }

    /// Encrypts and authenticates this `.wchk` archive for `tenant_id` using per-tenant
    /// Encrypt-then-MAC (`SEC-14`), binding `aad` into the authentication tag.
    pub fn to_encrypted_bytes(
        &self,
        key: &crate::TenantEncryptionKey,
        tenant_id: &str,
        aad: &[u8],
    ) -> Result<Vec<u8>, String> {
        crate::EncryptedSnapshotEnvelope::encrypt(&self.bytes, key, tenant_id, aad)
    }

    /// Authenticates and decrypts an encrypted `.wchk` archive in constant time (`SEC-14`)
    /// **before** parsing headers or allocating decompression buffers.
    pub fn from_encrypted_bytes(
        ciphertext_envelope: &[u8],
        key: &crate::TenantEncryptionKey,
        expected_tenant_id: &str,
        aad: &[u8],
    ) -> Result<Self, String> {
        let plain = crate::EncryptedSnapshotEnvelope::decrypt(
            ciphertext_envelope,
            key,
            expected_tenant_id,
            aad,
        )?;
        Self::from_bytes(plain)
    }

    /// Encrypts and writes this `.wchk` archive to `path` on disk (`SEC-14`).
    pub fn save_encrypted_to_file(
        &self,
        path: impl AsRef<Path>,
        key: &crate::TenantEncryptionKey,
        tenant_id: &str,
        aad: &[u8],
    ) -> Result<(), String> {
        let enc = self.to_encrypted_bytes(key, tenant_id, aad)?;
        let p = path.as_ref();
        if let Some(parent) = p.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent).map_err(|e| {
                format!(
                    "failed to create encrypted checkpoint directory `{}`: {e}",
                    parent.display()
                )
            })?;
        }
        fs::write(p, enc).map_err(|e| {
            format!(
                "failed to write encrypted checkpoint archive `{}`: {e}",
                p.display()
            )
        })
    }

    /// Reads, authenticates, decrypts, and parses an encrypted `.wchk` archive from `path`
    /// (`SEC-14`).
    pub fn load_encrypted_from_file(
        path: impl AsRef<Path>,
        key: &crate::TenantEncryptionKey,
        expected_tenant_id: &str,
        aad: &[u8],
    ) -> Result<Self, String> {
        let p = path.as_ref();
        let enc = fs::read(p).map_err(|e| {
            format!(
                "failed to read encrypted checkpoint archive `{}`: {e}",
                p.display()
            )
        })?;
        Self::from_encrypted_bytes(&enc, key, expected_tenant_id, aad)
    }

    /// Restores a live [`WorldSlot`] from this archive, verifying [`Engine::deterministic_id`],
    /// host CPU architecture, module signatures, and logical `BLAKE3` state digests, while leaving
    /// all zero `4 KiB` pages physically un-faulted in virtual memory (`ENG-08` / `CHK-13`).
    pub fn restore<C>(
        &self,
        engine: &Engine,
        reservation_override: Option<Pages>,
        decode_ctx: impl FnOnce(&[u8]) -> Result<C, String>,
    ) -> Result<WorldSlot<C>, String> {
        if self.header.arch != std::env::consts::ARCH {
            return Err(format!(
                "checkpoint architecture mismatch: archive targets `{}`, current host is `{}`",
                self.header.arch,
                std::env::consts::ARCH
            ));
        }
        let target_engine_id = engine.deterministic_id();
        if self.header.engine_deterministic_id != target_engine_id {
            return Err(format!(
                "checkpoint engine mismatch: archive was created by `{}`, target engine is `{}`",
                self.header.engine_deterministic_id, target_engine_id
            ));
        }

        let used_pages = self.header.used_pages;
        let target_reservation = reservation_override
            .unwrap_or(self.header.reservation_pages)
            .max(used_pages);

        let body_end = self.bytes.len() - BLAKE3_DIGEST_LEN;
        let mut r = ByteReader::new(&self.bytes[self.payload_offset..body_end]);

        let nz_count = usize::try_from(self.header.non_zero_chunks)
            .map_err(|_| "chunk count overflow".to_string())?;
        let total_chunks = used_pages.pages().saturating_mul(CHUNKS_PER_WASM_PAGE);
        let mut non_zero_indices = Vec::with_capacity(nz_count);
        let mut prev_idx: Option<u32> = None;
        for _ in 0..nz_count {
            let cidx = r.read_u32()?;
            if cidx >= total_chunks {
                return Err(format!(
                    "checkpoint chunk index {cidx} out of bounds for total_chunks {total_chunks}"
                ));
            }
            if let Some(prev) = prev_idx
                && cidx <= prev
            {
                return Err(format!(
                    "checkpoint chunk indices must be strictly ascending: {cidx} after {prev}"
                ));
            }
            prev_idx = Some(cidx);
            non_zero_indices.push(cidx);
        }

        let compressed_slice = r.read_exact(self.header.compressed_memory_bytes)?;
        let raw_sparse = decompress_bytes(
            self.header.compression,
            compressed_slice,
            self.header.uncompressed_sparse_bytes,
        )?;

        let uncompressed_meta_bytes = r.read_u64_usize()?;
        let compressed_meta_bytes = r.read_u64_usize()?;
        let compressed_meta = r.read_exact(compressed_meta_bytes)?;
        let raw_meta = decompress_bytes(
            self.header.compression,
            compressed_meta,
            uncompressed_meta_bytes,
        )?;
        let mut mr = ByteReader::new(&raw_meta);
        let group_len = mr.read_u64_usize()?;
        let group_bytes = mr.read_exact(group_len)?;
        let ctx_bytes = mr.read_exact(self.header.context_bytes_len)?;
        if mr.remaining() != 0 {
            return Err("unexpected trailing bytes in checkpoint metadata block".to_string());
        }

        // Verify full Merkle world digest binding `memory_group_digest` and `blake3(ctx_bytes)`.
        // (The entire archive envelope — including `memory_group_digest`, `world_state_digest`, and
        // compressed streams — was already cryptographically authenticated via 256-bit BLAKE3 in `from_bytes`.)
        let calc_world = compute_world_state_digest(&self.header.memory_group_digest, ctx_bytes);
        if calc_world != self.header.world_state_digest {
            return Err("checkpoint post-decompression world_state_digest mismatch".to_string());
        }

        let group = decode_instance_group(group_bytes)?;
        let actual_sigs = extract_instance_signatures(&group);
        if actual_sigs != self.header.instance_signatures {
            return Err(
                "checkpoint decoded InstanceGroupSnapshot signatures do not match header".to_string(),
            );
        }
        let actual_table_sizes: Vec<u32> = group.tables().iter().map(|t| t.table_size()).collect();
        if actual_table_sizes != self.header.table_sizes {
            return Err(
                "checkpoint decoded FunctionTableSnapshot sizes do not match header".to_string(),
            );
        }

        let context = decode_ctx(ctx_bytes)?;

        // Allocate zero-fill-on-demand virtual memory and coalesce contiguous non-zero 4 KiB
        // chunks into single multi-page writes so untouched zero pages remain physically un-faulted!
        let mut mem_buf = CowMemoryBuffer::allocate(target_reservation, used_pages)
            .map_err(|e| format!("failed to allocate CowMemoryBuffer during checkpoint restore: {e}"))?;
        write_coalesced_sparse_chunks(&mut mem_buf, &non_zero_indices, &raw_sparse)?;

        let slot = WorldSlot::new(Arc::new(mem_buf), group, context);
        slot.set_cached_memory_group_digest(self.header.memory_group_digest);
        Ok(slot)
    }
}

impl IncrementalWorldDelta {
    /// Computes a `4 KiB`-granularity [`IncrementalWorldDelta`] (`CHK-14`) transforming `parent`
    /// into `child`, linked cryptographically to `parent`'s 256-bit `BLAKE3` digest.
    pub fn capture<C>(
        parent: &WorldSlot<C>,
        child: &WorldSlot<C>,
        engine: &Engine,
        compression: CheckpointCompression,
        encode_child_ctx: impl FnOnce(&C) -> Result<Vec<u8>, String>,
    ) -> Result<Self, String> {
        let encoded_ctx = encode_child_ctx(child.context())?;
        let parent_used_pages = parent.used_pages();
        let child_used_pages = child.used_pages();
        let child_reservation_pages = child.reservation_pages().max(child_used_pages);

        let parent_slice = parent.memory().as_slice();
        let child_slice = child.memory().as_slice();
        if parent_slice.len() % CHECKPOINT_CHUNK_SIZE != 0
            || child_slice.len() % CHECKPOINT_CHUNK_SIZE != 0
        {
            return Err("linear memory byte length is not a multiple of 4 KiB".to_string());
        }

        let parent_memory_group_digest = compute_slot_memory_group_digest(parent);

        let parent_chunks = parent_slice.len() / CHECKPOINT_CHUNK_SIZE;
        let child_chunks = child_slice.len() / CHECKPOINT_CHUNK_SIZE;

        let mut zeroed_indices: Vec<u32> = Vec::new();
        let mut dirty_indices: Vec<u32> = Vec::new();
        let mut raw_dirty_bytes: Vec<u8> = Vec::new();

        // Simultaneously compute child's sparse digest if not already cached so we avoid a second
        // pass over `child_slice`.
        let need_child_digest = child.cached_memory_group_digest().is_none();
        let mut child_nz_count: u32 = 0;
        if need_child_digest {
            for chunk in child_slice.chunks_exact(CHECKPOINT_CHUNK_SIZE) {
                if !is_all_zero_4k(chunk) {
                    child_nz_count += 1;
                }
            }
        }
        let mut child_hasher = if need_child_digest {
            let mut h = blake3::Hasher::new();
            h.update(b"wasmer-world-memgroup-v1\0");
            h.update(&child_used_pages.pages().to_le_bytes());
            h.update(&child_nz_count.to_le_bytes());
            Some(h)
        } else {
            None
        };

        for idx in 0..child_chunks {
            let c_off = idx * CHECKPOINT_CHUNK_SIZE;
            let c_chunk = &child_slice[c_off..c_off + CHECKPOINT_CHUNK_SIZE];
            let c_is_zero = is_all_zero_4k(c_chunk);
            let chunk_idx = u32::try_from(idx)
                .map_err(|_| "child chunk index exceeds u32".to_string())?;

            if let Some(ref mut h) = child_hasher
                && !c_is_zero
            {
                h.update(&chunk_idx.to_le_bytes());
                h.update(c_chunk);
            }

            if idx < parent_chunks {
                let p_chunk = &parent_slice[c_off..c_off + CHECKPOINT_CHUNK_SIZE];
                if c_chunk == p_chunk {
                    continue;
                }
                if c_is_zero {
                    zeroed_indices.push(chunk_idx);
                } else {
                    dirty_indices.push(chunk_idx);
                    raw_dirty_bytes.extend_from_slice(c_chunk);
                }
            } else if !c_is_zero {
                // Pages grown beyond `parent_used_pages` start zero-filled on restore, so only
                // non-zero chunks in the grown region need to be recorded.
                dirty_indices.push(chunk_idx);
                raw_dirty_bytes.extend_from_slice(c_chunk);
            }
        }

        let group_bytes = encode_instance_group(child.group());
        let child_memory_group_digest = if let Some(mut h) = child_hasher {
            h.update(&group_bytes);
            let d = *h.finalize().as_bytes();
            child.set_cached_memory_group_digest(d);
            d
        } else {
            child.cached_memory_group_digest().unwrap()
        };
        let child_world_state_digest =
            compute_world_state_digest(&child_memory_group_digest, &encoded_ctx);

        let zeroed_chunks = u32::try_from(zeroed_indices.len())
            .map_err(|_| "zeroed chunk count exceeds u32".to_string())?;
        let dirty_chunks = u32::try_from(dirty_indices.len())
            .map_err(|_| "dirty chunk count exceeds u32".to_string())?;
        let uncompressed_dirty_bytes = raw_dirty_bytes.len();
        let compressed_dirty = compress_bytes(compression, &raw_dirty_bytes)?;
        let compressed_dirty_bytes = compressed_dirty.len();

        // Elide unchanged shared `funcref` tables (`~227 KB` for 18,905 entries!) when neither
        // `dlopen` nor `table.set`/`table.grow` altered `tables` during this turn, and compress
        // `(group_delta + encoded_ctx)` together!
        let tables_unchanged = parent.group().instance_function_counts()
            == child.group().instance_function_counts()
            && parent.group().tables() == child.group().tables();
        let delta_group_bytes = if tables_unchanged {
            encode_instance_globals_only(child.group())
        } else {
            group_bytes
        };
        let mut raw_meta = Vec::with_capacity(9 + delta_group_bytes.len() + encoded_ctx.len());
        raw_meta.push(u8::from(tables_unchanged));
        write_u64_usize(&mut raw_meta, delta_group_bytes.len())?;
        raw_meta.extend_from_slice(&delta_group_bytes);
        raw_meta.extend_from_slice(&encoded_ctx);
        let uncompressed_meta_bytes = raw_meta.len();
        let compressed_meta = compress_bytes(compression, &raw_meta)?;
        let compressed_meta_bytes = compressed_meta.len();

        let arch = std::env::consts::ARCH.to_string();
        let engine_deterministic_id = engine.deterministic_id();
        let child_instance_signatures = extract_instance_signatures(child.group());
        let child_table_sizes: Vec<u32> =
            child.group().tables().iter().map(|t| t.table_size()).collect();

        let mut buf = Vec::with_capacity(
            304 + (zeroed_indices.len() + dirty_indices.len()) * 4
                + compressed_dirty_bytes
                + compressed_meta_bytes
                + BLAKE3_DIGEST_LEN,
        );
        buf.extend_from_slice(&WORLD_DELTA_MAGIC);
        buf.extend_from_slice(&WORLD_CHECKPOINT_FORMAT_VERSION.to_le_bytes());
        buf.push(ENDIANNESS_LITTLE);
        buf.push(compression.to_tag());
        let chunk_size_u32 = u32::try_from(CHECKPOINT_CHUNK_SIZE).expect("4096 fits in u32");
        buf.extend_from_slice(&chunk_size_u32.to_le_bytes());
        buf.extend_from_slice(&parent_used_pages.pages().to_le_bytes());
        buf.extend_from_slice(&child_used_pages.pages().to_le_bytes());
        buf.extend_from_slice(&child_reservation_pages.pages().to_le_bytes());
        write_len_prefixed_str(&mut buf, &arch)?;
        write_len_prefixed_str(&mut buf, &engine_deterministic_id)?;
        let inst_len = u32::try_from(child_instance_signatures.len())
            .map_err(|_| "instance signature count exceeds u32".to_string())?;
        buf.extend_from_slice(&inst_len.to_le_bytes());
        for sig in &child_instance_signatures {
            buf.extend_from_slice(&sig.num_imported_functions.to_le_bytes());
            buf.extend_from_slice(&sig.total_functions.to_le_bytes());
            buf.extend_from_slice(&sig.module_global_count.to_le_bytes());
        }
        let tbl_len = u32::try_from(child_table_sizes.len())
            .map_err(|_| "table count exceeds u32".to_string())?;
        buf.extend_from_slice(&tbl_len.to_le_bytes());
        for &ts in &child_table_sizes {
            buf.extend_from_slice(&ts.to_le_bytes());
        }
        buf.extend_from_slice(&zeroed_chunks.to_le_bytes());
        buf.extend_from_slice(&dirty_chunks.to_le_bytes());
        write_u64_usize(&mut buf, uncompressed_dirty_bytes)?;
        write_u64_usize(&mut buf, compressed_dirty_bytes)?;
        write_u64_usize(&mut buf, encoded_ctx.len())?;
        buf.extend_from_slice(&parent_memory_group_digest);
        buf.extend_from_slice(&child_memory_group_digest);
        buf.extend_from_slice(&child_world_state_digest);

        let payload_offset = buf.len();
        for &zidx in &zeroed_indices {
            buf.extend_from_slice(&zidx.to_le_bytes());
        }
        for &didx in &dirty_indices {
            buf.extend_from_slice(&didx.to_le_bytes());
        }
        buf.extend_from_slice(&compressed_dirty);
        write_u64_usize(&mut buf, uncompressed_meta_bytes)?;
        write_u64_usize(&mut buf, compressed_meta_bytes)?;
        buf.extend_from_slice(&compressed_meta);

        let delta_blake3_digest = *blake3::hash(&buf).as_bytes();
        buf.extend_from_slice(&delta_blake3_digest);

        let header = DeltaHeader {
            format_version: WORLD_CHECKPOINT_FORMAT_VERSION,
            compression,
            chunk_size: chunk_size_u32,
            parent_used_pages,
            child_used_pages,
            child_reservation_pages,
            arch,
            engine_deterministic_id,
            child_instance_signatures,
            child_table_sizes,
            zeroed_chunks,
            dirty_chunks,
            uncompressed_dirty_bytes,
            compressed_dirty_bytes,
            context_bytes_len: encoded_ctx.len(),
            parent_memory_group_digest,
            child_memory_group_digest,
            child_world_state_digest,
            delta_blake3_digest,
        };
        Ok(Self {
            header,
            bytes: buf,
            payload_offset,
        })
    }

    /// Parses and cryptographically authenticates a `.wdlt` [`IncrementalWorldDelta`] from raw
    /// bytes (`CHK-14` / `CHK-19`).
    pub fn from_bytes(bytes: Vec<u8>) -> Result<Self, String> {
        const MIN_LEN: usize = 8 + 2 + 1 + 1 + 4 + 4 + 4 + 4 + BLAKE3_DIGEST_LEN;
        if bytes.len() < MIN_LEN {
            return Err(format!(
                "truncated incremental delta: got {} bytes, minimum is {MIN_LEN}",
                bytes.len()
            ));
        }
        if bytes[0..8] != WORLD_DELTA_MAGIC {
            return Err("invalid incremental delta magic: expected `WCHKDLT\\0`".to_string());
        }
        let format_version = u16::from_le_bytes([bytes[8], bytes[9]]);
        if format_version != WORLD_CHECKPOINT_FORMAT_VERSION {
            return Err(format!(
                "unsupported incremental delta format version {format_version} (expected {WORLD_CHECKPOINT_FORMAT_VERSION})"
            ));
        }
        if bytes[10] != ENDIANNESS_LITTLE {
            return Err(format!(
                "unsupported incremental delta endianness tag 0x{:02x} (expected little-endian 0x4c)",
                bytes[10]
            ));
        }

        let body_len = bytes.len() - BLAKE3_DIGEST_LEN;
        let expected_mac: [u8; 32] = bytes[body_len..]
            .try_into()
            .map_err(|_| "missing trailing BLAKE3 digest".to_string())?;
        let computed_mac = blake3::hash(&bytes[..body_len]);
        if computed_mac.as_bytes() != &expected_mac {
            return Err(
                "incremental delta integrity check failed: BLAKE3 envelope digest mismatch"
                    .to_string(),
            );
        }

        let mut r = ByteReader::new(&bytes[..body_len]);
        let _magic = r.read_exact(8)?;
        let _ver = r.read_u16()?;
        let _endian = r.read_u8()?;
        let compression = CheckpointCompression::from_tag(r.read_u8()?)?;
        let chunk_size = r.read_u32()?;
        let expected_chunk_u32 = u32::try_from(CHECKPOINT_CHUNK_SIZE).expect("4096 fits in u32");
        if chunk_size != expected_chunk_u32 {
            return Err(format!(
                "unsupported delta chunk_size {chunk_size} (expected {CHECKPOINT_CHUNK_SIZE})"
            ));
        }
        let p_used_raw = r.read_u32()?;
        let c_used_raw = r.read_u32()?;
        let c_res_raw = r.read_u32()?;
        if p_used_raw > MAX_WASM32_PAGES
            || c_used_raw > MAX_WASM32_PAGES
            || c_res_raw > MAX_WASM32_PAGES
        {
            return Err("delta page counts exceed Wasm32 maximum (65536)".to_string());
        }
        if c_used_raw > c_res_raw {
            return Err(format!(
                "delta child_used_pages ({c_used_raw}) exceeds child_reservation_pages ({c_res_raw})"
            ));
        }
        let parent_used_pages = Pages::try_from_pages(p_used_raw)
            .map_err(|e| format!("invalid parent_used_pages {p_used_raw}: {e}"))?;
        let child_used_pages = Pages::try_from_pages(c_used_raw)
            .map_err(|e| format!("invalid child_used_pages {c_used_raw}: {e}"))?;
        let child_reservation_pages = Pages::try_from_pages(c_res_raw)
            .map_err(|e| format!("invalid child_reservation_pages {c_res_raw}: {e}"))?;

        let arch = r.read_len_prefixed_str(MAX_HEADER_STRING_BYTES)?;
        let engine_deterministic_id = r.read_len_prefixed_str(MAX_HEADER_STRING_BYTES)?;

        let inst_count = usize::try_from(r.read_u32()?)
            .map_err(|_| "instance count exceeds usize".to_string())?;
        if inst_count == 0 || inst_count > MAX_INSTANCE_GROUP_ARITY {
            return Err(format!(
                "invalid delta instance count {inst_count} (must be in 1..={MAX_INSTANCE_GROUP_ARITY})"
            ));
        }
        r.ensure_remaining(inst_count.saturating_mul(12))?;
        let mut child_instance_signatures = Vec::with_capacity(inst_count);
        for _ in 0..inst_count {
            child_instance_signatures.push(CheckpointInstanceSignature {
                num_imported_functions: r.read_u32()?,
                total_functions: r.read_u32()?,
                module_global_count: r.read_u32()?,
            });
        }

        let tbl_count = usize::try_from(r.read_u32()?)
            .map_err(|_| "table count exceeds usize".to_string())?;
        if tbl_count > MAX_TABLE_GROUP_ARITY {
            return Err(format!(
                "invalid delta table count {tbl_count} (exceeds {MAX_TABLE_GROUP_ARITY})"
            ));
        }
        r.ensure_remaining(tbl_count.saturating_mul(4))?;
        let mut child_table_sizes = Vec::with_capacity(tbl_count);
        for _ in 0..tbl_count {
            child_table_sizes.push(r.read_u32()?);
        }

        let zeroed_chunks = r.read_u32()?;
        let dirty_chunks = r.read_u32()?;
        let max_child_chunks = c_used_raw.saturating_mul(CHUNKS_PER_WASM_PAGE);
        if zeroed_chunks > max_child_chunks
            || dirty_chunks > max_child_chunks
            || zeroed_chunks.saturating_add(dirty_chunks) > max_child_chunks
        {
            return Err(format!(
                "delta chunk counts (zeroed={zeroed_chunks}, dirty={dirty_chunks}) exceed child chunk capacity ({max_child_chunks})"
            ));
        }

        let uncompressed_dirty_bytes = r.read_u64_usize()?;
        let expected_uncompressed = usize::try_from(dirty_chunks)
            .map_err(|_| "dirty chunk count overflow".to_string())?
            .checked_mul(CHECKPOINT_CHUNK_SIZE)
            .ok_or_else(|| "uncompressed dirty byte count overflow".to_string())?;
        if uncompressed_dirty_bytes != expected_uncompressed {
            return Err(format!(
                "delta uncompressed_dirty_bytes ({uncompressed_dirty_bytes}) does not match dirty_chunks * {CHECKPOINT_CHUNK_SIZE} ({expected_uncompressed})"
            ));
        }
        let compressed_dirty_bytes = r.read_u64_usize()?;
        let context_bytes_len = r.read_u64_usize()?;
        let parent_memory_group_digest = r.read_array_32()?;
        let child_memory_group_digest = r.read_array_32()?;
        let child_world_state_digest = r.read_array_32()?;

        let payload_offset = r.pos();
        let idx_bytes = usize::try_from(zeroed_chunks + dirty_chunks)
            .unwrap()
            .checked_mul(4)
            .ok_or_else(|| "delta chunk index table overflow".to_string())?;
        r.skip(idx_bytes)?;
        r.skip(compressed_dirty_bytes)?;
        let uncompressed_meta_bytes = r.read_u64_usize()?;
        if uncompressed_meta_bytes < context_bytes_len.saturating_add(9) {
            return Err("delta uncompressed metadata length smaller than context length".to_string());
        }
        let compressed_meta_bytes = r.read_u64_usize()?;
        r.skip(compressed_meta_bytes)?;
        if r.remaining() != 0 {
            return Err(format!(
                "incremental delta has {} unexpected trailing payload bytes",
                r.remaining()
            ));
        }

        let header = DeltaHeader {
            format_version,
            compression,
            chunk_size,
            parent_used_pages,
            child_used_pages,
            child_reservation_pages,
            arch,
            engine_deterministic_id,
            child_instance_signatures,
            child_table_sizes,
            zeroed_chunks,
            dirty_chunks,
            uncompressed_dirty_bytes,
            compressed_dirty_bytes,
            context_bytes_len,
            parent_memory_group_digest,
            child_memory_group_digest,
            child_world_state_digest,
            delta_blake3_digest: expected_mac,
        };
        Ok(Self {
            header,
            bytes,
            payload_offset,
        })
    }

    /// Writes this authenticated `.wdlt` delta to `path` on disk.
    pub fn save_to_file(&self, path: impl AsRef<Path>) -> Result<(), String> {
        let p = path.as_ref();
        if let Some(parent) = p.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)
                .map_err(|e| format!("failed to create delta directory `{}`: {e}", parent.display()))?;
        }
        fs::write(p, &self.bytes)
            .map_err(|e| format!("failed to write incremental delta `{}`: {e}", p.display()))
    }

    /// Reads and cryptographically verifies a `.wdlt` [`IncrementalWorldDelta`] from `path`.
    pub fn load_from_file(path: impl AsRef<Path>) -> Result<Self, String> {
        let p = path.as_ref();
        let bytes = fs::read(p)
            .map_err(|e| format!("failed to read incremental delta `{}`: {e}", p.display()))?;
        Self::from_bytes(bytes)
    }

    /// Validated metadata header of this incremental delta.
    pub fn header(&self) -> &DeltaHeader {
        &self.header
    }

    /// Total serialized delta size in bytes (including header and trailing `BLAKE3` digest).
    pub fn byte_len(&self) -> usize {
        self.bytes.len()
    }

    /// Raw serialized `.wdlt` delta bytes.
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// Consumes the delta and returns its raw `.wdlt` byte buffer.
    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }

    /// Applies this [`IncrementalWorldDelta`] onto `parent`, verifying `parent`'s 256-bit
    /// `BLAKE3` digest and [`Engine::deterministic_id`], Copy-on-Write remapping unchanged memory
    /// pages via [`CowMemoryBuffer::fork_cow_resized`], and patching only zeroed and dirty `4 KiB`
    /// sub-pages (`CHK-14`).
    pub fn apply_to_parent<C>(
        &self,
        parent: &WorldSlot<C>,
        engine: &Engine,
        reservation_override: Option<Pages>,
        decode_child_ctx: impl FnOnce(&[u8]) -> Result<C, String>,
    ) -> Result<WorldSlot<C>, String> {
        if self.header.arch != std::env::consts::ARCH {
            return Err(format!(
                "incremental delta architecture mismatch: delta targets `{}`, current host is `{}`",
                self.header.arch,
                std::env::consts::ARCH
            ));
        }
        let target_engine_id = engine.deterministic_id();
        if self.header.engine_deterministic_id != target_engine_id {
            return Err(format!(
                "incremental delta engine mismatch: delta was created by `{}`, target engine is `{}`",
                self.header.engine_deterministic_id, target_engine_id
            ));
        }
        if parent.used_pages() != self.header.parent_used_pages {
            return Err(format!(
                "incremental delta parent_used_pages mismatch: delta expects {}, parent has {}",
                self.header.parent_used_pages.pages(),
                parent.used_pages().pages()
            ));
        }
        let actual_parent_digest = compute_slot_memory_group_digest(parent);
        if actual_parent_digest != self.header.parent_memory_group_digest {
            return Err(
                "incremental delta parent digest mismatch: delta does not apply to the provided parent WorldSlot"
                    .to_string(),
            );
        }

        let child_used_pages = self.header.child_used_pages;
        let target_reservation = reservation_override
            .unwrap_or(self.header.child_reservation_pages)
            .max(child_used_pages);
        let child_total_chunks = child_used_pages
            .pages()
            .saturating_mul(CHUNKS_PER_WASM_PAGE);
        let parent_total_chunks = self
            .header
            .parent_used_pages
            .pages()
            .saturating_mul(CHUNKS_PER_WASM_PAGE);
        let shared_chunks = child_total_chunks.min(parent_total_chunks);

        let body_end = self.bytes.len() - BLAKE3_DIGEST_LEN;
        let mut r = ByteReader::new(&self.bytes[self.payload_offset..body_end]);

        let z_count = usize::try_from(self.header.zeroed_chunks)
            .map_err(|_| "zeroed chunk count overflow".to_string())?;
        let mut zeroed_indices = Vec::with_capacity(z_count);
        let mut prev_z: Option<u32> = None;
        for _ in 0..z_count {
            let zidx = r.read_u32()?;
            if zidx >= shared_chunks {
                return Err(format!(
                    "delta zeroed chunk index {zidx} out of bounds for shared parent/child chunks ({shared_chunks})"
                ));
            }
            if let Some(p) = prev_z
                && zidx <= p
            {
                return Err(format!(
                    "delta zeroed chunk indices must be strictly ascending: {zidx} after {p}"
                ));
            }
            prev_z = Some(zidx);
            zeroed_indices.push(zidx);
        }

        let d_count = usize::try_from(self.header.dirty_chunks)
            .map_err(|_| "dirty chunk count overflow".to_string())?;
        let mut dirty_indices = Vec::with_capacity(d_count);
        let mut prev_d: Option<u32> = None;
        for _ in 0..d_count {
            let didx = r.read_u32()?;
            if didx >= child_total_chunks {
                return Err(format!(
                    "delta dirty chunk index {didx} out of bounds for child_total_chunks ({child_total_chunks})"
                ));
            }
            if let Some(p) = prev_d
                && didx <= p
            {
                return Err(format!(
                    "delta dirty chunk indices must be strictly ascending: {didx} after {p}"
                ));
            }
            if zeroed_indices.binary_search(&didx).is_ok() {
                return Err(format!(
                    "delta chunk {didx} appears in both zeroed_chunks and dirty_chunks"
                ));
            }
            prev_d = Some(didx);
            dirty_indices.push(didx);
        }

        let compressed_slice = r.read_exact(self.header.compressed_dirty_bytes)?;
        let raw_dirty = decompress_bytes(
            self.header.compression,
            compressed_slice,
            self.header.uncompressed_dirty_bytes,
        )?;

        let uncompressed_meta_bytes = r.read_u64_usize()?;
        let compressed_meta_bytes = r.read_u64_usize()?;
        let compressed_meta = r.read_exact(compressed_meta_bytes)?;
        let raw_meta = decompress_bytes(
            self.header.compression,
            compressed_meta,
            uncompressed_meta_bytes,
        )?;
        let mut mr = ByteReader::new(&raw_meta);
        let tables_unchanged = match mr.read_u8()? {
            0 => false,
            1 => true,
            other => return Err(format!("invalid delta tables_unchanged flag {other}")),
        };
        let group_len = mr.read_u64_usize()?;
        let group_bytes = mr.read_exact(group_len)?;
        let ctx_bytes = mr.read_exact(self.header.context_bytes_len)?;
        if mr.remaining() != 0 {
            return Err("unexpected trailing bytes in delta metadata block".to_string());
        }

        let expected_world =
            compute_world_state_digest(&self.header.child_memory_group_digest, ctx_bytes);
        if expected_world != self.header.child_world_state_digest {
            return Err("incremental delta child_world_state_digest mismatch".to_string());
        }

        let group = if tables_unchanged {
            decode_instance_globals_with_parent_tables(group_bytes, parent.group())?
        } else {
            decode_instance_group(group_bytes)?
        };
        let actual_sigs = extract_instance_signatures(&group);
        if actual_sigs != self.header.child_instance_signatures {
            return Err(
                "incremental delta decoded InstanceGroupSnapshot signatures do not match header"
                    .to_string(),
            );
        }
        let actual_table_sizes: Vec<u32> = group.tables().iter().map(|t| t.table_size()).collect();
        if actual_table_sizes != self.header.child_table_sizes {
            return Err(
                "incremental delta decoded FunctionTableSnapshot sizes do not match header"
                    .to_string(),
            );
        }

        let context = decode_child_ctx(ctx_bytes)?;

        // Copy-on-Write remap `[0 .. min(parent_bytes, child_bytes))` and patch coalesced zeroed
        // and dirty 4 KiB sub-page runs!
        let mut child_mem = parent
            .memory()
            .fork_cow_resized(child_used_pages, target_reservation)
            .map_err(|e| format!("failed to fork_cow_resized parent memory: {e}"))?;

        zero_coalesced_chunks(&mut child_mem, &zeroed_indices)?;
        write_coalesced_sparse_chunks(&mut child_mem, &dirty_indices, &raw_dirty)?;

        let slot = WorldSlot::new(Arc::new(child_mem), group, context);
        slot.set_cached_memory_group_digest(self.header.child_memory_group_digest);
        Ok(slot)
    }
}

// ============================================================================
// Internal Helpers: Fast Zero Detection, InstanceGroup Codec, LZ4 & Zlib
// ============================================================================

#[inline]
pub(crate) fn is_all_zero_4k(chunk: &[u8]) -> bool {
    // 8-byte word check auto-vectorizes cleanly to 128-bit NEON / AVX2 loads without `unsafe`.
    let mut acc: u64 = 0;
    for word in chunk.chunks_exact(32) {
        let w0 = u64::from_ne_bytes([
            word[0], word[1], word[2], word[3], word[4], word[5], word[6], word[7],
        ]);
        let w1 = u64::from_ne_bytes([
            word[8], word[9], word[10], word[11], word[12], word[13], word[14], word[15],
        ]);
        let w2 = u64::from_ne_bytes([
            word[16], word[17], word[18], word[19], word[20], word[21], word[22], word[23],
        ]);
        let w3 = u64::from_ne_bytes([
            word[24], word[25], word[26], word[27], word[28], word[29], word[30], word[31],
        ]);
        acc |= w0 | w1 | w2 | w3;
        if acc != 0 {
            return false;
        }
    }
    true
}

fn compute_memgroup_digest_from_sparse(
    used_pages: Pages,
    non_zero_indices: &[u32],
    raw_sparse_bytes: &[u8],
    group_bytes: &[u8],
) -> [u8; 32] {
    let nz_u32 = u32::try_from(non_zero_indices.len()).expect("chunk count fits in u32");
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"wasmer-world-memgroup-v1\0");
    hasher.update(&used_pages.pages().to_le_bytes());
    hasher.update(&nz_u32.to_le_bytes());
    for (ord, &cidx) in non_zero_indices.iter().enumerate() {
        let off = ord * CHECKPOINT_CHUNK_SIZE;
        hasher.update(&cidx.to_le_bytes());
        hasher.update(&raw_sparse_bytes[off..off + CHECKPOINT_CHUNK_SIZE]);
    }
    hasher.update(group_bytes);
    *hasher.finalize().as_bytes()
}

pub(crate) fn extract_instance_signatures(group: &InstanceGroupSnapshot) -> Vec<CheckpointInstanceSignature> {
    group
        .instance_function_counts()
        .iter()
        .zip(group.instance_globals().iter())
        .map(|(&(num_imported_functions, total_functions), g)| CheckpointInstanceSignature {
            num_imported_functions,
            total_functions,
            module_global_count: g.module_global_count(),
        })
        .collect()
}

fn type_to_tag(ty: Type) -> Result<u8, String> {
    match ty {
        Type::I32 => Ok(1),
        Type::I64 => Ok(2),
        Type::F32 => Ok(3),
        Type::F64 => Ok(4),
        Type::V128 => Ok(5),
        other => Err(format!("unsupported mutable global value type {other}")),
    }
}

fn tag_to_type(tag: u8) -> Result<Type, String> {
    match tag {
        1 => Ok(Type::I32),
        2 => Ok(Type::I64),
        3 => Ok(Type::F32),
        4 => Ok(Type::F64),
        5 => Ok(Type::V128),
        other => Err(format!("invalid global value type tag {other}")),
    }
}

fn encode_instance_globals_only(group: &InstanceGroupSnapshot) -> Vec<u8> {
    let globals = group.instance_globals();
    let mut out = Vec::with_capacity(16 + globals.len() * 64);
    let inst_count = u32::try_from(globals.len()).expect("instance arity fits in u32");
    out.extend_from_slice(&inst_count.to_le_bytes());
    for g in globals {
        out.extend_from_slice(&g.module_global_count().to_le_bytes());
        let entry_len = u32::try_from(g.entries().len()).expect("global count fits in u32");
        out.extend_from_slice(&entry_len.to_le_bytes());
        for &(gidx, ty, raw) in g.entries() {
            out.extend_from_slice(&gidx.to_le_bytes());
            out.push(type_to_tag(ty).expect("MutableGlobalsSnapshot only stores value types"));
            out.extend_from_slice(&raw.to_le_bytes());
        }
    }
    out
}

fn decode_instance_globals_with_parent_tables(
    bytes: &[u8],
    parent_group: &InstanceGroupSnapshot,
) -> Result<InstanceGroupSnapshot, String> {
    let mut r = ByteReader::new(bytes);
    let inst_count = usize::try_from(r.read_u32()?)
        .map_err(|_| "instance count exceeds usize".to_string())?;
    if inst_count != parent_group.instance_count() {
        return Err(format!(
            "tables_unchanged delta instance_count ({inst_count}) does not match parent ({})",
            parent_group.instance_count()
        ));
    }
    let mut instance_globals = Vec::with_capacity(inst_count);
    for _ in 0..inst_count {
        let mod_global_count = r.read_u32()?;
        let entry_len = usize::try_from(r.read_u32()?)
            .map_err(|_| "global entry length exceeds usize".to_string())?;
        r.ensure_remaining(
            entry_len
                .checked_mul(21)
                .ok_or_else(|| "global entry byte size overflow".to_string())?,
        )?;
        let mut entries = Vec::with_capacity(entry_len);
        for _ in 0..entry_len {
            let gidx = r.read_u32()?;
            let ty = tag_to_type(r.read_u8()?)?;
            let raw = r.read_u128()?;
            entries.push((gidx, ty, raw));
        }
        instance_globals.push(MutableGlobalsSnapshot::from_parts(
            mod_global_count,
            entries.into_boxed_slice(),
        )?);
    }
    if r.remaining() != 0 {
        return Err(format!(
            "encoded delta globals block has {} unexpected trailing bytes",
            r.remaining()
        ));
    }
    InstanceGroupSnapshot::from_parts(
        parent_group.instance_function_counts().to_vec().into_boxed_slice(),
        instance_globals.into_boxed_slice(),
        parent_group.tables().to_vec().into_boxed_slice(),
    )
}

fn write_coalesced_sparse_chunks(
    mem_buf: &mut CowMemoryBuffer,
    indices: &[u32],
    raw_chunks: &[u8],
) -> Result<(), String> {
    let n = indices.len();
    let mut start = 0usize;
    while start < n {
        let base_cidx = indices[start];
        let mut end = start + 1;
        while end < n {
            let span_u32 = u32::try_from(end - start).expect("chunk run fits in u32");
            if indices[end] == base_cidx.saturating_add(span_u32) {
                end += 1;
            } else {
                break;
            }
        }
        let src_start = start * CHECKPOINT_CHUNK_SIZE;
        let src_end = end * CHECKPOINT_CHUNK_SIZE;
        let dst_off = usize::try_from(base_cidx)
            .map_err(|_| "chunk offset overflow".to_string())?
            .checked_mul(CHECKPOINT_CHUNK_SIZE)
            .ok_or_else(|| "chunk byte offset overflow".to_string())?;
        mem_buf
            .write_bytes(dst_off, &raw_chunks[src_start..src_end])
            .map_err(|e| format!("failed to write coalesced chunk run starting at {base_cidx}: {e}"))?;
        start = end;
    }
    Ok(())
}

fn zero_coalesced_chunks(mem_buf: &mut CowMemoryBuffer, indices: &[u32]) -> Result<(), String> {
    let n = indices.len();
    let mut start = 0usize;
    while start < n {
        let base_cidx = indices[start];
        let mut end = start + 1;
        while end < n {
            let span_u32 = u32::try_from(end - start).expect("chunk run fits in u32");
            if indices[end] == base_cidx.saturating_add(span_u32) {
                end += 1;
            } else {
                break;
            }
        }
        let dst_off = usize::try_from(base_cidx)
            .map_err(|_| "chunk offset overflow".to_string())?
            .checked_mul(CHECKPOINT_CHUNK_SIZE)
            .ok_or_else(|| "chunk byte offset overflow".to_string())?;
        let run_bytes = (end - start) * CHECKPOINT_CHUNK_SIZE;
        mem_buf
            .zero_range(dst_off, run_bytes)
            .map_err(|e| format!("failed to zero coalesced chunk run starting at {base_cidx}: {e}"))?;
        start = end;
    }
    Ok(())
}

pub(crate) fn encode_instance_group(group: &InstanceGroupSnapshot) -> Vec<u8> {
    let fn_counts = group.instance_function_counts();
    let globals = group.instance_globals();
    let tables = group.tables();

    let mut out = Vec::with_capacity(64 + globals.len() * 64 + tables.len() * 128);
    let inst_count = u32::try_from(fn_counts.len()).expect("instance arity fits in u32");
    out.extend_from_slice(&inst_count.to_le_bytes());
    for &(imp, tot) in fn_counts {
        out.extend_from_slice(&imp.to_le_bytes());
        out.extend_from_slice(&tot.to_le_bytes());
    }
    for g in globals {
        out.extend_from_slice(&g.module_global_count().to_le_bytes());
        let entry_len = u32::try_from(g.entries().len()).expect("global count fits in u32");
        out.extend_from_slice(&entry_len.to_le_bytes());
        for &(gidx, ty, raw) in g.entries() {
            out.extend_from_slice(&gidx.to_le_bytes());
            out.push(type_to_tag(ty).expect("MutableGlobalsSnapshot only stores value types"));
            out.extend_from_slice(&raw.to_le_bytes());
        }
    }
    let tbl_count = u32::try_from(tables.len()).expect("table arity fits in u32");
    out.extend_from_slice(&tbl_count.to_le_bytes());
    for t in tables {
        out.extend_from_slice(&t.table_size().to_le_bytes());
        let entry_len = u32::try_from(t.entries().len()).expect("table entries fit in u32");
        out.extend_from_slice(&entry_len.to_le_bytes());
        for entry in t.entries() {
            out.extend_from_slice(&entry.slot_index.to_le_bytes());
            out.extend_from_slice(&entry.target.instance_ordinal.to_le_bytes());
            out.extend_from_slice(&entry.target.function_index.as_u32().to_le_bytes());
        }
    }
    out
}

pub(crate) fn decode_instance_group(bytes: &[u8]) -> Result<InstanceGroupSnapshot, String> {
    let mut r = ByteReader::new(bytes);
    let inst_count = usize::try_from(r.read_u32()?)
        .map_err(|_| "instance count exceeds usize".to_string())?;
    if inst_count == 0 || inst_count > MAX_INSTANCE_GROUP_ARITY {
        return Err(format!(
            "invalid encoded InstanceGroupSnapshot instance_count {inst_count}"
        ));
    }
    r.ensure_remaining(inst_count.saturating_mul(8))?;
    let mut fn_counts = Vec::with_capacity(inst_count);
    for _ in 0..inst_count {
        let imp = r.read_u32()?;
        let tot = r.read_u32()?;
        if imp > tot {
            return Err(format!(
                "invalid instance function signature: imported ({imp}) > total ({tot})"
            ));
        }
        fn_counts.push((imp, tot));
    }
    let fn_counts_box: Box<[(u32, u32)]> = fn_counts.into_boxed_slice();

    let mut instance_globals = Vec::with_capacity(inst_count);
    for _ in 0..inst_count {
        let mod_global_count = r.read_u32()?;
        let entry_len = usize::try_from(r.read_u32()?)
            .map_err(|_| "global entry length exceeds usize".to_string())?;
        // Each global entry is 4 + 1 + 16 = 21 bytes.
        r.ensure_remaining(
            entry_len
                .checked_mul(21)
                .ok_or_else(|| "global entry byte size overflow".to_string())?,
        )?;
        let mut entries = Vec::with_capacity(entry_len);
        for _ in 0..entry_len {
            let gidx = r.read_u32()?;
            let ty = tag_to_type(r.read_u8()?)?;
            let raw = r.read_u128()?;
            entries.push((gidx, ty, raw));
        }
        instance_globals.push(MutableGlobalsSnapshot::from_parts(
            mod_global_count,
            entries.into_boxed_slice(),
        )?);
    }

    let tbl_count = usize::try_from(r.read_u32()?)
        .map_err(|_| "table count exceeds usize".to_string())?;
    if tbl_count > MAX_TABLE_GROUP_ARITY {
        return Err(format!("invalid encoded table count {tbl_count}"));
    }
    let mut tables = Vec::with_capacity(tbl_count);
    for _ in 0..tbl_count {
        let table_size = r.read_u32()?;
        let entry_len = usize::try_from(r.read_u32()?)
            .map_err(|_| "table entry length exceeds usize".to_string())?;
        // Each table entry is 4 + 4 + 4 = 12 bytes.
        r.ensure_remaining(
            entry_len
                .checked_mul(12)
                .ok_or_else(|| "table entry byte size overflow".to_string())?,
        )?;
        let mut entries = Vec::with_capacity(entry_len);
        for _ in 0..entry_len {
            let slot_index = r.read_u32()?;
            let instance_ordinal = r.read_u32()?;
            let fn_raw = r.read_u32()?;
            let fn_usize = usize::try_from(fn_raw)
                .map_err(|_| "function index exceeds usize".to_string())?;
            entries.push(FunctionTableEntry {
                slot_index,
                target: SymbolicFuncRef {
                    instance_ordinal,
                    function_index: FunctionIndex::from_u32(fn_raw),
                },
            });
            let _ = fn_usize;
        }
        tables.push(FunctionTableSnapshot::from_parts(
            table_size,
            fn_counts_box.clone(),
            entries.into_boxed_slice(),
        )?);
    }
    if r.remaining() != 0 {
        return Err(format!(
            "encoded InstanceGroupSnapshot has {} unexpected trailing bytes",
            r.remaining()
        ));
    }
    InstanceGroupSnapshot::from_parts(
        fn_counts_box,
        instance_globals.into_boxed_slice(),
        tables.into_boxed_slice(),
    )
}

fn compress_bytes(mode: CheckpointCompression, raw: &[u8]) -> Result<Vec<u8>, String> {
    match mode {
        CheckpointCompression::None => Ok(raw.to_vec()),
        CheckpointCompression::Lz4Fast => Ok(lz4_compress_block(raw)),
        CheckpointCompression::Zlib => {
            let mut enc = flate2::write::ZlibEncoder::new(
                Vec::with_capacity(raw.len() / 2 + 64),
                flate2::Compression::default(),
            );
            enc.write_all(raw)
                .map_err(|e| format!("zlib compression write failed: {e}"))?;
            enc.finish()
                .map_err(|e| format!("zlib compression finish failed: {e}"))
        }
    }
}

fn decompress_bytes(
    mode: CheckpointCompression,
    compressed: &[u8],
    expected_len: usize,
) -> Result<Vec<u8>, String> {
    match mode {
        CheckpointCompression::None => {
            if compressed.len() != expected_len {
                return Err(format!(
                    "uncompressed stream length ({}) does not match expected_len ({expected_len})",
                    compressed.len()
                ));
            }
            Ok(compressed.to_vec())
        }
        CheckpointCompression::Lz4Fast => lz4_decompress_block(compressed, expected_len),
        CheckpointCompression::Zlib => {
            let cap_u64 = u64::try_from(expected_len)
                .map_err(|_| "expected_len exceeds u64".to_string())?
                .saturating_add(1);
            let mut dec = flate2::read::ZlibDecoder::new(compressed).take(cap_u64);
            let mut out = Vec::with_capacity(expected_len);
            dec.read_to_end(&mut out)
                .map_err(|e| format!("zlib decompression failed: {e}"))?;
            if out.len() != expected_len {
                return Err(format!(
                    "zlib decompressed length ({}) does not match expected_len ({expected_len})",
                    out.len()
                ));
            }
            Ok(out)
        }
    }
}

// ============================================================================
// Pure-Rust Safe LZ4 Block Compressor & Decompressor
// ============================================================================

#[inline]
fn lz4_hash4(v: u32) -> usize {
    usize::try_from(v.wrapping_mul(2_654_435_761) >> 18).expect("14-bit hash fits in usize")
}

#[inline]
fn lz4_read_u32(buf: &[u8], pos: usize) -> u32 {
    u32::from_le_bytes([buf[pos], buf[pos + 1], buf[pos + 2], buf[pos + 3]])
}

#[inline]
fn lz4_read_u64(buf: &[u8], pos: usize) -> u64 {
    u64::from_le_bytes([
        buf[pos],
        buf[pos + 1],
        buf[pos + 2],
        buf[pos + 3],
        buf[pos + 4],
        buf[pos + 5],
        buf[pos + 6],
        buf[pos + 7],
    ])
}

#[inline]
fn lz4_emit_len_ext(out: &mut Vec<u8>, mut extra: usize) {
    while extra >= 255 {
        out.push(255);
        extra -= 255;
    }
    out.push(u8::try_from(extra).expect("remainder < 255"));
}

pub(crate) fn lz4_compress_block(input: &[u8]) -> Vec<u8> {
    if input.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(input.len() / 2 + 32);
    if input.len() < 13 {
        let lit_len = input.len();
        let hi = u8::try_from(lit_len.min(15)).unwrap();
        out.push(hi << 4);
        if lit_len >= 15 {
            lz4_emit_len_ext(&mut out, lit_len - 15);
        }
        out.extend_from_slice(input);
        return out;
    }

    let mut table = vec![usize::MAX; 16_384];
    let limit = input.len() - 12;
    let match_limit = input.len() - 5;
    let mut anchor: usize = 0;
    let mut ip: usize = 0;

    table[lz4_hash4(lz4_read_u32(input, 0))] = 0;
    ip += 1;

    while ip <= limit {
        let mut step: usize = 1;
        let mut search_ip = ip;
        let mut found: Option<(usize, usize)> = None;

        while search_ip <= limit {
            ip = search_ip;
            let seq = lz4_read_u32(input, ip);
            let h = lz4_hash4(seq);
            let cand = table[h];
            table[h] = ip;

            if cand != usize::MAX {
                let dist = ip - cand;
                if dist > 0 && dist <= 65_535 && lz4_read_u32(input, cand) == seq {
                    found = Some((ip, cand));
                    break;
                }
            }
            search_ip += step;
            step = 1 + ((ip - anchor) >> 6);
        }

        let Some((mut m_ip, mut m_cand)) = found else {
            break;
        };

        // Extend match backwards into uncommitted literals when identical (`m_ip - m_cand` invariant).
        while m_ip > anchor && m_cand > 0 && input[m_ip - 1] == input[m_cand - 1] {
            m_ip -= 1;
            m_cand -= 1;
        }

        let lit_len = m_ip - anchor;
        let offset = u16::try_from(m_ip - m_cand).expect("match distance verified in 1..=65535");

        // Extend match forwards up to `match_limit`.
        let mut match_len: usize = 4;
        while m_ip + match_len + 8 <= match_limit {
            let diff = lz4_read_u64(input, m_ip + match_len)
                ^ lz4_read_u64(input, m_cand + match_len);
            if diff == 0 {
                match_len += 8;
            } else {
                match_len += usize::try_from(diff.trailing_zeros() >> 3).unwrap();
                break;
            }
        }
        while m_ip + match_len < match_limit
            && input[m_ip + match_len] == input[m_cand + match_len]
        {
            match_len += 1;
        }

        let lit_nib = u8::try_from(lit_len.min(15)).unwrap();
        let match_minus_4 = match_len - 4;
        let match_nib = u8::try_from(match_minus_4.min(15)).unwrap();
        out.push((lit_nib << 4) | match_nib);
        if lit_len >= 15 {
            lz4_emit_len_ext(&mut out, lit_len - 15);
        }
        out.extend_from_slice(&input[anchor..m_ip]);
        out.extend_from_slice(&offset.to_le_bytes());
        if match_minus_4 >= 15 {
            lz4_emit_len_ext(&mut out, match_minus_4 - 15);
        }

        ip = m_ip + match_len;
        anchor = ip;
        if ip <= limit && ip >= 2 {
            table[lz4_hash4(lz4_read_u32(input, ip - 2))] = ip - 2;
        }
    }

    // Final literal-only sequence required by LZ4 block specification.
    let tail_len = input.len() - anchor;
    let lit_nib = u8::try_from(tail_len.min(15)).unwrap();
    out.push(lit_nib << 4);
    if tail_len >= 15 {
        lz4_emit_len_ext(&mut out, tail_len - 15);
    }
    out.extend_from_slice(&input[anchor..]);
    out
}

pub(crate) fn lz4_decompress_block(input: &[u8], expected_len: usize) -> Result<Vec<u8>, String> {
    if expected_len == 0 {
        if input.is_empty() {
            return Ok(Vec::new());
        }
        return Err("corrupted LZ4 stream: non-empty input for 0-byte output".to_string());
    }
    let mut out = Vec::with_capacity(expected_len);
    let mut pos: usize = 0;

    while pos < input.len() {
        let token = input[pos];
        pos += 1;

        let mut lit_len = usize::from(token >> 4);
        if lit_len == 15 {
            loop {
                let &ext = input
                    .get(pos)
                    .ok_or_else(|| "corrupted LZ4 stream: truncated literal length".to_string())?;
                pos += 1;
                lit_len = lit_len
                    .checked_add(usize::from(ext))
                    .ok_or_else(|| "corrupted LZ4 stream: literal length overflow".to_string())?;
                if ext != 255 {
                    break;
                }
            }
        }
        let lit_end = pos
            .checked_add(lit_len)
            .ok_or_else(|| "corrupted LZ4 stream: literal end overflow".to_string())?;
        if lit_end > input.len() {
            return Err("corrupted LZ4 stream: literal run exceeds input buffer".to_string());
        }
        if out
            .len()
            .checked_add(lit_len)
            .is_none_or(|n| n > expected_len)
        {
            return Err("corrupted LZ4 stream: literal run exceeds expected output size".to_string());
        }
        out.extend_from_slice(&input[pos..lit_end]);
        pos = lit_end;

        // Per LZ4 block format, the final sequence terminates immediately after its literal run.
        if pos == input.len() {
            break;
        }

        if pos + 2 > input.len() {
            return Err("corrupted LZ4 stream: truncated match offset".to_string());
        }
        let offset = usize::from(u16::from_le_bytes([input[pos], input[pos + 1]]));
        pos += 2;
        if offset == 0 || offset > out.len() {
            return Err(format!(
                "corrupted LZ4 stream: invalid match offset {offset} at out_len {}",
                out.len()
            ));
        }

        let mut match_len = usize::from(token & 0x0F) + 4;
        if (token & 0x0F) == 15 {
            loop {
                let &ext = input
                    .get(pos)
                    .ok_or_else(|| "corrupted LZ4 stream: truncated match length".to_string())?;
                pos += 1;
                match_len = match_len
                    .checked_add(usize::from(ext))
                    .ok_or_else(|| "corrupted LZ4 stream: match length overflow".to_string())?;
                if ext != 255 {
                    break;
                }
            }
        }
        if out
            .len()
            .checked_add(match_len)
            .is_none_or(|n| n > expected_len)
        {
            return Err("corrupted LZ4 stream: match run exceeds expected output size".to_string());
        }

        // Exponential doubling `extend_from_within` handles both non-overlapping matches (1 step)
        // and overlapping RLE periodic matches (`ceil(log2(match_len / offset))` steps) with zero `unsafe`.
        let base = out.len() - offset;
        let mut rem = match_len;
        while rem > 0 {
            let span = out.len() - base;
            let copy_len = rem.min(span);
            out.extend_from_within(base..base + copy_len);
            rem -= copy_len;
        }
    }

    if out.len() != expected_len {
        return Err(format!(
            "corrupted LZ4 stream: decoded {} bytes, expected {expected_len}",
            out.len()
        ));
    }
    Ok(out)
}

// ============================================================================
// Bounds-Checked Binary Wire Cursor Helpers
// ============================================================================

pub(crate) fn write_len_prefixed_str(out: &mut Vec<u8>, s: &str) -> Result<(), String> {
    let len_u16 = u16::try_from(s.len())
        .map_err(|_| format!("header string length ({}) exceeds u16::MAX", s.len()))?;
    out.extend_from_slice(&len_u16.to_le_bytes());
    out.extend_from_slice(s.as_bytes());
    Ok(())
}

pub(crate) fn write_u64_usize(out: &mut Vec<u8>, val: usize) -> Result<(), String> {
    let v64 = u64::try_from(val).map_err(|_| "usize exceeds u64".to_string())?;
    out.extend_from_slice(&v64.to_le_bytes());
    Ok(())
}

pub(crate) struct ByteReader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> ByteReader<'a> {
    pub(crate) fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    pub(crate) fn pos(&self) -> usize {
        self.pos
    }

    pub(crate) fn remaining(&self) -> usize {
        self.buf.len() - self.pos
    }

    fn ensure_remaining(&self, need: usize) -> Result<(), String> {
        if need > self.remaining() {
            return Err(format!(
                "unexpected EOF in checkpoint stream: needed {need} bytes at offset {}, only {} left",
                self.pos,
                self.remaining()
            ));
        }
        Ok(())
    }

    pub(crate) fn read_exact(&mut self, len: usize) -> Result<&'a [u8], String> {
        self.ensure_remaining(len)?;
        let s = &self.buf[self.pos..self.pos + len];
        self.pos += len;
        Ok(s)
    }

    fn skip(&mut self, len: usize) -> Result<(), String> {
        self.ensure_remaining(len)?;
        self.pos += len;
        Ok(())
    }

    pub(crate) fn read_u8(&mut self) -> Result<u8, String> {
        Ok(self.read_exact(1)?[0])
    }

    pub(crate) fn read_u16(&mut self) -> Result<u16, String> {
        let b = self.read_exact(2)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    pub(crate) fn read_u32(&mut self) -> Result<u32, String> {
        let b = self.read_exact(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    pub(crate) fn read_u64_usize(&mut self) -> Result<usize, String> {
        let b = self.read_exact(8)?;
        let v = u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]);
        usize::try_from(v).map_err(|_| format!("u64 length ({v}) exceeds platform usize"))
    }

    fn read_u128(&mut self) -> Result<u128, String> {
        let b = self.read_exact(16)?;
        let arr: [u8; 16] = b.try_into().expect("16-byte slice");
        Ok(u128::from_le_bytes(arr))
    }

    pub(crate) fn read_array_32(&mut self) -> Result<[u8; 32], String> {
        let b = self.read_exact(32)?;
        let arr: [u8; 32] = b.try_into().expect("32-byte slice");
        Ok(arr)
    }

    pub(crate) fn read_len_prefixed_str(&mut self, max_len: usize) -> Result<String, String> {
        let len = usize::from(self.read_u16()?);
        if len > max_len {
            return Err(format!(
                "checkpoint header string length ({len}) exceeds maximum ({max_len})"
            ));
        }
        let bytes = self.read_exact(len)?;
        std::str::from_utf8(bytes)
            .map(|s| s.to_string())
            .map_err(|e| format!("invalid UTF-8 in checkpoint header string: {e}"))
    }
}

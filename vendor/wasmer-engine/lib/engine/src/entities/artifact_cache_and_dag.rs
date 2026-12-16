//! Content-Addressed Multi-Process `.wasmu` Artifact Cache (`ENG-20`), `BLAKE3` `4 KiB`
//! Chunk-Deduplicated Checkpoint DAG Store (`CHK-23`), Portable Cross-Machine Worker Bundles
//! (`CHK-16`), Ephemeral Secret & Socket Scrubbing Policies (`CHK-26`), and Per-Tenant
//! Encrypt-then-MAC Snapshot Encryption (`SEC-14`).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering, compiler_fence};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use wasmer_types::{ARTIFACT_VERSION, Pages, WASM_PAGE_SIZE};
use wasmer_vm::CowMemoryBuffer;

use crate::world_checkpoint::{
    decode_instance_group, encode_instance_group, lz4_compress_block, lz4_decompress_block,
};
use crate::{
    AsEngineRef, CheckpointInstanceSignature, CowOverlayVfs, Engine, InstanceGroupSnapshot, Module,
    Store, WorldSlot, compute_slot_memory_group_digest, compute_world_state_digest,
};

/// 8-byte magic header for per-tenant Encrypt-then-MAC snapshot envelopes (`SEC-14`).
pub const ENCRYPTED_SNAPSHOT_MAGIC: [u8; 8] = *b"WSNAPENC";

/// Current wire format version for [`EncryptedSnapshotEnvelope`] (`SEC-14`).
pub const ENCRYPTED_SNAPSHOT_VERSION: u16 = 1;

/// `4 KiB` (`4,096` bytes = `1/16` WebAssembly page = `WORLD_CHECKPOINT_PAGE_SIZE`)
/// content-addressed chunk granularity used by [`CheckpointDagStore`] (`CHK-23`), eliminating
/// sub-page write amplification on scattered allocator arenas (`pymalloc`, SQLite WAL) while
/// `.wpak` pack files amortize filesystem I/O to `O(1)` atomic writes per commit.
pub const DAG_CHUNK_SIZE: usize = 4_096;

/// 8-byte magic header for [`CheckpointDagStore`] immutable chunk pack files (`.wpak`).
pub const DAG_PACK_MAGIC: [u8; 8] = *b"WDAGPAK1";

/// 8-byte magic header for [`CheckpointDagStore`] DAG node manifests (`.wnod`).
pub const DAG_NODE_MAGIC: [u8; 8] = *b"WDAGNOD1";

/// 8-byte magic header for [`PortableWorkerBundle`] cross-machine bundles (`.wbnd`, `CHK-16`).
pub const PORTABLE_BUNDLE_MAGIC: [u8; 8] = *b"WCHKBUN1";

const ENDIANNESS_LITTLE: u8 = b'L';
const MAX_TENANT_ID_BYTES: usize = 1_024;
const MAX_DAG_PARENTS: usize = 1_024;
const MAX_DAG_CHUNKS_PER_NODE: usize = 1_048_576; // up to 4 GiB Wasm32 linear memory (`1,048,576 * 4 KiB`)
const L1_DIR_BUCKET_CHUNKS: u32 = 128; // `128 * 4 KiB = 512 KiB` VA per Merkle L1 page-table bucket
const MAX_L1_BUCKETS_PER_NODE: usize = 8_192; // `8,192 * 512 KiB = 4 GiB` Wasm32 linear memory
const MAX_STRING_FIELD_BYTES: usize = 4_096;

static STAGING_SEQ: AtomicU64 = AtomicU64::new(1);

fn next_staging_filename(prefix: &str, ext: &str) -> String {
    let pid = std::process::id();
    let seq = STAGING_SEQ.fetch_add(1, Ordering::Relaxed);
    format!("tmp.{pid}.{seq}.{prefix}.{ext}")
}

fn hex_encode_32(bytes: &[u8; 32]) -> String {
    let mut s = String::with_capacity(64);
    for &b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut s, "{b:02x}");
    }
    s
}

fn atomic_write_file(staging_dir: &Path, target_path: &Path, data: &[u8]) -> Result<(), String> {
    fs::create_dir_all(staging_dir).map_err(|e| {
        format!(
            "failed to create staging directory `{}`: {e}",
            staging_dir.display()
        )
    })?;
    if let Some(parent) = target_path.parent() {
        fs::create_dir_all(parent).map_err(|e| {
            format!(
                "failed to create target parent directory `{}`: {e}",
                parent.display()
            )
        })?;
    }
    let tmp_name = next_staging_filename("atomic", "part");
    let tmp_path = staging_dir.join(tmp_name);
    let write_res = (|| -> Result<(), String> {
        let mut f = File::create(&tmp_path)
            .map_err(|e| format!("failed to create staging file `{}`: {e}", tmp_path.display()))?;
        f.write_all(data)
            .map_err(|e| format!("failed to write staging file `{}`: {e}", tmp_path.display()))?;
        f.flush()
            .map_err(|e| format!("failed to flush staging file `{}`: {e}", tmp_path.display()))?;
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    if let Err(err) = fs::rename(&tmp_path, target_path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!(
            "atomic rename `{}` -> `{}` failed: {err}",
            tmp_path.display(),
            target_path.display()
        ));
    }
    Ok(())
}

#[inline]
fn is_all_zero_chunk(chunk: &[u8]) -> bool {
    let mut chunks = chunk.chunks_exact(8);
    for w in &mut chunks {
        if u64::from_ne_bytes([w[0], w[1], w[2], w[3], w[4], w[5], w[6], w[7]]) != 0 {
            return false;
        }
    }
    chunks.remainder().iter().all(|&b| b == 0)
}

// ============================================================================
// 1. SEC-14: Per-Tenant Encrypt-then-MAC Snapshot Encryption
// ============================================================================

/// 256-bit per-tenant master encryption key (`SEC-14`) whose key bytes are redacted from `Debug`
/// logs and deterministically scrubbed to `0x00` on `Drop`.
#[derive(Clone)]
pub struct TenantEncryptionKey {
    master_key: [u8; 32],
}

impl Drop for TenantEncryptionKey {
    fn drop(&mut self) {
        self.master_key.fill(0);
        std::hint::black_box(&mut self.master_key);
        compiler_fence(Ordering::SeqCst);
    }
}

impl fmt::Debug for TenantEncryptionKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TenantEncryptionKey([REDACTED 256-bit])")
    }
}

impl TenantEncryptionKey {
    /// Wraps a raw 32-byte (`256`-bit) master key.
    pub fn from_bytes(master_key: [u8; 32]) -> Self {
        Self { master_key }
    }

    /// Derives a domain-separated 256-bit [`TenantEncryptionKey`] from `tenant_id` and arbitrary
    /// input key material (`ikm`) using `BLAKE3` key derivation.
    pub fn derive(tenant_id: &str, ikm: &[u8]) -> Self {
        let ctx = format!("wasmer-unified-v1 sec14 tenant-master-key:{tenant_id}");
        Self {
            master_key: blake3::derive_key(&ctx, ikm),
        }
    }

    fn derive_subkeys(&self) -> ([u8; 32], [u8; 32]) {
        let k_enc = blake3::derive_key(
            "wasmer-unified-v1 sec14 snapshot stream-enc subkey",
            &self.master_key,
        );
        let k_mac = blake3::derive_key(
            "wasmer-unified-v1 sec14 snapshot etm-mac subkey",
            &self.master_key,
        );
        (k_enc, k_mac)
    }
}

/// Domain-separated Encrypt-then-MAC envelope (`WSNAPENC` v1) using `192`-bit CSPRNG nonces,
/// SIMD-accelerated `BLAKE3` keyed-XOF stream encryption, and constant-time 256-bit keyed
/// `BLAKE3` MAC authentication verified **prior** to allocation or decompression (`SEC-14`).
pub struct EncryptedSnapshotEnvelope;

impl EncryptedSnapshotEnvelope {
    /// Encrypts and authenticates `plaintext` for `tenant_id` under `key`, binding `aad` into the
    /// 256-bit authentication tag.
    pub fn encrypt(
        plaintext: &[u8],
        key: &TenantEncryptionKey,
        tenant_id: &str,
        aad: &[u8],
    ) -> Result<Vec<u8>, String> {
        if tenant_id.is_empty() || tenant_id.len() > MAX_TENANT_ID_BYTES {
            return Err(format!(
                "invalid tenant_id length ({}): expected 1..={MAX_TENANT_ID_BYTES}",
                tenant_id.len()
            ));
        }
        let mut nonce = [0u8; 24];
        getrandom::fill(&mut nonce)
            .map_err(|e| format!("OS CSPRNG getrandom failed while generating snapshot nonce: {e}"))?;
        Self::encrypt_with_nonce(plaintext, key, tenant_id, aad, nonce)
    }

    /// Deterministic nonce variant of [`Self::encrypt`] (used internally after CSPRNG generation).
    pub fn encrypt_with_nonce(
        plaintext: &[u8],
        key: &TenantEncryptionKey,
        tenant_id: &str,
        aad: &[u8],
        nonce: [u8; 24],
    ) -> Result<Vec<u8>, String> {
        if tenant_id.is_empty() || tenant_id.len() > MAX_TENANT_ID_BYTES {
            return Err(format!(
                "invalid tenant_id length ({}): expected 1..={MAX_TENANT_ID_BYTES}",
                tenant_id.len()
            ));
        }
        let (k_enc_root, k_mac_root) = key.derive_subkeys();
        let tid_len_u16 =
            u16::try_from(tenant_id.len()).map_err(|_| "tenant_id exceeds u16::MAX")?;
        let aad_digest = *blake3::hash(aad).as_bytes();
        let ct_len_u64 =
            u64::try_from(plaintext.len()).map_err(|_| "plaintext exceeds u64::MAX")?;

        let header_len = 8 + 2 + 24 + 2 + tenant_id.len() + 32 + 8;
        let mut out = Vec::with_capacity(header_len + plaintext.len() + 32);
        out.extend_from_slice(&ENCRYPTED_SNAPSHOT_MAGIC);
        out.extend_from_slice(&ENCRYPTED_SNAPSHOT_VERSION.to_le_bytes());
        out.extend_from_slice(&nonce);
        out.extend_from_slice(&tid_len_u16.to_le_bytes());
        out.extend_from_slice(tenant_id.as_bytes());
        out.extend_from_slice(&aad_digest);
        out.extend_from_slice(&ct_len_u64.to_le_bytes());

        // Derive per-message stream key from `(k_enc_root, nonce, tenant_id, aad_digest)`.
        let mut msg_kdf = blake3::Hasher::new_keyed(&k_enc_root);
        msg_kdf.update(b"msg-key-v1\0");
        msg_kdf.update(&nonce);
        msg_kdf.update(&tid_len_u16.to_le_bytes());
        msg_kdf.update(tenant_id.as_bytes());
        msg_kdf.update(&aad_digest);
        let k_msg = *msg_kdf.finalize().as_bytes();

        // Stream-encrypt via SIMD-accelerated BLAKE3 keyed XOF in 64 KiB blocks.
        let mut xof_hasher = blake3::Hasher::new_keyed(&k_msg);
        xof_hasher.update(b"xof-stream-v1\0");
        xof_hasher.update(&nonce);
        let mut reader = xof_hasher.finalize_xof();

        let ct_start = out.len();
        out.extend_from_slice(plaintext);
        Self::xor_keystream(&mut reader, &mut out[ct_start..]);

        // Compute 256-bit Encrypt-then-MAC over the entire header + ciphertext.
        let mut mac = blake3::Hasher::new_keyed(&k_mac_root);
        mac.update(b"wasmer-sec14-etm-v1\0");
        mac.update(&out);
        let tag = mac.finalize();
        out.extend_from_slice(tag.as_bytes());
        Ok(out)
    }

    /// Verifies the 256-bit Encrypt-then-MAC tag, `expected_tenant_id`, and `aad` in constant
    /// time **prior** to allocating or decrypting the payload (`SEC-14`).
    pub fn decrypt(
        envelope: &[u8],
        key: &TenantEncryptionKey,
        expected_tenant_id: &str,
        aad: &[u8],
    ) -> Result<Vec<u8>, String> {
        const MIN_ENVELOPE_LEN: usize = 8 + 2 + 24 + 2 + 32 + 8 + 32; // 108 bytes
        if envelope.len() < MIN_ENVELOPE_LEN {
            return Err(format!(
                "encrypted snapshot envelope too short ({} bytes < {MIN_ENVELOPE_LEN})",
                envelope.len()
            ));
        }
        if envelope[0..8] != ENCRYPTED_SNAPSHOT_MAGIC {
            return Err("invalid encrypted snapshot magic: expected `WSNAPENC`".to_string());
        }
        let version = u16::from_le_bytes([envelope[8], envelope[9]]);
        if version != ENCRYPTED_SNAPSHOT_VERSION {
            return Err(format!(
                "unsupported encrypted snapshot format version {version} (expected {ENCRYPTED_SNAPSHOT_VERSION})"
            ));
        }

        let (body, tag_slice) = envelope.split_at(envelope.len() - 32);
        let tag_arr: [u8; 32] = tag_slice.try_into().expect("32-byte tag slice");
        let provided_tag = blake3::Hash::from_bytes(tag_arr);

        let (k_enc_root, k_mac_root) = key.derive_subkeys();

        // 1. Constant-time MAC verification over `body` BEFORE trusting any variable-length field!
        let mut mac = blake3::Hasher::new_keyed(&k_mac_root);
        mac.update(b"wasmer-sec14-etm-v1\0");
        mac.update(body);
        let expected_tag = mac.finalize();
        if expected_tag != provided_tag {
            return Err(
                "encrypted snapshot authentication failed: invalid tenant key, tampered ciphertext, or corrupted MAC"
                    .to_string(),
            );
        }

        // 2. Parse authenticated header fields and verify tenant_id + AAD binding.
        let nonce: [u8; 24] = body[10..34].try_into().expect("24-byte nonce");
        let tid_len = usize::from(u16::from_le_bytes([body[34], body[35]]));
        if tid_len == 0 || tid_len > MAX_TENANT_ID_BYTES || 36 + tid_len + 40 > body.len() {
            return Err("malformed tenant_id length in encrypted snapshot header".to_string());
        }
        let env_tid = std::str::from_utf8(&body[36..36 + tid_len])
            .map_err(|_| "invalid UTF-8 tenant_id in encrypted snapshot header".to_string())?;
        if env_tid != expected_tenant_id {
            return Err(format!(
                "encrypted snapshot tenant mismatch: envelope belongs to `{env_tid}`, caller requested `{expected_tenant_id}`"
            ));
        }

        let aad_off = 36 + tid_len;
        let env_aad_arr: [u8; 32] = body[aad_off..aad_off + 32]
            .try_into()
            .expect("32-byte aad digest");
        let env_aad_hash = blake3::Hash::from_bytes(env_aad_arr);
        let caller_aad_hash = blake3::hash(aad);
        if env_aad_hash != caller_aad_hash {
            return Err("encrypted snapshot AAD verification failed".to_string());
        }

        let len_off = aad_off + 32;
        let ct_len_bytes: [u8; 8] = body[len_off..len_off + 8]
            .try_into()
            .expect("8-byte length");
        let ct_len = usize::try_from(u64::from_le_bytes(ct_len_bytes))
            .map_err(|_| "ciphertext length exceeds platform usize".to_string())?;
        let ct_off = len_off + 8;
        if body.len() - ct_off != ct_len {
            return Err("encrypted snapshot ciphertext length mismatch".to_string());
        }

        // 3. Decrypt authenticated ciphertext.
        let tid_len_u16 = u16::try_from(tid_len).expect("verified <= 1024");
        let mut msg_kdf = blake3::Hasher::new_keyed(&k_enc_root);
        msg_kdf.update(b"msg-key-v1\0");
        msg_kdf.update(&nonce);
        msg_kdf.update(&tid_len_u16.to_le_bytes());
        msg_kdf.update(env_tid.as_bytes());
        msg_kdf.update(&env_aad_arr);
        let k_msg = *msg_kdf.finalize().as_bytes();

        let mut xof_hasher = blake3::Hasher::new_keyed(&k_msg);
        xof_hasher.update(b"xof-stream-v1\0");
        xof_hasher.update(&nonce);
        let mut reader = xof_hasher.finalize_xof();

        let mut plain = body[ct_off..].to_vec();
        Self::xor_keystream(&mut reader, &mut plain);
        Ok(plain)
    }

    fn xor_keystream(reader: &mut blake3::OutputReader, buf: &mut [u8]) {
        let mut keystream = [0u8; 65_536];
        for chunk in buf.chunks_mut(65_536) {
            let ks = &mut keystream[..chunk.len()];
            reader.fill(ks);
            let (p_pre, p_u64, p_suf) = unsafe { chunk.align_to_mut::<u64>() };
            let mut off = 0usize;
            for b in p_pre.iter_mut() {
                *b ^= ks[off];
                off += 1;
            }
            for w in p_u64.iter_mut() {
                let kw = u64::from_le_bytes([
                    ks[off],
                    ks[off + 1],
                    ks[off + 2],
                    ks[off + 3],
                    ks[off + 4],
                    ks[off + 5],
                    ks[off + 6],
                    ks[off + 7],
                ]);
                *w ^= kw;
                off += 8;
            }
            for b in p_suf.iter_mut() {
                *b ^= ks[off];
                off += 1;
            }
        }
        keystream.fill(0);
        std::hint::black_box(&mut keystream);
    }
}

// ============================================================================
// 2. CHK-26: Ephemeral Token, Secret File & Socket Scrubbing Policy
// ============================================================================

/// Action taken when [`RestoreSanitizePolicy`] matches a sensitive environment variable (`CHK-26`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EnvScrubAction {
    /// Completely remove matching `KEY=VALUE` entries after zeroing their byte buffers.
    Remove,
    /// Replace the value with a non-secret placeholder (`KEY=<placeholder>`) after zeroing the
    /// original secret buffer.
    RedactPlaceholder(String),
}

/// Summary of secrets and ephemeral handles scrubbed by [`RestoreSanitizePolicy`] (`CHK-26`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SanitizeReport {
    /// Count of sensitive `KEY=VALUE` environment variables removed or redacted.
    pub scrubbed_env_vars: usize,
    /// Count of secret VFS files unlinked and volatile-zeroed (including open secret FDs).
    pub scrubbed_vfs_files: usize,
    /// Count of ephemeral external/socket/lease file descriptors closed.
    pub closed_ephemeral_fds: usize,
}

/// Declarative pre-save and post-restore sanitization policy (`CHK-26`) ensuring live API tokens,
/// credentials, secret files, and transient socket/lease FDs never leak across persisted or
/// waking [`WorldSlot`] snapshots.
#[derive(Clone, Debug)]
pub struct RestoreSanitizePolicy {
    env_action: EnvScrubAction,
    env_exact_keys_upper: BTreeSet<String>,
    env_key_substrings_upper: Vec<String>,
    vfs_exact_paths: BTreeSet<String>,
    vfs_prefixes: Vec<String>,
    vfs_suffixes: Vec<String>,
    close_ephemeral_fds: bool,
}

impl Default for RestoreSanitizePolicy {
    fn default() -> Self {
        Self::strict_defaults()
    }
}

impl RestoreSanitizePolicy {
    /// Creates an empty [`RestoreSanitizePolicy`] (no rules active until configured).
    pub fn empty() -> Self {
        Self {
            env_action: EnvScrubAction::Remove,
            env_exact_keys_upper: BTreeSet::new(),
            env_key_substrings_upper: Vec::new(),
            vfs_exact_paths: BTreeSet::new(),
            vfs_prefixes: Vec::new(),
            vfs_suffixes: Vec::new(),
            close_ephemeral_fds: false,
        }
    }

    /// Production-hardened default policy scrubbing `API_KEY`, `SECRET`, `TOKEN`, `PASSWORD`,
    /// `AUTHORIZATION`, `BEARER`, `PRIVATE_KEY`, `AWS_SESSION`, `CREDENTIALS` env vars; unlinking
    /// `/.env`, `/world/.env`, `/run/secrets/*`, `/var/run/secrets/*`, `*.secret_token`, `*.pem`,
    /// `*.key`, and `*id_rsa` VFS files; and closing all ephemeral-flagged descriptors (`CHK-26`).
    pub fn strict_defaults() -> Self {
        Self {
            env_action: EnvScrubAction::Remove,
            env_exact_keys_upper: BTreeSet::new(),
            env_key_substrings_upper: [
                "API_KEY",
                "SECRET",
                "TOKEN",
                "PASSWORD",
                "PASSWD",
                "AUTHORIZATION",
                "BEARER",
                "PRIVATE_KEY",
                "AWS_SESSION",
                "CREDENTIALS",
            ]
            .into_iter()
            .map(str::to_string)
            .collect(),
            vfs_exact_paths: [
                "/.env",
                "/world/.env",
                "/tmp/.env",
                "/etc/secrets",
            ]
            .into_iter()
            .map(str::to_string)
            .collect(),
            vfs_prefixes: [
                "/run/secrets/",
                "/var/run/secrets/",
                "/world/.secrets/",
            ]
            .into_iter()
            .map(str::to_string)
            .collect(),
            vfs_suffixes: [
                "/.env",
                ".secret_token",
                ".secret",
                "_key.pem",
                "-key.pem",
                "/privkey.pem",
                ".key",
                "/id_rsa",
                "/id_ed25519",
            ]
            .into_iter()
            .map(str::to_string)
            .collect(),
            close_ephemeral_fds: true,
        }
    }

    /// Configures whether matched environment variables are removed or replaced with a placeholder.
    pub fn with_env_action(mut self, action: EnvScrubAction) -> Self {
        self.env_action = action;
        self
    }

    /// Adds an exact (case-insensitive) environment variable key to scrub.
    pub fn with_env_exact_key(mut self, key: impl AsRef<str>) -> Self {
        self.env_exact_keys_upper
            .insert(key.as_ref().to_ascii_uppercase());
        self
    }

    /// Adds a case-insensitive environment variable key substring (e.g. `"_TOKEN"`) to scrub.
    pub fn with_env_key_substring(mut self, sub: impl AsRef<str>) -> Self {
        self.env_key_substrings_upper
            .push(sub.as_ref().to_ascii_uppercase());
        self
    }

    /// Adds an exact normalized VFS path (e.g. `"/world/.env"`) to unlink and scrub.
    pub fn with_vfs_exact_path(mut self, path: impl Into<String>) -> Self {
        self.vfs_exact_paths.insert(path.into());
        self
    }

    /// Adds a VFS directory prefix (e.g. `"/run/secrets/"`) to unlink and scrub.
    pub fn with_vfs_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.vfs_prefixes.push(prefix.into());
        self
    }

    /// Adds a VFS filename suffix (e.g. `".secret_token"`) to unlink and scrub.
    pub fn with_vfs_suffix(mut self, suffix: impl Into<String>) -> Self {
        self.vfs_suffixes.push(suffix.into());
        self
    }

    /// Enables or disables closing ephemeral-flagged file descriptors (`CowOverlayVfs::mark_fd_ephemeral`).
    pub fn with_close_ephemeral_fds(mut self, close: bool) -> Self {
        self.close_ephemeral_fds = close;
        self
    }

    /// Returns `true` if environment variable name `key` matches this scrubbing policy.
    pub fn should_scrub_env_key(&self, key: &str) -> bool {
        let upper = key.to_ascii_uppercase();
        if self.env_exact_keys_upper.contains(&upper) {
            return true;
        }
        self.env_key_substrings_upper
            .iter()
            .any(|sub| upper.contains(sub.as_str()))
    }

    /// Returns `true` if normalized VFS path `path` matches this scrubbing policy.
    pub fn should_scrub_vfs_path(&self, path: &str) -> bool {
        if self.vfs_exact_paths.contains(path) {
            return true;
        }
        if self.vfs_prefixes.iter().any(|p| path.starts_with(p.as_str())) {
            return true;
        }
        self.vfs_suffixes.iter().any(|s| path.ends_with(s.as_str()))
    }

    /// Scrubs matching `KEY=VALUE` entries inside `env_vars` in-place (zeroing original secret
    /// buffers before removal or redaction), returning the number of scrubbed variables.
    pub fn sanitize_env_vars(&self, env_vars: &mut Vec<Vec<u8>>) -> usize {
        let mut scrubbed = 0usize;
        let mut retained = Vec::with_capacity(env_vars.len());
        for mut entry in env_vars.drain(..) {
            let eq_pos = entry.iter().position(|&b| b == b'=');
            let key_str = match eq_pos {
                Some(idx) => String::from_utf8_lossy(&entry[..idx]).into_owned(),
                None => String::from_utf8_lossy(&entry).into_owned(),
            };
            if self.should_scrub_env_key(&key_str) {
                scrubbed += 1;
                entry.fill(0);
                std::hint::black_box(entry.as_mut_slice());
                compiler_fence(Ordering::SeqCst);
                if let EnvScrubAction::RedactPlaceholder(ref ph) = self.env_action {
                    retained.push(format!("{key_str}={ph}").into_bytes());
                }
            } else {
                retained.push(entry);
            }
        }
        *env_vars = retained;
        scrubbed
    }

    /// Scrubs matching secret files and closes ephemeral descriptors on `vfs` (`CHK-26`).
    pub fn sanitize_vfs(&self, vfs: &mut CowOverlayVfs) -> SanitizeReport {
        let scrubbed_vfs_files = vfs.scrub_paths_matching(|p| self.should_scrub_vfs_path(p));
        let closed_ephemeral_fds = if self.close_ephemeral_fds {
            vfs.close_ephemeral_fds()
        } else {
            0
        };
        SanitizeReport {
            scrubbed_env_vars: 0,
            scrubbed_vfs_files,
            closed_ephemeral_fds,
        }
    }

    /// Scrubs both `vfs` and `env_vars` atomically according to this policy (`CHK-26`).
    pub fn sanitize_vfs_and_env(
        &self,
        vfs: &mut CowOverlayVfs,
        env_vars: &mut Vec<Vec<u8>>,
    ) -> SanitizeReport {
        let scrubbed_env_vars = self.sanitize_env_vars(env_vars);
        let mut rep = self.sanitize_vfs(vfs);
        rep.scrubbed_env_vars = scrubbed_env_vars;
        rep
    }
}

// ============================================================================
// 3. ENG-20: Lock-Free Content-Addressed Multi-Process `.wasmu` Artifact Cache
// ============================================================================

/// 256-bit `BLAKE3` content-addressed cache key binding `ARTIFACT_VERSION`, target CPU/OS,
/// [`Engine::deterministic_id`], and the WebAssembly binary's `BLAKE3` digest (`ENG-20`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ArtifactCacheKey([u8; 32]);

impl ArtifactCacheKey {
    /// Raw 32-byte `BLAKE3` cache key.
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// Lowercase 64-character hexadecimal representation.
    pub fn to_hex(&self) -> String {
        hex_encode_32(&self.0)
    }
}

impl fmt::Display for ArtifactCacheKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_hex())
    }
}

/// Telemetry and disk-usage snapshot of a [`ContentAddressedArtifactCache`] (`ENG-20`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ArtifactCacheStats {
    /// Number of compiled `.wasmu` artifacts currently resident on disk.
    pub artifact_count: usize,
    /// Total bytes consumed across all resident `.wasmu` files.
    pub total_bytes: u64,
    /// Configured byte budget (`None` = unlimited).
    pub max_total_bytes: Option<u64>,
    /// Cumulative cache hits observed through this handle.
    pub hits: u64,
    /// Cumulative cache misses (compilations) observed through this handle.
    pub misses: u64,
}

/// Lock-free, multi-process-safe content-addressed disk cache for precompiled `.wasmu`
/// Mach-O / ELF artifacts (`ENG-20`).
///
/// Uses atomic per-process/sequence staging writes (`staging/tmp.<pid>.<seq>.wasmu`) followed by
/// POSIX/OS atomic `fs::rename` onto `artifacts/<shard>/<blake3>.wasmu`, enabling 16+ concurrent
/// worker processes to compile and memory-map (`Module::deserialize_from_file`) shared modules
/// with zero lock contention, zero half-written file races, and `mtime`-ordered LRU eviction.
#[derive(Clone)]
pub struct ContentAddressedArtifactCache {
    root_dir: PathBuf,
    artifacts_dir: PathBuf,
    staging_dir: PathBuf,
    max_total_bytes: Option<u64>,
    hits: Arc<AtomicU64>,
    misses: Arc<AtomicU64>,
}

impl fmt::Debug for ContentAddressedArtifactCache {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ContentAddressedArtifactCache")
            .field("root_dir", &self.root_dir)
            .field("max_total_bytes", &self.max_total_bytes)
            .finish()
    }
}

impl ContentAddressedArtifactCache {
    /// Opens (or creates) a [`ContentAddressedArtifactCache`] at `root_dir` with an optional
    /// maximum disk budget `max_total_bytes`.
    pub fn open(root_dir: impl Into<PathBuf>, max_total_bytes: Option<u64>) -> Result<Self, String> {
        let root = root_dir.into();
        let artifacts_dir = root.join("artifacts");
        let staging_dir = root.join("staging");
        fs::create_dir_all(&artifacts_dir).map_err(|e| {
            format!(
                "failed to create artifact cache dir `{}`: {e}",
                artifacts_dir.display()
            )
        })?;
        fs::create_dir_all(&staging_dir).map_err(|e| {
            format!(
                "failed to create artifact staging dir `{}`: {e}",
                staging_dir.display()
            )
        })?;
        Ok(Self {
            root_dir: root,
            artifacts_dir,
            staging_dir,
            max_total_bytes,
            hits: Arc::new(AtomicU64::new(0)),
            misses: Arc::new(AtomicU64::new(0)),
        })
    }

    /// Root directory of this artifact cache.
    pub fn root_dir(&self) -> &Path {
        &self.root_dir
    }

    /// Computes the canonical [`ArtifactCacheKey`] for `wasm_bytes` under `engine`.
    pub fn compute_key(&self, engine: &Engine, wasm_bytes: &[u8]) -> ArtifactCacheKey {
        let wasm_hash = blake3::hash(wasm_bytes);
        let det_id = engine.deterministic_id();
        let mut h = blake3::Hasher::new();
        h.update(b"wasmer-artifact-cache-v1\0");
        h.update(&ARTIFACT_VERSION.to_le_bytes());
        h.update(std::env::consts::ARCH.as_bytes());
        h.update(&[0]);
        h.update(std::env::consts::OS.as_bytes());
        h.update(&[0]);
        h.update(det_id.as_bytes());
        h.update(&[0]);
        h.update(wasm_hash.as_bytes());
        ArtifactCacheKey(*h.finalize().as_bytes())
    }

    /// On-disk `.wasmu` path corresponding to `key`.
    pub fn artifact_path(&self, key: ArtifactCacheKey) -> PathBuf {
        let hex = key.to_hex();
        self.artifacts_dir
            .join(&hex[0..2])
            .join(format!("{hex}.wasmu"))
    }

    /// Attempts to load a precompiled [`Module`] from disk via file-backed
    /// `Module::deserialize_from_file` (`PR #196`). Returns `Ok(None)` on cache miss.
    pub fn get(
        &self,
        engine_ref: &impl AsEngineRef,
        wasm_bytes: &[u8],
    ) -> Result<Option<Module>, String> {
        let engine = engine_ref.as_engine_ref().engine().clone();
        let key = self.compute_key(&engine, wasm_bytes);
        let path = self.artifact_path(key);
        if !path.is_file() {
            return Ok(None);
        }
        // SAFETY: `path` lives inside `ContentAddressedArtifactCache` where files are published
        // exclusively via atomic rename of complete serialized `.wasmu` artifacts keyed by
        // `(ARTIFACT_VERSION, ARCH, OS, Engine::deterministic_id(), blake3(wasm_bytes))`.
        match unsafe { Module::deserialize_from_file(engine_ref, &path) } {
            Ok(module) => {
                if let Ok(f) = fs::OpenOptions::new().write(true).open(&path) {
                    let _ = f.set_modified(SystemTime::now());
                }
                self.hits.fetch_add(1, Ordering::Relaxed);
                Ok(Some(module))
            }
            Err(err) => {
                // Quarantine/remove corrupted file best-effort so `get_or_compile` self-heals.
                let _ = fs::remove_file(&path);
                Err(format!(
                    "corrupted cached `.wasmu` artifact `{}` removed: {err}",
                    path.display()
                ))
            }
        }
    }

    /// Serializes `module` and publishes it atomically into the content-addressed cache (`ENG-20`),
    /// enforcing `max_total_bytes` LRU eviction if configured.
    pub fn put(
        &self,
        engine: &Engine,
        wasm_bytes: &[u8],
        module: &Module,
    ) -> Result<PathBuf, String> {
        let key = self.compute_key(engine, wasm_bytes);
        let target = self.artifact_path(key);
        if !target.is_file() {
            let bytes = module
                .serialize()
                .map_err(|e| format!("failed to serialize compiled Module: {e}"))?;
            atomic_write_file(&self.staging_dir, &target, &bytes)?;
        }
        if self.max_total_bytes.is_some() {
            let _ = self.evict_to_budget_internal(Some(&target))?;
        }
        Ok(target)
    }

    /// Loads `wasm_bytes` from the content-addressed `.wasmu` cache on hit (`(module, true)`), or
    /// compiles and atomically publishes it on miss (`(module, false)`).
    pub fn get_or_compile(
        &self,
        store: &Store,
        wasm_bytes: &[u8],
    ) -> Result<(Module, bool), String> {
        if let Ok(Some(cached)) = self.get(store, wasm_bytes) {
            return Ok((cached, true));
        }
        self.misses.fetch_add(1, Ordering::Relaxed);
        let compiled = Module::new(store, wasm_bytes)
            .map_err(|e| format!("WebAssembly compilation failed: {e}"))?;
        let path = self.put(store.engine(), wasm_bytes, &compiled)?;
        // Re-open from the immutable file-backed `.wasmu` when still present so all workers share
        // OS page-cache text mappings (`PR #196`).
        if let Ok(mapped) = unsafe { Module::deserialize_from_file(store, &path) } {
            return Ok((mapped, false));
        }
        Ok((compiled, false))
    }

    /// Evicts oldest-`mtime` `.wasmu` artifacts until total cache usage is `<= max_total_bytes`,
    /// returning the number of evicted files.
    pub fn evict_to_budget(&self) -> Result<usize, String> {
        self.evict_to_budget_internal(None)
    }

    fn evict_to_budget_internal(&self, protected: Option<&Path>) -> Result<usize, String> {
        let Some(budget) = self.max_total_bytes else {
            return Ok(0);
        };
        let mut entries = self.scan_artifacts()?;
        let mut total: u64 = entries.iter().map(|e| e.1).sum();
        if total <= budget {
            return Ok(0);
        }
        entries.sort_by(|a, b| a.2.cmp(&b.2).then_with(|| a.0.cmp(&b.0)));
        let mut evicted = 0usize;
        for (path, sz, _) in entries {
            if total <= budget {
                break;
            }
            if protected.is_some_and(|p| p == path.as_path()) && sz <= budget {
                continue;
            }
            match fs::remove_file(&path) {
                Ok(()) => {
                    total = total.saturating_sub(sz);
                    evicted += 1;
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    total = total.saturating_sub(sz);
                }
                Err(_) => {}
            }
        }
        Ok(evicted)
    }

    fn scan_artifacts(&self) -> Result<Vec<(PathBuf, u64, SystemTime)>, String> {
        let mut list = Vec::new();
        let Ok(shards) = fs::read_dir(&self.artifacts_dir) else {
            return Ok(list);
        };
        for shard in shards.flatten() {
            let sp = shard.path();
            if !sp.is_dir() {
                continue;
            }
            let Ok(files) = fs::read_dir(&sp) else {
                continue;
            };
            for entry in files.flatten() {
                let fp = entry.path();
                if fp.extension().and_then(|s| s.to_str()) != Some("wasmu") {
                    continue;
                }
                if let Ok(meta) = fp.metadata()
                    && meta.is_file()
                {
                    let mtime = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
                    list.push((fp, meta.len(), mtime));
                }
            }
        }
        Ok(list)
    }

    /// Returns current resident file count, byte usage, and hit/miss counters (`ENG-20`).
    pub fn stats(&self) -> Result<ArtifactCacheStats, String> {
        let entries = self.scan_artifacts()?;
        let total_bytes = entries.iter().map(|e| e.1).sum();
        Ok(ArtifactCacheStats {
            artifact_count: entries.len(),
            total_bytes,
            max_total_bytes: self.max_total_bytes,
            hits: self.hits.load(Ordering::Relaxed),
            misses: self.misses.load(Ordering::Relaxed),
        })
    }
}

// ============================================================================
// 4. CHK-16 & CHK-23: Worker ABI Descriptor, Portable Worker Bundle &
//    BLAKE3 16 KiB Chunk-Deduplicated Checkpoint DAG Store
// ============================================================================

/// Portable target CPU, OS, artifact, and WebAssembly module compatibility descriptor (`CHK-16`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkerAbiDescriptor {
    /// Target CPU architecture (`"aarch64"`, `"x86_64"`, ...).
    pub cpu_arch: String,
    /// Host OS family tag (`"macos"`, `"linux"`, `"windows"`, ...).
    pub os_family: String,
    /// Little-endianness tag (`b'L'`).
    pub endianness: u8,
    /// WebAssembly linear-memory page size (`65,536`).
    pub wasm_page_size: u32,
    /// `wasmer_types::ARTIFACT_VERSION`.
    pub artifact_version: u32,
    /// Required [`Engine::deterministic_id`].
    pub engine_deterministic_id: String,
    /// Ordered `BLAKE3` digests of `[main_wasm, side_1_wasm, ..., side_k_wasm]` binaries.
    pub module_wasm_blake3_hashes: Vec<[u8; 32]>,
}

impl WorkerAbiDescriptor {
    /// Computes the canonical 256-bit `BLAKE3` digest of a WebAssembly module binary (`CHK-16`).
    pub fn hash_wasm_module(wasm_bytes: &[u8]) -> [u8; 32] {
        *blake3::hash(wasm_bytes).as_bytes()
    }

    /// Captures a [`WorkerAbiDescriptor`] for the current host and `engine`.
    pub fn for_engine(engine: &Engine, module_wasm_blake3_hashes: Vec<[u8; 32]>) -> Self {
        Self {
            cpu_arch: std::env::consts::ARCH.to_string(),
            os_family: std::env::consts::OS.to_string(),
            endianness: ENDIANNESS_LITTLE,
            wasm_page_size: u32::try_from(WASM_PAGE_SIZE).expect("65536 fits in u32"),
            artifact_version: ARTIFACT_VERSION,
            engine_deterministic_id: engine.deterministic_id(),
            module_wasm_blake3_hashes,
        }
    }

    /// Validates that `target_engine` (and optional `expected_module_hashes`) on a destination
    /// worker machine are ABI-compatible with this bundle (`CHK-16`).
    pub fn validate_on_worker(
        &self,
        target_engine: &Engine,
        expected_module_hashes: Option<&[[u8; 32]]>,
    ) -> Result<(), String> {
        if self.endianness != ENDIANNESS_LITTLE {
            return Err(format!(
                "worker ABI endianness mismatch: bundle endianness `0x{:02x}` != little-endian `0x4c`",
                self.endianness
            ));
        }
        if self.cpu_arch != std::env::consts::ARCH {
            return Err(format!(
                "worker CPU architecture mismatch: bundle requires `{}`, destination host is `{}`",
                self.cpu_arch,
                std::env::consts::ARCH
            ));
        }
        let expected_page = u32::try_from(WASM_PAGE_SIZE).expect("65536 fits in u32");
        if self.wasm_page_size != expected_page {
            return Err(format!(
                "WebAssembly page size mismatch: bundle={}, host={expected_page}",
                self.wasm_page_size
            ));
        }
        if self.artifact_version != ARTIFACT_VERSION {
            return Err(format!(
                "artifact version mismatch: bundle v{}, host v{ARTIFACT_VERSION}",
                self.artifact_version
            ));
        }
        let target_det = target_engine.deterministic_id();
        if self.engine_deterministic_id != target_det {
            return Err(format!(
                "Engine::deterministic_id mismatch: bundle requires `{}`, destination engine is `{target_det}`",
                self.engine_deterministic_id
            ));
        }
        if let Some(target_hashes) = expected_module_hashes
            && self.module_wasm_blake3_hashes != target_hashes
        {
            return Err(format!(
                "module binary BLAKE3 hash list mismatch: bundle has {} module(s), destination provided {} mismatched module(s)",
                self.module_wasm_blake3_hashes.len(),
                target_hashes.len()
            ));
        }
        Ok(())
    }
}

/// Metadata manifest for a single node inside a [`CheckpointDagStore`] (`CHK-23`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DagNodeManifest {
    /// Content-addressed 256-bit `BLAKE3` node identifier.
    pub node_id: [u8; 32],
    /// Zero, one, or multiple parent DAG node IDs (supporting linear chains, RL trees, and merges).
    pub parent_ids: Vec<[u8; 32]>,
    /// Committed WebAssembly [`Pages`] (`64 KiB` each).
    pub used_pages: Pages,
    /// Virtual reservation [`Pages`].
    pub reservation_pages: Pages,
    /// Host CPU architecture tag (`"aarch64"`, `"x86_64"`, ...).
    pub arch: String,
    /// Originating [`Engine::deterministic_id`].
    pub engine_deterministic_id: String,
    /// Per-instance `(num_imported_functions, total_functions, module_global_count)` signatures.
    pub instance_signatures: Vec<CheckpointInstanceSignature>,
    /// Two-level Merkle L1 page-directory buckets (`bucket_idx` covering `128 * 4 KiB = 512 KiB`
    /// of linear memory -> `BLAKE3` hash of the deduplicated L1 bucket chunk).
    pub l1_memory_dir_chunks: Vec<(u32, [u8; 32])>,
    /// Total count of non-zero `4 KiB` linear-memory pages referenced across all L1 buckets.
    pub non_zero_chunk_count: u32,
    /// Serialized [`InstanceGroupSnapshot`] (`CHK-02` globals + `CHK-03` symbolic function tables).
    pub encoded_group: Vec<u8>,
    /// Ordered `4 KiB` `BLAKE3` chunk hashes encoding the deduplicated embedder/VFS context.
    pub context_chunk_hashes: Vec<[u8; 32]>,
    /// Uncompressed byte length of the embedder/VFS context blob.
    pub context_uncompressed_len: usize,
    /// Canonical 256-bit `BLAKE3` `(memory, InstanceGroupSnapshot)` digest.
    pub memory_group_digest: [u8; 32],
    /// Canonical 256-bit `BLAKE3` Merkle world state digest.
    pub world_state_digest: [u8; 32],
}

impl DagNodeManifest {
    fn encode_authenticated(&self) -> Result<Vec<u8>, String> {
        let mut out = Vec::with_capacity(
            256 + self.l1_memory_dir_chunks.len() * 36
                + self.context_chunk_hashes.len() * 32
                + self.encoded_group.len(),
        );
        out.extend_from_slice(&DAG_NODE_MAGIC);
        out.extend_from_slice(&self.node_id);
        let par_cnt =
            u32::try_from(self.parent_ids.len()).map_err(|_| "parent_ids count overflow")?;
        out.extend_from_slice(&par_cnt.to_le_bytes());
        for pid in &self.parent_ids {
            out.extend_from_slice(pid);
        }
        out.extend_from_slice(&self.used_pages.pages().to_le_bytes());
        out.extend_from_slice(&self.reservation_pages.pages().to_le_bytes());
        put_str(&mut out, &self.arch)?;
        put_str(&mut out, &self.engine_deterministic_id)?;

        let sig_cnt = u32::try_from(self.instance_signatures.len())
            .map_err(|_| "instance_signatures overflow")?;
        out.extend_from_slice(&sig_cnt.to_le_bytes());
        for sig in &self.instance_signatures {
            out.extend_from_slice(&sig.num_imported_functions.to_le_bytes());
            out.extend_from_slice(&sig.total_functions.to_le_bytes());
            out.extend_from_slice(&sig.module_global_count.to_le_bytes());
        }

        out.extend_from_slice(&self.non_zero_chunk_count.to_le_bytes());
        let l1_cnt = u32::try_from(self.l1_memory_dir_chunks.len())
            .map_err(|_| "l1_memory_dir_chunks overflow")?;
        out.extend_from_slice(&l1_cnt.to_le_bytes());
        for &(bidx, ref h) in &self.l1_memory_dir_chunks {
            out.extend_from_slice(&bidx.to_le_bytes());
            out.extend_from_slice(h);
        }

        put_bytes(&mut out, &self.encoded_group)?;
        let ctx_chk_cnt = u32::try_from(self.context_chunk_hashes.len())
            .map_err(|_| "context_chunk_hashes overflow")?;
        out.extend_from_slice(&ctx_chk_cnt.to_le_bytes());
        for ch in &self.context_chunk_hashes {
            out.extend_from_slice(ch);
        }
        let ctx_len_u64 =
            u64::try_from(self.context_uncompressed_len).map_err(|_| "ctx len overflow")?;
        out.extend_from_slice(&ctx_len_u64.to_le_bytes());
        out.extend_from_slice(&self.memory_group_digest);
        out.extend_from_slice(&self.world_state_digest);

        let digest = blake3::hash(&out);
        out.extend_from_slice(digest.as_bytes());
        Ok(out)
    }

    fn decode_authenticated(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() < 8 + 32 + 32 {
            return Err("truncated DagNodeManifest".to_string());
        }
        let (body, mac_slice) = bytes.split_at(bytes.len() - 32);
        let mac_arr: [u8; 32] = mac_slice.try_into().expect("32-byte digest");
        if blake3::hash(body) != blake3::Hash::from_bytes(mac_arr) {
            return Err("DagNodeManifest BLAKE3 integrity digest mismatch".to_string());
        }
        let mut r = WireCursor::new(body);
        if r.take(8)? != DAG_NODE_MAGIC {
            return Err("invalid DagNodeManifest magic: expected `WDAGNOD1`".to_string());
        }
        let node_id = r.read_32()?;
        let par_cnt = usize::try_from(r.read_u32()?).map_err(|_| "par_cnt overflow")?;
        if par_cnt > MAX_DAG_PARENTS {
            return Err(format!("DagNodeManifest parent count {par_cnt} exceeds cap"));
        }
        r.ensure(par_cnt * 32)?;
        let mut parent_ids = Vec::with_capacity(par_cnt);
        for _ in 0..par_cnt {
            parent_ids.push(r.read_32()?);
        }
        let used_pages = Pages::try_from_pages(r.read_u32()?)
            .map_err(|e| format!("invalid used_pages in DagNodeManifest: {e}"))?;
        let reservation_pages = Pages::try_from_pages(r.read_u32()?)
            .map_err(|e| format!("invalid reservation_pages in DagNodeManifest: {e}"))?;
        if used_pages > reservation_pages {
            return Err("DagNodeManifest used_pages > reservation_pages".to_string());
        }
        let arch = r.read_str(MAX_STRING_FIELD_BYTES)?;
        let engine_deterministic_id = r.read_str(MAX_STRING_FIELD_BYTES)?;

        let sig_cnt = usize::try_from(r.read_u32()?).map_err(|_| "sig_cnt overflow")?;
        if sig_cnt == 0 || sig_cnt > 16_384 {
            return Err(format!("invalid instance_signatures count {sig_cnt}"));
        }
        r.ensure(sig_cnt * 12)?;
        let mut instance_signatures = Vec::with_capacity(sig_cnt);
        for _ in 0..sig_cnt {
            instance_signatures.push(CheckpointInstanceSignature {
                num_imported_functions: r.read_u32()?,
                total_functions: r.read_u32()?,
                module_global_count: r.read_u32()?,
            });
        }

        let non_zero_chunk_count = r.read_u32()?;
        let chunks_per_wasm_page =
            u32::try_from(WASM_PAGE_SIZE / DAG_CHUNK_SIZE).expect("16 fits in u32");
        let max_chunks = used_pages.pages().saturating_mul(chunks_per_wasm_page);
        if non_zero_chunk_count > max_chunks {
            return Err(format!(
                "DagNodeManifest non_zero_chunk_count {non_zero_chunk_count} exceeds max {max_chunks}"
            ));
        }
        let max_buckets = max_chunks.div_ceil(L1_DIR_BUCKET_CHUNKS);
        let l1_cnt = usize::try_from(r.read_u32()?).map_err(|_| "l1_cnt overflow")?;
        if l1_cnt > MAX_L1_BUCKETS_PER_NODE {
            return Err(format!("DagNodeManifest L1 bucket count {l1_cnt} exceeds cap"));
        }
        r.ensure(l1_cnt * 36)?;
        let mut l1_memory_dir_chunks = Vec::with_capacity(l1_cnt);
        let mut prev_bidx: Option<u32> = None;
        for _ in 0..l1_cnt {
            let bidx = r.read_u32()?;
            if bidx >= max_buckets {
                return Err(format!(
                    "DagNodeManifest L1 bucket index {bidx} out of bounds for {max_buckets} buckets"
                ));
            }
            if prev_bidx.is_some_and(|p| bidx <= p) {
                return Err("DagNodeManifest L1 bucket indices are not strictly ascending".to_string());
            }
            prev_bidx = Some(bidx);
            let h = r.read_32()?;
            l1_memory_dir_chunks.push((bidx, h));
        }

        let encoded_group = r.read_bytes()?;
        let ctx_chk_cnt = usize::try_from(r.read_u32()?).map_err(|_| "ctx_chk_cnt overflow")?;
        if ctx_chk_cnt > MAX_DAG_CHUNKS_PER_NODE {
            return Err("DagNodeManifest context_chunk_hashes exceeds cap".to_string());
        }
        r.ensure(ctx_chk_cnt * 32)?;
        let mut context_chunk_hashes = Vec::with_capacity(ctx_chk_cnt);
        for _ in 0..ctx_chk_cnt {
            context_chunk_hashes.push(r.read_32()?);
        }
        let context_uncompressed_len = r.read_u64_usize()?;
        let memory_group_digest = r.read_32()?;
        let world_state_digest = r.read_32()?;
        if r.remaining() != 0 {
            return Err("DagNodeManifest has unexpected trailing bytes".to_string());
        }
        Ok(Self {
            node_id,
            parent_ids,
            used_pages,
            reservation_pages,
            arch,
            engine_deterministic_id,
            instance_signatures,
            l1_memory_dir_chunks,
            non_zero_chunk_count,
            encoded_group,
            context_chunk_hashes,
            context_uncompressed_len,
            memory_group_digest,
            world_state_digest,
        })
    }
}

/// Self-contained portable worker bundle (`.wbnd`, `CHK-16`) packaging a [`WorkerAbiDescriptor`],
/// [`DagNodeManifest`], and all required deduplicated LZ4 `16 KiB` chunks / context blobs with
/// zero host filesystem pointers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortableWorkerBundle {
    abi: WorkerAbiDescriptor,
    manifest: DagNodeManifest,
    /// Map of `chunk_or_blob_blake3 -> (uncompressed_len, lz4_compressed_bytes)`.
    chunks: BTreeMap<[u8; 32], (u32, Vec<u8>)>,
}

impl PortableWorkerBundle {
    /// Captures a self-contained [`PortableWorkerBundle`] directly from a live [`WorldSlot`]
    /// (`CHK-16`).
    pub fn from_slot<C>(
        slot: &WorldSlot<C>,
        engine: &Engine,
        module_wasm_blake3_hashes: Vec<[u8; 32]>,
        encode_ctx: impl FnOnce(&C) -> Result<Vec<u8>, String>,
    ) -> Result<Self, String> {
        let abi = WorkerAbiDescriptor::for_engine(engine, module_wasm_blake3_hashes);
        let (manifest, raw_new_chunks) = build_node_manifest_and_chunks(
            slot,
            engine,
            Vec::new(),
            encode_ctx,
            |_| false,
        )?;
        let mut chunks = BTreeMap::new();
        for (hash, uncomp_len, lz4_bytes) in raw_new_chunks {
            chunks.insert(hash, (uncomp_len, lz4_bytes));
        }
        Ok(Self {
            abi,
            manifest,
            chunks,
        })
    }

    /// Target [`WorkerAbiDescriptor`] required by this bundle.
    pub fn abi(&self) -> &WorkerAbiDescriptor {
        &self.abi
    }

    /// Embedded [`DagNodeManifest`] of the packaged world.
    pub fn manifest(&self) -> &DagNodeManifest {
        &self.manifest
    }

    /// Number of unique deduplicated `16 KiB` chunks and context blobs inside this bundle.
    pub fn unique_chunk_count(&self) -> usize {
        self.chunks.len()
    }

    /// Validates CPU architecture, endianness, artifact version, [`Engine::deterministic_id`],
    /// and optional `.wasm` module `BLAKE3` hashes on a destination worker (`CHK-16`).
    pub fn validate_compatibility(
        &self,
        target_engine: &Engine,
        expected_module_hashes: Option<&[[u8; 32]]>,
    ) -> Result<(), String> {
        self.abi
            .validate_on_worker(target_engine, expected_module_hashes)
    }

    /// Serializes this bundle to an authenticated `.wbnd` binary buffer (`BLAKE3`-verified).
    pub fn to_bytes(&self) -> Result<Vec<u8>, String> {
        let manifest_bytes = self.manifest.encode_authenticated()?;
        let mut out = Vec::with_capacity(256 + manifest_bytes.len() + self.chunks.len() * 2048);
        out.extend_from_slice(&PORTABLE_BUNDLE_MAGIC);
        put_str(&mut out, &self.abi.cpu_arch)?;
        put_str(&mut out, &self.abi.os_family)?;
        out.push(self.abi.endianness);
        out.extend_from_slice(&self.abi.wasm_page_size.to_le_bytes());
        out.extend_from_slice(&self.abi.artifact_version.to_le_bytes());
        put_str(&mut out, &self.abi.engine_deterministic_id)?;

        let mh_cnt = u32::try_from(self.abi.module_wasm_blake3_hashes.len())
            .map_err(|_| "module hashes overflow")?;
        out.extend_from_slice(&mh_cnt.to_le_bytes());
        for mh in &self.abi.module_wasm_blake3_hashes {
            out.extend_from_slice(mh);
        }

        put_bytes(&mut out, &manifest_bytes)?;

        let c_cnt = u32::try_from(self.chunks.len()).map_err(|_| "bundle chunk count overflow")?;
        out.extend_from_slice(&c_cnt.to_le_bytes());
        for (hash, (uncomp_len, lz4_bytes)) in &self.chunks {
            out.extend_from_slice(hash);
            out.extend_from_slice(&uncomp_len.to_le_bytes());
            put_bytes(&mut out, lz4_bytes)?;
        }

        let mac = blake3::hash(&out);
        out.extend_from_slice(mac.as_bytes());
        Ok(out)
    }

    /// Parses and cryptographically verifies a `.wbnd` [`PortableWorkerBundle`] from `bytes`.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() < 8 + 32 {
            return Err("truncated PortableWorkerBundle".to_string());
        }
        let (body, mac_slice) = bytes.split_at(bytes.len() - 32);
        let mac_arr: [u8; 32] = mac_slice.try_into().expect("32-byte digest");
        if blake3::hash(body) != blake3::Hash::from_bytes(mac_arr) {
            return Err("PortableWorkerBundle BLAKE3 integrity digest mismatch".to_string());
        }
        let mut r = WireCursor::new(body);
        if r.take(8)? != PORTABLE_BUNDLE_MAGIC {
            return Err("invalid PortableWorkerBundle magic: expected `WCHKBUN1`".to_string());
        }
        let cpu_arch = r.read_str(MAX_STRING_FIELD_BYTES)?;
        let os_family = r.read_str(MAX_STRING_FIELD_BYTES)?;
        let endianness = r.read_u8()?;
        let wasm_page_size = r.read_u32()?;
        let artifact_version = r.read_u32()?;
        let engine_deterministic_id = r.read_str(MAX_STRING_FIELD_BYTES)?;

        let mh_cnt = usize::try_from(r.read_u32()?).map_err(|_| "mh_cnt overflow")?;
        if mh_cnt > 16_384 {
            return Err("PortableWorkerBundle module hash count exceeds cap".to_string());
        }
        r.ensure(mh_cnt * 32)?;
        let mut module_wasm_blake3_hashes = Vec::with_capacity(mh_cnt);
        for _ in 0..mh_cnt {
            module_wasm_blake3_hashes.push(r.read_32()?);
        }

        let manifest_bytes = r.read_bytes()?;
        let manifest = DagNodeManifest::decode_authenticated(&manifest_bytes)?;

        let c_cnt = usize::try_from(r.read_u32()?).map_err(|_| "c_cnt overflow")?;
        if c_cnt > MAX_DAG_CHUNKS_PER_NODE + 4 {
            return Err("PortableWorkerBundle chunk count exceeds cap".to_string());
        }
        let mut chunks = BTreeMap::new();
        for _ in 0..c_cnt {
            let h = r.read_32()?;
            let uncomp_len = r.read_u32()?;
            let lz4_bytes = r.read_bytes()?;
            chunks.insert(h, (uncomp_len, lz4_bytes));
        }
        if r.remaining() != 0 {
            return Err("PortableWorkerBundle has unexpected trailing bytes".to_string());
        }

        Ok(Self {
            abi: WorkerAbiDescriptor {
                cpu_arch,
                os_family,
                endianness,
                wasm_page_size,
                artifact_version,
                engine_deterministic_id,
                module_wasm_blake3_hashes,
            },
            manifest,
            chunks,
        })
    }

    /// Serializes and encrypts this bundle under per-tenant AEAD (`SEC-14` + `CHK-16`).
    pub fn to_encrypted_bytes(
        &self,
        key: &TenantEncryptionKey,
        tenant_id: &str,
        aad: &[u8],
    ) -> Result<Vec<u8>, String> {
        let plain = self.to_bytes()?;
        EncryptedSnapshotEnvelope::encrypt(&plain, key, tenant_id, aad)
    }

    /// Authenticates, decrypts, and parses an encrypted `.wbnd` bundle (`SEC-14` + `CHK-16`).
    pub fn from_encrypted_bytes(
        ciphertext_envelope: &[u8],
        key: &TenantEncryptionKey,
        expected_tenant_id: &str,
        aad: &[u8],
    ) -> Result<Self, String> {
        let plain =
            EncryptedSnapshotEnvelope::decrypt(ciphertext_envelope, key, expected_tenant_id, aad)?;
        Self::from_bytes(&plain)
    }

    /// Restores a live [`WorldSlot`] directly on a destination worker after verifying
    /// [`WorkerAbiDescriptor`] compatibility and every chunk's `BLAKE3` digest (`CHK-16`).
    pub fn restore_slot<C>(
        &self,
        target_engine: &Engine,
        expected_module_hashes: Option<&[[u8; 32]]>,
        reservation_override: Option<Pages>,
        decode_ctx: impl FnOnce(&[u8]) -> Result<C, String>,
    ) -> Result<WorldSlot<C>, String> {
        self.validate_compatibility(target_engine, expected_module_hashes)?;
        hydrate_slot_from_manifest_and_fetcher(
            &self.manifest,
            target_engine,
            reservation_override,
            |hash| {
                let (uncomp_len, lz4_bytes) = self.chunks.get(hash).ok_or_else(|| {
                    format!(
                        "PortableWorkerBundle missing chunk `{}`",
                        hex_encode_32(hash)
                    )
                })?;
                let expected = usize::try_from(*uncomp_len).map_err(|_| "chunk len overflow")?;
                let raw = lz4_decompress_block(lz4_bytes, expected)?;
                if *blake3::hash(&raw).as_bytes() != *hash {
                    return Err(format!(
                        "PortableWorkerBundle chunk `{}` failed BLAKE3 verification",
                        hex_encode_32(hash)
                    ));
                }
                Ok(raw)
            },
            decode_ctx,
        )
    }
}

/// Disk footprint and deduplication metrics of a [`CheckpointDagStore`] (`CHK-23`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DagStoreStats {
    /// Number of live DAG node manifests (`.wnod`) stored.
    pub node_count: usize,
    /// Number of immutable chunk pack files (`.wpak`) stored.
    pub pack_count: usize,
    /// Number of unique content-addressed `16 KiB` chunks and context blobs indexed.
    pub unique_chunk_count: usize,
    /// Total bytes on disk across all `.wpak` pack files and `.wnod` node manifests.
    pub total_disk_bytes: u64,
    /// Logical uncompressed committed memory + context bytes across all stored nodes.
    pub logical_uncompressed_bytes: u64,
}

/// Summary returned by [`CheckpointDagStore::gc_retain_roots`] and
/// [`CheckpointDagStore::gc_unreferenced_chunks`] (`CHK-23`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DagGcStats {
    /// Count of DAG node manifests deleted.
    pub deleted_nodes: usize,
    /// Count of orphaned `16 KiB` chunks / blobs reclaimed from packs.
    pub reclaimed_chunks: usize,
    /// Net disk bytes reclaimed across `.wnod` and `.wpak` files.
    pub reclaimed_disk_bytes: u64,
}

#[derive(Clone, Debug)]
struct PackChunkLoc {
    pack_filename: String,
}

/// Content-addressed `BLAKE3` `16 KiB` chunk-deduplicated checkpoint DAG store (`CHK-23`) with
/// optional per-tenant `SEC-14` authenticated encryption and mark-and-sweep pack garbage collection.
pub struct CheckpointDagStore {
    root_dir: PathBuf,
    packs_dir: PathBuf,
    nodes_dir: PathBuf,
    staging_dir: PathBuf,
    encryption: Option<(TenantEncryptionKey, String)>,
    chunk_index: Mutex<BTreeMap<[u8; 32], PackChunkLoc>>,
}

impl fmt::Debug for CheckpointDagStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CheckpointDagStore")
            .field("root_dir", &self.root_dir)
            .field("encrypted", &self.encryption.is_some())
            .finish()
    }
}

impl CheckpointDagStore {
    /// Opens (or initializes) an unencrypted [`CheckpointDagStore`] at `root_dir`, automatically
    /// indexing any existing `.wpak` chunk packs.
    pub fn open(root_dir: impl Into<PathBuf>) -> Result<Self, String> {
        Self::open_internal(root_dir.into(), None)
    }

    /// Opens (or initializes) an encrypted [`CheckpointDagStore`] (`SEC-14` + `CHK-23`) where
    /// every `.wpak` chunk pack and `.wnod` node manifest on disk is protected by `key` and
    /// `tenant_id`.
    pub fn open_encrypted(
        root_dir: impl Into<PathBuf>,
        key: TenantEncryptionKey,
        tenant_id: impl Into<String>,
    ) -> Result<Self, String> {
        Self::open_internal(root_dir.into(), Some((key, tenant_id.into())))
    }

    fn open_internal(
        root_dir: PathBuf,
        encryption: Option<(TenantEncryptionKey, String)>,
    ) -> Result<Self, String> {
        let packs_dir = root_dir.join("packs");
        let nodes_dir = root_dir.join("nodes");
        let staging_dir = root_dir.join("staging");
        for d in [&packs_dir, &nodes_dir, &staging_dir] {
            fs::create_dir_all(d)
                .map_err(|e| format!("failed to create DAG store dir `{}`: {e}", d.display()))?;
        }
        let store = Self {
            root_dir,
            packs_dir,
            nodes_dir,
            staging_dir,
            encryption,
            chunk_index: Mutex::new(BTreeMap::new()),
        };
        store.rebuild_index()?;
        Ok(store)
    }

    /// Root directory of this DAG store.
    pub fn root_dir(&self) -> &Path {
        &self.root_dir
    }

    fn wrap_disk_bytes(&self, plain: &[u8], aad: &[u8]) -> Result<Vec<u8>, String> {
        if let Some((ref key, ref tid)) = self.encryption {
            EncryptedSnapshotEnvelope::encrypt(plain, key, tid, aad)
        } else {
            Ok(plain.to_vec())
        }
    }

    fn unwrap_disk_bytes(&self, raw: &[u8], aad: &[u8]) -> Result<Vec<u8>, String> {
        if let Some((ref key, ref tid)) = self.encryption {
            EncryptedSnapshotEnvelope::decrypt(raw, key, tid, aad)
        } else {
            Ok(raw.to_vec())
        }
    }

    fn rebuild_index(&self) -> Result<(), String> {
        let mut map = BTreeMap::new();
        let Ok(rd) = fs::read_dir(&self.packs_dir) else {
            return Ok(());
        };
        let mut pack_files: Vec<PathBuf> = rd
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("wpak"))
            .collect();
        pack_files.sort();
        for pf in pack_files {
            let fname = pf
                .file_name()
                .and_then(|s| s.to_str())
                .ok_or_else(|| "invalid pack filename".to_string())?
                .to_string();
            let entries = self.read_pack_entries(&fname)?;
            for (hash, _uncomp_len, _) in entries {
                map.entry(hash).or_insert(PackChunkLoc {
                    pack_filename: fname.clone(),
                });
            }
        }
        *self.chunk_index.lock().unwrap() = map;
        Ok(())
    }

    fn write_pack_entries(
        &self,
        entries: &[([u8; 32], u32, Vec<u8>)],
    ) -> Result<Option<String>, String> {
        if entries.is_empty() {
            return Ok(None);
        }
        let mut plain = Vec::with_capacity(64 + entries.len() * 1024);
        plain.extend_from_slice(&DAG_PACK_MAGIC);
        let cnt = u32::try_from(entries.len()).map_err(|_| "pack entry count overflow")?;
        plain.extend_from_slice(&cnt.to_le_bytes());
        for (hash, uncomp_len, lz4_bytes) in entries {
            plain.extend_from_slice(hash);
            plain.extend_from_slice(&uncomp_len.to_le_bytes());
            put_bytes(&mut plain, lz4_bytes)?;
        }
        let pack_hash = *blake3::hash(&plain).as_bytes();
        plain.extend_from_slice(&pack_hash);

        let pack_fname = format!("{}.wpak", hex_encode_32(&pack_hash));
        let target = self.packs_dir.join(&pack_fname);
        if !target.is_file() {
            let disk_bytes = self.wrap_disk_bytes(&plain, b"wasmer-dag-pack-v1")?;
            atomic_write_file(&self.staging_dir, &target, &disk_bytes)?;
        }
        Ok(Some(pack_fname))
    }

    fn read_pack_entries(&self, pack_fname: &str) -> Result<Vec<([u8; 32], u32, Vec<u8>)>, String> {
        let path = self.packs_dir.join(pack_fname);
        let disk_bytes =
            fs::read(&path).map_err(|e| format!("failed to read pack `{}`: {e}", path.display()))?;
        let plain = self.unwrap_disk_bytes(&disk_bytes, b"wasmer-dag-pack-v1")?;
        if plain.len() < 8 + 4 + 32 {
            return Err(format!("truncated DAG pack `{pack_fname}`"));
        }
        let (body, mac_slice) = plain.split_at(plain.len() - 32);
        let mac_arr: [u8; 32] = mac_slice.try_into().expect("32-byte digest");
        if blake3::hash(body) != blake3::Hash::from_bytes(mac_arr) {
            return Err(format!("DAG pack `{pack_fname}` BLAKE3 integrity mismatch"));
        }
        let mut r = WireCursor::new(body);
        if r.take(8)? != DAG_PACK_MAGIC {
            return Err(format!("invalid DAG pack magic in `{pack_fname}`"));
        }
        let cnt = usize::try_from(r.read_u32()?).map_err(|_| "pack count overflow")?;
        if cnt > MAX_DAG_CHUNKS_PER_NODE + 16 {
            return Err(format!("DAG pack `{pack_fname}` entry count exceeds cap"));
        }
        let mut out = Vec::with_capacity(cnt);
        for _ in 0..cnt {
            let h = r.read_32()?;
            let uncomp_len = r.read_u32()?;
            let lz4_bytes = r.read_bytes()?;
            out.push((h, uncomp_len, lz4_bytes));
        }
        if r.remaining() != 0 {
            return Err(format!("DAG pack `{pack_fname}` has trailing bytes"));
        }
        Ok(out)
    }

    fn write_manifest(&self, manifest: &DagNodeManifest) -> Result<(), String> {
        let node_fname = format!("{}.wnod", hex_encode_32(&manifest.node_id));
        let target = self.nodes_dir.join(node_fname);
        if target.is_file() {
            return Ok(());
        }
        let plain = manifest.encode_authenticated()?;
        let disk_bytes = self.wrap_disk_bytes(&plain, b"wasmer-dag-node-v1")?;
        atomic_write_file(&self.staging_dir, &target, &disk_bytes)
    }

    /// Reads and authenticates the [`DagNodeManifest`] for `node_id`.
    pub fn get_manifest(&self, node_id: &[u8; 32]) -> Result<DagNodeManifest, String> {
        let path = self
            .nodes_dir
            .join(format!("{}.wnod", hex_encode_32(node_id)));
        let disk_bytes = fs::read(&path).map_err(|e| {
            format!(
                "DAG node `{}` not found (`{}`): {e}",
                hex_encode_32(node_id),
                path.display()
            )
        })?;
        let plain = self.unwrap_disk_bytes(&disk_bytes, b"wasmer-dag-node-v1")?;
        let manifest = DagNodeManifest::decode_authenticated(&plain)?;
        if manifest.node_id != *node_id {
            return Err("DagNodeManifest node_id mismatch against filename".to_string());
        }
        Ok(manifest)
    }

    /// Commits `slot` into the content-addressed DAG store linked to `parent_ids`, writing **only**
    /// newly unseen `16 KiB` `BLAKE3` chunks and context blobs to disk (`CHK-23`), and returning
    /// the committed `32`-byte `node_id`.
    pub fn put_slot<C>(
        &self,
        slot: &WorldSlot<C>,
        engine: &Engine,
        parent_ids: Vec<[u8; 32]>,
        encode_ctx: impl FnOnce(&C) -> Result<Vec<u8>, String>,
    ) -> Result<[u8; 32], String> {
        let mut idx_guard = self.chunk_index.lock().unwrap();
        let (manifest, new_chunks) = build_node_manifest_and_chunks(
            slot,
            engine,
            parent_ids,
            encode_ctx,
            |h| idx_guard.contains_key(h),
        )?;
        if let Some(pack_fname) = self.write_pack_entries(&new_chunks)? {
            for &(hash, _uncomp_len, _) in &new_chunks {
                idx_guard.insert(
                    hash,
                    PackChunkLoc {
                        pack_filename: pack_fname.clone(),
                    },
                );
            }
        }
        drop(idx_guard);
        self.write_manifest(&manifest)?;
        Ok(manifest.node_id)
    }

    /// Restores the [`WorldSlot`] identified by `node_id` from the deduplicated chunk store,
    /// verifying every `16 KiB` chunk's `BLAKE3` digest and the world's canonical Merkle digest
    /// (`CHK-23`).
    pub fn restore_slot<C>(
        &self,
        node_id: &[u8; 32],
        engine: &Engine,
        reservation_override: Option<Pages>,
        decode_ctx: impl FnOnce(&[u8]) -> Result<C, String>,
    ) -> Result<WorldSlot<C>, String> {
        let manifest = self.get_manifest(node_id)?;

        let mut loaded_packs: BTreeSet<String> = BTreeSet::new();
        let mut loaded_compressed: BTreeMap<[u8; 32], (u32, Vec<u8>)> = BTreeMap::new();

        // Pass 1: Load packs containing the L1 page-directory chunks and VFS context chunks.
        let l1_and_ctx_packs: Vec<String> = {
            let idx_guard = self.chunk_index.lock().unwrap();
            let mut packs = BTreeSet::new();
            for &(_, ref h) in &manifest.l1_memory_dir_chunks {
                let loc = idx_guard.get(h).ok_or_else(|| {
                    format!(
                        "DAG store missing L1 directory chunk `{}` required by node `{}`",
                        hex_encode_32(h),
                        hex_encode_32(node_id)
                    )
                })?;
                packs.insert(loc.pack_filename.clone());
            }
            for ch in &manifest.context_chunk_hashes {
                let loc = idx_guard.get(ch).ok_or_else(|| {
                    format!(
                        "DAG store missing context chunk `{}` required by node `{}`",
                        hex_encode_32(ch),
                        hex_encode_32(node_id)
                    )
                })?;
                packs.insert(loc.pack_filename.clone());
            }
            packs.into_iter().collect()
        };
        for pfname in l1_and_ctx_packs {
            if loaded_packs.insert(pfname.clone()) {
                for (h, ulen, lz4_bytes) in self.read_pack_entries(&pfname)? {
                    loaded_compressed.entry(h).or_insert((ulen, lz4_bytes));
                }
            }
        }

        // Decode L1 buckets to discover any remaining data-chunk `.wpak` files not yet loaded!
        let mut data_hashes_needed = Vec::new();
        for &(_, ref l1_hash) in &manifest.l1_memory_dir_chunks {
            let (ulen, lz4_bytes) = loaded_compressed
                .get(l1_hash)
                .ok_or_else(|| format!("L1 chunk `{}` absent from pack", hex_encode_32(l1_hash)))?;
            let raw_l1 = lz4_decompress_block(
                lz4_bytes,
                usize::try_from(*ulen).map_err(|_| "L1 len overflow")?,
            )?;
            if *blake3::hash(&raw_l1).as_bytes() != *l1_hash {
                return Err("DAG L1 directory chunk failed BLAKE3 verification".to_string());
            }
            for (_off, dh) in decode_l1_dir_bucket(&raw_l1)? {
                if !loaded_compressed.contains_key(&dh) {
                    data_hashes_needed.push(dh);
                }
            }
        }

        if !data_hashes_needed.is_empty() {
            let extra_packs: Vec<String> = {
                let idx_guard = self.chunk_index.lock().unwrap();
                let mut packs = BTreeSet::new();
                for h in &data_hashes_needed {
                    let loc = idx_guard.get(h).ok_or_else(|| {
                        format!(
                            "DAG store missing data chunk `{}` required by node `{}`",
                            hex_encode_32(h),
                            hex_encode_32(node_id)
                        )
                    })?;
                    if !loaded_packs.contains(&loc.pack_filename) {
                        packs.insert(loc.pack_filename.clone());
                    }
                }
                packs.into_iter().collect()
            };
            for pfname in extra_packs {
                if loaded_packs.insert(pfname.clone()) {
                    for (h, ulen, lz4_bytes) in self.read_pack_entries(&pfname)? {
                        loaded_compressed.entry(h).or_insert((ulen, lz4_bytes));
                    }
                }
            }
        }

        hydrate_slot_from_manifest_and_fetcher(
            &manifest,
            engine,
            reservation_override,
            |hash| {
                let (ulen, lz4_bytes) = loaded_compressed.get(hash).ok_or_else(|| {
                    format!("chunk `{}` absent from loaded packs", hex_encode_32(hash))
                })?;
                let expected = usize::try_from(*ulen).map_err(|_| "chunk len overflow")?;
                let raw = lz4_decompress_block(lz4_bytes, expected)?;
                if *blake3::hash(&raw).as_bytes() != *hash {
                    return Err(format!(
                        "DAG chunk `{}` failed BLAKE3 integrity verification",
                        hex_encode_32(hash)
                    ));
                }
                Ok(raw)
            },
            decode_ctx,
        )
    }

    /// Exports `node_id` and all of its referenced chunks into a self-contained
    /// [`PortableWorkerBundle`] (`.wbnd`) for cross-machine worker restoration (`CHK-16`).
    pub fn export_portable_bundle(
        &self,
        node_id: &[u8; 32],
        abi: WorkerAbiDescriptor,
    ) -> Result<PortableWorkerBundle, String> {
        let manifest = self.get_manifest(node_id)?;
        if manifest.engine_deterministic_id != abi.engine_deterministic_id {
            return Err(format!(
                "WorkerAbiDescriptor engine `{}` does not match manifest engine `{}`",
                abi.engine_deterministic_id, manifest.engine_deterministic_id
            ));
        }

        let mut required_hashes: BTreeSet<[u8; 32]> = manifest
            .l1_memory_dir_chunks
            .iter()
            .map(|&(_, h)| h)
            .collect();
        for ch in &manifest.context_chunk_hashes {
            required_hashes.insert(*ch);
        }

        let mut loaded_packs: BTreeSet<String> = BTreeSet::new();
        let mut all_loaded: BTreeMap<[u8; 32], (u32, Vec<u8>)> = BTreeMap::new();
        let pass1_packs: Vec<String> = {
            let idx_guard = self.chunk_index.lock().unwrap();
            let mut packs = BTreeSet::new();
            for h in &required_hashes {
                let loc = idx_guard.get(h).ok_or_else(|| {
                    format!("DAG store missing chunk `{}` for bundle export", hex_encode_32(h))
                })?;
                packs.insert(loc.pack_filename.clone());
            }
            packs.into_iter().collect()
        };
        for pfname in pass1_packs {
            if loaded_packs.insert(pfname.clone()) {
                for (h, ulen, lz4_bytes) in self.read_pack_entries(&pfname)? {
                    all_loaded.entry(h).or_insert((ulen, lz4_bytes));
                }
            }
        }

        for &(_, ref l1_hash) in &manifest.l1_memory_dir_chunks {
            let (ulen, lz4_bytes) = all_loaded
                .get(l1_hash)
                .ok_or_else(|| "missing L1 chunk in pass1 packs".to_string())?;
            let raw_l1 = lz4_decompress_block(
                lz4_bytes,
                usize::try_from(*ulen).map_err(|_| "L1 len overflow")?,
            )?;
            if *blake3::hash(&raw_l1).as_bytes() != *l1_hash {
                return Err("DAG L1 directory chunk failed BLAKE3 verification".to_string());
            }
            for (_off, dh) in decode_l1_dir_bucket(&raw_l1)? {
                required_hashes.insert(dh);
            }
        }

        let pass2_packs: Vec<String> = {
            let idx_guard = self.chunk_index.lock().unwrap();
            let mut packs = BTreeSet::new();
            for h in &required_hashes {
                if !all_loaded.contains_key(h) {
                    let loc = idx_guard.get(h).ok_or_else(|| {
                        format!("DAG store missing chunk `{}` for bundle export", hex_encode_32(h))
                    })?;
                    if !loaded_packs.contains(&loc.pack_filename) {
                        packs.insert(loc.pack_filename.clone());
                    }
                }
            }
            packs.into_iter().collect()
        };
        for pfname in pass2_packs {
            if loaded_packs.insert(pfname.clone()) {
                for (h, ulen, lz4_bytes) in self.read_pack_entries(&pfname)? {
                    all_loaded.entry(h).or_insert((ulen, lz4_bytes));
                }
            }
        }

        let mut chunks = BTreeMap::new();
        for h in &required_hashes {
            let entry = all_loaded
                .remove(h)
                .ok_or_else(|| "incomplete chunk set during PortableWorkerBundle export".to_string())?;
            chunks.insert(*h, entry);
        }
        Ok(PortableWorkerBundle {
            abi,
            manifest,
            chunks,
        })
    }

    /// Imports a verified [`PortableWorkerBundle`] into this destination worker's
    /// [`CheckpointDagStore`], deduplicating any chunks already present locally (`CHK-16` + `CHK-23`).
    pub fn import_portable_bundle(
        &self,
        bundle: &PortableWorkerBundle,
        target_engine: &Engine,
        expected_module_hashes: Option<&[[u8; 32]]>,
    ) -> Result<[u8; 32], String> {
        bundle.validate_compatibility(target_engine, expected_module_hashes)?;
        // Cryptographically verify every compressed chunk inside `bundle` before ingesting!
        let mut idx_guard = self.chunk_index.lock().unwrap();
        let mut new_entries = Vec::new();
        for (&hash, (ulen, lz4_bytes)) in &bundle.chunks {
            let expected = usize::try_from(*ulen).map_err(|_| "chunk len overflow")?;
            let raw = lz4_decompress_block(lz4_bytes, expected)?;
            if *blake3::hash(&raw).as_bytes() != hash {
                return Err(format!(
                    "PortableWorkerBundle chunk `{}` failed BLAKE3 check on import",
                    hex_encode_32(&hash)
                ));
            }
            if !idx_guard.contains_key(&hash) {
                new_entries.push((hash, *ulen, lz4_bytes.clone()));
            }
        }
        if let Some(pack_fname) = self.write_pack_entries(&new_entries)? {
            for &(hash, _ulen, _) in &new_entries {
                idx_guard.insert(
                    hash,
                    PackChunkLoc {
                        pack_filename: pack_fname.clone(),
                    },
                );
            }
        }
        drop(idx_guard);
        self.write_manifest(&bundle.manifest)?;
        Ok(bundle.manifest.node_id)
    }

    /// Lists all `node_id`s currently present in this DAG store.
    pub fn list_nodes(&self) -> Result<Vec<[u8; 32]>, String> {
        let mut out = Vec::new();
        let Ok(rd) = fs::read_dir(&self.nodes_dir) else {
            return Ok(out);
        };
        for entry in rd.flatten() {
            let p = entry.path();
            if p.extension().and_then(|s| s.to_str()) != Some("wnod") {
                continue;
            }
            let raw = fs::read(&p)
                .map_err(|e| format!("failed to read node file `{}`: {e}", p.display()))?;
            let plain = self.unwrap_disk_bytes(&raw, b"wasmer-dag-node-v1")?;
            let m = DagNodeManifest::decode_authenticated(&plain)?;
            out.push(m.node_id);
        }
        out.sort();
        Ok(out)
    }

    /// Deletes a single DAG node manifest (`nodes/<node_id>.wnod`) without sweeping shared chunks.
    pub fn delete_node(&self, node_id: &[u8; 32]) -> Result<bool, String> {
        let path = self
            .nodes_dir
            .join(format!("{}.wnod", hex_encode_32(node_id)));
        match fs::remove_file(&path) {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(format!("failed to remove node `{}`: {e}", path.display())),
        }
    }

    /// Retains `keep_roots` (and, when `retain_ancestors` is `true`, all transitive `parent_ids`
    /// reachable from `keep_roots`), deletes all unreachable DAG node manifests, and compacts or
    /// removes `.wpak` pack files containing unreferenced chunks (`CHK-23`).
    pub fn gc_retain_roots(
        &self,
        keep_roots: &[[u8; 32]],
        retain_ancestors: bool,
    ) -> Result<DagGcStats, String> {
        let before_bytes = self.total_disk_bytes()?;
        let all_ids = self.list_nodes()?;
        let mut manifests = BTreeMap::new();
        for id in &all_ids {
            manifests.insert(*id, self.get_manifest(id)?);
        }

        let mut keep_set: BTreeSet<[u8; 32]> = keep_roots
            .iter()
            .copied()
            .filter(|id| manifests.contains_key(id))
            .collect();
        if retain_ancestors {
            let mut stack: Vec<[u8; 32]> = keep_set.iter().copied().collect();
            while let Some(cur) = stack.pop() {
                if let Some(m) = manifests.get(&cur) {
                    for &pid in &m.parent_ids {
                        if manifests.contains_key(&pid) && keep_set.insert(pid) {
                            stack.push(pid);
                        }
                    }
                }
            }
        }

        let mut deleted_nodes = 0usize;
        for id in &all_ids {
            if !keep_set.contains(id) && self.delete_node(id)? {
                deleted_nodes += 1;
                manifests.remove(id);
            }
        }

        let reclaimed_chunks = self.compact_packs_for_live_manifests(manifests.values())?;
        let after_bytes = self.total_disk_bytes()?;
        Ok(DagGcStats {
            deleted_nodes,
            reclaimed_chunks,
            reclaimed_disk_bytes: before_bytes.saturating_sub(after_bytes),
        })
    }

    /// Sweeps any unreferenced `16 KiB` chunks / blobs not cited by any live `.wnod` manifest.
    pub fn gc_unreferenced_chunks(&self) -> Result<DagGcStats, String> {
        let before_bytes = self.total_disk_bytes()?;
        let all_ids = self.list_nodes()?;
        let mut manifests = Vec::with_capacity(all_ids.len());
        for id in &all_ids {
            manifests.push(self.get_manifest(id)?);
        }
        let reclaimed_chunks = self.compact_packs_for_live_manifests(manifests.iter())?;
        let after_bytes = self.total_disk_bytes()?;
        Ok(DagGcStats {
            deleted_nodes: 0,
            reclaimed_chunks,
            reclaimed_disk_bytes: before_bytes.saturating_sub(after_bytes),
        })
    }

    fn compact_packs_for_live_manifests<'a>(
        &self,
        live_manifests: impl Iterator<Item = &'a DagNodeManifest>,
    ) -> Result<usize, String> {
        let mut live_l1_hashes: BTreeSet<[u8; 32]> = BTreeSet::new();
        let mut live_hashes: BTreeSet<[u8; 32]> = BTreeSet::new();
        for m in live_manifests {
            for &(_, h) in &m.l1_memory_dir_chunks {
                live_l1_hashes.insert(h);
                live_hashes.insert(h);
            }
            for &ch in &m.context_chunk_hashes {
                live_hashes.insert(ch);
            }
        }

        let mut idx_guard = self.chunk_index.lock().unwrap();
        let before_unique = idx_guard.len();

        let Ok(rd) = fs::read_dir(&self.packs_dir) else {
            return Ok(0);
        };
        let pack_files: Vec<PathBuf> = rd
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("wpak"))
            .collect();

        let mut parsed_packs: Vec<(PathBuf, String, Vec<([u8; 32], u32, Vec<u8>)>)> =
            Vec::with_capacity(pack_files.len());
        for pf in pack_files {
            let fname = pf
                .file_name()
                .and_then(|s| s.to_str())
                .ok_or_else(|| "invalid pack filename".to_string())?
                .to_string();
            let entries = self.read_pack_entries(&fname)?;
            for (h, ulen, lz4_bytes) in &entries {
                if live_l1_hashes.contains(h) {
                    let raw_l1 = lz4_decompress_block(
                        lz4_bytes,
                        usize::try_from(*ulen).map_err(|_| "L1 len overflow")?,
                    )?;
                    for (_off, dh) in decode_l1_dir_bucket(&raw_l1)? {
                        live_hashes.insert(dh);
                    }
                }
            }
            parsed_packs.push((pf, fname, entries));
        }

        let mut emitted_hashes: BTreeSet<[u8; 32]> = BTreeSet::new();
        let mut new_index: BTreeMap<[u8; 32], PackChunkLoc> = BTreeMap::new();

        for (pf, fname, entries) in parsed_packs {
            let all_live_and_unique = !entries.is_empty()
                && entries
                    .iter()
                    .all(|(h, _, _)| live_hashes.contains(h) && !emitted_hashes.contains(h));

            if all_live_and_unique {
                for (h, _ulen, _) in entries {
                    emitted_hashes.insert(h);
                    new_index.insert(
                        h,
                        PackChunkLoc {
                            pack_filename: fname.clone(),
                        },
                    );
                }
            } else {
                let survivors: Vec<([u8; 32], u32, Vec<u8>)> = entries
                    .into_iter()
                    .filter(|(h, _, _)| live_hashes.contains(h) && emitted_hashes.insert(*h))
                    .collect();
                if let Some(new_pack_fname) = self.write_pack_entries(&survivors)? {
                    for &(h, _ulen, _) in &survivors {
                        new_index.insert(
                            h,
                            PackChunkLoc {
                                pack_filename: new_pack_fname.clone(),
                            },
                        );
                    }
                    if new_pack_fname != fname {
                        let _ = fs::remove_file(&pf);
                    }
                } else {
                    let _ = fs::remove_file(&pf);
                }
            }
        }

        let after_unique = new_index.len();
        *idx_guard = new_index;
        Ok(before_unique.saturating_sub(after_unique))
    }

    fn total_disk_bytes(&self) -> Result<u64, String> {
        let mut total = 0u64;
        for dir in [&self.packs_dir, &self.nodes_dir] {
            if let Ok(rd) = fs::read_dir(dir) {
                for e in rd.flatten() {
                    if let Ok(m) = e.metadata()
                        && m.is_file()
                    {
                        total = total.saturating_add(m.len());
                    }
                }
            }
        }
        Ok(total)
    }

    /// Computes live node count, pack count, unique `16 KiB` chunk count, on-disk byte usage, and
    /// logical uncompressed bytes across all stored nodes (`CHK-23`).
    pub fn stats(&self) -> Result<DagStoreStats, String> {
        let node_ids = self.list_nodes()?;
        let mut logical_uncompressed_bytes = 0u64;
        for id in &node_ids {
            let m = self.get_manifest(id)?;
            let mem_bytes = u64::try_from(m.used_pages.bytes().0).unwrap_or(0);
            let ctx_bytes = u64::try_from(m.context_uncompressed_len).unwrap_or(0);
            logical_uncompressed_bytes = logical_uncompressed_bytes
                .saturating_add(mem_bytes)
                .saturating_add(ctx_bytes);
        }
        let pack_count = fs::read_dir(&self.packs_dir)
            .map(|rd| {
                rd.flatten()
                    .filter(|e| e.path().extension().and_then(|s| s.to_str()) == Some("wpak"))
                    .count()
            })
            .unwrap_or(0);
        let unique_chunk_count = self.chunk_index.lock().unwrap().len();
        let total_disk_bytes = self.total_disk_bytes()?;
        Ok(DagStoreStats {
            node_count: node_ids.len(),
            pack_count,
            unique_chunk_count,
            total_disk_bytes,
            logical_uncompressed_bytes,
        })
    }
}

// ============================================================================
// Internal Shared DAG Manifest Builder, Slot Hydrator & Wire Helpers
// ============================================================================

fn extract_signatures(group: &InstanceGroupSnapshot) -> Vec<CheckpointInstanceSignature> {
    group
        .instance_function_counts()
        .iter()
        .zip(group.instance_globals().iter())
        .map(|(&(imp, tot), g)| CheckpointInstanceSignature {
            num_imported_functions: imp,
            total_functions: tot,
            module_global_count: g.module_global_count(),
        })
        .collect()
}

fn encode_l1_dir_bucket(entries: &[(u8, [u8; 32])]) -> Vec<u8> {
    debug_assert!(!entries.is_empty() && entries.len() <= L1_DIR_BUCKET_CHUNKS as usize);
    let mut out = Vec::with_capacity(4 + 1 + entries.len() * 33);
    out.extend_from_slice(b"WL1B");
    out.push(u8::try_from(entries.len()).expect("<= 128 fits in u8"));
    for &(off, ref h) in entries {
        out.push(off);
        out.extend_from_slice(h);
    }
    out
}

fn decode_l1_dir_bucket(raw: &[u8]) -> Result<Vec<(u8, [u8; 32])>, String> {
    if raw.len() < 5 || &raw[..4] != b"WL1B" {
        return Err("invalid L1 page-directory bucket header".to_string());
    }
    let cnt = usize::from(raw[4]);
    if cnt == 0 || cnt > L1_DIR_BUCKET_CHUNKS as usize || raw.len() != 5 + cnt * 33 {
        return Err(format!(
            "corrupted L1 page-directory bucket: count={cnt}, len={}",
            raw.len()
        ));
    }
    let mut out = Vec::with_capacity(cnt);
    let mut prev: Option<u8> = None;
    for i in 0..cnt {
        let base = 5 + i * 33;
        let off = raw[base];
        if u32::from(off) >= L1_DIR_BUCKET_CHUNKS {
            return Err(format!("L1 bucket local offset {off} >= {L1_DIR_BUCKET_CHUNKS}"));
        }
        if prev.is_some_and(|p| off <= p) {
            return Err("L1 bucket local offsets not strictly ascending".to_string());
        }
        prev = Some(off);
        let h: [u8; 32] = raw[base + 1..base + 33].try_into().expect("32-byte slice");
        out.push((off, h));
    }
    Ok(out)
}

fn build_node_manifest_and_chunks<C>(
    slot: &WorldSlot<C>,
    engine: &Engine,
    parent_ids: Vec<[u8; 32]>,
    encode_ctx: impl FnOnce(&C) -> Result<Vec<u8>, String>,
    mut already_stored: impl FnMut(&[u8; 32]) -> bool,
) -> Result<(DagNodeManifest, Vec<([u8; 32], u32, Vec<u8>)>), String> {
    if parent_ids.len() > MAX_DAG_PARENTS {
        return Err(format!(
            "parent_ids count ({}) exceeds MAX_DAG_PARENTS ({MAX_DAG_PARENTS})",
            parent_ids.len()
        ));
    }
    let encoded_ctx = encode_ctx(slot.context())?;
    let memory_group_digest = compute_slot_memory_group_digest(slot);
    let world_state_digest = compute_world_state_digest(&memory_group_digest, &encoded_ctx);

    let mem_bytes = slot.memory().as_slice();
    debug_assert_eq!(mem_bytes.len() % DAG_CHUNK_SIZE, 0);

    let mut new_chunks: Vec<([u8; 32], u32, Vec<u8>)> = Vec::new();
    let mut staged_in_batch: BTreeSet<[u8; 32]> = BTreeSet::new();

    let mut non_zero_chunk_count = 0u32;
    let mut l1_buckets_map: BTreeMap<u32, Vec<(u8, [u8; 32])>> = BTreeMap::new();

    for (idx, chunk) in mem_bytes.chunks_exact(DAG_CHUNK_SIZE).enumerate() {
        if is_all_zero_chunk(chunk) {
            continue;
        }
        let cidx = u32::try_from(idx).map_err(|_| "chunk index exceeds u32")?;
        non_zero_chunk_count = non_zero_chunk_count
            .checked_add(1)
            .ok_or_else(|| "non_zero_chunk_count overflow".to_string())?;
        let h = *blake3::hash(chunk).as_bytes();
        let bidx = cidx / L1_DIR_BUCKET_CHUNKS;
        let loff = u8::try_from(cidx % L1_DIR_BUCKET_CHUNKS).expect("< 128 fits in u8");
        l1_buckets_map.entry(bidx).or_default().push((loff, h));
        if !already_stored(&h) && staged_in_batch.insert(h) {
            let lz4 = lz4_compress_block(chunk);
            let ulen = u32::try_from(DAG_CHUNK_SIZE).expect("DAG_CHUNK_SIZE fits in u32");
            new_chunks.push((h, ulen, lz4));
        }
    }

    let mut l1_memory_dir_chunks = Vec::with_capacity(l1_buckets_map.len());
    for (bidx, entries) in l1_buckets_map {
        let raw_l1 = encode_l1_dir_bucket(&entries);
        let l1_hash = *blake3::hash(&raw_l1).as_bytes();
        l1_memory_dir_chunks.push((bidx, l1_hash));
        if !already_stored(&l1_hash) && staged_in_batch.insert(l1_hash) {
            let ulen = u32::try_from(raw_l1.len()).expect("L1 bucket fits in u32");
            let lz4 = lz4_compress_block(&raw_l1);
            new_chunks.push((l1_hash, ulen, lz4));
        }
    }

    let mut context_chunk_hashes =
        Vec::with_capacity(encoded_ctx.len().div_ceil(DAG_CHUNK_SIZE));
    for ctx_piece in encoded_ctx.chunks(DAG_CHUNK_SIZE) {
        let ch = *blake3::hash(ctx_piece).as_bytes();
        context_chunk_hashes.push(ch);
        if !already_stored(&ch) && staged_in_batch.insert(ch) {
            let ulen = u32::try_from(ctx_piece.len()).expect("<= DAG_CHUNK_SIZE fits in u32");
            let lz4 = lz4_compress_block(ctx_piece);
            new_chunks.push((ch, ulen, lz4));
        }
    }

    let mut id_hasher = blake3::Hasher::new();
    id_hasher.update(b"wasmer-dag-node-id-v1\0");
    id_hasher.update(&world_state_digest);
    let par_cnt = u32::try_from(parent_ids.len()).expect("verified <= MAX_DAG_PARENTS");
    id_hasher.update(&par_cnt.to_le_bytes());
    for pid in &parent_ids {
        id_hasher.update(pid);
    }
    let node_id = *id_hasher.finalize().as_bytes();

    let manifest = DagNodeManifest {
        node_id,
        parent_ids,
        used_pages: slot.used_pages(),
        reservation_pages: slot.reservation_pages(),
        arch: std::env::consts::ARCH.to_string(),
        engine_deterministic_id: engine.deterministic_id(),
        instance_signatures: extract_signatures(slot.group()),
        l1_memory_dir_chunks,
        non_zero_chunk_count,
        encoded_group: encode_instance_group(slot.group()),
        context_chunk_hashes,
        context_uncompressed_len: encoded_ctx.len(),
        memory_group_digest,
        world_state_digest,
    };
    Ok((manifest, new_chunks))
}

fn hydrate_slot_from_manifest_and_fetcher<C>(
    manifest: &DagNodeManifest,
    engine: &Engine,
    reservation_override: Option<Pages>,
    mut fetch_chunk: impl FnMut(&[u8; 32]) -> Result<Vec<u8>, String>,
    decode_ctx: impl FnOnce(&[u8]) -> Result<C, String>,
) -> Result<WorldSlot<C>, String> {
    if manifest.arch != std::env::consts::ARCH {
        return Err(format!(
            "DAG node architecture mismatch: node requires `{}`, host is `{}`",
            manifest.arch,
            std::env::consts::ARCH
        ));
    }
    let target_det = engine.deterministic_id();
    if manifest.engine_deterministic_id != target_det {
        return Err(format!(
            "DAG node Engine::deterministic_id mismatch: node requires `{}`, engine is `{target_det}`",
            manifest.engine_deterministic_id
        ));
    }

    let group = decode_instance_group(&manifest.encoded_group)?;
    let actual_sigs = extract_signatures(&group);
    if actual_sigs != manifest.instance_signatures {
        return Err("DagNodeManifest instance_signatures mismatch against decoded group".to_string());
    }

    let reservation = reservation_override
        .unwrap_or(manifest.reservation_pages)
        .max(manifest.used_pages);
    let mut mem_buf = CowMemoryBuffer::allocate(reservation, manifest.used_pages)
        .map_err(|e| format!("failed to allocate CowMemoryBuffer for DAG restore: {e}"))?;

    let mut hydrated_chunks = 0u32;
    for &(bidx, ref l1_hash) in &manifest.l1_memory_dir_chunks {
        let raw_l1 = fetch_chunk(l1_hash)?;
        let entries = decode_l1_dir_bucket(&raw_l1)?;
        for (loff, hash) in entries {
            let cidx = bidx
                .checked_mul(L1_DIR_BUCKET_CHUNKS)
                .and_then(|v| v.checked_add(u32::from(loff)))
                .ok_or_else(|| "chunk index overflow in L1 bucket".to_string())?;
            let raw = fetch_chunk(&hash)?;
            if raw.len() != DAG_CHUNK_SIZE {
                return Err(format!(
                    "DAG memory chunk {cidx} decoded {} bytes, expected {DAG_CHUNK_SIZE}",
                    raw.len()
                ));
            }
            let dst_off = usize::try_from(cidx)
                .map_err(|_| "chunk index overflow")?
                .checked_mul(DAG_CHUNK_SIZE)
                .ok_or_else(|| "chunk byte offset overflow")?;
            mem_buf
                .write_bytes(dst_off, &raw)
                .map_err(|e| format!("write_bytes failed on DAG chunk {cidx}: {e}"))?;
            hydrated_chunks += 1;
        }
    }
    if hydrated_chunks != manifest.non_zero_chunk_count {
        return Err(format!(
            "DagNodeManifest non_zero_chunk_count mismatch: hydrated {hydrated_chunks}, expected {}",
            manifest.non_zero_chunk_count
        ));
    }

    let mut raw_ctx = Vec::with_capacity(manifest.context_uncompressed_len);
    for ch in &manifest.context_chunk_hashes {
        let piece = fetch_chunk(ch)?;
        raw_ctx.extend_from_slice(&piece);
    }
    if raw_ctx.len() != manifest.context_uncompressed_len {
        return Err(format!(
            "DAG context blob length mismatch: got {}, expected {}",
            raw_ctx.len(),
            manifest.context_uncompressed_len
        ));
    }
    let ctx = decode_ctx(&raw_ctx)?;

    let slot = WorldSlot::from_parts(Arc::new(mem_buf), Arc::new(group), None, ctx);
    let actual_mem_group = compute_slot_memory_group_digest(&slot);
    if actual_mem_group != manifest.memory_group_digest {
        return Err("DAG restored WorldSlot memory_group_digest mismatch".to_string());
    }
    let actual_world = compute_world_state_digest(&actual_mem_group, &raw_ctx);
    if actual_world != manifest.world_state_digest {
        return Err("DAG restored WorldSlot world_state_digest mismatch".to_string());
    }
    Ok(slot)
}

fn put_bytes(out: &mut Vec<u8>, b: &[u8]) -> Result<(), String> {
    let len = u32::try_from(b.len()).map_err(|_| "byte field exceeds u32::MAX")?;
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(b);
    Ok(())
}

fn put_str(out: &mut Vec<u8>, s: &str) -> Result<(), String> {
    put_bytes(out, s.as_bytes())
}

struct WireCursor<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> WireCursor<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    fn remaining(&self) -> usize {
        self.buf.len() - self.pos
    }

    fn ensure(&self, need: usize) -> Result<(), String> {
        if need > self.remaining() {
            return Err(format!(
                "unexpected EOF in DAG/bundle wire stream: needed {need} bytes at offset {}, {} remaining",
                self.pos,
                self.remaining()
            ));
        }
        Ok(())
    }

    fn take(&mut self, len: usize) -> Result<&'a [u8], String> {
        self.ensure(len)?;
        let s = &self.buf[self.pos..self.pos + len];
        self.pos += len;
        Ok(s)
    }

    fn read_u8(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }

    fn read_u32(&mut self) -> Result<u32, String> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn read_u64_usize(&mut self) -> Result<usize, String> {
        let b = self.take(8)?;
        let v = u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]);
        usize::try_from(v).map_err(|_| "u64 length exceeds platform usize".to_string())
    }

    fn read_32(&mut self) -> Result<[u8; 32], String> {
        let b = self.take(32)?;
        Ok(b.try_into().expect("32-byte slice"))
    }

    fn read_bytes(&mut self) -> Result<Vec<u8>, String> {
        let len = usize::try_from(self.read_u32()?).map_err(|_| "byte len overflow")?;
        Ok(self.take(len)?.to_vec())
    }

    fn read_str(&mut self, max_len: usize) -> Result<String, String> {
        let len = usize::try_from(self.read_u32()?).map_err(|_| "str len overflow")?;
        if len > max_len {
            return Err(format!("string field length ({len}) exceeds cap ({max_len})"));
        }
        std::str::from_utf8(self.take(len)?)
            .map(|s| s.to_string())
            .map_err(|e| format!("invalid UTF-8 in wire stream: {e}"))
    }
}

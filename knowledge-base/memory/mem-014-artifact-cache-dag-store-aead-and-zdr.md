# Memory Card `mem-014` — Lock-Free `.wasmu` Cache, 2-Level Merkle `4 KiB` Checkpoint DAG Store, Cross-Worker Bundles, Restore Scrubbing, Per-Tenant AEAD & ZDR (`ENG-20`, `CHK-23`, `CHK-16`, `CHK-26`, `SEC-14`, `SEC-23`)

## Core Facts & Invariants

1. **Lock-Free Multi-Process `.wasmu` Cache (`ENG-20` — `ContentAddressedArtifactCache`):**
   - Never open a target `.wasmu` path directly with `File::create(path)` (`O_TRUNC`), which truncates live memory-mapped `.wasmu` files (`Module::deserialize_from_file`) in sibling processes (`SIGBUS`).
   - `ContentAddressedArtifactCache` keys artifacts by `BLAKE3("wasmer-artifact-cache-v1" || ARTIFACT_VERSION || arch || os || Engine::deterministic_id() || blake3(wasm))`, writes into `staging/tmp.<pid>.<seq>.wasmu`, atomically renames into `artifacts/<2hex>/<blake3>.wasmu`, self-heals corrupted cache entries, and enforces `mtime`-driven LRU byte-budget eviction (`99.6x` faster 11-module warm load: `2,682.6 ms -> 26.93 ms` p50, `8/8` concurrent OS child processes race-free).

2. **2-Level Merkle `4 KiB` `BLAKE3` Checkpoint DAG Store (`CHK-23` — `CheckpointDagStore`):**
   - Sub-page `pymalloc` 256-byte arena mutations in CPython suffer `3x` write amplification under `16 KiB` chunks, while flat per-node chunk lists bloat `.wnod` manifests (`~208 KiB/node`) and 1-file-per-chunk stores waste `4 KiB` APFS block slack.
   - `CheckpointDagStore` uses **`4 KiB` (`DAG_CHUNK_SIZE = 4_096`) `BLAKE3` LZ4 chunks** for both linear memory and VFS context payloads, indexed by a **2-level Merkle L1 page directory** (`128 * 4 KiB = 512 KiB` VA per deduplicated L1 bucket chunk) and packed into immutable `.wpak` pack segments (`O(1)` atomic file writes per `put_slot`, `~2.4 KiB` self-contained `.wnod` manifests, `15.29x` storage reduction across `64` 8-instance CPython+NumPy+sklearn+SQLite-WAL worlds: `497.22 MiB -> 32.53 MiB`, `64.4x` vs `2,096 MiB` raw memory, `12.10 ms` p50 branch commit, and `49.4 ms` `gc_retain_roots` pack compaction).

3. **Portable Cross-Worker Bundles (`CHK-16` — `WorkerAbiDescriptor` & `PortableWorkerBundle`):**
   - Package `WorkerAbiDescriptor` (`cpu_arch`, `os_family`, `endianness`, `wasm_page_size`, `artifact_version`, `engine_deterministic_id`, ordered `.wasm`/`.so` `BLAKE3` hashes via `WorkerAbiDescriptor::hash_wasm_module`) + `DagNodeManifest` + required chunks with zero host filesystem pointers (`123.06 ms` p50 isolated Worker Process B encrypted 8-instance SQLite WAL + NumPy SVD restore at `100%` SHA-256 parity).

4. **Secret & Ephemeral Descriptor Scrubbing (`CHK-26` — `RestoreSanitizePolicy`):**
   - Because `CowOverlayVfs` preserves unlinked-while-open `nlink == 0` inodes (`CHK-06`), `CowOverlayVfs::scrub_paths_matching` closes open FDs to matched secret inodes AND volatile-zeroes uniquely-owned secret buffers before unlinking.
   - `RestoreSanitizePolicy::strict_defaults()` targets private-key suffixes (`_key.pem`, `-key.pem`, `/privkey.pem`, `.key`, `/id_rsa`, `/id_ed25519`, `.secret`, `.secret_token`, `/.env`) rather than blanket `.pem`, keeping public root CA bundles (`certifi/cacert.pem`) intact.

5. **Per-Tenant Encrypt-then-MAC (`SEC-14`) & Volatile Zero-Data-Retention (`SEC-23`):**
   - `TenantEncryptionKey` + `EncryptedSnapshotEnvelope` (`WSNAPENC` v1) derive separate `blake3::derive_key` encryption and MAC subkeys with a `192`-bit `getrandom` nonce, verifying the 256-bit keyed `BLAKE3` MAC in constant time **before** allocating or decompressing (`610.3 MB/s` encrypt, `614.4 MB/s` decrypt).
   - `CowMemoryBuffer::set_zero_on_drop(true)` volatile-zeroes strictly committed `[0 .. used_pages.bytes())` pages before `RawRegion` unmaps (never touching `PROT_NONE` tail guard pages; `0.0%` overhead when `false`, `8.01 µs` per `64 KiB` Wasm page when `true`), paired with `CowOverlayVfs::set_zero_on_drop(true)`.

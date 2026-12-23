# RL-27 · Research: binary observation frames

## Problem

A visual or audio environment has to give the trainer pixels and samples, not one integer. Today a world's `step` returns `(i32, f64, i32, i32)`, and the first `i32` is the whole observation. There is no agreed way to say "the observation is an 84x84x4 `u8` image at this address", and nothing checks such a claim when a guest makes it.

## What was searched

`git grep` for `observation`, `dlpack`, `arrow`, `base64`, `HostView` and `memoryview`, the generated index, the unmerged `feat/rt-07`, `rt-08`, `rt-09` and `rt-11` branches, and these files:

- `vendor/wasmer-next/lib/sdk/world/src/lib.rs`: `World::step`, `World::reset_episode`, `World::snapshot`, `Snapshot::memory`; `src/batch.rs`: `Pool`.
- `vendor/wasmer-next/lib/sdk/rl-python/src/lib.rs`: `Snapshot::__getbuffer__`; `python/wasmer_rl/gymnasium.py`, `openenv.py`.
- `vendor/wasmer-engine/lib/vm/src/cow_memory.rs`: `snapshot_cow`, `CowMemoryBuffer::as_slice`; `cow_memory/host_view.rs`.
- `benchmarks/wlk/world_step.py`, `gymnasium_vector.py`, `benchmarks/host-views`.

## What was found

- **The zero-copy path from guest to host already exists, without a format.** A successful call commits an immutable checkpoint. `Snapshot::memory()` borrows its linear memory as `&[u8]`, and the Python `Snapshot` exports the same bytes through the buffer protocol. On macOS the checkpoint itself is a copy-on-write remap, not a copy.
- **ENG-19 host views go the other way.** `map_host_view` places host pages inside a guest. It does not help a guest hand bytes to the host, so this work does not call it.
- **Observations are integers everywhere.** `Step::observation` is an `i32`; the Gymnasium spaces are `Discrete(2**32)`; the OpenEnv adapter sends `value: int` as JSON over a WebSocket. No image or audio path exists today.
- **RT-08 and RT-11 (unmerged)** move fixed-size events between host threads and guests. They have no shape or type description and are not used here.
- `Pool` runs many worlds in parallel but gives no access to their memory after a batch.

## Options compared

1. **JSON with base64.** This is what the existing OpenEnv transport would need. It copies several times and grows the payload by a third. Kept only as a benchmark baseline.
2. **Arrow C data interface.** Its descriptor is a tree of host pointers and release callbacks, made for columns. A guest cannot fill in host pointers, and images need extra tensor metadata. Rejected.
3. **A DLPack-style tensor descriptor in guest memory (chosen).** The header follows the fields of `DLTensor` in `dlpack.h` (dmlc/dlpack): type code and bits, `ndim`, `shape`, `strides` counted in elements, and a byte offset. The pointer becomes an offset into linear memory. Modality, layout, colour, sample rate, sequence, timestamp and an optional CRC-32 are added around it. NumPy type strings follow the NumPy array interface.

## Design

- New crate `vendor/wasmer-next/wlk/crates/observation-frames` (`wlk-observation-frames`). It has no engine dependency and forbids `unsafe`.
- A guest writes a 160-byte little-endian header and the payload anywhere in its memory, then returns the header's address as the existing `i32` observation. The step API does not change.
- `Frame::read(memory, address)` copies the header once, validates it, and returns a view that borrows `memory`. Because the borrow is of a `Snapshot`, the compiler refuses to drop the snapshot while a view exists. Stepping or dropping the world cannot change the snapshot, so a view never dangles and never tears.
- `Frame::copy_to` is the explicit copy. It also removes row padding.
- `copy_batch` packs equal-shaped frames from many worlds into one caller-owned buffer.
- Strides must be positive, row-major and non-overlapping. Overlapping strides would let a small payload claim a huge packed size.
- `Pool::snapshots()` is added so a batch can reach each lane's memory. It is the only edit to existing Rust code outside registration lines.
- Python: a new `src/frames.rs` in the binding returns the validated description, and a new `wasmer_rl/frames.py` builds a read-only NumPy array over the snapshot's existing buffer export.
- `crc32fast` is the one dependency new to the WLK lockfile. It is already in `vendor/wasmer-next/Cargo.lock`, is widely used and maintained, and gives the CRC-32 that PNG and zlib guests already have.

## Blast-radius hypothesis

Additive. Existing integer observations keep their meaning, because a frame is read only when the host asks for one. The risks are accepting a hostile header, and memory held by a trainer that keeps many frames, since each one pins a checkpoint.

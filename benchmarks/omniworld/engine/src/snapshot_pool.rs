//! Measure memory capture alone. Retain a fixed window of immutable images.
use crate::query_process_memory_bytes as memory;
use sha2::{Digest, Sha256};
use std::{collections::HashSet, sync::Arc, time::Instant};
use wasmer_engine::{CowLinearMemory, CowMemoryBuffer, CowSnapshotPool, MemoryType, Pages};
use wasmer_types::WASM_PAGE_SIZE;

#[test]
#[ignore = "run with benchmarks/wlk/snapshot_pool.py"]
fn snapshot_window() -> Result<(), Box<dyn std::error::Error>> {
    const SLOTS: usize = 8;
    const PAGES: usize = 16;
    let pooled = match std::env::var("UNIFIED_MODE")?.as_str() {
        "pool" => true,
        "fresh" => false,
        _ => return Err("expected pool or fresh".into()),
    };
    let count = std::env::var("UNIFIED_SNAPSHOT_COUNT")?.parse::<usize>()?;
    if !(SLOTS..=100_000).contains(&count) {
        return Err("invalid snapshot count".into());
    }
    let start = memory();
    let begin = Instant::now();
    let pages = Pages::try_from_pages(PAGES as u32)?;
    let ty = MemoryType::new(pages, Some(pages), false)?;
    let mem = CowLinearMemory::new(ty, pages)?;
    mem.with_slice_mut(|bytes| bytes.fill(0x52));
    let mut pool = pooled
        .then(|| CowSnapshotPool::new(SLOTS, pages))
        .transpose()?;
    let mut held: [Option<Arc<CowMemoryBuffer>>; SLOTS] = std::array::from_fn(|_| None);
    let mut hashes = [[0_u8; 32]; SLOTS];
    let mut allocated = HashSet::with_capacity(SLOTS);
    let mut samples = Vec::with_capacity(count);
    let mut state = Sha256::new();
    let setup = begin.elapsed().as_nanos();
    for turn in 0..count {
        let i = turn % SLOTS;
        let offset = (turn % PAGES) * WASM_PAGE_SIZE;
        mem.with_slice_mut(|s| s[offset..offset + 8].copy_from_slice(&(turn as u64).to_le_bytes()));
        if let Some(previous) = &held[i] {
            assert_eq!(Sha256::digest(previous.as_slice())[..], hashes[i]);
        }
        let begin = Instant::now();
        drop(held[i].take());
        let snap = if let Some(pool) = pool.as_mut() {
            pool.try_capture(&mem)?.ok_or("unexpectedly busy")?
        } else {
            mem.snapshot_cow()?
        };
        samples.push(begin.elapsed().as_nanos());
        if pooled {
            allocated.insert(snap.base_ptr());
        }
        mem.with_slice(|bytes| assert_eq!(bytes, snap.as_slice()));
        hashes[i] = Sha256::digest(snap.as_slice()).into();
        state.update(hashes[i]);
        held[i] = Some(snap);
    }
    let live = memory();
    if let Some(pool) = pool.as_mut() {
        assert_eq!(allocated.len(), SLOTS);
        assert!(pool.try_capture(&mem)?.is_none());
    }
    for (image, expected) in held.into_iter().zip(hashes) {
        assert_eq!(
            Sha256::digest(image.ok_or("missing image")?.as_slice())[..],
            expected
        );
    }
    let sha = format!("{:x}", state.finalize());
    println!(
        "OMNI_RESULT {}",
        serde_json::json!([start, live, setup, samples, sha])
    );
    Ok(())
}

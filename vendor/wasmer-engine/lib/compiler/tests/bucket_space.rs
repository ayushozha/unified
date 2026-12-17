#![cfg(feature = "compiler")]
//! Count total requested bytes on the calling thread, outside Cargo's test runner.
use std::{
    alloc::{GlobalAlloc, Layout, System},
    cell::Cell,
};
use wasmer_compiler::{FunctionBodyData, build_function_buckets};
use wasmer_types::entity::PrimaryMap;

thread_local! {
    static BYTES: Cell<usize> = const { Cell::new(0) };
}

#[global_allocator]
static COUNTING: Counting = Counting;

struct Counting;

// SAFETY: Allocation and release delegate to the same system allocator with
// unchanged pointers and layouts. The counter needs no heap storage.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let _ = BYTES.try_with(|n| n.set(n.get().wrapping_add(layout.size())));
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
}

fn requested(count: usize) -> usize {
    let mut bodies = PrimaryMap::new();
    for offset in 0..count {
        bodies.push(FunctionBodyData {
            data: &[0, 1],
            module_offset: offset as u64,
        });
    }
    let start = BYTES.get();
    let groups = build_function_buckets(&bodies, 1);
    let bytes = BYTES.get().wrapping_sub(start);
    assert_eq!(groups.len(), count);
    bytes
}

#[test]
fn one_group_per_body_keeps_linear_allocation_growth() {
    let small = requested(128);
    let large = requested(2048);
    // Allow twice the per-body cost for vector and tree capacity boundaries.
    eprintln!("128 bodies: {small} bytes, 2048 bodies: {large} bytes");
    assert!(large <= 2 * (2048 / 128) * small, "{small} -> {large}");
}

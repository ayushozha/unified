//! Run only from benchmarks/wlk/linux_images.py, one fresh kernel per mode.
use super::{Arc, CowMemoryBuffer, Pages};
use std::io::{self, Write};
use std::time::Instant;
use wasmer_types::ModuleHash;

fn resident_kib() -> [u64; 3] {
    let rollup = std::fs::read_to_string("/proc/self/smaps_rollup").expect("smaps");
    ["Rss:", "Pss:", "Private_Dirty:"].map(|name| {
        rollup
            .lines()
            .find_map(|s| s.strip_prefix(name))
            .and_then(|s| s.split_whitespace().next()?.parse().ok())
            .expect("Linux memory counter")
    })
}

fn samples(label: &str, values: &[u128]) {
    for part in values.chunks(100) {
        writeln!(io::stdout(), "IMAGE_{label} {part:?}").expect("serial output");
    }
}

#[test]
#[ignore = "requires an isolated Linux guest and host memory observer"]
fn measure_image_sharing() {
    let mode = std::env::var("UNIFIED_IMAGE_MODE").expect("mode");
    let dirty = mode == "dirty";
    let private = mode == "private" || dirty;
    assert!(private || mode == "copy");
    let pages = Pages::try_from_pages(64).expect("4 MiB");
    let page = region::page::size();
    let mut seed = CowMemoryBuffer::allocate(pages, pages).expect("seed");
    let len = seed.byte_len();
    let mut payload = vec![0x5a; len];
    for (i, chunk) in payload.chunks_mut(page).enumerate() {
        chunk[0] = i as u8;
    }
    let hash = ModuleHash::sha256(&payload);
    seed.write_bytes(0, &payload).expect("fill");
    drop(payload);
    writeln!(io::stdout(), "IMAGE_START {:?}", resident_kib()).expect("serial output");
    let start = Instant::now();
    let parent = if private {
        seed.fork_cow()
    } else {
        seed.fork_cow_resized(pages, pages)
    }
    .expect("capture");
    let setup = start.elapsed().as_nanos();
    drop(seed);
    assert_eq!(parent.original_image().is_some(), private);
    assert_eq!(ModuleHash::sha256(parent.as_slice()), hash);
    const COPIES: usize = 32;
    let mut copies = Vec::with_capacity(COPIES);
    let mut forks = Vec::new();
    for _ in 0..COPIES {
        let start = Instant::now();
        let branch = parent.fork_cow_resized(pages, pages).expect("branch");
        forks.push(start.elapsed().as_nanos());
        if let Some(file) = parent.original_image() {
            assert!(Arc::ptr_eq(
                file,
                branch.original_image().expect("same image")
            ));
        } else {
            assert!(branch.view.is_none());
        }
        // Fault in every page, then hold three private writes in each live branch.
        assert_eq!(ModuleHash::sha256(branch.as_slice()), hash);
        copies.push(branch);
    }
    writeln!(io::stdout(), "IMAGE_STANDBY {:?}", resident_kib()).expect("serial output");
    for branch in &mut copies {
        for i in [0, len / 2, len - 1] {
            branch
                .write_bytes(i, &[!parent.as_slice()[i]])
                .expect("private");
        }
    }
    writeln!(io::stdout(), "IMAGE_LIVE {:?}", resident_kib()).expect("serial output");
    let restore = |branch: &mut CowMemoryBuffer| {
        if dirty {
            assert_eq!(
                branch
                    .overwrite_dirty_from(&parent)
                    .expect("selective reset"),
                Some(3)
            );
        } else {
            branch.overwrite_cow_from(&parent).expect("restore");
        }
    };
    for branch in &mut copies {
        restore(branch);
        assert_eq!(ModuleHash::sha256(branch.as_slice()), hash);
    }
    const SPARSE: usize = 10001;
    const WALK: usize = 1001;
    let mut resets = Vec::with_capacity(SPARSE);
    let mut steps = Vec::with_capacity(SPARSE);
    let mut walk = Vec::with_capacity(WALK);
    for n in 0..SPARSE + WALK {
        let branch = &mut copies[n % COPIES];
        let offsets = [0, page * (1 + n * 337 % (len / page - 2)), len - 1];
        let start = Instant::now();
        for i in offsets {
            branch
                .write_bytes(i, &[!parent.as_slice()[i]])
                .expect("mutate");
            assert_ne!(branch.as_slice()[i], parent.as_slice()[i]);
        }
        let begin = Instant::now();
        restore(branch);
        let reset = begin.elapsed().as_nanos();
        for i in offsets {
            assert_eq!(branch.as_slice()[i], parent.as_slice()[i]);
        }
        if n < SPARSE {
            steps.push(start.elapsed().as_nanos());
            resets.push(reset);
        } else {
            // Charge the deferred page faults if the next step reads the whole heap.
            for i in (0..len).step_by(page) {
                assert_eq!(branch.as_slice()[i], parent.as_slice()[i]);
            }
            walk.push(start.elapsed().as_nanos());
        }
        assert_eq!(branch.view.is_some(), private);
    }
    for branch in &copies {
        assert_eq!(ModuleHash::sha256(branch.as_slice()), hash);
    }
    assert_eq!(ModuleHash::sha256(parent.as_slice()), hash);
    writeln!(
        io::stdout(),
        "IMAGE_META [{setup}, {page}, {len}, \"{hash}\"]"
    )
    .expect("serial output");
    samples("FORK", &forks);
    samples("RESET", &resets);
    samples("STEP", &steps);
    samples("WALK", &walk);
}

use super::*;

#[test]
fn mapping_names_and_partial_counters_do_not_change_totals() {
    let maps = b"00401000-00402000 r--p 0 00:00 0 /\xff.so\nRss: 32 kB\nPss: 12 kB\nPss_File: 12 kB\nSwapPss: 4 kB\nRss: 24 kB\nPss: 24 kB\n";
    assert_eq!(parse(maps.as_slice()), Some((36 * 1024, 56 * 1024)));
    assert_eq!(parse(b"Rss: 4 kB\nPss: 0 kB".as_slice()), Some((0, 4096)));
}

#[test]
fn reject_inexact_or_unusable_readings() {
    for text in [
        "",
        "Pss: 12 kB\n",
        "Rss: 0 kB\nPss: 1 kB\n",
        "Pss: 1 kB\nRss: 2 MB\n",
        "Pss: -1 kB\nRss: 2 kB\n",
        "Pss: 10 kB more\nRss: 20 kB\n",
        "Pss: 5 kB\nRss: 18446744073709551615 kB\n",
        "Pss: 1 kB\nRss: 18014398509481983 kB\nPss: 0 kB\nRss: 1 kB\n",
        "Rss: 8 kB\nPss: 4 kB\nRss: 8 kB\n",
    ] {
        assert_eq!(parse(text.as_bytes()), None, "{text}");
    }
}

#[test]
fn platform_returns_current_process_bytes() {
    let (used, rss) = query_process_memory_bytes();
    assert!(used > 0 && rss > 0);
    #[cfg(target_os = "linux")]
    {
        assert_eq!(COUNTERS, ["pss", "rss"]);
        assert!(used <= rss);
        assert!(collect("/proc/this_path_is_absent").is_none());
    }
    #[cfg(target_os = "macos")]
    assert_eq!(COUNTERS, ["ri_phys_footprint", "ri_resident_size"]);
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "runs in a dedicated VM from linux_counters.py"]
fn measure_counters() {
    use sha2::{Digest, Sha256};
    use std::time::Instant;
    let mode = std::env::var("UNIFIED_COUNTER_MODE").expect("mode");
    assert!(mode == "full" || mode == "rollup");
    let path = if mode == "full" {
        "/proc/self/smaps"
    } else {
        "/proc/self/smaps_rollup"
    };
    let initial = query_process_memory_bytes();
    println!("COUNTER_START {initial:?}");
    let setup = Instant::now();
    let mut data = vec![0x55; 8 * 1024 * 1024];
    let setup_ns = setup.elapsed().as_nanos();
    const SAMPLES: usize = 1001;
    let mut times = Vec::with_capacity(SAMPLES);
    for i in 0..SAMPLES {
        data[i * 4096] = i as u8;
        let started = Instant::now();
        let (pss, rss) = collect(path).expect("read Linux counters");
        times.push(started.elapsed().as_nanos());
        assert!(rss >= pss && pss >= data.len() as u64);
    }
    let live = query_process_memory_bytes();
    let hash = format!("{:x}", Sha256::digest(&data));
    println!(
        "COUNTER_LIVE {}",
        serde_json::json!([setup_ns, initial, live, hash])
    );
    for batch in times.chunks(100) {
        println!("COUNTER_SAMPLES {batch:?}");
    }
}

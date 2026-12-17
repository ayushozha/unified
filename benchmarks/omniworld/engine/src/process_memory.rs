//! Current process counters in bytes. The first depends on the operating
//! system. Linux PSS apportions mapped pages and is not Darwin footprint.

#[cfg(target_os = "macos")]
pub(super) const COUNTERS: [&str; 2] = ["ri_phys_footprint", "ri_resident_size"];
#[cfg(target_os = "linux")]
pub(super) const COUNTERS: [&str; 2] = ["pss", "rss"];

#[cfg(target_os = "macos")]
pub(super) fn query_process_memory_bytes() -> (u64, u64) {
    unsafe extern "C" {
        fn proc_pid_rusage(pid: i32, flavor: i32, buffer: *mut u64) -> i32;
    }
    let mut buf = [0u64; 64];
    // SAFETY: v2 for this process, with a live aligned buffer larger than
    // rusage_info_v2. The kernel populates counters 9 and 8 on success.
    if unsafe { proc_pid_rusage(libc::getpid(), 2, buf.as_mut_ptr()) } == 0 {
        (buf[9], buf[8])
    } else {
        (0, 0)
    }
}

#[cfg(any(target_os = "linux", test))]
fn parse(mut input: impl std::io::BufRead) -> Option<(u64, u64)> {
    let mut totals = [0u64; 2];
    let mut counts = [0usize; 2];
    let mut line = Vec::new();
    loop {
        line.clear();
        if input.read_until(b'\n', &mut line).ok()? == 0 {
            break;
        }
        let index = match line.get(..4) {
            Some(b"Pss:") => 0,
            Some(b"Rss:") => 1,
            _ => continue, // Mapping names can be non-UTF-8.
        };
        let mut fields = std::str::from_utf8(&line[4..])
            .ok()?
            .split_ascii_whitespace();
        let kib = fields.next()?.parse::<u64>().ok()?;
        if fields.next()? != "kB" || fields.next().is_some() {
            return None;
        }
        totals[index] = totals[index].checked_add(kib.checked_mul(1024)?)?;
        counts[index] += 1;
    }
    (counts[0] > 0 && counts[0] == counts[1] && totals[0] <= totals[1])
        .then_some((totals[0], totals[1]))
}

#[cfg(target_os = "linux")]
fn collect(path: &str) -> Option<(u64, u64)> {
    parse(std::io::BufReader::new(std::fs::File::open(path).ok()?))
}

#[cfg(target_os = "linux")]
pub(super) fn query_process_memory_bytes() -> (u64, u64) {
    collect("/proc/self/smaps_rollup")
        .or_else(|| collect("/proc/self/smaps"))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests;

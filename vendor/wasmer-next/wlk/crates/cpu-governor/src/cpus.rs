//! The kernel's CPU list format, such as `0-3,8`.

use crate::invalid;
use std::{collections::BTreeSet, fmt::Write, io};

pub type CpuSet = BTreeSet<u32>;

/// Largest CPU count any mainline Linux configuration supports (`NR_CPUS`).
const MAX_CPUS: u32 = 8192;

pub fn parse_cpus(list: &str) -> io::Result<CpuSet> {
    let bad = || invalid(format!("not a CPU list: {list:?}"));
    let mut cpus = CpuSet::new();
    for part in list.trim().split(',').filter(|part| !part.is_empty()) {
        let (first, last) = part.split_once('-').unwrap_or((part, part));
        let first: u32 = first.trim().parse().map_err(|_| bad())?;
        let last: u32 = last.trim().parse().map_err(|_| bad())?;
        if first > last || last >= MAX_CPUS {
            return Err(bad());
        }
        cpus.extend(first..=last);
    }
    Ok(cpus)
}

pub fn format_cpus(cpus: &CpuSet) -> String {
    let mut out = String::new();
    let mut rest = cpus.iter().copied().peekable();
    while let Some(first) = rest.next() {
        let mut last = first;
        while let Some(next) = rest.next_if(|&cpu| cpu == last + 1) {
            last = next;
        }
        let comma = if out.is_empty() { "" } else { "," };
        // Writing to a String cannot fail.
        let _ = write!(out, "{comma}{first}");
        if last > first {
            let _ = write!(out, "-{last}");
        }
    }
    out
}

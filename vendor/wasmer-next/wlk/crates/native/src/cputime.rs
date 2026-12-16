//! CPU time of native tasks, from the host's `/proc`.
//!
//! WLK charges CPU time through its host's thread clock, which here is the supervisor's
//! thread, not the tracee's. The CPU clocks and `getrusage` read the tracee's own accounting.

use std::{fs, time::Duration};

/// `utime` and `stime` of a `/proc/.../stat` line, in clock ticks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Stat {
    pub utime: u64,
    pub stime: u64,
    pub minflt: u64,
    pub majflt: u64,
}

impl Stat {
    fn parse(line: &str) -> Option<Self> {
        // Fields after the parenthesised command, which may contain spaces.
        let rest = &line[line.rfind(')')? + 2..];
        let fields: Vec<&str> = rest.split(' ').collect();
        let field = |n: usize| fields.get(n - 3)?.parse().ok();
        Some(Self {
            minflt: field(10)?,
            majflt: field(12)?,
            utime: field(14)?,
            stime: field(15)?,
        })
    }

    fn of(path: &str) -> Option<Self> {
        Self::parse(&fs::read_to_string(path).ok()?)
    }

    pub(crate) fn ticks(self) -> u64 {
        self.utime + self.stime
    }
}

pub(crate) fn ticks_per_second() -> u64 {
    // SAFETY: sysconf has no preconditions.
    let ticks = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
    if ticks > 0 { ticks as u64 } else { 100 }
}

pub(crate) fn ticks_to_duration(ticks: u64) -> Duration {
    let per_second = ticks_per_second();
    Duration::from_secs(ticks / per_second)
        + Duration::from_nanos((ticks % per_second) * 1_000_000_000 / per_second)
}

/// The nanoseconds a thread ran (`/proc/.../schedstat`).
fn ran(tgid: libc::pid_t, tid: libc::pid_t) -> Option<Duration> {
    let text = fs::read_to_string(format!("/proc/{tgid}/task/{tid}/schedstat")).ok()?;
    Some(Duration::from_nanos(text.split(' ').next()?.parse().ok()?))
}

fn threads(tgid: libc::pid_t) -> Vec<libc::pid_t> {
    fs::read_dir(format!("/proc/{tgid}/task"))
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.ok()?.file_name().to_str()?.parse().ok())
        .collect()
}

pub(crate) fn thread(tgid: libc::pid_t, tid: libc::pid_t) -> Option<Duration> {
    ran(tgid, tid).or_else(|| {
        let stat = Stat::of(&format!("/proc/{tgid}/task/{tid}/stat"))?;
        Some(ticks_to_duration(stat.ticks()))
    })
}

/// The whole process: the live threads to the nanosecond, plus the ticks the process stat
/// keeps for threads that already exited.
pub(crate) fn process(tgid: libc::pid_t) -> Option<Duration> {
    let total = Stat::of(&format!("/proc/{tgid}/stat"))?.ticks();
    let mut live_ticks = 0;
    let mut live = Duration::ZERO;
    for tid in threads(tgid) {
        if let Some(stat) = Stat::of(&format!("/proc/{tgid}/task/{tid}/stat")) {
            live_ticks += stat.ticks();
        }
        live += thread(tgid, tid).unwrap_or_default();
    }
    Some(live + ticks_to_duration(total.saturating_sub(live_ticks)))
}

pub(crate) fn stat(tgid: libc::pid_t, tid: Option<libc::pid_t>) -> Option<Stat> {
    match tid {
        Some(tid) => Stat::of(&format!("/proc/{tgid}/task/{tid}/stat")),
        None => Stat::of(&format!("/proc/{tgid}/stat")),
    }
}

/// `VmHWM` in kilobytes, the process's peak resident set (`ru_maxrss`).
pub(crate) fn max_rss_kb(tgid: libc::pid_t) -> u64 {
    fs::read_to_string(format!("/proc/{tgid}/status"))
        .ok()
        .and_then(|status| {
            let line = status.lines().find(|line| line.starts_with("VmHWM:"))?;
            line.split_whitespace().nth(1)?.parse().ok()
        })
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stat_lines_with_spaces_in_the_command_parse() {
        let line = "42 (a b) S 1 2 3 4 5 6 7 8 9 10 11 12 13 14";
        let stat = Stat::parse(line).unwrap();
        assert_eq!(
            (stat.minflt, stat.majflt, stat.utime, stat.stime),
            (7, 9, 11, 12)
        );
    }

    #[test]
    fn this_process_has_cpu_time() {
        let pid = std::process::id() as libc::pid_t;
        assert!(process(pid).is_some());
        assert!(thread(pid, pid).is_some());
    }
}

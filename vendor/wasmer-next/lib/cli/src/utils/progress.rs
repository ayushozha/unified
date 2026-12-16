//! The one progress line every command draws: a spinner, a bar when the total is known,
//! what is being done and, when known, how far along it is.
//!
//! ```text
//! ⠁ ██████████░░░░░ Downloading wasmer/coreutils@1.0.27 (64%, 9.18 MiB/s)
//! ⠁ ██████████░░░░░ Compiling module 22d43fb1 (64%)
//! ⠁ Looking up wasmer/coreutils
//! ✔ Downloaded wasmer/coreutils@1.0.27 to './wasmer--coreutils@1.0.27.webc'
//! ```

use std::{
    fmt::{self, Display},
    io,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU8, Ordering},
    },
    time::Duration,
};

use colored::{ColoredString, Colorize};
use indicatif::{
    HumanBytes, ProgressBar, ProgressBarIter, ProgressDrawTarget, ProgressFinish, ProgressState,
    ProgressStyle,
};

const TICK: Duration = Duration::from_millis(250);

/// What a [`Progress`] counts, which decides how its count reads.
const NOTHING: u8 = 0;
const STEPS: u8 = 1;
const BYTES: u8 = 2;

/// A progress line on stderr. It draws nothing with `quiet` or when stderr is not a
/// terminal, but [`done`](Self::done), [`fail`](Self::fail) and [`println`](Self::println)
/// still print their lines when stderr is not a terminal.
///
/// Clones draw the same line. Dropping the last one clears the line, so an error printed
/// after a `?` starts on a clean line.
#[derive(Clone)]
pub(crate) struct Progress {
    bar: ProgressBar,
    counting: Arc<AtomicU8>,
    /// Whether the line draws a bar, which it does while the total is known.
    with_bar: Arc<AtomicBool>,
    spinner_style: ProgressStyle,
    bar_style: ProgressStyle,
    quiet: bool,
}

impl Progress {
    /// A progress line that shows nothing until its first [`set_message`](Self::set_message).
    pub(crate) fn new(quiet: bool) -> Self {
        let target = if quiet {
            ProgressDrawTarget::hidden()
        } else {
            ProgressDrawTarget::stderr()
        };
        let counting = Arc::new(AtomicU8::new(NOTHING));
        let write_count = {
            let counting = counting.clone();
            move |state: &ProgressState, w: &mut dyn fmt::Write| {
                let counting = counting.load(Ordering::Relaxed);
                let text = count(counting, state.pos(), state.len(), state.per_sec());
                let _ = w.write_str(&text);
            }
        };
        let spinner_style = ProgressStyle::with_template("{spinner} {msg}{count}")
            .expect("the progress line's template is valid")
            .with_key("count", write_count.clone());
        let bar_style =
            ProgressStyle::with_template("{spinner} {wide_bar:.cyan/blue} {msg}{count}")
                .expect("the progress bar's template is valid")
                .with_key("count", write_count);
        let bar = ProgressBar::with_draw_target(None, target)
            .with_style(spinner_style.clone())
            .with_finish(ProgressFinish::AndClear);
        bar.finish_and_clear();
        Self {
            bar,
            counting,
            with_bar: Arc::new(AtomicBool::new(false)),
            spinner_style,
            bar_style,
            quiet,
        }
    }

    /// Draws the bar when the total is known, and only the spinner otherwise.
    fn show_bar(&self, show: bool) {
        if self.with_bar.swap(show, Ordering::Relaxed) != show {
            let style = if show {
                &self.bar_style
            } else {
                &self.spinner_style
            };
            self.bar.set_style(style.clone());
        }
    }

    /// Shows `message`. A message other than the one shown starts a new task: its count,
    /// speed and spinner start over. The same message again changes nothing, so a caller
    /// that reports snapshots can set it on each one.
    pub(crate) fn set_message(&self, message: impl Into<String>) {
        let message = message.into();
        let finished = self.bar.is_finished();
        if !finished && self.bar.message() == message {
            return;
        }
        self.counting.store(NOTHING, Ordering::Relaxed);
        self.show_bar(false);
        // The message comes first, so that `reset` does not draw the one before it.
        self.bar.set_message(message);
        self.bar.unset_length();
        self.bar.reset();
        if finished {
            self.bar.enable_steady_tick(TICK);
        }
    }

    /// Shows `step` of `steps` done, as a percentage.
    pub(crate) fn set_steps(&self, step: u64, steps: u64) {
        self.counting.store(STEPS, Ordering::Relaxed);
        self.show_bar(steps != 0);
        self.bar.set_length(steps);
        self.bar.set_position(step);
    }

    /// Shows `done` bytes of `total` transferred, as a percentage or, without a total, as
    /// bytes, and the speed.
    pub(crate) fn set_bytes(&self, done: u64, total: Option<u64>) {
        self.counting.store(BYTES, Ordering::Relaxed);
        self.show_bar(matches!(total, Some(total) if total != 0));
        match total {
            Some(total) => self.bar.set_length(total),
            None => self.bar.unset_length(),
        }
        self.bar.set_position(done);
    }

    /// Counts the bytes read from `read`, of `total`.
    pub(crate) fn wrap_read<R: io::Read>(&self, read: R, total: Option<u64>) -> ProgressBarIter<R> {
        self.set_bytes(0, total);
        self.bar.wrap_read(read)
    }

    /// Prints `line` above the progress line.
    pub(crate) fn println(&self, line: impl Display) {
        if !self.quiet {
            self.bar.suspend(|| eprintln!("{line}"));
        }
    }

    /// Clears the line, until the next message.
    pub(crate) fn clear(&self) {
        self.bar.finish_and_clear();
    }

    /// Replaces the line with `✔ message`.
    pub(crate) fn done(&self, message: impl Display) {
        self.finish("✔".green().bold(), message);
    }

    /// Replaces the line with `✘ message`.
    pub(crate) fn fail(&self, message: impl Display) {
        self.finish("✘".red().bold(), message);
    }

    fn finish(&self, mark: ColoredString, message: impl Display) {
        self.bar.finish_and_clear();
        if !self.quiet {
            eprintln!("{mark} {}", message.to_string().bold());
        }
    }
}

/// How far along the task is, after its message: ` (64%)`, ` (64%, 9.18 MiB/s)` or,
/// without a total, ` (3.20 MiB, 9.18 MiB/s)`.
fn count(counting: u8, done: u64, total: Option<u64>, per_sec: f64) -> String {
    let percent = |total: u64| match total {
        0 => "100%".to_owned(),
        total => format!("{:.0}%", 100.0 * done.min(total) as f64 / total as f64),
    };
    let parts = match (counting, total) {
        (STEPS, Some(total)) if total != 0 => vec![percent(total)],
        (BYTES, total) => {
            let amount = match total {
                Some(total) => Some(percent(total)),
                None => (done != 0).then(|| HumanBytes(done).to_string()),
            };
            let speed =
                (done != 0 && per_sec >= 1.0).then(|| format!("{}/s", HumanBytes(per_sec as u64)));
            [amount, speed].into_iter().flatten().collect()
        }
        _ => Vec::new(),
    };
    if parts.is_empty() {
        String::new()
    } else {
        format!(" ({})", parts.join(", "))
    }
}

#[cfg(test)]
mod tests {
    use super::{BYTES, NOTHING, STEPS, count};

    #[test]
    fn steps_read_as_a_percentage() {
        assert_eq!(count(STEPS, 7, Some(11), 0.0), " (64%)");
        assert_eq!(count(STEPS, 0, Some(0), 0.0), "");
        assert_eq!(count(STEPS, 3, None, 0.0), "");
    }

    #[test]
    fn bytes_read_as_a_percentage_or_an_amount_and_a_speed() {
        let mib = 1024 * 1024;
        assert_eq!(
            count(BYTES, 64 * mib, Some(100 * mib), 9.5 * mib as f64),
            " (64%, 9.50 MiB/s)"
        );
        assert_eq!(
            count(BYTES, 3 * mib, None, 512.0 * 1024.0),
            " (3.00 MiB, 512.00 KiB/s)"
        );
        assert_eq!(count(BYTES, 0, Some(100), 0.0), " (0%)");
        assert_eq!(count(BYTES, 0, Some(0), 0.0), " (100%)");
        assert_eq!(count(BYTES, 0, None, 0.0), "");
    }

    #[test]
    fn nothing_counted_reads_as_nothing() {
        assert_eq!(count(NOTHING, 5, Some(10), 3.0), "");
    }
}

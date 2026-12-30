//! Keep a single trusted worker on the last complete, on-disk episode.
use crate::{Error, World};
use std::{
    fs::File,
    io,
    path::{Path, absolute},
    process::{Child, Command, ExitStatus, Stdio},
    thread,
    time::{Duration, Instant},
};

impl World {
    /// Run one trusted child at a time, returning the number of restarts used.
    ///
    /// The existing checkpoint is authoritative at entry. Each child must restore
    /// it and save a completed or truncated episode before reporting success.
    /// A final save wins even if the process exits abnormally just afterwards.
    /// Failures and timeouts can replay unsaved turns. Configure a non-daemonizing
    /// command with no piped output, for a standalone episode without external effects.
    /// The timeout is per child after spawn. Attempt zero is the initial launch.
    pub fn supervise(
        &mut self,
        checkpoint: impl AsRef<Path>,
        max_restarts: u32,
        timeout: Duration,
        mut launch: impl FnMut(&Path, u32) -> Command,
    ) -> Result<u32, Error> {
        if self.budget.is_some() {
            return Err(Error::Budget(
                "worker cannot inherit a process-local budget",
            ));
        }
        if timeout.is_zero() {
            return Err(Error::Config("worker timeout must be positive"));
        }
        let path = absolute(checkpoint)?;
        // Atomic saves replace the target inode. Never replace or remove this
        // sibling while supervisors can contend for the same private path.
        let mut sibling = path.as_os_str().to_owned();
        sibling.push(".lock");
        let lock = File::options()
            .write(true)
            .create(true)
            .truncate(false)
            .open(sibling)?;
        lock.try_lock().map_err(io::Error::from)?;
        let _lock = Lock(lock);
        self.restore(&path)?;
        if self.episode.done {
            return Ok(0);
        }

        let mut attempt = 0;
        loop {
            let child = launch(&path, attempt).stdin(Stdio::null()).spawn()?;
            let status = wait(child, timeout)?;
            let mut saved = self.fork();
            saved.restore(&path)?;
            if saved.episode.number < self.episode.number
                || (saved.episode.number == self.episode.number
                    && !saved.diff(&self.snapshot())?.is_identical())
            {
                return Err(Error::Checkpoint("worker rewrote a committed turn".into()));
            }
            *self = saved;
            if self.episode.done {
                return Ok(attempt);
            }
            match status {
                Some(s) if s.success() => {
                    return Err(Error::State(
                        "worker exited without a final checkpoint".into(),
                    ));
                }
                Some(s) if attempt == max_restarts => {
                    return Err(Error::State(format!("worker restart limit reached ({s})")));
                }
                None if attempt == max_restarts => return Err(Error::Timeout),
                _ => attempt += 1,
            }
        }
    }
}

/// Releases the lock explicitly. Closing the file is not enough, because a child
/// forked by another thread holds a copy of the descriptor until it calls exec.
struct Lock(File);

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

// Stop and reap the old writer before opening the checkpoint or retrying.
fn wait(mut child: Child, timeout: Duration) -> io::Result<Option<ExitStatus>> {
    let start = Instant::now();
    loop {
        let remaining = timeout.saturating_sub(start.elapsed());
        match child.try_wait() {
            Ok(Some(status)) => return Ok(Some(status)),
            Ok(None) if !remaining.is_zero() => {
                thread::sleep(remaining.min(Duration::from_millis(1)));
            }
            result => {
                // A process can exit between try_wait and kill. Always reap it.
                let _ = child.kill();
                child.wait()?;
                return result;
            }
        }
    }
}

#[cfg(all(test, target_os = "macos"))]
mod measure;
#[cfg(test)]
mod tests;

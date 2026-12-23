//! Runs CPU worlds on the spare cores and memory of a GPU node without taking
//! them from the GPU driver, NCCL or the data loaders.
//!
//! [`Discovery`] reads the machine from `/sys` and `/proc`, [`plan`] decides
//! what is spare, [`PoolCgroup`] enforces it with cgroup v2, and [`Governor`]
//! repeats all three and backs off when the training job stalls.
//!
//! Reservation follows the Kubernetes static CPU manager: whole physical cores,
//! lowest numbers first, plus explicitly reserved CPUs. Limits follow systemd's
//! resource control: `memory.high` is the working limit and `memory.max` the
//! last line of defence.

mod cgroup;
mod cpus;
mod governor;
mod plan;
mod topology;

pub use cgroup::PoolCgroup;
pub use cpus::{CpuSet, format_cpus, parse_cpus};
pub use governor::Governor;
pub use plan::{Plan, Policy, Share, plan};
pub use topology::{Core, DEFAULT_IRQ_DRIVERS, Discovery, Topology};

use std::{io, path::Path};

/// Reads a small kernel file, naming it in any error.
fn read(path: &Path) -> io::Result<String> {
    std::fs::read_to_string(path).map_err(|error| in_file(path, error))
}

fn in_file(path: &Path, error: io::Error) -> io::Error {
    io::Error::new(error.kind(), format!("{}: {error}", path.display()))
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

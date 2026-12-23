//! What the machine has and which CPUs its GPUs depend on.

use crate::{CpuSet, invalid, parse_cpus, read};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

/// `/proc/interrupts` name prefixes of the GPU drivers.
///
/// Network drivers are left out on purpose: `mlx5` opens one interrupt per CPU,
/// so listing it would reserve the whole machine.
pub const DEFAULT_IRQ_DRIVERS: [&str; 2] = ["nvidia", "amdgpu"];

/// PCI vendor and class prefixes of data-centre GPUs. The class keeps out
/// NVSwitch bridges and the display chip of the management controller.
const GPU_PCI_IDS: [(&str, &str); 4] = [
    ("0x10de", "0x0300"),
    ("0x10de", "0x0302"),
    ("0x1002", "0x0380"),
    ("0x1002", "0x1200"),
];

/// One physical core and its online hardware threads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Core {
    pub node: u32,
    pub threads: CpuSet,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Topology {
    pub cores: Vec<Core>,
    /// The NUMA node of each GPU, or `None` when the firmware does not say.
    pub gpu_nodes: Vec<Option<u32>>,
    /// CPUs that GPU interrupts or threads of GPU processes are tied to.
    pub pinned: CpuSet,
    /// CPUs the administrator took away from the scheduler (`isolcpus`).
    pub isolated: CpuSet,
    /// CPUs the pool's parent cgroup may use.
    pub allowed: CpuSet,
    /// GPU interrupts and threads free to run anywhere on a node or wider.
    pub floating: usize,
    /// Processes whose open files could not be read, so GPU use is unknown.
    pub unreadable_processes: usize,
    pub memory_total: u64,
    pub memory_available: u64,
}

/// Reads a [`Topology`] from `/sys` and `/proc` below `root`.
#[derive(Clone, Debug)]
pub struct Discovery {
    pub root: PathBuf,
    pub irq_drivers: Vec<String>,
}

impl Default for Discovery {
    fn default() -> Self {
        Self {
            root: "/".into(),
            irq_drivers: DEFAULT_IRQ_DRIVERS.map(String::from).into(),
        }
    }
}

impl Discovery {
    pub fn read(&self) -> io::Result<Topology> {
        let cpu_dir = self.root.join("sys/devices/system/cpu");
        let online = parse_cpus(&read(&cpu_dir.join("online"))?)?;
        if online.is_empty() {
            return Err(invalid("no online CPUs"));
        }
        let nodes = self.nodes(&online)?;
        let (memory_total, memory_available) = self.memory()?;
        let mut topology = Topology {
            cores: cores(&cpu_dir, &online, &nodes)?,
            gpu_nodes: self.gpu_nodes()?,
            // Absent on kernels built without CPU isolation.
            isolated: optional(&cpu_dir.join("isolated"))?
                .map_or(Ok(CpuSet::new()), |list| parse_cpus(&list))?,
            allowed: online.clone(),
            memory_total,
            memory_available,
            ..Topology::default()
        };
        let mut seen = Affinities {
            online: &online,
            nodes: &nodes,
            topology: &mut topology,
        };
        self.interrupts(&mut seen)?;
        self.gpu_processes(&mut seen)?;
        Ok(topology)
    }

    /// CPUs of each NUMA node. Without NUMA support everything is node 0.
    fn nodes(&self, online: &CpuSet) -> io::Result<Vec<(u32, CpuSet)>> {
        let mut nodes = Vec::new();
        for path in list(&self.root.join("sys/devices/system/node"))? {
            if let Some(node) = numbered(&path, "node") {
                let cpus = parse_cpus(&read(&path.join("cpulist"))?)?;
                // A node can hold only memory.
                if !cpus.is_empty() {
                    nodes.push((node, cpus));
                }
            }
        }
        if nodes.is_empty() {
            nodes.push((0, online.clone()));
        }
        Ok(nodes)
    }

    fn gpu_nodes(&self) -> io::Result<Vec<Option<u32>>> {
        let mut gpus = Vec::new();
        for device in list(&self.root.join("sys/bus/pci/devices"))? {
            let vendor = read(&device.join("vendor"))?;
            let class = read(&device.join("class"))?;
            if GPU_PCI_IDS
                .iter()
                .any(|(v, c)| vendor.trim() == *v && class.starts_with(c))
            {
                // The kernel reports -1 when the firmware gives no node.
                let node = optional(&device.join("numa_node"))?;
                gpus.push(node.and_then(|node| node.trim().parse().ok()));
            }
        }
        Ok(gpus)
    }

    fn interrupts(&self, seen: &mut Affinities) -> io::Result<()> {
        let Some(table) = optional(&self.root.join("proc/interrupts"))? else {
            return Ok(());
        };
        for line in table.lines() {
            let Some((irq, rest)) = line.split_once(':') else {
                continue;
            };
            let Ok(irq) = irq.trim().parse::<u32>() else {
                continue; // Per-CPU counters such as NMI and IPI0.
            };
            let is_gpu = rest
                .split([' ', ',', '\t'])
                .any(|word| self.irq_drivers.iter().any(|name| word.starts_with(name)));
            if !is_gpu {
                continue;
            }
            let dir = self.root.join(format!("proc/irq/{irq}"));
            // The driver may have released the interrupt since the table was read.
            let Some(mask) = optional(&dir.join("smp_affinity_list"))? else {
                continue;
            };
            if !seen.add(&mask)? {
                // Free to move, but this is the CPU that serves it now.
                if let Some(cpu) = optional(&dir.join("effective_affinity_list"))? {
                    let cpus = parse_cpus(&cpu)?;
                    seen.topology.pinned.extend(cpus);
                }
            }
        }
        Ok(())
    }

    /// Threads of every process that holds a GPU open: the training ranks with
    /// their NCCL proxies and data loaders.
    fn gpu_processes(&self, seen: &mut Affinities) -> io::Result<()> {
        for process in list(&self.root.join("proc"))? {
            if numbered(&process, "").is_none() {
                continue;
            }
            // Processes and threads may exit at any point during the scan.
            let uses_gpu = match fs::read_dir(process.join("fd")) {
                Ok(files) => files
                    .flatten()
                    .any(|file| fs::read_link(file.path()).is_ok_and(|path| is_gpu_device(&path))),
                Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
                    seen.topology.unreadable_processes += 1;
                    false
                }
                Err(_) => false,
            };
            if !uses_gpu {
                continue;
            }
            for thread in fs::read_dir(process.join("task")).into_iter().flatten() {
                let Ok(status) = thread.and_then(|t| fs::read_to_string(t.path().join("status")))
                else {
                    continue;
                };
                if let Some(mask) = field(&status, "Cpus_allowed_list:") {
                    seen.add(mask)?;
                }
            }
        }
        Ok(())
    }

    fn memory(&self) -> io::Result<(u64, u64)> {
        let path = self.root.join("proc/meminfo");
        let info = read(&path)?;
        let bytes = |key| {
            field(&info, key)
                .and_then(|value| value.strip_suffix("kB")?.trim().parse::<u64>().ok())
                .and_then(|kib| kib.checked_mul(1024))
                .ok_or_else(|| invalid(format!("{}: no {key}", path.display())))
        };
        Ok((bytes("MemTotal:")?, bytes("MemAvailable:")?))
    }
}

struct Affinities<'a> {
    online: &'a CpuSet,
    nodes: &'a [(u32, CpuSet)],
    topology: &'a mut Topology,
}

impl Affinities<'_> {
    /// Records one affinity mask and returns whether it is pinned. A mask of a
    /// whole node or more does not say which cores matter, and reserving it
    /// would leave nothing.
    fn add(&mut self, mask: &str) -> io::Result<bool> {
        let cpus: CpuSet = &parse_cpus(mask)? & self.online;
        let pinned = self
            .nodes
            .iter()
            .any(|(_, node)| cpus.len() < node.len() && cpus.is_subset(node));
        if pinned {
            self.topology.pinned.extend(cpus);
        } else {
            self.topology.floating += 1;
        }
        Ok(pinned)
    }
}

fn cores(cpu_dir: &Path, online: &CpuSet, nodes: &[(u32, CpuSet)]) -> io::Result<Vec<Core>> {
    let mut seen = CpuSet::new();
    let mut cores = Vec::new();
    for &cpu in online {
        if seen.contains(&cpu) {
            continue;
        }
        let siblings = cpu_dir.join(format!("cpu{cpu}/topology/thread_siblings_list"));
        let mut threads = optional(&siblings)?
            .map_or(Ok(CpuSet::new()), |list| parse_cpus(&list))?
            .into_iter()
            .filter(|cpu| online.contains(cpu) && !seen.contains(cpu))
            .collect::<CpuSet>();
        threads.insert(cpu);
        seen.extend(&threads);
        let node = nodes.iter().find(|(_, cpus)| cpus.contains(&cpu));
        cores.push(Core {
            node: node.map_or(0, |(node, _)| *node),
            threads,
        });
    }
    Ok(cores)
}

fn is_gpu_device(path: &Path) -> bool {
    let Some(name) = path.strip_prefix("/dev").ok().and_then(Path::to_str) else {
        return false;
    };
    name == "kfd"
        || name
            .strip_prefix("nvidia")
            .is_some_and(|index| index.parse::<u32>().is_ok())
}

fn numbered(path: &Path, prefix: &str) -> Option<u32> {
    path.file_name()?
        .to_str()?
        .strip_prefix(prefix)?
        .parse()
        .ok()
}

pub(crate) fn field<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    text.lines()
        .find_map(|line| line.strip_prefix(key))
        .map(str::trim)
}

fn optional(path: &Path) -> io::Result<Option<String>> {
    match read(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        result => result.map(Some),
    }
}

/// Entries of a directory in a stable order. A missing directory is empty.
fn list(path: &Path) -> io::Result<Vec<PathBuf>> {
    let entries = match fs::read_dir(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        result => result.map_err(|error| crate::in_file(path, error))?,
    };
    let mut paths = entries
        .map(|entry| Ok(entry?.path()))
        .collect::<io::Result<Vec<_>>>()?;
    paths.sort();
    Ok(paths)
}

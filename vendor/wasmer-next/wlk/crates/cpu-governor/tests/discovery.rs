//! Discovery from fixture directories shaped like an 8xH100 server. No GPU was
//! available, so these files follow the kernel's formats, not a capture.
#![cfg(unix)]

mod common;

use common::{device, machine, memory, put};
use std::{fs, os::unix::fs::symlink, path::Path};
use wlk_cpu_governor::{Discovery, Policy, Share, format_cpus, parse_cpus, plan};

fn discovery(root: &Path) -> Discovery {
    Discovery {
        root: root.into(),
        ..Discovery::default()
    }
}

fn interrupt(root: &Path, irq: u32, allowed: &str, effective: &str) {
    put(root, &format!("proc/irq/{irq}/smp_affinity_list"), allowed);
    put(
        root,
        &format!("proc/irq/{irq}/effective_affinity_list"),
        effective,
    );
}

fn process(root: &Path, pid: u32, device: &str, masks: &[&str]) {
    let dir = root.join(format!("proc/{pid}"));
    fs::create_dir_all(dir.join("fd")).unwrap();
    symlink("/dev/null", dir.join("fd/0")).unwrap();
    symlink(device, dir.join("fd/9")).unwrap();
    for (i, mask) in masks.iter().enumerate() {
        put(
            root,
            &format!("proc/{pid}/task/{}/status", pid as usize + i),
            &format!("Name:\tpt_worker\nCpus_allowed:\tff\nCpus_allowed_list:\t{mask}\n"),
        );
    }
}

fn h100_server(root: &Path) {
    machine(root, 2, 56);
    for gpu in 0..8 {
        let node = if gpu < 4 { "0" } else { "1" };
        device(
            root,
            &format!("0000:{gpu}a:00.0"),
            "0x10de",
            "0x030200",
            node,
        );
    }
    // An NVSwitch bridge, the management display and an InfiniBand card.
    device(root, "0000:90:00.0", "0x10de", "0x068000", "1");
    device(root, "0000:91:00.0", "0x1a03", "0x030000", "0");
    device(root, "0000:92:00.0", "0x15b3", "0x020700", "0");
    put(
        root,
        "proc/interrupts",
        "            CPU0       CPU1\n\
         \x20 24:          0          7   PCI-MSI 1048576-edge      nvme0q0\n\
         \x20180:        991          0   PCI-MSI 9961472-edge      nvidia\n\
         \x20181:          0         12   PCI-MSI 9961473-edge      nvidia\n\
         \x20200:          3          4   PCI-MSI 1234567-edge      mlx5_comp0@pci:0000:92:00.0\n\
         \x20NMI:          1          1   Non-maskable interrupts\n",
    );
    interrupt(root, 24, "3", "3");
    interrupt(root, 180, "20", "20"); // Pinned by the administrator.
    interrupt(root, 181, "0-223", "70"); // Free, served by CPU 70 now.
    interrupt(root, 200, "5", "5");
}

#[test]
fn finds_gpus_and_their_interrupts() {
    let dir = tempfile::tempdir().unwrap();
    h100_server(dir.path());
    let topology = discovery(dir.path()).read().unwrap();
    assert_eq!(topology.cores.len(), 112);
    assert_eq!(topology.cores[60].node, 1);
    assert_eq!(format_cpus(&topology.cores[60].threads), "60,172");
    assert_eq!(topology.gpu_nodes, [[Some(0); 4], [Some(1); 4]].concat());
    assert_eq!(format_cpus(&topology.pinned), "20,70");
    assert_eq!(topology.floating, 1);
    assert_eq!(topology.memory_total, 2048 << 30);

    let plan = plan(&topology, &Policy::default(), Share::FULL, Share::FULL, 0);
    let must_keep = parse_cpus("20,70,132,182").unwrap();
    assert!(must_keep.is_subset(&plan.reserved), "with their siblings");
    assert_eq!(plan.reserved.len(), 2 * (8 * 2 + 2));
    assert_eq!(plan.worlds, 188);
}

#[test]
fn network_interrupts_are_protected_on_request() {
    let dir = tempfile::tempdir().unwrap();
    h100_server(dir.path());
    let mut discovery = discovery(dir.path());
    discovery.irq_drivers.push("mlx5".into());
    assert_eq!(format_cpus(&discovery.read().unwrap().pinned), "5,20,70");
}

#[test]
fn threads_of_gpu_processes_count_only_when_pinned() {
    let dir = tempfile::tempdir().unwrap();
    h100_server(dir.path());
    // A rank: a pinned loop, an NCCL proxy free on node 0, a free loader.
    let node0 = "0-55,112-167";
    process(dir.path(), 4000, "/dev/nvidia3", &["30-31", node0, "0-223"]);
    process(dir.path(), 5000, "/dev/null", &["40"]);
    process(dir.path(), 6000, "/dev/nvidiactl", &["41"]);
    process(dir.path(), 7000, "/dev/kfd", &["42"]);
    let topology = discovery(dir.path()).read().unwrap();
    assert_eq!(format_cpus(&topology.pinned), "20,30-31,42,70");
    assert_eq!(topology.floating, 3);
}

#[test]
fn offline_and_isolated_cpus() {
    let dir = tempfile::tempdir().unwrap();
    machine(dir.path(), 1, 4);
    // CPU 5, the sibling of 1, is offline: Linux removes its topology.
    put(dir.path(), "sys/devices/system/cpu/online", "0-4,6-7\n");
    put(dir.path(), "sys/devices/system/cpu/isolated", "2\n");
    fs::remove_dir_all(dir.path().join("sys/devices/system/cpu/cpu5")).unwrap();
    let topology = discovery(dir.path()).read().unwrap();
    assert_eq!(format_cpus(&topology.cores[1].threads), "1");
    let policy = Policy {
        system_cores: 1,
        ..Policy::default()
    };
    let plan = plan(&topology, &policy, Share::FULL, Share::FULL, 0);
    assert_eq!(format_cpus(&plan.reserved), "0,2,4,6");
    assert_eq!(format_cpus(&plan.cpus), "1,3,7");
}

#[test]
fn a_bare_machine_without_numa_pci_or_topology_files() {
    let dir = tempfile::tempdir().unwrap();
    put(dir.path(), "sys/devices/system/cpu/online", "0-3\n");
    memory(dir.path(), 1 << 20, 1 << 19);
    let topology = discovery(dir.path()).read().unwrap();
    assert_eq!(topology.cores.len(), 4);
    assert!(topology.gpu_nodes.is_empty() && topology.pinned.is_empty());
}

#[test]
fn unknown_numa_node_and_damaged_files() {
    let dir = tempfile::tempdir().unwrap();
    machine(dir.path(), 1, 4);
    device(dir.path(), "0000:01:00.0", "0x10de", "0x030200", "-1");
    let found = discovery(dir.path());
    assert_eq!(found.read().unwrap().gpu_nodes, [None]);
    put(dir.path(), "proc/meminfo", "MemTotal: 1 kB\n");
    let error = found.read().unwrap_err().to_string();
    assert!(error.contains("MemAvailable"), "{error}");
    put(dir.path(), "sys/devices/system/cpu/online", "\n");
    assert!(found.read().is_err());
}

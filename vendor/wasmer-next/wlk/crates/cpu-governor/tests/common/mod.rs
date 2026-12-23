//! A fake `/sys`, `/proc` and cgroup tree.

use std::{fs, path::Path};

pub fn put(root: &Path, file: &str, text: &str) {
    let path = root.join(file);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// CPU numbering of a two-socket x86 server: siblings are `total` apart.
pub fn machine(root: &Path, nodes: u32, cores: u32) {
    let total = nodes * cores;
    let cpu = "sys/devices/system/cpu";
    put(
        root,
        &format!("{cpu}/online"),
        &format!("0-{}\n", 2 * total - 1),
    );
    put(root, &format!("{cpu}/isolated"), "\n");
    for id in 0..2 * total {
        let core = id % total;
        put(
            root,
            &format!("{cpu}/cpu{id}/topology/thread_siblings_list"),
            &format!("{core},{}\n", core + total),
        );
    }
    for node in 0..nodes {
        let (first, last) = (node * cores, (node + 1) * cores - 1);
        put(
            root,
            &format!("sys/devices/system/node/node{node}/cpulist"),
            &format!("{first}-{last},{}-{}\n", first + total, last + total),
        );
    }
    memory(root, 2048 << 20, 1536 << 20);
}

pub fn memory(root: &Path, total_kib: u64, available_kib: u64) {
    put(
        root,
        "proc/meminfo",
        &format!(
            "MemTotal:       {total_kib} kB\nMemFree:  1 kB\nMemAvailable:   {available_kib} kB\n"
        ),
    );
}

#[allow(dead_code)]
pub fn device(root: &Path, address: &str, vendor: &str, class: &str, node: &str) {
    let dir = format!("sys/bus/pci/devices/{address}");
    put(root, &format!("{dir}/vendor"), &format!("{vendor}\n"));
    put(root, &format!("{dir}/class"), &format!("{class}\n"));
    put(root, &format!("{dir}/numa_node"), &format!("{node}\n"));
}

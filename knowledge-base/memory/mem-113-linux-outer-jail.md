# SEC-22 · Linux outer jail for the worker process

A Linux worker can lock itself down before it runs any guest: no new privileges, Landlock limits on files, and a system call allow list that ends the process on anything else. It needs no root. The Wasm sandbox stays the first wall and this is the second.

[Measured results](../../records/SEC-22/02-experiment-and-benchmark.json). On Debian 6.1 guests, 49 escape attempts on ARM64 and 51 on x86-64 were blocked as root and as uid 65534. Jailed and unjailed runs of the JIT, cache, file, copy-on-write and Python worker workloads returned the same SHA-256 digests. Applying the jail took about 0.2 ms.

Traps found while building it:

- The jail must be applied while the process has one thread. Landlock only covers the calling thread and its later children.
- glibc tries `clone3` first. BPF cannot read its flags, so the filter answers `ENOSYS` and glibc falls back to `clone`, whose flags can be checked.
- Keep `/proc/self` readable. Without `/proc/self/pagemap` the dirty-page rewind silently falls back to a full copy.
- Landlock ABI 2 (kernel 6.1) cannot restrict `truncate` or TCP ports. The filter covers truncate by path and all sockets instead. TCP port rules and scoping need ABI 4 and 6 and are untested.
- A jailed worker cannot delete its own scratch directory, only the files in it. The launcher must remove the directory.
- The jail is permanent for the process, so every comparison needs fresh processes.

Against other jails on the same probes: bubblewrap stopped 30 of 49 attempts and firejail 30 of 49, against 49 of 49 here. Startup cost was about 0.22 ms here, 0.9 ms for bubblewrap and 38 ms for firejail. Namespace jails still do two things this one does not: they hide file metadata and give the worker its own process view.

More traps, from running other jails:

- bubblewrap cannot start on an initramfs root (`pivot_root: Invalid argument`), and a chroot may not create user namespaces. Switch to a real tmpfs root first.
- With no jail, or a weak one, some probes succeed and wreck the test: they unmount `/proc`, kill the runner, or freeze their own sandbox. Resolve paths before the first probe and give every probe a time limit.
- A jail that fails to start makes every probe "fail", which looks like a perfect score. Check that a do-nothing launch works before counting.

Not shown yet: that this is better than nsjail, minijail, the Firecracker jailer or gVisor. The timings came from a heavily loaded host.

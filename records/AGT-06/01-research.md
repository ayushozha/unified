# AGT-06 · Reopen the same workspace in another process

## Current behavior

Main 81d8d91 already imports the vendored runtime from c460f4a6c5. It exposes `Machine::set_root_upper_host_dir` and `set_root_upper` in `vendor/wasmer-next/lib/wasix/runtime/src/lib.rs`. The package stays read-only, changed files copy up, and the overlay records deletions and opaque directories. `tests/machine.rs::root_upper` tests recreation with two machines in one process and the limits around mounts. `wlk-vfs-overlay` also has a reconstruction test. The AGT-06 row still names persistence of the upper across restarts as outstanding. No separate production or integration ref exists. This local change follows 38c6b55.

I checked the SDK and runtime, both crate indexes, the long-horizon chapter, the capability register, the VFS and overlay tests and the private repository history. The related PRs #4, #8 and #9 cover compiler selection, checkpoint images and an engine inode VFS. The reviews on #8 and #9 distinguish identity, backing contents, quotas, handles and metadata. None of those PRs verifies a fresh host process reattaching its packaged WASIX workspace. The targeted Linear search returned no matching ticket.

## Scope and references

Use the existing host layer and package loader. Check the upper in another operating system process, with a different control directory for isolation. The [Linux overlay documentation](https://docs.kernel.org/filesystems/overlayfs.html) describes copy-up and deletion markers. A missing name should stay missing when the lower package is mounted again. The trusted private upper should only contain guest changes. Keep temporary submounts separate.

Use an intact, committed and closed SQLite database as a binary fixture. See [SQLite's backup guidance](https://www.sqlite.org/backup.html) for the distinct case of a database with active connections. Do not claim crash-consistent live database backup, open file migration, arbitrary concurrent writers or power-loss recovery here.

## Verification plan

Write through the real runtime file layer. Restart in a separate process with the same private directory and the read-only package. Check guest-readable edits and deletions, isolation, a clean temporary mount and the database contents independently. Check missing or invalid storage and unsupported late replacement. Compare a fresh mount with reopening saved state in separate process runs. Report process boundaries, timing scope and memory accounting.

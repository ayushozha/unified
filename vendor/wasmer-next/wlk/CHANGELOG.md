# Changelog

## **Unreleased**

## 0.0.2 - 11/12/2026

### Added

  - `wlk-vnet`: views of a namespace (`Net::view`), which share its ports, loopback
    and routes but send outbound traffic to a backend of their own; `PendingStream`,
    a connection that is still connecting until the embedder completes it; and
    `is_closed`, `peer_closed` and `reset` on in-memory streams.
  - `wlk-vnet`: a DNS backend can refuse a question (`REFUSED`).

These are needed by the SDK networking in Wasmer 8.0.0-alpha.1.


## 0.0.1 - 10/12/2026

First release of the Wasmer Lightweight Kernel crates on crates.io: the
engine-independent WASIX kernel (`wlk-kernel`), its ABI and syscall interfaces
(`wlk-abi`, `wlk-syscalls`, `wlk-wait`, `wlk-pages`), host services (`wlk-host`),
the VFS and its drivers (`wlk-vfs*`), socket-level networking and its backends
(`wlk-vnet*`), browser stdio (`wlk-stdio-web`) and the tracing layer
(`wlk-trace`). `wlk-record`, `wlk-policy` and `wlk-checkpoint` are placeholders
without an API yet. The API is unstable while the version is 0.0.x.


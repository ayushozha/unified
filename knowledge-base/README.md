# Unified Execution Infrastructure — Knowledge Base & Agent Memory

**Agents: read this directory before modifying any file in `vendor/` or `benchmarks/`.**

Agent memory in `ayushozha/unified` is structured in **three layers** so context stays sharp, fast to read, and impossible to lose across sessions:

1. **Layer 1 — Root Boot Rules (`../AGENTS.md` / `../CLAUDE.md`):** Upstream isolation (`ayushozha/unified` only), dated worktree + 1-subfeature-per-PR rule, granular commits, and the 5-Gate Lifecycle.
2. **Layer 2 — Active Memory Cards (`memory/MEMORY.md` + `memory/mem-*.md`):** Concise one-fact cards capturing hard-won engine invariants, kernel limits, MMU quirks, and failure traps verified on real hardware.
3. **Layer 3 — Deep Reference, Domain Chapters, Data Register & Generated Index (`this folder`):**
   - **[conventions.md](conventions.md):** How Rust runtime code, benchmarks, and commits are written here.
   - **[data-contracts.md](data-contracts.md):** Exact JSON and Markdown data schemas required for every sub-feature in `../records/<ID>/`.
   - **[repo-gap-audit.md](repo-gap-audit.md)** & **[data/capabilities.json](data/capabilities.json):** Live 5-status audit of all **273 capabilities** and **18 benchmark suites**.
   - **[blast-radius-and-edge-cases.md](blast-radius-and-edge-cases.md):** Living register of every fragile boundary, blast-radius coupling, and open runtime gap.
   - **[index/crates.md](index/crates.md):** Auto-generated map of every crate, file, line count, and function hazard flag (`unsafe`, `mmap/mach_vm`, `panics`, `locks`, `syscalls`, `globals`, `tables`) across `vendor/wasmer-engine` and `vendor/wasmer-next`.
   - **[CHANGELOG.md](CHANGELOG.md):** Chronological log of every merged sub-feature PR, commit range, measured benchmark delta, and status change.

---

## Read-Before-Acting Sequence

Before starting work on any sub-feature `<ID>`:

1. Read `../AGENTS.md`, `conventions.md`, and `memory/MEMORY.md`.
2. Check `<ID>` in `data/capabilities.json` and `repo-gap-audit.md`.
3. Read the matching domain chapter in `domains/` (table below).
4. Inspect `index/<crate>/README.md` for every crate you will touch, then read the actual source files.
5. Check `blast-radius-and-edge-cases.md` for couplings in your target area.
6. Write `../records/<ID>/01-research.md` and commit it **before** editing engine code.

---

## Domain Chapters (`domains/`)

| Chapter | Capability Sections Covered | Key Crates Mapped |
| --- | --- | --- |
| [01-core-engine.md](domains/01-core-engine.md) | Sec 1 (`ENG-01..22`) | `wasmer-engine`, `wasmer-vm`, `wasmer-compiler*`, `wasmer-types`, `wasmer-cache`, `wasmer-middlewares` |
| [02-checkpointing-and-cow.md](domains/02-checkpointing-and-cow.md) | Sec 2 (`CHK-01..26`) | `wasmer-vm` (`LinearMemory`, `StoreObjects`, `VMInstance`), `wlk-checkpoint`, `wlk-pages`, `wasix/exec` (`base.rs`, `memory_image.rs`, `pagemap.rs`, `fork.rs`, `dynamic.rs`) |
| [03-languages-and-packages.md](domains/03-languages-and-packages.md) | Sec 3 (`LNG-01..25`) | `wasmer-package`, `wlk-vfs-package`, `wasix/exec` (`abi.rs`, `dynamic.rs`), WASIX wheel/Anybuild fixtures |
| [04-determinism-vfs-vnet.md](domains/04-determinism-vfs-vnet.md) | Sec 4 (`DET-01..12`) | `wlk-vfs*` (`vfs-mem`, `vfs-overlay`), `wlk-vnet*` (`vnet-switch`), `wlk-record`, `wlk-trace` |
| [05-parallel-and-distributed.md](domains/05-parallel-and-distributed.md) | Sec 5 (`PAR-01..15`) | Worker pools, shared-memory ring/Arrow transport, work-stealing & NUMA schedulers |
| [06-rl-and-post-training.md](domains/06-rl-and-post-training.md) | Sec 6 (`RL-01..28`) | `benchmarks/omniworld`, `benchmarks/rl-bench`, `benchmarks/forge-1m`, `PPO`, `GRPO`, `Tree-GRPO`, split-memory verifiers |
| [07-long-horizon-agents.md](domains/07-long-horizon-agents.md) | Sec 7 (`AGT-01..25`) | Scale-to-zero hibernation, HTTP cassette/idempotency proxy, zero-secret credential broker, MCP |
| [08-realtime-and-finance.md](domains/08-realtime-and-finance.md) | Sec 8–9 (`RT-01..15`, `FIN-01..15`) | Tail-latency governors, preallocated arenas, market-replay & backtesting sandboxes |
| [09-security-and-isolation.md](domains/09-security-and-isolation.md) | Sec 10 (`SEC-01..23`) | `Store::interrupter()`, `wlk-policy`, memory/FD caps, anti-reward-hacking, `seccomp`/Landlock outer jails |
| [10-sdks-integrations-tracks-bc.md](domains/10-sdks-integrations-tracks-bc.md) | Sec 11–13 & 18–20 (`SDK`, `INT`, `INF`, `APP`, `WEB`, `ACC`) | Python/Rust/JS SDKs, `SandboxFusion`/`veRL`/`TRL`/`OpenEnv`/`Monty` shims, Track B `InstaBoot`, Track C Web Time-Machine, GPU bridge |

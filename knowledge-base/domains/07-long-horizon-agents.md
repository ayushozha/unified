# Domain 07 — Long-Horizon Agents & Durable Computing (`AGT-01..25`)

## 1. Read First
- `SPECIFICATION.md` (Section 7 + additions `AGT-21..25`)
- `vendor/wasmer-next/wlk/crates/record/` & `policy/`

## 2. Core Invariants
- **External Side Effects Cannot Be Rewound (`AGT-16..18`, `AGT-22`):** Memory/VFS/SQLite checkpoints only rewind internal sandbox state. Outbound HTTP/API calls must pass through the host **Idempotency & Cassette Proxy** (`AGT-22`), tagging irreversible actions and recording responses so crash recovery never double-charges or double-emails.
- **Zero Raw Secrets in Guest Memory (`AGT-25`):** Never inject raw customer API keys into guest `os.environ`; inject auth headers at the host egress proxy after `wlk-policy` checks.
- **Scale-to-Zero Hibernation (`AGT-21`):** Idle long-horizon agents must unmap physical RAM (`0 MB` idle RSS) and wake from NVMe/object-store CoW pages in `<10 ms`.

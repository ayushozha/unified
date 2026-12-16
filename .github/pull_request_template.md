## Sub-Feature Summary
- **Capability / Sub-Feature ID:** `e.g., CHK-02`
- **Specification Section:** `e.g., Section 2 — Checkpointing & Time-Travel Engine`
- **Status Transition:** `e.g., Partially Implemented -> Validated`
- **Record Directory:** `records/<ID>/`

## 1. Research & Baseline Gap (`records/<ID>/01-research.md`)
- **What existed before:**
- **Why it was insufficient:**
- **Minimal change made:**

## 2. Measured Experiment & Benchmark (`records/<ID>/02-experiment-and-benchmark.json`)
| Metric | Baseline (`main`) | This PR | Delta |
| --- | --- | --- | --- |
| Latency (`p50` / `p99`) | | | |
| Throughput | | | |
| Physical Memory (`phys_footprint` / `RSS`) | | | |
| Correctness / SHA-256 Parity | | | |

**Reproduce with:**
```bash
# exact command
```

## 3. Blast-Radius Evaluation (`records/<ID>/03-blast-radius.md`)
- [ ] **1. Memory / MMU & Leak Safety:** Checked
- [ ] **2. Determinism & Cross-Branch Isolation:** Checked
- [ ] **3. Security & Sandbox Escape Surface:** Checked
- [ ] **4. Cross-Platform (`macOS arm64` / `Linux x86_64` / `Linux arm64`):** Checked
- [ ] **5. Compiler Tiers (`Cranelift` / `LLVM` / `Singlepass`):** Checked
- [ ] **6. Public API / C-API / WASIX ABI Stability:** Checked
- [ ] **7. Hot-Path Regression Suite:** Checked
- [ ] **8. Clean 1-Click Revert Verified (`git revert -m 1`):** Checked

## 4. Agent Memory & Index Sync
- [ ] `python3 tools/gen_index.py` executed cleanly
- [ ] `knowledge-base/data/capabilities.json` & `knowledge-base/repo-gap-audit.md` updated
- [ ] `knowledge-base/blast-radius-and-edge-cases.md` & `knowledge-base/memory/` updated with new invariants
- [ ] `knowledge-base/CHANGELOG.md` updated
- [ ] `python3 tools/verify_pr_gates.py <ID>` exited `0`

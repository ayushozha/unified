# CHK-17 · Switch-wide network checkpoints

The switch captured both guest and direct-client traffic together. Every one of 40,965 restores delivered two TCP payloads and two UDP messages in the expected order. Independent digests matched all five fresh-send trials.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Weak ownership preserves port reuse. Account for direct datagrams, quoted errors and both TCP directions against the remaining shared budget. Fixed metadata is outside the charge. | Tested one byte below and exactly at the queue charge. One image held 1,596 charged bytes. Median live footprint and RSS were 3,260,800 and 8,241,152 bytes for sends, 3,277,184 and 8,290,304 for restore. |
| Determinism and branch isolation | Port identity, TCP peer lifetime, UDP attachment generation, error subscriptions, bindings and namespace identities are checked before restore. Wakeups follow installation. | Three successive restores distinguished two TCP senders and their UDP sources. Replacing an attachment at the same address preserved the other queue and returned ESTALE without an extra wake. |
| Security and escape surface | Only a paused, identified switch can rewind these queues. External TCP transports outside the registered links are rejected. No addresses or serialized state arrive from a file. | Unaccepted connections returned EBUSY. Missing peers, foreign owners and reattached endpoints failed. Holding a snapshot did not keep a source address reserved. |
| Cross platform parity | Portable queue logic. Darwin counters are specific to the benchmark. | 276 cases passed on both macOS arm64 and Linux x86-64. Both crates also checked for wasm32-unknown-unknown. Linux arm64 was not run. |
| Compiler tier compatibility | The WLK crates remain engine-free. These operations copy socket state only. | All 22 workspace packages passed the boundary check. |
| Api and abi stability | The Rust API adds a switch-level checkpoint. No WASIX, C or host network interfaces were changed. | The CHK-17a driver retained its original digest. Public and internal documentation builds passed with warnings denied after replacing two private links. |
| Hot path latency impact | The switch adds a weak reference to each direct link and a version per attachment. No snapshot work runs during normal transfers. | Fresh traffic measured 3,167 ns median and 5,583 ns p99. Restore measured 3,125 ns median and 4,250 ns p99. Both include the guest reads. Median capture was 11,250 ns. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- 254 network tests passed.
- 22 switch tests passed, including direct TCP, IPv6 UDP, queue budgets, wakeups and stale attachments.
- The isolated Linux guest passed all 254 network and 22 switch tests.
- Four focused kernel tests passed including mixed traffic and two restores on the 1,024-kernel ring. Four performance drivers were opt-in.
- Mixed guest and direct traffic matched every payload and charge across 40,965 restores.
- The WebAssembly cross-check succeeded.
- Nightly checked the kernel including tests.
- Network and switch lint passed.
- Kernel lint passed.
- The namespace-only trial retained its prior SHA-256 digest in both modes.
- The public network documentation passed strict checks.
- The internal network documentation passed strict checks.

The contract is for in-flight TCP and UDP data on paused virtual connections with fixed topology and configuration. This process-local image does not recreate closed endpoints, persist the switch to disk or rewind elapsed timer deadlines. Multi-machine pause and state management are tracked under CHK-18.

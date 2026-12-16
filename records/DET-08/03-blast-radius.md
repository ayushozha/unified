# DET-08 · Virtual TCP and UDP capture and playback

Five fresh processes each replayed 8,193 mixed TCP and UDP exchanges. Across all 163,860 operations, playback matched the independently computed payload digest and made no live socket calls.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | The file and immutable decoded index coexist during playback. Data bytes borrow the tape. Controls are bounded separately and decoded on demand. | Median live capture used 4637056 bytes of physical footprint and 9043968 RSS. Replay used 13713816 and 15220736 bytes respectively. Limit both event count and tape size. |
| Determinism and branch isolation | A channel includes the transport and a stable ID. Request capacity, timestamp and control bytes participate in the match. Every recording used the same serialized bytes. | Tested mismatches, partial reads, repeated peeks, empty datagrams, source addresses, shutdown, EOF, EAGAIN and independent branch cursors. |
| Security and escape surface | Tapes contain plaintext. Playback has no live socket handle. Lengths, error codes, control messages and the file digest are checked before use. | A discarded TCP read left the caller's sentinel unchanged both ways and the old bytes were absent from the recording. Malformed data with a recomputed checksum failed validation. |
| Cross platform parity | Address encoding preserves IPv6 scope and flow information. Only the measurement code depends on Darwin accounting. | 18 recorder tests passed on macOS arm64 and x86-64 Linux. Linux arm64 was not run. |
| Compiler tier compatibility | Feature-gated Rust library code with no compiler hooks or execution-engine imports. | The dependency boundary scan passed for all 22 workspace packages. |
| Api and abi stability | The new event follows the previous variants. The feature is disabled by default. No change to socket dispatch or the guest ABI. | The default recorder has no normal dependency on wlk-vnet. The callback tape retained its original digest across five runs. |
| Hot path latency impact | A step covers four operations. The baseline is live capture and the candidate is playback. There is no default network path overhead. | Live capture measured 583 ns median and 1292 ns p99 per warm step. Replay measured 42 ns and 84 ns, with 3.24 ms median setup. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- 18 recorder, 254 network and 13 switch tests passed on macOS.
- All 18 recorder tests passed on x86-64 Linux.
- Three kernel regressions passed, including 1,024 connected kernels. Four measurements are opt-in.
- Five identical captures and fresh independent playback with zero live operations.
- Earlier DET-11 callback records retained the exact file digest.
- All 11 recorder tests passed without network support.
- Network support remains optional.
- Nightly checked the recorder and kernel including tests.
- Recorder, virtual network and switch lint passed.
- Kernel benchmark lint passed.
- Public API docs built with warnings denied.

Opt-in socket data recording covers TCP and UDP send, receive and shutdown. Callers own endpoint identities, orderly dispatch and tape confidentiality. Connection setup, packet-level capture, DNS, host-stack replay and syscall-wide scheduling are outside this adapter.

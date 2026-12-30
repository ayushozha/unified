# INT-02i · Reusing Python compilation across checkouts

Local performance work only. The split Python core and pinned adapter suites now pass. No publication or merge approval.

| Area | Exposure | Evidence |
| --- | --- | --- |
| Memory and lifetime | The client holds a runtime, resolved package and compiled modules until the last checkout releases its owner. Idle resources stay open between sessions. | After 16 sessions the median physical footprint across two processes was 760.30 MiB before and 474.44 MiB after. RSS was 1,021.09 and 686.88 MiB. File descriptors went from four to ten and back to four. Weak references to sessions and the shared owner cleared. The process retained memory after close. These short runs cannot establish long-run leak freedom. |
| State isolation | Sharing a mutable interpreter or resolving a different pool after validation would couple unrelated sessions. | Two concurrent checkouts wrote different values to the same guest path and retained independent globals. Later sessions started clean. Tests also closed and reopened the pool during caller-controlled validation, and kept an already admitted numeric session alive through WASIX fallback. |
| Sandbox and effects | The pool shares immutable compilation products. Each checkout creates its own workspace, guest process, tool bindings and recording. A failed callback must still close that sandbox. | The client is offline and the checkout disables guest networking. Public package loading still verifies the pinned digest. Normal command environments retain their own client and effect-ledger route. A cancelled checkout left both an overlapping session and the next checkout usable. |
| Platforms | The runtime changes use existing native SDK and Python primitives. Only the measurement wrapper reads Darwin process counters. | The release wheel and lifecycle tests ran on macOS arm64. Linux x86_64 and Linux arm64 remain untested. |
| Compilers | The compiler choice and engine configuration are unchanged. Pool ownership sets the lifetime of the existing client cache. | The measured wheels used Cranelift. This comparison supplies no LLVM or Singlepass parity result. |
| API and ABI | The supported constructors, checkout parameters, JSON feed format, WASIX ABI and command effect ledger are unchanged. The internal compiled.Session constructor takes the per-checkout owner. | The only in-tree constructor call is compiled.Monty.checkout. The new native class is private. An already admitted checkout remains usable after the pool stops accepting new sessions. |
| Timing | A first checkout still opens the compiler. Locking only serializes creation and retrieval of that client. Each checkout still starts CPython. | For 30 warm checkouts per wheel, complete p50, p95 and p99 fell from 1,228.81, 1,254.52 and 1,286.01 ms to 181.92, 185.32 and 186.40 ms. The first write p95 rose from 622 to 752 µs. Across 150 later feeds per wheel the medians were 237.96 and 237.71 µs. |
| Revert | The change has no migration, persistent package cache or external service state. | A reverse patch check against 2cff8de2 succeeded locally. No remote branch or release was changed. |

## Broader workload checks

The warm pool cut median latency on all 41 WASIX programs compared with main. In the ten-block agent task the median fell from 1,196.60 to 179.31 ms across 24 warm observations per wheel. Fresh-pool medians were 1,244.89 and 1,237.69 ms across 12 observations per wheel. The numeric path had higher p95 on idle (425 to 510 µs) and add_two (1,663 to 1,976 µs including first compilations). Both comparisons were inconclusive.

Across 51 matched cases the pool won six against each of Monty 1.7.0 and 1.8.0b4. All six used the existing numeric backend. Each Monty build still won all 40 matched WASIX Python programs. The additional gc_collect case ran in WASIX and failed on both Monty builds because neither provided the gc module. The three filesystem and seven session tasks were scored separately from those 40 programs.

The JSON audit lists exact report hashes for the separate local matrix. The checkout driver reproduces the six-feed experiment.

## Checks

- Built a native release wheel from each measured revision. The candidate uses SDK source 4a53cb9b.
- Nine lifecycle tests passed on the final candidate, including the temporary package ownership test.
- Nine tests per build passed with FastMCP 3.4.16 and its required pydantic-monty 0.0.17 in a separate environment.
- The original driver checked 64 independent WASIX sessions across two release wheels and two orders. The committed wrapper has the same guest source texts and timing boundaries.
- In the final split rerun, 122 core tests passed on main and 131 passed on 4a53cb9b, including the nine lifecycle tests. The nine separately pinned adapter tests passed again on both wheels. Those are 131 and 140 distinct passes respectively.

An initial isolated-effect subprocess found an older installed wheel. Retests used per-wheel environments. A mixed Monty 1.7.0 and FastMCP environment had one incompatible upstream adapter failure per build, with 130 tests passing on main and 138 on 484d4d64. The pinned FastMCP suite passed separately.

After a non-fast-forward merge use `git revert -m 1 <merge_sha>`.

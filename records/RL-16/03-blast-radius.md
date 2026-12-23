# RL-16 · Blast radius

## What changed

- New crate `lib/sdk/multi-agent` (`wasmer-multi-agent`): a referee and up to 253 agents, each a Python guest in its own sandbox, joined by one virtual switch.
- `wasmer_rl.multi_agent` with `ParallelWorlds` and `CycleWorlds`, after PettingZoo's two APIs, and the native class behind them.
- `Switch::network_with_policy`: `Switch::network` with an admission policy. `Switch::network` now calls it with no policy.
- `net::Network::namespace` in `wasmer-sdk`: a sandbox network that is an existing `Net`. Combining it with `network_rules` is an error, because the second policy would do nothing.
- `Cargo.lock` gains the new in-tree crate and edges to it. No third-party package was added.

The virtual network itself (`wlk-vnet`) and the engine are unchanged.

## Who is affected

Nobody who does not use the new API. Every other sandbox network takes the same path as before.

## Measured cost

Apple M3 Max shared with other builders, load average about 47 to 49 throughout. Three rounds with the arms side by side. The baseline is the same guests and coordinator with their UDP ports published on the host's loopback.

| | Loopback | Switch |
| --- | --- | --- |
| Seeded steps/s, 2 agents | 5,073 | 5,933 |
| Seeded steps/s, 8 agents | 1,377 | 1,671 |
| Seeded steps/s, 64 agents | 176 | 240 |
| Unseeded steps/s, 2 agents | 6,394 | 7,517 |
| Unseeded steps/s, 8 agents | 3,386 | 3,616 |
| Unseeded steps/s, 64 agents | 724 | 808 |
| Message, 2 agents, p50 / p95 / p99 | 24.8 / 43.3 / 58.0 µs | 8.1 / 10.4 / 13.3 µs |
| Message, 8 agents, p50 / p95 / p99 | 24.5 / 42.0 / 45.0 µs | 8.6 / 10.2 / 16.3 µs |
| Message, 64 agents, p50 / p95 / p99 | 24.5 / 27.6 / 31.2 µs | 9.1 / 11.7 / 16.2 µs |
| Footprint / RSS, 64 agents | 2,744 / 2,887 MiB | 2,738 / 2,893 MiB |

The loopback time includes the SDK's port forwarding, which a sandbox needs to be reached there. It is not the cost of a bare loopback socket.

**The cost of a seed.** Agents send one at a time, so a seeded step slows down with the number of agents: at 64 agents it is 3.4 times slower than an unseeded one. Each world also costs about 42 MiB, nearly all of it the Python guest.

## Found while building

- A message of 60,000 nested brackets exhausted the guest's stack inside `json` and killed the referee, so one agent could end the game for all. `Net.receive` now drops such messages (EC-488).
- A step dropped by its caller left replies that the next request would have read as its own. The next reset now restarts those worlds (EC-485).
- In the pinned Python guest, a `connect` with a timeout to a closed port reports success. This is existing behaviour and is not fixed here (EC-489).

## Limits

See EC-480 to EC-489. The main ones: writes on an open TCP connection are not held to a turn, guest clocks are real, and N agents that hang while sending cost up to N deadlines.

## Revert

`git revert -m 1 <merge_sha>`.

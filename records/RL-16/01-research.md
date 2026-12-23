# RL-16 · Research: agents in separate sandboxes on one virtual switch

## Problem

RL-16 asks for cooperating and competing agents. Today the only multi-agent world is `benchmarks/omniworld/omniworld_core.py`: four market entities simulated by one Python object inside one sandbox. The agents share memory, so nothing isolates them, and they do not communicate. The register's gap is "Connect separate agent sandboxes over wlk-vnet-switch".

## What was searched and what exists

Searched with `git grep` for `vnet_switch`, `Switch::new`, `multi-agent`, `PettingZoo`, `AECEnv`, `ParallelEnv` and `allows_transport`, plus `knowledge-base/index/` and the crates under `wlk/crates/` and `lib/sdk/`.

- `wlk/crates/vnet-switch/src/lib.rs`: `Switch::network(address, prefix)` gives a machine its own namespace with one address and no gateway, DNS server or host alias. DET-07 put 1,024 kernels on one switch, CHK-17 and CHK-18 checkpoint it. All of these drive synthetic kernels or bare sockets from Rust. No SDK sandbox can join a switch, and `Switch::network` has no way to install a `NetworkPolicy`.
- `wlk/crates/vnet/src/api.rs::NetworkPolicy`: the admission hook SEC-17a extended with `allows_transport`, `allows_netlink` and `allows_packet`. `udp.rs::send_policy` asks it for **every** datagram, connected or not. `tcp.rs` asks it on bind, listen, connect and accept, but not on each write.
- `wlk/crates/policy/src/scope.rs::ScopePolicy` (SEC-17b, SEC-20a): one digest-bound scope. Its `ports` list applies to every allowed address, so it cannot say "peer A on port 1 and peer B on port 2", and it knows nothing about turns.
- `lib/sdk/native`: `Sandbox` runs WASIX packages, live stdio and a kill that ends a guest that makes no syscalls. `net::Network` offers `host()`, `offline()` and `provider()`. None takes an existing namespace.
- `lib/sdk/rl-python`: the single-agent step API (`World.step`, `gymnasium.py::WorldEnv`). There is no multi-agent class. `World.sandbox` runs one command at a time and has no peers.
- PettingZoo is not installed in any local environment, and this pass may not download it.

## Reference followed

PettingZoo (Farama Foundation), the multi-agent counterpart of Gymnasium that `gymnasium.py` already follows. The parallel API takes a dict of actions and returns five dicts. The agent-environment-cycle (AEC) API steps one agent at a time through `agent_iter()` and `last()`, and an agent that is done is stepped once with `None`.

## Options compared

1. **Route messages through the host coordinator.** Simple and deterministic, but the agents would no longer talk over sockets.
2. **Queue frames inside the switch until released.** Machine peers use vnet's direct socket path, so this would add a queue to every delivery and change vnet's core. Rejected.
3. **Give out the right to send (chosen).** Every datagram already passes the admission hook, and an in-process send is complete when the call returns. If only one agent at a time is admitted, arrival order equals the order of the turns, whatever the host scheduler does.

## Design

- New crate `lib/sdk/multi-agent` (`wasmer-multi-agent`). Each agent, and a referee that owns the shared state, is a separate `Sandbox` with its own `Net` on one `Switch`. The host drives each over stdio with JSON lines, so no world needs a route to the host.
- A step has three phases. **Act:** all agents run at once and buffer what they want to send. **Send:** agents flush one at a time, in an order derived from SHA-256 of the seed, the step and the name. **Resolve:** the referee reads its queue and returns observations, rewards and stop flags. Only the referee can set a reward.
- `Grants` implements `NetworkPolicy` per world: explicit `(from, to, port, transport)` edges, its own address for binds (so `IP_FREEBIND` cannot be used to pose as a peer), no netlink or packet sockets. While a seed is set it also refuses sends outside the world's turn, so a guest that ignores the protocol cannot change the order of datagrams.
- Without a seed the send phase runs at once and is not gated.
- Each phase has a deadline. A world that crashes, hangs or breaks the protocol is killed and its agent is reported as truncated with a `fault`, never as a zero score (RL-09).
- `wasmer_rl.multi_agent` exposes `ParallelWorlds` and `CycleWorlds`, following PettingZoo's two APIs.

## Changes needed in existing files

Two additive functions; no existing behaviour changes.

- `vnet-switch/src/lib.rs`: `Switch::network_with_policy`. `Switch::network` calls it with no policy. The switch's link to a `Net` is private, so a policy cannot be added from outside.
- `lib/sdk/native`: `net::Network::namespace(net)`, a sandbox network that is an existing `Net`. The new exit is matched in `net.rs`, `sandbox.rs`, `wasix/machine.rs` and `wasix/mod.rs`.

`lib/sdk/rl-python/src/lib.rs` registers one class, and the workspace gains a member. `vnet` itself and the engine are not changed.

## Blast-radius hypothesis

- Risk is in the isolation rules and in the claim of determinism. Both get adversarial tests with real Python guests.
- Known limits before coding: an established TCP stream can be written outside a turn, because the hook is asked only at connect; guest clocks are real, so a guest that reads the time is not reproducible.
- Cost per step should grow linearly with agents in the send phase, because turns are sequential by design.

# Multi-agent environments

Each agent runs in its own sandbox with its own network namespace. The sandboxes are joined by one in-process virtual switch, and a separate referee sandbox owns the shared state. Agents talk to each other and to the referee over ordinary sockets.

```rust
let role = |role: &str| World::python(package.clone(), format!("{source}\nmain({role})\n"));
let mut env = Environment::new(&client, Config {
    referee: role("Referee"),
    agents: vec![("buyer".into(), role("Agent")), ("seller".into(), role("Agent"))],
    grants: vec![Grant { from: "buyer".into(), to: "seller".into(), port: SERVICE_PORT, transport: Transport::Udp }],
    step_timeout: Duration::from_secs(5),
    start_timeout: Duration::from_secs(60),
}).await?;
let observations = env.reset(Some(7)).await?;
let step = env.step(actions).await?;
```

The Python API, `wasmer_rl.multi_agent`, follows PettingZoo's parallel and agent-environment-cycle (AEC) interfaces.

## Guest programs

A world is Python source that imports `unified_agents` and calls `run` with an object. See `src/unified_agents.py` for the methods and `examples/worlds/` for a cooperative, a competitive and a turn-based game.

The host drives a guest with JSON lines over its standard input and output. No world has a network path to the host. A guest may use its own sockets as well as `net`; the same rules apply to them.

## A step

1. **Act.** Every acting agent gets its action. They run at once under one deadline, and queue what they want to send.
2. **Send.** One agent at a time sends its queue. The order comes from SHA-256 of the seed, the step number and the agent's name.
3. **Resolve.** The referee reads its messages and returns observations, rewards and stop flags. Its own messages leave now, and agents read them in the next step.

`Step::digest` covers the episode so far: orders, messages, outcomes and the state each world reports. Two runs with the same seed, programs and actions have equal digests, unless a guest uses real time, its own randomness or threads.

Without a seed all agents send at once and the order is the host's.

## Isolation

- A world reaches only what a `Grant` names: one peer, one port, TCP or UDP. The default is nothing. Name lookups, netlink and packet sockets are refused.
- A world cannot bind an address that is not its own, so a message's source address identifies its sender.
- With a seed, a datagram or a TCP connection outside the world's turn is refused with `EPERM` and reported in `Step::denials`.

Limits:

- The hook is asked when a TCP connection opens, not on each write. Data on an open TCP connection can move outside a turn. Use UDP where order matters.
- A TCP grant also lets the server open connections to the client's ports 32768 to 60999, because `accept` is admitted by the client's address.

## Failures

A world that exits, misses a deadline or breaks the protocol is killed. Its agent is truncated with reward 0 and `info["fault"]` set to `crashed`, `timed_out` or `protocol`; the others go on. The next reset starts it again. If the referee fails, the step is an error and the environment needs a reset.

A step takes at most one deadline to act, one for each agent that hangs during its turn, and one to resolve, plus up to a second to stop each failed world.

## Tests

```sh
WASMER_TEST_FILES=/path/to/wasmer-test-files \
  cargo test --release -p wasmer-multi-agent -- --include-ignored
```

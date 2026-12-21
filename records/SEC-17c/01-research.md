# SEC-17c · Research: a scope sidecar the Anchrix engine can spawn

## Problem

Anchrix will use Unified as the default sandbox for target-facing work only once the guest's network is confined to the approved pentest scope. The engine does not link Wasmer. It needs a process it spawns that does four things:

- Takes the policy and its digest.
- Runs a command in a WASIX shell or CPython over a mounted work folder.
- Streams the output.
- Reports every refusal.

SEC-17a, SEC-17b and SEC-20a built the policy (`wlk_policy::scope::ScopePolicy`). Nothing yet installs it on a real guest, so no test yet shows a guest refused.

## What exists

- **`wasmer-sdk` (`lib/sdk/native`).**
  - `Wasmer::with_config`, `sandboxes().create()`, `.package()`, `.mount_host_dir(.., MountMode::ReadWrite)`.
  - `.network(Network::host())`, and `.network_rules(Arc<dyn NetworkRules>)`, which sets `NetConfig.policy` on every path.
  - `sandbox.command(..).spawn()` gives a `Process` with `AsyncRead` stdout and stderr, a cloneable `ProcessHandle::kill`, `timeout`, and an `ExitReason` of `Exited`, `Terminated` or `TimedOut`.
- **The host network.** It is `NetConfig::host_default()`: the guest is 10.0.2.15, the gateway alias 10.0.2.2 reaches the host's loopback, and the DNS server is 10.0.2.3. These are the `host_aliases` and `dns_servers` that `ScopeOptions` needs.
- **Platform.** The host backend is Unix-only (`cfg(unix)`). On Windows, sandbox creation fails with `CapabilityUnavailable`.
- **Existing embedder.** `rl-python` is the only other embedder of `wlk-policy`. The CLI is the only caller of `network_rules`. No test runs a guest under embedder rules.

## Options compared

1. **Link the SDK into the Anchrix engine.** Rejected: the owner wants Wasmer kept out of the engine.
2. **An HTTP or gRPC service.** This adds a port, auth between the engine and the sidecar, and a lifecycle to manage. One session per spawned process does not need it.
3. **JSON Lines over stdio, one session per process (chosen).**
   - Killing the PID ends everything.
   - It needs no new dependency: tokio, serde_json and base64 are already locked in the workspace.
   - On Windows the same binary runs under WSL2 with stdio passed through.

## Design

- **Crate.** `lib/scope-sidecar` in the `vendor/wasmer-next` workspace provides the `unified-scope` binary. `serve()` is a library function, so the tests drive the real protocol over in-memory pipes.
- **`start`.** It verifies the policy against `policySha256` by building `ScopePolicy`. The policy's sink tags each denial with the current run id and emits it as it happens. It then builds the sandbox: the packages, the work folder at `/work`, the host network with the policy as its rules, and auto-publish off.
- **`run`.** One command at a time. Output is base64 chunks of up to 16 KiB. `cancel` kills the run. A timeout is the SDK's. The `exit` event carries the code, the reason, and the run's denial count.
- **Wire shape.** `PROTOCOL.md` documents it. It was sent to the Anchrix `p3-egress` session before implementation, and the corrections are listed there.

## Deviations from the brief

The brief asked for the digest to be rechecked on every call. Instead, `ScopePolicy` verifies it once, when it is built, and keeps the document immutable after that (SEC-17b): rehashing an 80 KB policy cost 16 µs per decision. The time window is still checked on every call.

## Blast-radius hypothesis

- One new crate and one workspace member.
- The lockfile gains one package and no new external crates.
- No existing crate changes.

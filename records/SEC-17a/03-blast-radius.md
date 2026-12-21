# SEC-17a · Blast radius

## What changed

- `wlk-vnet`: `NetworkPolicy` gained three methods with defaults (`allows_transport`, `allows_netlink`, `allows_packet`), a new `PolicyTransport` enum, and `Network::admission_policy()` with a `None` default. `Net::admit` now takes the transport; TCP and UDP code reach it through `admit_tcp` / `admit_udp`. Accepted TCP peers are checked with `allows_transport(..., Tcp)`.
- `wlk-kernel`: `socket(AF_NETLINK, ...)` and `socket(AF_PACKET, ...)` ask the namespace policy first and fail with `EPERM` when it refuses.
- A benchmark example and the Gate 3 runner `benchmarks/security/egress_scope.py`.

## Who is affected

- Every existing `NetworkPolicy` implementor (CLI `--net-allow`, SDK `DisabledNetwork`, test policies) gets the default methods, which return the old answers. No source change was needed in them, and the full `wlk-vnet` suite and the kernel `net::` suite pass unchanged.
- Guests see no new errno. A refusal is the same `EPERM` the hook already returned.
- No guest ABI, C API or WASIX ABI change. Two new public items in `wlk-vnet` (additive).

## Measured cost

See `02-experiment-and-benchmark.json` (x86-64 Linux under WSL2, 5 rounds of 20,000 samples, sides run one after the other). `connect()` admission p50 / p95 / p99: TCP 97 / 103 / 120 ns on the base and 77 / 86 / 93 ns on the candidate; UDP 100 / 106 / 118 ns and 79 / 83 / 98 ns. The change adds one virtual call and is not slower; the difference is noise.

## Edge cases found

- **EC-131**: a policy's `allows_socket` is still called directly by the SDK policy layer when it re-checks its own redirects, without a transport. A scope policy should treat that call as TCP, the conservative choice, because redirects are TCP connections.
- **EC-132**: packet sockets were creatable under any policy by a guest running as uid 0 (`CAP_NET_RAW`). Their backend I/O was already refused, so before this change they could only see namespace-local frames. Now a policy can refuse the socket itself.

## Revert

`git revert -m 1 <merge commit>` removes the methods, the kernel checks and the bench files together. Nothing else depends on them until SEC-17b merges; revert SEC-17b first if it has merged.

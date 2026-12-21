# `unified-scope` wire protocol, version 1

`unified-scope` runs commands in a WASIX sandbox (a WASIX shell or CPython) whose network is confined to a digest-bound scope.

- **Spawning.** An embedder such as Anchrix spawns one process per session. Killing that PID ends everything.
- **Platforms.** Linux and macOS only, because the host network backend is Unix-only. On Windows, spawn it through WSL2 with `wsl.exe -d <distro> -- unified-scope`. Stdio passes through.
- **Transport.** JSON Lines on stdin and stdout: one UTF-8 object per line. stderr carries free-form logs and is never part of the protocol.

## Policy document

The SHA-256 is computed over the exact bytes sent, as lowercase hex. The document holds no digest field.

```json
{"version": 1,
 "allowHosts": [{"host": "example.com", "includeSubdomains": true}],
 "denyHosts": [{"host": "admin.example.com"}],
 "allowCidrs": ["203.0.113.0/24", "2001:db8::/32"],
 "denyCidrs": ["203.0.113.66/32"],
 "notBefore": 1766275200000, "notAfter": 1766361600000,
 "techniques": ["udp", "listen", "netlink", "packet-capture", "direct-dns"],
 "ports": [443, "8000-8100"]}
```

**Fields**

- Every field is optional.
- Unknown keys are rejected, because an ambiguous policy denies.
- Hosts must be DNS names. To scope an IP address, use `allowCidrs`.
- `ports`, when present, restricts every destination port.

**Techniques that change networking**

| Technique | Effect |
| --- | --- |
| `udp` | UDP egress. DNS to the sandbox resolver always works without it. |
| `listen` | bind and listen on non-loopback addresses. |
| `netlink` | Netlink sockets. |
| `packet-capture` | Packet sockets. |
| `direct-dns` | DNS, DoT, mDNS and LLMNR ports (53, 853, 5353, 5355) on in-scope addresses other than the sandbox resolver. |

Other technique strings are accepted, and the network ignores them. `raw-socket`, `raw-ip` and `icmp` are never granted: route those to an OS sandbox. When a policy names them, they are listed in `refusedTechniques`.

## Enforcement

**What is checked**

- Every connect, sendto, bind, listen and DNS question the guest makes is judged.
- Each new connection is judged on its own, so an HTTP redirect to an out-of-scope host fails at its connect.
- The digest is verified once, when `start` builds the policy. The document cannot change after that.
- The `notBefore` and `notAfter` window is checked on every call.

**Precedence**

- `denyCidrs` beats `denyHosts`, which beats every allow rule.
- A denied name pinned to an address denies that address too.

**Host rules and DNS answers**

- A host rule admits only the addresses that this session's sandbox DNS answered for that name. This is pinning.
- A hard-coded IP of an allowed host is refused unless a CIDR covers it.
- Answers in private, shared, loopback, benchmark or unique-local ranges, or in hard-blocked ranges, are never pinned unless `allowCidrs` covers them. Each one is a `rebinding_refused` denial.

**Always refused**

- 169.254/16 and fe80::/10.
- Metadata addresses: 169.254.169.254, fd00:ec2::254, 100.100.100.200 and 192.0.0.192.
- The gateway alias 10.0.2.2, which is the host's loopback.
- 0/8, multicast and broadcast.
- 6to4, Teredo, local NAT64 and site-local addresses.

`::ffff:a.b.c.d`, `::a.b.c.d` and `64:ff9b::a.b.c.d` are judged as the IPv4 address they carry. Guest loopback, the guest's own namespace, is allowed.

**DNS restrictions**

- Reverse (PTR) lookups are refused.
- Well-known public resolver addresses are refused on every port unless a single-address CIDR names them.
- DoH and DoT names are refused unless an exact host rule names them.

## Requests (stdin)

### `start`

```json
{"type": "start", "protocol": 1, "policy": "<exact policy JSON>", "policySha256": "<hex>",
 "workdir": "/abs/host/dir", "packages": ["python/python@=3.13.20", "wasmer/bash", "wasmer/coreutils"]}
```

- Send exactly one of `policy` and `policyBase64`. Base64 keeps the bytes exact without JSON escaping.
- `workdir` must be an existing absolute host directory. It is mounted read-write at `/work`, which is also the default working directory.
- `packages` is optional and defaults to the list shown. An entry may also be a `.webc` file or package path.

The answer is one of these two events:

- `{"type": "started", "protocol": 1, "policySha256": "...", "techniques": [...], "refusedTechniques": [...], "guestWorkdir": "/work"}`
- `{"type": "error", "id": null, "code": "...", "message": "..."}`. The code is `policy_rejected`, `digest_mismatch`, `bad_request` or `start_failed`. The sidecar stays up, and `start` may be sent again.

### `run`

```json
{"type": "run", "id": "r1", "argv": ["bash", "-lc", "curl https://x"], "cwd": "/work",
 "env": {"K": "V"}, "stdin": "<base64>", "timeoutMs": 600000}
```

- Send exactly one of `argv`, `shell` and `python`. `{"shell": "<script>"}` runs `["bash", "-c", script]` and `{"python": "<code>"}` runs `["python", "-c", code]`.
- `stdin` is written, then closed. Without it, stdin is empty.
- Only one run at a time. A second `run` while one is going gets `{"type": "error", "id": "r2", "code": "busy"}`.
- A run ends with exactly one `exit` event, or one `error` event carrying its `id`. The error code is `run_failed` or `bad_request`.

### `cancel` and `shutdown`

- `{"type": "cancel", "id": "r1"}` kills the run. Its `exit` has reason `cancelled`. An unknown id gets an error with code `unknown_run`.
- `{"type": "shutdown"}`, or end of input, kills any run, emits `bye` and exits with status 0.

## Events (stdout)

| Event | Shape |
| --- | --- |
| `output` | `{"type": "output", "id": "r1", "stream": "stdout" or "stderr", "data": "<base64 chunk>"}` |
| `denial` | `{"type": "denial", "id": "r1" or null, "denial": {...}}`, sent when the refusal happens |
| `exit` | `{"type": "exit", "id": "r1", "code": 0, "reason": "exited", "denials": 3}` |
| `bye` | `{"type": "bye", "denials": <session total>}` |
| `error` | `{"type": "error", "id": "r1" or null, "code": "...", "message": "..."}` |

The `denial` object looks like this:

```json
{"seq": 7, "timeMs": 1800000000000, "operation": "connect", "reason": "not_in_scope",
 "transport": "tcp", "address": "203.0.113.9", "port": 443, "hosts": ["www.example.com"],
 "policySha256": "..."}
```

- `operation` is one of `connect`, `bind`, `dns`, `netlink` and `packet`.
- `transport`, `address`, `port` and `hosts` are left out when they do not apply.
- `seq` counts every denial in the session.

**Exit reasons.** `reason` is one of these:

- `exited`. The code is the guest's own; a guest killed by a signal exits 128+n.
- `timeout`.
- `cancelled`.
- `signaled`.

**Denial reasons**

| Group | Reasons |
| --- | --- |
| Policy and time | `policy_digest_mismatch`, `before_not_before`, `after_not_after` |
| Hard blocks | `hard_blocked_unspecified`, `hard_blocked_link_local`, `hard_blocked_metadata`, `hard_blocked_multicast`, `hard_blocked_broadcast`, `hard_blocked_ipv6_transition`, `hard_blocked_host_alias` |

`169.254.169.254` lies inside 169.254/16, so it is reported as `hard_blocked_link_local`. The other metadata addresses are reported as `hard_blocked_metadata`.
| Scope | `udp_not_allowed`, `port_not_allowed`, `deny_cidr`, `deny_host`, `not_in_scope`, `host_not_in_scope` |
| Techniques | `listen_not_allowed`, `netlink_not_allowed`, `packet_not_allowed` |
| DNS | `reverse_lookup`, `invalid_name`, `resolver_refused`, `rebinding_refused`, `pin_table_full` |

## Environment

| Variable | Effect |
| --- | --- |
| `UNIFIED_SCOPE_CACHE` | Package and compiled-module cache. Default: `$XDG_CACHE_HOME/unified-scope`, else `~/.cache/unified-scope`. |
| `UNIFIED_SCOPE_PACKAGES` | `:`-separated `.webc` files or package directories that win over the registry. |
| `UNIFIED_SCOPE_OFFLINE=1` | Never query the registry or download: run from the cache and local packages only. |

The sidecar itself, the host process, downloads packages. The guest's network policy does not apply to those downloads.

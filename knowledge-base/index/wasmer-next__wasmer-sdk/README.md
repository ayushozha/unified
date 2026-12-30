# Crate Index: `wasmer-sdk` (`vendor/wasmer-next/lib/sdk/native`)

- **Source tree:** `wasmer-next` · **Files:** `46` · **Lines:** `27453` · **Functions:** `1563` (`344` public)

| File | Lines | Fns (`pub`) | Hazard / Capability Flags | Summary |
| --- | ---: | ---: | --- | --- |
| `src/capture.rs` | 40 | 3 (3) | `locks`, `panics` | Shared bounded retention for one process output stream. |
| `src/client.rs` | 1517 | 48 (15) | `locks`, `panics` | — |
| `src/command.rs` | 939 | 47 (32) | `locks`, `panics` | Live stdio configuration for [`Command::spawn`]. |
| `src/error.rs` | 243 | 7 (5) | — | The result type returned by the SDK. |
| `src/fs.rs` | 311 | 17 (12) | — | Filesystem access to a sandbox's persistent `/workspace`. |
| `src/lib.rs` | 63 | 0 (0) | — | A package-first sandbox SDK powered by Wasmer. |
| `src/memory.rs` | 882 | 66 (5) | `locks`, `panics` | Closed, private storage for Directory. Every operation reaches only this |
| `src/net/functions.rs` | 230 | 13 (7) | — | The functions of a policy ([`Policy::on_resolve`](super::Policy::on_resolve), |
| `src/net/routes.rs` | 613 | 38 (12) | `panics` | What a `routes` layer is made of: the names it answers HTTP for, and what answers. |
| `src/net/stream.rs` | 152 | 9 (2) | — | The host's end of a connection it opened to a guest program's server |
| `src/net.rs` | 764 | 37 (24) | `panics` | A sandbox's network as a description: an exit wrapped by layers. |
| `src/network_api/host.rs` | 306 | 58 (1) | — | The SDK Host provider delegates to the existing canonical reactor and resolver. |
| `src/network_api.rs` | 194 | 28 (0) | — | Native SDK network providers, using the canonical WLK transport and readiness contracts. |
| `src/package/definition.rs` | 285 | 11 (3) | `panics` | An in-memory executable package. No registry identity or WEBC archive is needed. |
| `src/package.rs` | 359 | 31 (20) | — | A source from which a Wasmer package can be loaded. |
| `src/package_progress.rs` | 619 | 27 (13) | `locks`, `panics` | Operation-scoped package acquisition progress shared by every binding. |
| `src/plain.rs` | 267 | 16 (3) | `locks`, `panics` | Plain WebAssembly: a module with no system interface, which runs with instance |
| `src/process.rs` | 706 | 69 (33) | `locks`, `panics` | Writable live stdin for a spawned guest process. |
| `src/provider_fs.rs` | 234 | 23 (3) | — | Result type for external filesystem providers. |
| `src/provider_runtime.rs` | 690 | 51 (10) | `locks`, `panics` | Callback custody shared by native SDK provider adapters. |
| `src/runner.rs` | 188 | 21 (2) | — | What runs a command's program. [`crate::Command::spawn`] resolves the command and |
| `src/runtime.rs` | 286 | 26 (7) | — | The host a client runs on. Native clients use [`Wasmer::new`](crate::Wasmer::new); |
| `src/sandbox.rs` | 966 | 45 (34) | `locks`, `panics` | — |
| `src/service.rs` | 635 | 42 (17) | `locks`, `panics` | One client-owned service thread for facade services; the facade owns guest threads. |
| `src/stream.rs` | 555 | 23 (3) | `locks`, `panics` | — |
| `src/terminal.rs` | 23 | 2 (1) | — | Initial dimensions for an interactive terminal. |
| `src/wasix/compiler.rs` | 584 | 39 (9) | `locks`, `panics` | Compiled modules retain their allocating feature engines through one owner, and every |
| `src/wasix/fetch/tests.rs` | 531 | 27 (0) | `panics` | Tests of the HTTP/1.1 client, answered from the guest's end of an in-memory connection. |
| `src/wasix/fetch.rs` | 331 | 11 (2) | — | The HTTP/1.1 client of [`crate::Sandbox::fetch`]: one request to a guest program's |
| `src/wasix/guest_fs.rs` | 931 | 58 (1) | `locks`, `panics` | Live SDK provider mounts behind the canonical kernel VFS. |
| `src/wasix/http1.rs` | 612 | 31 (18) | — | The parts of HTTP/1.1 that the SDK's server and its client share. The server answers |
| `src/wasix/machine.rs` | 362 | 8 (3) | — | What each command's machine gets from its sandbox (host mounts, extra commands, network |
| `src/wasix/mod.rs` | 1422 | 47 (7) | `locks`, `panics` | WASIX, the system interface a sandbox gives its programs, as the sandbox's runner: each |
| `src/wasix/module.rs` | 110 | 8 (3) | `panics` | What [`Wasix`] tells of a module outside a sandbox: whether it is written for it, and |
| `src/wasix/policy_layer/held.rs` | 463 | 39 (3) | `locks`, `panics` | A connection that is open for the guest before the policy has decided where it goes, |
| `src/wasix/policy_layer/names.rs` | 514 | 25 (5) | — | The host name a connection's first bytes are for: the server name of a TLS |
| `src/wasix/policy_layer/sniff.rs` | 819 | 37 (1) | `locks`, `panics` | Sniffing ([`crate::net::Policy::sniff`]): a TCP connection on a sniffed port that |
| `src/wasix/policy_layer.rs` | 2628 | 123 (11) | `locks`, `panics` | The `policy` layer of a sandbox's network ([`crate::net::Policy`]): a kernel backend that |
| `src/wasix/provider_net/endpoints.rs` | 1254 | 52 (0) | `locks`, `panics` | The canonical namespace endpoint boundary over the SAME SDK provider/resource group. |
| `src/wasix/provider_net/tests.rs` | 1113 | 77 (0) | `locks`, `panics` | — |
| `src/wasix/provider_net.rs` | 1040 | 76 (7) | `locks`, `panics` | Live canonical-network adapter for the SDK-owned provider factories. |
| `src/wasix/routes_layer/forward.rs` | 165 | 5 (1) | `panics` | A string route: the guest's request, sent on to the route's URL by the client's HTTP |
| `src/wasix/routes_layer/server/tests.rs` | 809 | 42 (0) | `locks`, `panics` | Tests of the HTTP/1.1 server, driven from the guest's end of an in-memory connection. |
| `src/wasix/routes_layer/server.rs` | 651 | 26 (3) | — | The `routes` layer's HTTP/1.1 server: one guest connection, served a request at a |
| `src/wasix/routes_layer/tests.rs` | 570 | 41 (0) | `locks`, `panics` | Tests of the routes layer over a backend that records what reaches it. |
| `src/wasix/routes_layer.rs` | 477 | 33 (3) | `locks`, `panics` | The `routes` layer of a sandbox's network ([`crate::net::Network::route`]): a kernel |

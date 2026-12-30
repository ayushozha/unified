# SDK and CLI

`wasmer run` assembles a sandbox through the native Rust SDK. Python and
JavaScript also use that SDK. The product C API and Swift bindings build on
the lower-level WASIX facade directly.

| Consumer | Crate | Reaches the kernel through |
| --- | --- | --- |
| `wasmer run`, `wasmer compile` | `wasmer-cli` (`lib/cli`) | `wasmer-sdk` only |
| Rust embedders | `wasmer-sdk` (`lib/sdk/native`) | its `wasix` module, over the `wasix-runtime` facade |
| Python | `wasmer-sdk-uniffi` (`lib/sdk/uniffi`), wrapped by `lib/sdk/python` | `wasmer-sdk` |
| JavaScript (`@wasmer/sdk`) | `wasmer-sdk-js` (`lib/sdk/js/bindings`) | `wasmer-sdk`, compiled to `wasm32` |
| C and C++ (`libwasmer`) | `wasmer-c-api-wasix` (`lib/c-api-wasix`) | the `wasix-runtime` facade directly |
| Swift | `wasmer-swift` (`lib/swift`) | the `wasix-runtime` facade directly |

## The native SDK

`wasmer-sdk` is package-first: an application loads packages, composes them into a
sandbox with files, mounts and a network, and runs commands in it. It owns package
resolution, caching, sandbox filesystems, command execution, live process
streams, networking and termination. The crate's
[README](../../lib/sdk/native/README.md) is the user-facing guide; this section
is about how it is put together.

### Object model

| Type | File | Role |
| --- | --- | --- |
| `Wasmer` | `src/client.rs` | The client: a runtime, a service thread, a package source, caches, and its open sandboxes |
| `Packages` | `src/client.rs` | Loads packages (`load`, `load_many`, `create`) with progress and cancellation |
| `Package` | `src/package.rs` | Neutral package data: its resolution and containers, with no WASIX state |
| `SandboxBuilder`, `Sandbox` | `src/sandbox.rs` | Packages, files, env, mounts, network and extensions; runs commands; `close` |
| `Command` | `src/command.rs` | Arguments, env, directories, stdio, timeout, terminal; `run`, `output`, `spawn` |
| `Process`, `ProcessHandle` | `src/process.rs` | A running command: streams, signals, kill, `wait` |
| `PlainInstance` | `src/plain.rs` | A plain WebAssembly instance with instance extensions alone |
| `Directory`, `FileSystem` | `src/provider_fs.rs`, `src/memory.rs` | The workspace and pluggable filesystems |
| `net::Network`, `net::Policy` | `src/net.rs` | A sandbox's network as a description: an exit and the layers around it |
| `net::Question`, `net::Connection`, `net::ResolveVerdict`, `net::ConnectVerdict` | `src/net/functions.rs` | What a policy's functions are asked and what they say |
| `net::Request`, `net::Response`, `net::Body` | `src/net/routes.rs` | What a route's function is given and returns: `http`'s types over a body that is bytes or a stream |
| `NetworkProvider` | `src/network_api.rs` | Pluggable guest networking |

There is deliberately no client-level `run()` shortcut: a `Sandbox` owns the
package composition, the persistent workspace and the commands.

### Runtime and service thread

Everything host-specific comes through the `Runtime` trait (`src/runtime.rs`):
the `wlk_host::Host` (clocks, timers, entropy, executor), background spawning,
sleeping, engines per feature set, the module cache, the HTTP client, optional
package and query caches, and optionally the host network of each sandbox
(`open_host_network`, under [Networking](#networking)).

- `Wasmer::new` and `Wasmer::with_config` (the `sys` feature) build a
  `NativeRuntime`: tokio, host sockets, on-disk caches, and Cranelift (V8 on
  Windows) unless `WasmerConfig::engine` supplies an `EngineFactory`.
- `Wasmer::with_runtime` takes an embedder's runtime. The JS bindings use it with
  a Web Worker pool. It rejects `WasmerConfig::engine` (the runtime supplies
  engines) and `RegistryConfig::local_packages` (they need the host filesystem).

Each client owns one service thread (`src/service.rs`) that starts every command
and runs facade services. A native client runs it on a thread of its own with a
tokio `LocalSet`; a client on an injected runtime runs it with
`Executor::spawn_thread`. The facade owns guest threads. Because the service
thread starts every command, nothing on it waits for a compiler: a program is
loaded on a thread of its own (`NativeLoader::compile_on_thread`), with one lock
per module so that concurrent runs compile it once.

### Registry and package resolution

`WasmerConfig::registry` (`RegistryConfig`) names the GraphQL endpoint (default:
Wasmer's production registry), its token, download tokens per URL authority,
local packages, and `offline`. A native client assembles its sources in the order
`wasmer run` uses (`Wasmer::assemble`):

1. `local_packages`: a `LocalRegistrySource` for each directory (laid out
   `<namespace>/<name>/<version>.webc`, queried on demand), and one
   `InMemorySource` for `.webc` files, which resolve by the name and version in
   their manifest.
2. Unless `offline`: a `BackendSource` on the endpoint, with its query cache,
   then a `WebSource` for URL packages.

Paths load through `PackageSource::Path` and do not go through these sources. The
SDK does not read the CLI's `~/.wasmer/wasmer.toml`: the CLI looks up tokens
itself and passes them in.

A native client's cache root (`CacheConfig::root`, default `.wasmer`) holds:

| Path | Holds |
| --- | --- |
| `cache-v1/packages` | Downloaded package archives |
| `cache-v1/registry` | Query cache for the production registry |
| `cache-v1/registries/<endpoint>` | Query cache for any other endpoint, so a custom registry never reads production's answers |
| `cache-v1/downloads` | `WebSource` downloads |
| `cache-v1/compiled/<arch>-<os>-<family>` | Compiled modules, unless `CacheConfig::compiled_modules` is `false` |

Registry and package data can be shared with the Python and JS SDKs; compiled
modules are partitioned by native target and, below that, by engine identity, so
artifacts of different backends never mix.

### Packages

Packages load from the registry, URLs, `.webc` files and directories, raw Wasm
bytes, or a `PackageDefinition` (`Packages::create`). WebC v2 and v3 archives
load; v1 does not. A raw module must export `_start` and becomes a package with
one command and entrypoint named `main`. Package identities cover module digests,
commands, entrypoints and files under a versioned domain, so every byte source of
the same content resolves to the same identity.

A package is checked against the sandbox's runner when it joins a sandbox, not
when it loads: `Runner::prepare` works out the layout WASIX installs it from
(`ResolvedLayout`), once per package, and keeps it on the package. A package
whose volumes cannot be laid out (a relative mount path, a missing volume or
dependency) loads, and `sandboxes().create()` or `install_package` then refuses
it with `Error::PackageLoad` naming the package. A command's own package, which
the sandbox may not hold, is prepared when the command starts. See
[extensions.md](extensions.md#packages-and-the-runner).

An initial command may have no imports. It must then export `memory` and
`_start`; `_initialize` runs first if present, and a normal return exits with
status 0. This entry convention does not change what a guest may `execve`.

### Running commands: the WASIX runner

`Command::spawn` resolves the command and builds its streams, then hands a
`Launch` to the sandbox's runner, a private `Runner` trait
(`src/runner.rs`). The only runner is `wasmer_sdk::wasix::Wasix`
(`src/wasix/mod.rs`): each command runs on a WASIX v2 machine of its own, with the
sandbox's packages, filesystems and network. A sandbox given no runner uses
`Wasix::default()`.

Everything that names the machine (the `wasix-runtime` facade and `wasix-load`) is in
`src/wasix/`, behind the `wasix` feature, on by default. Without it the SDK builds
without the machine crates: a sandbox holds packages and files,
`Command::spawn` returns `Error::CapabilityUnavailable`, and `PlainInstance`
still runs plain WebAssembly. The design, and which kernel-workspace library
crates the core keeps, is in [extensions.md](extensions.md#the-wasix-feature).

| `src/wasix/` file | Role |
| --- | --- |
| `mod.rs` | `Wasix`, the `Runner` and `Running` implementations |
| `machine.rs` | What the runner gets from the sandbox (host mounts, extra commands, and for its network the rules, published ports, auto-publish and layers) and from `Wasix` (user, init, `uname`, DNS, v1 HTTP client) |
| `policy_layer.rs` | A `net::Policy` as a kernel `Backend` around the network it wraps: its lists, and the waits for its functions |
| `routes_layer.rs` | A network's routes as a kernel `Backend` around the network they wrap: the routed names' addresses, and what a connection to one becomes |
| `routes_layer/server.rs` | The HTTP/1.1 server that serves one guest connection to a route |
| `routes_layer/forward.rs` | A string route: the guest's request sent on through the client's HTTP client |
| `fetch.rs` | The HTTP/1.1 client of `Sandbox::fetch`: one request to a guest's server, over a connection of its own |
| `http1.rs` | What the routes' server and `fetch` share of HTTP/1.1: a connection's end as futures, the reader of a head, the decoder of a body |
| `compiler.rs` | The client's compiler state: engines per feature set, the module cache, one `wasix_load::ModuleLoader` per run |
| `module.rs` | `Wasix::runs_wasm`, `runs_module` and `precompile` |
| `guest_fs.rs` | Adapts the SDK's `FileSystem` providers to the kernel VFS per command |
| `provider_net.rs` | Adapts `NetworkProvider` to the kernel's network, as each command's view of the sandbox's network |

The sandbox owns resources; `Wasix` owns the kernel's own knobs:

| Methods | On |
| --- | --- |
| `package`, `on_package_progress`, `override_command` | `SandboxBuilder` |
| `file`, `env`, `envs`, `workspace`, `storage`, `mount`, `mount_host_dir` | `SandboxBuilder` |
| `network`, `network_provider`, `network_rules`, `publish`, `auto_publish` | `SandboxBuilder` |
| `extension`, `extension_per_command` | `SandboxBuilder` |
| `user`, `init`, `uname`, `dns`, `http_client` | `Wasix` |

`Wasix`'s defaults are the machine's: uid and gid 1:1, a built-in init as pid 1
with the command as its child, the kernel's `uname`, and `Dns::Builtin`. `Dns`,
`Uname` and the host terminal helpers (`wasix::terminal`, native Unix only) are
re-exports of the facade's types, so a kernel change to them is an SDK API change.

Command details that matter to embedders:

- **Working directory.** `Command::current_dir` if set, else the command's `cwd`
  annotation, else `Command::default_dir`, else `/workspace` (`/` when the
  sandbox has no workspace).
- **Environment.** `Command::env` keeps insertion order. The process gets the
  machine's defaults (`HOME`, `PATH`) first, then the command's annotation, then
  explicit values.
- **Programs.** `sandbox.command(selector)` runs a package command, or a guest
  file when the selector starts with `/` (as `execvp` would, so `#!` scripts
  work). `command_wasm` runs a module the caller supplies, compiled by the run's
  loader; `command_module` runs a precompiled module. Neither installs a command,
  so the guest's `/bin` does not list it. `Command::arg0` replaces argv[0].
- **Stdio.** `Stdio::Piped` (bounded live pipes that backpressure the guest),
  `Capture` (bounded retention into `Output`), `Null`, and `Inherit` (the host
  process's own stream, native only). `Command::host_console` makes an inherited
  terminal the guest's console with line discipline, job control and window size
  (native Unix); the embedder keeps raw mode and its own job control.
- **Validation and progress.** `WasmerConfig::validate_module` checks every
  program a run starts (including `execve` targets and precompiled modules, but
  not side modules or modules compiled through the C API).
  `WasmerConfig::module_progress` observes module loads and compiles.

### Compilation and module caches

Every module a run loads goes through one `wasix_load::ModuleLoader` over the
client's module cache (see [Loading](execution.md#loading)). To select an
engine, the SDK uses the features the package records for the module, or the
defaults. Engines enable every feature their compiler supports, and compiling a
module validates it.

On native `sys` builds the WASIX runner shares one in-memory
[`DylinkCache`](../../lib/wasix/dylink/README.md) per client. It prepares
dynamic library metadata on demand and evicts the least recently used
entries to stay within a 64 MiB accounting budget. This limit covers the
cache's charges. It does not cap the process's resident memory. Commands
with their own engine configuration skip this cache. Each sandbox still
binds fresh imports, memory, globals, function tables and thread-local state.

`EngineFactory` (`WasmerConfig::engine`) is called once per distinct feature set,
and may return a different backend per set; the CLI uses this so that an `execve`d
image can compile on another backend than the program. A command whose
extensions call `CommandScope::configure_engines` gets engines of its own (the
factory's, each changed) and an in-memory module cache of its own over the
client's cache directory: it shares compiled modules with other commands on disk
only. `wasmer_sdk::wasix::Wasix::precompile` compiles a module as it is, for
`wasmer compile`.

For byte-backed commands, the compiler worker scans table stability once while it holds
the input image, then the runner associates the compact result with the admitted module.
Precompiled commands without that proof remain non-cacheable. Unverified instantiation hooks also
force conservative reflection. The CLI's audited wasm C-API extension guarantees that it
preserves guest table signatures, so ordinary CLI commands can cache reflected signatures.
The lifetime promise and late-library restriction are described under
[function table stability](execution.md#function-table-stability).

For `execve`, the native SDK keeps the last table scan in each `CompilationOwner`.
The engine, compiled module, immutable byte range and live byte owner must all
match. A weak reference lets the package go away. Concurrent loads of the same
image share the scan. Every launch still validates the module and checks its
own hooks. Loaders without a `Loader::table_analysis_cache` and files read into
private buffers scan the original bytes on each launch.

Compiled sys artifacts hold code pointers into the engine that compiled them, so
the compiler state drops the module cache before its engines.

### Storage

`Directory` (the default workspace, and any in-memory directory an embedder makes)
is backed by private storage in `src/memory.rs`: a `wlk_vfs_mem::MemFs` in a
private `Vfs`, with credentials 1:1, the system clock and unlimited quota. It
installs no mounts, shared pages, watchers, leases, security callbacks or user
clocks, and only regular files and directories can be created. No VFS handle or
guard escapes through the public types.

The public `Directory` API is async but completes each storage operation inside
its own poll: a private driver pins one future and parks the thread between
polls, without an executor. That is sound only because every future it drives is
built inside `memory.rs` and can be pending only on a memory lock held by
another, fully driven thread. Do not reuse that driver for provider callbacks.

Embedder filesystems (`FileSystem` passed to `mount` or `storage`) run their
callbacks on the client's runtime through `ProviderRuntime`
(`src/provider_runtime.rs`), which keeps each callback's lease, result and
abandoned-result cleanup in one service submission. `wasix/guest_fs.rs` adapts
them to the kernel VFS per command. The SDK's own in-memory `Directory` says it
answers inline (`FileSystem::answers_inline`, sealed to this crate): its calls
then run where the guest makes them (`call_inline`, `open_inline`), so what it
can answer at once is ready at the first poll, and its namespace and directory
locks are taken without queueing, so a lock is never handed to a waiter whose
thread is blocked elsewhere.

Workspace files follow the VFS inode across rename and unlink. Two write
operations depend on that same underlying file:

- Atomic append gets the start offset and count from one locked append. A
  concurrent writer cannot change the range reported for that operation.
- On an append-open file, `File::write_at` appends. The kernel adapter uses
  `File::write_positioned_at` when the caller supplies an offset. `Directory`
  implements both, so changes to `F_SETFL` and `RWF_NOAPPEND` take effect.

Stdio goes through `wlk_host::ByteSink` and `ByteSource`. Capture records only
the accepted prefix of a successful pipe write; `Capture` and `Null` create no
live pipe.

### Networking

`SandboxBuilder::network` takes a `net::Network` (`src/net.rs`), a description
built by chaining: an exit, which says where traffic leaves, wrapped by layers,
which decide what reaches it. The last call sees the guest first:
`Network::host().policy(Policy::new().allow([...]))`. The description holds no
sockets and can be given to several sandboxes.

| Exit | Behaviour |
| --- | --- |
| none (default) | Guest socket operations fail |
| `Network::host()` | The host's sockets and resolver: guest sockets reach the host directly, and listeners stay private unless `publish`ed or `auto_publish`ed. On a native Unix client it is the kernel's own host network, as `wasmer run` uses. On a client with an embedder's runtime it is what the runtime opens |
| `Network::offline()` | Loopback only, shared by the sandbox's commands. No DNS server, unless a layer answers names: routes, or a policy with a function |
| `Network::provider(p)` | A `NetworkProvider` carries every bind and connection. `network_provider(p)` is the same |

A `NetworkPolicy` converts into a network with no layers, for code written
before the functions: `Disabled` is no network, and `Native` and `Host` are both
`host()`. `Host` was once a provider bridge that published each guest listener
on the host; `auto_publish(AutoPublish::SameAddress)` does that now.
`HostNetwork` stays as a `NetworkProvider` for `Network::provider`.

The backend that `host()` exits through comes from the client's runtime first.
`Runtime::open_host_network(closed)` is called once for each sandbox whose
network exits at `host()`, when the sandbox is created, and returns a kernel
`Backend` for that sandbox only. `closed` completes when the sandbox closes, or
when its creation fails after the call, and the backend then ends what it still
runs. The default returns `None`: a native Unix client then uses the kernel's
host backend (`wlk-vnet-host`), and a client on an embedder's runtime fails
`create` with `CapabilityUnavailable`. A native client off Unix has no host
network and does not ask. The sandbox's layers wrap whichever backend it is, so
the layers and the kernel's namespace (loopback, the guest's listeners, its DNS
server) are the same on every host. The layers are built on native Unix and on
every client with an embedder's runtime, and they time what they learn with the
client's `Host` clock, since `std::time::Instant` has no clock on
`wasm32-unknown-unknown`.

For a browser sandbox with `network: { mode: "wisp" }`, the JS SDK supplies
`wlk-vnet-web` through this same hook. Only that sandbox gets the bridge.
The page owns the WISP client and DNS-over-HTTPS lookups. A pool worker drives
the kernel backend through bounded command and event queues. Loopback stays
in the sandbox unless the application explicitly selects `loopback: "egress"`.

| Layer | Behaviour |
| --- | --- |
| `.policy(Policy)` | `allow` and `deny` lists of patterns by name and by address decide each DNS question, outbound connection and datagram, and the policy's functions decide what the lists leave open. A refused connection is `EPERM`, a refused name `REFUSED` |
| `.route(host, url)`, `.route_fn(host, f)` | The HTTP requests a guest sends to `http://host` are answered from the host: sent on to `url`, or given to `f`. Calls that follow one another are one map |

A pattern is `[tcp://|udp://]target[:ports]`: a name, `*.name`, `*`, an address,
a CIDR block, or one of `private`, `loopback` and `link-local`. `private` is
10.0.0.0/8, 172.16.0.0/12, 192.168.0.0/16 and fc00::/7 only. It does not cover
the host's loopback, which a guest reaches at the gateway address 10.0.2.2,
link-local addresses (`169.254.169.254`, the cloud metadata address) or
100.64.0.0/10; deny `private`, `loopback` and `link-local` together to keep a
guest off all but the last. `deny` is checked
first; with an `allow` list, what it does not match is refused. A name pattern
admits the DNS question and connections to the addresses it was answered with;
an address pattern admits its addresses however the guest learned them. A bad
pattern fails `create` with `InvalidArgument` (`Policy::check` reports it
earlier). A policy wraps `host()` or `offline()`: around a provider or no
network, `create` fails, because a provider is handed the guest's binds and
connections where a layer does not see them.

`src/wasix/policy_layer.rs` turns each policy into a kernel `Backend` around the
host backend. What it passes is the inner backend's own stream, so the guest's
reads and writes do not go through it. It learns the addresses of the names its
patterns match from the answers it passes back, and keeps each for the answer's
TTL, and for 60 seconds at least. The table holds 4096 addresses: when it is full
it drops the admission that ends soonest, never a refusal, and a name whose
refusal it cannot record is answered `REFUSED`.

A policy has two optional functions (`src/net/functions.rs`). `on_resolve` is
asked about each DNS question the lists did not decide, with a `Question`, and
`on_connect` about each TCP connection and UDP flow, with a `Connection`. A UDP
flow is what one socket sends to one address and port: the function is asked at
its first datagram, and its word is kept for up to 1024 flows of the socket.

| Step | A DNS question | A connection or flow |
| --- | --- | --- |
| 1 | `deny` matches: refused | `deny` matches: refused |
| 2 | `allow` matches: passed on | `allow` matches: passed on |
| 3 | `on_resolve` is set: its verdict | `on_connect` is set: its verdict |
| 4 | Refused under an `allow` list, passed on without one | Refused under an `allow` list, unless `on_resolve` admitted a name with this address. Passed on without one |

| Verdict | `on_resolve` (`ResolveVerdict`) | `on_connect` (`ConnectVerdict`) |
| --- | --- | --- |
| `true`, `Pass` | The network under the policy resolves the name | The network under the policy makes the connection |
| `false`, `Refuse` | `REFUSED` | `EPERM` |
| a value | `Answer(addresses)`: these are the name's addresses, for 60 seconds. Its other records are still the network's | `To { host, port }`: the connection is made there instead, and the guest is not told |

- A function decides only what the lists left open: it cannot undo `deny`, and
  what `allow` matches never calls it.
- A reverse question (`PTR`) is one too. The lists speak of it by its address,
  and `on_resolve` is asked about it by its name, `4.3.2.1.in-addr.arpa` or the
  `ip6.arpa` form.
- `Connection::name` is the name the guest was last answered `address` for
  through this policy (`NameSource::Dns`), kept as long as a learned address
  and for 4096 addresses.
- Where `To` sends a connection is not asked of the policy again. A `host` that
  is a name is resolved by the network under the policy, which connects to an
  IPv4 address when the name has one. For a UDP flow, the guest is told that
  what comes back comes from the address it sent to.
- `on_resolve` and `on_connect` take a plain closure, which is called where the
  kernel asks, on the guest's thread: it costs one call and must not block.
  `on_resolve_async` and `on_connect_async` take a function that returns a
  future, which is awaited on the client's runtime. Until it answers, a
  question has no answer, a TCP connection is connecting (a kernel
  `PendingStream`, so a refusal is still `EPERM` from `connect`, and the socket
  options set meanwhile are kept for the real connection), and a UDP flow holds
  up to 16 datagrams and drops the rest. A guest that closes the socket
  meanwhile has no connection made for it.
- What a guest can make the host hold while functions decide is bounded. One
  UDP socket holds 256 KiB of datagrams for all its undecided flows. One policy
  awaits 4096 words at a time, and what is asked past that fails as a network
  out of room does, not as a refusal: `SERVFAIL` for a question, `ENOBUFS` for
  a connection or a datagram.
- A UDP socket connected to a flow that is undecided, or was refused, receives
  nothing: a connected socket hears from its peer alone, and its peer was sent
  nothing yet.
- A function that panics refuses. An `_async` one also refuses when it takes
  longer than `Policy::timeout` (10 seconds), and when the sandbox or the
  client closes first: its future is dropped then. A sandbox that has closed
  calls its functions no more.
- Around `offline()` a policy with a function gives the sandbox the machine's
  DNS server, where the names `on_resolve` answers for are the only names.
- A policy around routes is asked twice about a connection that goes on: for
  the address the route gave the name, and for the real one.

A policy with an `on_connect` function sniffs. A TCP connection to port 443 or
80 that the lists leave open is asked about once the guest has written the host
name it is for: the server name of its TLS hello, or the `Host` of its HTTP
request (`src/wasix/policy_layer/{sniff,held,names}.rs`). `Policy::sniff` names
other ports, or none.

| Step | A connection to a sniffed port that reaches `on_connect` |
| --- | --- |
| 1 | The guest's `connect` succeeds at once. Its stream is one end of a connection in memory (`HeldStream`), and the layer reads the other |
| 2 | The layer reads until the bytes name a host, name none, come to 16.5 KiB, or the guest has sent nothing for five seconds |
| 3 | `on_connect` is asked. When this policy answered the written name with the address the guest connected to, the name is `Connection::name`, with `NameSource::Tls` or `Http`. Otherwise it is asked as on any other port |
| 4 | The connection is made, to that address or where `on_connect` sends it, and given what the guest wrote, the socket options it set and the sides it shut. From then on the guest's calls go to it directly |

- The guest wrote the name, so the name alone stands for nothing. It is told to
  `on_connect` only when this policy answered it with the address the guest
  connected to (`Named` keeps up to 16 names an address was answered for, for
  as long as their answers hold). Then it picks among the names of one
  address, as behind a CDN, and otherwise the function is told the name the
  address was answered for last. The lists decided about the address before
  the connection was held, and the name changes nothing of that: a connection
  is never made to a name the guest wrote.
- Where `on_connect` sends a connection (`ConnectVerdict::To`), `deny` and the
  sandbox's own rules (`Sandbox::network_rules`) still hold, since the kernel
  asked those rules only about the address the guest gave. A name is resolved
  by the network under the policy, and one of its addresses that they admit
  is taken, IPv4 first (`reach`).
- The name is the one a server acts on. A TLS hello names it with one
  `server_name` extension that has one host name. An HTTP request names it
  with one `Host`, when it asks for a path: a request whose target is a URL is
  for a proxy, which the guest connected to. Anything else names nothing, and
  neither does a name whose last label is a number, which a resolver reads as
  an address.
- A refusal is a reset, since the connection was open: the guest's `connect`
  returned, and its next read fails with `ECONNRESET`. A name that does not
  resolve, a connection that cannot be made, a function that fails or takes
  too long and a sandbox that closes all end a held connection the same way.
- For a held connection, a plain closure given to `on_connect` is called on
  the client's runtime, and not on the guest's thread.
- A held connection is one of the 4096 words a policy awaits. It holds what the
  guest wrote, which is no more than a socket's buffers take.
- A guest that closes its socket before it wrote has no connection made. One
  that wrote first has what it wrote sent on, if that takes no more than five
  seconds from then: nothing of the guest's bounds that work anymore.
- Only TCP is sniffed, and only what a connection begins with. The requests
  that follow on an HTTP connection are not read, and HTTP/3, which is UDP to
  port 443, is asked about as any UDP flow.

With `Dns::Host` the guest sends its questions to the host's name servers
itself, so a policy sees them as UDP flows to port 53 and never as questions.

A route's key is a name, or `*.name` for the names under it, with `:port` when
the route is not for port 80. The route that spells out most of the name wins,
and a key given again replaces the earlier one. A string route sends
`http://HOST/path?q` on as `BASE/path?q` through the client's `HttpClient`, from
the host and not through the network the routes wrap, so no policy sees where it
goes: a route reaches what the guest cannot, and is an opening written on
purpose. It carries the method, the body and the headers that are not about one
connection, and bodies stream both ways. A function is
`Fn(net::Request) -> impl Future<Output = Result<net::Response>>`, where the two
are `http::Request<net::Body>` and `http::Response<net::Body>` and a `Body` is
bytes or a stream. Its future is dropped when the guest resets the connection or
closes its socket, or the sandbox closes. A function that fails or panics
answers `500`, and a forward that fails `502`, neither with the reason. A
request whose path would leave the route's URL (`/../x`, however it is written)
is answered `400` and not sent. A key or URL that cannot be read fails `create`
with `InvalidArgument`.

`src/wasix/routes_layer.rs` turns each map into a kernel `Backend`:

- It answers the DNS question for a routed name with an address of its own, from
  `250.0.0.0/15`, one per name and never the same for two names of one sandbox.
  The block is part of `240.0.0.0/4`, which was never assigned, so no public
  name has one of its addresses; `198.18.0.0/15`, the block kept for tests, is
  where proxies that answer DNS with made-up addresses take theirs from. An
  answer of the wrapped network that has an address of the block all the same
  loses it, and is `SERVFAIL` when it has no other: in the sandbox such an
  address means a routed name. The names under one layer's `*.` patterns are
  counted to 4096, past which a new one is answered `SERVFAIL`.
  The address is IPv4, so the name's AAAA question has no answer, and a
  question for another record type (`MX`, `TXT`, `HTTPS`) goes to the wrapped
  network.
  This is why routes need `Dns::Builtin`, and why `offline()` with routes has
  the machine's DNS server, where the routed names are the only names.
- A connection to such an address on a routed port is served on the host by
  `routes_layer/server.rs`, over an in-memory stream pair
  (`wlk_vnet::MemoryStream`). A connection on another port goes on to the
  wrapped network under the real name, so `https://deb.debian.org` still
  reaches Debian when `http://deb.debian.org` is routed. The socket's options
  are kept for the real connection (`PendingStream::keeping_options`). A
  datagram to the address fails with `EHOSTUNREACH`, so a client that tries
  HTTP/3 first falls back to TCP.
- A policy under the routes never sees a routed name. A policy around them, and
  `network_rules`, are asked first and must admit the name. They see the
  name's address in the sandbox, not its real one, so a connection that goes
  on is decided once more with the real name and address: by `network_rules`
  in the layer, and by the policies around it as layers of their own on that
  path (`layered` in `src/wasix/mod.rs`). `deny(["private"])` around a route
  therefore still refuses a routed name's other ports when the name is a
  private host's.

The server is the SDK's own, on `httparse`: it reads no clock and names no
executor, so it is the same code wherever the kernel runs. It reads a head
across several reads, up to 64 KiB and 100 headers; frames bodies by
`Content-Length` and in chunks, both ways and as streams; answers
`Expect: 100-continue` when the body is first read; keeps the connection for the
next request until either side says `Connection: close`; and still answers a
guest that shut its write side, while one that closed its socket has its answer
dropped. A body the answer left unread is read past when at most 256 KiB of a
known length are left; otherwise the connection ends with the response, which
says so. It frames responses itself, so a function's `Content-Length`,
`Transfer-Encoding` and `Connection` are not sent, and a response it cannot
finish ends in a reset, so no guest takes the part of a body for the whole. It
refuses what it cannot serve (`400`, `417`, `431`, `501`) and does not switch
protocols: no WebSocket, no HTTP/2, no TLS.

A sandbox has one network. The runner builds one kernel `Net` when the sandbox
is created (`sandbox_network` in `src/wasix/mod.rs`), and every command's machine
runs on it: the commands share its loopback and its ports, so a server one
command starts is reachable from another at `localhost`, and a port one of them
holds is taken for the others. A layer's state is the sandbox's too.

`publish` and `auto_publish` (`AutoPublish::{Off, Loopback, SameAddress}`, `Off`
by default) need `host()`. A published host address is bound when the sandbox is
created and released when it closes, so an address that is taken fails `create`,
and commands run one after another, or at once, under one publication. A
connection that arrives while no command listens on the guest port is reset.

`Sandbox::ports` probes guest listeners through the runner; without a runner or
a network it returns `CapabilityUnavailable`. On `host()` and `offline()` the
runner asks the sandbox's network whether a program listens on the port
(`Net::inbound_sink(..).poll_room`), so a private listener is seen and no
connection is made. With a provider it opens and closes one connection through
the provider.

`Sandbox::connect(port)` reaches a guest's TCP server with no host port. The
runner (`Runner::connect_tcp`) makes a stream pair in memory
(`wlk_vnet::MemoryStream`) and hands one end to the guest's listener with
`Net::inbound_sink(..).incoming`, the call a published port makes for each
connection its host listener took. A listener on the IPv4 wildcard or loopback
address is asked first, then one on the IPv6 ones. The connection is one from
the host's loopback, on a port the runner counts up from 49152, so the guest is
shown the peer a published port shows for the host's own clients: loopback when
its listener is on loopback, and otherwise the address the sandbox knows the
host's loopback by, which is the gateway when the namespace has an uplink. With
no listener the call fails with `ConnectionRefused`. With one whose queue is
full it waits on the listener's room queue (`poll_room`), again each time
another connection took the room it was woken for, and it never waits for a
server to start, which `Ports::wait` does. It works on `host()` and `offline()`
whatever layers are around them: a layer decides what leaves the sandbox, and
this never does. With a provider, or without a network, it returns
`CapabilityUnavailable`. The host's end is a `net::GuestStream`, tokio's
`AsyncRead` and `AsyncWrite` over the stream; dropping it closes the connection.

`Sandbox::fetch(request)` sends one HTTP/1.1 request over such a connection
(`src/wasix/fetch.rs`). The URL's port picks the guest port, and its host is
only the `Host` header. The client writes the request's body with its length,
or in chunks when the length is not known before the body is read, and reads
the response's head while it still writes: a server that answers early is
heard, and neither side waits on a full buffer for the other. The response's
body is read off the connection as its caller reads it, framed by
`Content-Length`, in chunks or by the connection's end, and the connection
closes with it. Nothing is spawned for a request: its future does the work,
and then its body. A redirect is returned as it is, and nothing times a
request. The client shares its reader and decoder with the routes' server
(`src/wasix/http1.rs`), and is compiled wherever the runner is, so `fetch`
also works on a client that builds no layers.

`Network::provider` takes a `NetworkProvider` (`src/network_api.rs`);
`HostNetwork` is the built-in one. Providers are written against the kernel
workspace's network vocabulary (`BackendStream`, `BackendDatagram`, `Pollable`,
`WaitQueue`, errno-valued `NetworkError`). The contract, documented at the top
of `network_api.rs` and in the crate README, is strict about ownership: once a
factory accepts work it returns the owning handle in that poll; every resource
has an asynchronous `close` that joins its real retirement; a dropped wait
subscription is not a cancellation; data-plane methods must not block or
re-enter a WLK network. Configured providers receive the original lookup name
and service port for DNS.

With a provider each command's machine gets a view of the sandbox's `Net`
(`Net::view`): the same namespace, with the command's own `ProviderNetwork` as
its backend. The command's provider work is still cancelled and joined when the
command ends, and a sibling's is not touched. The adapter hands every bind and
connect to the provider, loopback included, so `localhost` between the commands
is what the provider makes of it; what the namespace adds is one port space,
checked after the provider answered.

`network_rules` applies the kernel's `NetworkPolicy` trait (re-exported as
`NetworkRules` and `Direction`) inside the namespace, on any network with an
exit. The kernel asks it about the address the guest gives, so the layers that
connect elsewhere for the guest ask it again: a policy about where `on_connect`
sends a connection, and a route about the real address of a routed name a guest
connects to on a port with no route. A route's own requests leave outside it.
`wasmer run --net=<rules>` uses it for inbound addresses, which a `policy`
layer does not see, and makes its outbound rules a policy's patterns.

The Python package has the same functions in `wasmer_sdk.net` (`host()`,
`offline()`, `policy(inner, allow=, deny=)`, `routes(inner, {...})`), and
`publish=` and `auto_publish=` on `sandboxes.create`. `network="host"` and
`"disabled"` are the two modes that came before. They cross `lib/sdk/uniffi` as
one `NetworkOptions` record.

A Python route is a URL or a function from a `Request` to a `Response`, plain or
`async def`. A function crosses as a `RouteHandler` (`lib/sdk/uniffi/src/routes.rs`):
the core hands it the request and a `RouteReply` and does not wait, and Python
runs the function on the event loop the sandbox was created on and answers
through the reply (`_routes.py`). UniFFI's own async callbacks are not used,
because they run on one event loop per process. A request that is dropped cancels
its call. The request's body is read whole before the call, up to 64 MiB, past
which the guest is answered `413`, and the bodies that the functions of one
network hold at once up to 256 MiB, past which a request is answered `503`
(`net::BodyRoom`, which the JavaScript bindings use too); the response's body is
bytes.

## How `wasmer run` maps onto the SDK

`wasmer run` (`lib/cli/src/commands/run/`) builds a `Wasmer` client, a sandbox and
one command with inherited stdio, forwards host signals to the process, and exits
with its status. `machine.rs` holds the mapping; `extensions.rs` builds the
extensions.

| `wasmer run` | SDK |
| --- | --- |
| registry endpoint, login token, `--use`/`--include-webc`, `--offline` | `RegistryConfig` (`endpoint`, `token`, `download_tokens` from `tokens_by_authority`, `local_packages`, `offline`) |
| `--disable-cache` | `CacheConfig::compiled_modules = false` |
| backend flags (`--cranelift`, `--llvm`, `--singlepass`, `--v8`), `--enable-*` | `WasmerConfig::engine`: a factory that adds the flags to the features, picks a backend, and keeps one engine per backend (`engine_factory`) |
| `--deny-multiple-wasi-versions`, experimental-import checks | `WasmerConfig::validate_module` |
| progress bar | `WasmerConfig::module_progress`, `PackageLoadOptions::on_progress` |
| its own root and `cwd` | `SandboxBuilder::workspace(false)`, `Command::default_dir` |
| `--volume host:guest` | `mount_host_dir`; a relative guest path is made absolute under `/` first |
| a host script (`#!`) | mounted read-only, then `sandbox.command("/guest/path")` |
| `--map-command` | `override_command`: an in-memory package whose commands win |
| a module file | `Sandbox::command_wasm`, with `Command::arg0` |
| network | `net::Network::host()` (requires a native Unix client) |
| `--net-allow <pattern>`, `--net-deny <pattern>` | one `policy` layer around `host()`; a bad pattern fails before the sandbox is made (`Policy::check`) |
| `--net=<rules>` | outbound rules: patterns of that policy, which then has an `allow` list; inbound rules: `network_rules` |
| `--net-route <host>=<url>` | `route`, around the policy: the route's requests leave outside the lists. Needs `--dns=builtin` |
| `--publish`, `--auto-publish` (default `same`) | `publish`, `auto_publish` |
| `--user`, `--no-init`, `--dns`, `--http-client`, `--hostname`, `--uname-*` | `Wasix::new()...`, given with `extension` |
| `--experimental-gui`, `-webgpu`, `-media`, N-API | instance extensions; see [extensions.md](extensions.md) |
| terminal | `Stdio::Inherit`, `Command::host_console`, `wasix::terminal` for raw mode and job control |
| signals, triple Ctrl-C | `ProcessHandle::{signal, signal_foreground, foreground_pending, hang_up_console}` |

A failed registry query is `Error::PackageQuery` (same code as `PackageLoad`);
`wasmer run` reports it as "Unable to find … in the registry", and checks
whether a volume hides the command it was asked for.

What stays in the CLI: flag parsing, plain-WebAssembly runs and `--invoke`, the
progress spinner, raw mode and job control, the open-file limit, and explaining a
command that a volume hides.

### Plain WebAssembly

The CLI asks `Wasix::runs_wasm` / `runs_module` whether a module imports WASIX
v2, WASIX v1 or WASI preview1. For other modules, the CLI uses `PlainInstance`
with the same instance extensions. This lets it call an export on a module without memory and print
its return values. A WASIX command needs an exported memory and returns a
process exit status. See [Plain WebAssembly](extensions.md#plain-webassembly).

### The CLI names no kernel crate

`lib/cli` depends on `wasmer-sdk` (features `sys`, `wasix`) and on no `wlk-*` or
`wasix-*` crate. The pass-throughs that make this possible are `Wasix::runs_wasm` and
`runs_module` (the facade's import checks; a wasm64 v1 module is
`Error::InvalidArgument`), `wasix::terminal` (re-exports of
`wasix_runtime::terminal`), and `Wasix::precompile` for `wasmer compile`. A
dynamically linked main can run from a compiled artifact after the original
Wasm file has been removed. The loader reads its linking metadata from the
compiled module. Side modules still need to be available in the guest
filesystem. See [the load sequence](../../lib/wasix/dylink/README.md#how-a-module-is-loaded).

The CLI accepts the `host-net` and `wasm-c-api` features for compatibility.
It selects native networking for every WASIX sandbox and always provides
the guest wasm C API imports. On Windows the SDK rejects this networking
policy during sandbox creation, even when the program needs no sockets.

Options the kernel does not support are rejected up front
(`reject_options_unsupported_by_the_machine`): `--enable-async-threads`,
`--enable-cpu-backoff`, `--entrypoint` for a non-package, `--invoke` of anything
other than `_start` for a WASIX program, and `--coredump-on-trap`.

## C API

`wasmer-c-api-wasix` is the product `libwasmer`. It re-exports every `wasm_*`
and `wasmer_*` function of the engine's `wasmer-c-api` and adds the non-standard
`wasi_*` API, which runs WASI preview1 and WASIX32 guests on the v2 kernel through
the v1 adapter. The engine's C API depends on no WASIX crate: the WASI layer plugs
into its stores through the Rust-only hooks of its `extensions` feature.

The layer (`src/wasi/layer.rs`) is installed on a store with its first WASI
environment. It shares the store, installs itself as the store's hooks, and owns
a tokio runtime and a `LocalSet`. From then on every outermost `wasm_func_call`
on that store runs as an async call that the layer drives to its end, because
WASI imports are async host functions. An environment's start function runs as a
host entry; an `exec` is continued by the call it ended. A store stays on the
thread that made it.

`lib/c-api-imports-extension` provides the guest-side wasm C API imports
(`wasm_c_api_v0`) as `WasmCapiExtension`; see
[extensions.md](extensions.md#n-api-and-the-wasm-c-api). Building and testing the
C API is in [build.md](../workflows/build.md) and the crate
[README](../../lib/c-api-wasix/README.md).

## Swift

`lib/swift` exposes `run_package`, which runs a package's resolved entrypoint on
the `wasix-runtime` facade (including WASI preview1 and WASIX v1 guests), with
dependencies from the public registry. It captures stdout, supplies empty stdin
and discards stderr. Native macOS support targets macOS 13 and newer. See
[lib/swift/README.md](../../lib/swift/README.md).

## Python and JavaScript

- **Python** (`lib/sdk/python`): a handwritten, typed API over the UniFFI facade
  `wasmer-sdk-uniffi` (`lib/sdk/uniffi`). The facade gives every sandbox the
  wasm C API extension; its opt-in `napi-v8` feature also gives N-API (it needs
  a C++ toolchain that compiles V8's headers, which Ubuntu 22.04's libstdc++ 11
  cannot). See [lib/sdk/python/README.md](../../lib/sdk/python/README.md).
- **JavaScript** (`@wasmer/sdk`, `lib/sdk/js`): `wasmer-sdk` compiled to `wasm32`
  with default features off and `wasix` and `js` on, given a `Runtime` whose
  executor is a pool of Web Workers. Guest imports run through JSPI. A syscall of
  a guest that cannot suspend (beneath a JavaScript frame, as an N-API callback
  runs it) blocks its worker instead of failing
  (`wlk_host::set_thread_blocking`, registered at start), and the in-memory
  `Directory` answers on the caller's thread, with no service round trip. The
  bindings implement `wlk_host::Host` and `Executor` for that pool. See
  [lib/sdk/js/README.md](../../lib/sdk/js/README.md) and
  [browser.md](browser.md).

The Python and JS bindings expose `package`, `file`, `env`, `network`, `publish`
and `auto_publish` of the sandbox builder; the other sandbox and `Wasix` options
are Rust-only. The SDK's
`sys` and `js` engine backends must never be enabled in one Cargo invocation.

In JavaScript a network is described by the functions `host()`, `offline()`,
`policy(inner, rules, options)` and `routes(inner, map)`, which the bindings
turn into a `net::Network`. The lists and the string routes are matched in Rust,
in the workers, and call nothing on the main thread. In Node.js the bindings' runtime implements
`open_host_network` (`lib/sdk/js/bindings/src/node_network.rs`). A guest's system
calls run in the pool's workers and a JavaScript object stays on the thread that
made it, so the backend a sandbox gets only queues what its programs ask for,
and one task on the main thread, which holds the client's `NodeNetworkBridge`
(`lib/sdk/js/src/node-network.ts`), does it:

- A connection is a `net.Socket` and an in-memory stream (`MemoryStream`) between
  the guest and the task, which copies between the two. The guest's socket is
  `Connecting` (`PendingStream`) until Node has connected. Each connection waits
  for its own guest and its own socket, so a guest that leaves one connection
  unread holds up no other, and neither side buffers without bound: the stream
  is the kernel's bounded queue, Node's writes wait for `drain`, and the bridge
  pauses a socket that holds 1 MiB the guest has not read.
- A name's addresses and an address's name come from `node:dns` (`lookup`,
  `lookupService`), which tells no TTL: an answer holds for 30 seconds and a
  name without one for 5, as the kernel's host resolver gives. At most 256
  lookups of one sandbox wait at a time.
- A published port is a `net.Server` or a `node:dgram` socket of the bridge.
  `Backend::publish` tells at once whether the host has the address, and Node
  tells later, on the main thread. So the bindings bind the addresses of
  `publish` before the sandbox is made (`NodeNetwork::bind`, from the builder's
  `start`), which is where a taken address fails `create`, and the backend takes
  them over when the SDK publishes. For a port that `autoPublish` publishes, the
  guest's thread waits in `listen` or `bind` for the main thread's answer
  (`NodeHost::bound`).
- The task gives the guest each connection a listener took, as a `MemoryStream`,
  once the guest's listener has room (`InboundSink::poll_room`), and resets it
  when no program listens. Node takes connections off the host's queue as they
  arrive, so the ones the guest's listener has no room for wait at the bridge,
  up to 4096 of them whatever backlog the guest asked for, and one more is
  reset. A published UDP socket's datagrams wait in two queues of 1 MiB between
  the guest's socket and the task, and one that finds its queue full is dropped.
- Each sandbox has a number at the bridge (`Prepared`), which its listeners and
  UDP sockets are held under. Closing the sandbox closes them before `close`
  returns (`closeGroup`), so the host has the addresses back then.
- UDP that a guest starts, on a socket that is on no published port, fails with
  `ENETUNREACH`, and no DNS message is forwarded.
- A sandbox's connections and lookups end when the sandbox closes, and the task
  ends when the client shuts down.

`sandbox.ports.wait` is `Ports::wait`, on every target, and `sandbox.connect`
and `sandbox.fetch` are `Sandbox::connect` and `Sandbox::fetch`. The guest's
threads wake the main thread's task through the stream's wait queue, as they
wake the routes' server. `connect` gives the stream's two halves as the classes
a process's `stdout` and `stdin` are, and a `close()` from JavaScript ends a
read or a write that waits (`Closed` in the bindings). `fetch` takes what the
global `fetch` takes: `src/index.ts` reads the request's body whole, and builds
the `Response` around a stream that reads the body off the connection
(`FetchedCore`). An abort drops the request's future, or its body, which
closes the connection.

In Python they are `SandboxCore::connect` and `fetch` of the UniFFI crate.
`fetch` uses the records a route's function is called with (`RouteRequest`,
`RouteResponse`), so both bodies are whole, and a response's is held up to
64 MiB. These calls wait on a guest, which may never answer, so each runs as a
task that ends when its call is dropped (`RuntimeContext::until_dropped`):
cancelling the `await` closes the connection, where the SDK's other calls run
on detached. A stream's read is two calls, `read`, which keeps what it read on
the connection, and `take_read`, which hands it over and cannot be cancelled,
so a read that is cancelled after it read loses no bytes: the next one finds
them. A process's `stdout` and `stderr` are read the same way (`fill_stdout`
and `take_stdout`, `fill_stderr` and `take_stderr`), and a read of theirs that
is cancelled while it waits takes nothing of what the process writes next.
`read_stdout` and `read_stderr` are the two calls in one, for a binding that
does not cancel its reads.

In a browser the runtime opens no host network.

A policy's `resolve` and `connect` and a route that is a function are JavaScript
functions, which stay on the thread that made them. So they stay in JavaScript,
in the sandbox's `NetworkFunctions` object (`lib/sdk/js/src/network-functions.ts`),
and the description names each by its number. The closures the bindings give
`Policy::on_resolve_async`, `on_connect_async` and `Network::route_fn` hold only
that number and a channel (`lib/sdk/js/bindings/src/network_functions.rs`): they
queue a call for one task on the main thread, which calls the object, waits for
its promise and sends the answer back.

- The object runs the function and checks what it returned, so its promises
  never reject: a policy's function that fails has refused, and a route's
  function that fails is an error, which the routes layer answers with `500`.
- A request's body is read whole in Rust before the call (64 MiB at most, 256 MiB
  for the requests of one sandbox that wait for their functions), by the same
  `net::BodyRoom` as Python's, because a `Request` is built from it. A response's body is pulled from the function's
  stream a piece at a time, each when the guest has taken the one before.
- When the SDK drops the future of a call (the policy's timeout passed, the
  guest closed its connection, the sandbox closed), the task cancels the call in
  JavaScript, which aborts the request's signal and settles the promise at
  once. Nothing of the call stays on the main thread.
- A sandbox's object leaves the task's table when the sandbox closes, when the
  closures of its network are dropped, and when the client shuts down, which
  also ends the task.

## Current limitations

- **Plain WebAssembly cannot be interrupted.** A `PlainInstance` call that loops,
  or waits inside an instance extension, ends only with its thread.
- **Guest CPU parallelism is not configurable.** Guests see the kernel's default.
- **The JS SDK** supports browser TCP egress and name lookups over WISP. It lacks
  browser HTTP ingress, network peers, UDP that a guest starts in Node.js,
  host directory mounts, host-backed workspaces, wasm C API guests and N-API guests. These fail
  with `CAPABILITY_UNAVAILABLE`, and UDP with `ENETUNREACH`.
  The N-API limitation applies to guests requiring the native provider.
  For the worker's JavaScript engine, grant [`napi`](../../lib/sdk/js/README.md#browser-extensions)
  when creating the sandbox.
- **C API WASI layer:**
  - `wasi_env_new` fails on a store of the V8 engine: the layer exists only for
    native engines.
  - A `wasm_func_call` made from a host callback runs inside the outer call and
    is not driven by the layer, so a WASI import that is not ready traps there.
    `wasm_instance_new` runs a module's start function synchronously, with the
    same limit.
  - The layer refuses to block inside another async runtime, and an environment
    deleted inside one is not deactivated.
  - `wasi_env_set_memory` panics: it is unsupported.
  - WASIX64 (`wasix_64v1`) is rejected.
- **Swift** and the C API use the facade directly, so SDK features (registry
  configuration, sandboxes, extensions) do not apply to them.

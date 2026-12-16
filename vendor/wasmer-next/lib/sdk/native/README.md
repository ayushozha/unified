# `wasmer-sdk` for Rust

Build package-first WASIX sandboxes directly into a Rust application. The SDK
owns package resolution, caching, sandbox filesystems, command execution, live
process streams, networking, and termination on top of Wasmer.

## Module digests

Raw modules can reuse a digest computed by their caller:

```rust
let package = wasmer.packages()
    .load(wasmer_sdk::PackageSource::wasm_module(bytes, sha256))
    .await?;
```

The digest must be the SHA-256 of those exact bytes. The SDK still checks
the module format and `_start` export. Embedders that have already checked
both can use `PackageSource::module(bytes, sha256, true)`. Package identities
include module digests, commands, entrypoints, and files under a versioned
domain, so all byte-source entry points resolve to the same identity.

## Package download progress

```rust
use wasmer_sdk::{PackageLoadCancellation, PackageLoadOptions};

let cancellation = PackageLoadCancellation::default();
let packages = wasmer.packages().load_many_with_options(
    ["wasmer/bash", "python/python"],
    PackageLoadOptions::default()
        .cancellation(cancellation.clone())
        .on_progress(|p| println!("{:?}: {:?}%", p.phase, p.download.percent)),
).await?;
```

The existing `load` remains unchanged. `load_with_options` reports a single
load; `load_many` uses default options. A sandbox builder accepts
`.on_package_progress(callback)`, and dynamic installation accepts
`install_package_with_options`. Dropping a pending load future or calling the
cancellation token cancels its interest. Callbacks run outside SDK locks on the
polling task and must not block or panic.

Progress is a snapshot, not a delta. `download` contains downloaded bytes, an
optional total, and an optional percentage from 0 to 100. Totals include the
unique required package artifacts and their dependencies, weighted by bytes.
Unknown sizes stay indeterminate. Counts describe decoded package bodies;
SDK cache hits and local sources add zero download bytes. An entirely cached
or local load reports 0 bytes of 0 and 100%.

The phases are `resolving`, `downloading`, `loading`, and `ready`. Downloading
can overlap resolution. 100% means the transfer is complete; await the load
before using the package. The callback does not cover SDK initialization,
guest execution, or guest `npm`/`pip` downloads. The final `ready` snapshot is
delivered before a successful load returns, with no callbacks after settlement.
Errors use the existing load error channel and do not emit `ready`.

Batch results preserve input order. Concurrent loads on the same client share
in-flight downloads. Cancelling one caller does not interrupt other callers;
cancelling the last subscriber stops its acquisition. Callbacks are serialized
per operation, coalesced to about ten byte updates per second, with phase changes
and completion delivered promptly. Keep callbacks short.

## Use the crate

This native SDK is maintained in the public `wasmer-next` workspace and is
not published to crates.io. Depend on its source by path:

```toml
[dependencies]
wasmer-sdk = { path = "../wasmer-next/lib/sdk/native" }
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
```

WASIX, which runs a sandbox's commands, is the `wasix` feature, on by default. A
dependency that sets `default-features = false` has to name it
(`features = ["sys", "wasix"]`): without it a sandbox holds packages and files and
cannot run a program, and `PlainInstance` still runs plain WebAssembly.

The SDK takes the kernel workspace's crates from `wlk/` by path. Package archives
may be WebC v2 or v3.

## Extensions

An extension gives a sandbox's guests more than plain WebAssembly does. A sandbox
takes any number of them through `SandboxBuilder::extension`:

```rust
use wasmer_sdk::wasix::{Dns, Wasix};

let sandbox = client
    .sandboxes()
    .create()
    // WASIX runs the sandbox's commands. A sandbox that is given none uses the default.
    .extension(Wasix::new().user(1000, 1000).dns(Dns::Host))
    // An instance extension gives every instance of those commands its imports.
    .extension(my_extension)
    .package(package)
    .await?;
```

- **WASIX** (`wasmer_sdk::wasix::Wasix`) is the system interface. It compiles the
  program, creates its processes and threads, and ends them. Its options are the
  machine's own: `user`, `init`, `uname`, `dns` and `http_client`.
- **An instance extension** is anything that implements `InstanceExtension`, from
  the `wasmer-extension` crate, which the SDK re-exports. It adds its imports to each
  instance and gets the instance and its memory. The GUI, WebGPU and media crates
  each provide one. `extension_per_command` makes one for each command, where
  `extension` shares one among them. Its factory gets the command's
  `CommandScope`, where an extension asks the runner for what goes beyond one
  instance: engines of the command's own, a call when it is killed, the stack of
  its guest threads, a compiler. N-API and the wasm C API are given that way:
  `extension_per_command(WasmCapiExtension::for_command)`, from
  `wasmer-c-api-imports-extension`, and `NapiExtension::for_command`, from
  `wasmer-napi`. The SDK gives a sandbox neither by itself.

Plain WebAssembly, a module with no system interface, runs outside a sandbox:
`PlainInstance::new(&mut store, &module, &extensions)` takes the same instance
extensions. `Wasix::runs_module` tells which of the two a module is.

[docs/architecture/extensions.md](../../../docs/architecture/extensions.md) has the
design, and [docs/architecture/sdk-and-cli.md](../../../docs/architecture/sdk-and-cli.md)
how the SDK is put together.

## Load or create a package from Wasm

For a single raw WASI/WASIX module, use
`wasmer.packages().load(wasm_bytes).await?`, where `wasm_bytes` is a `Vec<u8>`
or `bytes::Bytes`. Byte sources detect Wasm or WEBC by their contents. A raw
module must export `_start` and gets one command and entrypoint named `main`
automatically. WEBC commands and entrypoints are preserved. Use
`sandbox.command(package)` to run the package entrypoint.

An initial native command may have no imports. It must export linear `memory`
and `_start`; `_initialize`, when present, runs first. A normal return succeeds
with status zero. This entry convention does not change guest `execve` admission.

`Packages::create` builds a package directly from owned module bytes and files,
without a WEBC archive or registry request:

```rust
use wasmer_sdk::{PackageCommandDefinition, PackageDefinition};

let package = wasmer.packages().create(PackageDefinition {
    modules: [("app".into(), wasm_bytes.into())].into(),
    commands: [("hello".into(), PackageCommandDefinition {
        module: "app".into(),
    })].into(),
    files: [("/data/config.json".into(), b"{}".to_vec().into())].into(),
    ..PackageDefinition::default()
}).await?;
let sandbox = wasmer.sandboxes().create().package(package.clone()).await?;
let output = sandbox.command(package).arg("--help").run().await?;
sandbox.close().await?;
```

`wasm_bytes` can be a `Vec<u8>`. Command modules export `_start`; they can use
supported WASI/WASIX imports or be import-free. A sole command is the inferred
entrypoint; for multiple commands, set `entrypoint` or select a command by name.
Files use canonical absolute guest paths and private execution overlays. Use
the sandbox workspace for persistent writes. Definitions with changed commands
or files have distinct package identities even when they share module bytes.

## Run Python inside Wasmer

```rust
use wasmer_sdk::{Result, Wasmer};

#[tokio::main]
async fn main() -> Result<()> {
    let wasmer = Wasmer::new()?;
    let sandbox = wasmer
        .sandboxes()
        .create()
        .package("python/python@=3.13.20")
        .file(
            "main.py",
            b"print(sum(n * n for n in range(10)))".to_vec(),
        )
        .await?;

    let output = sandbox
        .command("python")
        .arg("/workspace/main.py")
        .run()
        .await?;

    println!("{}", output.text()?);
    Ok(())
}
```

Package strings can be passed directly to the sandbox builder. Load through
`wasmer.packages().load(...)` first when the application wants to inspect or
reuse a `Package`.

`Command::run()` returns `ProcessExitError` for a non-zero exit, termination,
or timeout. Use `Command::output()` when an unsuccessful outcome is expected
and should be inspected as an `Output`. Spawned-process `wait()` likewise
returns the outcome without checking it.

Live processes use Tokio I/O:

```rust
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use wasmer_sdk::Stdio;

let mut process = sandbox
    .command("python")
    .args(["-u", "-c", "print(input())"])
    .stdin(Stdio::Piped)
    .stdout(Stdio::Piped)
    .spawn()
    .await?;

let mut stdin = process.take_stdin().expect("piped stdin");
let mut stdout = process.take_stdout().expect("piped stdout");
stdin.write_all(b"hello\n").await?;
stdin.close().await?;

let mut bytes = Vec::new();
stdout.read_to_end(&mut bytes).await?;
let result = process.wait().await?.check()?;
```

## Networking and caching

A sandbox has no network unless it is given one. A network is a description
built by chaining: an exit, which says where traffic leaves, and the layers
around it, which decide what reaches it. The sandbox's network is made when the
sandbox is created, and its commands share it: a server one command starts is
reachable from another at `localhost`.

```rust
use std::net::SocketAddr;
use wasmer_sdk::{PortProtocol, net::{Network, Policy}};

let network = Network::host().policy(
    Policy::new()
        .allow(["registry.npmjs.org:443", "*.githubusercontent.com"])
        .deny(["private"]),
);
let sandbox = wasmer
    .sandboxes()
    .create()
    .package("wasmer/edgejs-quickjs@0.1.0")
    .network(network)
    .publish(SocketAddr::from(([127, 0, 0, 1], 8080)), 80, PortProtocol::Tcp)
    .await?;
```

- `Network::host()` is the host's sockets and resolver, on Unix with the `sys`
  feature. Guest listeners stay private unless `publish` forwards a host address
  to them or `auto_publish` mirrors them. A published address is bound when the
  sandbox is created and released when it closes.
- `Network::offline()` has loopback only, and the names its routes and its
  policies' functions answer.
- `.policy(Policy)` takes `allow` and `deny` lists of patterns,
  `[tcp://|udp://]target[:ports]`, where the target is a name, `*.name`, `*`, an
  address, a CIDR block, or one of `private`, `loopback` and `link-local`. `deny`
  is checked first, and with an `allow` list everything else is refused. A name
  admits its DNS question and connections to the addresses it was answered with.
  A refused connection fails with `EPERM` in the guest.
- `NetworkPolicy::Host` and `NetworkPolicy::Native` are `Network::host()`. To
  show every guest listener on the host, as the older host bridge did, add
  `.auto_publish(AutoPublish::SameAddress)`.

A policy's functions decide what its lists leave open:

```rust
use std::net::IpAddr;
use wasmer_sdk::net::{ConnectVerdict, Network, Policy, ResolveVerdict, Transport};

let database: IpAddr = "198.51.100.5".parse()?;
let network = Network::host().policy(
    Policy::new()
        .deny(["private"])
        // Each DNS question: `true`, `false`, or the name's addresses.
        .on_resolve(move |question| match question.name.as_str() {
            "db.internal" => ResolveVerdict::Answer(vec![database]),
            name => name.ends_with(".example.org").into(),
        })
        // Each TCP connection and UDP flow: `true`, `false`, or where it goes instead.
        .on_connect(|connection| match (connection.transport, connection.port) {
            (Transport::Tcp, 443) => ConnectVerdict::Pass,
            (Transport::Tcp, 80) => ConnectVerdict::to("proxy.internal", 3128),
            _ => ConnectVerdict::Refuse,
        }),
);
```

- `deny` cannot be undone: it also holds for the addresses `on_resolve`
  answers with and where `on_connect` sends a connection, so here the proxy
  and the database have public addresses. What `allow` matches never calls a
  function.
  With a function, what the lists do not match is the function's to decide,
  also under an `allow` list.
- `connection.name` is the name the guest resolved `connection.address` from,
  through this policy, when there is one.
- On ports 443 and 80, or the ones `Policy::sniff` names, a connection is open
  for the guest before it is decided, so a refusal resets it. When the host the
  guest writes first (the server name of its TLS hello or the `Host` of its
  HTTP request) is a name this policy answered with `connection.address`,
  `connection.name` is that name and `connection.name_source` says which: it
  picks among the names of one address, as behind a CDN. The guest's word
  counts for nothing more. The connection goes to `connection.address`, and
  the lists decide by the address.
- A plain closure is called on the guest's thread and must not block.
  `on_resolve_async` and `on_connect_async` take a function that returns a
  future: the guest's question or connection waits for it, up to
  `Policy::timeout` (10 seconds), and a refusal is still `EPERM` where the
  port is not sniffed. A function that panics or takes too long refuses.
- Where `ConnectVerdict::To` sends a connection, `deny` and the sandbox's own
  rules (`network_rules`) still hold. `allow` and the functions are not asked
  again, and the guest is not told.

Routes answer the HTTP requests a guest sends to a name, from the host:

```rust
use wasmer_sdk::net::{Body, Network, Response};

let network = Network::host()
    .policy(Policy::new().allow(["pypi.org:443"]).deny(["private"]))
    // `http://deb.debian.org/path?q` is sent on as `https://mirror.example/debian/path?q`.
    .route("deb.debian.org", "https://mirror.example/debian")
    .route_fn("api.local", |request| async move {
        let asked = request.uri().path().to_owned();
        Ok(Response::new(Body::from(format!("you asked for {asked}"))))
    });
```

- A key is a name, or `*.name` for the names under it, with `:port` when the
  route is not for port 80. The route that spells out most of the name wins.
- A string forwards the request through the client's HTTP client, with its
  method, body and headers. It leaves from the host and not through the network
  the routes wrap, so no policy sees where it goes: a route reaches what the
  guest cannot.
- A function gets a `net::Request` (`http::Request<Body>`) and returns a
  `net::Response`. A `Body` is bytes or a stream (`Body::from_stream`), and
  streams both ways. A function that fails answers `500`.
- The guest resolves a routed name to an address only its sandbox sees. A
  connection to it on a port without a route goes on under the real name, so
  `https://deb.debian.org` still reaches Debian here. A policy around the
  routes decides that connection by the real address.
- Routes are plain HTTP/1.1: no TLS, no WebSocket. They wrap `host()` or
  `offline()`, on Unix with the `sys` feature, and need the machine's own DNS
  server (`Dns::Builtin`, the default). A policy around routes must admit the
  routed names.

Custom native transports implement [`network_api::NetworkProvider`](src/network_api.rs):

```rust
use wasmer_sdk::{net::Network, network_api::HostNetwork};

let provider = HostNetwork::new().expect("initialize native network reactor");
let sandbox = wasmer.sandboxes().create()
    .package(package)
    .network(Network::provider(provider))
    .await?;
```

The SDK-owned factories use canonical WLK `BackendStream`, `BackendDatagram`,
`Pollable` and `WaitQueue`, initialized receive buffers and exact `NetworkError`
(errno) results. A factory may return a TCP handle still in `Connecting` state;
readiness and error checks determine completion. Every resource has its actual
local address and an asynchronous close that joins physical retirement. Explicit
TCP bind returns one `BoundTcp` used by its subsequent connect or listen, while
unbound connect and listen retain separate callbacks.

Once a socket factory accepts work, it returns the existing owning handle in that
poll. Bound sockets can report `EAGAIN` until ready; a pending listener reports it
until it is listening. Their `Pollable` registrations wake the SDK, and their
close futures cancel and join accepted work, including late results. Until a
bound token returns its connected stream or listener, that token owns the pending
operation. A dropped factory future must not leave untracked cleanup work.

Resource `close(NetworkCloseMode::Normal)` preserves ordinary draining/linger.
An explicit process kill/timeout can escalate the same resource with `Cancel` while
both close futures remain owned and join the same actual retirement. Dropping a
public wait subscription does not request cancellation. A consumed bound token's
close retires only that token, leaving its transferred child to its own close owner.

Providers must implement socket options and stream flush explicitly. Fresh UDP
sockets start disconnected with receive-error flags disabled. `recv_packet`
preserves the sender, actual destination and interface in canonical `DatagramInfo`,
including wildcard binds, IPv4/IPv6, empty messages, full length and peek. Publication
receive uses one installed `DatagramReceiver` on each physical socket, replacing pull
reads until its registration is withdrawn. The existing provider driver reports Ready
only after observing an empty receive queue and calls ingress outside transport locks,
with the captured member and actual per-packet interface. This is observation-time
admission, rather than a wire-arrival freshness guarantee. Each owned receive lease joins
withdrawal and accepted callbacks; canceling a borrowed readiness wait does not withdraw it.
Registration-level group readiness remains monotonic, while each member's packet admission
requires its own current ready registration. Provider
controls use the shared `NetworkControl`/`NetworkControlCompletion` DTOs, including
original nanosecond route deadlines and reconciliation errors. Unsupported operations
fail authoritatively; the SDK does not retry another transport.

A provider keeps its unbound `connect_tcp` and `listen_tcp` callbacks separate
from `bind_tcp` and the returned `BoundTcp`, signals readiness through the
supplied `WaitQueue`, maps failures to their exact errno, and implements close
acknowledgement on its driver.
UDP receive installation belongs on that same driver and socket. The
[custom forwarding adapter](tests/network_host.rs) exercises these contracts
against `HostNetwork`; [pending and DNS adapters](tests/network.rs) show
cancellation and original lookup arguments.

`Wasmer::new()` stores registry metadata, packages, and compiled artifacts in
`.wasmer`. Use `Wasmer::with_config(...)` and `CacheConfig` to select another
root. Registry and package data can be shared with Python and Node.js, while
compiled artifacts are partitioned by native target.

## Examples

Run the same guest programs used by the JavaScript and Python SDK examples:

```console
cargo run --locked -p wasmer-sdk --example python
cargo run --locked -p wasmer-sdk --example multiple_runtimes
cargo run --locked -p wasmer-sdk --example edgejs_http
cargo run --locked -p wasmer-sdk --example postgres_psql
cargo run --locked -p wasmer-sdk --example terminal
```

The PostgreSQL example requires `psql` on `PATH`; set `PSQL` or pass its path
after `--` otherwise. The common guest inputs live in
[`../fixtures/`](../fixtures).

## Build and test locally

`rust-toolchain.toml` selects the toolchain:

```console
cargo test --locked -p wasmer-sdk --all-targets
```

Build and test the UniFFI facade ([`../uniffi`](../uniffi)) separately. The
Python package in [`../python`](../python) is generated from it:

```console
cargo test --locked -p wasmer-sdk-uniffi --lib
cargo build --locked \
  -p wasmer-sdk-uniffi \
  --features bindgen-cli
```

The facade gives every sandbox the wasm C API extension. It builds without
native N-API guests by default. Add `--features napi-v8` to give every sandbox
the N-API extension too. It compiles C++ against V8's headers, which the
libstdc++ 11 of Ubuntu 22.04 cannot compile; CI builds it on Ubuntu 24.04. The
Python build script picks the backend itself.

Do not enable Wasmer's `sys` and `js` backends in one Cargo invocation. The
native SDK and JavaScript wasm facade are deliberately built for separate
targets.

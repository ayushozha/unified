# Wasmer SDK for Python

Run Wasmer packages in lightweight, composable sandboxes from Python. The
public API is handwritten and typed; a Python-independent UniFFI library calls
the Rust `wasmer-sdk` underneath.

## Package download progress

```python
packages = await wasmer.packages.load_many(
    ["wasmer/bash", "python/python"],
    on_progress=lambda p: print(p.phase.value, p.download.percent, p.download.downloaded_bytes),
)
```

`packages.load` and `sandbox.install_package` accept the same keyword-only
`on_progress`. `sandboxes.create` accepts `on_package_progress`. Snapshots are
immutable dataclasses and use Python's `None` for an unknown total/percentage.
Callbacks run on the calling asyncio loop. An exception is reported through
the loop's exception handler and detaches the observer without failing the
load. Cancelling the asyncio task cancels its acquisition.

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

## Install

```console
pip install wasmer-sdk
```

Published wheels support macOS and Linux on arm64 and x86_64. One wheel works
across supported Python 3 versions on the same platform because the native
boundary does not use the CPython ABI.

## Load or create a package from Wasm

Load a single raw WASI/WASIX module with
`pkg = await wasmer.packages.load(Path("hello.wasm").read_bytes())`.
Byte sources detect Wasm or WEBC by their contents. Raw modules must export
`_start`; their single command and entrypoint are named `main` automatically.
Run with `sandbox.command(pkg)` or `sandbox.command("main")`. WEBC packages
retain their declared commands and entrypoint.

Create a reusable package from module bytes and optional bundled files:

```python
from pathlib import Path
from wasmer_sdk import PackageCommandDefinition, PackageDefinition, Wasmer

async def run_module():
    async with Wasmer() as wasmer:
        pkg = await wasmer.packages.create(PackageDefinition(
            modules={"app": Path("hello.wasm").read_bytes()},
            commands={"hello": PackageCommandDefinition(module="app")},
            files={"/data/config.json": '{"debug":true}'},
        ))
        async with await wasmer.sandboxes.create(packages=[pkg]) as sandbox:
            print((await sandbox.command(pkg, ["--help"]).run()).text())
```

Creation copies module and file data into an in-memory package without a WEBC
archive. Command modules must export `_start` and run with the existing
WASI/WASIX runner. One command becomes the entrypoint automatically; with
multiple commands, set `entrypoint="hello"` or select `pkg.command("hello")`.
File keys are absolute guest paths without `.` or `..` segments. Package file
writes use private execution overlays; use the sandbox workspace for persistent
data. The result also works with `sandbox.install_package(pkg)`.

## Run Python inside Wasmer

```python
import asyncio

from wasmer_sdk import Wasmer


async def main() -> None:
    wasmer = Wasmer()
    sandbox = await wasmer.sandboxes.create(
        packages=["python/python@=3.13.20"],
        files={
            "main.py": "print(sum(n * n for n in range(10)))",
        },
    )
    output = await sandbox.command(
        "python", ["/workspace/main.py"]
    ).run()
    print(output.text())


asyncio.run(main())
```

The `@=` package-version syntax is an exact pin. Use it when a sandbox must
resolve the same Wasmer package version on every run.

Constructing `Wasmer()` is synchronous. Operations that perform I/O are
awaited. A `wasmer` instance can be reused across multiple sandboxes. For
long-lived applications and tests, use `async with` for deterministic cleanup:

```python
async def main() -> None:
    async with Wasmer() as wasmer:
        sandbox = await wasmer.sandboxes.create(
            packages=["python/python@=3.13.20"],
        )
        async with sandbox:
            output = await sandbox.command(
                "python", ["--version"]
            ).run()
            print(output.text())


asyncio.run(main())
```

`run()` raises `ProcessExitError` for a non-zero exit, termination, or timeout
by default. Pass `check=False` when the outcome is expected and should be
inspected as an `Output`. Spawned-process `wait()` remains unchecked by
default.

Live processes expose asynchronous stdin, stdout, and stderr streams.
`process.stdout.lines()` is an async iterator suitable for servers and agent
loops.

## Networking and caching

Network access is an explicit sandbox capability. A network is built by
chaining the functions of `wasmer_sdk.net`: an exit, `host()` or `offline()`,
and the layers around it. The sandbox's commands share it, so a server one
command starts is reachable from another at `localhost`.

```python
from wasmer_sdk.net import host, policy

sandbox = await wasmer.sandboxes.create(
    packages=["python/python"],
    network=policy(
        host(),
        allow=["pypi.org:443", "files.pythonhosted.org:443"],
        deny=["private"],
    ),
    publish={"127.0.0.1:8080": 80},
)
```

- `host()` is the host's sockets and resolver. Guest listeners stay private
  unless `publish` forwards a host address to a guest port (`{5353: "53/udp"}`
  for UDP on the host's loopback) or `auto_publish="same"` mirrors every port
  the guest listens on. A published address is bound by `create` and released
  when the sandbox closes.
- `offline()` has loopback only, and the names its routes and its policies'
  functions answer.
- `policy(inner, allow=..., deny=...)` takes patterns,
  `[tcp://|udp://]target[:ports]`, where the target is a name, `*.name`, `*`, an
  address, a CIDR block, or one of `private`, `loopback` and `link-local`.
  `deny` is checked first, and with an `allow` list everything else is refused.
  A refused connection fails with `EPERM` in the guest.
- `network="host"` is `host()`. To show every guest listener on the host, as
  the older host bridge did, add `auto_publish="same"`. `"disabled"` is the
  default.

`sandbox.fetch` and `sandbox.connect` reach a server that a command of the
sandbox listens with, and use no host port. They work with `host()` and
`offline()`, whatever layers are around them, and for a listener that is not
published:

```python
from wasmer_sdk.net import offline

sandbox = await wasmer.sandboxes.create(
    packages=["python/python"], network=offline()
)
server = await sandbox.command("python", ["-m", "http.server", "8000"]).spawn()
await sandbox.ports.wait(8000)

response = await sandbox.fetch("http://localhost:8000/")
print(response.status, response.body.decode())

async with await sandbox.connect(8000) as stream:
    await stream.writable.write("GET / HTTP/1.0\r\n\r\n")
    async for chunk in stream.readable:
        print(chunk)
```

- `sandbox.fetch(url, method=..., headers=..., body=...)` returns a `Response`
  with the server's `status`, its `headers` as pairs with lower-case names, and
  its `body`. The URL is `http://HOST[:PORT]/path`: its port picks the guest
  port, 80 when it names none, and its host only goes into the `Host` header.
- `fetch` holds a request's body and a response's whole, and a response whose
  body is longer than 64 MiB fails. Each request has a connection of its own,
  and a redirect is returned as it is. Nothing times a request: cancel the
  call to end it, as `asyncio.wait_for` does.
- `sandbox.connect(port)` returns a `GuestStream`. Its `readable` gives what
  the server writes and its `writable` takes what the server reads: the classes
  a process's `stdout` and `stdin` are. `writable.close()` ends what the host
  sends, and the server can still answer. `close()`, or leaving `async with`,
  ends the connection, and a read that waits for the server ends with it.
- Neither call waits for a server to start, which `sandbox.ports.wait(port)`
  does. With no program listening on the port both fail with
  `CONNECTION_REFUSED`, and in a sandbox whose network is `"disabled"` or
  `"host"` with `CAPABILITY_UNAVAILABLE`. `fetch` fails with
  `INVALID_ARGUMENT` for a URL that is not an `http://` one, and with
  `FETCH_FAILED` when the server does not answer with a response that can be
  read.

A policy's functions decide what its lists leave open:

```python
from wasmer_sdk.net import Connection, Question, host, policy

def resolve(question: Question):
    if question.name == "db.internal":
        return ["198.51.100.5"]                   # these addresses are the answer
    return question.name.endswith(".example.org")  # True resolves, False refuses

async def connect(connection: Connection):
    if connection.transport == "tcp" and connection.port == 80:
        return {"host": "proxy.internal", "port": 3128}  # connect there instead
    return connection.port == 443

network = policy(host(), deny=["private"], resolve=resolve, connect=connect)
```

- `resolve` is asked about each DNS question and `connect` about each TCP
  connection and UDP flow. `deny` cannot be undone: it also holds for the
  addresses `resolve` answers with and where `connect` sends a connection. What
  `allow` matches never calls a function.
- `connection.name` is the name the guest resolved `connection.address` from,
  through this policy, when there is one.
- On ports 443 and 80, or the ones `sniff={8443: "tls"}` names (`sniff=False`
  for none), a connection is open for the guest before it is decided, so a
  refusal resets it. When the host the guest writes first (the server name of
  its TLS hello or the `Host` of its HTTP request) is a name this policy
  answered with `connection.address`, `connection.name` is that name and
  `connection.name_source` is `"tls"` or `"http"`: it picks among the names of
  one address, as behind a CDN. The guest's word counts for nothing more. The
  connection goes to `connection.address`, and the lists decide by the
  address.
- A function may be plain or `async def`. It runs on the event loop the
  sandbox was created on, and the guest's question or connection waits for it.
  A function that raises, or takes longer than `timeout` seconds (10 when not
  given), refuses, and what it raised is logged to the `wasmer_sdk.net` logger.
- Where `connect` sends a connection, `deny` still holds. The rest of the
  policy is not asked about it again, and the guest is not told.

`routes` answers the HTTP requests a guest sends to a name, from the host:

```python
from wasmer_sdk import Request, Response
from wasmer_sdk.net import host, policy, routes


async def api(request: Request) -> Response:
    return Response.json({"path": request.url, "sent": request.text()})


network = routes(
    policy(host(), allow=["pypi.org:443"], deny=["private"]),
    {
        # http://deb.debian.org/path?q is sent on as https://mirror.example/debian/path?q
        "deb.debian.org": "https://mirror.example/debian",
        "api.local": api,
    },
)
```

- A key is a name, or `*.name` for the names under it, with `:port` when the
  route is not for port 80.
- A string forwards the request from the host, with its method, body and
  headers; bodies stream, and no Python runs. It does not leave through the
  network the routes wrap, so no policy sees where it goes: a route reaches
  what the guest cannot.
- A function gets a `Request` (`method`, `url`, `headers`, `body`, `text()`,
  `json()`) and returns a `Response(body, status=..., headers=...)` or
  `Response.json(data)`. It may be plain or `async def`, and runs on the event
  loop the sandbox was created on. The request's body is read whole first, up
  to 64 MiB, and up to 256 MiB for the requests being answered together. A
  function that raises answers `500` and is logged to the
  `wasmer_sdk.net` logger; an `async def` is cancelled when the guest or the
  sandbox goes away first.
- A connection to a routed name on a port without a route goes on under the
  real name, so `https://deb.debian.org` still reaches Debian here. Routes are
  plain HTTP/1.1: no TLS, no WebSocket.

Packages and native compiled artifacts are cached in `.wasmer` by default:

```python
wasmer = Wasmer(cache_root=".cache/wasmer")
```

The registry and downloaded package layout is shared with Node.js and Rust.
Compiled artifacts remain target-specific.

## Examples

Run the same guest programs used by the JavaScript and Rust SDK examples:

```console
python3 lib/sdk/python/examples/python.py
python3 lib/sdk/python/examples/multiple_runtimes.py
python3 lib/sdk/python/examples/edgejs_http.py
python3 lib/sdk/python/examples/postgres_psql.py
```

The PostgreSQL example requires `psql` on `PATH`; pass
`--psql /path/to/psql` otherwise. The common guest inputs live in
[`../fixtures/`](../fixtures).

## Build and test locally

From the repository root, build the `wasmer-sdk-uniffi` library
([`../uniffi`](../uniffi)) and generate its Python bindings. `rust-toolchain.toml`
selects the Rust toolchain:

```console
python3 lib/sdk/python/scripts/build.py --release
```

Binary releases contain Python 3 wheels for Linux x86_64/ARM64 and macOS
Intel/Apple Silicon. Each wheel has a `py3-none` ABI tag; a separate wheel per
Python minor version is unnecessary. The exact wheels published to PyPI are
also attached to `wasmer-sdk-python-v<version>` GitHub releases with checksums.

The builder enables native V8/Node-API integration on Linux x86_64 and macOS
Apple Silicon. The pinned V8 build does not support Linux ARM64 or macOS Intel;
those wheels use the `sys` backend for Wasm/WASI/WASIX and do not support native
N-API guests such as Edge.js. Use `--backend sys` or `--backend napi-v8` to select
the backend explicitly when building locally.

Run the Python suite against that local module:

```console
PYTHONPATH=lib/sdk/python/src \
  python3 -m unittest discover -s lib/sdk/python/tests -v
```

Run an individual example against the local build:

```console
PYTHONPATH=lib/sdk/python/src python3 lib/sdk/python/examples/python.py
```

The PostgreSQL tests require native `psql`. Set `PSQL=/path/to/psql` when it is
not on `PATH`.

The generated `_native.py` module and platform library are private
implementation details. Applications should import only from `wasmer_sdk`.

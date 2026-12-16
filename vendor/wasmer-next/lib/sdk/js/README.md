# `@wasmer/sdk`

Run Wasmer packages in Node.js or the browser with one package-first sandbox
API. The runtime is Wasmer + WASIX compiled to WebAssembly with
`wasm-bindgen`; Node.js does not load a native addon.

## How it is built

The Rust SDK ([`../native`](../native)) knows nothing about browsers or Node.js.
[`bindings`](bindings) gives it a `wasmer_sdk::Runtime` through
`Wasmer::with_runtime`: a Web Worker pool that runs SDK services and guest
threads, timers on a dedicated timer worker, Wasmer's JavaScript engine (guest
imports run through JSPI), `fetch`, and the host's package caches. In Node.js
it also opens each sandbox's host network: a kernel network backend
([`bindings/src/node_network.rs`](bindings/src/node_network.rs)) whose
connections are `node:net` sockets and whose resolver is `node:dns`. WASIX v2
copies between guest memories through the memory-copy service that
`lib/wasix/exec/src/memory` provides; the build ships it as `memory/`.

The core API (clients, packages, sandboxes, commands, processes, files,
download progress and cancellation) is available, and so is guest networking
in Node.js and [TCP egress over WISP](#external-browser-connections) in browsers.
Browser HTTP ingress, network peers, host directory mounts and host-backed
workspaces, guests that use the wasm C API, and native N-API guests such
as Edge.js still fail with `CAPABILITY_UNAVAILABLE`. The examples and tests
that need them are kept for when they return.

Known gaps in the worker pool on WASIX v2, also still to do:

- A worker that dies while it runs a guest thread is reported on the console,
  but the guest's process does not complete and `close()` does not fail with
  `WORKER_FAILED`.
- Back-to-back guests do not wait for the worker that just finished, and the
  per-worker budget of dead guest memory (`guestMemoryGcBudget`) has no
  measurements to act on, so workers retain more finished guests' memory than
  with the previous runtime.

## Package download progress

```javascript
const abort = new AbortController();
const packages = await wasmer.packages.loadMany(
  ["wasmer/bash", "python/python"],
  {
    signal: abort.signal,
    onProgress({ phase, download, packages }) {
      console.log(phase, download.percent ?? "unknown", download.downloadedBytes);
      for (const pkg of packages) console.log(pkg.id, pkg.cached, pkg.download.percent);
    },
  },
);
```

`packages.load(source, options)` accepts the same `onProgress` and `signal`.
Use `onPackageProgress` in `sandboxes.create` or `onProgress` in
`sandbox.installPackage`. Byte and existing-package sources work in `loadMany`.
Abort uses the signal's reason. An observer exception is logged and detaches
that observer without failing acquisition.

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
npm install @wasmer/sdk
```

## Load or create a package from Wasm

For a single raw WASI/WASIX module, load its bytes directly:

```javascript
const pkg = await wasmer.packages.load(wasmBytes);
```

`load()` detects Wasm or WEBC from the bytes. A raw module must export `_start`;
the resulting package has one command named `main`, selected automatically as
its entrypoint. Run it with `sandbox.command(pkg)` or `sandbox.command("main")`.
WEBC packages retain their declared commands and entrypoint.

Use `packages.create()` to run a raw WASI/WASIX module without building a WEBC
archive. It works with the Node and browser entrypoints:

```javascript
const pkg = await wasmer.packages.create({
  modules: { app: wasmBytes }, // Uint8Array; for example, the result of readFile()
  commands: { hello: { module: "app" } },
  files: { "/data/config.json": '{"debug":true}' },
});
const sandbox = await wasmer.sandboxes.create({ packages: [pkg] });
try {
  console.log((await sandbox.command(pkg, ["--help"]).run()).text());
} finally {
  await sandbox.close();
}
```

Each command references a named module exporting `_start`. A sole command is
inferred as the entrypoint; for multiple commands, set `entrypoint: "hello"`
or select `pkg.command("hello")`. Modules and files are captured during
creation. File paths must be absolute guest paths without `.` or `..` segments;
bundled files use private writable overlays during execution. Use `/workspace`
for persistent sandbox data. Close `wasmer` when finished.

To migrate from `Wasmer.fromWasm()`, use `packages.load(wasmBytes)` and run its
package in a sandbox. Use `create()` for custom command names or bundled files.
This API executes WASI/WASIX commands; it does not invoke arbitrary exports or
WebAssembly components.

## Run Python from Node.js

```javascript
import { Wasmer } from "@wasmer/sdk/node";

const wasmer = new Wasmer();
const sandbox = await wasmer.sandboxes.create({
  packages: ["python/python@=3.13.20"],
  files: {
    "main.py": "print(sum(number * number for number in range(10)))",
  },
});

const output = await sandbox
  .command("python", ["/workspace/main.py"])
  .run();

console.log(output.text());
```

`new Wasmer()` is synchronous. Package downloads, sandbox creation, commands,
and shutdown are asynchronous.

`run()` throws `ProcessExitError` for a non-zero exit, termination, or timeout
by default. Pass `{ check: false }` when the outcome is expected and should be
inspected as an `Output`.

For live processes, use `spawn()` and iterate the SDK streams directly:

```javascript
const process = await sandbox
  .command("python", ["-u", "-c", "print('ready')"])
  .spawn({ stdin: "pipe", stdout: "pipe", stderr: "capture" });

for await (const line of process.stdout.lines()) {
  console.log(line);
}

const result = await process.wait({ check: true });
```

Unlike `run()`, `process.wait()` is unchecked by default.

For an interactive shell or REPL, attach one terminal to the entire process
tree. Child packages inherit its TTY state and live streams:

```javascript
const bash = await sandbox
  .command("bash", ["-i"])
  .spawn({ terminal: { columns: 100, rows: 30 } });

if (!bash.stdin || !bash.stdout || !bash.stderr) throw new Error("no terminal");
terminal.onData((data) => void bash.stdin.write(data));
terminal.onResize(({ cols, rows }) => bash.resizeTerminal(cols, rows));
const pump = async (stream) => {
  for await (const chunk of stream) terminal.write(chunk);
};
void pump(bash.stdout);
void pump(bash.stderr);
```

Call `sandbox.close()` and `wasmer.close()` when a long-lived application no
longer needs them.

An unexpected worker failure stops the client's worker pool and completes its
active processes with a nonzero exit status. `wasmer.close()` rejects with
`WORKER_FAILED`, including when shutdown was already waiting for that worker.

## Networking

A sandbox has no network unless it is given one. A network is a description
built by chaining functions: an exit says where traffic leaves, and a layer
wraps a network and sees the guest's traffic before it.

```javascript
import { Wasmer, host, policy, routes } from "@wasmer/sdk";

const network = routes(
  policy(host(), {
    allow: ["pypi.org:443", "*.pythonhosted.org:443"],
    deny: ["private"],
  }),
  { "mirror.local": "https://mirror.example/simple" },
);
const sandbox = await wasmer.sandboxes.create({
  packages: ["python/python"],
  network,
});
```

| Function | What it describes |
| --- | --- |
| `host()` | The host's sockets and resolver. In Node.js a guest's TCP connections are `node:net` sockets and its names go to `node:dns`. A browser has neither, and `create` fails there with `CAPABILITY_UNAVAILABLE` |
| `offline()` | No exit: the sandbox's commands share loopback, and nothing leaves |
| `policy(inner, { allow, deny, resolve, connect }, options)` | Lists of patterns that admit or refuse each DNS question and each outbound connection before `inner` sees it, and functions that decide what the lists leave open |
| `routes(inner, { host: url or function })` | Names whose HTTP requests are answered from the host: sent on to a URL, or given to a function |

The description holds no sockets. A sandbox builds its network from it when it
is created, its commands share that network, and one description can be given
to several sandboxes, each of which gets a network of its own.

A pattern is `[tcp://|udp://]target[:ports]`. The target is a name, `*.name`,
`*`, an IP address, a CIDR block, `[ipv6]`, or one of the sets `private`,
`loopback` and `link-local`. `deny` is checked first. With an `allow` list,
even an empty one, what it does not match is refused. A name pattern admits
the DNS question for the name and connections to the addresses it was answered
with, so an allowed name that resolves to a denied address stays refused. A
refused name is answered `REFUSED`, and a refused connection fails with
`EPERM`.

A route's key is a host name, or `*.name`, with `:port` when the route is not
for port 80. A route that is a URL sends the request on: `http://HOST/path?q`
becomes `URL/path?q`, sent with the request's method, headers and body by the
SDK with `fetch`, which reads each body whole. The request leaves from the host
and not through `inner`, so no policy sees where it goes: a route is an opening
written on purpose. A policy around `routes` must admit the routed name for the
guest to reach it. Routes are plain HTTP/1.1, without TLS and without
WebSocket.

A pattern, a route's key or a URL that cannot be read fails
`wasmer.sandboxes.create` with `INVALID_ARGUMENT`.

### Published ports

What a sandbox's commands listen on is private to the sandbox: they reach each
other at `localhost`, and the host reaches none of them. In Node.js, with
`host()` as the network's exit, `publish` gives host addresses to guest ports:

```javascript
const sandbox = await wasmer.sandboxes.create({
  packages: ["python/python"],
  network: host(),
  publish: { "127.0.0.1:8080": 8000 },
});
const server = await sandbox
  .command("python", ["-m", "http.server", "8000"])
  .spawn();
await sandbox.ports.wait(8000);
const response = await fetch("http://127.0.0.1:8080/");
```

- A key is a host address, or a port alone for one of the host's loopback
  (`127.0.0.1`). A value is a guest port, which is TCP unless it says
  otherwise: `{ 5353: "53/udp" }`.
- Each address is bound when the sandbox is created and let go of when it
  closes. One that is taken fails `create`, and the host has it back when
  `close()` returns. A connection that arrives while no command listens on the
  guest port is reset, and a datagram is dropped.
- `autoPublish: "loopback"` shows each port the guest listens on, TCP or UDP,
  at the same port of the host's loopback. `"same"` shows it where the guest
  bound it: the guest's loopback on the host's, and any other address on every
  address of the host. It is `"off"` unless given. A program that chose a port
  the host has taken fails to listen with `EADDRINUSE`, as it would on the
  host, and a port the guest's kernel picked for it stays private then.
- `sandbox.ports.wait(port, { timeoutMs })` resolves once a program of the
  sandbox listens for TCP connections on `port`, published or not. The
  sandbox's network is asked and no connection is made, so it works with
  `offline()` too, and a server that accepts once keeps its connection.
- A policy decides what leaves the sandbox, and has no say in what is
  published.

With another exit than `host()`, `publish` and `autoPublish` fail `create` with
`INVALID_ARGUMENT`.

### Connections from the host

`sandbox.fetch` and `sandbox.connect` reach a server that a command of the
sandbox listens with, and use no host port. They work with every network,
`offline()` included, and for a listener that is not published:

```javascript
const sandbox = await wasmer.sandboxes.create({
  packages: ["python/python"],
  network: offline(),
});
const server = await sandbox
  .command("python", ["-m", "http.server", "8000"])
  .spawn();
await sandbox.ports.wait(8000);
const response = await sandbox.fetch("http://localhost:8000/");
console.log(response.status, await response.text());
```

- `sandbox.fetch(input, init)` takes what the global `fetch` takes and resolves
  with a `Response`. The URL is `http://HOST[:PORT]/path`: its port picks the
  guest port, 80 when it names none, and its host only goes into the `Host`
  header. The response's body is read off the connection as you read it.
- Each request has a connection of its own. A redirect is returned as it is, a
  body the server compressed is given as it was sent, and cookies, caches and
  `mode` mean nothing. Nothing times a request: give it a `signal`. A
  request's body is read whole before it is sent.
- `sandbox.connect(port)` resolves with a `GuestStream`. Its `readable` gives
  what the server writes and its `writable` takes what the server reads: the
  classes a process's `stdout` and `stdin` are. `writable.close()` ends what
  the host sends, and the server can still answer. `close()` ends the
  connection.
- The server may listen on its loopback or on every address (`0.0.0.0`). It is
  given the connection as a published port gives one that the host's own
  loopback made.
- Neither call waits for a server to start, which `sandbox.ports.wait(port)`
  does. With no program listening on the port both fail with
  `CONNECTION_REFUSED`. `fetch` fails with `FETCH_FAILED` when the server does
  not answer with a response that can be read. A sandbox without a network
  fails both with `CAPABILITY_UNAVAILABLE`.
- A policy decides what leaves the sandbox, and has no say in these
  connections.

### Policy functions

A policy's functions decide what its lists leave open:

```javascript
const network = policy(
  host(),
  {
    deny: ["private"],
    resolve: ({ name }) =>
      // These addresses are the answer; true resolves, false refuses.
      name === "db.internal" ? ["198.51.100.5"] : name.endsWith(".example.org"),
    connect: async ({ transport, port, name }) => {
      // Connect there instead.
      if (transport === "tcp" && port === 80) return { host: "proxy.internal", port: 3128 };
      return port === 443 && (await tenantMayReach(name));
    },
  },
  { timeoutMs: 2000 },
);
```

- `resolve` is asked about each DNS question, and `connect` about each TCP
  connection and UDP flow. `deny` cannot be undone: it also holds for the
  addresses `resolve` answers with and where `connect` sends a connection.
  What `allow` matches calls no function. With a function, what an `allow` list does not match is
  the function's to decide. `policy(inner, fn)` is a policy whose `connect` is
  `fn`.
- A function returns `true` or nothing to let `inner` have the question or the
  connection, and `false` to refuse it. `resolve` may return a list of IP
  addresses, which is the answer. `connect` may return `{ host, port }`, and
  the connection is made there instead: a part left out is the guest's own.
  `deny` still holds there; the rest of the policy is not asked about it again,
  and the guest is not told.
- `connect` is given `transport` (`"tcp"` or `"udp"`), `address` and `port`,
  and `name` with `nameSource` when the policy knows the name: `"dns"` when
  the guest resolved `address` from it through this policy.
- On ports 443 and 80, or the ones `sniff: { 8443: "tls" }` names in the
  options (`sniff: false` for none), a connection is open for the guest before
  it is decided, so a refusal resets it. When the host the guest writes first
  (the server name of its TLS hello or the `Host` of its HTTP request) is a
  name this policy answered with `address`, `name` is that name and
  `nameSource` is `"tls"` or `"http"`: it picks among the names of one
  address, as behind a CDN. The guest's word counts for nothing more. The
  connection goes to `address`, and the lists decide by the address.
- A function may return a promise. It is called once for a question or a
  connection, on the thread that created the sandbox, and the guest's question
  or connection waits for it. A function that throws, rejects, returns
  something else or takes longer than `timeoutMs` (10 000 when not given)
  refuses, and what it threw is logged with `console.error`.

### Function routes

A route that is a function is given each request to its name, as a `Request`,
and returns the `Response`:

```javascript
const network = routes(host(), {
  // http://deb.debian.org/path?q is sent on as https://mirror.example/debian/path?q
  "deb.debian.org": "https://mirror.example/debian",
  // The guest asks http://api.local, and never holds the token.
  "api.local": (request) =>
    fetch(new URL(new URL(request.url).pathname, "https://api.example"), {
      headers: { authorization: `Bearer ${token}` },
      signal: request.signal,
    }),
});
```

- The function may return a promise. It is called once for a request, on the
  thread that created the sandbox. What it fetches leaves from the host and not
  through `inner`: it is your code.
- The request's body is read whole before the call. It may have 64 MiB, and a
  request with more is answered `413`; the requests of one sandbox that wait
  for their functions hold 256 MiB together, and one past that is answered
  `503`. The request's headers are the guest's without the ones about its
  connection, such as `Connection` and `Transfer-Encoding`.
- The response's body reaches the guest as the function's stream gives it, and
  a guest that reads slowly slows the stream down.
- `request.signal` aborts when the guest closes its connection or the sandbox
  closes, as long as the function runs or its response's body is being read.
- A function that throws, rejects or returns what is no `Response` answers the
  guest with `500`, and what it threw is logged with `console.error`. A body
  that fails after the response began resets the guest's connection.
- A response that comes straight from `fetch` has a decoded body, so it is
  sent without its `Content-Encoding` and `Content-Length`.

Closing a sandbox drops the calls that wait for its functions: a policy's
function has refused, and a request's signal aborts.

Not available yet:

- UDP that a guest starts through `host()`: a datagram from a socket that is
  on no published port fails with `ENETUNREACH`. And DNS questions other than a
  name's addresses and an address's name.
- The socket options a guest sets, such as `TCP_NODELAY` and keep-alive, on the
  `node:net` socket. Every connection is made with Nagle's algorithm off.
- Networks in browsers. `host()` fails there. `offline()`, the layers around it
  and their functions, `sandbox.connect` and `sandbox.fetch` are the same code
  as in Node.js, and no browser test covers them yet.

`network: { mode: "host" }` is still accepted and is `host()`, and
`{ mode: "disabled" }` is no network. Both are deprecated.

## Node.js caching

The Node.js entry point's default `.wasmer` cache uses the same registry and
package layout as the Rust and Python SDKs:

```javascript
const wasmer = new Wasmer({
  cache: { directory: ".cache/wasmer" },
});
```

Compiled WebAssembly engine artifacts are intentionally not shared with native
targets.

## Browser

Import the browser entrypoint:

```javascript
import { Wasmer } from "@wasmer/sdk/browser";

const httpHost = "https://http.example.com";
const wasmer = new Wasmer();
const sandbox = await wasmer.sandboxes.create({
  packages: ["python/python@=3.13.20"],
});
const output = await sandbox
  .command("python", ["-c", "print('Hello from the browser')"])
  .run();
```

Worker-backed WASIX execution requires a cross-origin-isolated page so the
browser can use `SharedArrayBuffer`. Serve the page with
`Cross-Origin-Opener-Policy: same-origin` and
`Cross-Origin-Embedder-Policy: require-corp`.

Browser package data is persisted with browser storage rather than the Node
filesystem cache.

### Browser extensions

Each sandbox starts without GUI, WebGPU, N-API or media imports. Grant only
the interfaces used by its commands. For example, a guest that draws into a
page-owned canvas can use the same element for input and presentation.

```javascript
import { Wasmer, observeCanvasDelivery } from "@wasmer/sdk/browser";

const client = new Wasmer();
const canvas = document.querySelector("#screen");
const stop = observeCanvasDelivery(canvas, (frame, width, height) => {
  console.log("Received frame", frame, width, height);
});
try {
  const response = await fetch("/app.wasm");
  const app = await client.packages.load(new Uint8Array(await response.arrayBuffer()));
  const sandbox = await client.sandboxes.create({
    packages: [app],
    gui: { canvas, permissions: { clipboardRead: "deny" } },
    webgpu: { canvas, limits: { maxDevices: 1 } },
    napi: true,
    media: "unsupported",
  });
  await sandbox.command(app).run();
} finally {
  stop();
  await client.close();
}
```

- `gui` needs a document. Set permissions, window and event limits on the
  grant. `sandbox.gui.setCanvas(element, target)` selects a canvas for future
  windows. `webgpu` needs WebAssembly JSPI. Use `sandbox.webgpu.setCanvas`
  to change the canvas for future surfaces.
- `napi` grants access to the worker's JavaScript engine. Enable it only for
  programs you trust to run JavaScript there.
- `media: "unsupported"` provides the media ABI with a disabled backend.
  `media: "browser"` needs the embedder's `__wasmerMediaCreateImports` hook
  in each guest worker. See the [media host](../../media/src/browser.rs).
- Commands have separate GUI scopes, GPU resources and N-API environments.
  Closing the sandbox or its client releases its canvas registrations.

For an HTML canvas, the worker sends one bitmap at a time and keeps only
the newest pending frame until the page acknowledges the previous one.
The optional observer runs when the page accepts the bitmap. Frame numbers
restart at 1 for each surface and may skip ahead. This signal does not
measure physical display time. Register before starting the guest and call
the returned function when detaching. An `OffscreenCanvas` transfers directly
to its first worker and bypasses bitmap delivery and observation.

### Local TCP between browser sandboxes

> Cross-sandbox peers and the PostgreSQL example below are unavailable in this release.

Browser sandboxes with `network: { mode: "http" }` or `"wisp"` share virtual
localhost automatically within one `Wasmer` client. `localhost` resolves
locally; connections to `127.0.0.1` and `::1` reach guest listeners through
bounded in-memory TCP sockets. Local traffic never opens a WebSocket or uses
WISP. Missing listeners fail locally rather than reaching the real host.
Different `Wasmer` clients are isolated.

For explicit links, set `peers: [databaseSandbox]`. Set `peers: []` for an
isolated sandbox. Restricted sandboxes are excluded from automatic discovery,
but can still be selected explicitly as peers. Links are directional, and do
not grant access to the peer's peers or its external network. A sandbox's own
listener takes priority; if several automatic peers own the same address and
port, the connection fails rather than choosing one arbitrarily. Use an
explicit peer to select the intended server.

### PostgreSQL and psql in the browser

```javascript
const wasmer = new Wasmer();
const database = await wasmer.sandboxes.create({
  packages: ["wasmer/pglite@=0.1.3"],
  network: { mode: "http" },
});
const postgres = await database.command("pglite").spawn({
  stdout: "capture", stderr: "capture",
});
// Browser readiness observes the listener without consuming a connection.
await database.ports.wait(5432);

const client = await wasmer.sandboxes.create({
  packages: ["wasmer/psql@=18.4.0"],
  network: { mode: "http" }, // Or { mode: "http", peers: [database] }
});
const result = await client.command("psql", [
  "-h", "localhost", "-U", "postgres", "-d", "postgres", "-Atc", "SELECT 6 * 7",
]).run();
console.log(result.text());
await wasmer.close();
```

`wasmer/pglite` accepts one connection per process. Keep an interactive psql
session open for multiple queries, or restart the server to reconnect. Data
lives in the sandbox's in-memory filesystem. The real WASIX psql client is
built from PostgreSQL 18.4; its package and build script are in
[`packages/psql`](../packages/psql/README.md).

Run the interactive browser example against a local SDK build:

```sh
npm run build
node examples/serve-postgres.mjs
# Open the printed URL. Start the database, then enter SQL or psql commands.
```

### External browser connections

Give each browser sandbox that needs outbound TCP a trusted WISP endpoint.
The SDK opens one WebSocket lazily on the first external lookup or connection.
The page resolves names with DNS over HTTPS using Cloudflare by default.
Set `dnsUrl` to use another DNS JSON endpoint. The relay can see requested
destinations and enforce its own access policy.

```javascript
import { Wasmer } from "@wasmer/sdk/browser";

const wasmer = new Wasmer();
const sandbox = await wasmer.sandboxes.create({
  packages: ["curl/curl"],
  network: { mode: "wisp", url: "wss://proxy.example/wisp/" },
});
const output = await sandbox.command("curl", ["https://example.org/"]).run();
console.log(output.stdout.text());
```

WISP supports outbound TCP and hostname lookups. It has no UDP, inbound
listeners or remote half-close. A relay can report a refused connection
after the guest's connect call succeeds.

Loopback destinations stay in the sandbox by default.
A browser application can explicitly route them to the WISP host instead with
`network: { mode: "wisp", url: "wss://proxy.example/wisp/", loopback: "egress" }`.
The grant applies only to that sandbox.
The relay's own destination policy still applies. Bound-socket egress remains
unsupported, as it is for other WISP destinations.

An application can supply the endpoint on demand or replace it after a failure.

```javascript
const sandbox = await wasmer.sandboxes.create({
  packages: ["curl/curl"],
  network: {
    mode: "wisp",
    requestUrl: async ({ url, error }) => {
      // Show application UI here. `url` and `error` are set after a failed
      // configured endpoint; return the WebSocket URL selected by the user.
      return await requestWispUrlFromUser({ url, error });
    },
  },
});
```

Concurrent guest connections share the same pending endpoint request. The SDK
owns one WISP connection per sandbox and routes networking from every WASIX
worker through it.

Change an active sandbox's endpoint without recreating its filesystem or
process environment:

```javascript
sandbox.network.setWispUrl("wss://another-proxy.example/");
```

Existing WISP streams are closed. The replacement connection is opened lazily
on the next outbound network operation.

### Run a web server in an iframe

Browser sandboxes expose one HTTP listener at the root of a dedicated static
origin. By default, `ports.expose()` uses Wasmer's managed HTTP host at
`https://default.local.wasmer.site/`, so applications do not need to configure
or deploy one:

```javascript
const server = await sandbox.ports.expose(8080);
```

To operate a custom HTTP host, serve the worker as
`/wasmer-service-worker.js`:

```javascript
import "@wasmer/sdk/service-worker";
```

Serve a control document at `/.wasmer/host.html` which imports:

```javascript
import "@wasmer/sdk/service-worker-host";
```

The application itself stays on a different origin. Start the guest server;
omit the second argument to use the managed host, or pass `serviceWorker` to
override it:

```javascript
import { Wasmer } from "@wasmer/sdk/browser";

const wasmer = new Wasmer();
const sandbox = await wasmer.sandboxes.create({
  packages: ["php/php-32@8.3.2102"],
  network: { mode: "http" },
  files: { "index.php": "<h1><?php echo 'Hello from PHP'; ?></h1>" },
});

const php = await sandbox
  .command("php", ["-S", "0.0.0.0:8080", "-t", "/workspace"])
  .spawn({ stdout: "capture", stderr: "capture" });

const server = await sandbox.ports.expose(8080);
document.body.append(server.createIframe({ title: "PHP preview" }));
```

Applications whose listeners speak HTTP can discover ports instead of knowing
them in advance. Other protocols, such as PostgreSQL, use the local TCP network
directly and must not be exposed as HTTP previews:

```javascript
const stopWatching = sandbox.ports.onListen((port) => {
  void sandbox.ports
    .expose(port)
    .then((server) => document.body.append(server.createIframe()));
}, {
  onClose: (port) => console.log(`server on ${port} closed`),
});
```

`server.url` is the HTTP-host origin root. Requests are forwarded with their
original path and body; the SDK does not rewrite HTML or add a path prefix.
One service worker exposes exactly one guest server. A second call using the
same origin fails until the first `BrowserServer` is closed. To serve guests
concurrently, assign each one its own origin (for example with wildcard
subdomains).

Pass a custom host explicitly when needed:

```javascript
const server = await sandbox.ports.expose(8080, {
  serviceWorker: "https://http.example.com",
});
```

See `wasmer-sh/service-worker` in this repository for a complete static Vite
build. The host document retains the sandbox connection and gives the service
worker a replaceable bridge. If the browser stops an idle service worker, the
next request reconnects through the live host document automatically. The
Wasmer runtime remains in the application page; closing that page ends the
server. Update both the service-worker and host-document bundles together.

Browser HTTP ingress is unavailable in this release, including for WISP sandboxes.

The worker needs scope `/` to route absolute guest URLs. The SDK-generated
iframe uses the capabilities required for scripts and service
worker control, but an iframe sandbox is not an origin boundary when both
`allow-scripts` and `allow-same-origin` are enabled.

## Examples

Run these from the repository root after `npm run build` in `lib/sdk/js/`:

```console
node lib/sdk/js/examples/python.mjs
node lib/sdk/js/examples/multiple_runtimes.mjs
node lib/sdk/js/examples/edgejs_http.mjs
node lib/sdk/js/examples/postgres_psql.mjs
```

The complete browser PHP preview is in
[`examples/browser_php`](examples/browser_php).

The PostgreSQL example requires `psql` on `PATH`; set `PSQL` or pass its path as
the first argument otherwise. All examples reuse the programs in
[`../fixtures/`](../fixtures).

## Build and test locally

Install Node.js 20 or newer (JSPI is required: Node.js 26 has it), Rust nightly
with `rust-src`, and the `wasm-bindgen` CLI that matches `Cargo.lock`. `npm ci`
installs the pinned Binaryen toolchain used to run `wasm-opt -Oz` for release
builds:

```console
rustup toolchain install nightly \
  --profile minimal \
  --component rust-src \
  --target wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.130 --locked

cd lib/sdk/js
npm ci
npm run build
npm test
```

The Rust build goes to `target/sdk-js` in the repository root. For faster local
iteration, `WASMER_SDK_JS_PROFILE=dev npm run build:wasm` skips fat LTO and
`wasm-opt` and keeps function names in the module.

Run the network and browser regressions explicitly:

```console
npm run test:edgejs
npm run test:postgres
npx playwright install chromium firefox webkit
npm run test:browser
npm run test:browser-http
npm run test:browser-wisp
npm run test:browser-node
npm run test:browser-postgres
```

`npm run check` type-checks the handwritten TypeScript API without rebuilding
the wasm module.

The Node browser regression suite covers HTTP, readline, Express installation,
structured stack traces, and server cancellation/restart in Chromium, Firefox, and WebKit.
To run the same suite in Safari 27+, run
`node tests/support/serve-node-compat.mjs` and open its printed URL in Safari.
It displays each check and a final pass or failure. `WASMER_TEST_BROWSERS` selects
Playwright engines; `WASMER_EDGEJS_WEBC` optionally supplies a local Edge package.

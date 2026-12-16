# Networking API for the SDK: routes and policy

**Status:** proposal for review, 2026-12-07. Implemented on 2026-12-10, in
[PR 185](https://github.com/wasmerio/wasmer-next/pull/185) against `main`:
phases 1 to 3, phase 0 in Node.js, and `sandbox.connect` and `sandbox.fetch`
from phase 5 ([phases](#phases) says what is left). A review of the first
implementation changed three things in this plan: a written host name is
verified and never followed, `--net=<rules>` compiles into a policy's
patterns, and where a function reroutes a connection the rules still apply
([decision 11](#decisions-for-the-owner) and decision 8). The rest of this
status is as it was written. A spike on 2026-12-08 built one `policy` layer over `host()`, the new
`Ports::wait` and one network per sandbox on a branch of its own, not part
of `main`: [the spike](#the-spike) says what it proved and what it left out.
The findings come from reading an earlier tree of this repository and
[unkernel](https://github.com/pithings/unkernel) at `8a09fc17`, and the
readings the plan rests on were checked that day:
[what was checked](#what-was-checked) says which by a run and which in code.
On 2026-12-08 the code it read was compared with `main` at `a9d732e63e`: the
kernel's interfaces are the same, and `main` has gained auto-publishing of
guest ports, which the plan now includes
([what moved on `main`](#what-moved-on-main)). The file links point at `main`
at `b7526eb5a0`.

Decided by the owner that day:

- A network is built by chaining functions, as in unkernel.
- The functions have short names: `host`, `wisp`, `offline`, `routes`,
  `policy`, `peers`.
- A sandbox reaches a peer by name.
- The named sandboxes of one client are linked automatically. A setting on
  the client turns that off, each sandbox can override it, and a policy
  decides about those links too.
- `host()` keeps guest listeners private until they are published.
- In one policy, a function is asked only about what the lists leave open.
- A route's forward leaves from the host, not through the network it wraps.
- HTTPS routes are opt-in and come after the plain-HTTP ones.
- `allow` and `deny` take pattern strings. The CLI's `--net=<rules>` grammar
  stays next to them.

One check changed the plan: hyper's server does not run on the browser
target. Decided by the owner on 2026-12-08: the `routes` layer gets one small
HTTP/1.1 server of its own, the same on native and in browsers.

Also decided by the owner on 2026-12-08: **a sandbox has one network, shared
by its commands**, where `main` gives each command its own
([one network per sandbox](#one-network-per-sandbox)), a custom provider's
network included. For that, also decided that day: the kernel tells a backend
which machine a socket belongs to, so a provider keeps what it has per
command today. The spike built it that day as a view of the network per
machine, and every test of the SDK passes on it
([what the kernel lacks](#what-the-kernel-lacks), item 5). Under a provider,
`localhost` stays the provider's, which the spike found it already is. The
sandbox's network is made at `create`.

## Summary

Unkernel's networking API works because it has one idea: a network is a small
value, and a function that takes a network and returns one changes what the
guest reaches. `fetchRoutes` adds host names that the host answers.
`policyBackend` adds a function that allows, refuses or reroutes each
connection.

The SDK has more underneath than unkernel does: IPv6, UDP, listeners,
half-close, and rules that the kernel enforces. None of it is reachable that
simply. Rust has a three-method rules trait and a socket-provider API of six
traits. Python has `"host"` or `"disabled"`. JavaScript has typed options, and
its bindings refuse every one of them on the v2 kernel.

**The proposal is the same idea, in Rust, JavaScript and Python.** An exit
says where traffic leaves the sandbox. Every other function takes a network
and returns a network, so they chain:

| Function | What it does | Unkernel's equivalent |
| --- | --- | --- |
| `host()`, `wisp(url)`, `offline()` | An exit: the host's sockets, a Wisp proxy, or nowhere | `directBackend()`, `wispBackend()`, `undefined` |
| `routes(inner, map)` | Host names the embedder answers over HTTP, each with a URL to forward to or a handler | `fetchRoutes` |
| `policy(inner, rules)` | Decides DNS questions by name and connections by IP: `allow` and `deny` lists matched in Rust, and `resolve` and `connect` functions for the rest | `policyBackend`, connections only |
| `peers(inner, names)` | The local network between sandboxes, each reached by name. Automatic for a client's named sandboxes; this says where it sits in a chain, or replaces it | none |

The two examples you quoted, in the proposed JavaScript API:

```js
import { Wasmer, wisp, routes, policy } from "@wasmer/sdk";

const network = routes(wisp("wss://wisp.example/"), {
  "deb.debian.org": "https://debian-mirror.example", // http://deb.debian.org/x → https://debian-mirror.example/x
  "api.local": (req) => Response.json({ ok: true }),  // your own handler
});

const sandbox = await wasmer.sandboxes.create({ packages: ["wasmer/bash"], network });
```

```js
// Only these names, no UDP. Matched in Rust: no JavaScript runs per connection.
policy(wisp("wss://wisp.example/"), {
  allow: ["tcp://example.org", "tcp://registry.npmjs.org"],
});

// The same with a function, as unkernel writes it.
const allowed = new Set(["example.org", "registry.npmjs.org"]);
policy(wisp("wss://wisp.example/"),
  ({ transport, name }) => transport === "tcp" && !!name && allowed.has(name));
```

They chain. The outermost function sees the guest first:

```js
routes(
  policy(wisp("wss://wisp.example/"), {
    resolve: ({ name }) => !name.endsWith(".internal"), // each DNS question
  }),
  { "api.local": (req) => Response.json({ ok: true }) },
);
```

Where this goes further than unkernel:

- **Policy covers DNS and IP.** A list or a function can decide a DNS question
  (allow, refuse, or answer it) and a connection by address. Unkernel's policy
  sees connections only.
- **Lists need no callback.** An allow list is data. It crosses to a worker,
  to Python and to the CLI, and it is matched in Rust.
- **Routes take every method and a body**, not only GET and HEAD, and can serve
  HTTPS (opt-in, a later phase).
- **A written name is verified.** A host name the guest writes (the TLS SNI
  or the HTTP `Host`) is given to the policy only when this network answered
  that name with the address the guest connected to, so a guest cannot claim
  an allowed name for another address. Unkernel trusts the written name, or
  with `connectByName: true` connects to it instead.
- **The local network chains too.** A client's named sandboxes reach each
  other by name with nothing to write. `peers` says where that sits in a
  chain, so a policy can be over the traffic between sandboxes or under it.

Where it differs: **a network here is a description, not a live object.** You
cannot call `connect` on it as you can on an unkernel backend. The SDK builds
the layers in Rust from the description, which is what lets a function-shaped
API work with the kernel in a worker.

What was decided, and the alternatives that were not chosen, are
[at the end](#decisions-for-the-owner).

## What unkernel does

A backend is an object with `connect({ host, port }, events)`, `lookup(name)`
and optionally `udp`. Networking is off unless `createKernel` gets one. Two
functions wrap a backend and return a backend:

- **`fetchRoutes(inner, routes)`** gives each routed name a reserved address
  (198.51.100.0/24). A connection to it on port 80 is served by a small
  HTTP/1.1 server in the SDK. A string route rewrites the URL prefix and calls
  the host's `fetch()`. A function route gets a `Request` and returns a
  `Response`. Everything else goes to `inner`, and with no `inner`, only the
  routes exist.
- **`policyBackend(inner, policy, options)`** calls `policy` before each TCP
  connection and UDP flow. The function gets
  `{ transport, host, port, dnsName, protocol, name }` and returns `true`,
  `false`, or `{ host, port }` to connect somewhere else. On ports 443 and 80
  it holds the guest's first bytes until it has read the TLS SNI or the HTTP
  `Host`, which becomes `name`.

Its limits, from its own documentation and source:

| Limit | Where |
| --- | --- |
| Routes answer plain HTTP on port 80, GET and HEAD only, at most 254 names, exact names | `js/core/net-fetch.ts` |
| The policy does not see DNS questions; lookups always pass | `js/core/net-policy.ts` |
| A sniffed name is what the guest wrote. Without `connectByName`, a guest can claim an allowed name and connect to any address | `docs/1.sdk/4.network.md` |
| A policy is a function, so it cannot be given to a kernel that runs in a worker | same |
| No IPv6, no inbound connections | same |

Our JavaScript SDK always runs the kernel in workers, so the fourth limit
would apply to every JavaScript user. That is why a network here is a
description that the SDK builds in Rust, and why lists and string routes are
data.

## Where the SDK stands today

| | Rust (`lib/sdk/native`) | JavaScript (`lib/sdk/js`) | Python (`lib/sdk/python`) |
| --- | --- | --- | --- |
| Turn the network on | `NetworkPolicy::{Disabled, Host, Native}` | `network: { mode }`, typed for `disabled`, `host`, `http` and `wisp`. The bindings accept `disabled` only | `network="disabled"` or `"host"` |
| Filter by name or IP | `network_rules(Arc<dyn NetworkRules>)`, three methods to implement | none | none |
| Answer HTTP from the host | none | none | none |
| Decide per connection, reroute | none: the rules answer yes or no, by address | none | none |
| Custom transport | `NetworkProvider`: six traits, wait queues, close modes, socket options | none | none |
| DNS | `Wasix::dns(Builtin, Host or None)` | `dnsUrl` for Wisp | none |
| Publish guest listeners | `publish` and `auto_publish`, on `Native` only | `ports.expose` in a browser, unavailable | none |
| Reach a guest server from the host | `ports().wait`, on `Host` only | `ports.wait` | `ports.wait` |

What stands in the way of a simple API:

1. **Two names mean each other's thing.** The SDK's `NetworkPolicy` is a mode.
   The kernel's `NetworkPolicy` is the rules, re-exported as `NetworkRules`
   ([lib.rs:61](../lib/sdk/native/src/lib.rs)).
2. **There are two host networks.** `Host` goes through the SDK's provider
   bridge and mirrors every guest listener that is not on loopback on the
   host at `0.0.0.0`, same port
   ([wasix/mod.rs:161](../lib/sdk/native/src/wasix/mod.rs)). It refuses
   `publish` and `auto_publish`. `Native` is the kernel's own, the one
   `wasmer run` uses: listeners stay private unless `publish` or
   `auto_publish` shows them on the host, and `Ports::wait` does not work.
   Python's `"host"` is the first kind.
3. **The rule parser is not part of the SDK's API.** It lives in
   `wasmer-config`, and the CLI wires it to the rules trait by hand
   ([machine.rs:36](../lib/cli/src/commands/run/machine.rs)). Any other
   embedder writes the same adapter.
4. **A rule cannot see a name or reroute.** The kernel asks
   `allows_socket(addr, direction) -> bool`
   ([api.rs:917](../wlk/crates/vnet/src/api.rs)). Names reach the rules only
   through `resolved_domain`, which the rules must remember themselves.
5. **A name rule expanded once.** Fixed on `main` on 2026-12-08
   ([PR 161](https://github.com/wasmerio/wasmer-next/pull/161)), after this
   plan found it. `Ruleset::expand_domain` marked the rule expanded on its
   first resolution and returned `DomainAlreadyExpanded` after that, which the
   CLI logs at debug level and drops
   ([network_rules.rs:710](../lib/config/src/network_rules.rs),
   [machine.rs:51](../lib/cli/src/commands/run/machine.rs)). A run confirmed
   it: with `dns:allow=*.b.com:443`, the first subdomain resolved and
   connected, and a second one resolved and was refused at connect. The same
   happened to one name whose address changed. What stays true is the shape:
   every resolution appends address rules to one list, with no lifetime.
6. **The v1 HTTP client imports go around the rules.** `Wasix::http_client`
   sends guest requests through the client's HTTP client "to any host"
   ([wasix/mod.rs:108](../lib/sdk/native/src/wasix/mod.rs)).
7. **JavaScript has no networking on the v2 kernel.** `network()` accepts only
   `"disabled"`, and Wisp, peers and HTTP ports answer
   `CAPABILITY_UNAVAILABLE`
   ([bindings/src/lib.rs:335](../lib/sdk/js/bindings/src/lib.rs)). The README
   says so. It has to be rebuilt in any case, so a new shape breaks nobody.
8. **Each command has a network of its own.** The SDK builds a machine and a
   kernel network for every command it starts
   (`run_network`, [wasix/mod.rs:146](../lib/sdk/native/src/wasix/mod.rs) on `main`). Two
   runs on `Native` showed what follows. A command that connects to
   `localhost:<port>` where another command of the same sandbox listens gets
   `ECONNREFUSED`. And a second command started while the first runs, in a
   sandbox with a published port, does not start: `cannot publish
   127.0.0.1:<port> to guest port 8080: Address already in use`. Under a
   custom provider the first does not happen: the commands meet at
   `localhost` through the provider ([the spike](#the-spike), finding 5).

## The proposed API

### A network is built by functions

A sandbox with no `network` has no sockets, as today. Otherwise `network` is
what one of these functions returned:

| Kind | Functions | Takes |
| --- | --- | --- |
| Exit | `host()`, `wisp(url)`, `offline()` | its options |
| Layer | `routes`, `policy`, `peers` | a network, and what to add to it |

Three rules cover how they behave:

1. **The outermost function sees the guest first.** Each layer answers what
   is its own and passes the rest to the network it wraps. So the order has
   meaning:

   ```js
   routes(policy(exit, rules), map)   // your routes go around the policy
   policy(routes(exit, map), rules)   // the policy decides about your routes too
   ```

2. **A network is a description.** `routes(…)` returns an immutable value that
   says what to build. The SDK builds the layers in Rust, next to the kernel:
   in a worker in JavaScript, behind the FFI in Python. One description can be
   given to several sandboxes, and each gets its own network from it.
3. **Your functions stay where you wrote them.** A route handler, `resolve`
   and `connect` run on the thread that created the sandbox. Each is called
   once per request, DNS question or connection, never per packet.

Because every function returns a network, your own helpers are ordinary
functions:

```js
const npmOnly = (inner) => policy(inner, { allow: ["registry.npmjs.org:443"] });

const network = routes(npmOnly(wisp(url)), { "api.local": handler });
```

A bad pattern, URL or combination fails `create` with an invalid-argument
error that names the function.

### Exits

| Exit | Traffic leaves through | Available in |
| --- | --- | --- |
| `host()` | the host's sockets and resolver | Rust, Python, Node.js, on Unix hosts: the kernel's host backend is Unix only |
| `wisp(url, { dnsUrl, requestUrl, loopback })` | a Wisp proxy, over one WebSocket | browsers |
| `offline()` | nowhere: the guest has loopback and what the layers add | everywhere |

- `wisp` carries today's Wisp options unchanged.
- `routes(offline(), map)` is a network where the routes are all there is.
- In Rust, `Network::provider(p)` makes an exit from a `NetworkProvider`, so
  the embedders that implement those traits keep working.
- `Wasix::dns` stays where it is. It says what the guest's `/etc/resolv.conf`
  names, which is the machine's business and not a layer.

### `routes(inner, map)`

```ts
type FetchRoute = string | URL | ((request: Request) => Response | Promise<Response>);
```

- A key is a host name, `*.example.org` for its subdomains, with an optional
  port (`"api.local:8080"`). The port is 80 when left out.
- **A string** forwards the request: `http://HOST/path?q` becomes
  `BASE/path?q`. The SDK sends it in Rust through the client's HTTP client, so
  a string route calls no JavaScript or Python. The method, the body and the
  end-to-end headers go with it. In a browser the target must allow them
  through CORS.
- **A function** gets the guest's request and returns the response. Bodies
  stream both ways. The request carries a signal that aborts when the guest
  closes the connection or the sandbox closes.
- A routed name resolves to a reserved address that only this sandbox sees.
  A connection to that name on a port the route does not serve goes on to
  `inner` under the real name, so `https://deb.debian.org` still reaches
  Debian when `http://deb.debian.org` is routed.
- **A forward leaves from the host, not through `inner`.** No policy sees the
  forward target, only the guest's request to the routed name. This is what
  lets a route reach what the guest must not, so a route is an opening you
  write on purpose. What a handler fetches leaves from the host too, because
  a handler is your code.

This is what makes secrets stay outside a sandbox: a handler adds the
`Authorization` header and forwards the request, and the guest never holds the
token. Most APIs are HTTPS, so that use needs [HTTPS routes](#phases).

### `policy(inner, rules, options)`

`rules` has up to four parts. A bare function is `connect`, which is
unkernel's shape.

| Part | Decides | Runs |
| --- | --- | --- |
| `deny`, `allow` | pattern lists, by name and by IP | in Rust, no callback |
| `resolve` | each DNS question the lists left open | your function |
| `connect` | each TCP connection and UDP flow the lists left open | your function |

#### Lists: `allow` and `deny`, by name and by IP

A list entry is a pattern string:

```text
pattern   = [ transport "://" ] target [ ":" ports ]
transport = "tcp" | "udp"                       both when left out
target    = name | "*." name | "*" | ip | cidr | "[" ipv6 "]" | set
ports     = port | port "-" port                all when left out
set       = "private" | "loopback" | "link-local"
```

```js
policy(inner, {
  allow: ["registry.npmjs.org:443", "*.githubusercontent.com", "10.0.0.0/8:5432", "udp://1.1.1.1:53"],
  deny:  ["private", "metadata.google.internal"],
});
```

- **A name pattern** admits the DNS question for that name, and connections to
  the addresses the question was answered with, on the pattern's ports.
- **An address pattern** admits connections to those addresses, however the
  guest learned them. A guest that connects to a literal IP never asks DNS,
  and only an address pattern covers it.
- `deny` is checked first, for both. An address in `deny` stays refused when
  an allowed name resolves to it, which is what stops a name from being
  pointed at the host's LAN.
- A policy decides outbound traffic. A guest may always bind and listen, and
  nobody outside reaches a listener unless it is published.

The patterns are matched by the SDK's own matcher, and the CLI's
`--net=dns:allow=…,ipv4:deny=…` grammar compiles into them: its outbound
rules become `allow` and `deny` patterns of one policy (decision 8). See
[speed](#speed) for the matching.

#### Functions: `resolve` and `connect`

```ts
interface Policy {
  allow?: readonly string[];
  deny?: readonly string[];
  /** Each DNS question the lists did not decide. */
  resolve?(question: { name: string }): Verdict<boolean | void | string[]>;
  /** Each TCP connection and UDP flow the lists did not decide. */
  connect?(connection: {
    transport: "tcp" | "udp";
    address: string;                    // the IP the guest connects to
    port: number;
    name?: string;                      // the host name this connection is for, when known
    nameSource?: "tls" | "http" | "dns";
  }): Verdict<boolean | void | { host?: string; port?: number }>;
}
type Verdict<T> = T | Promise<T>;

interface PolicyOptions {
  sniff?: Record<number, "tls" | "http"> | false;   // default { 443: "tls", 80: "http" }
  timeoutMs?: number;                               // default 10 000
}
```

| Verdict | `resolve` | `connect` |
| --- | --- | --- |
| `true` or nothing | `inner` resolves the name | `inner` makes the connection |
| `false` | the question is refused | the connection is refused |
| a value | `string[]`: these addresses are the answer | `{ host, port }`: connect there instead |

- `name` is the name the guest resolved `address` from, through this
  network. On a sniffed port, the SNI or `Host` the guest wrote replaces it
  when this network also answered that name with `address`, which picks
  among the names of one address, as behind a CDN. Unkernel gives these as
  two fields and leaves the comparison to the caller.
- **A written name is checked, never followed.** The connection goes to
  `address`, or where `connect` sends it. A name the guest wrote that this
  network did not answer with `address` (a literal IP, or a name resolved
  some other way) is not told to the function and is not resolved, so
  writing an allowed name into the SNI gains the guest nothing.
- **A reroute is checked.** Where `connect` sends a connection or a UDP flow,
  `deny` and the sandbox's own rules (`network_rules`) still apply. A name it
  sends a connection to is resolved through `inner`, and the first of its
  addresses that the rules admit is used, IPv4 first.
- Sniffing happens only for connections that reach `connect`. A connection the
  lists decide is never held.
- A function that throws, rejects or takes longer than `timeoutMs` refuses.
- A function can only decide what the lists left open. `deny` cannot be
  overridden, and what `allow` matches never calls the function.

#### How one policy decides

| Step | A DNS question for `name` | A connection to `address:port` |
| --- | --- | --- |
| 1 | `deny` matches: refused | `deny` matches: refused |
| 2 | `allow` matches: passed to `inner` | `allow` matches: passed to `inner` |
| 3 | `resolve` exists: its verdict | `connect` exists: its verdict |
| 4 | Refused if there is an `allow` list and no function. Passed to `inner` if not | Refused if there is an `allow` list, unless `resolve` admitted a name with this address. Passed to `inner` if not |

So a policy with only `deny` lets everything else through, a policy with
`allow` refuses everything else, and a function decides everything the lists
did not. Two policies in one chain are two checks: a request goes out when
every policy it reaches passes it.

The same limits as unkernel apply and will be documented the same way: SNI and
`Host` are what the guest wrote, Encrypted Client Hello shows only the outer
name, DNS over HTTPS inside the guest hides names, and QUIC on UDP 443 is
decided without a name. One limit is ours: a policy sees a DNS question only
when the guest asks the machine's own DNS server, which is the default. With
`Dns::Host` the guest sends its questions to the host's name servers itself,
and they are UDP flows to port 53 that only an address pattern or `connect`
sees.

### Sandbox names and `peers(inner, names)`

Sandboxes of one client reach each other by name. It replaces what
`mode: "http"` and the `peers` option describe in the JavaScript README today.

```js
const wasmer = new Wasmer();
const database = await wasmer.sandboxes.create({ name: "db", /* … */ network: offline() });
const app = await wasmer.sandboxes.create({ /* … */ network: offline() });

await app.command("psql", ["-h", "db", "-U", "postgres"]).run();
```

- **Links are automatic.** A sandbox created with a `name` is reachable under
  that name by every sandbox of the same client that has a network. A sandbox
  with no name reaches the others, and none reaches it. A name is taken once:
  `create` fails when a live sandbox of the client has it.
- **The client has the setting, and each sandbox can override it.**
  `new Wasmer({ linkSandboxes: false })` turns automatic links off for every
  sandbox that says nothing itself. A sandbox says otherwise with `peers` in
  its chain, in either direction: see the table below.
- **A policy decides about peers too.** A chain with no `peers` behaves as if
  `peers` wrapped its exit, so `policy(wisp(url), rules)` sees peer traffic.
  A peer looks to a policy like any other host: `allow: ["db:5432"]` admits
  it, and `connect` gets `name: "db"`. An `allow` list that does not name a
  peer refuses it.
- **`peers` in a chain overrides the client's setting**, for that sandbox:

  | In the sandbox's chain | Peers it reaches |
  | --- | --- |
  | no `peers` | what the client's setting says: every named sandbox of the client, as if `peers` wrapped the exit, or none when `linkSandboxes` is `false` |
  | `peers(inner)` | every named sandbox of the client, at this position, whatever the client's setting |
  | `peers(inner, { db: database })` | only these, under these names, whether or not they have a name of their own |
  | `peers(inner, {})` | none, whatever the client's setting |

  ```js
  policy(peers(exit), rules)   // the default: the policy decides about peer traffic too
  peers(policy(exit, rules))   // peer traffic goes around the policy
  ```

- A link has a direction: it is the connecting sandbox's chain that decides.
  A link does not reach the peer's own peers or its exit, as today.
- **`localhost` is the sandbox's own.** It no longer reaches another sandbox,
  which is the change from the README. A peer's server has to listen on
  `0.0.0.0` or `::`: one bound to `127.0.0.1` only is private to its sandbox,
  as on Linux.
- Local traffic never reaches `inner`. A connection to a peer that has no
  listener on that port is refused locally.
- A name is answered by the machine's own DNS server, which is the default,
  as for a policy's names.

### How a request is decided

Each layer in turn, starting from the outermost. For this chain:

```js
routes(policy(peers(wisp(url), { db: database }), rules), map)
```

| Layer | A DNS question for `name` | A connection to `address:port` |
| --- | --- | --- |
| `routes` | A routed name: answered with the route's address | A route's address and port: served by the route |
| `policy` | Refused, answered, or passed on ([above](#how-one-policy-decides)) | Refused, rerouted, or passed on |
| `peers` | A peer's name: answered with the peer's address | A peer's address: connected locally |
| `wisp` | Resolved by the proxy | Connected through the proxy |

Whatever a layer does not handle goes to the next row. A refusal looks to the
guest as it does today: `REFUSED` from DNS, `EPERM` from the socket call. A
connection that was held for sniffing is already open, so its refusal is a
reset.

### One network per sandbox

Decided by the owner, 2026-12-08. A sandbox has one network. The chain is
built once, when the sandbox is created, and every command of the sandbox
runs on it until the sandbox closes.

What a guest sees:

- **Commands share `localhost` and the ports.** A server one command starts
  is reachable from another command at `localhost:<port>`. A port one command
  holds is taken for the others, which get `EADDRINUSE`.
- **The network keeps its state between commands.** An address or a route a
  guest adds, or an interface it takes down, is there for the next command.
  This follows from where the kernel keeps them, in the network; it was not
  run.
- **Only the network is shared.** Each command still runs on a machine of its
  own, with its own processes, memory and view of the files.
- **Under a custom provider, `localhost` is the provider's.** Found by the
  spike: the SDK's adapter hands every bind and connect to the provider,
  loopback included. So two commands reach each other at `localhost` when the
  provider's loopback is one place, as the host's is, and they did so on
  `main` already. What the sandbox's one network adds there is the port
  space: a port one command holds is taken for the others. Decided by the
  owner, 2026-12-08: it stays that way
  ([decision 10](#decisions-for-the-owner)).

What it does to the rest of this plan:

- **A layer's state is the sandbox's.** What a name pattern learned, a
  `routes` server, a function's pending verdicts and a `peers` port exist once
  per sandbox. A sandbox is one port on the client's switch.
- **`publish` and auto-publishing belong to the sandbox.** A published host
  port is bound when the sandbox is created and released when it closes, so a
  port that is taken fails `create` and not a command. A connection that
  arrives while no command listens is reset, as the kernel already does for a
  published port with no listener.
- **`ports.wait` asks one network.**

Decided by the owner, 2026-12-08: the network is made at `create`, so that a
taken port or a bad chain fails there. The spike makes it when the first
command starts.

### Today's networks, chained

Everything the SDKs do or document today about what a guest can reach is one
exit, or one exit under `peers`:

| Today | Chained |
| --- | --- |
| No network, `{ mode: "disabled" }`, `NetworkPolicy::Disabled`, `network="disabled"` | no `network` |
| Rust `NetworkPolicy::Native`, CLI `--net` | `host()` |
| Rust `NetworkPolicy::Host`, Python `network="host"`, JavaScript `{ mode: "host" }` (Node.js) | `host()`. Their listeners become private: turn auto-publishing on to keep them mirrored on the host, or `publish` the ports the host should reach |
| JavaScript `{ mode: "http" }`, which links every sandbox of the client | `offline()`, and a `name` on each sandbox to be reached |
| JavaScript `{ mode: "http", peers: [] }` | `peers(offline(), {})` |
| JavaScript `{ mode: "http", peers: [database] }` | `peers(offline(), { db: database })` |
| JavaScript `{ mode: "wisp", url, dnsUrl, requestUrl }` | `wisp(url, { dnsUrl, requestUrl })` |
| JavaScript `{ mode: "wisp", url, peers: [database] }` | `peers(wisp(url), { db: database })` |
| JavaScript `{ mode: "wisp", url, loopback: "egress" }` | `wisp(url, { loopback: "egress" })`, with its meaning to settle in [phase 0](#phases) |
| `sandbox.network.setWispUrl(url)` | unchanged: it acts on the chain's `wisp` exit |
| Rust `network_rules(rules)` | unchanged: the kernel's rules, asked about each connection a guest makes and each one a layer makes for it |
| CLI `--net=<rules>` | `policy(host(), patterns)`: its outbound rules become `allow` and `deny` patterns. Its inbound (`/in`) rules stay on the kernel's rules |
| Rust `network_provider(p)` | `Network::provider(p)` |

**What reaches into the guest is not part of the chain.** The chain says what
the guest can reach. These say who can reach the guest, and they stay where
they are, next to any network:

- **Local sites in a browser**: `ports.expose()` and `ports.onListen()`, served
  by a service worker on its own origin (`default.local.wasmer.site`, or one
  you host). Today they need `mode: "http"` or `"wisp"`. Here they work with
  any network, `offline()` included, because a guest can always listen.
- **Host ports**: `publish` and auto-publishing, two sandbox options, which
  need `host()` as the exit. `publish` forwards one host port to one guest
  port. Auto-publishing mirrors each port the guest listens on at the same
  host port, on the host's loopback or on the address the guest bound. `main`
  has it for Rust and the CLI; Python and JavaScript get it with `publish`.
  In the SDK it is off unless asked for, so a guest listener is private until
  one of the two shows it. `wasmer run` turns it on by default. `ports.wait`
  keeps its API and works for a private listener.

[Phase 5](#phases) adds the primitive under a local site,
`sandbox.fetch(url)`: a request into a guest server with no host port. With it
a local site can join a chain from the other side, because a route handler in
one sandbox can pass the request to a server in another.

### Rust

```rust
use wasmer_sdk::net::{Network, Policy, Response};

let network = Network::host()
    .policy(
        Policy::new()
            .allow(["registry.npmjs.org:443", "*.githubusercontent.com"])
            .deny(["private"])
            .on_resolve(|q| q.name.ends_with(".example.org")), // sync: runs inline, no future
    )
    .route("deb.debian.org", "https://debian-mirror.example")
    .route("api.local", |_request| async { Ok(Response::json(&serde_json::json!({ "ok": true }))) });

let sandbox = wasmer.sandboxes().create().package("wasmer/bash").network(network).await?;
```

- **Each method wraps the network it is called on**: `a.policy(p).route(…)` is
  `routes(policy(a, p), …)`. Reading down the chain goes from the exit toward
  the guest. `route` calls that follow each other make one layer.
- `SandboxBuilder::network` takes `impl Into<Network>`. The current enum
  converts, so existing code compiles, with a deprecation note.
- `policy` takes `impl Into<Policy>`, so a closure is `connect`. `on_resolve`
  and `on_connect` take plain closures, and `on_connect_async` covers a
  decision that has to wait. An existing `NetworkRules` converts too.
- A handler takes `http::Request<Body>` and returns `http::Response<Body>`.
  `http` is already a dependency.
- `SandboxBuilder::name("db")` names a sandbox, and `WasmerConfig` carries the
  client's setting. `peers` takes `impl Into<Peers>`: pairs of a name and a
  `&Sandbox`, or `Peers::Client` for the automatic form at that position.
- Builders stay infallible. A bad pattern or URL fails `create` with
  `Error::InvalidArgument`.
- The new types are the SDK's own and name no kernel type. What turns a
  `Network` into the kernel's network goes in `lib/sdk/native/src/wasix/`.
- `SandboxBuilder::publish` and `SandboxBuilder::auto_publish` are unchanged.

### JavaScript

```ts
/** A description of a network. Only the functions below make one. */
type Network = /* opaque */;

function host(): Network;
function wisp(url?: string, options?: {
  dnsUrl?: string;
  requestUrl?: WispUrlProvider;
  loopback?: "egress";
}): Network;
function offline(): Network;

function routes(inner: Network, map: Record<string, FetchRoute>): Network;
function policy(inner: Network, rules: Policy | Policy["connect"], options?: PolicyOptions): Network;
function peers(inner: Network, names?: Record<string, Sandbox>): Network;

interface SandboxOptions {
  name?: string;                      // the name the client's other sandboxes reach it by
  network?: Network;
  publish?: Record<string, number>;   // "127.0.0.1:8080" → guest port; needs host()
  autoPublish?: "off" | "loopback" | "same"; // mirror guest listeners on the host; needs host()
}

interface WasmerOptions {
  linkSandboxes?: boolean;            // default true; `peers` in a sandbox's chain overrides it
}
```

- Today's `{ mode }` objects convert where the table above gives an exact
  equivalent, with a deprecation note. A `peers` list with sandboxes in it has
  none, because a peer now needs a name, so it fails `create` with an error
  that says so.
- Handlers use the platform's `Request` and `Response`, in Node and browsers.
- Functions stay on the thread that created the sandbox. The kernel runs in
  workers, so each call is one message there and back. Lists and string routes
  never leave the worker.

### Python

```python
from wasmer_sdk import Response, Wasmer
from wasmer_sdk.net import host, policy, routes

network = routes(
    policy(
        host(),
        allow=["pypi.org:443", "files.pythonhosted.org:443"],
        deny=["private"],
    ),
    {
        "deb.debian.org": "https://debian-mirror.example",
        "api.local": lambda request: Response.json({"ok": True}),
    },
)
sandbox = await wasmer.sandboxes.create(packages=["python/python"], network=network)

# A function in place of the lists:
policy(host(), connect=lambda c: c.transport == "tcp" and c.port == 443)
```

- `network="host"` and `"disabled"` keep working.
- `policy` takes `allow`, `deny`, `resolve` and `connect` as keyword
  arguments.
- `create(name="db", …)` names a sandbox, `Wasmer(link_sandboxes=False)` is
  the client's setting, and `peers(inner, {"db": database})` is the map.
- `create(publish={"127.0.0.1:8080": 80}, …)` publishes a guest port, and
  `create(auto_publish="same", …)` mirrors every port the guest listens on,
  which is what code on `network="host"` sets to keep its listeners reachable.
- `Request` and `Response` are two small SDK classes with fetch's names. A
  handler, `resolve` or `connect` may be a plain function or `async def`.
- Functions cross through UniFFI's callback interfaces, which the progress
  observer already uses
  ([package_progress.rs:72](../lib/sdk/uniffi/src/package_progress.rs)).

### The CLI

Flags cannot nest, so they build one chain:
`routes(policy(host(), rules), map)`.

| Flag | Becomes |
| --- | --- |
| `--net` | `host()` |
| `--net=<rules>` | parsed as today. Its outbound rules become that policy's `allow` and `deny` patterns; its inbound (`/in`) rules stay on the kernel's rules |
| `--net-allow <pattern>`, `--net-deny <pattern>` (new) | that policy's `allow` and `deny` |
| `--net-route <host>=<url>` (new) | a string route around it |
| `--publish`, `--auto-publish`, `--dns` | as today. `--auto-publish` is `same` by default, so `wasmer run` mirrors listeners where the SDK does not |

## Speed

- **A layer is asked once per connection, not per read.** A layer that passes
  a TCP connection on returns the exit's own stream, so the guest's reads and
  writes do not go through it. A UDP socket sends to many destinations, so a
  policy wraps it and each send is one lookup in its table of decided flows.
- **Lists are matched in Rust** by a compiled matcher: a hash set for exact
  names, a suffix match for wildcards, sorted ranges for addresses. Today's
  rules are two scans of a `Vec` behind a `RwLock` on every check
  ([network_rules.rs:676](../lib/config/src/network_rules.rs)). Addresses
  learned from DNS go in a bounded table with their TTL, where today each
  resolution appends rules.
- **A function is called only for what the lists leave open**, once per
  connection or UDP flow.
- **Rust functions are synchronous** and run inline.
- **String routes stay in Rust.** Handler bodies stream, and connections are
  kept alive.
- **Nothing is added when nothing is used.** An exit alone is the exit's
  backend, unwrapped.

What a function costs per connection was measured on its transport, since
the callbacks themselves do not exist yet
([what was checked](#what-was-checked)). A JavaScript verdict is about 10 µs
and a plain Python function under 1 µs, against about 38 µs for a loopback
connection. An `async def` policy in Python is about 45 µs. Verdicts need no
cache.

## How it maps to the kernel

Read, not built:

- The kernel has the same idea already. A `Backend` is "where traffic for
  destinations outside the namespace goes"
  ([api.rs:923](../wlk/crates/vnet/src/api.rs)), with `lookup`, `connect`,
  `datagram`, `ping`, `frames`, `publish` and `peer_network`. `connect`
  returns a stream that may still be `Connecting`, and `lookup` answers
  through a callback, so a layer can wait for a function without blocking.
- The exits exist as backends: `HostBackend` (`vnet-host`), `WebBackend`
  (`vnet-web`, Wisp), and `SwitchBackend` (`vnet-switch`), which connects the
  machines on one in-runtime switch.
- `NetConfig::policy` is the kernel's one admission slot, asked before any
  backend: `allows_domain` and `resolved_domain` in its DNS server
  ([dns.rs:595](../wlk/crates/vnet/src/dns.rs)), `allows_socket` before a
  connection, bind or datagram.
- `MachineBuilder::network(Arc<Net>)` takes a network the embedder built, and
  the SDK builds one per command today in `run_network`.
- A `Net` is one namespace and holds no machine: its state is behind its own
  lock, and time reaches it as an argument from the caller, which reads the
  client's one host clock. So several machines can hold the same `Net`.

Proposed:

- **One `Net` per sandbox.** The SDK builds the `Net` once for the sandbox
  and gives the same one to the machine of every command. The spike does this
  for `host()` with no kernel change, and for a provider with a view of that
  `Net` per command ([what was checked](#what-was-checked)). In a browser all
  runtime workers
  share one Rust heap (`docs/architecture/browser.md`), so the same holds
  there; that was read, not run.
- **Each layer is one `Backend` that wraps its inner `Backend`.** The SDK
  walks the description from the exit outward and builds them, once per
  sandbox.
- **`routes`**: its `lookup` answers routed names with reserved addresses. Its
  `connect` serves those addresses with an HTTP/1.1 server. **hyper's server
  cannot be that server in a browser**: it builds for
  `wasm32-unknown-unknown` and traps on its first poll there, because it
  reads the wall clock ([what was checked](#what-was-checked)). So the layer
  has one small server of its own, the same code on native and in browsers
  ([below](#the-routes-layers-server)).
- **`policy`**: it checks `lookup`, `connect` and each datagram destination,
  and keeps a stream `Connecting` while a function decides, so a refusal is a
  refusal and not a reset. It refuses `ping` and `frames`, as the kernel's
  slot refuses every transport but TCP and UDP while a policy is installed.
- **`peers`**: a port on the client's switch. Its `lookup` answers a peer's
  name with that peer's address on the switch, from the client's table of
  named sandboxes or from its own map. Its `connect` reaches those addresses,
  and `inner` gets the rest. The table is read at each lookup, so a sandbox
  created later is reachable.
- **The SDK builds the `Net` for the `host` exit itself**, around the kernel's
  `HostBackend`, where today `Native` leaves it to the machine. That makes
  `Native` the one host network.
- **`Ports::wait` stops going through the host.** Today it connects to
  `127.0.0.1:port` on the host through the provider
  ([wasix/mod.rs:196](../lib/sdk/native/src/wasix/mod.rs)), which works only
  because `Host` mirrors every listener there. With private listeners it has
  to ask the guest's network, and the kernel has the call:
  `Net::inbound_sink(address).poll_room()` answers `Ready`, `Full` or `Gone`
  from the namespace's listeners ([net.rs:882](../wlk/crates/vnet/src/net.rs)).
  No connection is opened, so the caveat about servers that accept only once
  goes away. With one network per sandbox it is one question to one network.
  Waiting for a listener to appear still means asking again, as
  today's probe does every 50 ms. The same sink's `incoming(stream, …)` hands
  a host-made stream to a guest listener, which is the path `publish` uses and
  what phase 5's `sandbox.connect(port)` needs.
- **The v1 HTTP client imports are decided by the same chain** before they
  reach the client's HTTP client.
- The client's `HttpClient` buffers whole bodies
  ([http.rs:146](../lib/package/src/http.rs)). String routes need a streaming
  request, which is an addition to that trait.

### The `routes` layer's server

Decided, 2026-12-08: one small HTTP/1.1 server, written for this layer, the
same code on native and in browsers, so one set of tests covers both. It
parses with `httparse`, which hyper itself parses with, which is in
`Cargo.lock` already, and which runs on the browser target
([what was checked](#what-was-checked)).

hyper is not there to do these, so the server does them itself:

- read a request's head across several reads, and refuse one over a size
  limit;
- frame bodies by `Content-Length` and by chunked encoding, in both
  directions, as streams;
- answer `Expect: 100-continue`, which curl sends before a large upload;
- serve the requests of one connection one after another, and close on
  `Connection: close`;
- keep answering a guest that shuts its write side down after its request,
  which hyper's default builder does not do.

It does not switch protocols. An `Upgrade` header is ignored, as HTTP
allows, so a WebSocket does not go through a route.

### What the kernel lacks

Confirmed in its code:

1. **A layer cannot answer `REFUSED`.** The DNS server maps `NotFound` to
   `NXDOMAIN`, and `Failed` and `Provider` to `SERVFAIL`
   ([dns.rs:512](../wlk/crates/vnet/src/dns.rs)). `REFUSED` comes only from
   its own policy slot. A layer can refuse a name today as `NXDOMAIN`; the
   exact code needs one more `LookupError` case. The spike adds it
   (`LookupError::Refused`, seven lines in three kernel files), and a guest
   then reads `REFUSED`.
2. **The switch does not fall through, and does not resolve.**
   `SwitchBackend::connect` answers `EHOSTUNREACH` for an address no peer
   owns, and it has no `lookup`, so every name fails
   ([vnet-switch/src/lib.rs](../wlk/crates/vnet-switch/src/lib.rs)). Both
   belong to the `peers` layer, which wraps the switch's port: it answers the
   names, and passes what is not a peer's to `inner`.

What looked like a gap and is not:

3. **Peer connections skip `connect`, unless the layer says otherwise.** The
   kernel asks `peer_network(address)` and, given a network, connects across
   namespaces itself ([net.rs:926](../wlk/crates/vnet/src/net.rs)). A layer
   that answers `None` there gets the connection through `connect`, with the
   port, and `SwitchBackend::connect` already reaches a peer's listener that
   way. So a policy over `peers` needs no kernel change. The cost is that the
   peer sees a source port the switch picked, not the guest's.
4. **Loopback never reaches a backend.** A local or loopback destination
   routes inside the namespace
   ([iface.rs:1627](../wlk/crates/vnet/src/iface.rs)), so `localhost` is each
   sandbox's own and peers by name fit as they are. A host network already
   gives the guest a gateway address, `10.0.2.2`, that reaches the host's
   loopback, and the backend sees that connection as `127.0.0.1`
   (`NetConfig::host_default`, `Net::host_view`). Two things follow. Wisp's
   `loopback: "egress"` can keep a meaning: the gateway address reaches the
   proxy's loopback. And a policy's `loopback` set covers the gateway address
   with no special case.

One more gap came with one network per sandbox:

5. **A backend cannot tell machines apart.** `Network::provider(p)` runs on
   the SDK's adapter (`provider_net.rs`), which keeps one group of provider
   work per command: a kill cancels that command's work, the command's end
   waits for it, and a sibling is not touched. With one network per sandbox
   there is one backend for all commands, and nothing tells it which machine
   a socket belongs to. A run showed what is lost when the adapter's group
   simply becomes the sandbox's ([what was checked](#what-was-checked)).
   Decided by the owner, 2026-12-08: the kernel says which machine.

   Built in the spike, 2026-12-08: **each machine gets a view of the
   sandbox's network.** `Net::view(backend)` in `wlk-vnet` returns another
   handle to the same namespace with a backend of its own. A socket made
   through a view sends what leaves the namespace to the view's backend.
   Everything else is the namespace's: ports, loopback, interfaces, routes
   and settings. The adapter gives each command a backend of its own, as it
   does on `main`, so its group, its cancel and its join stay as they are.

   - It is small: 52 lines in `wlk-vnet`'s `net.rs` and 2 in `udp.rs`. A view
     is a second `Net` that shares the first one's state, settings and id
     counter. A socket keeps the handle it was made through, so not one of
     the some thirty reads of the backend or of the endpoint interface had
     to change. An earlier version of this plan expected every one to.
   - What did change is where the crate asks whether two handles are the
     same namespace: the namespace ids (`nsid`) and two checks in UDP now
     compare the shared state, not the handle.
   - The kernel crate and the facade need no change. A view is a `Net`, so
     `MachineBuilder::network` takes it as it is.
   - `host()`, `wisp()` and `offline()` do not need a view. One backend for
     the sandbox is what they have in the spike.

   Left for the real change, read and not run:

   - A weak reference to a namespace (a peer's id, the other end of a veth,
     a publication) names the handle it was made through and ends with it.
     That holds for how the SDK uses views, where only a sandbox's own
     namespace has them and what a command makes ends with its machine. The
     real change should point these at the shared part.
   - Each view has its own endpoint bookkeeping. Two commands that bind one
     address with `SO_REUSEPORT` are two groups to the provider, not one.
   - What a guest sets through the provider (addresses, routes, a bridge)
     is now the sandbox's. A command killed in the middle of such a change
     leaves the namespace marked unavailable for every command until a later
     change succeeds; on `main` that state went away with the command.

The kernel's policy slot is not used by the layers. It stays for the embedders
that set it, and for the CLI grammar's inbound rules (`/in`), which a policy
layer has no place for because it decides outbound traffic only.

## What was checked

On 2026-12-07, on one macOS machine. Nothing was left in the tree: the probe
test was removed after its run, and the other probes were scratch files.

| Reading | How | Result |
| --- | --- | --- |
| A DNS name rule expanded once (fixed since, PR 161) | A temporary test in `wasmer-config`, run with `--features network-rules` | Confirmed. `*.b.com:443`: `x.b.com` expands and connects; `y.b.com` is allowed by DNS, `expand_domain` returns `DomainAlreadyExpanded`, and its address is refused. `a.com:443` with a new address: the same. Not run through the CLI end to end |
| The kernel cannot refuse a name from a layer | Read `respond` in `dns.rs` | Confirmed, and narrower than first written: `NXDOMAIN` and `SERVFAIL` are available, only `REFUSED` is not |
| The switch does not fall through | Read `SwitchBackend` | Confirmed. It also has no `lookup` |
| Peer connections skip `connect` | Read `Net::hop` and `SwitchBackend::connect` | Confirmed, with a way through that needs no kernel change. That way was read, not run |
| Loopback is private | Read `Ifaces::route`, `NetConfig::host_default`, `Net::host_view` | Confirmed. The gateway alias already exists on host networks. Run in the spike: a layer sees a connection to the gateway as `127.0.0.1` |
| The kernel can say whether a guest listens on a port | Read `Net::inbound_sink` and `GuestListenerSink::poll_room` | Confirmed in code, and run in the spike for `Ports::wait`. It is public, opens no connection, and the same sink accepts a host-made stream (that part is still unrun) |
| hyper's server on the browser target | A scratch crate on hyper 1.11.1 with `server` and `http1`: tests on native, then built for `wasm32-unknown-unknown` and called from Node | It builds, and on native it serves requests with bodies over a caller's byte stream with no tokio runtime and no timer. In wasm it traps on the first poll: the dispatcher updates hyper's cached date on every poll, which calls `SystemTime::now`, and std has no clock on that target. `auto_date_header(false)` does not avoid it |
| hyper and a half-closed guest | The same crate, on native | With the default builder the second of two requests fails with `IncompleteMessage`. With `half_close(true)` both are answered |
| `httparse` on the browser target | 2026-12-08. A scratch crate on httparse 1.10.1, the version in `Cargo.lock`: a test on native, then built for `wasm32-unknown-unknown` and called from Node | It parses a request's head there, whole and split across two reads, with the same result as on native. The module has no imports. Only the parser was run; the server is not written |
| Commands of one sandbox have separate networks today | 2026-12-08, on `main`'s code with `Native`. One command listens on `127.0.0.1`, a second command of the same sandbox connects there | Confirmed: `ECONNREFUSED` |
| Two commands under one published port today | 2026-12-08, the same tree. A sandbox with `publish`, two commands started one after the other while the first runs | The second does not start: `cannot publish … Address already in use` |
| Machines can share one `Net` | 2026-12-08, in the spike. The runner builds one `Net` per sandbox and every command's machine gets it. A server command, then two client commands one after the other, then the server is killed; all of it twice on the same sandbox | It works. Both clients get their answer, the second after the first one's machine is gone, and the network serves a new server after the first was killed. The SDK's whole test suite passes on it |
| What a shared `Net` depends on in a machine | Read `Net`, the kernel's callers and `Timekeeper` | Nothing: the kernel passes the monotonic time of the client's host clock, which is one clock for all machines |
| The provider adapter's scope | Read `provider_net.rs` and the tests of `network.rs` and `network_host.rs` | One group of provider work per command, with cancel and join |
| One provider adapter per sandbox, with nothing else changed | 2026-12-08, tried in the spike and taken out again: one adapter and one `Net` for the sandbox, closed when the sandbox closes. Every test of the SDK crate | 151 pass and 4 fail. After a kill, the killed command's pending lookup is not cancelled (`killed_v1_resolver_joins_its_provider_future_and_keeps_sibling_live`), and "a kill cancels the program's network" no longer holds (`explicit_kill_escalates_inflight_close_and_joins_both_without_rewriting_observed_exit`). A kill does not cut short a lingering close (`run_owner_cancel_escalates_pending_positive_linger_and_keeps_sibling_live`). A command that exits with a lingering socket ends in an `EINVAL` (`normal_guest_exit_with_positive_linger_preserves_accepted_bytes`); that one was not traced, and looks like the sandbox's close meeting a close the command's end used to wait for. The two tests about a sibling staying untouched pass |
| A view of the network per machine | 2026-12-08, built in the spike (`Net::view`). A `wlk-vnet` test with two views of one namespace, each with its own recording backend; an adapter test with two commands' views over one fake provider; a guest test with a server command and two clients on a provider sandbox; every test of the SDK crate, twelve times | It works. The views share the ports and loopback, each socket's outbound work goes to its own view's backend, and the namespace keeps one id for a peer whichever view names it. Closing one command's provider work cancels its pending connection and not the other's. The four tests the one-adapter trial failed pass. 156 tests pass, in 12 of 12 runs. The adapter test fails when the two commands get separate namespaces, and when they get one group of provider work |
| Who carries loopback under a provider | 2026-12-08. The guest test with a recording provider around the host's network; read the adapter's endpoint interface (`provider_net/endpoints.rs`) | The provider. It was asked for each of the four connections between the commands. The adapter takes every bind (`select_bind`) and every connect (`select`). The same test passed before the view was built, when each command had a network of its own: the commands met on the host's loopback |
| When the namespace checks a port a provider gave | 2026-12-08, the adapter test: one command holds a UDP port, the other binds it, and the fake provider gives it out again | After the provider answered. The provider is asked for the second bind, and the namespace then refuses it with `EADDRINUSE` |
| What a JavaScript function costs | A worker asking its parent and waiting, 20 000 times, three runs | Node 26: median 8.7 µs, 99th percentile 16 µs. Chromium 156 in the desktop app: 10.4 µs on average |
| What a Python function costs | Python 3.9.6. Native code calling a Python function through a ctypes pointer, as UniFFI does; and a thread asking a coroutine on an event loop and waiting | Plain function: about 0.25 µs. `async def`: median 45 µs, 99th percentile 69 µs |
| For scale | One loopback TCP connection in Node | Median 38 µs, 99th percentile 82 µs |

What these numbers are not: the callbacks through the SDK, which do not exist
yet. They time the transport a callback would use, with an idle main thread
or event loop. A page or a loop that is busy delays a verdict by as long as
it is busy. UniFFI calls Python from a Rust thread, which adds taking the
interpreter lock; the ctypes figure does not include that.

### What moved on `main`

On 2026-12-08 the code this plan read was compared with `main` at
`a9d732e63e`. The tree it was written in shares no commit with that history,
so the two were compared file by file. The links in this document were then
moved to `main` at `b7526eb5a0`.

| What | On `main` now |
| --- | --- |
| The kernel's `Backend`, `LookupError`, DNS server, routing, `Net::hop`, `peer_network`, `Net::inbound_sink` | The same code, apart from crate names (`wasixv2_abi` is `wlk_abi`). In `net.rs`, `inbound_sink` is at line 882 and the peer lookup at 926 |
| The switch | The same, apart from how it sets auto-publishing |
| Auto-publishing | New. The kernel's `NetConfig::auto_publish` takes one host address for loopback listeners and one for the rest. The SDK has `SandboxBuilder::auto_publish` (`Off`, `Loopback`, `SameAddress`; off by default; `Native` only), and `wasmer run` has `--auto-publish`, `same` by default |
| The facade crate | `lib/wasix/api` is `lib/wasix/runtime` (`wasix_runtime`). `Dns` is unchanged, and the machine builder passes auto-publishing to the default network |
| The SDK's network code | `NetworkPolicy`, `publish`, `network_rules`, `network_provider` and `Ports::wait` are unchanged. `probe_tcp` is at `wasix/mod.rs:196` and the `NetworkRules` re-export at `lib.rs:61` |
| The rule parser, `HttpClient`, the Python package | Unchanged files |
| The JavaScript and UniFFI bindings | Crate renames only |
| Docs | `docs/SDK-CLI.md` is `docs/architecture/sdk-and-cli.md`, and `docs/architecture/networking.md` describes the kernel's networking as this plan read it |

The runs were not repeated there. The DNS rule's fix was written and tested
on that tree and is merged
([PR 161](https://github.com/wasmerio/wasmer-next/pull/161)).
The hyper, `httparse` and callback probes do not use this repository.

### The spike

On 2026-12-08, on `main` at `a9d732e63e`, on a branch of its own
(`spike/net-policy-layer`). It is not part of this document's change: the
implementation follows in pull requests of its own, and the paths below are
that branch's. It builds one path end to end, in Rust only, and since
the owner's decisions that day it gives a sandbox one network, under a custom
provider too:

```rust
use wasmer_sdk::net::{Network, Policy};

let sandbox = client
    .sandboxes()
    .create()
    .package(package)
    .network(Network::host().policy(
        Policy::new()
            .allow(["registry.npmjs.org:443", "10.0.0.0/8:5432"])
            .deny(["private"]),
    ))
    .await?;
```

| Piece | Where | Size |
| --- | --- | --- |
| The description (`Network`, `Policy`) and the pattern grammar of this plan, compiled when the sandbox is created | `lib/sdk/native/src/net.rs` | 320 lines, and 85 of tests |
| The policy layer: one `Backend` around the inner one | `lib/sdk/native/src/wasix/policy_layer.rs` | 300 lines, and 255 of tests |
| Building the sandbox's host network once, with the layers around `HostBackend`; `Ports::wait` asking that network | `lib/sdk/native/src/wasix/mod.rs` | 75 lines |
| `LookupError::Refused` | `wlk/crates/vnet` (`api.rs`, `dns.rs`), `wlk/crates/kernel/src/net.rs` | 7 lines, and one more case in a kernel test |
| A view of a network: `Net::view(backend)` | `wlk/crates/vnet/src/net.rs`, `udp.rs` | 54 lines, and 66 of tests |
| One `Net` per sandbox for a provider and for no network, with a view per command | `lib/sdk/native/src/wasix/mod.rs` | about 40 lines changed in that file, and 98 of tests in `provider_net/tests.rs` |

What it proved, each by a run:

| Question | How | Result |
| --- | --- | --- |
| Does a layer that wraps `HostBackend` fit with no other kernel change? | Built. The SDK makes the `Net` the facade makes for `Native` (`NetConfig::host_default()`, the DNS setting, auto-publishing, the kernel's policy slot) and puts the layers around the backend | Yes. The layer forwards every method `HostBackend` has except `ping`, which it refuses, and vsock, which the SDK does not set up. The 18 tests of `network_host.rs` and the 2 of `ports.rs` pass, publishing and auto-publishing among them |
| Does the layer see the gateway address as loopback? | A guest connects to `10.0.2.2:<port>` with a host server on `127.0.0.1:<port>` | Yes. `allow: ["127.0.0.1:<port>"]` lets it through and the bytes come back; `deny: ["loopback"]` refuses it |
| What does a refused connection look like in the guest? | The same guest under `allow: ["192.0.2.0/24"]` and under `deny: ["loopback"]` | `connect` fails with `EPERM` |
| What does a refused name look like in the guest? | A guest sends a DNS query for `refused.test` to `10.0.2.3:53` under `allow: ["allowed.test:443"]` and exits with the answer's code | `REFUSED` (5). With the layer turned off the same test reads `NXDOMAIN` (3) |
| Does a name pattern admit the addresses the name was answered with, on its ports only, and does `deny` still win? | Unit tests of the layer over a stand-in inner backend | Yes, for a name, a `*.` pattern, a name answered a second time with another address, an address denied by a set, and a name denied on one port. Not run with a guest: that needs a resolver the test controls |
| Can the commands of a sandbox share one network? | The runner builds one `Net` when the first command starts. A server command listens on `127.0.0.1`; two client commands connect, one after the other; the server is killed; then all of it again on the same sandbox | Yes, with no kernel change. On `main`'s code the same test fails with `ECONNREFUSED` |
| Can `Ports::wait` see a listener that is not published, without connecting? | A guest listens on an unpublished port, once on its loopback and once on every address, and blocks in `accept`; the host waits on that port, on another port, and again after the guest is killed | Yes. The wait succeeds on the listener's port only, the guest is still in `accept` when it is killed, and the wait times out once the guest is gone. It works the same with a policy layer in place |
| Does a bad pattern fail early? | `allow: ["example.org:http"]` | `create` fails with `` `Policy::allow`: `<pattern>` is not a pattern: <why> `` |
| Can a provider's sandbox have one network and keep what it has per command? | `Net::view`: one `Net` for the sandbox and a view per command, with the command's own adapter as the view's backend. The tests of [what was checked](#what-was-checked) | Yes. Nothing else in the SDK changed: a command's start, kill and end are as on `main`, and every test passes, the four that the one-adapter trial failed among them |

Both policy tests fail when the layer is left out, so they test the layer.
Checks run: `cargo fmt`, clippy with the flags of `make lint` on the SDK and
with `-D warnings` on `wlk-vnet` and `wlk-kernel`, the 251 tests of
`wlk-vnet`, and every test of the SDK crate (156 pass, in 12 of 12 runs). The
tests of `wlk-kernel` and `wlk-vnet-host` fail the same on that machine with
the view and without it: the 12 `mapped` tests, six of `wlk-vnet-host`, and a
seventh there that changes from run to run. On one macOS machine only; not on
Linux, and not in CI.

One fix to a test helper came with it. On macOS the host echo server of
`network_host.rs` read from a socket that had inherited the listener's
non-blocking mode, and failed when it read before the guest wrote. That made
the file fail in 5 of 30 runs, in tests of `main` as well as the spike's.
With the accepted socket set to blocking it passed 40 of 40.

What it found that this plan did not say:

1. **The SDK made one network per command, not per sandbox.** Each `start`
   built a machine and a `Net`, so the spike first built the layers once per
   command. The owner then decided on one network per sandbox, and the spike
   was changed to it for `host()`: the layers, and what a name pattern
   learned, are the sandbox's, and `Ports::wait` asks one network.
2. **`SandboxBuilder::network` can take both.** It takes
   `impl Into<Network>`, and a `NetworkPolicy` converts into a network with no
   layers, so today's callers compile unchanged.
3. **`localhost` never reaches a layer.** The DNS server answers it itself, in
   line with [loopback being private](#what-the-kernel-lacks).
4. **The matcher is the spike's own.** This plan says the patterns compile
   into the rule types `wasmer-config` has. The spike did not do that: its
   matcher is 200 lines in `net.rs`, keeps a scope (transports and ports) per
   pattern, and learns a name's addresses in the layer. Whether the CLI's
   grammar should parse into this matcher, or this one into those types, is
   open.
5. **Under a provider the guest's `localhost` is the provider's.** The adapter
   hands the provider every bind and connect, so the commands of a provider's
   sandbox met at `localhost` before any of this, through the provider.
   Problem 8's `ECONNREFUSED` was measured on `Native` and is `Native`'s.
6. **A layer over a provider has more to wrap.** For the same reason a layer
   that wraps only `Backend`'s `connect` sees none of a provider's
   connections. Over `Network::provider(p)` a layer has to wrap the endpoint
   interface too (`Backend::endpoint_namespace`). The spike's policy layer
   does not, and refuses to be built over a provider.
7. **A view cost far less than this plan said.** See
   [what the kernel lacks](#what-the-kernel-lacks), item 5.

Choices the spike made that nobody decided, to confirm or change:

- A `deny` pattern with a transport or ports refuses connections, not the DNS
  question. Only a `deny` with neither refuses the question.
- A reverse lookup (an address's name) is decided by the address patterns.
- A layer over `Host`, over a provider or over no network fails at `create`:
  `a policy needs Network::host() as the network it wraps`.
- A datagram that arrives is not decided. Only where the guest sends is.

What it does not cover:

- What a name pattern learned never expires. The real layer has to drop an
  address when the answer's lifetime ends.
- `publish` is still made by each command, so two commands under one
  published port still cannot run at once. The network is made at the first
  command, not at `create`.
- A provider's sandbox still asks `Ports::wait` by connecting through the
  provider, and still publishes per command. Its one network could answer the
  wait as `host()`'s does; that was not tried.
- A sandbox with no network shares one namespace too. Its policy refuses
  every address, so there is nothing in it to share; no guest ran it.
- What is listed as left for the real change under
  [what the kernel lacks](#what-the-kernel-lacks), item 5.
- Functions (`resolve`, `connect`), sniffing, `routes`, `peers`, `offline`
  and `wisp`.
- JavaScript, Python and the CLI.
- The v1 HTTP client imports, which do not pass through the layer yet.
- IPv6 and UDP with a guest. The matcher's tests cover both; no guest ran
  them.
- Speed. A passing connection costs one lock and a scan of the lists; it was
  not measured.

## Phases

| Phase | Delivers | New mechanism |
| --- | --- | --- |
| 0 | JavaScript networking back on the v2 kernel, as `host()` in Node, and `wisp()`, sandbox names and `peers()` in browsers. Needed before any JavaScript item below; separate work | the bindings' provider, kernel gap 2 |
| 1 | The functions and the description, in Rust and Python, and in JavaScript's types. `host`, `offline`, and `policy` with `allow` and `deny`. The rule matcher, with the test for a name rule's second expansion. One network per sandbox, with `publish` held by the sandbox. `host()` with private listeners, `publish` and auto-publishing in Python and JavaScript, and `Ports::wait` asking the sandbox's network | one `Net` per sandbox, the policy layer, kernel gap 1, `Ports::wait` on `Net::inbound_sink`. For `Network::provider(p)`: kernel gap 5, the view of a network per machine |
| 2 | `routes` over plain HTTP: string routes, then handlers in Rust, Python, JavaScript | the routes layer with its own HTTP/1.1 server, streaming in `HttpClient` |
| 3 | `resolve` and `connect`, rerouting, sniffing | pending lookups and connects in the policy layer |
| 4 | HTTPS routes: the SDK makes a certificate authority per sandbox, adds it to the guest's trust store, and serves routed names on 443 | TLS in the routes layer |
| 5 | Host to guest without a host port: `sandbox.connect(port)` and `sandbox.fetch(url)`, as unkernel's `vm.connect` and `vm.fetch`. Exits and layers written in JavaScript or Python, as a pair of byte streams | a host-made stream handed to a guest listener through `Net::inbound_sink`, which exists |

Phases 1 to 3 give what unkernel has. Each one is useful by itself, and phase
1 alone gives Python and Rust an allow list by name and IP.

**Where it stands, 2026-12-10.** [PR 185](https://github.com/wasmerio/wasmer-next/pull/185)
has phases 1 to 3 in Rust and Python, phase 0 in Node.js (`host()`, `offline()`,
policies and routes, with functions), `publish` and auto-publishing in Node.js,
and phase 5's `sandbox.connect` and `sandbox.fetch` in Rust, JavaScript and
Python. Not built yet: JavaScript in browsers (the rest of phase 0), `wisp`,
`peers`, HTTPS routes (phase 4), `ports.expose` and exits written in
JavaScript or Python (the rest of phase 5), `connect` and `fetch` through a
provider, a policy or routes around a provider, and CLI flags for functions.

## Decisions for the owner

1. **Shape: decided, 2026-12-07.** A network is built by chaining functions,
   as in unkernel. The earlier draft's single flat value is dropped.
2. **Names.** Decided, 2026-12-07: short ones, `host`, `wisp`, `offline`,
   `routes`, `policy`, `peers`, in a `net` module in Rust and Python and as
   named exports in JavaScript. Unkernel's own (`fetchRoutes`,
   `policyBackend`, `wispBackend`, `directBackend`) are not used.
3. **One host network.** Decided, 2026-12-07: `host()` means the kernel's own
   network, with listeners private until published. Two things follow.
   Code on `NetworkPolicy::Host` or Python's `network="host"`, which mirror
   guest listeners on the host at `0.0.0.0`, has to ask for that: with
   auto-publishing, which `main` has gained since and which mirrors them as
   before, or with `publish` for the ports the host should reach.
   Auto-publishing stays off by default in the SDK, as it is on `main`. And
   `Ports::wait` can no longer probe the host's loopback, so its replacement
   ships with `host()` in phase 1 and does not wait for phase 5.
4. **Lists and a function in one policy.** Decided, 2026-12-07: the function
   is asked only for what the lists leave open ("npm always, ask me about the
   rest"). Where both must agree, chain two policies:
   `policy(policy(inner, { allow }), fn)`.
5. **Peers.** Decided, 2026-12-07: a guest reaches a peer by name; the named
   sandboxes of one client are linked automatically; a policy decides about
   automatic links too, because a chain with no `peers` acts as if `peers`
   wrapped its exit; and the setting that turns automatic links off is on
   the client (`linkSandboxes`), where each sandbox can override it. The
   override is `peers` in the sandbox's chain, so there is no second flag on
   `create`: `peers(inner)` links it when the client's setting is off, and
   `peers(inner, {})` isolates it when the setting is on.
6. **HTTPS routes.** Decided, 2026-12-07: opt-in per `routes` layer, as in
   `routes(inner, map, { https: true })`, in phase 4, after the plain-HTTP
   routes have users. They need a certificate authority in the guest's trust
   store and a TLS dependency. Until then a handler cannot add a secret to
   requests for an HTTPS-only API.
7. **Where a route's forward leaves.** Decided, 2026-12-07: from the host, as
   in unkernel. It lets a route reach a mirror or an API the guest must not,
   and it is the only way a browser can forward to an HTTPS target. No policy
   sees the forward target.
8. **Pattern strings next to the CLI grammar.** Decided, 2026-12-07: `allow`
   and `deny` take pattern strings in the three languages and in the new
   `--net-allow` and `--net-deny` flags. `--net=<rules>` keeps its grammar,
   and both compile to the same rules. Built that way on 2026-12-10, after a
   review found the first implementation kept two rule systems for outbound
   traffic: the CLI compiles the outbound rules of `--net=<rules>` into the
   policy's patterns, so outbound has one matcher, and the inbound (`/in`)
   rules stay on the kernel's rules. Three meanings move with it:
   `*example.com` is `example.com` and the names under it, not
   `badexample.com`; `dns:allow=*` admits any address on its ports; and a
   `dns:deny` rule also refuses the addresses of the names it denies.
9. **The `routes` layer's HTTP server.** Decided, 2026-12-08: one small
   HTTP/1.1 server on `httparse`, for native and browsers. The alternative
   was hyper on native and the small server only in browsers, which is two
   code paths to test.
10. **One network per sandbox.** Decided, 2026-12-08: a sandbox has one
    network, and its commands share it. For `host()` the spike does it with
    no kernel change. Also decided that day:
    - **A custom provider's network** (`Network::provider(p)`) is one per
      sandbox too.
    - **The kernel tells a backend which machine a socket belongs to**, so
      the provider's adapter keeps one group of work per command inside the
      sandbox's one network, and every guarantee it gives today stays. The
      other way, the adapter's scope becoming the sandbox, was tried first
      and fails four tests ([what was checked](#what-was-checked)): a kill no
      longer cancels the killed command's provider work or cuts short its
      lingering close, a command's end no longer waits for its sockets to
      close, and one case ends in an error. The kernel's part is a view of
      the network per machine, built in the spike
      ([what the kernel lacks](#what-the-kernel-lacks), item 5): every test
      passes on it.

    - **Under a provider, `localhost` is the provider's.** The adapter hands
      the provider every bind and connect, loopback included, as on `main`.
      That is the contract a provider has, and the docs say it: with a
      provider, the provider decides what `localhost` reaches. The other way
      was for the adapter to leave loopback to the namespace, so that a
      provider's sandbox had a `localhost` of its own as `host()` does. It
      would have changed what every provider sees, and was not tried.

    - **The network is made at `create`**, with the published ports bound
      there, so a taken port or a bad chain fails `create` and not a command.

    Nothing inside it is left to decide.

11. **Written names are verified, not followed.** Decided, 2026-12-10, after
    the review of the first implementation, which connected by the written
    name when the guest had not resolved it here. That let a guest get past
    a `connect` function that approves by address, and made every layer
    that connects for the guest resolve and re-check names. Now a sniffed
    SNI or `Host` is told to `connect` only when this network answered that
    name with the address the guest connected to, and the connection always
    goes to that address or where `connect` sends it. This replaces the
    earlier "names hold by default". A `deny` name pattern therefore refuses
    a connection only through the addresses this policy answered the name
    with.

## Not in this plan

- Tunnels such as unkernel's Tailscale client, and vsock.
- The C API and Swift.
- Network settings in `wasmer.toml` or an app's configuration.

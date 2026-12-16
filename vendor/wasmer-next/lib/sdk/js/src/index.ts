import "./node-compat.js";
import init, {
  closeGui,
  setSDKUrl,
  setWorkerUrl,
  WasmerCore,
  PackageLoadCancellation as CorePackageLoadCancellation,
  type CommandCore,
  type FetchedCore,
  type GuestStreamCore,
  type PackageCore,
  type ProcessCore,
  type SandboxCore,
} from "../pkg/wasmer_sdk_js.js";
import { startMemoryCopies } from "./memory-copies.js";
import {
  NetworkFunctions,
  type ConnectFunction,
  type NamedFunction,
  type ResolveFunction,
  type RouteFunction,
} from "./network-functions.js";

export type {
  ConnectFunction,
  Connection,
  Question,
  ResolveFunction,
  RouteFunction,
  Verdict,
} from "./network-functions.js";
import {
  WebGpuCanvases,
  webGpuGuestsSupported,
  type WebGpuCanvas,
  type WebGpuCanvasProvider,
} from "./webgpu-canvas.js";
import { GuiWindows, type GuiOptions, type SandboxGui } from "./gui.js";

export { observeCanvasDelivery } from "./webgpu-canvas.js";
export type { WebGpuCanvas, WebGpuCanvasProvider } from "./webgpu-canvas.js";
export type {
  GuiCanvasProvider,
  GuiLimits,
  GuiOptions,
  GuiPermissions,
  SandboxGui,
} from "./gui.js";

export interface WasmerOptions {
  outputBytes?: number;
  /**
   * Parallelism advertised to WASIX guests. Browser workers carry a complete
   * WebAssembly runtime, so browsers default to 2 instead of exposing the
   * host's raw logical CPU count. Node defaults to the host-reported value.
   */
  parallelism?: number;
  wasm?: Parameters<typeof init>[0];
  /**
   * Persistent package and registry caching. Browsers use an origin-scoped
   * cache namespace; Node uses `directory`, which defaults to `.wasmer`.
   */
  cache?: false | "memory" | CacheOptions;
  /**
   * Run every WASIX thread on a dedicated worker that stops when the thread
   * exits. Stopping the worker disposes its JavaScript isolate, which frees
   * the guest's memory immediately instead of at that worker's next garbage
   * collection. Each thread then pays for a worker start (tens of
   * milliseconds), so this is off by default.
   */
  workerPerThread?: boolean;
  /**
   * Bytes of finished guests' memory that each pool worker may keep before
   * it runs a garbage collection, which frees it. Idle workers also collect
   * about a second after their last guest. Where no collection hook is
   * available (browsers), the worker is replaced instead. 0 leaves this to
   * the JavaScript engine, which may keep dead guest memory indefinitely.
   * Defaults to 192 MiB.
   */
  guestMemoryGcBudget?: number;
}

export interface CacheOptions {
  /** Node-only cache root, resolved when the client is created. */
  directory?: string;
  /** Logical browser cache namespace. */
  namespace?: string;
  /** Read existing entries without writing new ones. */
  readOnly?: boolean;
}

export type PackageSource = string | Uint8Array | Package;
export type CommandSelector = string | Package | CommandRef;
export type FileContents = string | Uint8Array;

/** A WASI/WASIX command referencing a named module in its package. */
export interface PackageCommandDefinition {
  module: string;
}

/** Executable content used to create a package without a WEBC archive. */
export interface PackageDefinition {
  modules: Readonly<Record<string, Uint8Array>>;
  commands: Readonly<Record<string, PackageCommandDefinition>>;
  /** Command name; inferred when there is exactly one command. */
  entrypoint?: string;
  /** Bundled files at canonical absolute guest paths, e.g. /data/config.json. */
  files?: Readonly<Record<string, FileContents>>;
}

export interface WispConnectionRequest {
  /** The endpoint that failed, when retrying a configured WISP server. */
  url?: string;
  /** The connection error that caused the SDK to request another endpoint. */
  error?: Error;
}

export type WispUrlProvider = (
  request: WispConnectionRequest,
) => string | Promise<string>;

declare const networkBrand: unique symbol;

/**
 * A description of a network. Only `host()`, `offline()`, `policy()` and
 * `routes()` make one.
 *
 * An exit says where traffic leaves, and a layer wraps a network. The
 * description holds no sockets: a sandbox builds its network from it when it
 * is created, and its commands share that network.
 *
 * ```ts
 * const network = routes(
 *   policy(host(), { allow: ["registry.npmjs.org:443"], deny: ["private"] }),
 *   { "deb.debian.org": "https://mirror.example/debian" },
 * );
 * const sandbox = await wasmer.sandboxes.create({ network });
 * ```
 */
export interface Network {
  readonly [networkBrand]: true;
}

/**
 * What a `Network` says: its exit, and the layers around it, innermost first.
 * A layer names a function by its place in `functions`.
 */
interface NetworkDescription {
  readonly exit: "host" | "offline";
  readonly layers: readonly NetworkLayer[];
  readonly functions: readonly NamedFunction[];
}

type NetworkLayer =
  | {
      kind: "policy";
      allow?: readonly string[];
      deny: readonly string[];
      resolve?: number;
      connect?: number;
      timeoutMs?: number;
      sniff?: readonly (readonly [number, "tls" | "http"])[];
    }
  | { kind: "routes"; routes: readonly (readonly [string, string | number])[] };

const networkDescriptions = new WeakMap<Network, NetworkDescription>();

function describedNetwork(description: NetworkDescription): Network {
  const network = Object.freeze({}) as Network;
  networkDescriptions.set(network, description);
  return network;
}

/** The description of the network a layer wraps. `use` shows how the layer is written. */
function wrappedNetwork(layer: string, inner: Network, use: string): NetworkDescription {
  const description = networkDescriptions.get(inner);
  if (!description) {
    throw new WasmerError(
      `\`${layer}\` wraps a network, as in \`${use}\``,
      "INVALID_ARGUMENT",
    );
  }
  return description;
}

/**
 * The host's sockets and resolver: TCP connections through `node:net`, and
 * names through `node:dns`. From the Node.js entry point.
 *
 * What the sandbox's commands listen on stays private to the sandbox.
 */
export function host(): Network {
  return describedNetwork({ exit: "host", layers: [], functions: [] });
}

/** No exit: the sandbox's commands share loopback, and nothing leaves. */
export function offline(): Network {
  return describedNetwork({ exit: "offline", layers: [], functions: [] });
}

/**
 * Lists of patterns that admit or refuse names and addresses, and functions
 * that decide what the lists leave open.
 *
 * A pattern is `[transport "://"] target [":" ports]`. The transport is `tcp`
 * or `udp`, and both when left out. The target is a name, `*.name`, `*`, an IP
 * address, a CIDR block, `[ipv6]`, or one of the sets `private`, `loopback`
 * and `link-local`. The ports are one port or `first-last`, and all when left
 * out.
 */
export interface Policy {
  /** With this list, even an empty one, what it does not match is refused. */
  allow?: readonly string[];
  /** Checked first: an allowed name that resolves to a denied address stays refused. */
  deny?: readonly string[];
  /** Asked about each DNS question the lists did not decide. */
  resolve?: ResolveFunction;
  /** Asked about each TCP connection and UDP flow the lists did not decide. */
  connect?: ConnectFunction;
}

/** How a policy asks its functions. */
export interface PolicyOptions {
  /**
   * The ports whose TCP connections `connect` is asked about with the host
   * name the guest writes first, and what those first bytes are read as:
   * `{ 443: "tls", 80: "http" }` when left out, and `false` for none.
   */
  sniff?: Readonly<Record<number, "tls" | "http">> | false;
  /**
   * How many milliseconds a function may take before what it was asked about
   * is refused: 10 000 when left out.
   */
  timeoutMs?: number;
}

/**
 * Wraps `inner` in lists that decide each DNS question and each outbound
 * connection before `inner` sees it, and in functions that decide what the
 * lists leave open. A function alone is `connect`.
 *
 * A name pattern admits the DNS question for the name and connections to the
 * addresses it was answered with. An address pattern admits connections to
 * those addresses however the guest learned them. Without an `allow` list,
 * what `deny` does not match goes through.
 *
 * ```ts
 * policy(host(), {
 *   allow: ["registry.npmjs.org:443"],
 *   resolve: ({ name }) => name.endsWith(".internal") ? ["10.0.0.5"] : false,
 *   connect: ({ port }) => port === 443,
 * });
 * ```
 *
 * A function decides only what the lists left open: what `deny` matches is
 * refused and what `allow` matches goes through without a call. With a
 * function, what the lists do not match is the function's to decide, also
 * under an `allow` list. Each is called once for a question or a connection,
 * on the thread that created the sandbox, and may return a promise. While it
 * decides, the question waits and the connection is connecting. A function
 * that throws, rejects, returns something else or takes longer than
 * `timeoutMs` refuses, and so does the sandbox closing first. What it threw is
 * logged with `console.error`.
 *
 * `connect` is asked about a TCP connection to port 443 or 80 with the host
 * name the guest writes first (`options.sniff`). Such a connection is open for
 * the guest at once. The name is told only when this policy answered it with
 * `address`, and the connection still goes to `address`, or where `connect`
 * sends it.
 *
 * A pattern that cannot be read fails `wasmer.sandboxes.create`.
 */
export function policy(
  inner: Network,
  rules: Policy | ConnectFunction,
  options: PolicyOptions = {},
): Network {
  const description = wrappedNetwork("policy", inner, "policy(host(), { allow: [...] })");
  if (typeof rules === "function") rules = { connect: rules };
  if (typeof rules !== "object" || rules === null || Array.isArray(rules)) {
    throw new WasmerError(
      "`policy` takes lists and functions, as in `policy(host(), { allow: [...] })`",
      "INVALID_ARGUMENT",
    );
  }
  // A part that is left out of the policy without a word would let through
  // what its writer meant to refuse.
  for (const part of Object.keys(rules)) {
    if (!["allow", "deny", "resolve", "connect"].includes(part)) {
      throw new WasmerError(
        `a policy has \`allow\`, \`deny\`, \`resolve\` and \`connect\`, and no \`${part}\``,
        "INVALID_ARGUMENT",
      );
    }
  }
  const functions = [...description.functions];
  const asked = (part: "resolve" | "connect"): { resolve?: number; connect?: number } => {
    const run = rules[part];
    if (run === undefined) return {};
    if (typeof run !== "function") {
      throw new WasmerError(
        `\`${part}\` is a function, as in \`${part}: (asked) => true\``,
        "INVALID_ARGUMENT",
      );
    }
    functions.push({ run, name: `a policy's \`${part}\` function` });
    return { [part]: functions.length - 1 };
  };
  const layer: NetworkLayer = {
    kind: "policy",
    deny: patternList("deny", rules.deny ?? []),
    ...(rules.allow === undefined ? {} : { allow: patternList("allow", rules.allow) }),
    ...asked("resolve"),
    ...asked("connect"),
    ...policyOptions(options),
  };
  return describedNetwork({ ...description, layers: [...description.layers, layer], functions });
}

function patternList(name: string, patterns: readonly string[]): readonly string[] {
  if (!Array.isArray(patterns) || !patterns.every((pattern) => typeof pattern === "string")) {
    throw new WasmerError(
      `\`${name}\` is a list of patterns, as in \`${name}: ["example.com:443"]\``,
      "INVALID_ARGUMENT",
    );
  }
  return [...patterns];
}

function policyOptions(options: PolicyOptions): {
  timeoutMs?: number;
  sniff?: readonly (readonly [number, "tls" | "http"])[];
} {
  const invalid = (message: string) => new WasmerError(message, "INVALID_ARGUMENT");
  if (typeof options !== "object" || options === null || Array.isArray(options)) {
    throw invalid("a policy's options are an object, as in `{ timeoutMs: 2000 }`");
  }
  for (const option of Object.keys(options)) {
    if (option !== "sniff" && option !== "timeoutMs") {
      throw invalid(`a policy's options are \`sniff\` and \`timeoutMs\`, and no \`${option}\``);
    }
  }
  const { sniff, timeoutMs } = options;
  if (timeoutMs !== undefined &&
      (typeof timeoutMs !== "number" || !Number.isFinite(timeoutMs) || timeoutMs <= 0)) {
    throw invalid("`timeoutMs` is a number of milliseconds above zero");
  }
  const how = '`sniff` maps ports to "tls" or "http", as in `sniff: { 8443: "tls" }`, or is false';
  if (sniff !== undefined && sniff !== false &&
      (typeof sniff !== "object" || sniff === null || Array.isArray(sniff))) {
    throw invalid(how);
  }
  const sniffed = Object.entries(sniff || {}).map(([key, protocol]) => {
    const port = Number(key);
    if (!Number.isInteger(port) || port < 1 || port > 65535) {
      throw invalid(`\`sniff\` names a port between 1 and 65535, not ${key}`);
    }
    if (protocol !== "tls" && protocol !== "http") throw invalid(how);
    return [port, protocol] as const;
  });
  return {
    ...(timeoutMs === undefined ? {} : { timeoutMs }),
    ...(sniff === undefined ? {} : { sniff: sniffed }),
  };
}

/**
 * What answers a routed name: a URL its requests are sent on to, or a function
 * that is given each request and returns its response.
 */
export type FetchRoute = string | URL | RouteFunction;

/**
 * Wraps `inner` in names whose HTTP requests are answered from the host.
 *
 * A key is a host name, or `*.name` for the names under it, with `:port` when
 * the route is not for port 80. The route that spells out most of a name
 * answers it. Routes right around routes join them into one map.
 *
 * ```ts
 * routes(host(), {
 *   "deb.debian.org": "https://mirror.example/debian",
 *   "api.local": (request) => Response.json({ path: new URL(request.url).pathname }),
 * });
 * ```
 *
 * **A URL** is where the request is sent on to: `http://HOST/path?q` becomes
 * `URL/path?q`, with the request's method, headers and body. The SDK sends it
 * from the host with `fetch`, and not through `inner`, so no policy sees where
 * it goes, and it reads each body whole. A request whose path would leave
 * the URL's (`/../x`) is answered `400` and not sent.
 *
 * **A function** is given the guest's request and returns the response, or a
 * promise of it. It is called once for a request, on the thread that created
 * the sandbox, and what it fetches leaves from the host: it is your code.
 *
 * - The request's body is read whole before the call: at most 64 MiB, and a
 *   request with more is answered `413`. The requests of one sandbox that
 *   wait for their functions hold 256 MiB together, and one past that is
 *   answered `503`. The request's headers are the guest's without the ones
 *   about the guest's connection (`Connection`, `Transfer-Encoding` and the
 *   like).
 * - The response's body goes to the guest as the function's stream gives it.
 * - `request.signal` aborts when the guest closes its connection or the
 *   sandbox closes, as long as the function runs or its response's body is
 *   being read.
 * - A function that throws, rejects or returns what is no `Response` answers
 *   the guest with `500`, and what it threw is logged with `console.error`.
 * - A response that comes straight from `fetch` had its body decoded, so its
 *   `Content-Encoding` and `Content-Length` are left out.
 *
 * A routed name resolves, for the guest, to an address only its sandbox sees.
 * A connection to it on a port without a route goes on to `inner` under the
 * real name. A policy around `routes` must admit the routed name for the
 * guest to reach it.
 *
 * A key or a URL that cannot be read fails `wasmer.sandboxes.create`.
 */
export function routes(inner: Network, map: Readonly<Record<string, FetchRoute>>): Network {
  const description = wrappedNetwork("routes", inner, 'routes(host(), { "api.local": url })');
  if (typeof map !== "object" || map === null || Array.isArray(map)) {
    throw new WasmerError(
      '`routes` takes a map of hosts, as in `routes(host(), { "api.local": url })`',
      "INVALID_ARGUMENT",
    );
  }
  const functions = [...description.functions];
  const entries = Object.entries(map).map(([key, target]): [string, string | number] => {
    if (typeof target === "function") {
      functions.push({ run: target, name: `the route for \`${key}\`` });
      return [key, functions.length - 1];
    }
    if (target instanceof URL) return [key, target.href];
    if (typeof target !== "string") {
      throw new WasmerError(
        `the route for \`${key}\` is a URL or a function`,
        "INVALID_ARGUMENT",
      );
    }
    return [key, target];
  });
  const layer: NetworkLayer = { kind: "routes", routes: entries };
  return describedNetwork({ ...description, layers: [...description.layers, layer], functions });
}

/**
 * A network as a `mode`.
 *
 * @deprecated Use the functions that describe a network: `host()` for
 * `{ mode: "host" }`, whose listeners are now private to the sandbox, and no
 * `network` for `{ mode: "disabled" }`.
 */
export type NetworkPolicy =
  | { mode: "disabled" }
  | { mode: "host" }
  /** Browser virtual TCP and HTTP ingress, with no external egress. */
  | {
      mode: "http";
      /** Omit to share localhost with this client; [] isolates, [sandbox] links explicitly. */
      peers?: readonly Sandbox[];
    }
  /** Browser TCP egress over WISP and DNS over HTTPS. */
  | {
      mode: "wisp";
      /** Route loopback to the WISP host. By default it stays inside this sandbox. */
      loopback?: "egress";
      /** Cross-sandbox peers are unavailable in this release. */
      peers?: readonly Sandbox[];
      /** Initial endpoint. The connection is opened lazily on first network egress. */
      url?: string;
      dnsUrl?: string;
      /** Supplies an endpoint when one is missing or the current endpoint fails. */
      requestUrl?: WispUrlProvider;
    };

export type PackageLoadPhase = "resolving" | "downloading" | "loading" | "ready";

/** Decoded package bytes; cache hits and local sources add zero download bytes. */
export interface DownloadProgress {
  readonly downloadedBytes: number;
  readonly totalBytes: number | null;
  /** Download completion from 0–100, or null while indeterminate. */
  readonly percent: number | null;
}

export interface PackageProgress {
  readonly id: string;
  readonly phase: PackageLoadPhase;
  readonly cached: boolean;
  readonly download: DownloadProgress;
}

/** A snapshot, not a delta. Download completion does not imply load readiness. */
export interface PackageLoadProgress {
  readonly phase: PackageLoadPhase;
  readonly download: DownloadProgress;
  readonly packages: readonly PackageProgress[];
}

export interface PackageLoadOptions {
  /** Short synchronous observer. Exceptions detach it without failing the load. */
  onProgress?: (progress: PackageLoadProgress) => void;
  signal?: AbortSignal;
}

export interface SandboxOptions {
  /** Package acquisition only, before the remaining sandbox setup. */
  onPackageProgress?: (progress: PackageLoadProgress) => void;
  signal?: AbortSignal;
  packages?: readonly PackageSource[];
  files?: Readonly<Record<string, FileContents>>;
  env?: Readonly<Record<string, string>>;
  /**
   * What the sandbox's commands reach, as `host()`, `offline()`, `policy()`
   * and `routes()` describe it. Without one, the sandbox has no network.
   */
  network?: Network | NetworkPolicy;
  /**
   * Host addresses whose connections go to guest ports, as in
   * `{ "127.0.0.1:8080": 80 }`. A key is a host address, or a port of the
   * host's loopback. A value is a guest port, TCP unless it says otherwise:
   * `"53/udp"`.
   *
   * Each address is bound when the sandbox is created and let go of when it
   * closes, so one that is taken fails `create`. A connection that arrives
   * while no command listens on the guest port is reset. Needs `host()` as
   * the network's exit, in Node.js.
   */
  publish?: Readonly<Record<string | number, number | string>>;
  /**
   * Shows the ports the guest listens on at the same ports of the host:
   * `"loopback"` on the host's loopback, `"same"` where the guest bound them
   * (its loopback on the host's, anything else on every address of the
   * host), `"off"` by default. A program that chose a port the host has
   * taken fails to listen, as it would on the host. Needs `host()` as the
   * network's exit, in Node.js.
   */
  autoPublish?: "off" | "loopback" | "same";
  /** The command used by `sandbox.shell()` and `sandbox.sh`. */
  shell?: CommandSelector;
  /**
   * Grant commands the GPU through WebGPU: programs built against `webgpu.h`
   * with Wasmer's `libwebgpu.a` then run on the browser's `navigator.gpu`.
   * Off by default, in which case such a program fails to start.
   */
  webgpu?: boolean | WebGpuOptions;
  /**
   * Grant commands windows and input: programs built against
   * `<wasmer/gui.h>` then get canvases of the page as their windows, with
   * the keyboard, pointers, text entry and the clipboard. With `webgpu`
   * they draw on the same canvases. Off by default, in which case such a
   * program fails to start. Needs a page: it is not available in Node or in
   * a worker.
   */
  gui?: boolean | GuiOptions;
  /**
   * Grant commands N-API: programs that import `napi` call into the
   * JavaScript engine of the worker they run in. Off by default.
   */
  napi?: boolean;
  /** Grant the page's media host or explicitly report media as unavailable. */
  media?: "unsupported" | "browser";
}

/** Ceilings on what one guest process may hold. Unset means unlimited. */
export interface WebGpuLimits {
  /** Devices alive at once. */
  maxDevices?: number;
  /** Live objects (buffers, textures, pipelines, ...). */
  maxObjects?: number;
  /** Bytes of buffer and texture storage. */
  maxGpuMemoryBytes?: number;
}

export interface WebGpuOptions {
  /**
   * The canvas a guest presents to when it creates a surface for a selector
   * that `canvases` does not list.
   *
   * An `HTMLCanvasElement` stays with the page: the guest renders in its
   * worker and each presented frame is shown in the element, so every
   * command of the sandbox can draw to it. An `OffscreenCanvas` (from
   * `canvas.transferControlToOffscreen()`) moves to the first guest that asks
   * for it, which then presents without involving this thread.
   *
   * A function is called with the selector whenever a guest creates such a
   * surface and returns the canvas for it, or nothing to refuse. That is the
   * moment to create or reveal the canvas.
   */
  canvas?: WebGpuCanvas | WebGpuCanvasProvider;
  /** Canvases by the selector the guest names (`WGPUWasixSurfaceSourceCanvas`). */
  canvases?: Readonly<Record<string, WebGpuCanvas>>;
  /** Only ever hand guests a software adapter. */
  forceFallbackAdapter?: boolean;
  limits?: WebGpuLimits;
}

/** The canvases of a sandbox that was granted WebGPU. */
export interface SandboxWebGpu {
  /** Whether the sandbox was created with `webgpu`. */
  readonly enabled: boolean;
  /**
   * Add, replace or (with `undefined`) remove a canvas. Without a selector it
   * is the default canvas. Surfaces a guest already created keep theirs.
   */
  setCanvas(canvas: WebGpuCanvas | undefined, selector?: string): void;
}

export interface Packages {
  /** Create an in-memory package. Module and file bytes are copied. */
  create(definition: PackageDefinition): Promise<Package>;
  /**
   * Resolve a registry package, WEBC bytes, or raw WASI/WASIX bytes.
   * Raw modules must export `_start`; their command and entrypoint are `main`.
   */
  load(source: PackageSource, options?: PackageLoadOptions): Promise<Package>;
  /** Load concurrently, sharing downloads and preserving input order. */
  loadMany(sources: readonly PackageSource[], options?: PackageLoadOptions): Promise<Package[]>;
}

export interface Sandboxes {
  create(options?: SandboxOptions): Promise<Sandbox>;
}

export interface InstallPackageOptions extends PackageLoadOptions {
  /** Select one command exported by this package as the sandbox's shell. */
  asShell?: string;
}

export interface CommandOptions {
  cwd?: string;
  env?: Readonly<Record<string, string>>;
}

export interface RunOptions {
  stdin?: string | Uint8Array;
  timeoutMs?: number;
  outputBytes?: number;
  /** Throw a ProcessExitError when the process is unsuccessful. Defaults to true. */
  check?: boolean;
}

export type OutputMode = "pipe" | "capture" | "discard";

export interface SpawnOptions {
  timeoutMs?: number;
  outputBytes?: number;
  stdin?: "pipe" | "closed";
  stdout?: OutputMode;
  stderr?: OutputMode;
  /** Attach a process-tree terminal. This implies piped stdin/stdout/stderr. */
  terminal?: boolean | TerminalOptions;
}

export interface TerminalOptions {
  columns?: number;
  rows?: number;
}

export type ExitReason = "exited" | "terminated" | "timeout";

export interface FileStat {
  kind: "file" | "directory";
  size: number;
}

export interface DirectoryEntry extends FileStat {
  name: string;
}

/** Managed HTTP host used by browser port exposure when no origin is supplied. */
export const DEFAULT_SERVICE_WORKER_ORIGIN =
  "https://default.local.wasmer.site/";

export interface ExposePortOptions {
  /**
   * The origin of a standalone Wasmer HTTP host. Defaults to
   * {@link DEFAULT_SERVICE_WORKER_ORIGIN}.
   */
  serviceWorker?: string | URL;
  /** Time allowed for the guest to begin listening. Defaults to 30 seconds. */
  timeoutMs?: number;
}

export interface PortListenerOptions {
  /** Listener discovery interval. Defaults to 50 milliseconds. */
  intervalMs?: number;
  /** Called when a previously observed listener closes. */
  onClose?: (port: number) => void;
}

export interface BrowserIframeOptions {
  title?: string;
  className?: string;
  /**
   * Sandbox capabilities granted to guest content. Browser service workers
   * require `allow-same-origin`; use a dedicated preview origin when running
   * untrusted HTML with scripts.
   */
  sandbox?: readonly string[] | false;
}

export type WasmerErrorCode =
  | "CLIENT_CLOSED"
  | "SANDBOX_CLOSED"
  | "INVALID_ARGUMENT"
  | "INVALID_PACKAGE_SOURCE"
  | "PACKAGE_NOT_FOUND"
  | "PACKAGE_LOAD_FAILED"
  | "PACKAGE_NOT_INSTALLED"
  | "PACKAGE_HAS_NO_ENTRYPOINT"
  | "COMMAND_NOT_FOUND"
  | "COMMAND_AMBIGUOUS"
  | "SHELL_NOT_CONFIGURED"
  | "CAPABILITY_UNAVAILABLE"
  | "INVALID_PATH"
  | "FILESYSTEM_ERROR"
  | "TIMEOUT"
  | "CONNECTION_REFUSED"
  | "FETCH_FAILED"
  | "PROCESS_EXITED"
  | "PROCESS_TERMINATED"
  | "INVALID_UTF8"
  | "EXECUTION_ERROR"
  | "TASK_ERROR"
  | "INTERNAL_ERROR"
  | "IO_ERROR"
  | "INITIALIZATION_ERROR"
  | "TARGET_ERROR";

/** An SDK failure with a machine-readable, currently provisional `code`. */
export class WasmerError extends Error {
  constructor(
    message: string,
    readonly code: WasmerErrorCode,
    options?: { cause?: unknown },
  ) {
    super(message, options);
    this.name = "WasmerError";
  }

  static is(error: unknown, code?: WasmerErrorCode): error is WasmerError {
    return (
      error instanceof WasmerError && (code === undefined || error.code === code)
    );
  }
}

/** A checked command completed unsuccessfully; `output` holds the details. */
export class ProcessExitError extends Error {
  constructor(readonly output: Output) {
    super(describeExit(output));
    this.name = "ProcessExitError";
  }

  get code(): "PROCESS_EXITED" | "PROCESS_TERMINATED" | "TIMEOUT" {
    switch (this.output.reason) {
      case "terminated":
        return "PROCESS_TERMINATED";
      case "timeout":
        return "TIMEOUT";
      default:
        return "PROCESS_EXITED";
    }
  }
}

const STDERR_EXCERPT_BYTES = 512;

function describeExit(output: Output): string {
  let base: string;
  switch (output.reason) {
    case "terminated":
      base = "process was terminated before completing";
      break;
    case "timeout":
      base = "process timed out";
      break;
    default:
      base = `process exited unsuccessfully with status ${output.exitCode}`;
  }
  const stderr = output.stderr.bytes;
  const start = Math.max(0, stderr.length - STDERR_EXCERPT_BYTES);
  const excerpt = new TextDecoder().decode(stderr.subarray(start)).trim();
  if (!excerpt) return base;
  return `${base}\nstderr: ${start > 0 ? "…" : ""}${excerpt}`;
}

/** Rewrap errors thrown by the wasm core into `WasmerError`. */
async function rethrow<T>(work: Promise<T> | T): Promise<T> {
  try {
    return await work;
  } catch (error) {
    throw toWasmerError(error);
  }
}

function rethrowSync<T>(work: () => T): T {
  try {
    return work();
  } catch (error) {
    throw toWasmerError(error);
  }
}

function toWasmerError(error: unknown): unknown {
  if (
    error instanceof Error &&
    !(error instanceof WasmerError) &&
    error.name === "WasmerError"
  ) {
    const code = (error as Error & { code?: unknown }).code;
    if (typeof code === "string") {
      return new WasmerError(error.message, code as WasmerErrorCode, {
        cause: error,
      });
    }
  }
  return error;
}

const packageCores = new WeakMap<Package, PackageCore>();
const sandboxCores = new WeakMap<Sandbox, SandboxCore>();

let browserInitialization: Promise<void> | undefined;
// Scope IDs distinguish sandboxes on the same media worker.
let mediaScopes = 0;
const MAX_WASM32_SIZE = 0xffff_ffff;

export class Wasmer {
  /** Package acquisition operations for this client. */
  readonly packages: Packages;
  /** Sandbox creation operations for this client. */
  readonly sandboxes: Sandboxes;
  readonly #options: WasmerOptions;
  #core: Promise<WasmerCore> | undefined;
  // Client shutdown also closes sandboxes whose handles the caller dropped.
  readonly #viewClosers = new Set<() => void>();

  constructor(options: WasmerOptions = {}) {
    this.#options = {
      ...options,
      outputBytes:
        options.outputBytes === undefined
          ? undefined
          : validateOutputBytes(options.outputBytes),
      parallelism:
        options.parallelism === undefined
          ? undefined
          : validateParallelism(options.parallelism),
      guestMemoryGcBudget:
        options.guestMemoryGcBudget === undefined
          ? undefined
          : validateInteger(
              "guestMemoryGcBudget",
              options.guestMemoryGcBudget,
              0,
              MAX_WASM32_SIZE,
            ),
    };
    this.packages = new PackagesService(
      (sources, options) => this.#loadPackages(sources, options),
      (definition) => this.#createPackage(definition),
    );
    this.sandboxes = new SandboxesService((options) =>
      this.#createSandbox(options),
    );
  }

  /**
   * Compatibility factory for callers that want initialization errors before
   * receiving the client. New code should prefer `new Wasmer(options)`.
   */
  static async create<T extends Wasmer>(
    this: new (options?: WasmerOptions) => T,
    options: WasmerOptions = {},
  ): Promise<T> {
    const wasmer = new this(options);
    await wasmer.ready();
    return wasmer;
  }

  /** Target-specific initialization; the Node entrypoint overrides this. */
  protected static async initializeCore(
    options: WasmerOptions,
  ): Promise<WasmerCore> {
    browserInitialization ??= init(
      options.wasm === undefined
        ? undefined
        : { module_or_path: options.wasm as never },
    )
      .then((exports) => {
        startMemoryCopies(exports.memory, () => {
          const worker = new Worker(
            new URL("./memory/copy-worker.js", import.meta.url).href,
            { type: "module", name: "wasmer-memory-copies" },
          );
          worker.onerror = (event) => {
            console.error("Wasmer SDK memory-copy worker failed:", event.message);
          };
          return worker;
        });
      })
      .catch((error: unknown) => {
        browserInitialization = undefined;
        throw error;
      });
    await browserInitialization;
    setSDKUrl(new URL("../pkg/wasmer_sdk_js.js", import.meta.url).href);
    setWorkerUrl(new URL("./browser-worker.js", import.meta.url).href);
    return WasmerCore.create({
      outputBytes: options.outputBytes,
      parallelism: options.parallelism ?? 2,
      workerPerThread: options.workerPerThread,
      guestMemoryGcBudget: options.guestMemoryGcBudget,
      cache: browserCacheOptions(options.cache),
    });
  }

  /** Wait for the target runtime to finish initializing. */
  async ready(): Promise<this> {
    await this.getCore();
    return this;
  }

  /**
   * Resolve a registry package, WEBC bytes, or raw WASI/WASIX bytes.
   * Raw modules must export `_start`; their command and entrypoint are `main`.
   * @deprecated Use `wasmer.packages.load(source)`.
   */
  async loadPackage(source: string | Uint8Array): Promise<Package> {
    return this.packages.load(source);
  }

  /** @deprecated Use `wasmer.sandboxes.create(options)`. */
  async createSandbox(options: SandboxOptions = {}): Promise<Sandbox> {
    return this.sandboxes.create(options);
  }

  async #createPackage(definition: PackageDefinition): Promise<Package> {
    // Snapshot before runtime initialization can yield. In particular Buffer.slice()
    // would retain caller-owned storage, so construct fresh Uint8Arrays instead.
    let snapshot;
    try {
      const copy = (bytes: Uint8Array): Uint8Array => {
        if (!(bytes instanceof Uint8Array)) {
          throw new TypeError(
            "module and binary file contents must be Uint8Array values",
          );
        }
        return new Uint8Array(bytes);
      };
      snapshot = {
        ...definition,
        modules: Object.fromEntries(
          Object.entries(definition.modules).map(([name, bytes]) => [name, copy(bytes)]),
        ),
        commands: Object.fromEntries(
          Object.entries(definition.commands).map(([name, command]) => [name, { ...command }]),
        ),
        files: Object.fromEntries(
          Object.entries(definition.files ?? {}).map(([path, contents]) => [
            path,
            typeof contents === "string" ? encode(contents) : copy(contents),
          ]),
        ),
      };
    } catch (cause) {
      throw new WasmerError(
        `invalid package definition: ${String(cause)}`,
        "INVALID_ARGUMENT",
        { cause },
      );
    }
    const client = await this.getCore();
    return new Package(await rethrow(client.createPackage(snapshot)));
  }

  async #loadPackages(sources: readonly PackageSource[], options: PackageLoadOptions): Promise<Package[]> {
    options.signal?.throwIfAborted();
    // Snapshot caller-owned bytes before initialization yields.
    const reused = sources.filter((source): source is Package => source instanceof Package);
    const snapshots = sources.filter((source): source is string | Uint8Array => !(source instanceof Package))
      .map(source => typeof source === "string" ? source : new Uint8Array(source));
    const client = await this.getCore();
    options.signal?.throwIfAborted();
    const cancellation = new CorePackageLoadCancellation();
    const cancel = () => cancellation.cancel();
    options.signal?.addEventListener("abort", cancel, { once: true });
    let observer = options.onProgress;
    const onProgress = observer ? (progress: PackageLoadProgress) => {
      if (!observer || options.signal?.aborted) return;
      try {
        const entries = new Map(progress.packages.map(entry => [entry.id, entry]));
        for (const pkg of reused) {
          if (!entries.has(pkg.id)) entries.set(pkg.id, {
            id: pkg.id, phase: "ready", cached: true,
            download: { downloadedBytes: 0, totalBytes: 0, percent: 100 },
          });
        }
        observer({ ...progress, packages: [...entries.values()] });
      }
      catch (error) { observer = undefined; console.error("Package progress observer failed", error); }
    } : undefined;
    try {
      const packages = await rethrow(client.loadPackages(snapshots, onProgress, cancellation));
      options.signal?.throwIfAborted();
      let next = 0;
      return sources.map(source => source instanceof Package ? source : new Package(packages[next++]!));
    } catch (error) {
      options.signal?.throwIfAborted();
      throw error;
    } finally {
      observer = undefined;
      options.signal?.removeEventListener("abort", cancel);
      cancellation.free();
    }
  }

  async #createSandbox(options: SandboxOptions): Promise<Sandbox> {
    const described =
      options.network === undefined ? undefined : networkDescriptions.get(options.network as Network);
    // A network as a `mode`, which is what there was before the functions.
    const network: NetworkPolicy = described
      ? { mode: "disabled" }
      : ((options.network as NetworkPolicy | undefined) ?? { mode: "disabled" });
    if (typeof network !== "object" || network === null || typeof network.mode !== "string") {
      throw new WasmerError(
        "`network` describes a network, as in `network: host()`",
        "INVALID_ARGUMENT",
      );
    }
    if ("loopback" in network && network.loopback !== undefined &&
        (network.mode !== "wisp" || network.loopback !== "egress")) {
      throw new WasmerError("network.loopback must be 'egress' with WISP networking", "INVALID_ARGUMENT");
    }
    const published = publishedPorts(options.publish);
    const autoPublish = options.autoPublish ?? "off";
    if (!["off", "loopback", "same"].includes(autoPublish)) {
      throw new WasmerError(
        "`autoPublish` must be 'off', 'same' or 'loopback'",
        "INVALID_ARGUMENT",
      );
    }
    // What reaches into the guest from the host needs the host as the exit.
    const exitsAtHost = described ? described.exit === "host" : network.mode === "host";
    if (published.length > 0 && !exitsAtHost) {
      throw new WasmerError(
        "published ports need `host()` as the network's exit",
        "INVALID_ARGUMENT",
      );
    }
    if (autoPublish !== "off" && !exitsAtHost) {
      throw new WasmerError(
        "auto-publishing needs `host()` as the network's exit",
        "INVALID_ARGUMENT",
      );
    }
    const client = await this.getCore();
    const sources = options.packages ?? [];
    const loaded = await this.packages.loadMany(
      sources,
      { onProgress: options.onPackageProgress, signal: options.signal },
    );
    const packages = loaded;
    options.signal?.throwIfAborted();
    const builder = client.sandbox();
    for (const pkg of packages) {
      builder.package(packageCores.get(pkg)!);
    }
    for (const [path, contents] of Object.entries(options.files ?? {})) {
      builder.file(path, encode(contents));
    }
    for (const [key, value] of Object.entries(options.env ?? {})) {
      builder.env(key, value);
    }
    let networkBridge: { close(): void } | undefined;
    if (network.mode === "wisp") {
      if (typeof window === "undefined") {
        throw new WasmerError(
          "WISP networking is only available from the browser entrypoint",
          "CAPABILITY_UNAVAILABLE",
        );
      }
      const wisp = await import("./wisp-network.js");
      wisp.installWispNetworkGlobals();
      const bridge = new wisp.WispNetworkBridge(
        network.url,
        network.dnsUrl,
        network.requestUrl,
      );
      networkBridge = bridge;
      builder.networkWisp(bridge);
      if (network.loopback === "egress") builder.allowLoopbackEgress();
    } else if (described) {
      const { functions, ...layers } = described;
      // The sandbox's own object for the functions its network names, which
      // the core calls on this thread.
      const called = functions.length > 0 ? new NetworkFunctions(functions) : undefined;
      networkBridge = called;
      rethrowSync(() => builder.network(layers, called));
    } else if (network.mode === "host") {
      rethrowSync(() => builder.network({ exit: "host", layers: [] }));
    } else if (network.mode !== "disabled") {
      throw new WasmerError(
        `unsupported network mode \`${network.mode}\``,
        "CAPABILITY_UNAVAILABLE",
      );
    }
    let canvases: WebGpuCanvases | undefined;
    let windows: GuiWindows | undefined;
    const releaseViews = () => {
      this.#viewClosers.delete(releaseViews);
      windows?.close();
      canvases?.close();
    };
    try {
      for (const { host, guestPort, udp } of published) {
        rethrowSync(() => builder.publish(host, guestPort, udp));
      }
      if (autoPublish !== "off") rethrowSync(() => builder.autoPublish(autoPublish));
      for (const key of ["webgpu", "gui", "napi"] as const) {
        const value = options[key];
        if (value === undefined || typeof value === "boolean") continue;
        if (key === "napi" || !value || typeof value !== "object" || Array.isArray(value)) {
          throw new WasmerError(`invalid ${key} grant`, "INVALID_ARGUMENT");
        }
      }
      if (options.webgpu) {
        canvases = grantWebGpu(builder, options.webgpu === true ? {} : options.webgpu);
      }
      if (options.gui) {
        windows = grantGui(builder, options.gui === true ? {} : options.gui, canvases);
      }
      if (options.napi) rethrowSync(() => builder.napi());
      if (options.media !== undefined) {
        if (options.media !== "unsupported" && options.media !== "browser") {
          throw new WasmerError("media must be 'unsupported' or 'browser'", "INVALID_ARGUMENT");
        }
        rethrowSync(() => builder.media(options.media === "browser" ? ++mediaScopes : undefined));
      }
      if ((network.mode === "http" || network.mode === "wisp") && network.peers !== undefined) {
        builder.restrictNetworkPeers();
        for (const peer of new Set(network.peers)) {
          if (peer.wasmer !== this) {
            throw new WasmerError("network peers must belong to the same Wasmer client", "INVALID_ARGUMENT");
          }
          rethrowSync(() => builder.addNetworkPeer(sandboxCores.get(peer)!));
        }
      }
      const dispose = windows || canvases ? releaseViews : undefined;
      if (dispose) this.#viewClosers.add(dispose);
      const core = await rethrow(builder.start());
      return new Sandbox(this, core, options.shell, networkBridge, canvases, windows, dispose);
    } catch (error) {
      releaseViews();
      networkBridge?.close();
      throw error;
    }
  }

  /** Close the client and release its workers and runtime resources. */
  async close(): Promise<void> {
    if (!this.#core) return;
    const client = await this.#core;
    try {
      await this.closeCore(client);
    } finally {
      for (const close of this.#viewClosers) close();
    }
  }

  /** @deprecated Use {@link Wasmer.close}. */
  async shutdown(): Promise<void> {
    await this.close();
  }

  async [Symbol.asyncDispose](): Promise<void> {
    await this.close();
  }

  protected async closeCore(client: WasmerCore): Promise<void> {
    await rethrow(client.shutdown());
  }

  private getCore(): Promise<WasmerCore> {
    const implementation = this.constructor as typeof Wasmer;
    return rethrow((this.#core ??= implementation.initializeCore(this.#options)));
  }
}

function browserCacheOptions(
  cache: WasmerOptions["cache"],
): { mode: string; namespace?: string; readOnly?: boolean } {
  if (cache === false) return { mode: "disabled" };
  if (cache === "memory") return { mode: "memory" };
  if (cache?.directory !== undefined) {
    throw new WasmerError(
      "`cache.directory` is only available from the Node entrypoint",
      "INVALID_ARGUMENT",
    );
  }
  return {
    mode: "browser",
    namespace: cache?.namespace,
    readOnly: cache?.readOnly,
  };
}

class PackagesService implements Packages {
  constructor(
    private readonly loadPackages: (sources: readonly PackageSource[], options: PackageLoadOptions) => Promise<Package[]>,
    private readonly createPackage: (definition: PackageDefinition) => Promise<Package>,
  ) {}

  create(definition: PackageDefinition): Promise<Package> {
    return this.createPackage(definition);
  }

  async load(source: PackageSource, options: PackageLoadOptions = {}): Promise<Package> {
    return (await this.loadMany([source], options))[0]!;
  }

  loadMany(sources: readonly PackageSource[], options: PackageLoadOptions = {}): Promise<Package[]> {
    return this.loadPackages(sources, options);
  }
}

class SandboxesService implements Sandboxes {
  readonly #create: (options: SandboxOptions) => Promise<Sandbox>;

  constructor(create: (options: SandboxOptions) => Promise<Sandbox>) {
    this.#create = create;
  }

  create(options: SandboxOptions = {}): Promise<Sandbox> {
    return this.#create(options);
  }
}

export class Package {
  constructor(core: PackageCore) {
    packageCores.set(this, core);
  }

  get id(): string {
    return packageCores.get(this)!.id;
  }

  get commands(): readonly string[] {
    return packageCores.get(this)!.commands;
  }

  /** The command run when this package is used directly as a selector. */
  get entrypoint(): string | undefined {
    return packageCores.get(this)!.entrypoint ?? undefined;
  }

  /**
   * Select a named command from this package, resolving name collisions
   * between installed packages.
   */
  command(name: string): CommandRef {
    if (!packageCores.get(this)!.hasCommand(name)) {
      throw new WasmerError(
        `package \`${this.id}\` does not export the command \`${name}\``,
        "COMMAND_NOT_FOUND",
      );
    }
    return new CommandRef(this, name);
  }
}

/** A command explicitly qualified by its package. */
export class CommandRef {
  constructor(
    readonly pkg: Package,
    readonly name: string,
  ) {}
}

export type ShellValue =
  | string
  | number
  | URL
  | readonly (string | number | URL)[];

export class Sandbox {
  readonly fs: SandboxFileSystem;
  readonly ports: Ports;
  readonly network: SandboxNetwork;
  /** The canvases guests present to, when the sandbox was granted `webgpu`. */
  readonly webgpu: SandboxWebGpu;
  /** The canvases guests' windows are, when the sandbox was granted `gui`. */
  readonly gui: SandboxGui;
  readonly #core: SandboxCore;
  readonly #networkBridge: NetworkBridge | undefined;
  readonly #releaseViews?: () => void;
  #shell: CommandSelector | undefined;

  constructor(
    readonly wasmer: Wasmer,
    core: SandboxCore,
    shell?: CommandSelector,
    networkBridge?: NetworkBridge,
    canvases?: WebGpuCanvases,
    windows?: GuiWindows,
    releaseViews?: () => void,
  ) {
    this.#core = core;
    sandboxCores.set(this, core);
    this.fs = new SandboxFileSystem(core);
    this.ports = new Ports(core);
    this.network = new SandboxNetworkService(networkBridge);
    this.webgpu = new SandboxWebGpuService(canvases);
    this.gui = new SandboxGuiService(windows);
    this.#shell = shell;
    this.#networkBridge = networkBridge;
    this.#releaseViews = releaseViews;
  }

  command(
    selector: CommandSelector,
    args: readonly string[] | CommandOptions = [],
    options: CommandOptions = {},
  ): Command {
    if (!Array.isArray(args)) {
      options = args as CommandOptions;
      args = [];
    }
    const argv = [...(args as readonly string[])];
    const settings = { ...options };
    const core = this.#core;
    return new Command(() => {
      let command: CommandCore;
      if (selector instanceof CommandRef) {
        command = core.commandRef(packageCores.get(selector.pkg)!, selector.name);
      } else if (selector instanceof Package) {
        command = core.commandPackage(packageCores.get(selector)!);
      } else {
        command = core.command(selector);
      }
      command.args(argv);
      if (settings.cwd) command.currentDir(settings.cwd);
      for (const [key, value] of Object.entries(settings.env ?? {})) {
        command.env(key, value);
      }
      return command;
    });
  }

  /**
   * Build a command that runs `script` through the sandbox's configured
   * shell. Configure one with `SandboxOptions.shell` or
   * `installPackage(source, { asShell })`.
   */
  shell(script: string, options: CommandOptions = {}): Command {
    return this.command(this.#requireShell(), ["-c", script], options);
  }

  /**
   * Tagged-template shell: interpolated values are escaped as argument data,
   * and an interpolated array expands to individually escaped arguments.
   */
  sh(strings: TemplateStringsArray, ...values: readonly ShellValue[]): Command {
    let script = strings[0] ?? "";
    for (let index = 0; index < values.length; index += 1) {
      script += escapeShellValue(values[index]!) + (strings[index + 1] ?? "");
    }
    return this.shell(script);
  }

  async installPackage(
    source: PackageSource,
    options: InstallPackageOptions = {},
  ): Promise<Package> {
    options.signal?.throwIfAborted();
    const loaded = await this.wasmer.packages.load(source, options);
    options.signal?.throwIfAborted();
    const core = await rethrow(this.#core.installPackageRef(packageCores.get(loaded)!));
    const pkg = new Package(core);
    if (options.asShell !== undefined) {
      this.#shell = pkg.command(options.asShell);
    }
    return pkg;
  }

  /**
   * Connect to the TCP server a program of the sandbox listens with on `port`.
   *
   * The server is handed the connection inside the sandbox's network, and no
   * host port is used. So this works with every network, `offline()` included,
   * and for a listener that is not published. The server may listen on its
   * loopback or on every address, and is given the connection as a published
   * port gives one that the host's own loopback made.
   *
   * It does not wait for a server to start, which `ports.wait(port)` does. It
   * fails with `CONNECTION_REFUSED` when no program listens on the port, and
   * with `CAPABILITY_UNAVAILABLE` when the sandbox has no network of its own.
   */
  async connect(port: number): Promise<GuestStream> {
    const validPort = validateInteger("port", port, 1, 65_535);
    return new GuestStream(await rethrow(this.#core.connect(validPort)));
  }

  /**
   * Send one HTTP request to a server a program of the sandbox listens with,
   * over a connection made as `connect` makes one. It takes what the global
   * `fetch` takes and resolves with a `Response` whose body is read off the
   * connection as you read it.
   *
   * The URL is `http://HOST[:PORT]/path`. Its port picks the guest port, 80
   * when it names none, and its host only goes into the `Host` header:
   * `sandbox.fetch("http://localhost:3000/")`.
   *
   * Each request has a connection of its own. A redirect is returned as it
   * is, and cookies, caches and `mode` mean nothing here. Nothing times the
   * request: give it a `signal`. A request's body is read whole before it is
   * sent.
   *
   * It fails as `connect` does, and with `FETCH_FAILED` when the server does
   * not answer with a response that can be read.
   */
  async fetch(input: string | URL | Request, init?: RequestInit): Promise<Response> {
    let request: Request;
    try {
      request = new Request(input, init);
    } catch (error) {
      throw new WasmerError(
        `\`fetch\`: ${error instanceof Error ? error.message : String(error)}`,
        "INVALID_ARGUMENT",
        { cause: error },
      );
    }
    if (new URL(request.url).protocol !== "http:") {
      throw new WasmerError(
        `\`fetch\`: \`${request.url}\` is not an \`http://\` URL: a guest's server is sent plain HTTP`,
        "INVALID_ARGUMENT",
      );
    }
    const signal = request.signal;
    signal.throwIfAborted();
    const body =
      request.body === null ? undefined : new Uint8Array(await request.arrayBuffer());
    signal.throwIfAborted();

    // Settled by the signal, and in any case once the response's head is here or
    // the request failed: the bindings hold what waits for it until it settles.
    let abort!: () => void;
    const aborted = new Promise<void>((resolve) => {
      abort = () => resolve();
    });
    signal.addEventListener("abort", abort, { once: true });
    let core: FetchedCore;
    try {
      core = await rethrow(
        this.#core.fetch(request.method, request.url, [...request.headers], body, aborted),
      );
    } catch (error) {
      if (signal.aborted) throw signal.reason;
      throw error;
    } finally {
      signal.removeEventListener("abort", abort);
      abort();
    }
    // An abort that came with the response's head: nobody is told of it again.
    if (signal.aborted) {
      void core.cancel();
      throw signal.reason;
    }
    return fetchedResponse(core, request.method, signal);
  }

  async close(): Promise<void> {
    try {
      await this.ports.close();
      await rethrow(this.#core.close());
    } finally {
      this.#networkBridge?.close();
      this.#releaseViews?.();
    }
  }

  async [Symbol.asyncDispose](): Promise<void> {
    await this.close();
  }

  #requireShell(): CommandSelector {
    if (this.#shell === undefined) {
      throw new WasmerError(
        "no shell is configured for this sandbox; install a shell-providing " +
          "package and select it with `SandboxOptions.shell` or " +
          "`installPackage(source, { asShell })`",
        "SHELL_NOT_CONFIGURED",
      );
    }
    return this.#shell;
  }
}

interface NetworkBridge {
  close(): void;
  setUrl?(url: string): void;
}

/** Validate a WebGPU grant and apply it to a sandbox under construction. */
function grantWebGpu(
  builder: { webgpu(options: unknown): void },
  options: WebGpuOptions,
): WebGpuCanvases {
  if (!webGpuGuestsSupported()) {
    throw new WasmerError(
      "WebGPU for guests needs WebAssembly JavaScript Promise Integration " +
        "(JSPI), which this JavaScript engine does not provide",
      "CAPABILITY_UNAVAILABLE",
    );
  }
  const canvases = new WebGpuCanvases();
  try {
    if (typeof options.canvas === "function") canvases.setProvider(options.canvas);
    else if (options.canvas !== undefined) canvases.set(options.canvas);
    for (const [selector, canvas] of Object.entries(options.canvases ?? {})) {
      canvases.set(canvas, selector);
    }
    rethrowSync(() => builder.webgpu({
      canvasScope: canvases.scope,
      forceFallbackAdapter: options.forceFallbackAdapter,
      maxDevices: options.limits?.maxDevices,
      maxObjects: options.limits?.maxObjects,
      maxGpuMemoryBytes: options.limits?.maxGpuMemoryBytes,
    }));
  } catch (error) {
    canvases.close();
    if (error instanceof TypeError) {
      throw new WasmerError(error.message, "INVALID_ARGUMENT", { cause: error });
    }
    throw error;
  }
  return canvases;
}

/** Validate a GUI grant and apply it to a sandbox under construction. */
function grantGui(
  builder: { gui(settings: unknown, page: unknown): void },
  options: GuiOptions,
  canvases: WebGpuCanvases | undefined,
): GuiWindows {
  if (typeof document === "undefined") {
    throw new WasmerError(
      "windows for guests are canvases of a page, and there is no page here",
      "CAPABILITY_UNAVAILABLE",
    );
  }
  let windows: GuiWindows;
  try {
    windows = new GuiWindows(options, canvases);
  } catch (error) {
    if (error instanceof TypeError) {
      throw new WasmerError(error.message, "INVALID_ARGUMENT", { cause: error });
    }
    throw error;
  }
  rethrowSync(() => builder.gui(windows.settings(), windows.page()));
  windows.opened(closeGui);
  return windows;
}

class SandboxGuiService implements SandboxGui {
  readonly #windows: GuiWindows | undefined;

  constructor(windows?: GuiWindows) {
    this.#windows = windows;
  }

  get enabled(): boolean {
    return this.#windows !== undefined;
  }

  setCanvas(canvas: HTMLCanvasElement | undefined, target?: string): void {
    if (!this.#windows) {
      throw new WasmerError("this sandbox was not created with `gui`", "CAPABILITY_UNAVAILABLE");
    }
    try {
      this.#windows.set(canvas, target);
    } catch (error) {
      if (error instanceof TypeError) {
        throw new WasmerError(error.message, "INVALID_ARGUMENT", { cause: error });
      }
      throw error;
    }
  }
}

class SandboxWebGpuService implements SandboxWebGpu {
  readonly #canvases: WebGpuCanvases | undefined;

  constructor(canvases?: WebGpuCanvases) {
    this.#canvases = canvases;
  }

  get enabled(): boolean {
    return this.#canvases !== undefined;
  }

  setCanvas(canvas: WebGpuCanvas | undefined, selector?: string): void {
    if (!this.#canvases) {
      throw new WasmerError(
        "this sandbox was not created with `webgpu`",
        "CAPABILITY_UNAVAILABLE",
      );
    }
    try {
      this.#canvases.set(canvas, selector);
    } catch (error) {
      if (error instanceof TypeError) {
        throw new WasmerError(error.message, "INVALID_ARGUMENT", { cause: error });
      }
      throw error;
    }
  }
}

/** Runtime controls for a sandbox's configured network provider. */
export interface SandboxNetwork {
  /** Replace the browser WISP endpoint and close existing WISP connections. */
  setWispUrl(url: string): void;
}

class SandboxNetworkService implements SandboxNetwork {
  readonly #bridge: NetworkBridge | undefined;

  constructor(bridge?: NetworkBridge) {
    this.#bridge = bridge;
  }

  setWispUrl(url: string): void {
    if (!this.#bridge?.setUrl) {
      throw new WasmerError(
        "this sandbox does not use browser WISP networking",
        "CAPABILITY_UNAVAILABLE",
      );
    }
    this.#bridge.setUrl(url);
  }
}

/** Guest port facilities for one sandbox. */
export class Ports {
  readonly #core: SandboxCore;
  readonly #servers = new Set<BrowserServer>();
  readonly #watchers = new Set<() => void>();

  constructor(core: SandboxCore) {
    this.#core = core;
  }

  /**
   * Wait until a program of the sandbox listens for TCP connections on
   * `port`, on any address, whether the port is published or not.
   *
   * The sandbox's network is asked, and no connection is made, so a server
   * that accepts only once keeps its connection. It fails with `TIMEOUT`
   * when nothing listens within `timeoutMs` (30 seconds unless given), and
   * with `CAPABILITY_UNAVAILABLE` when the sandbox has no network.
   */
  async wait(
    port: number,
    options: { timeoutMs?: number } = {},
  ): Promise<void> {
    const validPort = validateInteger("port", port, 1, 65_535);
    const timeoutMs = validateTimeoutMs(options.timeoutMs ?? 30_000);
    await rethrow(this.#core.waitForPort(validPort, timeoutMs));
  }

  /**
   * Expose a guest HTTP listener at the root of a standalone Wasmer HTTP host.
   * The sandbox must use `network: { mode: "http" }`.
   */
  async expose(
    port: number,
    options: ExposePortOptions = {},
  ): Promise<BrowserServer> {
    if (typeof window === "undefined" || typeof MessageChannel === "undefined") {
      throw new WasmerError(
        "ports.expose() is only available in a browser window",
        "CAPABILITY_UNAVAILABLE",
      );
    }
    const validPort = validateInteger("port", port, 1, 65_535);
    const timeoutMs = validateTimeoutMs(options?.timeoutMs ?? 30_000);
    const target = await resolveServiceWorker(
      options?.serviceWorker ?? DEFAULT_SERVICE_WORKER_ORIGIN,
      timeoutMs,
    );
    await waitForTcpListener(this.#core, validPort, timeoutMs);

    const id = createBrowserServerId();
    const channel = new MessageChannel();
    let server: BrowserServer;
    const ready = deferred<void>();
    channel.port1.addEventListener("message", (event: MessageEvent<unknown>) => {
      const message = asBridgeMessage(event.data);
      if (!message) return;
      if (message.type === "wasmer-sdk:http-ready" && message.serverId === id) {
        ready.resolve();
        return;
      }
      if (message.type === "wasmer-sdk:http-error" && message.serverId === id) {
        ready.reject(
          new WasmerError(message.error, "CAPABILITY_UNAVAILABLE"),
        );
        return;
      }
      if (message.type !== "wasmer-sdk:http-request") return;
      void forwardHttpRequest(this.#core, validPort, channel.port1, message);
    });
    channel.port1.start();
    target.worker.postMessage(
      {
        type: "wasmer-sdk:http-register",
        serverId: id,
      },
      [channel.port2],
    );

    try {
      await withTimeout(
        ready.promise,
        timeoutMs,
        "the Wasmer service worker did not accept the HTTP route",
      );
      server = new BrowserServer(
        new URL("/", target.origin),
        id,
        channel.port1,
        () => this.#servers.delete(server),
      );
      this.#servers.add(server);
      return server;
    } catch (error) {
      channel.port1.close();
      throw error;
    }
  }

  /**
   * Observe TCP listeners opened by browser guests. The protocol may not be HTTP.
   *
   * Existing listeners are delivered immediately. A port is delivered again
   * if its listener closes and a later process binds it again.
   */
  onListen(
    listener: (port: number) => void,
    options: PortListenerOptions = {},
  ): () => void {
    const intervalMs = validateInteger(
      "intervalMs",
      options.intervalMs ?? 50,
      10,
      60_000,
    );
    // Validate the network mode synchronously instead of failing later inside
    // an interval callback.
    rethrowSync(() => this.#core.httpListeningPorts());
    const observed = new Set<number>();
    let timer: ReturnType<typeof setTimeout> | undefined;
    let active = true;
    const poll = () => {
      if (!active) return;
      try {
        const ports = this.#core.httpListeningPorts();
        if (ports === undefined) {
          timer = setTimeout(poll, intervalMs);
          return;
        }
        const current = new Set<number>(ports);
        for (const port of current) {
          if (!observed.has(port)) listener(port);
        }
        for (const port of observed) {
          if (!current.has(port)) {
            observed.delete(port);
            options.onClose?.(port);
          }
        }
        for (const port of current) observed.add(port);
      } catch (error) {
        stop();
        queueMicrotask(() => {
          throw toWasmerError(error);
        });
        return;
      }
      timer = setTimeout(poll, intervalMs);
    };
    const stop = () => {
      if (!active) return;
      active = false;
      if (timer !== undefined) clearTimeout(timer);
      this.#watchers.delete(stop);
    };
    this.#watchers.add(stop);
    poll();
    return stop;
  }

  /** Close every browser HTTP route owned by this sandbox. */
  async close(): Promise<void> {
    for (const stop of [...this.#watchers]) stop();
    await Promise.all([...this.#servers].map((server) => server.close()));
  }
}

/** A service-worker route to one HTTP listener inside a browser sandbox. */
export class BrowserServer {
  #closed = false;

  constructor(
    readonly url: URL,
    private readonly id: string,
    private readonly channel: MessagePort,
    private readonly onClose: () => void,
  ) {}

  /** Create an iframe pointed at this server. */
  createIframe(options: BrowserIframeOptions = {}): HTMLIFrameElement {
    if (typeof document === "undefined") {
      throw new WasmerError(
        "createIframe() is only available in a browser document",
        "CAPABILITY_UNAVAILABLE",
      );
    }
    const iframe = document.createElement("iframe");
    iframe.src = this.url.href;
    iframe.title = options.title ?? "Wasmer sandbox web server";
    if (options.className !== undefined) iframe.className = options.className;
    const capabilities =
      options.sandbox === undefined
        ? [
            "allow-downloads",
            "allow-forms",
            "allow-modals",
            "allow-popups",
            "allow-same-origin",
            "allow-scripts",
          ]
        : options.sandbox;
    if (capabilities !== false) {
      for (const capability of capabilities) iframe.sandbox.add(capability);
    }
    return iframe;
  }

  async close(): Promise<void> {
    if (this.#closed) return;
    this.#closed = true;
    this.channel.postMessage({
      type: "wasmer-sdk:http-close",
      serverId: this.id,
    });
    await new Promise((resolve) => setTimeout(resolve, 0));
    this.channel.close();
    this.onClose();
  }

  async [Symbol.asyncDispose](): Promise<void> {
    await this.close();
  }
}

interface HttpRequestMessage {
  type: "wasmer-sdk:http-request";
  serverId: string;
  requestId: string;
  method: string;
  path: string;
  headers: [string, string][];
  body: Uint8Array;
}

interface HttpReadyMessage {
  type: "wasmer-sdk:http-ready";
  serverId: string;
}

interface HttpErrorMessage {
  type: "wasmer-sdk:http-error";
  serverId: string;
  error: string;
}

function asBridgeMessage(
  value: unknown,
): HttpRequestMessage | HttpReadyMessage | HttpErrorMessage | undefined {
  if (typeof value !== "object" || value === null || !("type" in value)) return undefined;
  const type = (value as { type?: unknown }).type;
  if (
    type !== "wasmer-sdk:http-request" &&
    type !== "wasmer-sdk:http-ready" &&
    type !== "wasmer-sdk:http-error"
  ) {
    return undefined;
  }
  return value as HttpRequestMessage | HttpReadyMessage | HttpErrorMessage;
}

async function forwardHttpRequest(
  core: SandboxCore,
  port: number,
  channel: MessagePort,
  request: HttpRequestMessage,
): Promise<void> {
  try {
    const response = await rethrow(
      core.handleHttpRequest(
        port,
        request.method,
        request.path,
        request.headers,
        request.body,
      ),
    );
    const body = Uint8Array.from(response.body);
    channel.postMessage(
      {
        type: "wasmer-sdk:http-response",
        serverId: request.serverId,
        requestId: request.requestId,
        status: response.status,
        statusText: response.statusText,
        headers: response.headers,
        body,
      },
      [body.buffer],
    );
  } catch (error) {
    channel.postMessage({
      type: "wasmer-sdk:http-response",
      serverId: request.serverId,
      requestId: request.requestId,
      error: error instanceof Error ? error.message : String(error),
    });
  }
}

interface ServiceWorkerTarget {
  origin: string;
  worker: ServiceWorkerMessenger;
}

interface ServiceWorkerMessenger {
  postMessage(message: unknown, transfer?: Transferable[]): void;
}

const remoteServiceWorkers = new Map<string, Promise<ServiceWorkerTarget>>();

async function resolveServiceWorker(
  serviceWorker: string | URL,
  timeoutMs: number,
): Promise<ServiceWorkerTarget> {
  let host: URL;
  try {
    host = new URL(serviceWorker, window.location.href);
  } catch {
    throw new WasmerError(
      "the service worker origin must be a valid URL",
      "INVALID_ARGUMENT",
    );
  }
  if (host.protocol !== "http:" && host.protocol !== "https:") {
    throw new WasmerError(
      "the service worker origin must use HTTP or HTTPS",
      "INVALID_ARGUMENT",
    );
  }
  const origin = host.origin;
  let connection = remoteServiceWorkers.get(origin);
  if (!connection) {
    connection = connectRemoteServiceWorker(origin, timeoutMs);
    remoteServiceWorkers.set(origin, connection);
    void connection.catch(() => remoteServiceWorkers.delete(origin));
  }
  return withTimeout(
    connection,
    timeoutMs,
    `the Wasmer HTTP host at ${origin} did not become ready`,
  );
}

async function connectRemoteServiceWorker(
  origin: string,
  timeoutMs: number,
): Promise<ServiceWorkerTarget> {
  if (!document.body) {
    throw new WasmerError(
      "the document body must exist before connecting to a Wasmer HTTP host",
      "INITIALIZATION_ERROR",
    );
  }
  const iframe = document.createElement("iframe");
  const hostUrl = new URL("/.wasmer/host.html", origin);
  hostUrl.searchParams.set("parentOrigin", window.location.origin);
  iframe.src = hostUrl.href;
  iframe.hidden = true;
  iframe.tabIndex = -1;
  iframe.setAttribute("aria-hidden", "true");

  const loaded = new Promise<void>((resolve, reject) => {
    iframe.addEventListener("load", () => resolve(), { once: true });
    iframe.addEventListener(
      "error",
      () => reject(new Error(`failed to load the Wasmer HTTP host at ${origin}`)),
      { once: true },
    );
  });
  document.body.append(iframe);

  try {
    await withTimeout(
      loaded,
      timeoutMs,
      `the Wasmer HTTP host at ${origin} did not load`,
    );
    if (!iframe.contentWindow) {
      throw new Error("the Wasmer HTTP host iframe has no content window");
    }
    const channel = new MessageChannel();
    const ready = new Promise<void>((resolve, reject) => {
      channel.port1.addEventListener(
        "message",
        (event: MessageEvent<unknown>) => {
          const message = event.data as {
            type?: unknown;
            error?: unknown;
          } | null;
          if (message?.type === "wasmer-sdk:http-host-ready") {
            resolve();
          } else if (message?.type === "wasmer-sdk:http-host-error") {
            reject(
              new Error(
                typeof message.error === "string"
                  ? message.error
                  : "the Wasmer HTTP host failed to initialize",
              ),
            );
          }
        },
      );
      channel.port1.start();
    });
    iframe.contentWindow.postMessage(
      { type: "wasmer-sdk:http-host-connect" },
      origin,
      [channel.port2],
    );
    await withTimeout(
      ready,
      timeoutMs,
      `the Wasmer HTTP host at ${origin} did not connect`,
    );
    return {
      origin,
      worker: {
        postMessage(message: unknown, transfer: Transferable[] = []): void {
          channel.port1.postMessage(message, transfer);
        },
      },
    };
  } catch (error) {
    iframe.remove();
    throw error;
  }
}

async function waitForTcpListener(
  core: SandboxCore,
  port: number,
  timeoutMs: number,
): Promise<void> {
  const deadline = performance.now() + timeoutMs;
  while (!rethrowSync(() => core.isHttpPortListening(port))) {
    if (performance.now() >= deadline) {
      throw new WasmerError(
        `timed out waiting for the guest TCP listener on port ${port}`,
        "TIMEOUT",
      );
    }
    await new Promise((resolve) => setTimeout(resolve, 25));
  }
}

function createBrowserServerId(): string {
  if (typeof crypto.randomUUID === "function") return crypto.randomUUID();
  const bytes = crypto.getRandomValues(new Uint8Array(16));
  return [...bytes].map((byte) => byte.toString(16).padStart(2, "0")).join("");
}

function deferred<T>(): {
  promise: Promise<T>;
  resolve: (value: T | PromiseLike<T>) => void;
  reject: (reason?: unknown) => void;
} {
  let resolve!: (value: T | PromiseLike<T>) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((done, fail) => {
    resolve = done;
    reject = fail;
  });
  return { promise, resolve, reject };
}

async function withTimeout<T>(
  promise: Promise<T>,
  timeoutMs: number,
  message: string,
): Promise<T> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  const timeout = new Promise<never>((_, reject) => {
    timer = setTimeout(
      () => reject(new WasmerError(message, "TIMEOUT")),
      timeoutMs,
    );
  });
  try {
    return await Promise.race([promise, timeout]);
  } finally {
    if (timer !== undefined) clearTimeout(timer);
  }
}

/**
 * A reusable, immutable execution description. Each `run()` or `spawn()`
 * starts an independent process.
 */
export class Command {
  readonly #build: () => CommandCore;

  constructor(build: () => CommandCore) {
    this.#build = build;
  }

  async run(options: RunOptions = {}): Promise<Output> {
    const timeoutMs =
      options.timeoutMs === undefined
        ? undefined
        : validateTimeoutMs(options.timeoutMs);
    const outputBytes =
      options.outputBytes === undefined
        ? undefined
        : validateOutputBytes(options.outputBytes);
    const core = this.#build();
    if (timeoutMs !== undefined) core.timeoutMs(timeoutMs);
    if (outputBytes !== undefined) core.outputBytes(outputBytes);
    if (options.stdin !== undefined) core.input(encode(options.stdin));
    const output = Output.fromCore(await rethrow(core.run()));
    if (options.check !== false && !output.ok) {
      throw new ProcessExitError(output);
    }
    return output;
  }

  async spawn(options: SpawnOptions = {}): Promise<Process> {
    const timeoutMs =
      options.timeoutMs === undefined
        ? undefined
        : validateTimeoutMs(options.timeoutMs);
    const outputBytes =
      options.outputBytes === undefined
        ? undefined
        : validateOutputBytes(options.outputBytes);
    const terminal = options.terminal;
    const stdin = terminal ? "pipe" : (options.stdin ?? "closed");
    const stdout = terminal ? "pipe" : (options.stdout ?? "pipe");
    const stderr = terminal ? "pipe" : (options.stderr ?? "pipe");
    const terminalDimensions = validateTerminalOptions(terminal);
    const core = this.#build();
    if (timeoutMs !== undefined) core.timeoutMs(timeoutMs);
    if (outputBytes !== undefined) core.outputBytes(outputBytes);
    if (terminalDimensions) {
      core.terminal(terminalDimensions.columns, terminalDimensions.rows);
    }
    core.stdinMode(stdin);
    core.stdoutMode(stdout);
    core.stderrMode(stderr);
    const process = await rethrow(core.spawn());
    return new Process(process, {
      stdin: stdin === "pipe",
      stdout: stdout === "pipe",
      stderr: stderr === "pipe",
    });
  }
}

export class CapturedOutput {
  constructor(
    readonly bytes: Uint8Array,
    readonly truncated: boolean,
  ) {}

  text(): string {
    return new TextDecoder().decode(this.bytes);
  }
}

export class Output {
  constructor(
    readonly exitCode: number,
    readonly reason: ExitReason,
    readonly stdout: CapturedOutput,
    readonly stderr: CapturedOutput,
  ) {}

  static fromCore(core: {
    exitCode: number;
    reason: string;
    stdout: Uint8Array;
    stderr: Uint8Array;
    stdoutTruncated: boolean;
    stderrTruncated: boolean;
  }): Output {
    return new Output(
      core.exitCode,
      core.reason as ExitReason,
      new CapturedOutput(core.stdout, core.stdoutTruncated),
      new CapturedOutput(core.stderr, core.stderrTruncated),
    );
  }

  /** True only when the guest exited on its own with a zero status. */
  get ok(): boolean {
    return this.reason === "exited" && this.exitCode === 0;
  }

  /** Check success and decode stdout. */
  text(): string {
    this.check();
    return this.stdout.text();
  }

  check(): this {
    if (!this.ok) throw new ProcessExitError(this);
    return this;
  }
}

export class Process {
  readonly stdin: WritableBytes | null;
  readonly stdout: ReadableBytes | null;
  readonly stderr: ReadableBytes | null;
  readonly #core: ProcessCore;

  constructor(
    core: ProcessCore,
    streams: { stdin: boolean; stdout: boolean; stderr: boolean },
  ) {
    this.#core = core;
    this.stdin = streams.stdin
      ? new WritableBytes({
          write: (bytes) => core.writeStdin(bytes),
          close: () => core.closeStdin(),
        })
      : null;
    this.stdout = streams.stdout
      ? new ReadableBytes((size) => core.readStdout(size))
      : null;
    this.stderr = streams.stderr
      ? new ReadableBytes((size) => core.readStderr(size))
      : null;
  }

  get id(): number {
    return this.#core.id;
  }

  async wait(options: { check?: boolean } = {}): Promise<Output> {
    const output = Output.fromCore(await rethrow(this.#core.wait()));
    if (options.check && !output.ok) throw new ProcessExitError(output);
    return output;
  }

  /** Ask the guest to exit; escalate to a forced kill after the grace period. */
  async terminate(options: { gracePeriodMs?: number } = {}): Promise<void> {
    const gracePeriodMs = validateTimeoutMs(
      options.gracePeriodMs ?? 1_000,
      "gracePeriodMs",
    );
    await rethrow(this.#core.terminate(gracePeriodMs));
  }

  /** Immediate forced termination. */
  async kill(): Promise<void> {
    this.#core.kill();
  }

  /** Resize the attached terminal. */
  resizeTerminal(columns: number, rows: number): void {
    rethrowSync(() =>
      this.#core.resizeTerminal(
        validateInteger("terminal.columns", columns, 1, 0xffff_ffff),
        validateInteger("terminal.rows", rows, 1, 0xffff_ffff),
      ),
    );
  }
}

/** Where a `WritableBytes` writes. */
interface ByteSink {
  write(bytes: Uint8Array): Promise<void>;
  close(): Promise<void>;
}

/**
 * A writable byte stream: a process's stdin, or the host's side of a
 * connection to a guest's server. Closing it ends what is written and nothing
 * else: a process reads EOF and is not killed, and a server can still answer.
 */
export class WritableBytes {
  readonly #sink: ByteSink;

  constructor(sink: ByteSink) {
    this.#sink = sink;
  }

  async write(data: string | Uint8Array): Promise<void> {
    await rethrow(this.#sink.write(encode(data)));
  }

  async close(): Promise<void> {
    await rethrow(this.#sink.close());
  }

  toWritableStream(): WritableStream<Uint8Array> {
    return new WritableStream({
      write: (chunk) => this.write(chunk),
      close: () => this.close(),
      abort: () => this.close(),
    });
  }
}

/**
 * A connection to a TCP server that a program of a sandbox listens with, from
 * `sandbox.connect(port)`. `readable` gives what the server writes, and
 * `writable` takes what it reads. Closing `writable` ends what the host sends,
 * and the server can still answer. `close()` ends the connection.
 */
export class GuestStream {
  readonly readable: ReadableBytes;
  readonly writable: WritableBytes;
  readonly #core: GuestStreamCore;

  /** @internal */
  constructor(core: GuestStreamCore) {
    this.#core = core;
    this.readable = new ReadableBytes((size) => core.read(size));
    this.writable = new WritableBytes({
      write: (bytes) => core.write(bytes),
      close: () => core.closeWrite(),
    });
  }

  /** Close the connection. A read that waits ends, and a write that waits fails. */
  async close(): Promise<void> {
    await rethrow(this.#core.close());
  }

  async [Symbol.asyncDispose](): Promise<void> {
    await this.close();
  }
}

/**
 * The `Response` for what a guest's server answered. Its body reads the
 * connection as it is read, and lets go of it at its end, when it is
 * cancelled, and when `signal` aborts.
 */
function fetchedResponse(core: FetchedCore, method: string, signal: AbortSignal): Response {
  const status = core.status;
  const headers = core.headers as [string, string][];
  // A response with one of these has no body, and `Response` takes none for it.
  const bodiless = method === "HEAD" || [204, 205, 304].includes(status);
  let onAbort = (): void => {};
  const done = (): void => signal.removeEventListener("abort", onAbort);
  const body = bodiless
    ? null
    : new ReadableStream<Uint8Array>({
        start(controller) {
          onAbort = () => {
            controller.error(signal.reason);
            void core.cancel();
          };
          signal.addEventListener("abort", onAbort, { once: true });
        },
        async pull(controller) {
          let chunk: Uint8Array | null;
          try {
            chunk = (await rethrow(core.read())) as Uint8Array | null;
          } catch (error) {
            done();
            throw error;
          }
          // An abort ended the read, and gave the stream its error already.
          if (signal.aborted) return;
          if (chunk === null) {
            done();
            controller.close();
          } else {
            controller.enqueue(chunk);
          }
        },
        async cancel() {
          done();
          await core.cancel();
        },
      });
  if (body === null) void core.cancel();
  try {
    return new Response(body, { status, headers });
  } catch (error) {
    done();
    void core.cancel();
    throw new WasmerError(
      `fetch failed: the guest's server sent a response \`Response\` cannot hold: ${
        error instanceof Error ? error.message : String(error)
      }`,
      "FETCH_FAILED",
      { cause: error },
    );
  }
}

/** A readable byte stream with guaranteed async iteration. */
export class ReadableBytes implements AsyncIterable<Uint8Array> {
  readonly #read: (size: number) => Promise<Uint8Array | null>;

  constructor(read: (size: number) => Promise<Uint8Array | null>) {
    this.#read = read;
  }

  async *[Symbol.asyncIterator](): AsyncGenerator<Uint8Array> {
    for (;;) {
      const chunk = await rethrow(this.#read(64 * 1024));
      if (chunk === null) return;
      yield chunk;
    }
  }

  /** Incrementally decoded lines; never assumes one chunk is one line. */
  async *lines(): AsyncGenerator<string> {
    const decoder = new TextDecoder();
    let pending = "";
    for await (const chunk of this) {
      pending += decoder.decode(chunk, { stream: true });
      const lines = pending.split(/\r?\n/);
      pending = lines.pop() ?? "";
      yield* lines;
    }
    pending += decoder.decode();
    if (pending) yield pending;
  }

  toReadableStream(): ReadableStream<Uint8Array> {
    const iterator = this[Symbol.asyncIterator]();
    return new ReadableStream({
      async pull(controller) {
        const next = await iterator.next();
        if (next.done) controller.close();
        else controller.enqueue(next.value);
      },
      async cancel() {
        await iterator.return?.(undefined);
      },
    });
  }
}

export class SandboxFileSystem {
  readonly #core: SandboxCore;

  constructor(core: SandboxCore) {
    this.#core = core;
  }

  async writeFile(path: string, contents: FileContents): Promise<void> {
    await rethrow(this.#core.writeFile(path, encode(contents)));
  }

  async writeText(path: string, text: string): Promise<void> {
    await this.writeFile(path, text);
  }

  async readFile(path: string): Promise<Uint8Array> {
    return rethrow(this.#core.readFile(path));
  }

  async readText(path: string): Promise<string> {
    return new TextDecoder().decode(await this.readFile(path));
  }

  async mkdir(
    path: string,
    options: { recursive?: boolean } = {},
  ): Promise<void> {
    await rethrow(this.#core.mkdir(path, options.recursive ?? false));
  }

  async readDir(path: string): Promise<readonly DirectoryEntry[]> {
    return rethrow(
      this.#core.readDir(path) as Promise<readonly DirectoryEntry[]>,
    );
  }

  async stat(path: string): Promise<FileStat> {
    return rethrow(this.#core.stat(path) as Promise<FileStat>);
  }

  async remove(
    path: string,
    options: { recursive?: boolean } = {},
  ): Promise<void> {
    await rethrow(this.#core.remove(path, options.recursive ?? false));
  }

  async rename(from: string, to: string): Promise<void> {
    await rethrow(this.#core.rename(from, to));
  }
}

function encode(value: string | Uint8Array): Uint8Array {
  return typeof value === "string" ? new TextEncoder().encode(value) : value;
}

function validateTimeoutMs(value: number, name = "timeoutMs"): number {
  return validateInteger(name, value, 0, Number.MAX_SAFE_INTEGER);
}

function validateOutputBytes(value: number): number {
  return validateInteger("outputBytes", value, 0, MAX_WASM32_SIZE);
}

function validateParallelism(value: number): number {
  return validateInteger("parallelism", value, 1, MAX_WASM32_SIZE);
}

function validateTerminalOptions(
  terminal: SpawnOptions["terminal"],
): Required<TerminalOptions> | undefined {
  if (!terminal) return undefined;
  const dimensions = typeof terminal === "object" ? terminal : {};
  return {
    columns: validateInteger(
      "terminal.columns",
      dimensions.columns ?? 80,
      1,
      0xffff_ffff,
    ),
    rows: validateInteger(
      "terminal.rows",
      dimensions.rows ?? 24,
      1,
      0xffff_ffff,
    ),
  };
}

/**
 * The ports `SandboxOptions.publish` names: each host address, the guest port
 * it goes to, and whether it carries UDP.
 */
function publishedPorts(
  publish: SandboxOptions["publish"],
): { host: string; guestPort: number; udp: boolean }[] {
  if (publish === undefined) return [];
  if (typeof publish !== "object" || publish === null || Array.isArray(publish)) {
    throw new WasmerError(
      '`publish` maps host addresses to guest ports, as in `publish: { "127.0.0.1:8080": 80 }`',
      "INVALID_ARGUMENT",
    );
  }
  return Object.entries(publish).map(([key, guest]) => {
    // A port alone is one of the host's loopback.
    const host = /^\d+$/.test(key)
      ? `127.0.0.1:${validateInteger("publish", Number(key), 1, 65_535)}`
      : key;
    if (typeof guest !== "string") {
      return { host, guestPort: validateInteger("publish", guest, 1, 65_535), udp: false };
    }
    const [port = "", protocol, ...more] = guest.split("/");
    const known = protocol === undefined || ["tcp", "udp", ""].includes(protocol);
    if (!/^\d+$/.test(port) || !known || more.length > 0) {
      throw new WasmerError(
        `\`publish\`: \`${guest}\` is not a guest port, as in 80 or "53/udp"`,
        "INVALID_ARGUMENT",
      );
    }
    if (protocol === "") {
      throw new WasmerError(
        `\`publish\`: \`${guest}\` names no protocol after \`/\``,
        "INVALID_ARGUMENT",
      );
    }
    return {
      host,
      guestPort: validateInteger("publish", Number(port), 1, 65_535),
      udp: protocol === "udp",
    };
  });
}

function validateInteger(
  name: string,
  value: number,
  minimum: number,
  maximum: number,
): number {
  if (
    !Number.isFinite(value) ||
    !Number.isInteger(value) ||
    value < minimum ||
    value > maximum
  ) {
    throw new WasmerError(
      `\`${name}\` must be an integer between ${minimum} and ${maximum}, inclusive`,
      "INVALID_ARGUMENT",
    );
  }
  return value;
}

function escapeShellValue(value: ShellValue): string {
  if (Array.isArray(value)) {
    return value.map((entry) => escapeShellWord(String(entry))).join(" ");
  }
  return escapeShellWord(String(value));
}

function escapeShellWord(value: string): string {
  return `'${value.replaceAll("'", "'\\''")}'`;
}

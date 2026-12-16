import dgram from "node:dgram";
import dns from "node:dns/promises";
import net, { type Server, type Socket } from "node:net";

type Wake = (id: number, event: string) => void;
type Address = { address: string; port: number; family: string };
const bridges = new Map<number, NodeNetworkBridge>();
let nextBridgeId = 1;

/** Pause the socket once this much unread data is buffered. */
const RECEIVE_HIGH_WATER_BYTES = 1024 * 1024;
/** Resume the socket once the guest has drained the buffer to this level. */
const RECEIVE_RESUME_BYTES = 256 * 1024;

interface SocketState {
  socket: Socket;
  chunks: Uint8Array[];
  offset: number;
  buffered: number;
  ended: boolean;
  /** The code of the error the socket failed with, such as `ECONNREFUSED`. */
  error?: string;
}

/**
 * The connections a listener holds for its guest when none is asked for:
 * Node's own default for a listener's queue.
 */
const DEFAULT_BACKLOG = 511;
/** A UDP socket drops what arrives while it holds this much unread. */
const DATAGRAM_HIGH_WATER_BYTES = 1024 * 1024;
/** What a datagram that waits counts for beyond its bytes, so that empty ones count too. */
const DATAGRAM_OVERHEAD_BYTES = 768;

/** A connection a listener took: its socket, and where it came to and from. */
interface Accepted {
  id: number;
  local: string;
  peer: string;
}

interface ListenerState {
  server: Server;
  accepted: Accepted[];
  /** The sandbox whose listener it is, or 0. */
  group: number;
  /** Where the host bound it, once it has. */
  local?: string;
  /** The code of the error the listener failed with, such as `EADDRINUSE`. */
  error?: string;
}

interface DatagramState {
  socket: dgram.Socket;
  received: [Uint8Array, string][];
  buffered: number;
  group: number;
  local?: string;
  error?: string;
}

export type NodeNetworkMethod =
  | "resolve"
  | "connectTcp"
  | "listenTcp"
  | "listenerAccept"
  | "listenerReadable"
  | "listenerRefresh"
  | "listenerClose"
  | "socketRead"
  | "socketWrite"
  | "socketFlush"
  | "socketClose"
  | "socketReadable"
  | "socketWritable"
  | "socketSetNoDelay"
  | "socketSetKeepAlive"
  | "socketRefresh";

export class NodeNetworkBridge {
  readonly id: number;
  readonly #sockets = new Map<number, SocketState>();
  readonly #listeners = new Map<number, ListenerState>();
  readonly #datagrams = new Map<number, DatagramState>();
  #nextId = 1;
  #wake: Wake = () => {};

  constructor() {
    this.id = nextBridgeId++;
    bridges.set(this.id, this);
  }

  /** `undefined` stops the calls. */
  setWakeCallback(callback?: Wake): void {
    this.#wake = callback ?? (() => {});
  }

  close(): void {
    for (const listener of this.#listeners.values()) {
      listener.server.close();
    }
    this.#listeners.clear();
    for (const datagram of this.#datagrams.values()) {
      datagram.socket.close();
    }
    this.#datagrams.clear();
    for (const state of this.#sockets.values()) {
      state.socket.destroy();
    }
    this.#sockets.clear();
    this.#wake = () => {};
    bridges.delete(this.id);
  }

  async resolve(host: string): Promise<string[]> {
    return (await dns.lookup(host, { all: true })).map(({ address }) => address);
  }

  /** The host name of an address, or `undefined` when it has none. */
  async reverse(address: string): Promise<string | undefined> {
    const { hostname } = await dns.lookupService(address, 0);
    // Without a name, the address comes back as it was written.
    return net.isIP(hostname) ? undefined : hostname;
  }

  /**
   * Starts a connection and returns its socket at once. `socketConnected`
   * tells how it went, after a wake.
   */
  openTcp(peerText: string): number {
    const peer = parseAddress(peerText);
    const socket = net.createConnection({
      host: peer.host,
      port: peer.port,
      allowHalfOpen: true,
      // The guest's kernel decides what goes out together; Node sends it on
      // as it comes.
      noDelay: true,
    });
    const id = this.#registerSocket(socket);
    socket.once("connect", () => this.#wake(id, "writable"));
    return id;
  }

  async connectTcp(localText: string, peerText: string): Promise<object> {
    const local = parseAddress(localText);
    const peer = parseAddress(peerText);
    const socket = net.createConnection({
      host: peer.host,
      port: peer.port,
      localAddress: isUnspecified(local.host) ? undefined : local.host,
      localPort: local.port || undefined,
      allowHalfOpen: true,
    });
    const id = this.#registerSocket(socket);
    try {
      await new Promise<void>((resolve, reject) => {
        socket.once("connect", resolve);
        socket.once("error", reject);
      });
    } catch (error) {
      // A refused connection (e.g. a readiness probe before the guest
      // listens) must not leave a dead entry in the socket table.
      this.#sockets.delete(id);
      socket.destroy();
      throw error;
    }
    return this.#descriptor(id);
  }

  /**
   * Starts a listener and returns its number at once. `listenerBound` tells
   * how it went, after a wake. Node takes a connection off the host's queue
   * as it arrives, so the listener holds it until it is accepted here, and
   * one that arrives while `backlog` others are held is reset. `group` is the
   * sandbox the listener is for, which `closeGroup` closes.
   */
  listenTcp(addressText: string, backlog = DEFAULT_BACKLOG, group = 0): object {
    const address = parseAddress(addressText);
    const id = this.#nextId++;
    const accepted: Accepted[] = [];
    const waiting = Math.max(1, backlog);
    const server = net.createServer({ allowHalfOpen: true, noDelay: true }, (socket) => {
      // Its addresses are read now: a socket that closes while it waits has
      // none. One that closed already has no peer.
      const from = socket.remoteAddress;
      if (accepted.length >= waiting || from === undefined) {
        socket.on("error", () => {});
        socket.resetAndDestroy();
        return;
      }
      const local = formatAddress(socket.address() as Address | string | null);
      const peer = formatAddress({
        address: from,
        port: socket.remotePort ?? 0,
        family: socket.remoteFamily ?? "IPv4",
      });
      accepted.push({ id: this.#registerSocket(socket), local, peer });
      this.#wake(id, "connection");
    });
    const state: ListenerState = { server, accepted, group };
    this.#listeners.set(id, state);
    server.once("listening", () => {
      state.local = formatAddress(server.address() as Address | string | null);
      this.#wake(id, "writable");
    });
    server.on("error", (error: NodeJS.ErrnoException) => {
      // An error after the listener is bound is one connection's, which the
      // host could not hand over. The listener goes on.
      if (state.local !== undefined) return;
      state.error ??= error.code ?? "EIO";
      this.#wake(id, "error");
    });
    server.listen({ host: address.host, port: address.port, backlog: waiting });
    return { id, local: addressText };
  }

  /**
   * `undefined` while the host binds the listener, then its address, and
   * `null` when it failed or is closed.
   */
  listenerBound(id: number): string | null | undefined {
    const listener = this.#listeners.get(id);
    if (!listener || listener.error !== undefined) return null;
    return listener.local;
  }

  /** The code of the error the listener failed with, if it failed. */
  listenerError(id: number): string | undefined {
    return this.#listeners.get(id)?.error;
  }

  /** The oldest connection the listener holds, if it holds one. */
  listenerAccept(id: number): object | undefined {
    return this.#listeners.get(id)?.accepted.shift();
  }

  listenerRefresh(id: number): void {
    queueMicrotask(() => {
      if ((this.#listeners.get(id)?.accepted.length ?? 0) > 0) {
        this.#wake(id, "connection");
      }
    });
  }

  listenerReadable(id: number): boolean {
    return (this.#listeners.get(id)?.accepted.length ?? 0) > 0;
  }

  listenerClose(id: number): void {
    const listener = this.#listeners.get(id);
    listener?.server.close();
    for (const accepted of listener?.accepted ?? []) {
      this.socketClose(accepted.id);
    }
    this.#listeners.delete(id);
  }

  /**
   * Starts a UDP socket and returns its number at once. `datagramBound` tells
   * how it went, after a wake.
   */
  bindUdp(addressText: string, group = 0): number {
    const address = parseAddress(addressText);
    const id = this.#nextId++;
    const socket = dgram.createSocket({
      type: net.isIPv6(address.host) ? "udp6" : "udp4",
      // Every address is one already. Answered at once, a datagram is given to
      // the host as it is sent, and so leaves before a close that follows it.
      lookup: (name, _options, found) => found(null, name, net.isIPv6(name) ? 6 : 4),
    });
    const state: DatagramState = { socket, received: [], buffered: 0, group };
    this.#datagrams.set(id, state);
    socket.once("listening", () => {
      state.local = formatAddress(socket.address());
      this.#wake(id, "writable");
    });
    socket.on("error", (error: NodeJS.ErrnoException) => {
      // An error after the socket is bound is one datagram's, which UDP does
      // not report.
      if (state.local !== undefined) return;
      state.error ??= error.code ?? "EIO";
      this.#wake(id, "error");
    });
    socket.on("message", (message, from) => {
      // As a socket whose buffer is full does.
      if (state.buffered >= DATAGRAM_HIGH_WATER_BYTES) return;
      state.received.push([new Uint8Array(message), formatAddress(from)]);
      state.buffered += message.byteLength + DATAGRAM_OVERHEAD_BYTES;
      this.#wake(id, "readable");
    });
    socket.bind({ address: address.host, port: address.port, exclusive: true });
    return id;
  }

  /** As `listenerBound`, for a UDP socket. */
  datagramBound(id: number): string | null | undefined {
    const datagram = this.#datagrams.get(id);
    if (!datagram || datagram.error !== undefined) return null;
    return datagram.local;
  }

  /** The code of the error the UDP socket failed to bind with, if it failed. */
  datagramError(id: number): string | undefined {
    return this.#datagrams.get(id)?.error;
  }

  /** The oldest datagram the socket received and its sender, if it holds one. */
  datagramReceive(id: number): [Uint8Array, string] | undefined {
    const datagram = this.#datagrams.get(id);
    const received = datagram?.received.shift();
    if (datagram && received) {
      datagram.buffered -= received[0].byteLength + DATAGRAM_OVERHEAD_BYTES;
    }
    return received;
  }

  datagramSend(id: number, bytes: Uint8Array, toText: string): void {
    const datagram = this.#datagrams.get(id);
    if (!datagram || datagram.local === undefined) return;
    const to = parseAddress(toText);
    // The bytes are the guest's memory, which the socket sends later.
    datagram.socket.send(Buffer.from(bytes), to.port, to.host, () => {});
  }

  datagramClose(id: number): void {
    const datagram = this.#datagrams.get(id);
    if (!datagram) return;
    this.#datagrams.delete(id);
    datagram.socket.close();
  }

  /**
   * Closes the listeners and the UDP sockets of one sandbox. The host has
   * their addresses free again when this returns.
   */
  closeGroup(group: number): void {
    for (const [id, listener] of this.#listeners) {
      if (listener.group === group) this.listenerClose(id);
    }
    for (const [id, datagram] of this.#datagrams) {
      if (datagram.group === group) this.datagramClose(id);
    }
  }

  socketRead(id: number, maximum: number): Uint8Array | null | undefined {
    const state = this.#sockets.get(id);
    if (!state) return null;
    if (state.buffered === 0) return state.ended ? null : undefined;

    const output = new Uint8Array(Math.min(maximum, state.buffered));
    let written = 0;
    while (written < output.length) {
      const chunk = state.chunks[0]!;
      const count = Math.min(output.length - written, chunk.length - state.offset);
      output.set(chunk.subarray(state.offset, state.offset + count), written);
      written += count;
      state.offset += count;
      state.buffered -= count;
      if (state.offset === chunk.length) {
        state.chunks.shift();
        state.offset = 0;
      }
    }
    if (state.socket.isPaused() && state.buffered <= RECEIVE_RESUME_BYTES) {
      state.socket.resume();
    }
    return output;
  }

  socketWrite(id: number, bytes: Uint8Array): number {
    const state = this.#sockets.get(id);
    if (!state || state.socket.destroyed) throw new Error("socket is closed");
    state.socket.write(Buffer.from(bytes));
    return bytes.byteLength;
  }

  socketFlush(id: number): boolean {
    return !(this.#sockets.get(id)?.socket.writableNeedDrain ?? false);
  }

  socketClose(id: number): void {
    this.#sockets.get(id)?.socket.destroy();
    this.#sockets.delete(id);
  }

  /** Closes the socket with a reset, which its peer reads as `ECONNRESET`. */
  socketReset(id: number): void {
    this.#sockets.get(id)?.socket.resetAndDestroy();
    this.#sockets.delete(id);
  }

  /** `undefined` while the socket connects, then whether it is open. */
  socketConnected(id: number): boolean | undefined {
    const socket = this.#sockets.get(id)?.socket;
    if (!socket || socket.destroyed) return false;
    return socket.connecting ? undefined : true;
  }

  /** The code of the error the socket failed with, if it failed. */
  socketError(id: number): string | undefined {
    return this.#sockets.get(id)?.error;
  }

  /** Sends what was written and then the end of it. The socket still reads. */
  socketEnd(id: number): void {
    this.#sockets.get(id)?.socket.end();
  }

  /**
   * Leaves the socket to close once what was written is sent. The bridge
   * forgets it then, and its number means nothing afterwards.
   */
  socketFinish(id: number): void {
    const socket = this.#sockets.get(id)?.socket;
    if (!socket) return;
    if (socket.closed) {
      this.#sockets.delete(id);
      return;
    }
    socket.once("close", () => this.#sockets.delete(id));
    socket.destroySoon();
  }

  socketReadable(id: number): number {
    const state = this.#sockets.get(id);
    if (!state) return 0;
    return state.buffered || (state.ended ? 0 : -1);
  }

  socketWritable(id: number): number {
    const socket = this.#sockets.get(id)?.socket;
    if (!socket || socket.destroyed) return 0;
    return socket.writableNeedDrain ? -1 : 64 * 1024;
  }

  socketSetNoDelay(id: number, enabled: boolean): void {
    this.#sockets.get(id)?.socket.setNoDelay(enabled);
  }

  socketSetKeepAlive(id: number, enabled: boolean): void {
    this.#sockets.get(id)?.socket.setKeepAlive(enabled);
  }

  socketRefresh(id: number): void {
    queueMicrotask(() => {
      const state = this.#sockets.get(id);
      if (!state) return;
      if (state.buffered > 0) this.#wake(id, "readable");
      if (state.ended) this.#wake(id, "close");
      if (!state.socket.destroyed && !state.socket.writableNeedDrain) {
        this.#wake(id, "writable");
      }
    });
  }

  #registerSocket(socket: Socket): number {
    const id = this.#nextId++;
    const state: SocketState = {
      socket,
      chunks: [],
      offset: 0,
      buffered: 0,
      ended: false,
    };
    this.#sockets.set(id, state);
    socket.on("data", (chunk: Buffer) => {
      const copy = new Uint8Array(chunk);
      state.chunks.push(copy);
      state.buffered += copy.byteLength;
      // Backpressure: a peer that sends faster than the guest reads must not
      // grow host memory without bound. `socketRead` resumes the socket once
      // the buffer drains.
      if (state.buffered >= RECEIVE_HIGH_WATER_BYTES && !socket.isPaused()) {
        socket.pause();
      }
      this.#wake(id, "readable");
    });
    socket.on("drain", () => this.#wake(id, "writable"));
    socket.on("end", () => {
      state.ended = true;
      this.#wake(id, "close");
    });
    socket.on("close", () => {
      state.ended = true;
      this.#wake(id, "close");
    });
    socket.on("error", (error: NodeJS.ErrnoException) => {
      state.error ??= error.code ?? "EIO";
      this.#wake(id, "error");
    });
    return id;
  }

  #descriptor(id: number): object {
    const socket = this.#sockets.get(id)?.socket;
    if (!socket) throw new Error(`unknown socket ${id}`);
    return {
      id,
      local: formatAddress(socket.address() as Address | string | null),
      peer: formatAddress({
        address: socket.remoteAddress ?? "0.0.0.0",
        port: socket.remotePort ?? 0,
        family: socket.remoteFamily ?? "IPv4",
      }),
    };
  }
}

export function installNodeNetworkGlobals(): void {
  const scope = globalThis as Record<string, unknown>;
  scope.__wasmerHostResolve = (bridgeId: number, host: string) =>
    bridgeFor(bridgeId).resolve(host);
  scope.__wasmerHostConnectTcp = (
    bridgeId: number,
    local: string,
    peer: string,
  ) => bridgeFor(bridgeId).connectTcp(local, peer);
  scope.__wasmerHostListenTcp = (bridgeId: number, address: string) =>
    bridgeFor(bridgeId).listenTcp(address);
  scope.__wasmerHostListenerAccept = (bridgeId: number, id: number) =>
    bridgeFor(bridgeId).listenerAccept(id);
  scope.__wasmerHostListenerRefresh = (bridgeId: number, id: number) =>
    bridgeFor(bridgeId).listenerRefresh(id);
  scope.__wasmerHostListenerReadable = (bridgeId: number, id: number) =>
    bridgeFor(bridgeId).listenerReadable(id);
  scope.__wasmerHostListenerClose = (bridgeId: number, id: number) =>
    bridgeFor(bridgeId).listenerClose(id);
  scope.__wasmerHostSocketRead = (
    bridgeId: number,
    id: number,
    maximum: number,
  ) => bridgeFor(bridgeId).socketRead(id, maximum);
  scope.__wasmerHostSocketWrite = (
    bridgeId: number,
    id: number,
    bytes: Uint8Array,
  ) => bridgeFor(bridgeId).socketWrite(id, bytes);
  scope.__wasmerHostSocketFlush = (bridgeId: number, id: number) =>
    bridgeFor(bridgeId).socketFlush(id);
  scope.__wasmerHostSocketClose = (bridgeId: number, id: number) =>
    bridgeFor(bridgeId).socketClose(id);
  scope.__wasmerHostSocketReadable = (bridgeId: number, id: number) =>
    bridgeFor(bridgeId).socketReadable(id);
  scope.__wasmerHostSocketWritable = (bridgeId: number, id: number) =>
    bridgeFor(bridgeId).socketWritable(id);
  scope.__wasmerHostSocketSetNoDelay = (
    bridgeId: number,
    id: number,
    enabled: boolean,
  ) => bridgeFor(bridgeId).socketSetNoDelay(id, enabled);
  scope.__wasmerHostSocketSetKeepAlive = (
    bridgeId: number,
    id: number,
    enabled: boolean,
  ) => bridgeFor(bridgeId).socketSetKeepAlive(id, enabled);
  scope.__wasmerHostSocketRefresh = (bridgeId: number, id: number) =>
    bridgeFor(bridgeId).socketRefresh(id);
}

export function nodeNetworkBridge(bridgeId: number): NodeNetworkBridge {
  return bridgeFor(bridgeId);
}

export async function dispatchNodeNetworkCall(
  bridge: NodeNetworkBridge,
  method: NodeNetworkMethod,
  args: unknown[],
): Promise<unknown> {
  const callable = bridge[method] as (...values: unknown[]) => unknown;
  return await callable.apply(bridge, args);
}

function parseAddress(value: string): { host: string; port: number } {
  const bracketed = /^\[([^\]]+)\]:(\d+)$/.exec(value);
  if (bracketed) return { host: bracketed[1]!, port: Number(bracketed[2]) };
  const separator = value.lastIndexOf(":");
  return {
    host: value.slice(0, separator),
    port: Number(value.slice(separator + 1)),
  };
}

function formatAddress(value: Address | string | null): string {
  // A socket that is closed has an address without fields.
  if (!value || typeof value === "string" || typeof value.address !== "string") {
    return "0.0.0.0:0";
  }
  // Without the zone of a link-local address (`fe80::1%en0`), which the SDK
  // does not read.
  const address = value.address.replace(/%.*$/, "");
  return address.includes(":") ? `[${address}]:${value.port}` : `${address}:${value.port}`;
}

function isUnspecified(host: string): boolean {
  return host === "0.0.0.0" || host === "::" || host === "[::]";
}

function bridgeFor(id: number): NodeNetworkBridge {
  const bridge = bridges.get(id);
  if (!bridge) throw new Error(`unknown or closed Node network bridge ${id}`);
  return bridge;
}

import assert from "node:assert/strict";
import dns from "node:dns/promises";
import dgram from "node:dgram";
import { mkdtemp, readFile, rm } from "node:fs/promises";
import net from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

import {
  installNodeCacheGlobals,
  NodePackageCache,
  nodePackageCache,
} from "../dist/node-cache.js";
import {
  installNodeNetworkGlobals,
  NodeNetworkBridge,
  nodeNetworkBridge,
} from "../dist/node-network.js";
import { networkResponseBufferBytes } from "../dist/node-network-rpc.js";

test("Node package caches are client-scoped and path-safe", async (context) => {
  const root = await mkdtemp(join(tmpdir(), "wasmer-sdk-node-cache-"));
  installNodeCacheGlobals();

  const first = new NodePackageCache(join(root, "first"));
  const second = new NodePackageCache(join(root, "second"));
  context.after(async () => {
    first.close();
    second.close();
    await rm(root, { recursive: true, force: true });
  });
  assert.notEqual(first.id, second.id);
  assert.equal(nodePackageCache(first.id), first);

  // The SDK passes views of its shared memory and reads and writes them in
  // place.
  const memory = new Uint8Array(new SharedArrayBuffer(64));
  const path = "cache-v1/packages/abc.bin";
  memory.set(new TextEncoder().encode("package"), 8);
  await globalThis.__wasmerNodeCachePut(first.id, path, memory.subarray(8, 15));
  const opened = await globalThis.__wasmerNodeCacheOpen(first.id, path);
  assert.equal(opened.size, 7);
  assert.equal(
    await globalThis.__wasmerNodeCacheReadInto(
      first.id,
      opened.handle,
      memory.subarray(32, 32 + opened.size),
    ),
    7,
  );
  assert.equal(
    new TextDecoder().decode(memory.slice(32, 39)),
    "package",
  );
  await assert.rejects(
    globalThis.__wasmerNodeCacheReadInto(first.id, opened.handle, memory),
    /unknown Wasmer cache file/,
    "a read closes its file",
  );
  const unread = await globalThis.__wasmerNodeCacheOpen(first.id, path);
  await globalThis.__wasmerNodeCacheCloseFile(first.id, unread.handle);
  await assert.rejects(
    globalThis.__wasmerNodeCacheReadInto(first.id, unread.handle, memory),
    /unknown Wasmer cache file/,
  );
  assert.equal(
    await globalThis.__wasmerNodeCacheOpen(second.id, path),
    undefined,
  );
  assert.equal(
    new TextDecoder().decode(
      await readFile(join(root, "first", "cache-v1", "packages", "abc.bin")),
    ),
    "package",
  );
  await assert.rejects(
    first.put("../outside", new Uint8Array()),
    /invalid Wasmer cache path/,
  );
});

test("Node worker cache calls read and write shared memory in place", async (context) => {
  const root = await mkdtemp(join(tmpdir(), "wasmer-sdk-node-cache-"));
  const cache = new NodePackageCache(root);
  context.after(async () => {
    cache.close();
    await rm(root, { recursive: true, force: true });
  });
  // The adapter answers a worker's cache calls from the main thread.
  const { NodeWorkerAdapter } = await import("../dist/node-worker-adapter.js");
  const result = await new Promise((resolve, reject) => {
    const adapter = new NodeWorkerAdapter(
      new URL("./support/cache-rpc-worker.mjs", import.meta.url).href,
    );
    adapter.onmessage = ({ data }) => {
      if (data?.type === "result") {
        adapter.terminate();
        resolve(data);
      }
    };
    adapter.onerror = (error) => reject(new Error(error.message));
    adapter.postMessage({ type: "cache-id", cacheId: cache.id });
  });
  assert.deepEqual(result, {
    type: "result",
    size: 11,
    read: 11,
    text: "from worker",
  });
  assert.equal(
    await readFile(join(root, "cache-v1", "packages", "worker.bin"), "utf8"),
    "from worker",
  );
});

test("Node worker RPC buffers scale only with socket reads", () => {
  assert.equal(networkResponseBufferBytes("socketReadable", [1]), 528);
  assert.equal(networkResponseBufferBytes("socketClose", [1]), 528);
  assert.equal(networkResponseBufferBytes("socketRead", [1, 64]), 528);
  assert.equal(
    networkResponseBufferBytes("socketRead", [1, 1024 * 1024]),
    16 + 1024 * 1024,
  );
});

test("Node network bridge uses node:net for TCP", async (context) => {
  const server = net.createServer((socket) => socket.end("hello"));
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  context.after(() => server.close());

  const address = server.address();
  assert.notEqual(typeof address, "string");
  assert.ok(address);

  const bridge = new NodeNetworkBridge();
  let wake;
  const awakened = new Promise((resolve) => {
    wake = resolve;
  });
  bridge.setWakeCallback((_id, event) => {
    if (event === "readable" || event === "close") wake();
  });

  const descriptor = await bridge.connectTcp(
    "0.0.0.0:0",
    `127.0.0.1:${address.port}`,
  );
  await awakened;
  assert.equal(
    new TextDecoder().decode(bridge.socketRead(descriptor.id, 64)),
    "hello",
  );
  bridge.socketClose(descriptor.id);
});

test("Node network bridge uses node:dns", async () => {
  const bridge = new NodeNetworkBridge();
  const addresses = await bridge.resolve("localhost");
  assert.ok(addresses.length > 0);
});

test("Node network bridge names an address through node:dns", async (context) => {
  const bridge = new NodeNetworkBridge();
  context.after(() => bridge.close());
  const asked = [];
  context.mock.method(dns, "lookupService", async (address, port) => {
    asked.push([address, port]);
    // An address without a name comes back as it was written.
    return { hostname: address === "192.0.2.1" ? address : "host.example", service: "0" };
  });
  assert.equal(await bridge.reverse("192.0.2.7"), "host.example");
  assert.equal(await bridge.reverse("192.0.2.1"), undefined);
  assert.deepEqual(asked, [["192.0.2.7", 0], ["192.0.2.1", 0]]);
});

test("Node network bridge opens a socket at once and tells how it went", async (context) => {
  const received = [];
  const ended = Promise.withResolvers();
  const server = net.createServer({ allowHalfOpen: true }, (socket) => {
    socket.on("data", (chunk) => received.push(chunk));
    // The guest's end of what it sends arrives before the reply is written.
    socket.on("end", () => {
      ended.resolve();
      socket.end("reply");
    });
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  context.after(() => server.close());
  const bridge = new NodeNetworkBridge();
  context.after(() => bridge.close());
  let changed = () => {};
  bridge.setWakeCallback(() => changed());
  const until = async (predicate) => {
    while (!predicate()) await new Promise((resolve) => (changed = resolve));
  };

  const socket = bridge.openTcp(`127.0.0.1:${server.address().port}`);
  assert.equal(bridge.socketConnected(socket), undefined);
  await until(() => bridge.socketConnected(socket) !== undefined);
  assert.equal(bridge.socketConnected(socket), true);
  assert.equal(bridge.socketError(socket), undefined);

  bridge.socketWrite(socket, new TextEncoder().encode("request"));
  bridge.socketEnd(socket);
  await ended.promise;
  assert.equal(Buffer.concat(received).toString(), "request");
  // The socket still reads after its own end.
  await until(() => bridge.socketReadable(socket) > 0);
  assert.equal(new TextDecoder().decode(bridge.socketRead(socket, 64)), "reply");
  await until(() => bridge.socketRead(socket, 64) === null);

  // Left to close, the bridge forgets the socket once it has.
  bridge.socketFinish(socket);
  await until(() => bridge.socketConnected(socket) === false);
  assert.equal(bridge.socketError(socket), undefined);

  const refused = bridge.openTcp(`127.0.0.1:${await reservePort()}`);
  await until(() => bridge.socketConnected(refused) === false);
  assert.equal(bridge.socketError(refused), "ECONNREFUSED");
  // It reads as ended once it has closed.
  await until(() => bridge.socketRead(refused, 64) === null);
  bridge.socketClose(refused);
  assert.equal(bridge.socketError(refused), undefined);

  // Without a callback the bridge calls nothing.
  bridge.setWakeCallback(undefined);
  bridge.socketClose(bridge.openTcp(`127.0.0.1:${server.address().port}`));
});

test("Node network bridge exposes a synchronous WASIX TCP listener", async () => {
  const port = await reservePort();
  const bridge = new NodeNetworkBridge();
  const events = [];
  let wake;
  bridge.setWakeCallback((id, event) => {
    events.push({ id, event });
    wake?.();
  });

  const listener = bridge.listenTcp(`127.0.0.1:${port}`);
  assert.equal(bridge.listenerReadable(listener.id), false);
  const client = net.createConnection({ host: "127.0.0.1", port });
  await waitFor(() =>
    events.some(({ id, event }) => id === listener.id && event === "connection"),
  );
  assert.equal(bridge.listenerReadable(listener.id), true);

  const listenerEventCount = events.length;
  bridge.listenerRefresh(listener.id);
  await waitFor(() => events.length > listenerEventCount);
  assert.deepEqual(events.at(-1), {
    id: listener.id,
    event: "connection",
  });

  const accepted = bridge.listenerAccept(listener.id);
  assert.ok(accepted);
  assert.equal(bridge.listenerReadable(listener.id), false);
  client.write("hello");
  await waitFor(() => bridge.socketReadable(accepted.id) > 0);

  const socketReadableCount = events.filter(
    ({ id, event }) => id === accepted.id && event === "readable",
  ).length;
  bridge.socketRefresh(accepted.id);
  await waitFor(
    () =>
      events.filter(
        ({ id, event }) => id === accepted.id && event === "readable",
      ).length > socketReadableCount,
  );
  assert.equal(
    new TextDecoder().decode(bridge.socketRead(accepted.id, 64)),
    "hello",
  );

  client.destroy();
  bridge.socketClose(accepted.id);
  bridge.listenerClose(listener.id);

  function waitFor(predicate) {
    if (predicate()) return Promise.resolve();
    return new Promise((resolve) => {
      wake = () => {
        if (!predicate()) return;
        wake = undefined;
        resolve();
      };
    });
  }
});

test("Node network bridge tells whether the host bound a listener, and holds what it asked for", async () => {
  const bridge = new NodeNetworkBridge();
  const wakes = wakesOf(bridge);
  const taken = net.createServer();
  await new Promise((resolve) => taken.listen(0, "127.0.0.1", resolve));
  try {
    const refused = bridge.listenTcp(`127.0.0.1:${taken.address().port}`, 8, 1);
    assert.equal(bridge.listenerBound(refused.id), undefined);
    await wakes.until(() => bridge.listenerBound(refused.id) !== undefined);
    assert.equal(bridge.listenerBound(refused.id), null);
    assert.equal(bridge.listenerError(refused.id), "EADDRINUSE");
    bridge.listenerClose(refused.id);

    // A listener that holds one connection resets the next.
    const listener = bridge.listenTcp("127.0.0.1:0", 1, 1);
    await wakes.until(() => bridge.listenerBound(listener.id) !== undefined);
    const bound = bridge.listenerBound(listener.id);
    assert.match(bound, /^127\.0\.0\.1:\d+$/);
    assert.equal(bridge.listenerError(listener.id), undefined);
    const port = Number(bound.split(":")[1]);
    const first = net.connect(port, "127.0.0.1");
    await wakes.until(() => bridge.listenerReadable(listener.id));
    const second = net.connect(port, "127.0.0.1");
    const [error] = await once(second, "error");
    assert.equal(error.code, "ECONNRESET");

    // A socket that is reset tells its peer.
    const accepted = bridge.listenerAccept(listener.id);
    assert.equal(accepted.local, bound);
    assert.equal(accepted.peer, `127.0.0.1:${first.localPort}`);
    const reset = once(first, "error");
    bridge.socketReset(accepted.id);
    assert.equal((await reset)[0].code, "ECONNRESET");

    // A connection that closed while it waited is handed over with the
    // addresses it had.
    const gone = net.connect(port, "127.0.0.1");
    await wakes.until(() => bridge.listenerReadable(listener.id));
    const from = `127.0.0.1:${gone.localPort}`;
    gone.resetAndDestroy();
    // Long enough for the listener's socket to hear of it.
    await new Promise((resolve) => setTimeout(resolve, 50));
    const closed = bridge.listenerAccept(listener.id);
    assert.deepEqual([closed.local, closed.peer], [bound, from]);
    while (bridge.socketConnected(closed.id) !== false) {
      await new Promise((resolve) => setTimeout(resolve, 10));
    }

    // What a sandbox holds closes together, and the host has its addresses back.
    const other = bridge.listenTcp("127.0.0.1:0", 1, 2);
    await wakes.until(() => bridge.listenerBound(other.id) !== undefined);
    bridge.closeGroup(1);
    assert.equal(bridge.listenerBound(listener.id), null);
    assert.equal(typeof bridge.listenerBound(other.id), "string");
    const again = net.createServer();
    await new Promise((resolve, reject) => {
      again.once("error", reject);
      again.listen(port, "127.0.0.1", resolve);
    });
    await new Promise((resolve) => again.close(resolve));
  } finally {
    bridge.close();
    await new Promise((resolve) => taken.close(resolve));
  }
});

test("Node network bridge carries datagrams through a UDP socket", async () => {
  const bridge = new NodeNetworkBridge();
  const wakes = wakesOf(bridge);
  const peer = dgram.createSocket("udp4");
  await new Promise((resolve) => peer.bind(0, "127.0.0.1", resolve));
  const peerAddress = `127.0.0.1:${peer.address().port}`;
  try {
    const refused = bridge.bindUdp(peerAddress, 1);
    await wakes.until(() => bridge.datagramBound(refused) !== undefined);
    assert.equal(bridge.datagramBound(refused), null);
    assert.equal(bridge.datagramError(refused), "EADDRINUSE");
    bridge.datagramClose(refused);

    const socket = bridge.bindUdp("127.0.0.1:0", 1);
    await wakes.until(() => bridge.datagramBound(socket) !== undefined);
    const bound = bridge.datagramBound(socket);
    const port = Number(bound.split(":")[1]);
    assert.equal(bridge.datagramReceive(socket), undefined);
    peer.send("to the guest", port, "127.0.0.1");
    await wakes.until(() => {
      const received = bridge.datagramReceive(socket);
      if (!received) return false;
      assert.equal(Buffer.from(received[0]).toString(), "to the guest");
      assert.equal(received[1], peerAddress);
      return true;
    });

    // What is sent leaves, even when the socket closes right after.
    const received = once(peer, "message");
    bridge.datagramSend(socket, new TextEncoder().encode("to the host"), peerAddress);
    bridge.closeGroup(1);
    const [message, from] = await received;
    assert.equal(message.toString(), "to the host");
    assert.equal(from.port, port);
    assert.equal(bridge.datagramBound(socket), null);
  } finally {
    bridge.close();
    await new Promise((resolve) => peer.close(resolve));
  }
});

test("Node network bridge close releases listeners and accepted sockets", async () => {
  const port = await reservePort();
  const bridge = new NodeNetworkBridge();
  let wake;
  bridge.setWakeCallback((_id, event) => {
    if (event === "writable" || event === "connection") wake?.();
  });

  bridge.listenTcp(`127.0.0.1:${port}`);
  await waitForWake();
  const client = net.createConnection({ host: "127.0.0.1", port });
  await waitForWake();

  bridge.close();
  await new Promise((resolve) => client.once("close", resolve));

  const replacement = net.createServer();
  await new Promise((resolve, reject) => {
    replacement.once("error", reject);
    replacement.listen(port, "127.0.0.1", resolve);
  });
  await new Promise((resolve, reject) =>
    replacement.close((error) => (error ? reject(error) : resolve())),
  );

  function waitForWake() {
    return new Promise((resolve) => {
      wake = () => {
        wake = undefined;
        resolve();
      };
    });
  }
});

test("global Node network hooks route colliding descriptors by bridge ID", async () => {
  const firstPort = await reservePort();
  const secondPort = await reservePort();
  const first = new NodeNetworkBridge();
  const second = new NodeNetworkBridge();
  assert.notEqual(first.id, second.id);
  assert.equal(nodeNetworkBridge(first.id), first);
  assert.equal(nodeNetworkBridge(second.id), second);
  installNodeNetworkGlobals();

  const firstReady = bridgeEvent(first, "writable");
  const secondReady = bridgeEvent(second, "writable");
  const firstListener = globalThis.__wasmerHostListenTcp(
    first.id,
    `127.0.0.1:${firstPort}`,
  );
  const secondListener = globalThis.__wasmerHostListenTcp(
    second.id,
    `127.0.0.1:${secondPort}`,
  );
  assert.equal(firstListener.id, secondListener.id);
  await Promise.all([firstReady, secondReady]);

  globalThis.__wasmerHostListenerClose(first.id, firstListener.id);
  const rebound = net.createServer();
  await new Promise((resolve, reject) => {
    rebound.once("error", reject);
    rebound.listen(firstPort, "127.0.0.1", resolve);
  });

  const secondClient = net.createConnection({
    host: "127.0.0.1",
    port: secondPort,
  });
  await new Promise((resolve, reject) => {
    secondClient.once("connect", resolve);
    secondClient.once("error", reject);
  });

  secondClient.destroy();
  await new Promise((resolve, reject) =>
    rebound.close((error) => (error ? reject(error) : resolve())),
  );
  second.close();
  first.close();
  assert.throws(() => nodeNetworkBridge(first.id), /unknown or closed/);
});

function bridgeEvent(bridge, expected) {
  return new Promise((resolve) => {
    bridge.setWakeCallback((_id, event) => {
      if (event === expected) resolve();
    });
  });
}

/** Waits for what the bridge's wakes tell of. */
function wakesOf(bridge) {
  let woken;
  bridge.setWakeCallback(() => woken?.());
  return {
    async until(predicate) {
      while (!predicate()) await new Promise((resolve) => (woken = resolve));
    },
  };
}

function once(emitter, event) {
  return new Promise((resolve) => emitter.once(event, (...given) => resolve(given)));
}

async function reservePort() {
  const server = net.createServer();
  await new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", resolve);
  });
  const address = server.address();
  assert(address && typeof address !== "string");
  await new Promise((resolve, reject) =>
    server.close((error) => (error ? reject(error) : resolve())),
  );
  return address.port;
}

import assert from "node:assert/strict";
import dgram from "node:dgram";
import dns from "node:dns/promises";
import { readFile } from "node:fs/promises";
import http from "node:http";
import net from "node:net";
import test from "node:test";
import zlib from "node:zlib";

import { NetworkFunctions } from "../dist/network-functions.js";
import { Wasmer, WasmerError, host, offline, policy, routes } from "../dist/node.js";
import init from "../pkg/wasmer_sdk_js.js";

// A guest that asks the sandbox's DNS server for `api.local`, posts `hello` to
// `http://api.local/echo?x=1` at the address it is answered with, and prints
// the response. It exits with the DNS answer's code, or with the errno of the
// call that failed.
const GUEST = new URL("../../native/tests/fixtures/http-post.wasm", import.meta.url);
// A guest that reads an address from its input (a port in network order and an
// IPv4 address: six bytes), listens on it, prints the port its listener has
// (two bytes), and sends back what each connection sends, one connection after
// another. It exits with the errno of the call that failed.
const TCP_ECHO = new URL("../../native/tests/fixtures/tcp-echo.wasm", import.meta.url);
// The same over UDP: each datagram goes back to its sender.
const UDP_ECHO = new URL("../../native/tests/fixtures/udp-echo.wasm", import.meta.url);
// A guest that listens as `TCP_ECHO` does and is an HTTP server: it answers each
// request with 200, the header `X-Guest: http-echo` and the request as the body,
// its head and then its body, which it ends by closing the connection.
const HTTP_ECHO = new URL("../../native/tests/fixtures/http-echo.wasm", import.meta.url);
// An address no host has (RFC 5737), which a test's `node:dns` answers with.
const ELSEWHERE = "192.0.2.7";
const DNS_NAME_ERROR = 3;
const DNS_REFUSED = 5;
const EPERM = 1;
const ECONNRESET = 104;
const ENETUNREACH = 101;
const ECONNREFUSED = 111;
const EADDRINUSE = 98;

test("each function wraps the network it is given", () => {
  const inner = host();
  const decided = policy(inner, { allow: ["pypi.org:443"], deny: ["private"] });
  const routed = routes(decided, { "api.local": "http://127.0.0.1:8000" });
  const asked = policy(routed, () => true, { timeoutMs: 500, sniff: { 8443: "tls" } });
  const answered = routes(asked, {
    "api.local": () => new Response(),
    "mirror.local": new URL("http://127.0.0.1:8000"),
  });
  for (const network of [inner, offline(), decided, routed, asked, answered]) {
    assert.equal(typeof network, "object");
    assert.ok(Object.isFrozen(network));
  }
  // A network that was wrapped is unchanged, so it can be wrapped again.
  assert.notEqual(decided, inner);
  assert.notEqual(policy(inner, { deny: [] }), decided);
});

test("a network is made by a function, and a list is not a string", () => {
  const invalid = (work, message) =>
    assert.throws(work, (error) => {
      assert.ok(WasmerError.is(error, "INVALID_ARGUMENT"), String(error));
      assert.match(error.message, message);
      return true;
    });
  invalid(() => policy("host", { allow: [] }), /`policy` wraps a network/);
  invalid(() => policy({ exit: "host", layers: [] }, {}), /`policy` wraps a network/);
  invalid(() => policy(host(), ["example.com"]), /`policy` takes lists/);
  invalid(() => policy(host(), { allow: "example.com" }), /`allow` is a list of patterns/);
  invalid(() => policy(host(), { deny: [443] }), /`deny` is a list of patterns/);
  invalid(() => policy(host(), { alow: [] }), /no `alow`/);
  invalid(() => routes({ "api.local": "http://127.0.0.1" }, host()), /`routes` wraps a network/);
  invalid(() => routes(host(), ["api.local"]), /`routes` takes a map of hosts/);
  invalid(
    () => routes(host(), { "api.local": 8000 }),
    /the route for `api.local` is a URL or a function/,
  );

  invalid(() => policy(host(), { connect: true }), /`connect` is a function/);
  invalid(() => policy(host(), { resolve: ["10.0.0.5"] }), /`resolve` is a function/);
  invalid(() => policy(host(), {}, { timeout: 2 }), /no `timeout`/);
  invalid(() => policy(host(), {}, 2000), /a policy's options are an object/);
  for (const timeoutMs of [0, -1, Infinity, "2000"]) {
    invalid(() => policy(host(), {}, { timeoutMs }), /`timeoutMs` is a number of milliseconds/);
  }
  invalid(() => policy(host(), {}, { sniff: ["tls"] }), /`sniff` maps ports/);
  invalid(() => policy(host(), {}, { sniff: true }), /`sniff` maps ports/);
  invalid(() => policy(host(), {}, { sniff: { 443: "quic" } }), /`sniff` maps ports/);
  invalid(() => policy(host(), {}, { sniff: { 0: "tls" } }), /a port between 1 and 65535, not 0/);
  invalid(() => policy(host(), {}, { sniff: { web: "http" } }), /a port between 1 and 65535/);
});

test("a network that cannot be built fails create", async () => {
  const client = new Wasmer({ cache: false });
  try {
    const refused = (network, message) =>
      assert.rejects(client.sandboxes.create({ network }), (error) => {
        assert.ok(WasmerError.is(error, "INVALID_ARGUMENT"), String(error));
        assert.match(error.message, message);
        return true;
      });
    await refused("host", /`network` describes a network/);
    await refused({ exit: "host", layers: [] }, /`network` describes a network/);
    await refused(
      policy(host(), { allow: ["example.org:http"] }),
      /`example.org:http` is not a pattern/,
    );
    await refused(
      routes(host(), { "api.local": "ftp://files.example" }),
      /`ftp:\/\/files.example` is not a URL to route `api.local` to/,
    );
    await refused(
      routes(offline(), { "10.0.0.1": "http://127.0.0.1:8000" }),
      /`10.0.0.1` is not a route's host/,
    );
    await assert.rejects(client.sandboxes.create({ network: { mode: "http" } }), {
      code: "CAPABILITY_UNAVAILABLE",
    });
  } finally {
    await client.close();
  }
});

test("every network creates a sandbox", async () => {
  const client = new Wasmer({ cache: false });
  try {
    for (const network of [
      undefined,
      offline(),
      host(),
      policy(offline(), { deny: ["private"] }),
      policy(host(), { allow: ["pypi.org:443", "*.pythonhosted.org"], deny: ["private"] }),
      routes(policy(host(), { deny: ["private"] }), {
        "deb.debian.org": "https://mirror.example",
        "*.local:8080": "http://127.0.0.1:8000",
      }),
      policy(host(), () => true),
      policy(offline(), { allow: [], resolve: () => false, connect: () => false }, { sniff: false }),
      routes(policy(host(), { resolve: () => true }, { timeoutMs: 250 }), {
        "api.local": () => new Response("made"),
        "*.local:8080": new URL("http://127.0.0.1:8000"),
      }),
      // The networks there were before the functions.
      { mode: "disabled" },
      { mode: "host" },
    ]) {
      const sandbox = await client.sandboxes.create({ network });
      await sandbox.close();
    }
  } finally {
    await client.close();
  }
});

test("host() carries a guest's connection and its DNS question through Node", async (t) => {
  const seen = [];
  const server = await mirror(seen);
  const asked = answerNames(t, { "api.local": [ELSEWHERE] });
  const connected = connectTo(t, server.port);
  try {
    const [printed, code] = await post(host());
    assert.equal(code, 0, printed);
    assert.ok(printed.startsWith("HTTP/1.1 200 OK\r\n"), printed);
    assert.match(printed, /\r\nx-mirror: yes\r\n/i);
    assert.ok(printed.endsWith("\r\n\r\nstored"), printed);
    assert.deepEqual(seen, [["/echo?x=1", "api.local", "hello"]]);
    // The name went to `node:dns`, and the connection to `node:net` at the
    // address it answered and the port the guest asked for.
    assert.deepEqual(asked, ["api.local"]);
    assert.deepEqual(connected, [`${ELSEWHERE}:80`]);
  } finally {
    await server.close();
  }
});

test("host() gives the guest a response larger than what is held on the way", async (t) => {
  // More than the bridge holds before it pauses the socket, and than the
  // connection between the guest and the main thread holds.
  const body = Buffer.alloc(3 * 1024 * 1024);
  for (let index = 0; index < body.length; index++) body[index] = 97 + (index % 23);
  const server = http.createServer((request, response) => {
    request.resume();
    request.on("end", () => response.end(body));
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  answerNames(t, { "api.local": [ELSEWHERE] });
  connectTo(t, server.address().port);
  try {
    const [printed, code] = await post(host());
    assert.equal(code, 0);
    const received = printed.slice(printed.indexOf("\r\n\r\n") + 4);
    assert.equal(received.length, body.length);
    assert.ok(received === body.toString(), "the response's body arrived as it was sent");
  } finally {
    await new Promise((resolve) => server.close(resolve));
  }
});

test("host() gives the guest the error of a connection Node could not make", async (t) => {
  answerNames(t, { "api.local": [ELSEWHERE] });
  const connected = connectTo(t, await closedPort());
  const [printed, code] = await post(host());
  assert.equal(code, ECONNREFUSED, printed);
  assert.deepEqual(connected, [`${ELSEWHERE}:80`]);
});

test("host() answers a name the host does not know as unknown", async (t) => {
  const asked = answerNames(t, {});
  const connected = connectTo(t, 0);
  const [printed, code] = await post(host());
  assert.equal(code, DNS_NAME_ERROR, printed);
  assert.deepEqual(asked, ["api.local"]);
  assert.deepEqual(connected, []);
});

test("offline() reaches neither Node's resolver nor its sockets", async (t) => {
  const asked = answerNames(t, { "api.local": [ELSEWHERE] });
  const connected = connectTo(t, 0);
  const [printed, code] = await post(offline());
  // There is no DNS server to send the question to.
  assert.equal(code, ENETUNREACH, printed);
  assert.deepEqual(asked, []);
  assert.deepEqual(connected, []);
});

test("a policy's lists decide the name and the connection before Node sees them", async (t) => {
  const seen = [];
  const server = await mirror(seen);
  const asked = answerNames(t, { "api.local": [ELSEWHERE] });
  const connected = connectTo(t, server.port);
  try {
    // A denied name is not asked.
    let [printed, code] = await post(policy(host(), { deny: ["api.local"] }));
    assert.equal(code, DNS_REFUSED, printed);
    assert.deepEqual(asked, []);

    // A name that no `allow` pattern matches is not asked either.
    [printed, code] = await post(policy(host(), { allow: ["example.org"] }));
    assert.equal(code, DNS_REFUSED, printed);
    assert.deepEqual(asked, []);

    // An allowed name is asked, and its address stays refused on another port.
    [printed, code] = await post(policy(host(), { allow: ["api.local:443"] }));
    assert.equal(code, EPERM, printed);
    assert.deepEqual(asked, ["api.local"]);
    assert.deepEqual(connected, []);

    // A denied address stays refused when an allowed name resolves to it.
    [printed, code] = await post(
      policy(host(), { allow: ["api.local"], deny: [`${ELSEWHERE}/32`] }),
    );
    assert.equal(code, EPERM, printed);
    assert.deepEqual(connected, []);
    assert.deepEqual(seen, []);

    [printed, code] = await post(policy(host(), { allow: ["api.local:80"], deny: ["private"] }));
    assert.equal(code, 0, printed);
    assert.ok(printed.endsWith("\r\n\r\nstored"), printed);
    assert.deepEqual(connected, [`${ELSEWHERE}:80`]);
    assert.deepEqual(seen, [["/echo?x=1", "api.local", "hello"]]);
  } finally {
    await server.close();
  }
});

test("a string route sends the request on from the host", async (t) => {
  const seen = [];
  const server = await mirror(seen);
  const asked = answerNames(t, {});
  const connected = connectTo(t, 0);
  try {
    const target = `127.0.0.1:${server.port}`;
    // The route is all there is to reach, and the guest's sockets reach nothing.
    let [printed, code] = await post(routes(offline(), { "api.local": `http://${target}/base` }));
    assert.equal(code, 0, printed);
    assert.ok(printed.startsWith("HTTP/1.1 200 OK\r\n"), printed);
    assert.match(printed, /\r\nx-mirror: yes\r\n/);
    assert.ok(printed.endsWith("\r\n\r\nstored"), printed);
    assert.deepEqual(seen, [["/base/echo?x=1", target, "hello"]]);

    // The policy admits the routed name and nothing else: the route reaches
    // what the guest cannot.
    seen.length = 0;
    [printed, code] = await post(
      policy(routes(host(), { "api.local": `http://${target}/base` }), {
        allow: ["api.local:80"],
      }),
    );
    assert.equal(code, 0, printed);
    assert.ok(printed.endsWith("\r\n\r\nstored"), printed);
    assert.deepEqual(seen, [["/base/echo?x=1", target, "hello"]]);

    // A policy around the route that does not admit the name refuses it.
    [printed, code] = await post(
      policy(routes(host(), { "api.local": `http://${target}/base` }), { allow: [] }),
    );
    assert.equal(code, DNS_REFUSED, printed);

    // The route answered the name and the connection: Node's resolver and its
    // sockets saw neither.
    assert.deepEqual(asked, []);
    assert.deepEqual(connected, []);
  } finally {
    await server.close();
  }
});

test("a string route gives the guest the body `fetch` decoded, whole", async () => {
  // Longer than its gzip: a body cut at the upstream's length is short.
  const text = "a line the upstream compresses\n".repeat(6);
  let answer = { coding: "gzip", body: zlib.gzipSync(text) };
  const server = http.createServer((request, response) => {
    request.resume();
    request.on("end", () => {
      response.writeHead(200, {
        "content-encoding": answer.coding,
        "content-length": String(answer.body.length),
        "content-type": "text/plain",
      });
      response.end(answer.body);
    });
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  try {
    const network = routes(offline(), { "api.local": `http://127.0.0.1:${server.address().port}` });
    let [printed, code] = await post(network);
    assert.equal(code, 0, printed);
    assert.ok(printed.startsWith("HTTP/1.1 200 OK\r\n"), printed);
    assert.ok(printed.includes(text), printed);
    // What the upstream said of the encoded body is not true of this one.
    assert.doesNotMatch(printed, /\r\ncontent-encoding:/i);
    assert.doesNotMatch(printed, new RegExp(`\r\ncontent-length: ${answer.body.length}\r\n`, "i"));
    assert.match(printed, /\r\ncontent-type: text\/plain\r\n/i);

    // A coding `fetch` does not know: the body comes as the upstream sent it,
    // and what the upstream said of it stays true.
    answer = { coding: "x-unknown", body: Buffer.from("as it was sent") };
    [printed, code] = await post(network);
    assert.equal(code, 0, printed);
    assert.match(printed, /\r\ncontent-encoding: x-unknown\r\n/i);
    assert.match(printed, /\r\ncontent-length: 14\r\n/i);
    assert.ok(printed.endsWith("\r\n\r\nas it was sent"), printed);
  } finally {
    await new Promise((resolve) => server.close(resolve));
  }
});

test("closing a sandbox closes the connections Node holds for it", async (t) => {
  const sockets = [];
  const silent = net.createServer((socket) => {
    // Takes the request and never answers.
    sockets.push(socket);
    socket.resume();
    socket.on("error", () => {});
  });
  await new Promise((resolve) => silent.listen(0, "127.0.0.1", resolve));
  answerNames(t, { "api.local": [ELSEWHERE] });
  connectTo(t, silent.address().port);
  const client = new Wasmer({ cache: false });
  try {
    const guest = await guestPackage(client);
    const sandbox = await client.sandboxes.create({ packages: [guest], network: host() });
    const running = await sandbox.command(guest).spawn();
    await until(() => sockets.length === 1);
    const closed = new Promise((resolve) => sockets[0].once("close", resolve));
    await sandbox.close();
    await closed;
    await running.wait().catch(() => {});
  } finally {
    await client.close();
    await new Promise((resolve) => silent.close(resolve));
  }
});

test("a policy's `resolve` decides the questions its lists leave open", async (t) => {
  const seen = [];
  const server = await mirror(seen);
  const asked = answerNames(t, { "api.local": [ELSEWHERE] });
  const connected = connectTo(t, server.port);
  const questions = [];
  const resolve = (word) => (question) => {
    questions.push(question);
    return word;
  };
  try {
    // A list of addresses is the answer, and Node's resolver is not asked.
    let [printed, code] = await post(policy(host(), { resolve: resolve(["192.0.2.9"]) }));
    assert.equal(code, 0, printed);
    assert.deepEqual(questions, [{ name: "api.local" }]);
    assert.deepEqual(asked, []);
    assert.deepEqual(connected, ["192.0.2.9:80"]);

    // `true` and nothing pass the question on, also as a promise.
    for (const word of [true, undefined, Promise.resolve(true)]) {
      asked.length = 0;
      [printed, code] = await post(policy(host(), { resolve: resolve(word) }));
      assert.equal(code, 0, printed);
      assert.deepEqual(asked, ["api.local"]);
    }

    // `false` refuses it.
    asked.length = 0;
    [printed, code] = await post(policy(host(), { resolve: resolve(Promise.resolve(false)) }));
    assert.equal(code, DNS_REFUSED, printed);
    assert.deepEqual(asked, []);

    // Under an `allow` list, the function decides what the list does not
    // match, and a name it lets through admits the name's addresses.
    [printed, code] = await post(
      policy(host(), { allow: ["example.org"], resolve: resolve(["192.0.2.9"]) }),
    );
    assert.equal(code, 0, printed);

    // The lists decide first: the function is not asked what they decide.
    questions.length = 0;
    [printed, code] = await post(policy(host(), { deny: ["api.local"], resolve: resolve(true) }));
    assert.equal(code, DNS_REFUSED, printed);
    [printed, code] = await post(policy(host(), { allow: ["api.local"], resolve: resolve(false) }));
    assert.equal(code, 0, printed);
    assert.deepEqual(questions, []);
  } finally {
    await server.close();
  }
});

test("a policy's `connect` is told the connection and decides where it goes", async (t) => {
  const seen = [];
  const server = await mirror(seen);
  answerNames(t, { "api.local": [ELSEWHERE] });
  const connected = connectTo(t, server.port);
  const connections = [];
  const connect = (word) => (connection) => {
    connections.push(connection);
    return word;
  };
  const elsewhere = { transport: "tcp", address: ELSEWHERE, port: 80, name: "api.local" };
  try {
    // A function alone is `connect`. Port 80 is sniffed, so the name is the
    // `Host` the guest wrote.
    let [printed, code] = await post(policy(host(), connect(true)));
    assert.equal(code, 0, printed);
    assert.deepEqual(connections, [{ ...elsewhere, nameSource: "http" }]);
    assert.deepEqual(connected, [`${ELSEWHERE}:80`]);

    // A sniffed connection was open for the guest, so a refusal resets it.
    [printed, code] = await post(policy(host(), connect(Promise.resolve(false))));
    assert.equal(code, ECONNRESET, printed);

    // Without sniffing, the name is the one the guest resolved the address
    // from, and a refusal is the guest's `connect` failing.
    connections.length = 0;
    connected.length = 0;
    [printed, code] = await post(policy(host(), { connect: connect(false) }, { sniff: false }));
    assert.equal(code, EPERM, printed);
    assert.deepEqual(connections, [{ ...elsewhere, nameSource: "dns" }]);
    assert.deepEqual(connected, []);

    // The connection goes where the function says, and the guest is not told.
    [printed, code] = await post(
      policy(host(), connect({ host: "192.0.2.44", port: 8080 }), { sniff: false }),
    );
    assert.equal(code, 0, printed);
    assert.deepEqual(connected, ["192.0.2.44:8080"]);
    connected.length = 0;
    [printed, code] = await post(policy(host(), connect({ port: 8081 }), { sniff: false }));
    assert.equal(code, 0, printed);
    assert.deepEqual(connected, [`${ELSEWHERE}:8081`]);

    // What a list decides is not the function's.
    connections.length = 0;
    [printed, code] = await post(
      policy(host(), { allow: ["api.local:80"], connect: connect(false) }),
    );
    assert.equal(code, 0, printed);
    [printed, code] = await post(
      policy(host(), { deny: [`${ELSEWHERE}/32`], connect: connect(true) }, { sniff: false }),
    );
    assert.equal(code, EPERM, printed);
    assert.deepEqual(connections, []);
  } finally {
    await server.close();
  }
});

test("a policy's function that fails, answers something else or takes too long refuses", async (t) => {
  answerNames(t, { "api.local": [ELSEWHERE] });
  const connected = connectTo(t, 0);
  const logged = t.mock.method(console, "error", () => {});
  const failures = () => loggedSince(logged);
  const refuses = async (network, code, message, error) => {
    const [printed, exited] = await post(network);
    assert.equal(exited, code, printed);
    const [failure, ...more] = failures();
    assert.deepEqual(more, []);
    assert.equal(failure[0], message);
    assert.match(String(failure[1]), error);
  };
  const failed = "a policy's `resolve` function failed";
  const thrown = () => {
    throw new Error("no such tenant");
  };
  await refuses(policy(host(), { resolve: thrown }), DNS_REFUSED, failed, /no such tenant/);
  await refuses(
    policy(host(), { resolve: () => Promise.reject(new Error("later")) }),
    DNS_REFUSED,
    failed,
    /later/,
  );
  await refuses(
    policy(host(), { resolve: () => "10.0.0.5" }),
    DNS_REFUSED,
    failed,
    /TypeError: `resolve` returns true, false, nothing or a list of IP addresses, not "10.0.0.5"/,
  );
  await refuses(
    policy(host(), { resolve: () => ["db.internal"] }),
    DNS_REFUSED,
    "a policy's `resolve` function answered with what is not a list of IP addresses:",
    /db.internal/,
  );
  const connectFailed = "a policy's `connect` function failed";
  for (const [word, error] of [
    [1, /TypeError: `connect` returns true, false, nothing or where to connect instead/],
    [{ host: "proxy.internal", via: "tls" }, /TypeError: `connect` returns/],
    [{ host: 10 }, /TypeError: `host` is a name or an IP address, not 10/],
    [{ port: 70_000 }, /RangeError: `port` is a port from 1 to 65535, not 70000/],
  ]) {
    await refuses(policy(host(), () => word, { sniff: false }), EPERM, connectFailed, error);
  }

  // A function that never answers refuses when its time is up, and that is
  // no failure of the function's.
  const began = Date.now();
  let [printed, code] = await post(
    policy(host(), { resolve: () => new Promise(() => {}) }, { timeoutMs: 300 }),
  );
  assert.equal(code, DNS_REFUSED, printed);
  assert.ok(Date.now() - began < 9_000, "the policy waited for its own timeout");
  [printed, code] = await post(
    policy(host(), () => new Promise(() => {}), { timeoutMs: 300, sniff: false }),
  );
  assert.equal(code, EPERM, printed);
  assert.deepEqual(failures(), []);
  assert.deepEqual(connected, []);
});

test("a function route is given the request and its response goes to the guest", async (t) => {
  const asked = answerNames(t, {});
  const connected = connectTo(t, 0);
  const requests = [];
  const handler = async (request) => {
    requests.push([request.method, request.url, [...request.headers], await request.text()]);
    return new Response("made", {
      status: 201,
      headers: [["x-route", "yes"], ["set-cookie", "a=1"], ["set-cookie", "b=2"], ["content-length", "4"]],
    });
  };
  let [printed, code] = await post(routes(offline(), { "api.local": handler }));
  assert.equal(code, 0, printed);
  assert.ok(printed.startsWith("HTTP/1.1 201 Created\r\n"), printed);
  assert.match(printed, /\r\nx-route: yes\r\n/);
  assert.match(printed, /\r\nset-cookie: a=1\r\n(.*\r\n)*set-cookie: b=2\r\n/);
  assert.match(printed, /\r\ncontent-length: 4\r\n/);
  assert.ok(printed.endsWith("\r\n\r\nmade"), printed);
  // The request is the guest's, without the headers about its connection.
  assert.deepEqual(requests, [
    ["POST", "http://api.local/echo?x=1", [["content-length", "5"], ["host", "api.local"]], "hello"],
  ]);

  // A response without a length is sent as its stream gives it.
  [printed, code] = await post(
    routes(offline(), { "api.local": () => Response.json({ ok: true }, { status: 202 }) }),
  );
  assert.equal(code, 0, printed);
  assert.ok(printed.startsWith("HTTP/1.1 202 Accepted\r\n"), printed);
  assert.match(printed, /\r\ncontent-type: application\/json\r\n/);
  assert.equal(bodyOf(printed), '{"ok":true}');

  // A response has no body to send.
  [printed, code] = await post(
    routes(offline(), { "api.local": () => new Response(null, { status: 204 }) }),
  );
  assert.equal(code, 0, printed);
  assert.ok(printed.startsWith("HTTP/1.1 204 No Content\r\n"), printed);
  assert.equal(bodyOf(printed), "");

  // A policy around the route decides whether the guest reaches it.
  [printed, code] = await post(
    policy(routes(offline(), { "api.local": handler }), { resolve: () => false }),
  );
  assert.equal(code, DNS_REFUSED, printed);
  assert.equal(requests.length, 1);

  // The route answered the name and the connection.
  assert.deepEqual(asked, []);
  assert.deepEqual(connected, []);
});

test("a function route's response reaches the guest before its body ends", async () => {
  // The body gives eleven bytes in two pieces and never ends. The guest has
  // its response when it has read the eleven bytes the response announced.
  let cancelled;
  const told = new Promise((resolve) => (cancelled = resolve));
  let signal;
  const handler = (request) => {
    signal = request.signal;
    const body = new ReadableStream({
      async start(controller) {
        controller.enqueue(new TextEncoder().encode("first"));
        await new Promise((resolve) => setTimeout(resolve, 20));
        controller.enqueue(new TextEncoder().encode("second"));
      },
      cancel: () => cancelled(),
    });
    return new Response(body, { headers: { "content-length": "11" } });
  };
  const [printed, code] = await post(routes(offline(), { "api.local": handler }));
  assert.equal(code, 0, printed);
  assert.ok(printed.endsWith("\r\n\r\nfirstsecond"), printed);
  // The guest closed its connection, so the rest of the body has no reader.
  await told;
  assert.ok(signal.aborted);

  // A body in pieces without a length arrives whole.
  const pieces = ["one ", "two ", "three"];
  const streamed = () =>
    new Response(
      new ReadableStream({
        pull(controller) {
          const piece = pieces.shift();
          if (piece === undefined) controller.close();
          else controller.enqueue(new TextEncoder().encode(piece));
        },
      }),
    );
  const [chunked, exited] = await post(routes(offline(), { "api.local": streamed }));
  assert.equal(exited, 0, chunked);
  assert.match(chunked, /\r\ntransfer-encoding: chunked\r\n/);
  assert.equal(bodyOf(chunked), "one two three");
});

test("a response a function route fetched is given as `fetch` decoded it", async () => {
  const upstream = http.createServer((request, response) => {
    const body = zlib.gzipSync("unpacked ".repeat(100));
    response.writeHead(200, {
      "content-encoding": "gzip",
      "content-length": String(body.length),
      "x-upstream": request.headers["x-token"] ?? "none",
    });
    response.end(body);
  });
  await new Promise((resolve) => upstream.listen(0, "127.0.0.1", resolve));
  try {
    // The secret stays with the function: the guest never holds it.
    const handler = (request) =>
      fetch(`http://127.0.0.1:${upstream.address().port}${new URL(request.url).pathname}`, {
        headers: { "x-token": "secret" },
        signal: request.signal,
      });
    const [printed, code] = await post(routes(offline(), { "api.local": handler }));
    assert.equal(code, 0, printed);
    assert.match(printed, /\r\nx-upstream: secret\r\n/);
    assert.doesNotMatch(printed, /content-encoding/i);
    assert.equal(bodyOf(printed), "unpacked ".repeat(100));
  } finally {
    await new Promise((resolve) => upstream.close(resolve));
  }
});

test("a function route that fails answers 500", async (t) => {
  const logged = t.mock.method(console, "error", () => {});
  const failures = () => loggedSince(logged);
  const failed = "the route for `api.local` failed";
  for (const [handler, error] of [
    [() => { throw new Error("no such tenant"); }, /no such tenant/],
    [() => Promise.reject(new Error("later")), /later/],
    [() => ({ status: 200 }), /TypeError: a route's function returns a `Response`, not \{"status":200\}/],
    [() => Response.error(), /TypeError: .* this one is of the type "error"/],
  ]) {
    const [printed, code] = await post(routes(offline(), { "api.local": handler }));
    assert.equal(code, 0, printed);
    assert.ok(printed.startsWith("HTTP/1.1 500 Internal Server Error\r\n"), printed);
    const logs = failures();
    assert.equal(logs.length, 1);
    assert.equal(logs[0][0], failed);
    assert.match(String(logs[0][1]), error);
  }

  // A body that fails after its start cannot be taken for a whole one: the
  // guest's connection is reset.
  const broken = () =>
    new Response(
      new ReadableStream({
        start: (controller) => controller.enqueue(new TextEncoder().encode("half")),
        pull: (controller) => controller.error(new Error("the source went away")),
      }),
    );
  const [printed, code] = await post(routes(offline(), { "api.local": broken }));
  assert.equal(code, ECONNRESET, printed);
  const [failure] = failures();
  assert.equal(failure[0], "the body that the route for `api.local` answered with failed");
  assert.match(String(failure[1]), /the source went away/);
});

test("closing a sandbox drops the calls that wait and keeps nothing of them", async () => {
  const client = new Wasmer({ cache: false });
  try {
    await client.ready();
    const wasm = await init();
    // What the core holds of JavaScript on this thread: functions, and the
    // sandboxes' own objects for their networks' functions.
    const held = () => {
      let count = 0;
      for (let index = 0; index < wasm.__wbindgen_externrefs.length; index++) {
        const value = wasm.__wbindgen_externrefs.get(index);
        if (typeof value === "function" || value instanceof NetworkFunctions) count++;
      }
      return count;
    };
    const guest = await guestPackage(client);
    const before = held();
    const never = new Promise(() => {});

    // A network of lists and string routes has nothing to call on this thread:
    // the core is given no function and no object for it.
    const listed = await client.sandboxes.create({
      packages: [guest],
      network: policy(routes(offline(), { "api.local": "http://127.0.0.1:9" }), {
        allow: ["api.local"],
      }),
    });
    assert.equal(held(), before);
    await listed.close();
    for (const [network, waits] of [
      [(called) => routes(offline(), { "api.local": called }), "request"],
      [(called) => policy(offline(), { resolve: called }), "question"],
      [(called) => policy(routes(offline(), { "api.local": () => never }), called), "connection"],
    ]) {
      let asked;
      const called = new Promise((resolve) => (asked = resolve));
      const sandbox = await client.sandboxes.create({
        packages: [guest],
        network: network((about) => (asked(about), never)),
      });
      const running = await sandbox.command(guest).spawn();
      const about = await called;
      assert.ok(held() > before, `the ${waits} waits for its function`);
      await sandbox.close();
      await running.wait().catch(() => {});
      // A request is told that nobody waits for its response.
      if (waits === "request") assert.ok(about.signal.aborted);
      await until(() => held() === before);
    }

    // A sandbox that was not created keeps nothing either.
    await assert.rejects(
      client.sandboxes.create({
        network: policy(offline(), { allow: ["not a pattern"], resolve: () => true }),
      }),
      { code: "INVALID_ARGUMENT" },
    );
    await until(() => held() === before);
  } finally {
    await client.close();
  }
});

test("one network's functions serve each sandbox it is given to", async () => {
  let calls = 0;
  const network = policy(
    routes(offline(), {
      "api.local": () => new Response(`call ${calls}`, { headers: { "content-length": "6" } }),
    }),
    { resolve: () => (calls++, true) },
  );
  const client = new Wasmer({ cache: false });
  try {
    const guest = await guestPackage(client);
    const sandboxes = await Promise.all(
      [1, 2].map(() => client.sandboxes.create({ packages: [guest], network })),
    );
    // One closes while the other still runs.
    const first = await sandboxes[0].command(guest).run({ timeoutMs: 30_000, check: false });
    await sandboxes[0].close();
    const second = await sandboxes[1].command(guest).run({ timeoutMs: 30_000, check: false });
    await sandboxes[1].close();
    assert.ok(first.stdout.text().endsWith("\r\n\r\ncall 1"), first.stdout.text());
    assert.ok(second.stdout.text().endsWith("\r\n\r\ncall 2"), second.stdout.text());
  } finally {
    await client.close();
  }
});

test("a published port is the sandbox's from create to close", async () => {
  const client = new Wasmer({ cache: false });
  try {
    const guest = await echoPackage(client, TCP_ECHO);
    const port = await closedPort();
    const sandbox = await client.sandboxes.create({
      packages: [guest],
      // A policy decides what leaves the sandbox, and not what is published.
      network: policy(host(), { deny: ["loopback"] }),
      publish: { [`127.0.0.1:${port}`]: "8080/tcp" },
    });
    // The host has bound the address, so no other sandbox has it.
    await assert.rejects(
      client.sandboxes.create({ network: host(), publish: { [port]: 80 } }),
      (error) => {
        assert.ok(WasmerError.is(error, "INVALID_ARGUMENT"), String(error));
        assert.equal(
          error.message,
          `cannot publish 127.0.0.1:${port} to guest port 80: the address is in use (EADDRINUSE)`,
        );
        return true;
      },
    );
    // No command listens on the guest port yet.
    await assert.rejects(echo(port, "early"), { code: "ECONNRESET" });

    const server = await listen(sandbox, guest, 8080);
    await sandbox.ports.wait(8080, { timeoutMs: 10_000 });
    assert.equal((await echo(port, "ping")).toString(), "ping");
    // More than is held on the way, both ways at once.
    const large = Buffer.alloc(2 * 1024 * 1024, "0123456789abcdef");
    assert.ok((await echo(port, large)).equals(large));
    // More connections at once than the guest's listener holds: the rest wait
    // on the host for the guest to accept.
    const many = Array.from({ length: 32 }, (_, index) => `connection ${index}`);
    const echoed = await Promise.all(many.map((sent) => echo(port, sent)));
    assert.deepEqual(echoed.map(String), many);

    // A connection that is open when the sandbox closes is closed with it.
    const open = net.connect(port, "127.0.0.1");
    open.on("error", () => {});
    open.write("held");
    await new Promise((resolve) => open.once("data", resolve));
    const closed = new Promise((resolve) => open.once("close", resolve));
    await sandbox.close();
    await closed;
    await server.wait().catch(() => {});
    // The host has the address free as soon as `close` returns.
    await listenOn(net.createServer(), port);
  } finally {
    await client.close();
  }
});

test("`ports.wait` sees a listener that is not published", async () => {
  const client = new Wasmer({ cache: false });
  try {
    const guest = await echoPackage(client, TCP_ECHO);
    for (const network of [host(), offline()]) {
      const sandbox = await client.sandboxes.create({ packages: [guest], network });
      const port = await closedPort();
      await assert.rejects(sandbox.ports.wait(port, { timeoutMs: 100 }), { code: "TIMEOUT" });
      const server = await listen(sandbox, guest, port, [127, 0, 0, 1]);
      await sandbox.ports.wait(port, { timeoutMs: 10_000 });
      // The listener is the sandbox's own: the host has none on that port.
      await assert.rejects(echo(port, "ping"), { code: "ECONNREFUSED" });
      await sandbox.close();
      await server.wait().catch(() => {});
    }
    // A sandbox without a network has no ports to wait for.
    const sandbox = await client.sandboxes.create({ packages: [guest] });
    await assert.rejects(sandbox.ports.wait(8080, { timeoutMs: 100 }), {
      code: "CAPABILITY_UNAVAILABLE",
    });
    await sandbox.close();
  } finally {
    await client.close();
  }
});

test("`autoPublish` shows the ports a guest listens on at the host", async () => {
  const client = new Wasmer({ cache: false });
  try {
    const guest = await echoPackage(client, TCP_ECHO);
    const datagrams = await echoPackage(client, UDP_ECHO);
    // On the host's loopback: every listener, or as the guest bound its own.
    for (const [autoPublish, bound] of [
      ["loopback", [0, 0, 0, 0]],
      ["same", [127, 0, 0, 1]],
    ]) {
      const sandbox = await client.sandboxes.create({
        packages: [guest, datagrams],
        network: host(),
        autoPublish,
      });
      const port = await closedPort();
      const server = await listen(sandbox, guest, port, bound);
      await sandbox.ports.wait(port, { timeoutMs: 10_000 });
      assert.equal((await echo(port, "mirrored")).toString(), "mirrored");
      // More connections at once than the guest asked its listener to hold (8)
      // wait on the host for the guest, and none is reset.
      const many = Array.from({ length: 32 }, (_, index) => `connection ${index}`);
      const echoed = await Promise.all(many.map((sent) => echo(port, sent)));
      assert.deepEqual(echoed.map(String), many);

      // A UDP socket the guest binds is shown as well, on the same port.
      const answering = await sandbox.command(datagrams).spawn({ stdin: "pipe" });
      await answering.stdin.write(address(port, bound));
      assert.equal(await boundPort(answering), port);
      const socket = dgram.createSocket("udp4");
      const answered = new Promise((resolve) =>
        socket.once("message", (message, from) => resolve([message.toString(), from.port])),
      );
      socket.send("mirrored too", port, "127.0.0.1");
      assert.deepEqual(await answered, ["mirrored too", port]);
      socket.close();

      // A program that chose a port the host has taken fails to listen, as it
      // would on the host.
      const taken = net.createServer();
      await listenOn(taken, 0, false);
      const second = await sandbox
        .command(guest)
        .run({ stdin: address(taken.address().port, bound), timeoutMs: 30_000, check: false });
      assert.equal(second.exitCode, EADDRINUSE, second.stderr.text());
      await new Promise((resolve) => taken.close(resolve));

      await sandbox.close();
      await server.wait().catch(() => {});
      await answering.wait().catch(() => {});
      await listenOn(net.createServer(), port);
    }
  } finally {
    await client.close();
  }
});

test("a published UDP port carries datagrams to the guest and back", async () => {
  const client = new Wasmer({ cache: false });
  try {
    const guest = await echoPackage(client, UDP_ECHO);
    const reserved = dgram.createSocket("udp4");
    await new Promise((resolve) => reserved.bind(0, "127.0.0.1", resolve));
    const { port } = reserved.address();
    await new Promise((resolve) => reserved.close(resolve));

    // A port alone is one of the host's loopback.
    const sandbox = await client.sandboxes.create({
      packages: [guest],
      network: host(),
      publish: { [port]: "5353/udp" },
    });
    await assert.rejects(
      client.sandboxes.create({ network: host(), publish: { [`127.0.0.1:${port}`]: "53/udp" } }),
      (error) => {
        assert.ok(WasmerError.is(error, "INVALID_ARGUMENT"), String(error));
        assert.equal(
          error.message,
          `cannot publish 127.0.0.1:${port} to guest port 53: the address is in use (EADDRINUSE)`,
        );
        return true;
      },
    );

    const running = await sandbox.command(guest).spawn({ stdin: "pipe" });
    await running.stdin.write(address(5353));
    assert.equal(await boundPort(running), 5353);
    const socket = dgram.createSocket("udp4");
    try {
      for (const sent of ["ping", "x".repeat(1400)]) {
        const answered = new Promise((resolve) =>
          socket.once("message", (message, from) =>
            resolve([message.toString(), from.address, from.port]),
          ),
        );
        socket.send(sent, port, "127.0.0.1");
        assert.deepEqual(await answered, [sent, "127.0.0.1", port]);
      }
    } finally {
      socket.close();
    }

    await sandbox.close();
    await running.wait().catch(() => {});
    const again = dgram.createSocket("udp4");
    await new Promise((resolve, reject) => {
      again.once("error", reject);
      again.bind({ port, address: "127.0.0.1", exclusive: true }, resolve);
    });
    await new Promise((resolve) => again.close(resolve));
  } finally {
    await client.close();
  }
});

test("what cannot be published fails create and says why", async () => {
  const client = new Wasmer({ cache: false });
  try {
    const refused = (options, message) =>
      assert.rejects(client.sandboxes.create(options), (error) => {
        assert.ok(WasmerError.is(error, "INVALID_ARGUMENT"), String(error));
        assert.match(error.message, message);
        return true;
      });
    const needsHost = /published ports need `host\(\)` as the network's exit/;
    await refused({ network: offline(), publish: { 8080: 80 } }, needsHost);
    await refused({ publish: { "127.0.0.1:8080": 80 } }, needsHost);
    await refused(
      { network: policy(offline(), { deny: [] }), autoPublish: "same" },
      /auto-publishing needs `host\(\)` as the network's exit/,
    );
    await refused(
      { network: host(), autoPublish: "all" },
      /`autoPublish` must be 'off', 'same' or 'loopback'/,
    );
    const publish = (publish, message) => refused({ network: host(), publish }, message);
    await publish([8080], /`publish` maps host addresses to guest ports/);
    await publish({ "localhost:8080": 80 }, /`localhost:8080` is not a host address/);
    await publish({ 8080: "80/sctp" }, /`80\/sctp` is not a guest port/);
    await publish({ 8080: "http" }, /`http` is not a guest port/);
    await publish({ 8080: "80/" }, /`80\/` names no protocol after `\/`/);
    await publish({ 8080: 0 }, /`publish` must be an integer between 1 and 65535/);
    await publish({ 0: 80 }, /`publish` must be an integer between 1 and 65535/);
    await publish({ 8080: "65536/udp" }, /`publish` must be an integer between 1 and 65535/);

    // Nothing to publish needs no host.
    const sandbox = await client.sandboxes.create({
      network: offline(),
      publish: {},
      autoPublish: "off",
    });
    await sandbox.close();
  } finally {
    await client.close();
  }
});

/** What the guest printed, the response to its POST, and its exit code. */
test("`connect` reaches a guest's listener with no host port", async () => {
  const client = new Wasmer({ cache: false });
  try {
    const guest = await echoPackage(client, TCP_ECHO);
    for (const network of [offline(), host()]) {
      const sandbox = await client.sandboxes.create({ packages: [guest], network });
      // No program listens yet, and the call waits for none.
      await assert.rejects(sandbox.connect(4000), { code: "CONNECTION_REFUSED" });
      await assert.rejects(sandbox.connect(0), { code: "INVALID_ARGUMENT" });

      const server = await listen(sandbox, guest, 0, [127, 0, 0, 1]);
      const port = await boundPort(server);
      const stream = await sandbox.connect(port);
      const chunks = stream.readable[Symbol.asyncIterator]();
      await stream.writable.write("ping");
      assert.equal(new TextDecoder().decode(await take(chunks, 4)), "ping");
      // More than the connection holds on its way, sent while it is read back.
      const large = Uint8Array.from({ length: 1024 * 1024 }, (_, at) => at % 251);
      const [, back] = await Promise.all([
        stream.writable.write(large),
        take(chunks, large.length),
      ]);
      assert.deepEqual(back, large);
      // The guest reads the end of what the host sends, and closes its side.
      await stream.writable.close();
      assert.equal((await chunks.next()).done, true);
      await stream.close();
      // The listener is the sandbox's own: the host has none on that port.
      await assert.rejects(echo(port, "ping"), { code: "ECONNREFUSED" });

      // The same as web streams, over the guest's next connection.
      const second = await sandbox.connect(port);
      const writer = second.writable.toWritableStream().getWriter();
      const reader = second.readable.toReadableStream().getReader();
      await writer.write(new TextEncoder().encode("again"));
      assert.equal(new TextDecoder().decode((await reader.read()).value), "again");
      // A read that waits ends when the connection is closed, and nothing is
      // written after.
      const waiting = reader.read();
      await second.close();
      assert.equal((await waiting).done, true);
      await assert.rejects(second.writable.write("late"), { code: "TARGET_ERROR" });

      await sandbox.close();
      await server.wait().catch(() => {});
      await assert.rejects(sandbox.connect(port), { code: "SANDBOX_CLOSED" });
    }
    // A sandbox without a network has no listener to reach.
    const sandbox = await client.sandboxes.create({ packages: [guest] });
    await assert.rejects(sandbox.connect(8080), { code: "CAPABILITY_UNAVAILABLE" });
    await assert.rejects(sandbox.fetch("http://localhost:8080/"), {
      code: "CAPABILITY_UNAVAILABLE",
    });
    await sandbox.close();
  } finally {
    await client.close();
  }
});

test("`fetch` asks a guest's server and gives its response", async () => {
  const client = new Wasmer({ cache: false });
  try {
    const guest = await echoPackage(client, HTTP_ECHO);
    const silent = await echoPackage(client, TCP_ECHO);
    for (const network of [offline(), host()]) {
      const sandbox = await client.sandboxes.create({ packages: [guest, silent], network });
      await assert.rejects(sandbox.fetch("http://localhost:4000/"), {
        code: "CONNECTION_REFUSED",
      });
      // A guest's server is sent plain HTTP, at a URL that names it.
      for (const url of ["https://localhost:4000/", "/only/a/path", "ftp://localhost/"]) {
        await assert.rejects(sandbox.fetch(url), { code: "INVALID_ARGUMENT" }, url);
      }

      // This server listens on every address, and `connect`'s on loopback.
      const server = await listen(sandbox, guest, 0, [0, 0, 0, 0]);
      const port = await boundPort(server);
      const response = await sandbox.fetch(`http://app.local:${port}/hello?name=guest`, {
        headers: { "X-Token": "abc" },
      });
      assert.equal(response.status, 200);
      assert.equal(response.headers.get("x-guest"), "http-echo");
      assert.equal(response.headers.get("content-type"), "text/plain");
      // The guest answers with the head it read: the URL's host is the `Host`
      // it was sent, and its port only chose the listener.
      const head = await response.text();
      assert.match(head, /^GET \/hello\?name=guest HTTP\/1\.1\r\n/);
      assert.ok(head.includes(`\r\nhost: app.local:${port}\r\n`), head);
      assert.ok(head.includes("\r\nx-token: abc\r\n"), head);
      assert.ok(head.endsWith("\r\nconnection: close\r\n\r\n"), head);

      // A `Request` and a `URL` are taken as the global `fetch` takes them, and
      // each request has a connection of its own.
      const again = await sandbox.fetch(
        new Request(new URL(`http://localhost:${port}/again`), { method: "DELETE" }),
      );
      assert.match(await again.text(), /^DELETE \/again HTTP\/1\.1\r\nhost: localhost:\d+\r\n/);
      // A request's body follows its head to the guest's server, which reads as
      // much as the head says.
      const sent = Uint8Array.from({ length: 10_240 }, (_, at) => at % 256);
      const posted = await sandbox.fetch(`http://localhost:${port}/upload`, {
        method: "POST",
        headers: { "Content-Type": "application/octet-stream" },
        body: sent,
      });
      const received = new Uint8Array(await posted.arrayBuffer());
      const headLength = received.length - sent.length;
      const postedHead = new TextDecoder().decode(received.subarray(0, headLength));
      assert.match(postedHead, /^POST \/upload HTTP\/1\.1\r\n/);
      assert.ok(postedHead.includes("\r\ncontent-length: 10240\r\n"), postedHead);
      assert.ok(postedHead.includes("\r\ncontent-type: application/octet-stream\r\n"));
      assert.ok(postedHead.endsWith("\r\n\r\n"), postedHead);
      assert.deepEqual(received.subarray(headLength), sent);
      // A body that is not read lets go of its connection when it is cancelled.
      const unread = await sandbox.fetch(`http://localhost:${port}/unread`);
      await unread.body.cancel();
      assert.equal((await sandbox.fetch(`http://localhost:${port}/after`)).status, 200);

      // A server that sends something else than a response fails the request.
      const other = await listen(sandbox, silent, 0, [127, 0, 0, 1]);
      const otherPort = await boundPort(other);
      await assert.rejects(sandbox.fetch(`http://localhost:${otherPort}/`), {
        code: "FETCH_FAILED",
        message: /cannot be read/,
      });
      // One that does not answer is waited for until the signal says to stop:
      // the echo guest serves one connection at a time, and this one is held.
      const held = await sandbox.connect(otherPort);
      await held.writable.write("held");
      const stop = new AbortController();
      const unanswered = sandbox.fetch(`http://localhost:${otherPort}/`, {
        signal: stop.signal,
      });
      const outcome = await Promise.race([
        unanswered.then(
          () => "answered",
          () => "failed",
        ),
        new Promise((resolve) => setTimeout(resolve, 200, "waiting")),
      ]);
      assert.equal(outcome, "waiting");
      stop.abort(new Error("long enough"));
      await assert.rejects(unanswered, /long enough/);
      await assert.rejects(
        sandbox.fetch(`http://localhost:${port}/`, { signal: stop.signal }),
        /long enough/,
      );
      await held.close();

      await sandbox.close();
      await server.wait().catch(() => {});
      await other.wait().catch(() => {});
    }
  } finally {
    await client.close();
  }
});

/** The next `length` bytes of `chunks`, an iterator of a stream's chunks. */
async function take(chunks, length) {
  const bytes = new Uint8Array(length);
  let taken = 0;
  while (taken < length) {
    const { value, done } = await chunks.next();
    assert.equal(done, false, `the stream ended after ${taken} of ${length} bytes`);
    assert.ok(taken + value.length <= length, "the stream gave more than was sent");
    bytes.set(value, taken);
    taken += value.length;
  }
  return bytes;
}

async function post(network) {
  const client = new Wasmer({ cache: false });
  try {
    const guest = await guestPackage(client);
    const sandbox = await client.sandboxes.create({ packages: [guest], network });
    try {
      const output = await sandbox.command(guest).run({ timeoutMs: 30_000, check: false });
      return [output.stdout.text(), output.exitCode];
    } finally {
      await sandbox.close();
    }
  } finally {
    await client.close();
  }
}

async function guestPackage(client) {
  return client.packages.create({
    modules: { app: await readFile(GUEST) },
    commands: { post: { module: "app" } },
    entrypoint: "post",
  });
}

/**
 * An HTTP server that records each POST as its path, its `Host` and its body,
 * and answers `stored`.
 */
async function mirror(seen) {
  const server = http.createServer((request, response) => {
    const body = [];
    request.on("data", (chunk) => body.push(chunk));
    request.on("end", () => {
      seen.push([request.url, request.headers.host, Buffer.concat(body).toString()]);
      response.writeHead(200, { "content-length": "6", "x-mirror": "yes" });
      response.end("stored");
    });
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  return {
    port: server.address().port,
    close: () => new Promise((resolve) => server.close(resolve)),
  };
}

/**
 * Answers `node:dns` from `names` for the test, and returns the names it was
 * asked. A name that is not there is one the host does not know.
 */
function answerNames(t, names) {
  const asked = [];
  t.mock.method(dns, "lookup", async (name) => {
    asked.push(name);
    const addresses = names[name];
    if (!addresses) {
      throw Object.assign(new Error(`getaddrinfo ENOTFOUND ${name}`), { code: "ENOTFOUND" });
    }
    return addresses.map((address) => ({ address, family: net.isIP(address) }));
  });
  return asked;
}

/**
 * Sends the connections `node:net` is asked to make to `port` of this host,
 * for the test, and returns where each was asked to go.
 */
function connectTo(t, port) {
  const asked = [];
  const connect = net.createConnection;
  t.mock.method(net, "createConnection", (options, ...rest) => {
    asked.push(`${options.host}:${options.port}`);
    return connect({ ...options, host: "127.0.0.1", port }, ...rest);
  });
  return asked;
}

/** What a mocked `console.error` was given since this was last asked. */
function loggedSince(logged) {
  const given = logged.mock.calls.map((call) => call.arguments);
  logged.mock.resetCalls();
  return given;
}

/** The body of the response the guest printed, whether it came in chunks or not. */
function bodyOf(printed) {
  const split = printed.indexOf("\r\n\r\n");
  const [head, sent] = [printed.slice(0, split), printed.slice(split + 4)];
  if (!/\r\ntransfer-encoding: chunked$/im.test(head)) return sent;
  let body = "";
  for (let at = 0; ; ) {
    const line = sent.indexOf("\r\n", at);
    const size = Number.parseInt(sent.slice(at, line), 16);
    if (size === 0) return body;
    body += sent.slice(line + 2, line + 2 + size);
    at = line + 2 + size + 2;
  }
}

async function echoPackage(client, fixture) {
  return client.packages.create({
    modules: { app: await readFile(fixture) },
    commands: { echo: { module: "app" } },
    entrypoint: "echo",
  });
}

/** An address as the echo guests read it: the port in network order, then the IPv4 address. */
function address(port, ip = [0, 0, 0, 0]) {
  return new Uint8Array([port >> 8, port & 0xff, ...ip]);
}

/** Starts the TCP echo guest on `port` of the sandbox, at `ip`. */
async function listen(sandbox, guest, port, ip) {
  const running = await sandbox.command(guest).spawn({ stdin: "pipe" });
  await running.stdin.write(address(port, ip));
  return running;
}

/** The port an echo guest's socket has, which it prints once the socket is bound. */
async function boundPort(running) {
  const printed = [];
  for await (const chunk of running.stdout) {
    printed.push(...chunk);
    if (printed.length >= 2) break;
  }
  return (printed[0] << 8) | printed[1];
}

/** Sends `data` to `port` of this host, and resolves with what comes back until the end. */
function echo(port, data) {
  return new Promise((resolve, reject) => {
    const socket = net.connect(port, "127.0.0.1");
    const received = [];
    socket.on("data", (chunk) => received.push(chunk));
    socket.on("end", () => resolve(Buffer.concat(received)));
    socket.on("error", reject);
    socket.end(data);
  });
}

/** Binds `server` to `port` of this host's loopback, and closes it again unless told not to. */
async function listenOn(server, port, close = true) {
  await new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen(port, "127.0.0.1", resolve);
  });
  if (close) await new Promise((resolve) => server.close(resolve));
}

/** A port of this host that nothing listens on. */
async function closedPort() {
  const server = net.createServer();
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const { port } = server.address();
  await new Promise((resolve) => server.close(resolve));
  return port;
}

async function until(predicate) {
  while (!predicate()) await new Promise((resolve) => setTimeout(resolve, 10));
}

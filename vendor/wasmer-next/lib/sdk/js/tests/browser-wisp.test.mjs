import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";
import { chromium, firefox, webkit } from "playwright";
import { startAppServer } from "./support/browser-servers.mjs";

// Intercept only the relay and DNS at the browser boundary. The real WISP
// client handles the handshake, stream ids and CONTINUE packets.
function packet(type, id, data) {
  const header = Buffer.alloc(5);
  header[0] = type;
  header.writeUInt32LE(id, 1);
  return Buffer.concat([header, Buffer.from(data)]);
}

const browsers = { chromium, firefox, webkit };
for (const name of (process.env.WASMER_TEST_BROWSERS ?? "chromium,firefox,webkit").split(",")) {
  test(`WISP uses per-sandbox TCP and DNS in ${name}`, { timeout: 80_000 }, async t => {
    const guest = new URL("../../native/tests/fixtures/http-post.wasm", import.meta.url);
    const host = await startAppServer({
      files: { "/post.wasm": await readFile(guest) },
      html: `<!doctype html><script type="importmap">{"imports":{
        "@mercuryworkshop/wisp-js/client":"/node_modules/@mercuryworkshop/wisp-js/src/entrypoints/client.mjs",
        "/node_modules/@mercuryworkshop/wisp-js/src/compat.mjs":"/node_modules/@mercuryworkshop/wisp-js/src/compat_browser.mjs"
      }}</script>`,
    });
    t.after(() => host.close());
    const browser = await browsers[name].launch({ headless: true, timeout: 20_000 });
    t.after(() => browser.close());
    const page = await browser.newPage();
    page.on("pageerror", error => t.diagnostic(error.message));

    const connections = [];
    const posts = [];
    const dns = [];
    const body = "0123456789abcdef".repeat(32768) + "end";
    await page.route("**/dns/*", route => {
      const url = new URL(route.request().url());
      dns.push([url.searchParams.get("name"), url.searchParams.get("type")]);
      const data = url.pathname === "/dns/local" ? "127.0.0.1" : "192.0.2.7";
      return route.fulfill({ json: { Status: 0, Answer: [{ type: 1, TTL: 60, data }] } });
    });
    await page.routeWebSocket("ws://relay.test/**", ws => {
      const path = new URL(ws.url()).pathname;
      // No initial credit. Data can only flow once the relay unblocks it.
      ws.send(packet(3, 0, [0, 0, 0, 0]));
      ws.onMessage(frame => {
        const id = frame.readUInt32LE(1);
        if (frame[0] === 1) {
          connections.push([path, frame.readUInt16LE(6), frame.toString("utf8", 8)]);
          setTimeout(() => ws.send(packet(3, id, [1, 0, 0, 0])), 40);
        } else if (frame[0] === 2) {
          if (path === "/refused/") {
            ws.send(packet(4, id, [0x44]));
            return;
          }
          posts.push(frame.toString("utf8", 5));
          for (let i = 0; i < body.length; i += 32768) {
            ws.send(packet(2, id, body.slice(i, i + 32768)));
          }
          ws.send(packet(4, id, [2]));
        }
      });
    });
    await page.goto(host.url);
    const results = await page.evaluate(async () => {
      const { Wasmer } = await import("/dist/index.js");
      const client = new Wasmer({ cache: false, parallelism: 2 });
      try {
        const guest = await client.packages.create({
          modules: { app: new Uint8Array(await (await fetch("/post.wasm")).arrayBuffer()) },
          commands: { post: { module: "app" } },
          entrypoint: "post",
        });
        const create = (name, dnsUrl, loopback) => client.sandboxes.create({
          packages: [guest],
          network: { mode: "wisp", url: "ws://relay.test/" + name, dnsUrl, loopback },
        });
        const [local, remote] = await Promise.all([
          create("blocked", "/dns/local"),
          create("remote", "/dns/remote"),
        ]);
        const run = async sandbox => {
          const output = await sandbox.command(guest).run({ timeoutMs: 15_000, check: false });
          return [output.exitCode, output.stdout.text()];
        };
        const blocked = await run(local);
        await local.close();
        const first = await run(remote);
        remote.network.setWispUrl("ws://relay.test/replaced");
        const second = await run(remote);
        remote.network.setWispUrl("ws://relay.test/refused");
        const refused = await run(remote);
        await remote.close();
        const egress = await create("allowed", "/dns/local", "egress");
        const third = await run(egress);
        await egress.close();
        return [blocked, refused, first, second, third];
      } finally {
        await client.close();
      }
    });
    assert.equal(results[0][0], 111, "loopback is local by default");
    assert.equal(results[1][0], 111, "a refused stream reports ECONNREFUSED");
    for (const [code, text] of results.slice(2)) {
      assert.equal(code, 0);
      assert.ok(text === body, `incorrect response (${text.length} bytes)`);
    }
    assert.deepEqual(connections, ["remote", "replaced", "refused", "allowed"].map(
      path => ["/" + path + "/", 80, "api.local"],
    ));
    assert.equal(posts.length, 3);
    for (const post of posts) assert.match(post, /^POST \/echo\?x=1 HTTP\/1.1\r\n[\s\S]*\r\n\r\nhello$/);
    assert.equal(dns.filter(([host, type]) => host === "api.local" && type === "A").length, 3);
  });
}

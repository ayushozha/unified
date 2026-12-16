import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";
import { runInNewContext } from "node:vm";

const source = await readFile(
  new URL("../bindings/src/tasks/timer.rs", import.meta.url),
  "utf8",
);
const inlineJs = source.match(/inline_js = r#"([\s\S]*?)"#/)[1];

function timers() {
  const pending = new Map();
  let nextId = 1;
  const host = {
    Promise,
    setTimeout(callback, milliseconds) {
      const id = nextId++;
      pending.set(id, { callback, milliseconds });
      return id;
    },
    clearTimeout(id) {
      pending.delete(id);
    },
  };
  const start = runInNewContext(
    `${inlineJs.replace("export function", "function")}\nwasmer_sdk_start_timer;`,
    { globalThis: host },
  );
  return { host, pending, start };
}

test("cancelling a host timer clears the timeout and settles its Promise", async () => {
  const { pending, start } = timers();
  const [promise, cancel] = start(60_000);
  assert.equal(pending.size, 1);
  assert.equal([...pending.values()][0].milliseconds, 60_000);
  let settled = false;
  promise.then(() => { settled = true; });
  await Promise.resolve();
  assert.equal(settled, false);
  cancel();
  assert.equal(pending.size, 0);
  await Promise.resolve();
  assert.equal(settled, true);
  // Dropping an already completed Rust timer is harmless.
  cancel();
  assert.equal(pending.size, 0);
});

test("host timers keep their scheduling functions when globals are replaced", async () => {
  const { host, pending, start } = timers();
  const fail = () => { throw new Error("replacement scheduling function used"); };
  host.setTimeout = fail;
  host.clearTimeout = fail;
  host.Promise = fail;
  const [promise, cancel] = start(1);
  assert.equal(pending.size, 1);
  [...pending.values()][0].callback();
  await promise;
  cancel();
  assert.equal(pending.size, 0);
});

test("a guest Window cannot redirect host messages, clock, entropy or timers", async () => {
  const source = await readFile(new URL("../bindings/src/host_globals.rs", import.meta.url), "utf8");
  const script = source.match(/inline_js = "([\s\S]*?)"\)\]/)[1];
  const events = [];
  class WorkerGlobalScope {}
  const worker = Object.assign(new WorkerGlobalScope(), {
    WorkerGlobalScope, performance: {}, crypto: {}, crossOriginIsolated: true,
    postMessage(value) { assert.equal(this, worker); events.push(value); },
    setTimeout(callback, delay) { events.push(delay); return 7; },
    clearTimeout(id) { events.push(id); },
  });
  const { performance, crypto } = worker;
  const context = { globalThis: worker };
  runInNewContext(script.replaceAll("export function", "function"), context);

  const fail = () => assert.fail("called into the guest");
  Object.assign(worker, {
    Window: WorkerGlobalScope, WorkerGlobalScope: undefined, crossOriginIsolated: false,
    performance: {}, crypto: {}, postMessage: fail, setTimeout: fail, clearTimeout: fail,
  });
  assert.equal(context.wasmer_host_kind(), 1);
  assert.equal(context.wasmer_host_cross_origin_isolated(), true);
  assert.equal(context.wasmer_host_crypto(), crypto);
  assert.equal(context.wasmer_host_performance(), performance);
  context.wasmer_host_post_message("idle");
  context.wasmer_host_clear_timeout(context.wasmer_host_set_timeout(fail, 15));
  assert.deepEqual(events, ["idle", 15, 7]);
});

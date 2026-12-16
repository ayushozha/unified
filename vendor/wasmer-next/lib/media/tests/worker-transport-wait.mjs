// The guest worker's wait (createMediaWorkerClient().wait) with and without
// `interrupted`, against a media worker in a Node worker thread.
import assert from "node:assert/strict";
import { MessageChannel, Worker } from "node:worker_threads";
import { Status, WaitReasons, WAIT_FOREVER } from "../js/abi.gen.mjs";
import { createMediaWorkerClient } from "../browser/worker-transport.mjs";

const worker = new Worker(new URL("./worker-transport-server.mjs", import.meta.url));
const { port1, port2 } = new MessageChannel();
const signal = new SharedArrayBuffer(8);
worker.postMessage({ port: port2, signal }, [port2]);
await new Promise((resolve) => setTimeout(resolve, 100));
const client = createMediaWorkerClient(port1, signal);
const elapsed = (wait) => {
  const start = performance.now();
  const result = wait();
  return [result, performance.now() - start];
};
const nothing = { status: Status.Success, value: 0 };
const interrupted = { status: Status.Success, value: WaitReasons.Interrupted };

// How long the client asks to sleep on the signal, each time it does. How long a wait
// took says little on a busy machine, where the round trip to the worker that every
// wait starts with can itself take tens of milliseconds.
const sleeps = [];
const atomicsWait = Atomics.wait;
Atomics.wait = (array, index, value, timeout) => {
  if (array.buffer === signal) sleeps.push(timeout);
  return atomicsWait(array, index, value, timeout);
};

// A timed wait with no events times out, with or without `interrupted`.
let [result, took] = elapsed(() => client.wait(1, 120_000_000n));
assert.deepEqual(result, nothing);
assert.ok(took >= 115, `timed out early: ${took}`);
sleeps.length = 0;
[result, took] = elapsed(() => client.wait(1, 30_000_000n, () => false));
assert.deepEqual(result, nothing);
assert.ok(took >= 28, `timed out early: ${took}`);
// It sleeps to its deadline, not a whole slice (50 ms).
assert.ok(sleeps.every((slice) => slice <= 30), `slept ${sleeps}`);

// An interruption ends a wait for ever the first time the client asks after it, and it
// asks before every sleep, none longer than a slice.
let asked = 0;
let askedSince = 0;
sleeps.length = 0;
const start = performance.now();
[result, took] = elapsed(() =>
  client.wait(1, WAIT_FOREVER, () => {
    asked++;
    const interrupt = performance.now() - start > 130;
    if (interrupt) askedSince++;
    return interrupt;
  }),
);
assert.deepEqual(result, interrupted);
assert.ok(took >= 130, `interrupted early: ${took}`);
assert.equal(askedSince, 1, "it went on after the interruption");
assert.equal(asked, sleeps.length + 1, `asked ${asked} times around ${sleeps.length} sleeps`);
assert.ok(sleeps.every((slice) => slice <= 50), `slept ${sleeps}`);

// Interrupted already: no sleep.
sleeps.length = 0;
[result] = elapsed(() => client.wait(1, WAIT_FOREVER, () => true));
assert.deepEqual(result, interrupted);
assert.deepEqual(sleeps, [], "slept");

client.close();
await worker.terminate();
console.log("worker-transport wait: ok");

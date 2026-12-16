// The media worker's side of tests/worker-transport-wait.mjs: a host with no events.
import { parentPort } from "node:worker_threads";
import { createMediaWorkerServer } from "../browser/worker-transport.mjs";

const server = createMediaWorkerServer(() => ({ execute: () => ({ status: 1, value: 0 }), close() {} }));
parentPort.once("message", ({ port, signal }) => server.attach(port, signal));

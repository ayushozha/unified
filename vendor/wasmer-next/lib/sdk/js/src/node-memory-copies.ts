// Runs `memory/copy-worker.js` on a Node.js worker thread, which has no Web
// Worker globals: route `onmessage`, `postMessage` and `close` to the parent port.
import { parentPort } from "node:worker_threads";

if (!parentPort) throw new Error("the memory-copy worker has no parent port");
const port = parentPort;
const scope = globalThis as unknown as {
  onmessage: ((event: { data: unknown }) => void) | null;
  postMessage(message: unknown): void;
  close(): void;
};
scope.onmessage = null;
scope.postMessage = (message) => port.postMessage(message);
scope.close = () => port.close();
port.on("message", (data) => scope.onmessage?.({ data }));

await import(new URL("./memory/copy-worker.js", import.meta.url).href);

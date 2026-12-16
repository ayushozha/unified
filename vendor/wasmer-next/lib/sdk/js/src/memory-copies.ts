/**
 * The memory-copy service WASIX needs to copy between guest memories that live on
 * different workers (`process_vm_readv`, futexes on shared memory, and so on).
 *
 * One dedicated worker runs `memory/copy-worker.js`, a pure-JavaScript service
 * that never loads the SDK's WebAssembly. Every runtime worker gets a port to it
 * and installs `memory/client.js` before running any SDK code.
 */
/** The part of a Worker the service uses. */
export interface MemoryCopyWorker {
  postMessage(message: unknown, transfer?: Transferable[]): void;
}

let copies: MemoryCopyWorker | undefined;

/**
 * Starts the service for the SDK runtime `memory` (the shared runtime heap), and
 * publishes `globalThis.__wasmerMemoryCopyPort`, which the worker pool calls for
 * each new worker.
 */
export function startMemoryCopies(
  memory: WebAssembly.Memory,
  start: () => MemoryCopyWorker,
): void {
  if (copies) return;
  const worker = start();
  worker.postMessage({ type: "init", memory });
  copies = worker;
  Object.defineProperty(globalThis, "__wasmerMemoryCopyPort", {
    configurable: true,
    value: connectMemoryCopies,
  });
}

/** A new port to the service, for one runtime worker. */
function connectMemoryCopies(): MessagePort {
  if (!copies) throw new Error("the memory-copy service has not started");
  const channel = new MessageChannel();
  copies.postMessage({ type: "connect", port: channel.port1 }, [channel.port1]);
  return channel.port2;
}

/** Installs the client half on a runtime worker, before its first SDK call. */
export async function installMemoryClient(
  port: MessagePort | undefined,
  memory: WebAssembly.Memory,
): Promise<void> {
  if (!port) return;
  const client = (await import(
    new URL("./memory/client.js", import.meta.url).href
  )) as {
    installMemoryClient(port: MessagePort, heap: WebAssembly.Memory, timeout: number): void;
  };
  client.installMemoryClient(port, memory, MEMORY_COPY_TIMEOUT_MS);
}

/** How long a runtime worker waits for one copy before the runtime is poisoned. */
const MEMORY_COPY_TIMEOUT_MS = 30_000;

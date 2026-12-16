import { createBrowserMediaImports } from "./wasm-imports.mjs";
import { createMediaWorkerClient } from "./worker-transport.mjs";

/**
 * Bind a guest worker's WebAssembly.Memory (or a getter for it) to its media scope.
 * `interrupted`, if given, ends the guest's waits early (see createBrowserMediaImports).
 */
export function connectBrowserMedia({ port, signalBuffer, memory, interrupted }) {
  const client = createMediaWorkerClient(port, signalBuffer);
  return {
    imports: createBrowserMediaImports({ memory, call: client.call, wait: client.wait, interrupted }),
    close: client.close,
  };
}

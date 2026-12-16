import { startBrowserAudioPage } from "./audio-page.mjs";

/** Create one media scope on a cross-origin-isolated page. */
export async function startBrowserMedia({
  audio = true,
  imagePort,
  limits,
  workerURL = new URL("./media-worker.mjs", import.meta.url),
} = {}) {
  if (!globalThis.crossOriginIsolated || typeof SharedArrayBuffer !== "function") {
    throw new Error("Media workers require a cross-origin-isolated page");
  }

  const audioPage = audio ? await startBrowserAudioPage(audio === true ? undefined : audio) : undefined;
  let worker;
  try {
    worker = new Worker(workerURL, { type: "module", name: "wasmer-media" });
    const init = { type: "initialize", limits, imagePort };
    const transfer = imagePort ? [imagePort] : [];
    if (audioPage) {
      const { port1, port2 } = new MessageChannel();
      init.audioInfo = audioPage.connect(port1);
      init.audioPort = port2;
      transfer.push(port2);
    }
    worker.postMessage(init, transfer);
  } catch (error) {
    worker?.terminate();
    await audioPage?.close();
    throw error;
  }

  const connections = new Set();
  let closed = false;
  async function close() {
    if (closed) return;
    closed = true;
    worker.postMessage({ type: "close" });
    for (const signal of connections) {
      Atomics.store(signal, 1, 1);
      Atomics.add(signal, 0, 1);
      Atomics.notify(signal, 0);
    }
    connections.clear();
    await audioPage?.close();
  }
  worker.addEventListener("error", () => { void close(); });

  return {
    /** Transfer the port, along with the shared wake signal, to a guest worker. */
    connect() {
      if (closed) throw new Error("Media scope is closed");
      const { port1, port2 } = new MessageChannel();
      const signalBuffer = new SharedArrayBuffer(8);
      worker.postMessage({ type: "connect", port: port1, signalBuffer }, [port1]);
      connections.add(new Int32Array(signalBuffer));
      return { port: port2, signalBuffer };
    },
    close,
  };
}

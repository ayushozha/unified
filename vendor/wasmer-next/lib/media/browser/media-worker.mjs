import { createBrowserAudioOutput } from "./audio-output.mjs";
import { createRemoteImages } from "./external-images.mjs";
import { BrowserMediaHost } from "./webcodecs.mjs";
import { createMediaWorkerServer } from "./worker-transport.mjs";

let server;

self.addEventListener("message", ({ data }) => {
  if (data.type === "initialize" && !server) {
    const audio = data.audioPort ? createBrowserAudioOutput(data.audioPort, data.audioInfo) : undefined;
    const images = data.imagePort ? createRemoteImages(data.imagePort) : undefined;
    server = createMediaWorkerServer((signal) => new BrowserMediaHost({ signal, audio, images, limits: data.limits }));
  } else if (data.type === "connect" && server) {
    server.attach(data.port, data.signalBuffer);
  } else if (data.type === "close") {
    server?.close();
    self.close();
  }
});

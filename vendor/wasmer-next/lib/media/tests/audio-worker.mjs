import { createBrowserAudioOutput } from "../browser/audio-output.mjs";

let output;
let stream;
self.onmessage = ({ data: { id, method, args } }) => {
  if (method === "init") {
    output = createBrowserAudioOutput(...args);
    stream = output.create({ channelCount: 1, bufferFrames: 4096, writableThreshold: 128 }, {
      stateChanged(state) { self.postMessage({ event: "state", state }); },
      writable(free) { self.postMessage({ event: "writable", free }); },
    });
    self.postMessage({ id });
    return;
  }
  const value = method === "close" ? output.close() : stream[method](...args);
  self.postMessage({ id, value });
};

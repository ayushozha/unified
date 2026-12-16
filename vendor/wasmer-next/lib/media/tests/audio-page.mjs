const { startBrowserAudioPage } = await import("/browser/audio-page.mjs");
const audio = await startBrowserAudioPage();
const worker = new Worker("/tests/audio-worker.mjs", { type: "module" });
const channel = new MessageChannel();
const info = audio.connect(channel.port1);
let next = 1;
const pending = new Map();
globalThis.audioEvents = [];
worker.onmessage = ({ data }) => {
  if (data.event) globalThis.audioEvents.push(data);
  else {
    pending.get(data.id)?.(data.value);
    pending.delete(data.id);
  }
};
globalThis.audioCall = (method, args = [], transfer = []) => new Promise(done => {
  const id = next++;
  pending.set(id, done);
  worker.postMessage({ id, method, args }, transfer);
});
globalThis.closeAudio = async () => {
  await globalThis.audioCall("close");
  worker.terminate();
  await audio.close();
};
await globalThis.audioCall("init", [channel.port2, info], [channel.port2]);
const pcm = new Float32Array(4096);
for (let i = 0; i < pcm.length; i++) pcm[i] = Math.sin(i / 32) * 0.05;
if (await audioCall("write", [pcm, pcm.length]) !== pcm.length) throw new Error("PCM was not accepted");
await audioCall("start");

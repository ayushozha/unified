import { AudioOutputState } from "../js/abi.gen.mjs";

export { AudioOutputState as AudioState };

export const AudioControl = Object.freeze({
  Read: 0, Write: 1, Discard: 2, State: 3, Wake: 4, Gain: 5, Closed: 6, Device: 7,
  RenderSequence: 8, ClockSequence: 9, ClockFlags: 10, Underruns: 11, DiscardSequence: 12, WritableArmed: 13, WritableReady: 14,
});

export const AudioCounter = Object.freeze({
  Written: 0, Rendered: 1, UnderrunFrames: 2, ClockFrame: 3, ClockTime: 4,
  ClockUpdated: 5, Latency: 6, HistoryCount: 7,
});

const controlBytes = 64;
const counterBytes = 64;
const historyEntries = 1024;
const historyFields = 4;

export function createAudioMemory(frames, channels) {
  const offset = controlBytes + counterBytes + historyEntries * historyFields * 8;
  return new SharedArrayBuffer(offset + frames * channels * 4);
}

export function audioViews(buffer) {
  return {
    control: new Int32Array(buffer, 0, controlBytes / 4),
    counters: new BigInt64Array(buffer, controlBytes, counterBytes / 8),
    history: new BigInt64Array(buffer, controlBytes + counterBytes, historyEntries * historyFields),
    samples: new Float32Array(buffer, controlBytes + counterBytes + historyEntries * historyFields * 8),
  };
}

export function wakeAudio(control) {
  Atomics.add(control, AudioControl.Wake, 1);
  Atomics.notify(control, AudioControl.Wake);
}

export function notifyWritable(control) {
  if (Atomics.exchange(control, AudioControl.WritableArmed, 0)) {
    Atomics.store(control, AudioControl.WritableReady, 1);
    wakeAudio(control);
  }
}

export function audioTime() {
  return BigInt(Math.round(performance.timeOrigin * 1000)) * 1000n +
    BigInt(Math.round(performance.now() * 1e6));
}

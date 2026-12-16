import { AudioOutputInfoFlags, AudioPositionFlags } from "../js/abi.gen.mjs";
import { AudioControl as C, AudioCounter as N, AudioState, audioTime, audioViews, wakeAudio } from "./audio-layout.mjs";

const gestures = ["keydown", "mousedown", "pointerup", "touchend"];

function updateState(stream, state, generation) {
  const { control } = stream;
  if (Atomics.load(control, C.State) === state && Atomics.load(control, C.Device) === generation) return;
  Atomics.store(control, C.Device, generation);
  Atomics.store(control, C.State, state);
  wakeAudio(control);
}

export async function startBrowserAudioPage({
  context = new AudioContext({ latencyHint: "playback" }),
  target = window,
  moduleURL = new URL("./audio-worklet.mjs", import.meta.url),
} = {}) {
  if (!globalThis.crossOriginIsolated || !context.audioWorklet) {
    await context.close();
    throw new Error("Media audio requires a cross-origin isolated page and AudioWorklet");
  }

  try {
    await context.audioWorklet.addModule(moduleURL);
  } catch (error) {
    await context.close();
    throw error;
  }

  const connections = new Map();
  let generation = 1;
  let hasRun = context.state === "running";
  let closed = false;

  function stateFor(stream) {
    if (stream.failed || context.state === "closed") return AudioState.Failed;
    if (!stream.started) return AudioState.Paused;
    if (context.state === "running") return AudioState.Running;
    if (context.state === "interrupted" || hasRun) return AudioState.Interrupted;
    return AudioState.Blocked;
  }

  function refreshStates() {
    hasRun ||= context.state === "running";
    for (const streams of connections.values()) {
      for (const stream of streams.values()) updateState(stream, stateFor(stream), generation);
    }
  }

  function refreshClock() {
    const now = audioTime();
    const output = context.getOutputTimestamp?.();
    const hasTimestamp = output?.performanceTime > 0;
    const latency = context.outputLatency;
    const delay = Number.isFinite(latency) ? latency : 0;
    const frame = Math.round((hasTimestamp ? output.contextTime
      : Math.max(0, context.currentTime - (context.baseLatency || 0) - delay)) * context.sampleRate);
    const hostTime = hasTimestamp ? now - BigInt(Math.round((performance.now() - output.performanceTime) * 1e6)) : now;
    const flags = (hasTimestamp ? 0 : AudioPositionFlags.Estimated) |
      (Number.isFinite(latency) ? 0 : AudioPositionFlags.LatencyUnknown);
    for (const streams of connections.values()) {
      for (const { control, counters } of streams.values()) {
        Atomics.add(control, C.ClockSequence, 1);
        Atomics.store(counters, N.ClockFrame, BigInt(frame));
        Atomics.store(counters, N.ClockTime, hostTime);
        Atomics.store(counters, N.ClockUpdated, now);
        Atomics.store(counters, N.Latency, BigInt(Math.round(delay * 1e9)));
        Atomics.store(control, C.ClockFlags, flags);
        Atomics.add(control, C.ClockSequence, 1);
      }
    }
  }

  function resume() {
    if (closed || context.state === "running" || context.state === "closed") return;
    if (![...connections.values()].some(streams => [...streams.values()].some(stream => stream.started))) return;
    void context.resume().then(() => { refreshStates(); refreshClock(); }, refreshStates);
  }

  function stateChange() {
    refreshStates();
    refreshClock();
    resume();
  }

  function deviceChange() {
    generation = (generation + 1) >>> 0 || 1;
    refreshStates();
    refreshClock();
  }

  for (const gesture of gestures) target.addEventListener(gesture, resume, { capture: true, passive: true });
  context.addEventListener("statechange", stateChange);
  context.addEventListener("sinkchange", deviceChange);
  const devices = navigator.mediaDevices;
  devices?.addEventListener("devicechange", deviceChange);
  const clockTimer = setInterval(refreshClock, 50);

  function disposeStream(stream) {
    Atomics.store(stream.control, C.Closed, 1);
    wakeAudio(stream.control);
    stream.node?.disconnect();
    stream.node?.port.close();
  }

  return {
    connect(port) {
      if (closed) throw new Error("Media audio page is closed");
      const streams = new Map();
      connections.set(port, streams);
      port.onmessage = ({ data }) => {
        if (data.type === "create") {
          const { id, buffer, channels } = data;
          if (streams.has(id)) return;
          const stream = { ...audioViews(buffer), started: false, failed: false };
          streams.set(id, stream);
          try {
            const { capacity, streamRate, threshold } = data;
            stream.node = new AudioWorkletNode(context, "wasmer-media-audio", {
              numberOfInputs: 0, numberOfOutputs: 1, outputChannelCount: [channels],
              processorOptions: { buffer, channels, capacity, streamRate, threshold },
            });
            stream.node.onprocessorerror = () => {
              stream.failed = true;
              refreshStates();
            };
            stream.node.connect(context.destination);
          } catch {
            stream.failed = true;
          }
          refreshStates();
          refreshClock();
          return;
        }
        if (data.type === "disconnect") {
          for (const stream of streams.values()) disposeStream(stream);
          streams.clear();
          connections.delete(port);
          port.close();
          return;
        }
        const stream = streams.get(data.id);
        if (!stream) return;
        if (data.type === "close") {
          disposeStream(stream);
          streams.delete(data.id);
        } else if (data.type === "start" || data.type === "pause") {
          stream.started = data.type === "start";
          refreshStates();
          if (stream.started && (hasRun || navigator.userActivation?.hasBeenActive)) resume();
        }
      };
      port.start();
      return {
        preferredSampleRate: context.sampleRate,
        maxChannelCount: 2,
        flags: hasRun ? 0 : AudioOutputInfoFlags.GestureRequired,
        outputLatency: BigInt(Math.round((context.outputLatency || 0) * 1e9)),
      };
    },
    async close() {
      if (closed) return;
      closed = true;
      clearInterval(clockTimer);
      for (const gesture of gestures) target.removeEventListener(gesture, resume, true);
      context.removeEventListener("statechange", stateChange);
      context.removeEventListener("sinkchange", deviceChange);
      devices?.removeEventListener("devicechange", deviceChange);
      for (const [port, streams] of connections) {
        for (const stream of streams.values()) {
          updateState(stream, AudioState.Failed, generation);
          disposeStream(stream);
        }
        port.close();
      }
      connections.clear();
      if (context.state !== "closed") await context.close();
    },
  };
}

import { AudioPositionFlags, AudioSampleFormat, Status } from "../js/abi.gen.mjs";
import { AudioControl as C, AudioCounter as N, AudioState, audioTime, audioViews, createAudioMemory, notifyWritable, wakeAudio } from "./audio-layout.mjs";

const minFrames = 256;
const maxFrames = 262144;
const maxStreams = 16;
const { Estimated, LatencyUnknown } = AudioPositionFlags;

function check(valid, status = Status.InvalidArgument) {
  if (!valid) throw Object.assign(new Error("Invalid audio output operation"), { status });
}

function frameLimits(sampleRate) {
  return {
    minBufferFrames: minFrames,
    defaultBufferFrames: 2 ** Math.ceil(Math.log2(sampleRate / 2)),
    maxBufferFrames: maxFrames,
  };
}

function integer(value, min, max) {
  return Number.isInteger(value) && value >= min && value <= max;
}

function getTimeline(views, outputFrame) {
  const { control, counters, history } = views;
  for (let attempt = 0; attempt < 8; attempt++) {
    const version = Atomics.load(control, C.RenderSequence);
    if (version & 1) continue;
    const read = Atomics.load(control, C.Read);
    const underrunFrames = Atomics.load(counters, N.UnderrunFrames);
    const underrunCount = Atomics.load(control, C.Underruns) >>> 0;
    const count = Atomics.load(counters, N.HistoryCount);
    let framesPlayed = 0n;
    const slots = BigInt(history.length / 4);
    const oldest = count > slots ? count - slots : 0n;
    let clipped = false;
    for (let i = count - 1n; i >= oldest; i--) {
      const offset = Number(i % slots) * 4;
      const start = Atomics.load(history, offset);
      const end = Atomics.load(history, offset + 1);
      const before = Atomics.load(history, offset + 2);
      const after = Atomics.load(history, offset + 3);
      if (outputFrame >= end) {
        framesPlayed = after;
        break;
      }
      if (outputFrame >= start) {
        framesPlayed = before + (after - before) * (outputFrame - start) / (end - start);
        break;
      }
      if (i === oldest && oldest > 0n) clipped = true;
    }
    if (version === Atomics.load(control, C.RenderSequence)) return { read, framesPlayed, underrunFrames, underrunCount, clipped };
  }
  return null;
}

function getClock({ control, counters }) {
  for (let attempt = 0; attempt < 8; attempt++) {
    const version = Atomics.load(control, C.ClockSequence);
    if (version & 1) continue;
    const frame = Atomics.load(counters, N.ClockFrame);
    const hostTime = Atomics.load(counters, N.ClockTime);
    const updated = Atomics.load(counters, N.ClockUpdated);
    const outputLatency = Atomics.load(counters, N.Latency);
    const flags = Atomics.load(control, C.ClockFlags);
    if (version === Atomics.load(control, C.ClockSequence)) return { frame, hostTime, updated, outputLatency, flags };
  }
  return null;
}

function makeStream(port, id, descriptor, events, deviceRate, onClose) {
  const { channelCount: channels, sampleRate = 0, bufferFrames = 0, writableThreshold = 0, format = 0,
    channelMask = 0n, latencyHint = 0 } = descriptor;
  check(integer(channels, 1, 2) && (sampleRate === 0 || integer(sampleRate, 8000, 192000)));
  check((format === AudioSampleFormat.Default || format === AudioSampleFormat.F32) && !Number(channelMask), Status.Unsupported);
  check(integer(bufferFrames, 0, 0xffffffff) && integer(writableThreshold, 0, 0xffffffff) && integer(latencyHint, 0, 1));
  const streamRate = sampleRate || deviceRate;
  // A power-of-two capacity preserves the sample index when the 32-bit ring cursor wraps.
  const capacity = bufferFrames ? 2 ** Math.ceil(Math.log2(Math.max(minFrames, Math.min(bufferFrames, maxFrames))))
    : frameLimits(streamRate).defaultBufferFrames;
  const threshold = Math.min(capacity, writableThreshold || capacity / 2);
  const buffer = createAudioMemory(capacity, channels);
  const views = audioViews(buffer);
  const { control, counters, samples } = views;
  let closed = false;
  let write = 0;
  let previousState = 0;
  let previousDevice = 0;
  let lastPlayed = 0n;
  let lastHostTime = 0n;
  let timeline = null;
  Atomics.store(control, C.Gain, 65536);

  function writeFrames(count, sample) {
    check(!closed, Status.InvalidState);
    const n = Math.min(count, capacity - ((write - Atomics.load(control, C.Read)) >>> 0));
    for (let i = 0; i < n; i++) {
      const base = ((write + i) >>> 0) % capacity * channels;
      for (let ch = 0; ch < channels; ch++) samples[base + ch] = sample(i, ch);
    }
    write = (write + n) | 0;
    Atomics.add(counters, N.Written, BigInt(n));
    const read = Atomics.load(control, C.Read);
    if (capacity - ((write - read) >>> 0) < threshold) Atomics.store(control, C.WritableArmed, 1);
    Atomics.store(control, C.Write, write);
    if (Atomics.load(control, C.State) === AudioState.Running && capacity - ((write - Atomics.load(control, C.Read)) >>> 0) >= threshold) notifyWritable(control);
    return n;
  }

  async function eventsLoop() {
    while (!closed) {
      const version = Atomics.load(control, C.Wake);
      const state = Atomics.load(control, C.State);
      const device = Atomics.load(control, C.Device) >>> 0;
      if (state && (state !== previousState || device !== previousDevice)) {
        previousState = state;
        previousDevice = device;
        events.stateChanged(state, device);
      }
      const free = capacity - ((write - Atomics.load(control, C.Read)) >>> 0);
      if (state === AudioState.Running && free >= threshold) {
        if (Atomics.exchange(control, C.WritableReady, 0) || Atomics.exchange(control, C.WritableArmed, 0)) {
          events.writable(free);
        }
      }
      const result = Atomics.waitAsync(control, C.Wake, version);
      if (result.async) await result.value;
    }
  }

  port.postMessage({ type: "create", id, buffer, capacity, channels, streamRate, threshold });
  void eventsLoop();
  const stream = {
    write(bytes, frameCount) {
      check(integer(frameCount, 0, 0xffffffff) && bytes.byteLength >= frameCount * channels * 4);
      const data = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
      return writeFrames(frameCount, (i, ch) => data.getFloat32((i * channels + ch) * 4, true));
    },
    writeData(data, frameOffset, frameCount) {
      check(integer(frameOffset, 0, data.numberOfFrames) && integer(frameCount, 0, data.numberOfFrames - frameOffset));
      if (!frameCount) return 0;
      const available = capacity - ((write - Atomics.load(control, C.Read)) >>> 0);
      const scale = streamRate / data.sampleRate;
      const start = Math.ceil(frameOffset * scale);
      const limit = Math.min(frameOffset + frameCount, Math.floor((start + available) / scale));
      const accepted = Math.max(0, limit - frameOffset);
      if (!accepted) return 0;
      const count = Math.ceil((frameOffset + accepted) * scale) - start;
      if (!count) return accepted;
      const inputChannels = Math.min(data.numberOfChannels, 2);
      const planes = Array.from({ length: inputChannels }, (_, planeIndex) => {
        const plane = new Float32Array(accepted);
        data.copyTo(plane, { planeIndex, frameOffset, frameCount: accepted, format: "f32-planar" });
        return plane;
      });
      writeFrames(count, (i, ch) => {
        const src = Math.min(accepted - 1, Math.max(0, Math.floor((start + i) / scale) - frameOffset));
        if (channels === 1 && planes.length === 2) return (planes[0][src] + planes[1][src]) * 0.5;
        return planes[Math.min(ch, planes.length - 1)][src];
      });
      return accepted;
    },
    getPosition() {
      const now = audioTime();
      const clock = getClock(views);
      const state = Atomics.load(control, C.State) || AudioState.Paused;
      const stale = !clock?.updated || now - clock.updated > 200000000n;
      // The page may be busy while the worklet continues to render. Project
      // from its last clock sample; getTimeline caps it to rendered PCM.
      const advanced = !!clock?.updated && state === AudioState.Running && now >= clock.hostTime;
      const frame = advanced ? clock.frame + (now - clock.hostTime) * BigInt(deviceRate) / 1000000000n
        : clock?.frame ?? 0n;
      const current = getTimeline(views, frame);
      if (current) {
        timeline = current;
        if (timeline.framesPlayed >= lastPlayed) {
          lastPlayed = timeline.framesPlayed;
          const hostTime = advanced ? now : (clock?.hostTime || now);
          if (hostTime > lastHostTime) lastHostTime = hostTime;
        }
      }
      return {
        framesWritten: Atomics.load(counters, N.Written),
        framesPlayed: lastPlayed,
        hostTime: lastHostTime || now,
        outputLatency: clock?.outputLatency ?? 0n,
        underrunFrames: timeline?.underrunFrames ?? 0n,
        underrunCount: timeline?.underrunCount ?? 0,
        state,
        flags: (clock?.flags ?? LatencyUnknown) | (stale || !current || timeline?.clipped ? Estimated : 0),
        sampleRate: streamRate,
        deviceSampleRate: deviceRate,
        bufferFrames: capacity,
        queuedFrames: (write - (timeline?.read ?? 0)) >>> 0,
        deviceGeneration: Atomics.load(control, C.Device) >>> 0,
      };
    },
    start() { check(!closed, Status.InvalidState); port.postMessage({ type: "start", id }); },
    pause() { check(!closed, Status.InvalidState); port.postMessage({ type: "pause", id }); },
    discard() {
      check(!closed, Status.InvalidState);
      const read = Atomics.load(control, C.Read);
      Atomics.add(control, C.DiscardSequence, 1);
      const oldDiscard = Atomics.exchange(control, C.Discard, write);
      Atomics.add(control, C.DiscardSequence, 1);
      const oldDistance = (oldDiscard - read) >>> 0;
      const queued = (write - read) >>> 0;
      return BigInt(oldDistance <= queued ? queued - oldDistance : queued);
    },
    setVolume(gain) {
      check(!closed, Status.InvalidState);
      check(Number.isFinite(gain) && gain >= 0 && gain <= 1);
      Atomics.store(control, C.Gain, Math.round(gain * 65536));
    },
    close() {
      if (closed) return;
      closed = true;
      Atomics.store(control, C.Closed, 1);
      wakeAudio(control);
      port.postMessage({ type: "close", id });
      onClose();
    },
  };
  return stream;
}

export function createBrowserAudioOutput(port, initialInfo) {
  check(typeof SharedArrayBuffer === "function" && typeof Atomics.waitAsync === "function", Status.Unsupported);
  check(integer(initialInfo?.preferredSampleRate, 8000, 192000), Status.Unsupported);
  const streams = new Set();
  let next = 1;
  let closed = false;
  return {
    getInfo() { return { ...frameLimits(initialInfo.preferredSampleRate), ...initialInfo }; },
    create(descriptor, events) {
      check(!closed, Status.InvalidState);
      check(streams.size < maxStreams && next < Number.MAX_SAFE_INTEGER, Status.LimitExceeded);
      const stream = makeStream(port, next++, descriptor, events, initialInfo.preferredSampleRate, () => streams.delete(stream));
      streams.add(stream);
      return stream;
    },
    close() {
      closed = true;
      for (const stream of streams) stream.close();
      port.postMessage({ type: "disconnect" });
      port.close();
    },
  };
}

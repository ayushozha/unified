import {
  ABI_VERSION, AudioDataFlags, AudioSampleFormat, ChunkFlags, CodecKind, DecoderStateValue,
  DecoderStateFlags, EncoderStateFlags, EncodeFlags, ErrorClass, EventType, FeatureName,
  HardwarePreference, HostKind, InterruptionReason, PixelFormat, Status, SupportClass,
  REORDER_UNKNOWN, VideoFrameFlags, WaitReasons, layout,
} from "../js/abi.gen.mjs";

import { audioTime } from "./audio-layout.mjs";
import { inspectAvcChunk, inspectAvcConfig } from "./avc.mjs";

const modes = new Map([
  [CodecKind.VideoDecode, { video: true, decode: true, ctor: "VideoDecoder", feature: FeatureName.VideoDecoder }],
  [CodecKind.AudioDecode, { video: false, decode: true, ctor: "AudioDecoder", feature: FeatureName.AudioDecoder }],
  [CodecKind.VideoEncode, { video: true, decode: false, ctor: "VideoEncoder", feature: FeatureName.VideoEncoder }],
  [CodecKind.AudioEncode, { video: false, decode: false, ctor: "AudioEncoder", feature: FeatureName.AudioEncoder }],
]);
const audioNames = new Map(
  ["u8", "s16", "s32", "f32", "u8-planar", "s16-planar", "s32-planar", "f32-planar"]
    .map((name) => [name, AudioSampleFormat[name.replace(/(^.|-.)/g, (part) => part.at(-1).toUpperCase())]])
    .filter(([, id]) => id !== undefined),
);
const pixelNames = new Map(Object.entries(PixelFormat)
  .filter(([name]) => /^[A-Z][A-Z0-9]+$/.test(name))
  .map(([name, value]) => [name, value]));
const colorNames = [
  { bt709: 1, bt470bg: 5, smpte170m: 6, bt2020: 9, smpte432: 12 },
  { bt709: 1, smpte170m: 6, "iec61966-2-1": 13, linear: 8, pq: 16, hlg: 18 },
  { rgb: 0, bt709: 1, bt470bg: 5, smpte170m: 6, "bt2020-ncl": 9 },
];
const emptyBytes = new Uint8Array();
const ok = (value) => ({ status: Status.Success, value });
const error = (status) => ({ status });
const toBig = (value) => BigInt(value ?? 0);
const lookup = (map, value) => [...map].find(([, id]) => value === id)?.[0];

function requireValue(condition, status = Status.InvalidArgument) {
  if (!condition) throw { status };
}

function exceptionStatus(cause) {
  if (cause?.status) return cause.status;
  switch (cause?.name) {
    case "NotSupportedError": return Status.Unsupported;
    case "InvalidStateError": return Status.InvalidState;
    case "QuotaExceededError": return Status.LimitExceeded;
    case "AbortError": return Status.Cancelled;
    case "TypeError":
    case "RangeError":
    case "DataError": return Status.InvalidArgument;
    default: return Status.Error;
  }
}

function timeValue(value) {
  const number = Number(value ?? 0);
  requireValue(Number.isSafeInteger(number));
  return number;
}

function describeColor(space) {
  if (!space) return { primaries: 2, transfer: 2, matrix: 2, range: 0 };
  return {
    primaries: colorNames[0][space.primaries] ?? 2,
    transfer: colorNames[1][space.transfer] ?? 2,
    matrix: colorNames[2][space.matrix] ?? 2,
    range: space.fullRange == null ? 0 : space.fullRange ? 2 : 1,
  };
}

function configureColor(space) {
  const components = ["primaries", "transfer", "matrix"];
  const color = {};
  for (const [index, key] of components.entries()) {
    const value = space?.[key];
    const name = Object.keys(colorNames[index]).find((name) => colorNames[index][name] === value);
    if (name !== undefined) color[key] = name;
  }
  if (space?.range) color.fullRange = space.range === 2;
  return color;
}

function browserConfig(mode, cfg) {
  requireValue(typeof cfg.codec === "string" && /^[a-zA-Z0-9][a-zA-Z0-9._-]{0,127}$/.test(cfg.codec));
  requireValue(cfg.usage === undefined || cfg.usage === 0, Status.Unsupported);
  requireValue(cfg.hardware !== HardwarePreference.RequireHardware, Status.Unsupported);
  const value = { codec: cfg.codec };
  if (mode.video) {
    const width = cfg.codedWidth ?? cfg.width;
    const height = cfg.codedHeight ?? cfg.height;
    requireValue(Number.isInteger(width) && Number.isInteger(height) && width > 0 && height > 0);
    value.hardwareAcceleration = ({
      [HardwarePreference.PreferHardware]: "prefer-hardware",
      [HardwarePreference.PreferSoftware]: "prefer-software",
    })[cfg.hardware] ?? "no-preference";
    if (mode.decode) {
      value.codedWidth = width;
      value.codedHeight = height;
      value.optimizeForLatency = Boolean(cfg.flags & 1);
      const color = configureColor(cfg.colorSpace);
      if (Object.keys(color).length) value.colorSpace = color;
    } else {
      value.width = width;
      value.height = height;
      if (cfg.displayWidth && cfg.displayHeight) {
        value.displayWidth = cfg.displayWidth;
        value.displayHeight = cfg.displayHeight;
      }
      if (cfg.framerateMilli) value.framerate = cfg.framerateMilli / 1000;
      value.latencyMode = cfg.latencyMode === 1 ? "realtime" : "quality";
      value.alpha = cfg.alpha === 1 || Boolean(cfg.flags & 1) ? "keep" : "discard";
      if (cfg.scalability) value.scalabilityMode = ["", "L1T2", "L1T3"][cfg.scalability];
      if (cfg.contentHint) value.contentHint = ["", "motion", "detail", "text"][cfg.contentHint];
      if (/^avc[13]/.test(cfg.codec)) value.avc = { format: cfg.format ? "annexb" : "avc" };
      if (/^(hvc1|hev1)/.test(cfg.codec)) value.hevc = { format: cfg.format ? "annexb" : "hevc" };
    }
  } else {
    requireValue(cfg.sampleRate > 0 && cfg.channelCount > 0);
    value.sampleRate = cfg.sampleRate;
    value.numberOfChannels = cfg.channelCount;
    if (!mode.decode && cfg.codec.startsWith("mp4a")) value.aac = { format: cfg.format ? "adts" : "aac" };
  }
  if (mode.decode && cfg.description?.byteLength) value.description = cfg.description;
  if (!mode.decode) {
    if (cfg.bitrate) value.bitrate = timeValue(cfg.bitrate);
    value.bitrateMode = ["variable", "constant", "quantizer"][cfg.bitrateMode ?? 0];
  }
  return value;
}

function closeCodec(codec) {
  if (codec?.state !== "closed") codec?.close();
}

class EventQueue {
  constructor(capacity, signal) {
    this.capacity = capacity;
    this.signal = signal;
    this.records = [];
    this.reserved = 0;
    this.woken = false;
  }

  reserve(count = 1) {
    requireValue(this.records.length + this.reserved + count <= this.capacity, Status.LimitExceeded);
    this.reserved += count;
  }

  push(record, { reserved = false, mailbox, cleanup, deliver } = {}) {
    const index = mailbox ? this.records.findIndex((item) => item.mailbox === mailbox) : -1;
    if (index >= 0) {
      this.records[index].record = record;
    } else {
      if (reserved) this.reserved -= 1;
      this.records.push({ record, cleanup, mailbox, deliver });
    }
    this.signal();
  }

  remove(predicate) {
    const removed = this.records.filter(({ record }) => predicate(record));
    this.records = this.records.filter(({ record }) => !predicate(record));
    for (const { cleanup } of removed) cleanup?.();
  }

  reasons() {
    const reasons = (this.records.length ? WaitReasons.Events : 0) | (this.woken ? WaitReasons.Woken : 0);
    this.woken = false;
    return reasons;
  }
}

class Codec {
  constructor(host, instance, kind, handle) {
    this.host = host;
    this.instance = instance;
    this.mode = modes.get(kind);
    this.kind = kind;
    this.handle = handle;
    this.epoch = 1;
    this.configSerial = 0;
    this.activeSerial = 0;
    this.openFrames = 0;
    this.queue = [];
    this.inputs = [];
    this.pending = 0;
    this.pendingLimit = 4;
    this.outputLimit = this.mode.decode ? 12 : 16;
    this.unread = new Map();
    this.decoderConfigs = new Map();
    this.nextChunk = 1n;
    this.framesSinceKey = 0;
    this.needsKey = true;
    this.blocked = false;
    this.processing = false;
    this.closed = false;
    this.generation = 0;
  }

  get type() { return this.mode.decode ? "Decoder" : "Encoder"; }
  get constructorForMode() { return this.host.globals[this.mode.ctor]; }

  emit(suffix, info, options = {}, configSerial = this.activeSerial) {
    this.host.emit(this.instance, EventType[this.type + suffix], this.handle, this.epoch, configSerial, info, options);
  }

  configure(cfg) {
    const options = this.host.config(this.kind, cfg);
    const avc = this.mode.video && this.mode.decode ? inspectAvcConfig(options) : undefined;
    this.instance.events.reserve();
    this.configSerial += 1;
    this.latest = { cfg, options, avc, serial: this.configSerial };
    this.queue.push({ operation: "configure", config: this.latest });
    this.needsKey = true;
    this.schedule();
    return this.configSerial;
  }

  occupancy() { return this.mode.decode ? this.openFrames : this.unread.size; }

  isStalled() {
    const outputs = this.occupancy();
    return outputs > 0 && outputs + this.reservedOutputs >= this.outputLimit;
  }

  get reservedOutputs() {
    return !this.mode.video && !this.mode.decode ? 0 : this.inputs.length;
  }

  updateWritable() {
    const full = this.isStalled();
    if (full && !this.stalled) {
      this.stalled = true;
      this.emit("Stalled", this.state(), { mailbox: this.handle + ":stall" });
    }
    if (!full && (this.blocked || this.stalled) && this.pending + this.browserDepth < this.pendingLimit) {
      this.blocked = false;
      this.stalled = false;
      this.emit("Writable", this.state(), { mailbox: this.handle + ":writable" });
    }
  }

  submit(input) {
    requireValue(this.latest, Status.InvalidState);
    if (this.mode.decode) {
      requireValue(!this.needsKey || (input.flags & ChunkFlags.Key), Status.KeyRequired);
      timeValue(input.timestamp);
      if (input.flags & ChunkFlags.HasDuration) requireValue(timeValue(input.duration) >= 0);
      requireValue(input.data.byteLength > 0);
      requireValue(input.data.byteLength <= this.host.limits.chunkBytes, Status.LimitExceeded);
    }
    if (this.pending + this.browserDepth >= this.pendingLimit || this.occupancy() >= this.outputLimit) {
      this.blocked = true;
      this.updateWritable();
      return error(Status.WouldBlock);
    }
    if (this.latest.avc) {
      const info = inspectAvcChunk(input.data, this.latest.options, this.latest.avc);
      const config = this.latest.avc;
      if (info.referenceDepth !== undefined) config.referenceDepth = Math.max(config.referenceDepth ?? 0, info.referenceDepth);
      if (info.reorderDepth !== undefined) config.reorderDepth = Math.max(config.reorderDepth ?? 0, info.reorderDepth);
      if (this.latest === this.applied) this.outputLimit = Math.max(this.outputLimit, this.minimumOutputDepth(this.latest));
    }
    this.needsKey = false;
    this.pending += 1;
    this.queue.push({ operation: "input", input });
    this.schedule();
    return ok();
  }

  drain(tag) {
    requireValue(this.latest, Status.InvalidState);
    this.instance.events.reserve();
    this.queue.push({ operation: "drain", tag: toBig(tag), serial: this.configSerial });
    this.needsKey = this.mode.decode;
    this.schedule();
  }

  setRates(bitrate, framerateMilli) {
    requireValue(!this.mode.decode && this.latest && bitrate > 0);
    requireValue(this.queue.length < this.host.limits.events, Status.LimitExceeded);
    this.queue.push({ operation: "rates", bitrate, framerateMilli });
    this.schedule();
  }

  flags() {
    const values = this.mode.decode ? DecoderStateFlags : EncoderStateFlags;
    const work = this.activeWork ? [this.activeWork, ...this.queue] : this.queue;
    return (this.mode.decode && this.needsKey ? DecoderStateFlags.KeyRequired : 0)
      | (this.stalled ? values.StalledOnOutputs : 0)
      | (work.some((item) => item.operation === "drain") ? values.Draining : 0)
      | (work.some((item) => item.operation === "configure") ? values.ConfigurePending : 0);
  }

  state() {
    return {
      state: this.latest ? DecoderStateValue.Configured : DecoderStateValue.Unconfigured,
      flags: this.flags(), supportClass: this.latest ? SupportClass.Unknown : SupportClass.None,
      epoch: this.epoch, configSerial: this.configSerial,
      pendingChunks: this.pending + this.browserDepth, maxPendingChunks: this.pendingLimit,
      pendingFrames: this.pending + this.browserDepth, maxPendingFrames: this.pendingLimit,
      maxOpenFrames: this.outputLimit, openFrames: this.openFrames,
      unreadChunks: this.unread.size, maxUnreadChunks: this.outputLimit,
      needsKey: Number(this.needsKey), keyRequired: Number(this.needsKey),
      reorderDepth: this.mode.video ? this.applied?.avc?.reorderDepth ?? REORDER_UNKNOWN : 0,
    };
  }

  cancel({ destroy = false, failure = false } = {}) {
    this.cancelling = true;
    this.generation += 1;
    closeCodec(this.codec);
    this.codec = undefined;
    this.session = undefined;
    const work = this.activeWork ? [this.activeWork, ...this.queue] : this.queue;
    this.activeWork = undefined;
    this.queue = [];
    this.inputs = [];
    this.pending = 0;
    this.stalled = false;
    this.blocked = false;
    this.processing = false;
    this.needsKey = true;
    if (!failure) {
      this.instance.events.remove((record) => record.object === this.handle
        && (destroy || record.header.type !== EventType.DrainCompleted));
    }
    for (const item of work) {
      if (item.operation === "configure") this.instance.events.reserved -= 1;
      if (item.operation === "input") item.input.release?.();
      if (item.operation === "drain") {
        if (destroy) {
          this.instance.events.reserved -= 1;
        } else {
          this.host.emit(this.instance, EventType.DrainCompleted, this.handle, this.epoch, item.serial,
            { tag: item.tag, status: Status.Cancelled }, { reserved: true });
        }
      }
    }
    if (destroy) {
      for (const serial of this.unread.keys()) this.dropChunk(serial);
      this.decoderConfigs.clear();
    }
    this.epoch += 1;
    if (destroy) this.closed = true;
    this.cancelling = false;
  }

  reset() {
    const pending = this.activeWork?.config === this.latest
      || this.queue.some((item) => item.config === this.latest && item.operation === "configure");
    this.cancel();
    this.interrupted = false;
    if (pending && this.latest) {
      this.instance.events.reserve();
      this.queue.push({ operation: "configure", config: this.latest });
    }
    this.schedule();
    return this.epoch;
  }

  dropChunk(serial) {
    const item = this.unread.get(serial);
    if (!item) return;
    this.unread.delete(serial);
    this.host.unreadBytes -= item.chunk.byteLength;
  }

  fail(cause) {
    try {
      this.host.onError?.(cause, { codec: this.handle, kind: this.kind, epoch: this.epoch, configSerial: this.activeSerial });
    } catch {
      // Diagnostics cannot affect codec state.
    }
    const name = cause?.name;
    const serial = this.activeWork?.config?.serial ?? this.activeSerial;
    this.cancel({ failure: true });
    if (this.mode.decode && (name === "EncodingError" || name === "QuotaExceededError" || name === "DataError")) {
      this.interrupted = true;
      this.emit("Interrupted", {
        reason: name === "QuotaExceededError" ? InterruptionReason.Reclaimed : InterruptionReason.DataError,
      }, { mailbox: this.handle + ":interrupt" }, serial);
    } else {
      this.interrupted = false;
      this.latest = undefined;
      const errorClass = ({
        [Status.Unsupported]: ErrorClass.Unsupported, [Status.LimitExceeded]: ErrorClass.Resource,
        [Status.InvalidArgument]: ErrorClass.Data,
      })[exceptionStatus(cause)] ?? ErrorClass.Internal;
      this.emit("Error", { errorClass },
        { mailbox: this.handle + ":error" }, serial);
    }
  }

  open(config) {
    const token = {};
    const codec = new this.constructorForMode({
      output: (output, metadata) => {
        if (this.session !== token) return output.close?.();
        try {
          if (this.mode.decode) this.decoded(output);
          else this.encoded(output, metadata);
        } catch (cause) {
          output.close?.();
          this.fail(cause);
        }
      },
      error: (cause) => { if (this.session === token) this.fail(cause); },
    });
    try {
      codec.configure(config.options);
    } catch (cause) {
      closeCodec(codec);
      throw cause;
    }
    codec.addEventListener("dequeue", () => {
      if (this.session !== token) return;
      this.updateWritable();
      this.schedule();
    });
    this.framesSinceKey = 0;
    this.session = token;
    this.codec = codec;
    this.applied = config;
    this.activeSerial = config.serial;
    this.interrupted = false;
  }

  get browserDepth() { return this.codec?.[this.mode.decode ? "decodeQueueSize" : "encodeQueueSize"] ?? 0; }

  schedule() {
    if (this.closed || this.processing) return;
    this.processing = true;
    const generation = this.generation;
    queueMicrotask(() => this.pump(generation));
  }

  minimumOutputDepth(config) {
    const reorderDepth = config.avc?.reorderDepth ?? config.avc?.referenceDepth ?? 0;
    return Math.max(12, reorderDepth + this.pendingLimit + 2);
  }

  async pump(generation) {
    try {
      while (generation === this.generation && this.queue.length) {
        const item = this.queue[0];
        if (item.operation === "input" && (this.occupancy() + this.reservedOutputs >= this.outputLimit
          || this.browserDepth >= this.pendingLimit)) {
          this.updateWritable();
          break;
        }
        this.activeWork = this.queue.shift();
        if (item.operation === "configure") {
          if (this.codec) await this.codec.flush();
          if (generation !== this.generation) return;
          const support = await this.constructorForMode.isConfigSupported(item.config.options);
          if (generation !== this.generation) return;
          requireValue(support.supported, Status.Unsupported);
          closeCodec(this.codec);
          this.inputs = [];
          this.pendingLimit = Math.min(8, Math.max(1,
            item.config.cfg.maxPendingChunks || item.config.cfg.maxPendingFrames || 4));
          this.outputLimit = Math.max(this.minimumOutputDepth(item.config), Math.min(32,
            item.config.cfg.maxOpenFrames || item.config.cfg.maxOpenData || item.config.cfg.maxUnreadChunks || this.outputLimit));
          this.open(item.config);
          this.emit("Configured", { ...this.state(), supportClass: SupportClass.Unknown }, { reserved: true });
        } else if (item.operation === "input") {
          if (!this.codec) this.open(this.latest);
          requireValue(this.inputs.length < 65536, Status.LimitExceeded);
          this.inputs.push(item.input);
          this.pending -= 1;
          if (this.mode.decode) {
            const ctor = this.mode.video ? "EncodedVideoChunk" : "EncodedAudioChunk";
            const chunk = new this.host.globals[ctor]({
              data: item.input.data,
              type: item.input.flags & ChunkFlags.Key ? "key" : "delta",
              timestamp: timeValue(item.input.timestamp),
              duration: item.input.flags & ChunkFlags.HasDuration ? timeValue(item.input.duration) : undefined,
              transfer: [item.input.data.buffer],
            });
            item.input.data = undefined;
            this.codec.decode(chunk);
          } else {
            const interval = this.applied.cfg.keyFrameInterval;
            if (this.mode.video && interval && this.framesSinceKey >= interval) item.input.options.keyFrame = true;
            if (item.input.options?.keyFrame) this.framesSinceKey = 0;
            this.codec.encode(item.input.frame, item.input.options);
            this.framesSinceKey += 1;
            item.input.release();
            item.input.release = undefined;
          }
        } else if (item.operation === "drain") {
          if (this.codec) await this.codec.flush();
          if (generation !== this.generation) return;
          this.inputs = [];
          this.host.emit(this.instance, EventType.DrainCompleted, this.handle, this.epoch, item.serial,
            { tag: item.tag, status: Status.Success }, { reserved: true });
        } else if (item.operation === "rates") {
          if (!this.codec) this.open(this.latest);
          if (this.codec) {
            this.applied.options.bitrate = item.bitrate;
            if (item.framerateMilli) this.applied.options.framerate = item.framerateMilli / 1000;
            this.codec.configure(this.applied.options);
          }
        }
        this.activeWork = undefined;
        this.updateWritable();
      }
    } catch (cause) {
      if (generation === this.generation) this.fail(cause);
    } finally {
      if (generation === this.generation) this.processing = false;
    }
  }

  inputAt(timestamp) {
    let index = this.inputs.findIndex((item) => timeValue(item.timestamp) === timestamp);
    if (index < 0 && !this.mode.video) index = this.inputs.findIndex((item) => timeValue(item.timestamp) <= timestamp);
    return index < 0 ? {} : this.inputs.splice(index, 1)[0];
  }

  decoded(frame) {
    const input = this.inputAt(frame.timestamp);
    if (input.flags & ChunkFlags.DecodeOnly) {
      frame.close();
      this.schedule();
      return;
    }
    if (this.mode.video) {
      if (frame.codedWidth > this.applied.options.codedWidth || frame.codedHeight > this.applied.options.codedHeight) {
        throw Object.assign(new Error(`Decoded frame ${frame.codedWidth}x${frame.codedHeight} exceeds the configured bound ${this.applied.options.codedWidth}x${this.applied.options.codedHeight}`),
          { status: Status.InvalidArgument });
      }
    }
    requireValue(this.openFrames < this.outputLimit, Status.LimitExceeded);
    const info = this.host.frameInfo(this.mode.video, frame, input.cookie);
    const handle = this.host.newFrame(this.instance, this.mode.video, frame, info, this);
    this.openFrames += 1;
    this.host.emit(this.instance, this.mode.video ? EventType.VideoFrameOutput : EventType.AudioDataOutput,
      this.handle, this.epoch, this.activeSerial, { frame: handle, data: handle, info },
      { cleanup: () => this.host.closeFrame(handle) });
    this.updateWritable();
    this.schedule();
  }

  encoded(chunk, metadata) {
    const input = this.inputAt(chunk.timestamp);
    requireValue(this.unread.size < this.outputLimit && this.host.unreadBytes + chunk.byteLength <= this.host.limits.unreadBytes,
      Status.LimitExceeded);
    if (metadata?.decoderConfig) {
      const cfg = metadata.decoderConfig;
      const description = cfg.description ? new Uint8Array(cfg.description).slice() : emptyBytes;
      this.decoderConfigs.set(this.activeSerial, description);
      if (this.decoderConfigs.size > this.host.limits.events) this.decoderConfigs.delete(this.decoderConfigs.keys().next().value);
      this.emit("ConfigChanged", { colorSpace: describeColor(cfg.colorSpace), alpha: Number(Boolean(metadata.alphaSideData)) });
    }
    const serial = this.nextChunk++;
    const pending = { chunk, delivered: false };
    this.unread.set(serial, pending);
    this.host.unreadBytes += chunk.byteLength;
    this.host.emit(this.instance, EventType.EncodedChunkOutput, this.handle, this.epoch, this.activeSerial, {
      chunkSerial: serial, byteLength: chunk.byteLength, timestamp: toBig(chunk.timestamp),
      duration: toBig(chunk.duration), cookie: toBig(input.cookie), temporalLayerId: metadata?.svc?.temporalLayerId ?? 0,
      flags: (chunk.type === "key" ? ChunkFlags.Key : 0) | (chunk.duration == null ? 0 : ChunkFlags.HasDuration),
    }, { cleanup: () => this.dropChunk(serial), deliver: () => { pending.delivered = true; } });
    this.updateWritable();
    this.schedule();
  }
}

function detectRgbCopy(globals) {
  if (!globals.VideoFrame) return false;
  let frame;
  try {
    frame = new globals.VideoFrame(new Uint8Array(6), {
      format: "I420", codedWidth: 2, codedHeight: 2, timestamp: 0,
    });
    return frame.allocationSize({ format: "RGBA" }) === 16;
  } catch {
    return false;
  } finally {
    frame?.close();
  }
}

function videoBackingBytes(frame, { codedWidth, codedHeight, bitDepth }) {
  try {
    return frame.allocationSize({ rect: { x: 0, y: 0, width: codedWidth, height: codedHeight } });
  } catch {
    return codedWidth * codedHeight * (bitDepth > 8 ? 8 : 4);
  }
}

const browserDefaults = Object.freeze({
  instances: 16, codecs: 16, frames: 128, handles: 512, events: 256, supportQueries: 32,
  chunkBytes: 16 * 1024 * 1024, unreadBytes: 32 * 1024 * 1024,
  frameBytes: 256 * 1024 * 1024, maxPixels: 4096 * 2304,
});

const eventName = new Map(Object.entries(EventType).map(([name, type]) => [type, name + "Event"]));

/** One host per guest scope. Keep this on a worker that never executes guest code. */
export class BrowserMediaHost {
  constructor({ globals = globalThis, signal = () => {}, audio, images, limits, policy, now, onError } = {}) {
    this.globals = globals;
    this.signal = signal;
    this.audio = audio;
    this.images = images;
    this.policy = policy;
    this.onError = onError;
    this.limits = { ...browserDefaults, ...limits };
    this.objects = new Map();
    this.nextHandle = 1;
    this.unreadBytes = 0;
    this.frames = 0;
    this.frameBytes = 0;
    this.now = now ?? audioTime;
    this.rgbCopy = detectRgbCopy(globals);
  }

  execute(operation, args) {
    if (!operations.has(operation)) return error(Status.Unimplemented);
    try {
      const value = this[operation](...args);
      return operation === "submitDecode" || operation === "submitEncode" || operation === "poll"
        || operation === "getSupport" || operation === "copyVideo" ? value : ok(value);
    } catch (cause) {
      return error(exceptionStatus(cause));
    }
  }

  add(kind, value, instance) {
    requireValue(this.objects.size < this.limits.handles && this.nextHandle <= 0xffffffff, Status.LimitExceeded);
    const handle = this.nextHandle++;
    this.objects.set(handle, { kind, value, instance });
    instance?.children.add(handle);
    return handle;
  }

  get(handle, kind) {
    const item = this.objects.get(handle);
    requireValue(item && item.kind === kind, Status.InvalidHandle);
    return item.value;
  }

  remove(handle) {
    const item = this.objects.get(handle);
    if (!item) return;
    this.objects.delete(handle);
    item.instance?.children.delete(handle);
  }

  features() {
    const flags = [];
    for (const mode of modes.values()) {
      if (typeof this.globals[mode.ctor] === "function" && this.policy?.feature?.(mode.feature) !== false) {
        flags.push(mode.feature);
      }
    }
    if (this.globals.VideoFrame?.prototype.copyTo) flags.push(FeatureName.VideoFrameCopyTo);
    if (this.rgbCopy) flags.push(FeatureName.VideoFrameCopyToRGBA);
    if (this.images) flags.push(FeatureName.ExternalImage);
    if (this.audio) flags.push(FeatureName.AudioOutput);
    return flags.filter((feature) => this.policy?.feature?.(feature) !== false).sort((a, b) => a - b);
  }

  createInstance(descriptor) {
    requireValue(descriptor.abiVersion === ABI_VERSION, Status.Unsupported);
    const available = this.features();
    requireValue(descriptor.requiredFeatures.every((feature) => available.includes(feature)), Status.Unsupported);
    const count = [...this.objects.values()].filter((item) => item.kind === "instance").length;
    requireValue(count < this.limits.instances, Status.LimitExceeded);
    const instance = {
      children: new Set(), cache: new Map(), generation: 1,
      events: new EventQueue(this.limits.events, () => this.signal(instance.handle)),
    };
    instance.handle = this.add("instance", instance);
    return instance.handle;
  }

  destroyInstance(handle) {
    const instance = this.get(handle, "instance");
    instance.closed = true;
    for (const child of instance.children) {
      const item = this.objects.get(child);
      if (item.kind === "codec") this.destroyCodec(child, item.value.kind);
      else if (item.kind === "output") this.destroyOutput(child);
      else this.closeFrame(child, item.kind === "video");
    }
    this.remove(handle);
    this.signal(handle);
  }

  close() {
    for (const [handle, item] of this.objects) {
      if (item.kind === "instance") this.destroyInstance(handle);
    }
    this.audio?.close?.();
    this.images?.close?.();
  }

  emit(instance, type, object, epoch, configSerial, payload, options) {
    if (instance.closed) return;
    const size = layout[eventName.get(type)].size;
    const header = { size, type, source: object, timestamp: this.now(), epoch, configSerial };
    instance.events.push({ object, header, ...payload }, options);
  }

  instanceInfo(handle) {
    const instance = this.get(handle, "instance");
    return {
      hostKind: HostKind.Browser, abiVersion: ABI_VERSION,
      maxChunkBytes: this.limits.chunkBytes, maxPendingRequests: this.limits.events,
      defaultMaxOpenFrames: 12, maxSupportQueries: this.limits.supportQueries,
      capabilityGeneration: instance.generation,
    };
  }

  poll(handle, capacity) {
    const { events } = this.get(handle, "instance");
    const records = [];
    let written = 0;
    while (events.records.length) {
      const { record: next, deliver } = events.records[0];
      if (written + next.header.size > capacity) break;
      deliver?.();
      records.push(next);
      events.records.shift();
      written += next.header.size;
    }
    if (!written && events.records.length) return { status: Status.BufferTooSmall, value: events.records[0].record.header.size };
    return ok({ records, written });
  }

  reasons(handle) { return this.get(handle, "instance").events.reasons(); }

  wake(handle) {
    const { events } = this.get(handle, "instance");
    events.woken = true;
    events.signal();
  }

  time(handle) {
    this.get(handle, "instance");
    return this.now();
  }

  config(kind, cfg) {
    const mode = modes.get(kind);
    requireValue(mode && this.features().includes(mode.feature), Status.Unsupported);
    requireValue(this.policy?.codec?.(kind, cfg.codec) !== false, Status.Denied);
    const options = browserConfig(mode, cfg);
    if (mode.video) requireValue((options.width ?? options.codedWidth) * (options.height ?? options.codedHeight)
      <= this.limits.maxPixels, Status.LimitExceeded);
    else requireValue(options.numberOfChannels <= 32 && options.sampleRate <= 384000, Status.LimitExceeded);
    return options;
  }

  supportKey(query) { return [query.kind, query.codec, query.hardware, query.usage, query.colorSpace?.transfer].join(":"); }

  supportConfig(query) {
    const mode = modes.get(query.kind);
    const options = mode?.video
      ? { ...query, codedWidth: query.codedWidth || 64, codedHeight: query.codedHeight || 64 }
      : { ...query, sampleRate: query.sampleRate || 48000, channelCount: query.channelCount || 2 };
    return this.config(query.kind, options);
  }

  getSupport(handle, query) {
    const instance = this.get(handle, "instance");
    const result = { supportClass: SupportClass.None, generation: instance.generation };
    try {
      this.supportConfig(query);
    } catch (cause) {
      if (cause?.status === Status.InvalidArgument) throw cause;
      return ok(result);
    }
    const key = this.supportKey(query);
    const entries = instance.cache.get(key);
    if (!entries) return { status: Status.Pending, value: result };
    const keys = ["codedWidth", "codedHeight", "framerateMilli", "bitrate", "sampleRate", "channelCount"];
    const found = entries.filter((entry) => keys.every((name) => entry[name] >= query[name]))
      .sort((left, right) => left.codedWidth * left.codedHeight - right.codedWidth * right.codedHeight
        || left.framerateMilli - right.framerateMilli || left.bitrate - right.bitrate)[0];
    if (found?.supported) result.supportClass = SupportClass.Unknown;
    return ok(result);
  }

  requestSupport(handle, queries, tag) {
    const instance = this.get(handle, "instance");
    requireValue(queries.length > 0 && queries.length <= this.limits.supportQueries);
    instance.events.reserve();
    void Promise.all(queries.map(async (query) => {
      let supported = false;
      try {
        const options = this.supportConfig(query);
        supported = (await this.globals[modes.get(query.kind).ctor].isConfigSupported(options)).supported;
      } catch {
        // The browser rejected the request or the embedder forbids it.
      }
      return { ...query, supported };
    })).then((entries) => {
      if (instance.closed) return;
      for (const entry of entries) {
        const key = this.supportKey(entry);
        if (!instance.cache.has(key) && instance.cache.size >= this.limits.supportQueries * 4) {
          instance.cache.delete(instance.cache.keys().next().value);
        }
        const previous = instance.cache.get(key) ?? [];
        instance.cache.set(key, [entry, ...previous].slice(0, this.limits.supportQueries));
      }
      instance.generation += 1;
      this.emit(instance, EventType.SupportAnswered, handle, 0, 0, { tag }, { reserved: true });
      this.emit(instance, EventType.CapabilitiesChanged, handle, 0, 0,
        { generation: instance.generation }, { mailbox: "capabilities" });
    });
  }

  createCodec(handle, kind) {
    const instance = this.get(handle, "instance");
    requireValue(this.features().includes(modes.get(kind)?.feature), Status.Unsupported);
    const count = [...this.objects.values()].filter((item) => item.kind === "codec").length;
    requireValue(count < this.limits.codecs, Status.LimitExceeded);
    const codec = new Codec(this, instance, kind);
    codec.handle = this.add("codec", codec, instance);
    return codec.handle;
  }

  codecFor(handle, kind) {
    const codec = this.get(handle, "codec");
    requireValue(codec.kind === kind, Status.InvalidHandle);
    return codec;
  }

  configureCodec(handle, kind, config) { return this.codecFor(handle, kind).configure(config); }
  codecState(handle, kind) { return this.codecFor(handle, kind).state(); }
  drainCodec(handle, kind, tag) { this.codecFor(handle, kind).drain(tag); }
  resetCodec(handle, kind) { return this.codecFor(handle, kind).reset(); }
  setRates(handle, kind, bitrate, rate) { this.codecFor(handle, kind).setRates(bitrate, rate); }
  destroyCodec(handle, kind) {
    this.codecFor(handle, kind).cancel({ destroy: true });
    this.remove(handle);
  }

  submitDecode(handle, kind, input) { return this.codecFor(handle, kind).submit(input); }

  submitEncode(handle, kind, frameHandle, options) {
    const codec = this.codecFor(handle, kind);
    const frame = this.get(frameHandle, codec.mode.video ? "video" : "audio");
    const encode = {};
    if (codec.mode.video) {
      encode.keyFrame = Boolean(options.flags & EncodeFlags.KeyFrame);
      if (options.flags & EncodeFlags.HasQuantizer) {
        const name = codec.latest?.options.codec.split(".")[0];
        const member = { avc1: "avc", avc3: "avc", hvc1: "hevc", hev1: "hevc", vp09: "vp9", av01: "av1" }[name];
        requireValue(member, Status.Unsupported);
        requireValue(options.quantizer <= (member === "avc" || member === "hevc" ? 51 : 255));
        encode[member] = { quantizer: options.quantizer };
      }
    }
    frame.refs += 1;
    const input = {
      frame: frame.resource, timestamp: frame.info.timestamp, cookie: options.cookie,
      options: codec.mode.video ? encode : undefined, release: () => this.releaseFrame(frame),
    };
    try {
      const result = codec.submit(input);
      if (result.status === Status.Success) return result;
    } catch (cause) {
      input.release();
      throw cause;
    }
    input.release();
    return error(Status.WouldBlock);
  }

  readChunk(handle, kind, serial, capacity) {
    const codec = this.codecFor(handle, kind);
    const item = codec.unread.get(serial);
    requireValue(item?.delivered, Status.NotFound);
    const { chunk } = item;
    if (capacity < chunk.byteLength) return { size: chunk.byteLength };
    const bytes = new Uint8Array(chunk.byteLength);
    chunk.copyTo(bytes);
    codec.dropChunk(serial);
    codec.updateWritable();
    codec.schedule();
    return { bytes, size: bytes.byteLength };
  }

  decoderConfig(handle, kind, serial, capacity) {
    const bytes = this.codecFor(handle, kind).decoderConfigs.get(serial);
    requireValue(bytes, Status.NotFound);
    return { size: bytes.byteLength, bytes: capacity >= bytes.byteLength ? bytes : undefined };
  }

  frameInfo(video, frame, cookie) {
    const timing = { timestamp: toBig(frame.timestamp), duration: toBig(frame.duration), cookie: toBig(cookie) };
    if (!video) {
      return {
        ...timing, flags: AudioDataFlags.HasDuration, format: audioNames.get(frame.format) ?? AudioSampleFormat.F32Planar,
        sampleRate: Math.round(frame.sampleRate), channelCount: frame.numberOfChannels, frameCount: frame.numberOfFrames,
      };
    }
    const flags = (frame.duration == null ? 0 : VideoFrameFlags.HasDuration)
      | (frame.flip ? VideoFrameFlags.Flip : 0)
      | (frame.format ? VideoFrameFlags.Readable : 0)
      | (this.rgbCopy ? VideoFrameFlags.ReadableRGBA : 0)
      | (this.images ? VideoFrameFlags.Importable : 0)
      | (/A$|RGBA|BGRA/.test(frame.format ?? "") ? VideoFrameFlags.HasAlpha : 0);
    return {
      ...timing, flags, format: pixelNames.get(frame.format) ?? PixelFormat.Opaque,
      codedWidth: frame.codedWidth, codedHeight: frame.codedHeight,
      visibleX: frame.visibleRect.x, visibleY: frame.visibleRect.y,
      visibleWidth: frame.visibleRect.width, visibleHeight: frame.visibleRect.height,
      displayWidth: frame.displayWidth, displayHeight: frame.displayHeight, rotation: frame.rotation ?? 0,
      colorSpace: describeColor(frame.colorSpace),
      bitDepth: frame.format?.endsWith("12") ? 12 : frame.format?.endsWith("10") ? 10 : 8,
    };
  }

  newFrame(instance, video, resource, info, codec) {
    const bytes = video ? videoBackingBytes(resource, info)
      : info.frameCount * info.channelCount * 4;
    requireValue(this.frames < this.limits.frames && this.frameBytes + bytes <= this.limits.frameBytes, Status.LimitExceeded);
    const frame = { instance, resource, info, refs: 1, codec, bytes };
    const handle = this.add(video ? "video" : "audio", frame, instance);
    this.frames += 1;
    this.frameBytes += bytes;
    return handle;
  }

  createVideo(handle, descriptor, data) {
    const instance = this.get(handle, "instance");
    const format = lookup(pixelNames, descriptor.format);
    requireValue(format && this.globals.VideoFrame, Status.Unsupported);
    requireValue(descriptor.planeCount <= 4);
    requireValue(descriptor.codedWidth > 0 && descriptor.codedHeight > 0
      && descriptor.codedWidth * descriptor.codedHeight <= this.limits.maxPixels);
    const options = {
      format, codedWidth: descriptor.codedWidth, codedHeight: descriptor.codedHeight,
      timestamp: timeValue(descriptor.timestamp), rotation: descriptor.rotation || 0,
      flip: Boolean(descriptor.flags & VideoFrameFlags.Flip),
    };
    if (descriptor.flags & VideoFrameFlags.HasDuration) options.duration = timeValue(descriptor.duration);
    if (descriptor.visibleRect.width && descriptor.visibleRect.height) options.visibleRect = descriptor.visibleRect;
    if (descriptor.displayWidth && descriptor.displayHeight) {
      options.displayWidth = descriptor.displayWidth;
      options.displayHeight = descriptor.displayHeight;
    }
    if (descriptor.planeCount) options.layout = descriptor.planes.slice(0, descriptor.planeCount);
    const color = configureColor(descriptor.colorSpace);
    if (Object.keys(color).length) options.colorSpace = color;
    const frame = new this.globals.VideoFrame(data, options);
    try {
      return this.newFrame(instance, true, frame, this.frameInfo(true, frame, descriptor.cookie));
    } catch (cause) {
      frame.close();
      throw cause;
    }
  }

  createAudio(handle, descriptor, data) {
    const instance = this.get(handle, "instance");
    const format = lookup(audioNames, descriptor.format || AudioSampleFormat.F32);
    requireValue(format && this.globals.AudioData, Status.Unsupported);
    requireValue(descriptor.frameCount > 0 && descriptor.channelCount > 0 && descriptor.channelCount <= 32);
    const frame = new this.globals.AudioData({
      data, format, sampleRate: descriptor.sampleRate, numberOfFrames: descriptor.frameCount,
      numberOfChannels: descriptor.channelCount, timestamp: timeValue(descriptor.timestamp),
    });
    try {
      return this.newFrame(instance, false, frame, this.frameInfo(false, frame, descriptor.cookie));
    } catch (cause) {
      frame.close();
      throw cause;
    }
  }

  getFrameInfo(handle, video) { return this.get(handle, video ? "video" : "audio").info; }

  cloneFrame(handle, video) {
    const kind = video ? "video" : "audio";
    const frame = this.get(handle, kind);
    const clone = this.add(kind, frame, frame.instance);
    frame.refs += 1;
    return clone;
  }

  releaseFrame(frame) {
    frame.refs -= 1;
    if (frame.refs) return;
    if (frame.info.codedWidth) this.images?.closeFrame?.(frame.resource);
    frame.resource.close();
    this.frames -= 1;
    this.frameBytes -= frame.bytes;
    if (frame.codec && !frame.codec.closed) {
      frame.codec.openFrames -= 1;
      if (!frame.codec.cancelling) {
        frame.codec.updateWritable();
        frame.codec.schedule();
      }
    }
  }

  closeFrame(handle, video) {
    const item = this.objects.get(handle);
    if (!item || (item.kind !== "video" && item.kind !== "audio")
      || (video !== undefined && (item.kind === "video") !== video)) return;
    this.remove(handle);
    this.releaseFrame(item.value);
  }

  exportFrame(handle, target) {
    const frame = this.get(handle, "video");
    requireValue(this.images, Status.Unsupported);
    return this.images.export(target, frame.resource);
  }

  videoCopyOptions(frame, options) {
    requireValue(options.planeCount <= 4);
    requireValue(Boolean(options.rect.width) === Boolean(options.rect.height));
    const request = {};
    if (options.rect.width && options.rect.height) request.rect = options.rect;
    if (options.planeCount) request.layout = options.planes.slice(0, options.planeCount);
    if (options.format && options.format !== frame.info.format) {
      const format = lookup(pixelNames, options.format);
      requireValue(this.rgbCopy && ["RGBA", "RGBX", "BGRA", "BGRX"].includes(format), Status.Unsupported);
      request.format = format;
    }
    return request;
  }

  requestPixels(handle, options, tag) {
    const frame = this.get(handle, "video");
    requireValue(this.features().includes(FeatureName.VideoFrameCopyTo), Status.Denied);
    const request = this.videoCopyOptions(frame, options);
    const size = frame.resource.allocationSize(request);
    requireValue(this.frameBytes - (frame.staged?.size ?? 0) + size <= this.limits.frameBytes, Status.LimitExceeded);
    requireValue(!frame.copying, Status.Busy);
    frame.instance.events.reserve();
    if (frame.staged) {
      frame.bytes -= frame.staged.size;
      this.frameBytes -= frame.staged.size;
      frame.staged = undefined;
    }
    frame.copying = true;
    frame.refs += 1;
    this.frameBytes += size;
    const bytes = new Uint8Array(size);
    const key = JSON.stringify(request);
    void Promise.resolve().then(() => frame.resource.copyTo(bytes, request)).then((planes) => {
      frame.staged = { bytes, planes, size, key };
      frame.bytes += size;
      this.emit(frame.instance, EventType.PixelsReady, handle, 0, 0, { tag, status: Status.Success }, { reserved: true });
    }, (cause) => {
      this.frameBytes -= size;
      this.emit(frame.instance, EventType.PixelsReady, handle, 0, 0,
        { tag, status: exceptionStatus(cause) }, { reserved: true });
    }).finally(() => {
      frame.copying = false;
      this.releaseFrame(frame);
    });
  }

  copyVideo(handle, options, capacity, planeCapacity) {
    const frame = this.get(handle, "video");
    requireValue(this.features().includes(FeatureName.VideoFrameCopyTo), Status.Denied);
    const request = this.videoCopyOptions(frame, options);
    const size = frame.resource.allocationSize(request);
    if (!frame.staged || frame.staged.key !== JSON.stringify(request)) return { status: Status.Pending, value: { size } };
    const { bytes, planes } = frame.staged;
    if (capacity < size || planeCapacity < planes.length) return { status: Status.BufferTooSmall, value: { size, count: planes.length } };
    return ok({ bytes, planes, count: planes.length, size });
  }

  copyAudio(handle, options, capacity) {
    const frame = this.get(handle, "audio");
    const format = lookup(audioNames, options.format || frame.info.format) ?? "f32-planar";
    requireValue(!options.format || lookup(audioNames, options.format), Status.Unsupported);
    const request = { planeIndex: options.planeIndex, frameOffset: options.frameOffset };
    if (options.frameCount) request.frameCount = options.frameCount;
    if (format) request.format = format;
    const size = frame.resource.allocationSize(request);
    if (capacity < size) return { size };
    const bytes = new Uint8Array(size);
    frame.resource.copyTo(bytes, request);
    return { size, bytes };
  }

  outputInfo(handle) {
    this.get(handle, "instance");
    requireValue(this.audio, Status.Unsupported);
    return this.audio.getInfo();
  }

  createOutput(handle, descriptor) {
    const instance = this.get(handle, "instance");
    requireValue(this.audio, Status.Unsupported);
    const record = { instance, descriptor };
    const output = this.add("output", record, instance);
    try {
      record.stream = this.audio.create(descriptor, {
        stateChanged: (state, deviceGeneration) => {
          if (!this.objects.has(output)) return;
          const position = record.stream?.getPosition();
          this.emit(instance, EventType.AudioOutputStateChanged, output, 0, 0,
            { state, deviceGeneration, ...position }, { mailbox: output + ":state" });
        },
        writable: (freeFrames) => {
          if (!this.objects.has(output)) return;
          this.emit(instance, EventType.AudioOutputWritable, output, 0, 0, { freeFrames }, { mailbox: output + ":writable" });
        },
      });
    } catch (cause) {
      this.remove(output);
      throw cause;
    }
    return output;
  }

  writeOutput(handle, bytes, frames) { return this.get(handle, "output").stream.write(bytes, frames); }
  outputChannels(handle) { return this.get(handle, "output").descriptor.channelCount; }
  writeOutputData(handle, data, offset, count) {
    return this.get(handle, "output").stream.writeData(this.get(data, "audio").resource, offset, count);
  }

  outputOperation(handle, operation, value) {
    requireValue(["getPosition", "start", "pause", "discard", "setVolume"].includes(operation));
    return this.get(handle, "output").stream[operation](value);
  }

  destroyOutput(handle) {
    const { stream, instance } = this.get(handle, "output");
    this.remove(handle);
    stream.close();
    instance.events.remove((record) => record.object === handle);
  }
}

const operations = new Set([
  "features", "createInstance", "destroyInstance", "instanceInfo", "poll", "reasons", "wake", "time",
  "getSupport", "requestSupport", "createCodec", "configureCodec", "codecState", "drainCodec", "resetCodec",
  "setRates", "destroyCodec", "submitDecode", "submitEncode", "readChunk", "decoderConfig", "createVideo",
  "createAudio", "getFrameInfo", "cloneFrame", "closeFrame", "exportFrame", "requestPixels", "copyVideo",
  "copyAudio", "outputInfo", "createOutput", "writeOutput", "outputChannels", "writeOutputData", "outputOperation", "destroyOutput",
]);

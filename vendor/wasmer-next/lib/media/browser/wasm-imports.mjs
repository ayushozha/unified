import {
  ABI_VERSION, CodecKind, EventType, IMPORT_MODULE, MAX_EVENT_SIZE, STRLEN, STYPE_MUST_UNDERSTAND,
  Status, fields, imports, layout,
} from "../js/abi.gen.mjs";

const invalid = () => { throw { status: Status.InvalidArgument }; };
const eventNames = new Map(Object.entries(EventType).map(([name, value]) => [value, name + "Event"]));
const utf8 = new TextDecoder("utf-8", { fatal: true });
const maxInputBytes = 64 * 1024 * 1024;
const copyVideoDefaults = { rect: {}, planeCount: 0, planes: [], format: 0 };
const copyAudioDefaults = { format: 0, planeIndex: 0, frameOffset: 0, frameCount: 0 };

function decodeUtf8(bytes) {
  try {
    return utf8.decode(bytes);
  } catch {
    invalid();
  }
}

function arrayType(type) {
  const match = /^(.+)\[(\d+)\]$/.exec(type);
  return match && [match[1], Number(match[2])];
}

function byteSize(type) {
  if (layout[type]) return layout[type].size;
  if (type === "u8") return 1;
  if (type === "u64" || type === "i64") return 8;
  const array = arrayType(type);
  return array ? byteSize(array[0]) * array[1] : 4;
}

class GuestMemory {
  constructor(memory) {
    this.memory = typeof memory === "function" ? memory : () => memory;
  }

  view(pointer, length) {
    if (!Number.isInteger(length) || length < 0) invalid();
    const buffer = this.memory().buffer;
    const address = pointer >>> 0;
    if ((!address && length) || address > buffer.byteLength || length > buffer.byteLength - address) invalid();
    return new DataView(buffer, address, length);
  }

  bytes(pointer, length) {
    const view = this.view(pointer, length);
    return new Uint8Array(view.buffer, view.byteOffset, view.byteLength);
  }

  readBytes(pointer, length, limit = maxInputBytes) {
    if (length > limit) throw { status: Status.LimitExceeded };
    return this.bytes(pointer, length).slice();
  }

  read(type, pointer) { return this.readValue(type, this.view(pointer, byteSize(type)), 0); }

  readValue(type, view, offset) {
    if (layout[type]) {
      return Object.fromEntries(fields[type].map(([kind, field]) =>
        [field, this.readValue(kind, view, offset + layout[type].offsets[field])]));
    }
    if (type === "u8") return view.getUint8(offset);
    if (type === "u64") return view.getBigUint64(offset, true);
    if (type === "i64") return view.getBigInt64(offset, true);
    const array = arrayType(type);
    if (array) return Array.from({ length: array[1] }, (_, i) => this.readValue(array[0], view, offset + i * byteSize(array[0])));
    return view.getUint32(offset, true);
  }

  write(type, pointer, value) {
    const view = this.view(pointer, byteSize(type));
    this.bytes(pointer, view.byteLength).fill(0);
    this.writeValue(type, view, 0, value);
  }

  writeValue(type, view, offset, value) {
    if (layout[type]) {
      for (const [kind, field] of fields[type]) {
        this.writeValue(kind, view, offset + layout[type].offsets[field], value?.[field]);
      }
    } else if (type === "u8") {
      view.setUint8(offset, value ?? 0);
    } else if (type === "u64" || type === "i64") {
      view.setBigUint64(offset, BigInt(value ?? 0), true);
    } else {
      const array = arrayType(type);
      if (array) {
        for (let i = 0; i < array[1]; i++) {
          this.writeValue(array[0], view, offset + i * byteSize(array[0]), value?.[i]);
        }
      } else {
        view.setUint32(offset, value ?? 0, true);
      }
    }
  }

  chain(pointer) {
    for (let count = 0; pointer; count++) {
      if (count === 16) invalid();
      const item = this.read("ChainedStruct", pointer);
      if (item.sType & STYPE_MUST_UNDERSTAND) throw { status: Status.Unsupported };
      pointer = item.next;
    }
  }

  input(type, pointer) {
    const value = this.read(type, pointer);
    this.chain(value.nextInChain);
    if (value.codec) value.codec = this.string(value.codec, 128);
    if (value.descriptionSize !== undefined) value.description = this.readBytes(value.description, value.descriptionSize, 65536);
    return value;
  }

  string({ data, length }, limit) {
    if (!data) {
      if (length !== 0 && length !== STRLEN) invalid();
      return "";
    }
    if (length === STRLEN) {
      const remaining = Math.min(limit + 1, this.memory().buffer.byteLength - data);
      const bytes = this.bytes(data, remaining);
      const end = bytes.indexOf(0);
      if (end < 0) invalid();
      return decodeUtf8(bytes.slice(0, end));
    }
    if (length > limit) invalid();
    return decodeUtf8(this.bytes(data, length).slice());
  }
}

/**
 * Bind wasmer_media_v0 to one guest worker and memory. The injected call and
 * wait functions talk to the host worker. Only the adapter reads guest memory.
 * `interrupted`, if given, ends wmediaInstanceWaitEvents early once it answers
 * true: the guest's thread has a signal or is ending.
 */
export function createBrowserMediaImports({ memory, call, wait, interrupted }) {
  const guest = new GuestMemory(memory);
  const functions = {};

  function out(operation, args, pointer, type) {
    guest.view(pointer, byteSize(type));
    const result = call(operation, args);
    if (result.status === Status.Success || result.status === Status.Pending) guest.write(type, pointer, result.value);
    return result.status;
  }

  function blob(operation, args, pointer, capacity, sizePointer) {
    const limit = capacity >>> 0;
    guest.view(pointer, limit);
    guest.view(sizePointer, 4);
    const result = call(operation, [...args, limit], limit);
    if (result.status !== Status.Success) return result.status;
    const { size, bytes } = result.value;
    guest.write("u32", sizePointer, size);
    if (!bytes) return Status.BufferTooSmall;
    guest.bytes(pointer, size).set(bytes);
    return Status.Success;
  }

  const plain = (operation, args) => call(operation, args).status;

  functions.wmediaGetVersion = () => ABI_VERSION;
  functions.wmediaHasFeature = (feature) => Number(call("features", []).value?.includes(feature) ?? false);
  functions.wmediaGetFeatures = (capacity, pointer, count) => {
    const size = capacity >>> 0;
    guest.view(pointer, size * 4);
    guest.view(count, 4);
    const result = call("features", []);
    if (result.status !== Status.Success) return result.status;
    const features = result.value;
    guest.write("u32", count, features.length);
    if (!size) return Status.Success;
    if (size < features.length) return Status.BufferTooSmall;
    features.forEach((feature, i) => guest.write("u32", (pointer >>> 0) + i * 4, feature));
    return Status.Success;
  };

  functions.wmediaCreateInstance = (pointer, instance) => {
    const descriptor = guest.input("InstanceDescriptor", pointer);
    const count = descriptor.requiredFeatureCount;
    if (count > 64) invalid();
    const base = descriptor.requiredFeatures;
    guest.view(base, count * 4);
    descriptor.requiredFeatures = Array.from({ length: count }, (_, i) => guest.read("u32", base + i * 4));
    descriptor.applicationId = guest.string(descriptor.applicationId, 256);
    return out("createInstance", [descriptor], instance, "u32");
  };
  functions.wmediaInstanceDestroy = (instance) => plain("destroyInstance", [instance]);
  functions.wmediaInstanceGetInfo = (instance, pointer) => out("instanceInfo", [instance], pointer, "InstanceInfo");
  functions.wmediaInstanceGetTime = (instance, pointer) => out("time", [instance], pointer, "u64");
  functions.wmediaInstanceWake = (instance) => plain("wake", [instance]);
  functions.wmediaInstanceWaitEvents = (instance, timeout, reasons) => {
    guest.view(reasons, 4);
    const result = wait(instance, BigInt.asUintN(64, timeout), interrupted);
    if (result.status === Status.Success) guest.write("u32", reasons, result.value);
    return result.status;
  };
  functions.wmediaInstancePollEvents = (instance, pointer, capacity, written) => {
    const size = capacity >>> 0;
    if ((pointer & 7) !== 0) invalid();
    guest.view(pointer, size);
    guest.view(written, 4);
    if (size < MAX_EVENT_SIZE) {
      guest.write("u32", written, 0);
      return Status.BufferTooSmall;
    }
    const result = call("poll", [instance, size], size);
    if (result.status !== Status.Success) return result.status;
    let address = pointer >>> 0;
    for (const record of result.value.records) {
      guest.write(eventNames.get(record.header.type), address, record);
      address += record.header.size;
    }
    guest.write("u32", written, result.value.written);
    return Status.Success;
  };
  functions.wmediaInstanceGetSupport = (instance, query, info) =>
    out("getSupport", [instance, guest.input("SupportQuery", query)], info, "SupportInfo");
  functions.wmediaInstanceRequestSupport = (instance, count, queries, tag) => {
    if (count <= 0 || count > 64) invalid();
    const size = layout.SupportQuery.size;
    guest.view(queries, count * size);
    const items = Array.from({ length: count }, (_, i) => guest.input("SupportQuery", (queries >>> 0) + size * i));
    return plain("requestSupport", [instance, items, BigInt.asUintN(64, tag)]);
  };

  for (const [type, kind] of [
    ["VideoDecoder", CodecKind.VideoDecode], ["AudioDecoder", CodecKind.AudioDecode],
    ["VideoEncoder", CodecKind.VideoEncode], ["AudioEncoder", CodecKind.AudioEncode],
  ]) {
    const prefix = "wmedia" + type;
    const decode = type.endsWith("Decoder");
    functions["wmediaInstanceCreate" + type] = (instance, pointer) =>
      out("createCodec", [instance, kind], pointer, "u32");
    functions[prefix + "Configure"] = (codec, config, serial) =>
      out("configureCodec", [codec, kind, guest.input(type + "Config", config)], serial, "u32");
    functions[prefix + "GetState"] = (codec, pointer) =>
      out("codecState", [codec, kind], pointer, decode ? "DecoderState" : "EncoderState");
    functions[prefix + "Drain"] = (codec, tag) => plain("drainCodec", [codec, kind, BigInt.asUintN(64, tag)]);
    functions[prefix + "Reset"] = (codec, epoch) => out("resetCodec", [codec, kind], epoch, "u32");
    functions[prefix + "Destroy"] = (codec) => plain("destroyCodec", [codec, kind]);
    if (decode) {
      functions[prefix + "Decode"] = (codec, pointer) => {
        const chunk = guest.input("Chunk", pointer);
        chunk.data = guest.readBytes(chunk.data, chunk.size);
        return plain("submitDecode", [codec, kind, chunk]);
      };
    } else {
      functions[prefix + "Encode"] = (codec, frame, value) => {
        const options = kind === CodecKind.VideoEncode
          ? (value ? guest.input("VideoEncodeOptions", value) : {})
          : { cookie: BigInt.asUintN(64, value) };
        return plain("submitEncode", [codec, kind, frame, options]);
      };
      functions[prefix + "SetRates"] = (codec, bitrate, framerate) => plain("setRates", [codec, kind, bitrate >>> 0, framerate >>> 0]);
      functions[prefix + "ReadChunk"] = (codec, serial, buffer, capacity, size) =>
        blob("readChunk", [codec, kind, BigInt.asUintN(64, serial)], buffer, capacity, size);
      functions[prefix + "GetDecoderConfig"] = (codec, serial, buffer, capacity, size) =>
        blob("decoderConfig", [codec, kind, serial >>> 0], buffer, capacity, size);
    }
  }

  for (const type of ["VideoFrame", "AudioData"]) {
    const video = type === "VideoFrame";
    const prefix = "wmedia" + type;
    functions["wmediaInstanceCreate" + type] = (instance, descriptor, buffer, size, frame) =>
      out(video ? "createVideo" : "createAudio", [instance, guest.input(type + "Descriptor", descriptor),
        guest.readBytes(buffer, size >>> 0)], frame, "u32");
    functions[prefix + "GetInfo"] = (frame, info) => out("getFrameInfo", [frame, video], info, type + "Info");
    functions[prefix + "Clone"] = (frame, clone) => out("cloneFrame", [frame, video], clone, "u32");
    functions[prefix + "Close"] = (frame) => plain("closeFrame", [frame, video]);
  }
  functions.wmediaVideoFrameExport = (frame, target, image) =>
    out("exportFrame", [frame, guest.input("ExternalImageTarget", target)], image, "ExternalImage");
  functions.wmediaVideoFrameRequestPixels = (frame, options, tag) =>
    plain("requestPixels", [frame, options ? guest.input("VideoFrameCopyOptions", options) : copyVideoDefaults, BigInt.asUintN(64, tag)]);
  functions.wmediaVideoFrameCopyTo = (frame, options, buffer, capacity, size, planes, count) => {
    const limit = capacity >>> 0;
    guest.view(buffer, limit);
    guest.view(size, 4);
    const planeCapacity = planes ? Math.min(4, guest.read("u32", count)) : 4;
    if (planes) guest.view(planes, planeCapacity * layout.PlaneLayout.size);
    if (count) guest.view(count, 4);
    const config = options ? guest.input("VideoFrameCopyOptions", options) : copyVideoDefaults;
    const result = call("copyVideo", [frame, config, limit, planeCapacity], limit);
    if (!result.value) return result.status;
    guest.write("u32", size, result.value.size);
    if (count && result.value.count !== undefined) guest.write("u32", count, result.value.count);
    if (result.status === Status.Success) {
      guest.bytes(buffer, result.value.size).set(result.value.bytes);
      if (planes) {
        result.value.planes.forEach((plane, i) => guest.write("PlaneLayout", (planes >>> 0) + i * layout.PlaneLayout.size, plane));
      }
    }
    return result.status;
  };
  functions.wmediaAudioDataCopyTo = (data, options, buffer, capacity, size) =>
    blob("copyAudio", [data, options ? guest.input("AudioDataCopyOptions", options) : copyAudioDefaults],
      buffer, capacity, size);

  functions.wmediaInstanceGetAudioOutputInfo = (instance, pointer) => out("outputInfo", [instance], pointer, "AudioOutputInfo");
  functions.wmediaInstanceCreateAudioOutput = (instance, descriptor, output) =>
    out("createOutput", [instance, guest.input("AudioOutputDescriptor", descriptor)], output, "u32");
  functions.wmediaAudioOutputWrite = (output, pointer, frameCount, written) => {
    const channels = call("outputChannels", [output]);
    if (channels.status !== Status.Success) return channels.status;
    const count = frameCount >>> 0;
    const frames = guest.readBytes(pointer, count * channels.value * 4);
    return out("writeOutput", [output, frames, count], written, "u32");
  };
  functions.wmediaAudioOutputWriteData = (output, data, offset, count, written) =>
    out("writeOutputData", [output, data, offset >>> 0, count >>> 0], written, "u32");
  functions.wmediaAudioOutputGetPosition = (output, position) =>
    out("outputOperation", [output, "getPosition"], position, "AudioPosition");
  functions.wmediaAudioOutputDiscard = (output, discarded) =>
    out("outputOperation", [output, "discard"], discarded, "u64");
  functions.wmediaAudioOutputStart = (output) => plain("outputOperation", [output, "start"]);
  functions.wmediaAudioOutputPause = (output) => plain("outputOperation", [output, "pause"]);
  functions.wmediaAudioOutputSetVolume = (output, gain) => plain("outputOperation", [output, "setVolume", gain]);
  functions.wmediaAudioOutputDestroy = (output) => plain("destroyOutput", [output]);

  const mapped = {};
  for (const entry of imports) {
    const handler = functions[entry.name];
    if (!handler) throw new Error("Missing media import " + entry.name);
    mapped[entry.name] = (...args) => {
      const normalized = args.map((arg, i) => entry.params[i] === "i32" ? arg >>> 0 : arg);
      let result;
      try {
        result = handler(...normalized);
      } catch (cause) {
        if (cause?.status !== undefined) result = cause.status;
        else throw cause;
      }
      return entry.result === null ? undefined : result;
    };
  }
  return { [IMPORT_MODULE]: mapped };
}

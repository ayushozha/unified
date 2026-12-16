import {
  ABI_VERSION, AudioSampleFormat, ChunkFlags, CodecKind, EncodeFlags, EventType, FeatureName, PixelFormat, Status,
  SupportClass, VideoFrameFlags, WaitReasons, layout,
} from "../js/abi.gen.mjs";
import { connectBrowserMedia } from "../browser/media-guest.mjs";

const assert = (condition, message) => { if (!condition) throw new Error(message); };

onmessage = async ({ data: { target, ...connection } }) => {
  const client = connectBrowserMedia({ ...connection, memory: () => guest.memory });
  const imported = client.imports;
  const { instance } = await WebAssembly.instantiateStreaming(fetch("/media-guest.wasm"), imported);
  const guest = instance.exports;
  const view = new DataView(guest.memory.buffer);
  const raw = new Uint8Array(guest.memory.buffer);
  const put = (type, pointer, name, value) => {
    const offset = pointer + layout[type].offsets[name];
    if (typeof value === "bigint") view.setBigUint64(offset, value, true);
    else view.setUint32(offset, value, true);
  };
  const clear = (type, pointer) => raw.fill(0, pointer, pointer + layout[type].size);
  const uint = (pointer) => view.getUint32(pointer, true);
  const u64 = (pointer) => view.getBigUint64(pointer, true);
  const call = (name, expected, ...args) => {
    const result = guest["wmedia" + name](...args);
    assert(result === expected, name + " returned " + result + " instead of " + expected);
  };
  const ok = (name, ...args) => call(name, Status.Success, ...args);
  const config = 128, value = 1024, events = 2048, codecString = 12288, pixels = 16384, blob = 32768, compressed = 65536;
  const text = new TextEncoder();

  put("InstanceDescriptor", config, "abiVersion", ABI_VERSION);
  ok("CreateInstance", config, value);
  const inst = uint(value);
  assert(guest.wmediaGetVersion() === ABI_VERSION, "incorrect ABI version");
  assert(guest.wmediaHasFeature(FeatureName.AudioOutput), "audio bridge did not attach");
  call("InstanceGetInfo", Status.InvalidArgument, inst, raw.length - 1);

  function poll() {
    ok("InstancePollEvents", inst, events, 8192, value);
    const records = [];
    for (let offset = events; offset < events + uint(value); offset += uint(offset)) {
      assert(uint(offset) >= 32 && uint(offset) % 8 === 0, "invalid event size");
      records.push({
        type: uint(offset + 4), source: uint(offset + 12), epoch: uint(offset + 24),
        serial: uint(offset + 28), bytes: raw.slice(offset, offset + uint(offset)),
      });
    }
    return records;
  }

  function awaitEvents(type, source) {
    const records = [];
    for (let i = 0; i < 20; i++) {
      ok("InstanceWaitEvents", inst, 100000000n, value);
      if (uint(value) & WaitReasons.Events) records.push(...poll());
      const found = records.find((record) => record.type === type && (!source || record.source === source));
      if (found) return { found, records };
    }
    throw new Error("Missing event " + type + " from " + source + " received " + records.map((event) => event.type));
  }

  function codecConfig(type, codec, fields) {
    clear(type, config);
    const name = text.encode(codec);
    raw.set(name, codecString);
    put(type, config, "codec", codecString);
    view.setUint32(config + layout[type].offsets.codec + 4, name.length, true);
    for (const [key, val] of Object.entries(fields)) put(type, config, key, val);
  }

  function createCodec(kind) {
    ok("InstanceCreate" + kind, inst, value);
    return uint(value);
  }

  for (const video of [true, false]) {
    const label = video ? "Video" : "Audio";
    const frameType = video ? "VideoFrame" : "AudioData";
    const encKind = label + "Encoder", decKind = label + "Decoder";
    const enc = createCodec(encKind);
    const dec = createCodec(decKind);
    const codec = video ? "vp8" : "opus";
    const configFields = video ? { width: 32, height: 32, framerateMilli: 30000, bitrate: 180000n }
      : { sampleRate: 48000, channelCount: 1, bitrate: 64000n };
    codecConfig("SupportQuery", codec, {
      kind: video ? CodecKind.VideoEncode : CodecKind.AudioEncode,
      codedWidth: video ? 32 : 0, codedHeight: video ? 32 : 0, sampleRate: video ? 0 : 48000,
      channelCount: video ? 0 : 1, bitrate: 64000,
    });
    call("InstanceGetSupport", Status.Pending, inst, config, value);
    ok("InstanceRequestSupport", inst, 1, config, 40n);
    awaitEvents(EventType.SupportAnswered, inst);
    ok("InstanceGetSupport", inst, config, value);
    assert(uint(value + layout.SupportInfo.offsets.supportClass) === SupportClass.Unknown, "browser capability incorrect");

    codecConfig(encKind + "Config", codec, configFields);
    ok(encKind + "Configure", enc, config, value);
    const serial = uint(value);
    assert(serial > 0, "missing encoder configuration serial");
    awaitEvents(EventType.EncoderConfigured, enc);
    if (video) ok("VideoEncoderSetRates", enc, 140000, 24000);
    else ok("AudioEncoderSetRates", enc, 56000);

    const description = frameType + "Descriptor";
    clear(description, config);
    put(description, config, "timestamp", 20000n);
    if (video) {
      put(description, config, "format", PixelFormat.RGBA);
      put(description, config, "codedWidth", 32);
      put(description, config, "codedHeight", 32);
      put(description, config, "flags", VideoFrameFlags.HasDuration);
      put(description, config, "duration", 33333n);
      for (let p = pixels; p < pixels + 4096; p += 4) raw.set([224, 16, 12, 255], p);
    } else {
      put(description, config, "format", AudioSampleFormat.F32);
      put(description, config, "sampleRate", 48000);
      put(description, config, "channelCount", 1);
      put(description, config, "frameCount", 960);
      for (let i = 0; i < 960; i++) view.setFloat32(pixels + i * 4, Math.sin(i * 0.13) * 0.25, true);
    }
    ok("InstanceCreate" + frameType, inst, config, pixels, video ? 4096 : 3840, value);
    const frame = uint(value);
    if (video) {
      assert(guest.wmediaHasFeature(FeatureName.ExternalImage), "image bridge did not attach");
      view.setBigUint64(config, target.id[0], true);
      view.setBigUint64(config + 8, target.id[1], true);
      ok("VideoFrameExport", frame, config, value);
      const exported = [u64(value), u64(value + 8)];
      assert(exported.some((id) => id !== 0n), "empty external image");
      ok("VideoFrameExport", frame, config, value);
      assert(exported[0] === u64(value) && exported[1] === u64(value + 8), "external image token changed");
      clear("VideoEncodeOptions", config);
      put("VideoEncodeOptions", config, "flags", EncodeFlags.KeyFrame);
      put("VideoEncodeOptions", config, "cookie", 1234n);
      ok(encKind + "Encode", enc, frame, config);
    } else {
      ok(encKind + "Encode", enc, frame, 1234n);
    }
    guest["wmedia" + frameType + "Close"](frame);
    ok(encKind + "Drain", enc, 41n);
    const encoded = awaitEvents(EventType.DrainCompleted, enc).records
      .filter((record) => record.type === EventType.EncodedChunkOutput);
    assert(encoded.length > 0, "no encoded chunks for " + codec);
    const configResult = guest["wmedia" + encKind + "GetDecoderConfig"](enc, serial, blob, 32768, value);
    assert(configResult === Status.Success || (video && configResult === Status.NotFound), "no decoder config");
    const descriptionLength = configResult === Status.Success ? uint(value) : 0;

    const decoder = video ? { codedWidth: 32, codedHeight: 32, flags: 1 }
      : { sampleRate: 48000, channelCount: 1, description: blob, descriptionSize: descriptionLength };
    codecConfig(decKind + "Config", codec, decoder);
    ok(decKind + "Configure", dec, config, value);
    awaitEvents(EventType.DecoderConfigured, dec);

    let emitted = false;
    for (const packet of encoded) {
      const info = new DataView(packet.bytes.buffer);
      const offset = layout.EncodedChunkOutputEvent.offsets;
      const id = info.getBigUint64(offset.chunkSerial, true);
      call(encKind + "ReadChunk", Status.BufferTooSmall, enc, id, 0, 0, value);
      const length = uint(value);
      ok(encKind + "ReadChunk", enc, id, compressed, 65536, value);
      assert(uint(value) === length, "encoded chunk length changed");
      call(encKind + "ReadChunk", Status.NotFound, enc, id, compressed, 65536, value);
      clear("Chunk", config);
      put("Chunk", config, "timestamp", info.getBigInt64(offset.timestamp, true));
      put("Chunk", config, "data", compressed);
      put("Chunk", config, "size", length);
      put("Chunk", config, "duration", info.getBigUint64(offset.duration, true));
      put("Chunk", config, "cookie", 72n);
      if (!emitted) call(decKind + "Decode", Status.KeyRequired, dec, config);
      put("Chunk", config, "flags", ChunkFlags.Key | ChunkFlags.HasDuration);
      ok(decKind + "Decode", dec, config);
      emitted = true;
    }
    ok(decKind + "Drain", dec, 42n);
    const outputEvent = video ? EventType.VideoFrameOutput : EventType.AudioDataOutput;
    const output = awaitEvents(EventType.DrainCompleted, dec).records.filter((event) => event.type === outputEvent);
    assert(output.length > 0, "no decoded " + codec);
    const decoded = new DataView(output[0].bytes.buffer).getUint32(32, true);
    ok(frameType + "Clone", decoded, value);
    const clone = uint(value);
    for (const item of output) guest["wmedia" + frameType + "Close"](new DataView(item.bytes.buffer).getUint32(32, true));
    ok(decKind + "Reset", dec, value);
    ok(frameType + "GetInfo", clone, value);
    assert(u64(value + layout[frameType + "Info"].offsets.cookie) === 72n, "decoded output cookie lost");
    if (video) {
      clear("VideoFrameCopyOptions", config);
      put("VideoFrameCopyOptions", config, "format", PixelFormat.RGBA);
      call("VideoFrameCopyTo", Status.Pending, clone, config, pixels, 4096, value, value + 32, value + 16);
      raw[pixels] = 7;
      ok("VideoFrameRequestPixels", clone, config, 43n);
      awaitEvents(EventType.PixelsReady, clone);
      assert(raw[pixels] === 7, "async readback wrote guest memory");
      view.setUint32(value + 16, 0, true);
      call("VideoFrameCopyTo", Status.BufferTooSmall, clone, config, pixels, 4096, value, value + 32, value + 16);
      assert(uint(value + 16) === 1, "required plane layout count missing");
      ok("VideoFrameCopyTo", clone, config, pixels, 4096, value, value + 32, value + 16);
      assert(uint(value) === 4096 && uint(value + 16) === 1 && raw[pixels] > 170, "invalid VP8 pixel copy");
    } else {
      clear("AudioDataCopyOptions", config);
      put("AudioDataCopyOptions", config, "format", AudioSampleFormat.F32Planar);
      ok("AudioDataCopyTo", clone, config, pixels, 8192, value);
      assert(uint(value) > 0 && uint(value) <= 8192, "invalid Opus PCM copy");
    }
    guest["wmedia" + frameType + "Close"](clone);
    call(frameType + "GetInfo", Status.InvalidHandle, clone, value);
    if (video) {
      const length = new DataView(encoded[0].bytes.buffer).getUint32(layout.EncodedChunkOutputEvent.offsets.byteLength, true);
      clear("Chunk", config);
      put("Chunk", config, "data", compressed);
      put("Chunk", config, "size", length);
      put("Chunk", config, "flags", ChunkFlags.Key | ChunkFlags.DecodeOnly);
      ok("VideoDecoderDecode", dec, config);
      ok("VideoDecoderDrain", dec, 44n);
      const decodeOnly = awaitEvents(EventType.DrainCompleted, dec).records;
      assert(decodeOnly.every((record) => record.type !== EventType.VideoFrameOutput), "decode-only chunk emitted a frame");
      put("Chunk", config, "flags", ChunkFlags.Key);
      const held = [];
      const retain = (records) => {
        for (const event of records) {
          if (event.type === EventType.VideoFrameOutput) {
            held.push(new DataView(event.bytes.buffer).getUint32(32, true));
          }
        }
      };
      for (let index = 0; index < 12; index++) {
        put("Chunk", config, "timestamp", BigInt(index * 33333));
        for (;;) {
          const status = guest.wmediaVideoDecoderDecode(dec, config);
          if (status === Status.Success) break;
          assert(status === Status.WouldBlock, "unexpected video backpressure status " + status);
          retain(awaitEvents(EventType.DecoderWritable, dec).records);
        }
        retain(poll());
      }
      while (held.length < 12) retain(awaitEvents(EventType.VideoFrameOutput, dec).records);
      poll();
      call("VideoDecoderDecode", Status.WouldBlock, dec, config);
      guest.wmediaVideoFrameClose(held.shift());
      awaitEvents(EventType.DecoderWritable, dec);
      for (const handle of held) guest.wmediaVideoFrameClose(handle);
    }
    guest["wmedia" + encKind + "Destroy"](enc);
    guest["wmedia" + decKind + "Destroy"](dec);
  }

  ok("InstanceWake", inst);
  ok("InstanceWaitEvents", inst, 0n, value);
  assert(uint(value) === WaitReasons.Woken, "instance wake lost");
  ok("InstanceWaitEvents", inst, 0n, value);
  assert(uint(value) === 0, "instance wake did not clear");
  guest.wmediaInstanceDestroy(inst);
  client.close();
  postMessage(["VP8 codec, video readback, reset/clone, backpressure", "Opus codec and PCM readback", "68 Wasm imports"]);
};

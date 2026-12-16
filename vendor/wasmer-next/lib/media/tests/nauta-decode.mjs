import { BrowserMediaHost } from "../browser/webcodecs.mjs";
import { ABI_VERSION, ChunkFlags, CodecKind, EventType, Status } from "../js/abi.gen.mjs";

function hex(text) {
  const bytes = new Uint8Array(text.length / 2);
  for (let i = 0; i < bytes.length; i++) bytes[i] = Number.parseInt(text.slice(i * 2, i * 2 + 2), 16);
  return bytes;
}

export async function decodeNautaFixture({ samples, timescale, description, audio, ...config }) {
  let diagnostic;
  const host = new BrowserMediaHost({ onError: error => { diagnostic = error; } });
  const call = (operation, ...args) => host.execute(operation, args);
  const value = (result, operation) => {
    if (result.status !== Status.Success) throw new Error(`${operation}: status ${result.status}`);
    return result.value;
  };
  const run = (operation, ...args) => value(call(operation, ...args), operation);
  const kind = audio ? CodecKind.AudioDecode : CodecKind.VideoDecode;
  const outputType = audio ? EventType.AudioDataOutput : EventType.VideoFrameOutput;
  const instance = run("createInstance", { abiVersion: ABI_VERSION, requiredFeatures: [] });
  const codec = run("createCodec", instance, kind);
  let drained = false;
  let count = 0;
  let lastTimestamp;
  const usec = ticks => BigInt(ticks) * 1000000n / BigInt(timescale);

  function poll() {
    for (const record of run("poll", instance, 8192).records) {
      const { type } = record.header;
      if (type === outputType) {
        const { info } = record;
        if (lastTimestamp !== undefined && info.timestamp < lastTimestamp) throw new Error("Output was out of presentation order");
        lastTimestamp = info.timestamp;
        if (audio && (info.sampleRate !== config.sampleRate || info.channelCount !== config.channelCount)) {
          throw new Error("Incorrect decoded audio format");
        }
        if (!audio && (info.visibleWidth !== config.codedWidth || info.visibleHeight !== config.codedHeight)) {
          throw new Error("Incorrect decoded video size");
        }
        run("closeFrame", audio ? record.data : record.frame, !audio);
        count++;
      } else if (type === EventType.DrainCompleted) {
        if (record.status !== Status.Success || record.tag !== 1n) throw new Error("Drain did not complete");
        drained = true;
      } else if (type === EventType.DecoderError || type === EventType.DecoderInterrupted) {
        throw new Error(`Decoder error or interruption (${type}, class ${record.errorClass}, reason ${record.reason}, codec ${config.codec}, after ${count} outputs: ${diagnostic?.message ?? ""})`);
      }
    }
  }

  const deadline = performance.now() + 5000;
  async function wait() {
    if (performance.now() > deadline) throw new Error(`Fixture decode timed out after ${count} frames`);
    await new Promise(done => setTimeout(done, 5));
    poll();
  }
  try {
    // Chrome's H.264 decoder can expose aligned backing rows beyond the MP4 picture size.
    const bounds = audio ? {} : { codedWidth: config.codedWidth + 32, codedHeight: config.codedHeight + 32 };
    run("configureCodec", codec, kind, { ...config, ...bounds, description: hex(description), maxOpenFrames: 32, maxOpenData: 32 });
    for (const [index, sample] of samples.entries()) {
      const chunk = {
        data: hex(sample.data), flags: (sample.key || audio ? ChunkFlags.Key : 0) | ChunkFlags.HasDuration,
        timestamp: usec(sample.timestamp), decodeTimestamp: usec(sample.decodeTimestamp),
        duration: usec(sample.duration), cookie: BigInt(index),
      };
      for (;;) {
        const result = call("submitDecode", codec, kind, chunk);
        if (result.status === Status.WouldBlock) await wait();
        else {
          value(result, "submitDecode");
          break;
        }
      }
      poll();
    }
    run("drainCodec", codec, kind, 1n);
    while (!drained) await wait();
    return count;
  } finally {
    host.close();
  }
}

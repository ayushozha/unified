import assert from "node:assert/strict";
import { createServer } from "node:http";
import { createReadStream } from "node:fs";
import { stat } from "node:fs/promises";
import { resolve, dirname, extname, sep } from "node:path";
import { fileURLToPath } from "node:url";
import { readNautaFixtures } from "./nauta-fixture.mjs";

const { chromium } = await import(process.env.PLAYWRIGHT_MODULE || "playwright");
const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const server = createServer(async (request, response) => {
  response.setHeader("Cross-Origin-Opener-Policy", "same-origin");
  response.setHeader("Cross-Origin-Embedder-Policy", "require-corp");
  const pathname = new URL(request.url, "http://localhost").pathname;
  if (pathname === "/") {
    response.setHeader("Content-Type", "text/html");
    response.end('<!DOCTYPE html><meta charset="utf-8"><button>Enable audio</button><script type="module" src="/tests/audio-page.mjs"></script>');
    return;
  }
  const file = resolve(root, "." + pathname);
  if (!file.startsWith(root + sep) || !(await stat(file).catch(() => null))?.isFile()) {
    response.writeHead(404).end();
    return;
  }
  if (extname(file) === ".mjs") response.setHeader("Content-Type", "text/javascript");
  createReadStream(file).pipe(response);
});
await new Promise((done) => server.listen(0, "127.0.0.1", done));

let browser;
try {
  browser = await chromium.launch({
    channel: process.env.CHROME_CHANNEL || "chrome",
    args: ["--enable-unsafe-webgpu"],
  });
  const page = await browser.newPage();
  page.on("pageerror", error => console.error(error));
  await page.goto(`http://127.0.0.1:${server.address().port}`);
  const cdp = await page.context().newCDPSession(page);
  let before;
  for (let i = 0; i < 100 && !before; i++) {
    const { result } = await cdp.send("Runtime.evaluate", {
      expression: `(async () => {
        if (!globalThis.audioEvents?.some(event => event.state === 3)) return null;
        const position = await audioCall("getPosition");
        return { framesPlayed: Number(position.framesPlayed), queuedFrames: position.queuedFrames };
      })()`,
      awaitPromise: true,
      returnByValue: true,
      userGesture: false,
    });
    before = result.value;
    if (!before) await new Promise(done => setTimeout(done, 25));
  }
  assert.ok(before, "The AudioContext should remain blocked until a gesture");
  assert.equal(before.framesPlayed, 0);
  assert.equal(before.queuedFrames, 4096);
  await page.getByRole("button", { name: "Enable audio" }).click();
  await page.waitForFunction(() => audioEvents.some(event => event.state === 2) &&
    audioEvents.some(event => event.event === "writable"));
  let played;
  for (let i = 0; i < 100; i++) {
    played = await page.evaluate(() => audioCall("getPosition"));
    if (played.framesPlayed === 4096n) break;
    await new Promise(done => setTimeout(done, 25));
  }
  assert.equal(played.framesPlayed, 4096n);
  assert.equal(played.framesWritten, 4096n);
  assert.equal(played.queuedFrames, 0);
  await page.evaluate(() => audioCall("pause"));
  await page.waitForFunction(() => audioEvents.at(-1)?.state === 1);
  await page.evaluate(() => closeAudio());
  console.log("AudioWorklet: blocked before gesture, PCM consumed, writable wake, position, pause");

  const gpu = await page.evaluate(async () => {
    const adapter = await navigator.gpu?.requestAdapter();
    if (!adapter) return false;
    const device = await adapter.requestDevice();
    const { createExternalImages, acceptRemoteImages } = await import("/browser/external-images.mjs");
    const images = createExternalImages();
    const target = images.registerDevice(device);
    const color = new Uint8Array([255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255]);
    const worker = new Worker("/tests/image-worker.mjs", { type: "module" });
    const channel = new MessageChannel();
    const receiver = acceptRemoteImages(images, channel.port1);
    const published = new Promise((done, fail) => {
      worker.onmessage = ({ data }) => done(data.token);
      worker.onerror = fail;
    });
    worker.postMessage({ port: channel.port2, target, color }, [channel.port2]);
    const token = await published;
    const texture = device.createTexture({
      size: [2, 2], format: "rgba8unorm",
      usage: GPUTextureUsage.COPY_DST | GPUTextureUsage.COPY_SRC | GPUTextureUsage.RENDER_ATTACHMENT,
    });
    const pending = images.copy(device.queue, token, {}, { texture }, [2, 2]);
    await new Promise(done => {
      worker.onmessage = done;
      worker.postMessage("close");
    });
    receiver.close();
    worker.terminate();
    if (await pending !== 1) throw new Error("WebGPU frame copy failed");
    if (await images.copy(device.queue, token, {}, { texture }, [2, 2]) !== 5) throw new Error("Image was not revoked");
    const buffer = device.createBuffer({ size: 512, usage: GPUBufferUsage.COPY_DST | GPUBufferUsage.MAP_READ });
    const encoder = device.createCommandEncoder();
    encoder.copyTextureToBuffer({ texture }, { buffer, bytesPerRow: 256 }, [2, 2]);
    device.queue.submit([encoder.finish()]);
    await buffer.mapAsync(GPUMapMode.READ);
    const pixels = new Uint8Array(buffer.getMappedRange());
    const equal = color.every((value, index) => pixels[index < 8 ? index : 256 + index - 8] === value);
    buffer.destroy();
    texture.destroy();
    images.close();
    device.destroy();
    if (!equal) throw new Error("Unexpected WebGPU texture pixels");
    return true;
  });
  if (!gpu) throw new Error("Chrome did not provide a WebGPU adapter");
  console.log("WebGPU: VideoFrame transferred from a worker and copied, pixels verified, close during submission and stale token checked");
  if (process.env.NAUTA_SRC) {
    const fixtures = readNautaFixtures(root, process.env.NAUTA_SRC, process.env.NAUTA_REF || "main");
    const frames = await page.evaluate(async (fixtures) => {
      const { decodeNautaFixture } = await import("/tests/nauta-decode.mjs");
      return [await decodeNautaFixture(fixtures[0]), await decodeNautaFixture(fixtures[1])];
    }, fixtures);
    assert.deepEqual(fixtures.map(fixture => fixture.samples.length), [60, 88]);
    assert.deepEqual(frames, [60, 87]);
    console.log("Nauta main parser → Chrome: 60 AVC frames and 87 decoded AAC blocks from 88 access units");

  }
} finally {
  await browser?.close();
  await new Promise((done) => server.close(done));
}

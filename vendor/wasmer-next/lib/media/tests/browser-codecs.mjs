import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { readFile } from "node:fs/promises";
import { createServer } from "node:http";
import { dirname, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";
import { IMPORT_MODULE, imports } from "../js/abi.gen.mjs";

const { chromium } = await import(process.env.PLAYWRIGHT_MODULE || "playwright");
const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const wat = ["(module", ...imports.map(({ name, params, result }) =>
  '(import "' + IMPORT_MODULE + '" "' + name + '" (func $' + name + ' ' +
    params.map((param) => '(param ' + param + ')').join(" ") +
    (result ? '(result ' + result + ')' : "") + '))'),
'(memory (export "memory") 4)', ...imports.map(({ name }) => '(export "' + name + '" (func $' + name + '))'), ")"].join("\n");
const wasm = execFileSync(process.env.WASM_TOOLS || "wasm-tools", ["parse", "-"], { input: wat });
const server = createServer(async (request, response) => {
  response.setHeader("Cross-Origin-Opener-Policy", "same-origin");
  response.setHeader("Cross-Origin-Embedder-Policy", "require-corp");
  const pathname = new URL(request.url, "http://localhost").pathname;
  if (pathname === "/") {
    response.setHeader("Content-Type", "text/html");
    response.end("<!doctype html><title>Media codec test</title>");
    return;
  }
  if (pathname === "/media-guest.wasm") {
    response.setHeader("Content-Type", "application/wasm");
    response.end(wasm);
    return;
  }
  const file = resolve(root, "." + pathname);
  if (!file.startsWith(root + sep) || !file.endsWith(".mjs")) return response.writeHead(404).end();
  try {
    const data = await readFile(file);
    response.setHeader("Content-Type", "text/javascript");
    response.end(data);
  } catch {
    response.writeHead(404).end();
  }
});
await new Promise((done) => server.listen(0, "127.0.0.1", done));
let browser;
try {
  browser = await chromium.launch({ channel: process.env.CHROME_CHANNEL || "chrome" });
  const page = await browser.newPage();
  await page.goto("http://127.0.0.1:" + server.address().port);
  const result = await page.evaluate(async () => {
    const { startBrowserMedia } = await import("/browser/media-page.mjs");
    const { acceptRemoteImages, createExternalImages } = await import("/browser/external-images.mjs");
    const images = createExternalImages();
    // The separate browser-output smoke exercises actual GPU commands.
    const target = images.registerDevice({ queue: { copyExternalImageToTexture() {} } });
    const imageChannel = new MessageChannel();
    const receiver = acceptRemoteImages(images, imageChannel.port1);
    const media = await startBrowserMedia({ imagePort: imageChannel.port2 });
    const guest = new Worker("/tests/browser-codecs-worker.mjs", { type: "module" });
    let timer;
    try {
      return await new Promise((resolve, reject) => {
        timer = setTimeout(() => reject(new Error("Media worker timed out")), 10000);
        guest.onerror = (event) => reject(new Error(event.message));
        guest.onmessage = ({ data }) => resolve(data);
        const connection = media.connect();
        guest.postMessage({ ...connection, target }, [connection.port]);
      });
    } finally {
      clearTimeout(timer);
      guest.terminate();
      await media.close();
      receiver.close();
      images.close();
    }
  });
  assert.deepEqual(result, ["VP8 codec, video readback, reset/clone, backpressure", "Opus codec and PCM readback", "68 Wasm imports"]);
  console.log(result.join("\n"));
} finally {
  await browser?.close();
  await new Promise((done) => server.close(done));
}

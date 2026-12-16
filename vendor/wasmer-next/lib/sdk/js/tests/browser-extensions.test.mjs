import assert from "node:assert/strict";
import test from "node:test";
import binaryen from "binaryen";
import { chromium, firefox, webkit } from "playwright";
import { startAppServer } from "./support/browser-servers.mjs";

const browsers = { chromium, firefox, webkit };
for (const name of (process.env.WASMER_TEST_BROWSERS ?? "chromium,firefox,webkit").split(",")) {
  test(`browser extensions in ${name}`, async context => {
    const server = await startAppServer();
    let browser;
    context.after(async () => { await browser?.close(); await server.close(); });
    browser = await browsers[name].launch({ headless: true, timeout: 20_000 });
    const page = await browser.newPage();
    await page.goto(server.url);
    await context.test("canvas delivery is bounded and retires stale surfaces", () => checkCanvas(page));
    await context.test("commands only link granted extensions", () => checkGrants(page));
  });
}

// Use real guest imports. No GPU, media device, or package registry is needed.
function guest(gpu) {
  const module = binaryen.parseText(`(module
    (import "wasixv2" "exit_group" (func $exit (param i32)))
    (import "napi" "napi_get_version" (func $napi (param i32 i32) (result i32)))
    (import "wasmer_gui_v0" "wguiGetVersion" (func $gui (result i32)))
    (import "wasmer_media_v0" "wmediaGetVersion" (func $media (result i32)))
    ${gpu ? '(import "wasmer_webgpu_v0" "wasmer_wgpu_abi_version" (func $gpu (result i32)))' : ""}
    (memory (export "memory") 1)
    (func (export "_start")
      (drop (call $gui))
      (drop (call $media))
      ${gpu ? "(drop (call $gpu))" : ""}
      (call $exit (i32.or (call $napi (i32.const 0) (i32.const 16))
                         (i32.eqz (i32.load (i32.const 16)))))
      unreachable))`);
  try { return Array.from(module.emitBinary()); } finally { module.dispose(); }
}

async function checkGrants(page) {
  const gpu = await page.evaluate(() => typeof WebAssembly.Suspending === "function");
  const result = await page.evaluate(async ({ bytes, gpu }) => {
    const { Wasmer } = await import("/dist/index.js");
    const client = new Wasmer({ cache: false });
    await client.ready();
    const canvas = document.createElement("canvas");
    const queue = globalThis.queueMicrotask;
    let guestCalls = 0;
    globalThis.queueMicrotask = callback => { guestCalls++; queue(callback); };
    try {
      const pkg = await client.packages.load(new Uint8Array(bytes));
      const create = options => client.sandboxes.create({ packages: [pkg], ...options });
      const plain = await create({});
      const defaults = [plain.gui.enabled, plain.webgpu.enabled];
      const invalid = [];
      for (const options of [
        { napi: "false" }, { media: true }, { gui: { limits: { maxPendingEvents: 0 } } },
        { gui: { permissions: { clipboardRead: "always" } } },
        { webgpu: { limits: { maxDevices: 0 } } },
      ]) {
        try { await create(options); invalid.push("accepted"); }
        catch (error) { invalid.push(error.code); }
      }
      const options = {
        gui: { canvas, permissions: { clipboardRead: "deny" } },
        webgpu: gpu && { canvas, limits: { maxDevices: 1 } },
        media: "unsupported",
        napi: true,
      };
      const granted = await create(options);
      for (let i = 0; i < 2; i++) await granted.command(pkg).run({ timeoutMs: 10_000 });
      await plain.close();
      const denied = [];
      for (const key of Object.keys(options)) {
        if (!options[key]) continue;
        const restricted = await create({ ...options, [key]: undefined });
        try { await restricted.command(pkg).run({ timeoutMs: 10_000 }); }
        catch (error) {
          if (error.code !== "EXECUTION_ERROR" || !error.message.includes(key)) throw error;
          denied.push(key);
        } finally { await restricted.close(); }
      }
      await client.close();
      const closed = [];
      for (const view of [granted.gui, granted.webgpu]) {
        if (!view.enabled) continue;
        try { view.setCanvas(canvas); closed.push(false); }
        catch { closed.push(true); }
      }
      return { defaults, invalid, denied, closed, guestCalls };
    } finally {
      globalThis.queueMicrotask = queue;
      await client.close();
    }
  }, { bytes: guest(gpu), gpu });
  assert.deepEqual(result, {
    defaults: [false, false],
    invalid: [...Array(4).fill("INVALID_ARGUMENT"), gpu ? "INVALID_ARGUMENT" : "CAPABILITY_UNAVAILABLE"],
    denied: gpu ? ["gui", "webgpu", "media", "napi"] : ["gui", "media", "napi"],
    closed: gpu ? [true, true] : [true],
    guestCalls: 0,
  });
}

async function checkCanvas(page) {
  const result = await page.evaluate(async () => {
    const { observeCanvasDelivery } = await import("/dist/index.js");
    const { WebGpuCanvases, installWebGpuCanvasWorkerBridge } = await import("/dist/webgpu-canvas.js");
    const registry = new WebGpuCanvases();
    const element = document.createElement("canvas");
    registry.set(element);
    const target = element.getContext("bitmaprenderer");
    const transfer = target.transferFromImageBitmap.bind(target);
    let transfers = 0;
    target.transferFromImageBitmap = bitmap => {
      if (++transfers === 1) throw new Error("simulated context loss");
      transfer(bitmap);
    };

    // Loop the worker's request back to the owner. Frames and credits still
    // cross real MessagePorts, including the ImageBitmap ownership transfer.
    const post = globalThis.postMessage;
    const channel = globalThis.MessageChannel;
    const guest = () => { throw new Error("used the guest's global"); };
    const open = () => globalThis.__wasmerWebGpuGetCanvas("#screen", registry.scope);
    const until = async condition => {
      const start = performance.now();
      while (!condition()) {
        if (performance.now() - start > 5000) {
          throw new Error(`canvas delivery stalled after ${transfers} transfers at width ${element.width}`);
        }
        await new Promise(resolve => setTimeout(resolve, 5));
      }
    };
    try {
      globalThis.postMessage = request => globalThis.__wasmerHandleWebGpuRpc(request);
      installWebGpuCanvasWorkerBridge();
      globalThis.postMessage = globalThis.MessageChannel = guest;
      const frames = [];
      let opened = 0, lost = 0;
      const stop = observeCanvasDelivery(element, (n, w, h) => frames.push([n, w, h]),
        () => opened++, () => lost++);
      const present = surface => {
        surface.canvas.getContext("2d").fillRect(0, 0, 1, 1);
        surface.present();
      };
      const first = await open();
      element.width = 400;
      for (let i = 0; i < 8; i++) present(first);
      // The first transfer fails. The newest pending frame must still arrive.
      await until(() => frames.length && first.getSize()[0] === 400);
      const size = first.getSize();
      first.canvas.width = size[0];
      present(first);
      await until(() => frames.length === 2);
      const next = await open();
      present(first);
      first.release();
      for (let i = 0; i < 5; i++) present(next);
      next.release();
      await until(() => frames.length >= 4);
      stop();

      // A page with no observer gets the same bound. A normal release
      // flushes its last pending bitmap before the port closes.
      const last = await open();
      for (let i = 0; i < 20; i++) present(last);
      last.release();
      await until(() => transfers >= 7);

      registry.set(new OffscreenCanvas(20, 30));
      const direct = await open();
      const reused = direct === await open();
      registry.close();
      const refused = await open() === null;
      return { frames, size, opened, lost, transfers, reused, refused };
    } finally {
      globalThis.postMessage = post;
      globalThis.MessageChannel = channel;
      registry.close();
    }
  });
  assert.deepEqual(result, {
    frames: [[8, 300, 150], [9, 400, 150], [1, 400, 150], [5, 400, 150]],
    size: [400, 150], opened: 2, lost: 1, transfers: 7, reused: true, refused: true,
  });
}

// ENG-19 competitors in Node: V8 WebAssembly (guest alloc + copy) and Pyodide (JS -> Python).
// Usage: node competitors_node.mjs <guest.wasm> <pyodide dir> <out.json>
import { readFileSync, writeFileSync } from "node:fs";
import { loadavg } from "node:os";

const [wasmPath, pyodideDir, outPath] = process.argv.slice(2);
const sizes = (process.env.ENG19_SIZES ?? `${1 << 20},${64 << 20},${2 ** 30}`).split(",").map(Number);
const PAGE = 16384;
const now = () => process.hrtime.bigint();
const stats = (v) => {
  const s = [...v].sort((a, b) => a - b);
  const pick = (q) => s[Math.round((s.length - 1) * q)];
  return { n: s.length, mean: s.reduce((a, b) => a + b, 0) / s.length, p50: pick(0.5), p95: pick(0.95), p99: pick(0.99) };
};
const iters = (size) => (size >= 2 ** 30 ? 7 : 31);
const gib = (size, ns) => size / 2 ** 30 / (ns / 1e9);
const module = new WebAssembly.Module(readFileSync(wasmPath));
const fresh = () => {
  const inst = new WebAssembly.Instance(module, {});
  return inst.exports;
};
const payload = (size) => {
  const a = new Float64Array(size / 8);
  for (let i = 0; i < a.length; i++) a[i] = i % 1024;
  return a;
};

const out = { load_average_start: loadavg(), node: process.version, sizes: [] };
const { loadPyodide } = await import(`${pyodideDir}/pyodide.mjs`);
const py = await loadPyodide({ indexURL: `${pyodideDir}/` });
out.pyodide = py.version;

for (const size of sizes) {
  const data = payload(size);
  const n = data.length;
  let expected = 0;
  for (let i = 0; i < n; i++) expected += data[i];
  const entry = { bytes: size };

  // V8 WebAssembly with the same guest module.
  {
    const ex = fresh();
    const at = (ex.alloc(size + PAGE, PAGE) >>> 0);
    const outAt = (ex.alloc(size + PAGE, PAGE) >>> 0);
    const warm = [], warmFirst = [], warmSum = [], rt = [], cold = [], coldFirst = [];
    for (let i = 0; i < iters(size); i++) {
      const t = now();
      new Float64Array(ex.memory.buffer, at, n).set(data);
      warm.push(Number(now() - t));
      if (ex.sum_f64(at, n) !== expected) throw new Error("v8 sum");
      warmFirst.push(Number(now() - t));
    }
    for (let i = 0; i < iters(size); i++) {
      const t = now();
      ex.sum_f64(at, n);
      warmSum.push(Number(now() - t));
    }
    const result = new Float64Array(n);
    for (let i = 0; i < iters(size); i++) {
      const t = now();
      ex.scale_f64(at, outAt, n, 2.0);
      result.set(new Float64Array(ex.memory.buffer, outAt, n));
      rt.push(Number(now() - t));
    }
    if (result[n - 1] !== data[n - 1] * 2) throw new Error("v8 scale");
    for (let i = 0; i < iters(size); i++) {
      const e2 = fresh();
      const a2 = (e2.alloc(size + PAGE, PAGE) >>> 0);
      const t = now();
      new Float64Array(e2.memory.buffer, a2, n).set(data);
      cold.push(Number(now() - t));
      if (e2.sum_f64(a2, n) !== expected) throw new Error("v8 cold sum");
      coldFirst.push(Number(now() - t));
    }
    const p50 = (v) => stats(v).p50;
    entry.node_v8_webassembly_alloc_plus_copy = {
      time_to_usable_ns: { copy_into_warm_guest_pages: stats(warm), copy_into_fresh_guest: stats(cold) },
      transfer_plus_first_full_guest_sum_ns: { copy_into_warm_guest_pages: stats(warmFirst), copy_into_fresh_guest: stats(coldFirst) },
      warm_guest_simd_sum_gib_per_s_p50: gib(size, p50(warmSum)),
      result_round_trip_ns_guest_memory_then_copy_out: stats(rt),
      bytes_copied: `${size} per transfer, ${size} per result copied out`,
    };
  }

  // Pyodide: a JS Float64Array becomes a Python memoryview (always a copy into the Wasm heap).
  try {
    const usable = [], sums = [];
    py.globals.set("x", data);
    for (let i = 0; i < iters(size); i++) {
      const t = now();
      const last = py.runPython("m = x.to_py(); m[-1]");
      usable.push(Number(now() - t));
      if (last !== data[n - 1]) throw new Error("pyodide last");
      if (size <= 64 << 20 && i < 3) {
        const t2 = now();
        const s = py.runPython("sum(m)");
        sums.push(Number(now() - t2));
        if (s !== expected) throw new Error("pyodide sum");
      }
      py.runPython("del m");
    }
    entry.pyodide_js_to_python_buffer = {
      time_to_usable_ns: stats(usable),
      bytes_copied: `${size} into the Pyodide Wasm heap per transfer`,
      pure_python_sum_gib_per_s_p50: sums.length ? gib(size, stats(sums).p50) : null,
      note: "NumPy for Pyodide needs a CDN download, so the reduction is pure Python",
    };
  } catch (e) {
    entry.pyodide_js_to_python_buffer = { error: String(e) };
  }
  entry.load_average_after = loadavg();
  out.sizes.push(entry);
  console.error(`done ${size}`);
}
writeFileSync(outPath, JSON.stringify(out, null, 1));

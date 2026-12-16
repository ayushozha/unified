import { spawnSync } from "node:child_process";
import {
  copyFileSync,
  existsSync,
  readFileSync,
  readdirSync,
  renameSync,
  writeFileSync,
} from "node:fs";
import { homedir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const packageRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..");
// lib/sdk/js -> the Cargo workspace root, which owns Cargo.lock and target/.
const workspaceRoot = resolve(packageRoot, "../../..");
// Kept apart from native builds: nightly build-std and these RUSTFLAGS would
// otherwise invalidate them.
const targetDir =
  process.env.CARGO_TARGET_DIR ?? join(workspaceRoot, "target", "sdk-js");
// `dev` skips fat LTO for faster local iteration; releases use the default.
const fast = process.env.WASMER_SDK_JS_PROFILE === "dev";
// Keep function names (and skip wasm-opt) in any profile, to symbolize traps.
const keepNames = fast || process.env.WASMER_SDK_JS_KEEP_NAMES === "1";
const executableSuffix = process.platform === "win32" ? ".exe" : "";
const wasmBindgen =
  process.env.WASM_BINDGEN ??
  join(
    process.env.CARGO_HOME ?? join(homedir(), ".cargo"),
    "bin",
    `wasm-bindgen${executableSuffix}`,
  );
const wasmOpt =
  process.env.WASM_OPT ??
  join(packageRoot, "node_modules", ".bin", `wasm-opt${executableSuffix}`);
const wasmOutput = join(packageRoot, "pkg", "wasmer_sdk_js_bg.wasm");
const optimizedWasmOutput = `${wasmOutput}.optimized`;
const rustflags = [
  "-Ctarget-feature=+atomics,+bulk-memory,+mutable-globals",
  "-Clink-args=--no-check-features",
  "-Clink-arg=--import-memory",
  "-Clink-arg=--shared-memory",
  "-Clink-arg=--max-memory=4294967296",
  "-Clink-arg=--export=__heap_base",
  "-Clink-arg=--export=__wasm_init_tls",
  "-Clink-arg=--export=__tls_size",
  "-Clink-arg=--export=__tls_align",
  "-Clink-arg=--export=__tls_base",
].join(" ");

run(
  "cargo",
  [
    "+nightly",
    "build",
    "-Z",
    "build-std=std,panic_abort",
    "--locked",
    "-p",
    "wasmer-sdk-js",
    "--target",
    "wasm32-unknown-unknown",
    "--release",
  ],
  {
    RUSTFLAGS: rustflags,
    CARGO_TARGET_DIR: targetDir,
    CARGO_PROFILE_RELEASE_LTO: fast ? "off" : "fat",
    CARGO_PROFILE_RELEASE_CODEGEN_UNITS: fast ? "16" : "1",
    // `WASMER_SDK_JS_OPT_LEVEL=z` (or `s`) optimizes for size instead: about
    // 28% smaller, but syscalls run 37-75% slower and Python starts 54%
    // slower. The size sits in the hot crates (kernel, syscalls, exec, engine),
    // so sizing only the cold ones saves under 2%.
    CARGO_PROFILE_RELEASE_OPT_LEVEL: process.env.WASMER_SDK_JS_OPT_LEVEL ?? "3",
  },
);

run(wasmBindgen, [
  join(targetDir, "wasm32-unknown-unknown/release/wasmer_sdk_js.wasm"),
  "--out-dir",
  join(packageRoot, "pkg"),
  "--out-name",
  "wasmer_sdk_js",
  "--target",
  "web",
  "--typescript",
  // Dev builds keep function names, so traps and panics are symbolized.
  ...(keepNames ? [] : ["--remove-name-section"]),
  "--remove-producers-section",
]);
vendorWasmBindgenDependencies(join(packageRoot, "pkg", "snippets"));
patchBindings(join(packageRoot, "pkg", "wasmer_sdk_js.js"));

if (!keepNames) {
  run(wasmOpt, [
    wasmOutput,
    "-Oz",
    "--enable-bulk-memory",
    "--enable-threads",
    "--enable-mutable-globals",
    "-o",
    optimizedWasmOutput,
  ]);
  renameSync(optimizedWasmOutput, wasmOutput);
}

function vendorWasmBindgenDependencies(snippetsRoot) {
  const acornModule = join(
    packageRoot,
    "node_modules",
    "acorn",
    "dist",
    "acorn.mjs",
  );
  const acornLicense = join(packageRoot, "node_modules", "acorn", "LICENSE");
  let patchedImports = 0;

  const visit = (directory) => {
    for (const entry of readdirSync(directory, { withFileTypes: true })) {
      const path = join(directory, entry.name);
      if (entry.isDirectory()) {
        visit(path);
        continue;
      }
      if (!entry.isFile() || !entry.name.endsWith(".js")) continue;

      const source = readFileSync(path, "utf8");
      const patched = source.replace(
        /import \{ parse as wasmerNapiParse \} from ['"]acorn['"];/g,
        "import { parse as wasmerNapiParse } from './acorn.mjs';",
      );
      if (patched === source) continue;

      writeFileSync(path, patched);
      copyFileSync(acornModule, join(directory, "acorn.mjs"));
      copyFileSync(acornLicense, join(directory, "acorn.LICENSE"));
      patchedImports += 1;
    }
  };

  // Only N-API builds (phase 2) import acorn from a bindgen snippet.
  if (existsSync(snippetsRoot)) visit(snippetsRoot);
  if (patchedImports > 1) {
    throw new Error(
      `expected at most one wasm-bindgen acorn import, patched ${patchedImports}`,
    );
  }
}

function patchBindings(path) {
  const source = readFileSync(path, "utf8");
  let viewReplacements = 0;
  let pointerReplacements = 0;
  const patchedViews = source.replace(
    /(cached(?:DataView|Uint16Array|Uint8Array)Memory0)\.buffer !== wasm\.memory\.buffer/g,
    (_match, cache) => {
      viewReplacements += 1;
      return `wasmerMemoryViewIsStale(${cache})`;
    },
  );
  const signedReturnPointer =
    /(getDataViewMemory0\(\)\.set(?:BigInt64|Float64|Int32)\()arg0( \+)/g;
  const patched = patchedViews.replace(
    signedReturnPointer,
    (_match, prefix, suffix) => {
      pointerReplacements += 1;
      return `${prefix}(arg0 >>> 0)${suffix}`;
    },
  );
  if (viewReplacements !== 3) {
    throw new Error(
      `expected to patch 3 wasm-bindgen memory views, patched ${viewReplacements}`,
    );
  }
  signedReturnPointer.lastIndex = 0;
  // Newer wasm-bindgen releases already emit `(arg0 >>> 0)`; only signed
  // pointers left behind are an error.
  if (signedReturnPointer.test(patched)) {
    throw new Error(
      `failed to normalize wasm-bindgen return pointers; patched ${pointerReplacements}`,
    );
  }
  // wasm-bindgen revalidates its cached memory views on every slice, string
  // and return-pointer access. On a shared memory the `buffer` getter is a
  // costly engine call, so the checks read it once.
  const memoryViewIsStale = `
function wasmerMemoryViewIsStale(view) {
    const buffer = wasm.memory.buffer;
    return view.buffer !== buffer || view.byteLength !== buffer.byteLength;
}
`;
  // js-sys schedules the first poll of a spawned future with an unqualified
  // queueMicrotask call. A guest can replace the worker global with a queue
  // that only runs when the guest resumes. Bind the name in the glue module
  // before any guest runs, independently of the generated import's hash.
  const hostQueue = "const queueMicrotask = globalThis.queueMicrotask?.bind(globalThis);\n";
  writeFileSync(path, hostQueue + patched + memoryViewIsStale);
}

function run(command, args, environment = {}) {
  const result = spawnSync(command, args, {
    cwd: workspaceRoot,
    env: { ...process.env, ...environment },
    stdio: "inherit",
  });
  if (result.error) throw result.error;
  if (result.status !== 0) process.exit(result.status ?? 1);
}

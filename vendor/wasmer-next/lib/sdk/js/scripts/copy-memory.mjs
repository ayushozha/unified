// The memory-copy service (client, worker and shared operations) belongs to the
// WASIX execution crate. Copy it next to the SDK's entrypoints and its wasm glue,
// so both always ship the version that matches the Rust they were built with.
import { copyFileSync, mkdirSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const packageRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const source = resolve(packageRoot, "../../wasix/exec/src/memory");
for (const destination of ["dist/memory", "pkg/memory"]) {
  mkdirSync(join(packageRoot, destination), { recursive: true });
  for (const file of ["client.js", "copy-worker.js", "operations.js"]) {
    copyFileSync(join(source, file), join(packageRoot, destination, file));
  }
}

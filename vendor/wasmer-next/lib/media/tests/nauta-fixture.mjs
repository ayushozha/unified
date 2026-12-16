import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

export function readNautaFixtures(root, checkout, ref) {
  const directory = mkdtempSync(join(tmpdir(), "wasmer-media-nauta-"));
  const git = (...args) => execFileSync("git", ["-C", checkout, ...args]);
  const commit = git("rev-parse", "--verify", "--end-of-options", ref + "^{commit}").toString().trim();
  try {
    const source = "src/native/media/FragmentedMP4";
    for (const extension of ["cpp", "h"]) {
      writeFileSync(join(directory, `FragmentedMP4.${extension}`), git("show", `${commit}:${source}.${extension}`));
    }
    const executable = join(directory, "nauta-fixture");
    execFileSync(process.env.CXX || "c++", [
      "-std=c++20", "-I", directory, join(root, "tests", "nauta-fixture.cpp"),
      join(directory, "FragmentedMP4.cpp"), "-o", executable,
    ], { stdio: "inherit" });
    return ["avc-video", "aac-audio"].map(kind => JSON.parse(execFileSync(
      executable, [join(root, "web", "media", `mse-${kind}.mp4`)], { encoding: "utf8" },
    )));
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
}

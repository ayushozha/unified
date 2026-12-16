import test from "node:test";
import { mockProducer } from "./producer-mock.mjs";
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { mkdtempSync, mkdirSync, readFileSync, rmSync, existsSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const script = fileURLToPath(new URL("./prepare-toolchain.sh", import.meta.url));

test("cached producer emits sourceable paths without rebuilding tools", () => {
    const temporary = mkdtempSync(join(tmpdir(), "wasix-browser-tools-"));
    try {
        const tools = join(temporary, "cache with 'quotes'");
        mkdirSync(tools);
        const env = mockProducer(temporary);
        env.WASIXV2_BROWSER_TOOLS = tools;
        execFileSync("bash", [script], { env });
        rmSync(join(tools, "src"), { recursive: true });
        const before = readFileSync(env.PRODUCER_COMMANDS, "utf8");
        execFileSync("bash", [script], { env });
        const values = execFileSync("bash", ["-c", 'source "$1"; printf "%s\\0" "$PATH" "$WASIXCC_LLVM_LOCATION" "$WASIXCC_SYSROOT_PREFIX" "$WASIXCC_BINARYEN_LOCATION"', "test", join(tools, "env.sh")], { encoding: "utf8" }).split("\0");
        assert(values[0].startsWith(`${tools}/bin:${tools}/build/binaryen/bin:`));
        assert.deepEqual(values.slice(1), [`${tools}/build/llvm`, `${tools}/sysroots`, `${tools}/build/binaryen`, ""]);
        assert(!existsSync(join(tools, "src")));
        const after = readFileSync(env.PRODUCER_COMMANDS, "utf8");
        assert(after.startsWith(before));
        assert.deepEqual(after.slice(before.length).trim().split("\n").map(JSON.parse), [
            ["git", "rev-parse", "HEAD:guest/libc"],
        ]);
    } finally {
        rmSync(temporary, { recursive: true, force: true });
    }
});

test("producer requires an explicitly isolated tool directory", () => {
    const env = { ...process.env };
    delete env.WASIXV2_BROWSER_TOOLS;
    const result = spawnSync("bash", [script], { env, encoding: "utf8" });
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, /set an isolated toolchain build\/cache directory/);
});

function coldProducer(run) {
    const temporary = mkdtempSync(join(tmpdir(), "wasix-browser-cold-"));
    try {
        const env = mockProducer(temporary);
        env.WASIXV2_BROWSER_TOOLS = join(temporary, "tools");
        delete env.GH_TOKEN;
        run(env);
    } finally {
        rmSync(temporary, { recursive: true, force: true });
    }
}

test("cold producer builds both C sysroots from tracked libc", () => {
    coldProducer(env => {
        env.WASIX_BROWSER_CPUS = "0-3";
        execFileSync("bash", [script], { env });
        assert(readFileSync(env.PRODUCER_AFFINITY, "utf8").trim().split("\n").every(cpus => cpus === "0-3"));
        const commands = readFileSync(env.PRODUCER_COMMANDS, "utf8").trim().split("\n").map(JSON.parse);
        const fetches = commands.filter(([name, ...args]) => name === "git" && args.includes("fetch"));
        assert.equal(fetches.length, 3);
        assert(commands.some(([name, ...args]) => name === "cmake" && args.includes("-DBUILD_STATIC_LIB=ON")),
            "cached wasm-opt must not depend on an uncached libbinaryen.so");
        const builds = commands.filter(([name]) => name === "sysroot");
        assert.deepEqual(builds.map(([, script, ...args]) =>
            [script, args[args.indexOf("--config") + 1]]), [
            ["guest/libc/wasixv2/build-sysroot.sh", "eh"],
            ["guest/libc/wasixv2/build-sysroot.sh", "asyncify"],
        ]);
        assert(existsSync(join(env.WASIXV2_BROWSER_TOOLS, "sysroots/sysroot-wasixv2/lib/wasm32-wasixv2/libc.a")));
        assert(existsSync(join(env.WASIXV2_BROWSER_TOOLS, "sysroots/sysroot-wasixv2-asyncify/lib/wasm32-wasixv2/libc.a")));
    });
});

test("cold producer retries a fetch interrupted after git init", () => {
    coldProducer(env => {
        env.FAIL_FETCH = "wasixcc";
        const failed = spawnSync("bash", [script], { env, encoding: "utf8" });
        assert.notEqual(failed.status, 0);
        delete env.FAIL_FETCH;
        execFileSync("bash", [script], { env });
        assert(existsSync(join(env.WASIXV2_BROWSER_TOOLS, "env.sh")));
    });
});

test("a changed tracked libc tree rebuilds both sysroots", () => {
    coldProducer(env => {
        execFileSync("bash", [script], { env });
        env.MOCK_LIBC_TREE = "changed-libc-tree";
        execFileSync("bash", [script], { env });
        const commands = readFileSync(env.PRODUCER_COMMANDS, "utf8").trim().split("\n").map(JSON.parse);
        assert.equal(commands.filter(([name]) => name === "sysroot").length, 4);
    });
});

test("incomplete cached installation fails instead of exporting broken paths", () => {
    coldProducer(env => {
        execFileSync("bash", [script], { env });
        rmSync(join(env.WASIXV2_BROWSER_TOOLS, "sysroots/sysroot-wasixv2-asyncify/lib/wasm32-wasixv2/libc.a"));
        const result = spawnSync("bash", [script], { env, encoding: "utf8" });
        assert.notEqual(result.status, 0);
        assert.match(result.stderr, /Missing sysroot file/);
    });
});

test("cached compiler requires its resource headers", () => {
    coldProducer(env => {
        execFileSync("bash", [script], { env });
        rmSync(join(env.WASIXV2_BROWSER_TOOLS, "build/llvm/lib/clang"), { recursive: true });
        const result = spawnSync("bash", [script], { env, encoding: "utf8" });
        assert.notEqual(result.status, 0);
        assert.match(result.stderr, /Missing Clang resource headers/);
    });
});

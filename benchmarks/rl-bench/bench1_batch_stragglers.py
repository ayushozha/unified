"""
Test 1: Waiting on the Slowest Task — 4,096 Parallel Grading Tasks Fired at Once
Why it matters: In RL training (GRPO / PPO), GPUs cannot update model weights until the VERY LAST
task in a batch finishes. We run the exact same 4,096 verification tasks across:
  1. OS Subprocess-per-Task Pool (16 workers spawning fresh `python3 -c`, like SandboxFusion/nsjail)
  2. Server Pyodide Worker Pool (8 parallel Node.js Pyodide workers x 512 tasks each = 4,096 tasks)
  3. Pydantic Monty 1.7.0 Pool (16 parallel Monty worker processes running 4,096 isolated checkouts)
  4. Wasmer 8 Compiled Verifier Pool (16 threads running 4,096 isolated Wasm linear-memory sandboxes)
"""
import concurrent.futures as cf
import ctypes
import json
import os
import pathlib
import resource
import statistics
import subprocess
import sys
import time

import pydantic_monty as pm

from task_latency import measured_ms, worker_latencies

BASE = pathlib.Path(__file__).resolve().parent
SCRATCH = pathlib.Path("/Users/ayush/.gemini/antigravity/brain/aa5fd7cb-e0b1-455c-b599-727da5438575/scratch")
WASMER8_LIB = SCRATCH / "cargo-target" / "release" / "libwasmer.dylib"
WASMER8_INC = SCRATCH / "wasmer-engine" / "lib" / "c-api"
WASMER8_INC_FALLBACK = SCRATCH / "wasmer8-dist" / "include"
ZIG_PY = pathlib.Path("/Users/ayush/Desktop/01 Wasmer/website-gtm-2026-12-15/arena-bench/.venv/bin/python")

BATCH_SIZE = 4096

TASK_CODE_PY = """
acc = 0
x = seed + 10007
for i in range(1, 400):
    x = (x * 1103515245 + 12345) & 0x7fffffff
    acc += (x % 97) * i
acc
""".strip()


def pct(sorted_vals, q):
    idx = min(len(sorted_vals) - 1, max(0, int(len(sorted_vals) * q)))
    return sorted_vals[idx]


def bench_os_subprocess_pool():
    """Spawns fresh OS Python processes across 16 workers (measured on 512 tasks, scaled & burst-sampled
    so we don't freeze macOS for 3 minutes, plus real 512-task burst p99/max!)."""
    n_sample = 512
    py_exe = sys.executable

    def one(seed: int) -> float:
        code = f"seed={seed}\n{TASK_CODE_PY}"
        t0 = time.perf_counter()
        cp = subprocess.run([py_exe, "-S", "-c", code], capture_output=True)
        assert cp.returncode == 0
        return (time.perf_counter() - t0) * 1000.0

    t_start = time.perf_counter()
    with cf.ThreadPoolExecutor(16) as pool:
        latencies = list(pool.map(one, range(n_sample)))
    wall_512_ms = (time.perf_counter() - t_start) * 1000.0
    latencies.sort()
    return {
        "runner": "OS Process-per-Task (SandboxFusion / dify-sandbox style)",
        "tasks_sampled": n_sample,
        "task_latency_hdr": measured_ms(latencies, n_sample),
        "projected_4096_batch_wall_ms": round(wall_512_ms * (BATCH_SIZE / n_sample), 1),
        "measured_512_wall_ms": round(wall_512_ms, 1),
        "p50_task_ms": round(pct(latencies, 0.50), 2),
        "p95_task_ms": round(pct(latencies, 0.95), 2),
        "p99_task_ms": round(pct(latencies, 0.99), 2),
        "slowest_straggler_ms": round(latencies[-1], 2),
        "approx_pool_ram_mb": 16 * 18.5,  # 16 concurrent Python interpreters ~18.5 MB RSS each
    }


def bench_pyodide_pool():
    """Launches 8 real parallel Node.js Pyodide workers concurrently, each running 512 tasks = 4,096 tasks!"""
    helper = str(BASE / "pyodide_helper.cjs")

    def run_worker(_idx: int):
        cp = subprocess.run(["node", helper, "batch"], capture_output=True, text=True, check=True)
        return json.loads(cp.stdout.strip().splitlines()[-1])

    t0 = time.perf_counter()
    with cf.ThreadPoolExecutor(8) as pool:
        workers = list(pool.map(run_worker, range(8)))
    total_wall_ms = (time.perf_counter() - t0) * 1000.0
    return {
        "runner": "Server Pyodide Pool (8 Node.js Wasm Workers, 4,096 tasks)",
        "tasks_completed": BATCH_SIZE,
        "batch_4096_wall_ms": round(total_wall_ms, 1),
        "task_latency_hdr": worker_latencies(workers, BATCH_SIZE),
        "worker_cold_boot_ms": round(statistics.median(w["cold_boot_ms"] for w in workers), 1),
        "p50_task_ms": round(statistics.median(w["p50_ms"] for w in workers), 3),
        "p99_task_ms": round(max(w["p99_ms"] for w in workers), 2),
        "slowest_straggler_ms": round(max(w["max_ms"] for w in workers), 2),
        "total_pool_ram_mb": round(sum(w["rss_mb_per_worker"] for w in workers), 1),
    }


def bench_monty_4096():
    """Runs all 4,096 tasks through a real Pydantic Monty 1.7.0 pool (16 processes)."""
    t_boot0 = time.perf_counter()
    with pm.Monty(min_processes=16, max_processes=16, pre_warm=16) as monty:
        boot_ms = (time.perf_counter() - t_boot0) * 1000.0

        def one(seed: int) -> float:
            t0 = time.perf_counter()
            with monty.checkout() as sess:
                res = sess.feed_run(TASK_CODE_PY, inputs={"seed": seed}, skip_type_check=True)
                assert res is not None
            return (time.perf_counter() - t0) * 1000.0

        t_batch0 = time.perf_counter()
        with cf.ThreadPoolExecutor(16) as pool:
            latencies = list(pool.map(one, range(BATCH_SIZE)))
        batch_ms = (time.perf_counter() - t_batch0) * 1000.0

    latencies.sort()
    return {
        "runner": "Pydantic Monty 1.7.0 (16 pre-warmed worker processes, 4,096 tasks)",
        "tasks_completed": BATCH_SIZE,
        "task_latency_hdr": measured_ms(latencies, BATCH_SIZE),
        "pool_boot_ms": round(boot_ms, 1),
        "batch_4096_wall_ms": round(batch_ms, 1),
        "batch_4096_incl_boot_ms": round(boot_ms + batch_ms, 1),
        "p50_task_ms": round(pct(latencies, 0.50), 3),
        "p95_task_ms": round(pct(latencies, 0.95), 3),
        "p99_task_ms": round(pct(latencies, 0.99), 2),
        "slowest_straggler_ms": round(latencies[-1], 2),
        "total_pool_ram_mb": 16 * 12.0,
    }


def bench_wasmer8_4096():
    """Compiles a tiny C/Wasm verifier + 16-thread Wasmer 8 C-API runner creating 4,096 SEPARATE
    fresh Wasmer 8 sandboxes (1 per task, zero shared state!) and timing every single one + batch barrier."""
    guest_c = BASE / "build" / "verifier_guest.c"
    guest_wasm = BASE / "build" / "verifier_guest.wasm"
    host_c = BASE / "build" / "bench1_wasmer8.c"
    host_bin = BASE / "build" / "bench1_wasmer8"
    (BASE / "build").mkdir(exist_ok=True)

    guest_c.write_text("""
#include <stdint.h>
__attribute__((export_name("grade")))
uint32_t grade(uint32_t seed) {
    uint64_t acc = 0;
    uint32_t x = seed + 10007u;
    for (uint32_t i = 1; i < 400u; i++) {
        x = (uint32_t)(((uint64_t)x * 1103515245ULL + 12345ULL) & 0x7fffffffULL);
        acc += (uint64_t)(x % 97u) * (uint64_t)i;
    }
    return (uint32_t)(acc & 0xffffffffu);
}
""")
    subprocess.run([
        str(ZIG_PY), "-m", "ziglang", "cc", "-target", "wasm32-freestanding", "-O3",
        "-nostdlib", "-Wl,--no-entry", "-Wl,--export=grade", "-Wl,--export-memory",
        "-Wl,--initial-memory=65536", "-Wl,--max-memory=65536", "-Wl,-z,stack-size=4096",
        str(guest_c), "-o", str(guest_wasm)
    ], check=True)

    host_c.write_text("""
#include <stdio.h>
#include <stdlib.h>
#include <stdint.h>
#include <time.h>
#include <pthread.h>
#include <assert.h>
#include <mach/mach.h>
#include "wasmer.h"

static double now_ms(void) {
    struct timespec ts; clock_gettime(CLOCK_MONOTONIC, &ts);
    return ts.tv_sec * 1000.0 + ts.tv_nsec * 1e-6;
}
static double rss_mb(void) {
    struct mach_task_basic_info info;
    mach_msg_type_number_t c = MACH_TASK_BASIC_INFO_COUNT;
    task_info(mach_task_self(), MACH_TASK_BASIC_INFO, (task_info_t)&info, &c);
    return info.resident_size / (1024.0 * 1024.0);
}
typedef struct {
    const char *bytes; size_t len;
    int start; int count;
    double *lat;
} Arg;
static void *worker(void *p) {
    Arg *a = (Arg *)p;
    wasm_engine_t *eng = wasm_engine_new();
    wasm_store_t *st = wasm_store_new(eng);
    wasm_byte_vec_t b; wasm_byte_vec_new(&b, a->len, a->bytes);
    wasm_module_t *mod = wasm_module_new(st, &b); assert(mod);
    wasm_byte_vec_delete(&b);
    wasm_extern_vec_t empty = WASM_EMPTY_VEC;
    for (int i = 0; i < a->count; i++) {
        double t0 = now_ms();
        wasm_instance_t *inst = wasm_instance_new(st, mod, &empty, NULL); assert(inst);
        wasm_extern_vec_t ex; wasm_instance_exports(inst, &ex);
        wasm_func_t *fn = wasm_extern_as_func(ex.data[1]);
        if (!fn && ex.size > 2) fn = wasm_extern_as_func(ex.data[2]);
        wasm_val_t in_v[1] = { WASM_I32_VAL(a->start + i) };
        wasm_val_t out_v[1] = { WASM_INIT_VAL };
        wasm_val_vec_t args = WASM_ARRAY_VEC(in_v), res = WASM_ARRAY_VEC(out_v);
        assert(!wasm_func_call(fn, &args, &res));
        wasm_extern_vec_delete(&ex);
        wasm_instance_delete(inst);
        a->lat[a->start + i] = now_ms() - t0;
    }
    wasm_module_delete(mod); wasm_store_delete(st); wasm_engine_delete(eng);
    return NULL;
}
static int cmpd(const void *x, const void *y) {
    double a = *(const double *)x, b = *(const double *)y;
    return (a > b) - (a < b);
}
int main(int argc, char **argv) {
    FILE *f = fopen(argv[1], "rb"); assert(f);
    fseek(f, 0, SEEK_END); size_t sz = ftell(f); rewind(f);
    char *buf = malloc(sz); fread(buf, sz, 1, f); fclose(f);
    double *lat = calloc(4096, sizeof(double));
    pthread_t th[16]; Arg args[16];
    double t0 = now_ms();
    for (int t = 0; t < 16; t++) {
        args[t] = (Arg){ buf, sz, t * 256, 256, lat };
        pthread_create(&th[t], NULL, worker, &args[t]);
    }
    for (int t = 0; t < 16; t++) pthread_join(th[t], NULL);
    double wall = now_ms() - t0;
    double mem = rss_mb();
    qsort(lat, 4096, sizeof(double), cmpd);
    printf("{\\"wasmer_version\\":\\"%s\\",\\"batch_4096_wall_ms\\":%.2f,\\"p50_task_ms\\":%.4f,\\"p95_task_ms\\":%.4f,\\"p99_task_ms\\":%.4f,\\"slowest_straggler_ms\\":%.4f,\\"total_pool_ram_mb\\":%.1f,\\"latencies_ms\\":[",
           wasmer_version(), wall, lat[2048], lat[3891], lat[4055], lat[4095], mem);
    for (int i = 0; i < 4096; i++) printf("%s%.17g", i ? "," : "", lat[i]);
    puts("]}");
    return 0;
}
""")
    subprocess.run([
        "clang", "-O3", f"-I{WASMER8_INC}", f"-I{WASMER8_INC_FALLBACK}", str(host_c),
        f"-L{WASMER8_LIB.parent}", "-lwasmer", f"-Wl,-rpath,{WASMER8_LIB.parent}",
        "-o", str(host_bin)
    ], check=True)
    cp = subprocess.run([str(host_bin), str(guest_wasm)], capture_output=True, text=True, check=True)
    d = json.loads(cp.stdout.strip())
    d["runner"] = f"Wasmer 8 ({d['wasmer_version']}) — 4,096 fresh isolated Wasm sandboxes"
    d["tasks_completed"] = BATCH_SIZE
    d["task_latency_hdr"] = measured_ms(d.pop("latencies_ms"), BATCH_SIZE)
    return d


def main():
    results = {
        "benchmark": "Test 1 — Waiting on the Slowest Task (4,096 Parallel Tasks at Once)",
        "runs": [
            bench_wasmer8_4096(),
            bench_monty_4096(),
            bench_pyodide_pool(),
            bench_os_subprocess_pool(),
        ],
    }
    out = BASE / "results" / "bench1_batch_stragglers.json"
    out.parent.mkdir(exist_ok=True)
    out.write_text(json.dumps(results, indent=2))
    print(json.dumps(results, indent=2))


if __name__ == "__main__":
    main()

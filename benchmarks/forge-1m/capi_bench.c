/*
 * C-API Head-to-Head Benchmark: Current Wasmer 7.4.2 vs. Wasmer 8 (wasmer-next 8.0.0-alpha.1)
 * Linked identically against ~/.wasmer/lib/libwasmer.dylib (v7) and wasmer8-dist/lib/libwasmer.dylib (v8).
 *
 * Measures:
 *  1. Wasm SIMD 3D-Robotics module compile latency (median of 9 compiles)
 *  2. 1,000-instance live instantiation time & Mach physical footprint / RSS delta
 *  3. Default Static-Memory (8 GiB virtual cage) single-process instance limit probe on macOS arm64
 *  4. 1,000,000-episode parallel 16-thread pooled execution throughput & FNV-1a 64-bit determinism hash
 */
#include <stdio.h>
#include <stdlib.h>
#include <stdint.h>
#include <string.h>
#include <time.h>
#include <pthread.h>
#include <assert.h>
#include <mach/mach.h>
#include "wasmer.h"
#include "io.h"
#include "../latency/benchmark_latency.h"

static double now_sec(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (double)ts.tv_sec + (double)ts.tv_nsec * 1e-9;
}

static uint64_t rss_bytes(void) {
    struct mach_task_basic_info info;
    mach_msg_type_number_t count = MACH_TASK_BASIC_INFO_COUNT;
    if (task_info(mach_task_self(), MACH_TASK_BASIC_INFO, (task_info_t)&info, &count) != KERN_SUCCESS)
        return 0;
    return (uint64_t)info.resident_size;
}

static uint64_t phys_footprint_bytes(void) {
    task_vm_info_data_t vm_info;
    mach_msg_type_number_t count = TASK_VM_INFO_COUNT;
    if (task_info(mach_task_self(), TASK_VM_INFO, (task_info_t)&vm_info, &count) != KERN_SUCCESS)
        return rss_bytes();
    return (uint64_t)vm_info.phys_footprint;
}

static inline float r01(uint32_t *s) {
    uint32_t x = *s; if (!x) x = 1;
    x ^= x << 13; x ^= x >> 17; x ^= x << 5; *s = x;
    return (float)(x & 0xFFFFFFu) * (1.0f / 16777216.0f);
}
static inline float rsym(uint32_t *s) { return 2.0f * r01(s) - 1.0f; }

static void init_workcell(ForgeIO *io, uint32_t id, uint32_t mode) {
    memset(io, 0, sizeof(*io));
    uint32_t reg = id % 100u;
    uint32_t m_tier = reg / 10u, f_tier = reg % 10u;
    uint32_t s = (id + 1u) * 2654435761u;
    io->id = id;
    io->mode = mode;
    io->rng = s;
    io->regime = reg;
    io->mass_kg = 0.15f + 0.15f * (float)m_tier;
    io->friction_mu = 0.92f - 0.077f * (float)f_tier;
    io->slap_fx_n = (0.8f + 0.85f * (float)f_tier) * (r01(&s) > 0.5f ? 1.0f : -1.0f);
    io->slap_fy_n = (0.4f + 0.35f * (float)f_tier) * rsym(&s);
    io->vis_err_x_m = 0.0052f * rsym(&s);
    io->vis_err_y_m = 0.0052f * rsym(&s);
    io->pick_x_m = 0.43f + 0.05f * rsym(&s);
    io->pick_y_m = -0.20f + 0.035f * rsym(&s);
    io->sock_x_m = 0.43f + 0.05f * rsym(&s);
    io->sock_y_m =  0.20f + 0.035f * rsym(&s);
    uint32_t ws = 424242u;
    for (int w = 0; w < N_WEIGHTS; w++) io->weights[w] = 0.02f * rsym(&ws);
}

typedef struct {
    const char *wasm_bytes;
    size_t wasm_len;
    uint32_t start_id;
    uint32_t count;
    double *episode_ms;
    uint64_t solved;
    uint64_t control_steps;
    uint64_t substeps;
    uint64_t hash;
} WorkerArg;

static void *pool_worker(void *arg) {
    WorkerArg *w = (WorkerArg *)arg;
    wasm_engine_t *engine = wasm_engine_new();
    wasm_store_t *store = wasm_store_new(engine);
    wasm_byte_vec_t bin;
    wasm_byte_vec_new(&bin, w->wasm_len, w->wasm_bytes);
    wasm_module_t *mod = wasm_module_new(store, &bin);
    assert(mod);
    wasm_byte_vec_delete(&bin);

    /* Pool of 64 live instances per worker thread (1,024 live instances across 16 threads) */
    enum { POOL = 64 };
    wasm_instance_t *inst[POOL];
    wasm_extern_vec_t exp[POOL];
    wasm_func_t *fn[POOL];
    char *mem_base[POOL];
    wasm_extern_vec_t empty = WASM_EMPTY_VEC;

    for (int p = 0; p < POOL; p++) {
        inst[p] = wasm_instance_new(store, mod, &empty, NULL);
        assert(inst[p]);
        wasm_instance_exports(inst[p], &exp[p]);
        wasm_memory_t *m = wasm_extern_as_memory(exp[p].data[0]);
        wasm_func_t *f = wasm_extern_as_func(exp[p].data[1]);
        if (!f && exp[p].size > 2) f = wasm_extern_as_func(exp[p].data[2]);
        assert(m && f);
        fn[p] = f;
        mem_base[p] = wasm_memory_data(m);
    }

    uint64_t solved = 0, csteps = 0, ssteps = 0;
    uint64_t h = 14695981039346656037ULL;
    for (uint32_t i = 0; i < w->count; i++) {
        int slot = (int)(i & (POOL - 1));
        uint32_t id = w->start_id + i;
        char *base = mem_base[slot];
        ForgeIO *io = (ForgeIO *)(base + FORGE_IO_OFFSET);
        *(uint32_t *)(base + FORGE_SENTINEL_OFF) = FORGE_SENTINEL_MAGIC ^ id;
        init_workcell(io, id, MODE_EVAL_ONLY);

        wasm_val_vec_t args = WASM_EMPTY_VEC;
        wasm_val_t out[1] = { WASM_INIT_VAL };
        wasm_val_vec_t res = WASM_ARRAY_VEC(out);
        double start = now_sec();
        int rc = (wasm_func_call(fn[slot], &args, &res) != NULL);
        w->episode_ms[i] = (now_sec() - start) * 1000.0;
        assert(!rc && out[0].of.i32 == (int32_t)id);
        assert(*(uint32_t *)(base + FORGE_SENTINEL_OFF) == (FORGE_SENTINEL_MAGIC ^ id));

        solved += io->solved;
        csteps += io->steps;
        ssteps += io->substeps;
        uint64_t rec = ((uint64_t)io->solved << 32) | ((uint64_t)io->fault << 24) | ((uint64_t)io->steps << 8) | io->stage;
        h ^= rec;
        h *= 1099511628211ULL;
    }

    for (int p = 0; p < POOL; p++) {
        wasm_extern_vec_delete(&exp[p]);
        wasm_instance_delete(inst[p]);
    }
    wasm_module_delete(mod);
    wasm_store_delete(store);
    wasm_engine_delete(engine);

    w->solved = solved;
    w->control_steps = csteps;
    w->substeps = ssteps;
    w->hash = h;
    return NULL;
}

static int cmp_dbl(const void *a, const void *b) {
    double da = *(const double *)a, db = *(const double *)b;
    return (da > db) - (da < db);
}

int main(int argc, char **argv) {
    assert(argc >= 2);
    const char *wasm_path = argv[1];
    int probe_ceiling = (argc >= 3 && strcmp(argv[2], "--probe-ceiling") == 0);

    FILE *f = fopen(wasm_path, "rb"); assert(f);
    fseek(f, 0, SEEK_END); size_t sz = (size_t)ftell(f); rewind(f);
    char *buf = (char *)malloc(sz); assert(buf);
    assert(fread(buf, sz, 1, f) == 1); fclose(f);

    /* 1. Compile latency (9 trials, median) */
    double ctimes[9];
    for (int t = 0; t < 9; t++) {
        wasm_engine_t *eng = wasm_engine_new();
        wasm_store_t *st = wasm_store_new(eng);
        wasm_byte_vec_t bin; wasm_byte_vec_new(&bin, sz, buf);
        double t0 = now_sec();
        wasm_module_t *m = wasm_module_new(st, &bin);
        ctimes[t] = (now_sec() - t0) * 1000.0;
        assert(m);
        wasm_module_delete(m);
        wasm_byte_vec_delete(&bin);
        wasm_store_delete(st);
        wasm_engine_delete(eng);
    }
    qsort(ctimes, 9, sizeof(double), cmp_dbl);
    double compile_ms = ctimes[4];

    /* 2. 1,000-instance instantiation latency & footprint */
    uint64_t fp_before = phys_footprint_bytes();
    wasm_engine_t *eng = wasm_engine_new();
    wasm_store_t *st = wasm_store_new(eng);
    wasm_byte_vec_t bin; wasm_byte_vec_new(&bin, sz, buf);
    wasm_module_t *mod = wasm_module_new(st, &bin); assert(mod);
    wasm_byte_vec_delete(&bin);

    enum { N1K = 1000 };
    wasm_instance_t **insts = calloc(65536, sizeof(wasm_instance_t *));
    wasm_extern_vec_t empty = WASM_EMPTY_VEC;
    double t_inst0 = now_sec();
    for (int i = 0; i < N1K; i++) {
        insts[i] = wasm_instance_new(st, mod, &empty, NULL);
        assert(insts[i]);
        wasm_extern_vec_t ex;
        wasm_instance_exports(insts[i], &ex);
        wasm_memory_t *m = wasm_extern_as_memory(ex.data[0]);
        *(uint32_t *)(wasm_memory_data(m) + FORGE_SENTINEL_OFF) = FORGE_SENTINEL_MAGIC ^ (uint32_t)i;
        wasm_extern_vec_delete(&ex);
    }
    double inst_1k_ms = (now_sec() - t_inst0) * 1000.0;
    uint64_t fp_after_1k = phys_footprint_bytes();
    double kib_per_inst_capi = (double)(fp_after_1k > fp_before ? (fp_after_1k - fp_before) : 0) / (1024.0 * N1K);

    int max_static_instances = N1K;
    if (probe_ceiling) {
        for (int i = N1K; i < 65536; i++) {
            insts[i] = wasm_instance_new(st, mod, &empty, NULL);
            if (!insts[i]) break;
            max_static_instances = i + 1;
        }
    }
    for (int i = 0; i < max_static_instances; i++) {
        if (insts[i]) wasm_instance_delete(insts[i]);
    }
    free(insts);
    wasm_module_delete(mod);
    wasm_store_delete(st);
    wasm_engine_delete(eng);

    /* 3. 1,000,000-episode parallel pooled execution across 16 threads */
    enum { THREADS = 16, TOTAL = 1000000 };
    pthread_t tids[THREADS];
    WorkerArg args[THREADS];
    double *episode_ms = calloc(TOTAL, sizeof(*episode_ms));
    if (!episode_ms) return EXIT_FAILURE;
    double t_exec0 = now_sec();
    for (int t = 0; t < THREADS; t++) {
        args[t].wasm_bytes = buf;
        args[t].wasm_len = sz;
        args[t].start_id = (uint32_t)(t * (TOTAL / THREADS));
        args[t].count = TOTAL / THREADS;
        args[t].episode_ms = episode_ms + args[t].start_id;
        if (pthread_create(&tids[t], NULL, pool_worker, &args[t]) != 0) return EXIT_FAILURE;
    }
    uint64_t total_solved = 0, total_csteps = 0, total_ssteps = 0, combined_hash = 0;
    for (int t = 0; t < THREADS; t++) {
        if (pthread_join(tids[t], NULL) != 0) return EXIT_FAILURE;
        total_solved += args[t].solved;
        total_csteps += args[t].control_steps;
        total_ssteps += args[t].substeps;
        combined_hash ^= (args[t].hash + ((uint64_t)t * 0x9E3779B97F4A7C15ULL));
    }
    double exec_1m_sec = now_sec() - t_exec0;
    free(buf);

    char compile_hdr[512], episode_hdr[sizeof(compile_hdr)];
    int ok = benchmark_latency_ms(ctimes, sizeof(ctimes)/sizeof(ctimes[0]), compile_hdr, sizeof(compile_hdr))
          && benchmark_latency_ms(episode_ms, TOTAL, episode_hdr, sizeof(episode_hdr));
    free(episode_ms);
    if (!ok) return EXIT_FAILURE;
    printf("{\"runtime\":\"%s\",\"latency_hdr\":{\"compile\":%s,\"episode\":%s},\"api\":\"c-api-default-static\",\"compile_ms\":%.3f,\"inst_1k_ms\":%.3f,\"phys_kib_per_inst\":%.2f,\"static_single_proc_ceiling\":%d,\"pooled_1m_sec\":%.3f,\"pooled_1m_eps_per_sec\":%.0f,\"pooled_1m_substeps\":%llu,\"pooled_1m_substeps_per_sec\":%.0f,\"pooled_1m_solved\":%llu,\"determinism_hash\":\"0x%016llx\"}\n",
           wasmer_version(), compile_hdr, episode_hdr, compile_ms, inst_1k_ms, kib_per_inst_capi, max_static_instances,
           exec_1m_sec, (double)TOTAL / exec_1m_sec,
           (unsigned long long)total_ssteps, (double)total_ssteps / exec_1m_sec,
           (unsigned long long)total_solved, (unsigned long long)combined_hash);
    return 0;
}

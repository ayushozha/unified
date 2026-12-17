// Runs entirely inside a private Wasm instance. No host callbacks or imports.
#include "pocketpy.h"
#include <stdint.h>
#include <string.h>

#define CAPACITY 65536
#define EXPORT(name) __attribute__((export_name(#name)))

static char input[CAPACITY + 1], output[CAPACITY], value[CAPACITY];
static int used;

static void append(const char *text, size_t n) {
    if (used < 0 || n > (size_t)(CAPACITY - used)) {
        used = -1;
        return;
    }
    memcpy(output + used, text, n);
    used += (int)n;
}

static void collect(const char *text) { append(text, strlen(text)); }

static void append_string(py_Ref text) {
    int n;
    const char *s = py_tostrn(text, &n);
    append(s, (size_t)n);
}

// The default console callback only receives a C string, losing bytes
// after a NUL. Access the length before handing output to the channel.
static bool guest_print(int argc, py_Ref argv) {
    PY_CHECK_ARG_TYPE(1, tp_str);
    PY_CHECK_ARG_TYPE(2, tp_str);
    PY_CHECK_ARG_TYPE(3, tp_bool);
    int n = py_tuple_len(argv);
    py_Ref items = py_tuple_data(argv);
    for (int i = 0; i < n && used >= 0; ++i) {
        if (i) append_string(py_arg(1));
        if (!py_str(&items[i])) return false;
        append_string(py_retval());
    }
    append_string(py_arg(2));
    py_newnone(py_retval());
    return true;
}

static bool bind_input(py_Ref key, py_Ref val, void *ctx) {
    if (!py_isstr(key)) return false;
    py_setglobal(py_name(py_tostr(key)), val);
    return true;
}

EXPORT(boot) int boot(void) {
    py_initialize();
    py_callbacks()->print = collect;
    py_bind(py_getmodule("builtins"), "print(*args, sep=' ', end='\\n', flush=False)", guest_print);
    return 1;
}

EXPORT(text_ptr) char *text_ptr(void) { return input; }
EXPORT(output_ptr) char *output_ptr(void) { return output; }
EXPORT(value_ptr) char *value_ptr(void) { return value; }

// The optional JSON mapping follows the first NUL. The split position
// separates statements from a trailing expression that must execute once.
EXPORT(run) int64_t run(int n, int split) {
    if (n < 0 || n > CAPACITY) return -1;
    used = 0;
    input[n] = 0;
    int length = (int)strlen(input);
    if (split < 0 || split > length) return -1;
    if (length < n) {
        if (!py_json_loads(input + length + 1)) return -1;
        py_assign(py_r0(), py_retval());
        if (!py_isdict(py_r0()) || !py_dict_apply(py_r0(), bind_input, NULL)) return -1;
        py_newnone(py_r0());
    }
    if (split > 0) {
        char saved = input[split];
        input[split] = 0;
        if (!py_exec(input, "main.py", EXEC_MODE, NULL)) return -1;
        input[split] = saved;
    }
    int size = 0;
    if (split < length) {
        if (!py_eval(input + split, NULL)) return -1;
        if (!py_isnone(py_retval())) {
            py_assign(py_r0(), py_retval());
            if (!py_json_dumps(py_r0(), 0)) return -1;
            const char *s = py_tostrn(py_retval(), &size);
            if (size < 0 || size > CAPACITY) return -1;
            memcpy(value, s, size);
            py_newnone(py_r0());
        }
    }
    if (used < 0) return -1;
    return ((int64_t)used << 32) | size;
}

// Resolve libc's optional system services in the guest. WASI errors are
// ENOSYS (52) and EBADF (8). No descriptors, wall clock or host exit.
#define DENY(name, ...) int32_t __imported_wasi_snapshot_preview1_##name(__VA_ARGS__) { return 52; }
DENY(fd_close, int fd)
DENY(fd_fdstat_get, int fd, int ptr)
DENY(fd_prestat_dir_name, int fd, int path, int length)
DENY(fd_read, int fd, int data, int n, int ptr)
DENY(fd_write, int fd, int data, int n, int ptr)
DENY(fd_seek, int fd, int64_t offset, int whence, int ptr)

int32_t __imported_wasi_snapshot_preview1_fd_prestat_get(int fd, int result) { return 8; }
void __imported_wasi_snapshot_preview1_proc_exit(int code) { __builtin_trap(); }
int32_t __imported_wasi_snapshot_preview1_clock_time_get(int id, int64_t precision, int ptr) {
    uint64_t zero = 0;
    memcpy((void *)(uintptr_t)ptr, &zero, sizeof(zero));
    return 0;
}

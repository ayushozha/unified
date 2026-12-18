"""ENG-19 competitors: make the same f64 array usable on the other side of a boundary.

Run with the isolated venv (numpy 2.5.4, pyarrow 26.0.0, wasmtime 50.0.1, pydantic-monty 1.7.0):
    ~/.local/share/unified-ci/eng-19-2026-12-17/venv/bin/python benchmarks/host-views/competitors.py OUT.json

Every timing is wall time in nanoseconds from "the host holds the array" to "the other side
confirms it can read it". Payloads are integer-valued float64 values (i % 1024), so every
summation order gives the exact same total.
"""

import ctypes
import json
import os
import pickle
import subprocess
import sys
import time
from multiprocessing import shared_memory
from pathlib import Path

import numpy as np
import pyarrow as pa
import wasmtime

HERE = Path(__file__).resolve().parent
SIZES = [int(x) for x in os.environ.get("ENG19_SIZES", f"{1 << 20},{64 << 20},{1 << 30}").split(",")]
PAGE = os.sysconf("SC_PAGESIZE")


def stats(values):
    v = sorted(values)
    pick = lambda q: v[round((len(v) - 1) * q)]
    return {"n": len(v), "mean": sum(v) / len(v), "p50": pick(0.5), "p95": pick(0.95), "p99": pick(0.99)}


def iters_for(size):
    return 7 if size >= 1 << 30 else 31


def payload(size):
    return (np.arange(size // 8, dtype=np.int64) % 1024).astype(np.float64)


def gib_s(size, ns):
    return size / (1 << 30) / (ns / 1e9)


# Child process: a persistent native subprocess that receives arrays several ways.
CHILD = r"""
import os, pickle, struct, sys
import numpy as np, pyarrow as pa
from multiprocessing import shared_memory
rd, wr = sys.stdin.buffer, sys.stdout.buffer
def ack(x): wr.write(struct.pack('<d', x)); wr.flush()
shm = None
while True:
    head = rd.read(9)
    if not head: break
    kind, n = head[:1], struct.unpack('<Q', head[1:])[0]
    if kind == b'P':   # pickle 5 header, then one out-of-band buffer
        hdr = rd.read(n); size = struct.unpack('<Q', rd.read(8))[0]
        buf = bytearray(size); view = memoryview(buf); got = 0
        while got < size: got += rd.readinto(view[got:])
        arr = pickle.loads(hdr, buffers=[buf]); ack(float(arr[-1]))
        t = __import__('time').perf_counter_ns(); s = float(arr.sum()); ack(float(__import__('time').perf_counter_ns() - t)); ack(s)
    elif kind == b'A':  # Arrow IPC stream over the pipe
        buf = bytearray(n); view = memoryview(buf); got = 0
        while got < n: got += rd.readinto(view[got:])
        col = pa.ipc.open_stream(pa.py_buffer(buf)).read_all().column(0)
        ack(float(col[len(col) - 1].as_py()))
    elif kind == b'O':  # open a shared memory segment by name
        name = rd.read(n).decode(); shm = shared_memory.SharedMemory(name=name, track=False); ack(0.0)
    elif kind == b'S':  # Arrow IPC stream written into shared memory, read zero-copy
        col = pa.ipc.open_stream(pa.py_buffer(shm.buf[:n])).read_all().column(0)
        ack(float(col[len(col) - 1].as_py())); del col
    elif kind == b'B':  # raw float64 array born in shared memory
        arr = np.frombuffer(shm.buf[:n], dtype=np.float64); ack(float(arr[-1])); del arr
    elif kind == b'C':
        shm.close(); shm = None; ack(0.0)
"""


class Child:
    def __init__(self):
        self.p = subprocess.Popen([sys.executable, "-c", CHILD], stdin=subprocess.PIPE, stdout=subprocess.PIPE)

    def send(self, kind, n, *parts):
        self.p.stdin.write(kind + n.to_bytes(8, "little"))
        for part in parts:
            self.p.stdin.write(part)
        self.p.stdin.flush()

    def ack(self):
        return np.frombuffer(self.p.stdout.read(8), dtype=np.float64)[0]

    def close(self):
        self.p.stdin.close()
        self.p.wait()


def subprocess_paths(size, arr):
    child = Child()
    out = {}
    last = float(arr[-1])
    expected_sum = float(arr.sum())
    n = iters_for(size)

    pick_ns, child_sum_ns = [], []
    for _ in range(n):
        t = time.perf_counter_ns()
        bufs = []
        hdr = pickle.dumps(arr, protocol=5, buffer_callback=bufs.append)
        raw = bufs[0].raw()
        child.send(b"P", len(hdr), hdr, len(raw).to_bytes(8, "little"), raw)
        assert child.ack() == last
        pick_ns.append(time.perf_counter_ns() - t)
        child_sum_ns.append(child.ack())
        assert child.ack() == expected_sum
    out["pickle5_oob_pipe_native_subprocess"] = {
        "time_to_usable_ns": stats(pick_ns),
        "bytes_copied": f"{size} into the pipe, {size} out of the pipe (2 kernel copies)",
        "child_numpy_sum_gib_per_s_p50": gib_s(size, sorted(child_sum_ns)[len(child_sum_ns) // 2]),
    }

    table = pa.table({"x": arr})
    ipc_ns = []
    for _ in range(n):
        t = time.perf_counter_ns()
        sink = pa.BufferOutputStream()
        with pa.ipc.new_stream(sink, table.schema) as w:
            w.write_table(table)
        body = sink.getvalue()
        child.send(b"A", body.size, memoryview(body))
        assert child.ack() == last
        ipc_ns.append(time.perf_counter_ns() - t)
    out["arrow_ipc_pipe_native_subprocess"] = {
        "time_to_usable_ns": stats(ipc_ns),
        "bytes_copied": f"{size} into the IPC buffer, {size} into the pipe, {size} out of the pipe",
    }

    shm = shared_memory.SharedMemory(create=True, size=size + (1 << 20))
    try:
        name = shm.name.encode()
        child.send(b"O", len(name), name)
        child.ack()
        shm_ns = []
        for _ in range(n):
            t = time.perf_counter_ns()
            w = pa.FixedSizeBufferWriter(pa.py_buffer(shm.buf))
            with pa.ipc.new_stream(w, table.schema) as sw:
                sw.write_table(table)
            used = w.tell()
            child.send(b"S", used)
            assert child.ack() == last
            shm_ns.append(time.perf_counter_ns() - t)
            del w, sw
        out["arrow_ipc_shared_memory_native_subprocess"] = {
            "time_to_usable_ns": stats(shm_ns),
            "bytes_copied": f"{size} into the shared segment; reader is zero-copy",
        }
        born = np.ndarray(arr.shape, dtype=np.float64, buffer=shm.buf)
        born[:] = arr
        born_ns = []
        for _ in range(n):
            t = time.perf_counter_ns()
            child.send(b"B", size)
            assert child.ack() == last
            born_ns.append(time.perf_counter_ns() - t)
        del born
        out["numpy_born_in_shared_memory_native_subprocess"] = {
            "time_to_usable_ns": stats(born_ns),
            "bytes_copied": "0 per transfer (the array was produced in the shared segment)",
        }
        child.send(b"C", 0)
        child.ack()
    finally:
        shm.close()
        shm.unlink()
        child.close()
    return out


def wasmtime_paths(size, arr):
    wat = (HERE / "guest.wat").read_text()
    engine = wasmtime.Engine()
    module = wasmtime.Module(engine, wat)
    n = size // 8
    expected = float(arr.sum())
    src = arr.ctypes.data

    def fresh():
        store = wasmtime.Store(engine)
        inst = wasmtime.Instance(store, module, [])
        ex = inst.exports(store)
        return store, ex

    def landing(store, ex):
        region = ex["alloc"](store, size + PAGE, PAGE)
        assert region != -1
        return region & 0xFFFFFFFF

    iters = iters_for(size)
    store, ex = fresh()
    mem = ex["memory"]
    at = landing(store, ex)
    out_at = landing(store, ex)
    warm, warm_first, warm_sum = [], [], []
    for _ in range(iters):
        t = time.perf_counter_ns()
        ctypes.memmove(ctypes.addressof(mem.data_ptr(store).contents) + at, src, size)
        warm.append(time.perf_counter_ns() - t)
        assert ex["sum_f64"](store, at, n) == expected
        warm_first.append(time.perf_counter_ns() - t)
    for _ in range(iters):
        t = time.perf_counter_ns()
        ex["sum_f64"](store, at, n)
        warm_sum.append(time.perf_counter_ns() - t)
    result = np.empty_like(arr)
    rt = []
    for _ in range(iters):
        t = time.perf_counter_ns()
        ex["scale_f64"](store, at, out_at, n, 2.0)
        base = ctypes.addressof(mem.data_ptr(store).contents)
        ctypes.memmove(result.ctypes.data, base + out_at, size)
        rt.append(time.perf_counter_ns() - t)
    assert np.array_equal(result, arr * 2)
    del store, ex, mem
    cold, cold_first = [], []
    for _ in range(iters):
        s2, e2 = fresh()
        a2 = landing(s2, e2)
        base = ctypes.addressof(e2["memory"].data_ptr(s2).contents)
        t = time.perf_counter_ns()
        ctypes.memmove(base + a2, src, size)
        cold.append(time.perf_counter_ns() - t)
        assert e2["sum_f64"](s2, a2, n) == expected
        cold_first.append(time.perf_counter_ns() - t)
        del s2, e2
    p50 = lambda v: sorted(v)[len(v) // 2]
    return {
        "wasmtime_guest_alloc_plus_memcpy": {
            "version": wasmtime.__version__ if hasattr(wasmtime, "__version__") else "50.0.1",
            "time_to_usable_ns": {"memcpy_into_warm_guest_pages": stats(warm), "memcpy_into_fresh_guest": stats(cold)},
            "transfer_plus_first_full_guest_sum_ns": {
                "memcpy_into_warm_guest_pages": stats(warm_first),
                "memcpy_into_fresh_guest": stats(cold_first),
            },
            "warm_guest_simd_sum_gib_per_s_p50": gib_s(size, p50(warm_sum)),
            "result_round_trip_ns_guest_memory_then_copy_out": stats(rt),
            "bytes_copied": f"{size} per transfer, {size} per result copied out",
        }
    }


def native_paths(size, arr):
    raw = memoryview(arr).cast("B")
    usable, sums = [], []
    for _ in range(iters_for(size)):
        t = time.perf_counter_ns()
        view = np.frombuffer(raw, dtype=np.float64)
        usable.append(time.perf_counter_ns() - t)
        t = time.perf_counter_ns()
        view.sum()
        sums.append(time.perf_counter_ns() - t)
    return {
        "native_in_process_numpy_zero_copy": {
            "time_to_usable_ns": stats(usable),
            "numpy_sum_gib_per_s_p50": gib_s(size, sorted(sums)[len(sums) // 2]),
            "bytes_copied": "0 (same address space, no sandbox)",
        }
    }


def monty_paths(size, arr):
    import pydantic_monty

    data = arr.tobytes()
    out = []
    with pydantic_monty.Monty() as pool:
        with pool.checkout() as session:
            for _ in range(5):
                t = time.perf_counter_ns()
                n = session.feed_run("len(x)", inputs={"x": data})
                out.append(time.perf_counter_ns() - t)
                assert n == size
    return {
        "pydantic_monty_1_7_bytes_input": {
            "time_to_usable_ns": stats(out),
            "bytes_copied": "bytes are serialized to the worker process and converted to a sandbox object",
            "note": "Monty has no NumPy or buffer protocol; the guest sees a bytes object, not a float64 array",
        }
    }


def main():
    result = {"load_average_start": list(os.getloadavg()), "versions": {
        "python": sys.version.split()[0], "numpy": np.__version__, "pyarrow": pa.__version__}, "sizes": []}
    for size in SIZES:
        arr = payload(size)
        entry = {"bytes": size}
        entry.update(native_paths(size, arr))
        entry.update(wasmtime_paths(size, arr))
        entry.update(subprocess_paths(size, arr))
        if size <= 64 << 20:
            entry.update(monty_paths(size, arr))
        entry["load_average_after"] = list(os.getloadavg())
        result["sizes"].append(entry)
        print(f"done {size}", file=sys.stderr, flush=True)
        del arr
    Path(sys.argv[1]).write_text(json.dumps(result, indent=1))


if __name__ == "__main__":
    main()

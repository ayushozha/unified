# ENG-19 host views benchmark

Measures how fast a host float64 array becomes usable inside a sandbox, with the same payloads
(1 MiB, 64 MiB, 1 GiB) for every option.

- `src/main.rs`: Wasmer with the new `CowLinearMemory::map_host_view` (lazy map),
  `map_host_view_with` using background prefault, and the default `HostViewOptions` policy, against
  the old copy into guest memory. Also a wide Arrow-like table (128 buffers, 1 GiB), a 16-world fan-out of one
  256 MiB array, memory probes in fresh processes, and the safety checks.
- `competitors.py`: native NumPy, wasmtime 50.0.1 (guest `alloc` + `memcpy`), pickle protocol 5
  out-of-band buffers over a pipe, Arrow IPC over a pipe and over shared memory to a native
  subprocess, and Pydantic Monty 1.7.0.
- `competitors_node.mjs`: V8 WebAssembly with the same guest module, and Pyodide 314.0.8.
- `guest.wat`: the shared guest (bump allocator, SIMD f64 sum, SIMD scale).

Install the competitors (official registries, pinned) into an isolated folder:

```sh
T=~/.local/share/unified-ci/eng-19-2026-12-17
/opt/homebrew/bin/python3.14 -m venv $T/venv
$T/venv/bin/pip install numpy==2.5.4 pyarrow==26.0.0 wasmtime==50.0.1 pydantic-monty==1.7.0
mkdir -p $T/node && (cd $T/node && npm init -y && npm install pyodide@314.0.8)
```

Run everything (each timed suite takes the shared timing lock in turn):

```sh
benchmarks/host-views/run.sh
```

`records/ENG-19/raw/prefault-probes/` holds the C probes used to choose the prefault thread count
and the 24 MiB copy threshold. Rebuild them with `cc -O2 probe3.c -o probe3`, then run them under the same lock.

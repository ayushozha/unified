//! ENG-19 benchmark: make a host f64 array usable inside a Wasm guest.
//!
//! Compares the existing copy into guest memory (`MemoryView::write`, the "before") with the
//! new page-mapped views. Reports time to usable, guest SIMD sum throughput, a guest-produced
//! result round trip, process memory, SHA-256 parity and the safety rules.
//!
//! Usage:
//!   eng19-host-views --sizes 1048576,67108864,1073741824 --iters 41 --out result.json
//!   eng19-host-views --probe ro|copy|rw <bytes>      (one memory probe, prints JSON)

use serde_json::{Value as Json, json};
use sha2::{Digest, Sha256};
use std::time::Instant;
use wasmer_engine::sys::{BaseTunables, NativeEngineExt};
use wasmer_engine::{
    CowLinearMemory, Engine, HOST_VIEW_PREFAULT_THREADS, HostViewAccess, HostViewError,
    HostViewGrant, HostViewOptions, Instance, Memory, MemoryError, MemoryStyle, Module, Pages,
    Store, TypedFunction, host_view_landing_offset, imports,
};

const GUEST: &str = include_str!("../guest.wat");
/// Guest reservation: room for a 1 GiB input, a 1 GiB output and a 1 GiB scratch result.
const RESERVATION_PAGES: u32 = 60_000;

fn page() -> usize {
    // SAFETY: sysconf has no preconditions.
    unsafe { libc::sysconf(libc::_SC_PAGESIZE) as usize }
}

/// Page-aligned anonymous host buffer, the usual backing of a large host array.
struct HostBuf {
    ptr: *mut u8,
    len: usize,
}

impl HostBuf {
    fn zeroed(len: usize) -> Self {
        // SAFETY: anonymous private mapping, checked below.
        let ptr = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                len,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_PRIVATE | libc::MAP_ANON,
                -1,
                0,
            )
        };
        assert_ne!(ptr, libc::MAP_FAILED, "host mmap failed");
        Self {
            ptr: ptr.cast(),
            len,
        }
    }
    /// Integer-valued f64s so every summation order gives the exact same total.
    fn input(len: usize) -> Self {
        let mut buf = Self::zeroed(len);
        for (i, v) in buf.f64s_mut().iter_mut().enumerate() {
            *v = (i % 1024) as f64;
        }
        buf
    }
    fn bytes(&self) -> &[u8] {
        // SAFETY: mapping lives as long as self.
        unsafe { std::slice::from_raw_parts(self.ptr, self.len) }
    }
    fn f64s(&self) -> &[f64] {
        // SAFETY: page-aligned mapping, len a multiple of 8, lives as long as self.
        unsafe { std::slice::from_raw_parts(self.ptr.cast(), self.len / 8) }
    }
    fn f64s_mut(&mut self) -> &mut [f64] {
        // SAFETY: as `f64s`, and `&mut self` makes this the only Rust borrow. A guest
        // mapping of the same pages is outside Rust's aliasing model and only read between calls.
        unsafe { std::slice::from_raw_parts_mut(self.ptr.cast(), self.len / 8) }
    }
}

impl Drop for HostBuf {
    fn drop(&mut self) {
        // SAFETY: unmaps exactly the mapping created in `zeroed`.
        unsafe { libc::munmap(self.ptr.cast(), self.len) };
    }
}

struct Guest {
    store: Store,
    memory: Memory,
    cow: CowLinearMemory,
    alloc: TypedFunction<(u32, u32), u32>,
    sum: TypedFunction<(u32, u32), f64>,
    scale: TypedFunction<(u32, u32, u32, f64), ()>,
}

impl Guest {
    fn new() -> Self {
        let mut engine = Engine::default();
        let mut tunables = BaseTunables::new()
            .with_cow_memory(Pages::try_from_pages(RESERVATION_PAGES).expect("pages"));
        // Static (the engine default) lets Cranelift drop per-access bounds checks, as wasmtime
        // and V8 do. ENG19_MEMORY_STYLE=dynamic selects the dense zero-guard style instead.
        if std::env::var("ENG19_MEMORY_STYLE").as_deref() == Ok("dynamic") {
            tunables = tunables.with_memory_style(MemoryStyle::Dynamic {
                offset_guard_size: 0,
            });
        }
        engine.set_tunables(tunables);
        let mut store = Store::new(engine);
        let module = Module::new(&store, GUEST).expect("guest compiles");
        let instance = Instance::new(&mut store, &module, &imports! {}).expect("instance");
        let memory = instance
            .exports
            .get_memory("memory")
            .expect("memory")
            .clone();
        let cow = memory.as_cow(&store).expect("CoW memory");
        let alloc = instance
            .exports
            .get_typed_function(&store, "alloc")
            .expect("alloc");
        let sum = instance
            .exports
            .get_typed_function(&store, "sum_f64")
            .expect("sum");
        let scale = instance
            .exports
            .get_typed_function(&store, "scale_f64")
            .expect("scale");
        Self {
            store,
            memory,
            cow,
            alloc,
            sum,
            scale,
        }
    }

    /// Guest-allocated landing zone for `len` bytes that lines up with `host` in its page.
    fn landing(&mut self, len: usize, host: *const u8) -> u32 {
        let region = self
            .alloc
            .call(&mut self.store, (len + page()) as u32, page() as u32)
            .expect("alloc call");
        assert_ne!(region, u32::MAX, "guest out of memory");
        host_view_landing_offset(region as usize, host).expect("landing") as u32
    }

    fn map(&self, at: u32, host: &HostBuf, access: HostViewAccess) -> HostViewGrant {
        self.map_with(at, host, access, HostViewOptions::LAZY)
    }

    fn map_with(
        &self,
        at: u32,
        host: &HostBuf,
        access: HostViewAccess,
        options: HostViewOptions,
    ) -> HostViewGrant {
        // SAFETY: `host` is a live, readable mapping of `host.len` bytes.
        unsafe {
            self.cow
                .map_host_view_with(at as usize, host.ptr, host.len, access, options)
        }
        .expect("map")
    }

    fn sum(&mut self, at: u32, n: usize) -> f64 {
        self.sum
            .call(&mut self.store, at, n as u32)
            .expect("sum call")
    }

    fn guest_bytes(&self, at: u32, len: usize) -> &[u8] {
        let view = self.memory.view(&self.store);
        // SAFETY: the range was bounds-checked when mapped or written, and no guest call
        // runs while the slice is borrowed.
        unsafe { std::slice::from_raw_parts(view.data_ptr().add(at as usize), len) }
    }
}

fn stats(mut v: Vec<u64>) -> Json {
    v.sort_unstable();
    let n = v.len();
    let pick = |q: f64| v[((n as f64 - 1.0) * q).round() as usize];
    json!({
        "n": n,
        "mean": v.iter().sum::<u64>() as f64 / n as f64,
        "p50": pick(0.50),
        "p95": pick(0.95),
        "p99": pick(0.99),
    })
}

fn time<F: FnMut()>(iters: usize, mut f: F) -> Vec<u64> {
    (0..iters)
        .map(|_| {
            let t = Instant::now();
            f();
            t.elapsed().as_nanos() as u64
        })
        .collect()
}

fn gib_per_s(bytes: usize, ns: u64) -> f64 {
    bytes as f64 / (1u64 << 30) as f64 / (ns as f64 / 1e9)
}

fn sha(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Native in-process reduction with the same eight lanes as the guest kernel.
fn native_sum(xs: &[f64]) -> f64 {
    let mut acc = [0.0f64; 8];
    let (chunks, tail) = xs.as_chunks::<8>();
    let tail: f64 = tail.iter().sum();
    for c in chunks {
        for i in 0..8 {
            acc[i] += c[i];
        }
    }
    acc.iter().sum::<f64>() + tail
}

fn footprint() -> (u64, u64) {
    unsafe extern "C" {
        fn proc_pid_rusage(pid: i32, flavor: i32, buffer: *mut u64) -> i32;
    }
    let mut buf = [0u64; 64];
    // SAFETY: RUSAGE_INFO_V2 for this process into a live buffer larger than the struct.
    if unsafe { proc_pid_rusage(libc::getpid(), 2, buf.as_mut_ptr()) } == 0 {
        (buf[9], buf[8])
    } else {
        (0, 0)
    }
}

fn mem_json((footprint, rss): (u64, u64)) -> Json {
    json!({ "ri_phys_footprint": footprint, "rss": rss })
}

/// One memory probe in a fresh process: host array, then transfer, then a full guest sum.
fn probe(mode: &str, size: usize) -> Json {
    let host = HostBuf::input(size);
    let mut guest = Guest::new();
    let at = guest.landing(size, host.ptr);
    let before = footprint();
    let grant = match mode {
        "ro" => Some(guest.map(at, &host, HostViewAccess::ReadOnlySnapshot)),
        "rw" => Some(guest.map(at, &host, HostViewAccess::SharedReadWrite)),
        "copy" => {
            guest
                .memory
                .view(&guest.store)
                .write(at as u64, host.bytes())
                .expect("write");
            None
        }
        other => panic!("unknown probe mode {other}"),
    };
    let after_transfer = footprint();
    let total = guest.sum(at, size / 8);
    let after_sum = footprint();
    if let Some(g) = grant {
        guest.cow.release_host_view(g).expect("release");
    }
    json!({
        "mode": mode,
        "bytes": size,
        "sum": total,
        "before": mem_json(before),
        "after_transfer": mem_json(after_transfer),
        "after_guest_sum": mem_json(after_sum),
        "added_after_transfer": {
            "ri_phys_footprint": after_transfer.0 as i64 - before.0 as i64,
            "rss": after_transfer.1 as i64 - before.1 as i64,
        },
        "added_after_guest_sum": {
            "ri_phys_footprint": after_sum.0 as i64 - before.0 as i64,
            "rss": after_sum.1 as i64 - before.1 as i64,
        },
    })
}

fn run_probe(mode: &str, size: usize) -> Json {
    let exe = std::env::current_exe().expect("exe");
    let out = std::process::Command::new(exe)
        .args(["--probe", mode, &size.to_string()])
        .output()
        .expect("probe process");
    assert!(
        out.status.success(),
        "probe failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).expect("probe json")
}

struct Check {
    name: String,
    passed: bool,
    detail: String,
}

fn check(checks: &mut Vec<Check>, name: &str, passed: bool, detail: String) {
    eprintln!("[{}] {name}: {detail}", if passed { "ok" } else { "FAIL" });
    checks.push(Check {
        name: name.into(),
        passed,
        detail,
    });
}

fn measure_size(size: usize, iters: usize, checks: &mut Vec<Check>) -> Json {
    let n = size / 8;
    let mut host = HostBuf::input(size);
    let expected_sum = native_sum(host.f64s());
    let host_sha = sha(host.bytes());
    let mut guest = Guest::new();
    let at_in = guest.landing(size, host.ptr);
    let mut out_host = HostBuf::zeroed(size);
    let at_out = guest.landing(size, out_host.ptr);
    let scratch = guest.landing(size, out_host.ptr);

    // Before (warm): copy into guest pages that were already touched. Time to usable is the copy.
    let copy_ns = time(iters, || {
        guest
            .memory
            .view(&guest.store)
            .write(at_in as u64, host.bytes())
            .expect("write")
    });
    let copied_sha = sha(guest.guest_bytes(at_in, size));
    let mut first_copy_sum = 0.0;
    let copy_first_ns = time(iters, || {
        guest
            .memory
            .view(&guest.store)
            .write(at_in as u64, host.bytes())
            .expect("write");
        first_copy_sum = guest.sum(at_in, n);
    });

    // Before (cold): copy into a fresh guest, as when a new world receives the array.
    let (mut copy_cold_ns, mut copy_cold_first_ns) = (Vec::new(), Vec::new());
    for _ in 0..iters {
        let mut fresh = Guest::new();
        let at = fresh.landing(size, host.ptr);
        let t = Instant::now();
        fresh
            .memory
            .view(&fresh.store)
            .write(at as u64, host.bytes())
            .expect("write");
        copy_cold_ns.push(t.elapsed().as_nanos() as u64);
        let s = fresh.sum(at, n);
        copy_cold_first_ns.push(t.elapsed().as_nanos() as u64);
        assert_eq!(s, expected_sum);
    }

    // After: map the host pages read-only, then make one full guest pass. The previous
    // iteration's pages were touched, so each map also tears down their old mappings.
    let (mut map_ns, mut map_first_ns) = (Vec::new(), Vec::new());
    let mut first_map_sum = 0.0;
    let (mut mapped_bytes, mut copied_bytes, mut mapped_sha) = (0, usize::MAX, String::new());
    for i in 0..iters {
        let t = Instant::now();
        let g = guest.map(at_in, &host, HostViewAccess::ReadOnlySnapshot);
        map_ns.push(t.elapsed().as_nanos() as u64);
        first_map_sum = guest.sum(at_in, n);
        map_first_ns.push(t.elapsed().as_nanos() as u64);
        if i == 0 {
            mapped_sha = sha(guest.guest_bytes(at_in, size));
            (mapped_bytes, copied_bytes) = (g.mapped_bytes(), g.copied_bytes());
        }
        guest.cow.release_host_view(g).expect("release");
    }

    // Eager: same map, plus background threads that enter the pages while the guest runs; and
    // the default policy, which also copies small arrays instead of mapping them.
    let eager = HostViewOptions {
        prefault_threads: HOST_VIEW_PREFAULT_THREADS,
        copy_below_bytes: 0,
    };
    let mut variant = |options: HostViewOptions| {
        let (mut usable, mut first, mut copied) = (Vec::new(), Vec::new(), 0);
        for _ in 0..iters {
            let t = Instant::now();
            let g = guest.map_with(at_in, &host, HostViewAccess::ReadOnlySnapshot, options);
            usable.push(t.elapsed().as_nanos() as u64);
            let s = guest.sum(at_in, n);
            first.push(t.elapsed().as_nanos() as u64);
            assert_eq!(s, expected_sum);
            copied = g.copied_bytes();
            guest.cow.release_host_view(g).expect("release");
        }
        (usable, first, copied)
    };
    let (eager_ns, eager_first_ns, eager_copied) = variant(eager);
    let (policy_ns, policy_first_ns, policy_copied) = variant(HostViewOptions::default());
    let call_overhead_ns = time(iters, || {
        guest.sum(at_in, 0);
    });

    // Warm guest reduction over a held view versus native code on the host array.
    let grant = guest.map(at_in, &host, HostViewAccess::ReadOnlySnapshot);
    let mut warm_sum = 0.0;
    let guest_sum_ns = time(iters, || warm_sum = guest.sum(at_in, n));
    guest.cow.release_host_view(grant).expect("release");
    // Same guest code over ordinary copied guest pages, to separate engine codegen from mapping.
    guest
        .memory
        .view(&guest.store)
        .write(scratch as u64, host.bytes())
        .expect("write");
    let mut copied_pages_sum = 0.0;
    let guest_copied_sum_ns = time(iters, || copied_pages_sum = guest.sum(scratch, n));
    let mut native = 0.0;
    let native_sum_ns = time(iters, || {
        native = native_sum(std::hint::black_box(host.f64s()))
    });

    // Pinned input: the array lives in pages shared with the guest, so a new value is usable
    // as soon as the guest is called (the analogue of data born in shared memory).
    let pin = guest.map(at_in, &host, HostViewAccess::SharedReadWrite);
    let last_at = at_in + (size - 8) as u32;
    let mut pinned_ok = true;
    let pinned_input_ns: Vec<u64> = (0..iters)
        .map(|i| {
            host.f64s_mut()[n - 1] = i as f64 + 0.5;
            let t = Instant::now();
            let seen = guest.sum(last_at, 1);
            let ns = t.elapsed().as_nanos() as u64;
            pinned_ok &= seen == i as f64 + 0.5;
            ns
        })
        .collect();
    host.f64s_mut()[n - 1] = ((n - 1) % 1024) as f64;
    guest.cow.release_host_view(pin).expect("release");
    check(
        checks,
        &format!(
            "Pinned shared input: guest sees each host update {} MiB",
            size >> 20
        ),
        pinned_ok,
        format!("{iters} host writes read back by the guest without a transfer"),
    );

    // Guest-produced result: out = in * 2 written straight into a host-owned buffer.
    let in_grant = guest.map(at_in, &host, HostViewAccess::ReadOnlySnapshot);
    let rw_ns = time(iters, || {
        let g = guest.map(at_out, &out_host, HostViewAccess::SharedReadWrite);
        guest
            .scale
            .call(&mut guest.store, at_in, at_out, n as u32, 2.0)
            .expect("scale");
        guest.cow.release_host_view(g).expect("release");
    });
    let shared_out_sha = sha(out_host.bytes());
    // Pinned: one long-lived shared result view; each call writes straight into host pages.
    out_host.f64s_mut().fill(0.0);
    let pinned = guest.map(at_out, &out_host, HostViewAccess::SharedReadWrite);
    let rw_pinned_ns = time(iters, || {
        guest
            .scale
            .call(&mut guest.store, at_in, at_out, n as u32, 2.0)
            .expect("scale");
    });
    guest.cow.release_host_view(pinned).expect("release");
    let pinned_out_sha = sha(out_host.bytes());
    // Before: the guest writes into its own memory and the host copies the result out.
    let out_copy = HostBuf::zeroed(size);
    let copy_out_ns = time(iters, || {
        guest
            .scale
            .call(&mut guest.store, at_in, scratch, n as u32, 2.0)
            .expect("scale");
        // SAFETY: `out_copy` is a live writable mapping of `size` bytes.
        let dst = unsafe { std::slice::from_raw_parts_mut(out_copy.ptr, size) };
        guest
            .memory
            .view(&guest.store)
            .read(scratch as u64, dst)
            .expect("read");
    });
    guest.cow.release_host_view(in_grant).expect("release");
    let expected_out: Vec<u8> = host
        .f64s()
        .iter()
        .flat_map(|v| (v * 2.0).to_le_bytes())
        .collect();
    let expected_out_sha = sha(&expected_out);
    drop(expected_out);

    let mib = size >> 20;
    check(
        checks,
        &format!("SHA-256 parity {mib} MiB"),
        host_sha == mapped_sha && host_sha == copied_sha,
        format!("host {host_sha}, mapped guest view {mapped_sha}, copied guest bytes {copied_sha}"),
    );
    check(
        checks,
        &format!("Guest sum equals native sum {mib} MiB"),
        [
            first_copy_sum,
            first_map_sum,
            warm_sum,
            copied_pages_sum,
            native,
        ]
        .iter()
        .all(|s| *s == expected_sum),
        format!(
            "expected {expected_sum}; copy {first_copy_sum}, map {first_map_sum}, warm {warm_sum}, native {native}"
        ),
    );
    check(
        checks,
        &format!("Shared result buffer parity {mib} MiB"),
        shared_out_sha == expected_out_sha
            && pinned_out_sha == expected_out_sha
            && sha(out_copy.bytes()) == expected_out_sha,
        format!(
            "expected {expected_out_sha}, per-call shared {shared_out_sha}, pinned {pinned_out_sha}"
        ),
    );
    check(
        checks,
        &format!("Zero bytes copied for a page-aligned array {mib} MiB"),
        copied_bytes == 0 && mapped_bytes == size,
        format!("mapped {mapped_bytes}, copied {copied_bytes}"),
    );

    let p50 = |v: &[u64]| {
        let mut s = v.to_vec();
        s.sort_unstable();
        s[s.len() / 2]
    };
    json!({
        "bytes": size,
        "elements": n,
        "page_size": page(),
        "time_to_usable_ns": {
            "copy_into_warm_guest_pages": stats(copy_ns),
            "copy_into_fresh_guest": stats(copy_cold_ns),
            "map_read_only": stats(map_ns),
            "map_read_only_eager_prefault": stats(eager_ns.clone()),
            "default_policy": stats(policy_ns.clone()),
        },
        "transfer_plus_first_full_guest_sum_ns": {
            "copy_into_warm_guest_pages": stats(copy_first_ns),
            "copy_into_fresh_guest": stats(copy_cold_first_ns),
            "map_read_only": stats(map_first_ns),
            "map_read_only_eager_prefault": stats(eager_first_ns.clone()),
            "default_policy": stats(policy_first_ns.clone()),
        },
        "default_policy_bytes_copied": policy_copied,
        "eager_prefault_bytes_copied": eager_copied,
        "prefault_threads": HOST_VIEW_PREFAULT_THREADS,
        "guest_call_overhead_ns": stats(call_overhead_ns),
        "pinned_shared_input_signal_ns": stats(pinned_input_ns),
        "warm_reduction_ns": {
            "guest_simd_sum_over_view": stats(guest_sum_ns.clone()),
            "guest_simd_sum_over_copied_pages": stats(guest_copied_sum_ns.clone()),
            "native_host_sum": stats(native_sum_ns.clone()),
        },
        "warm_reduction_gib_per_s_p50": {
            "guest_simd_sum_over_view": gib_per_s(size, p50(&guest_sum_ns)),
            "guest_simd_sum_over_copied_pages": gib_per_s(size, p50(&guest_copied_sum_ns)),
            "native_host_sum": gib_per_s(size, p50(&native_sum_ns)),
        },
        "result_round_trip_ns": {
            "shared_view_mapped_per_call": stats(rw_ns),
            "pinned_shared_view": stats(rw_pinned_ns),
            "guest_memory_then_copy_out": stats(copy_out_ns),
        },
        "bytes_copied_per_transfer": {
            "copy_into_guest": size,
            "map_read_only": copied_bytes,
        },
        "memory_probes": [run_probe("copy", size), run_probe("ro", size), run_probe("rw", size)],
    })
}

/// System-wide anonymous ("internal") pages in bytes. Shared pages count once here, unlike
/// per-process footprint, which charges every mapping. Other processes add noise.
fn system_internal_bytes() -> u64 {
    let mut info: libc::vm_statistics64 = unsafe { std::mem::zeroed() };
    let mut count = (std::mem::size_of::<libc::vm_statistics64>() / 4) as u32;
    // SAFETY: HOST_VM_INFO64 into a correctly sized, live struct.
    #[allow(deprecated)]
    let kr = unsafe {
        libc::host_statistics64(
            libc::mach_host_self(),
            libc::HOST_VM_INFO64,
            (&mut info as *mut libc::vm_statistics64).cast(),
            &mut count,
        )
    };
    if kr != 0 {
        return 0;
    }
    info.internal_page_count as u64 * page() as u64
}

/// Fan-out in a fresh process: one host array made usable in `worlds` separate guests.
fn fanout(mode: &str, size: usize, worlds: usize) -> Json {
    let host = HostBuf::input(size);
    let expected = native_sum(host.f64s());
    let mut guests: Vec<(Guest, u32)> = (0..worlds)
        .map(|_| {
            let mut g = Guest::new();
            let at = g.landing(size, host.ptr);
            (g, at)
        })
        .collect();
    let (before, sys_before) = (footprint(), system_internal_bytes());
    let t = Instant::now();
    let grants: Vec<_> = guests
        .iter()
        .map(|(g, at)| match mode {
            "ro" => Some(g.map(*at, &host, HostViewAccess::ReadOnlySnapshot)),
            _ => {
                g.memory
                    .view(&g.store)
                    .write(*at as u64, host.bytes())
                    .expect("write");
                None
            }
        })
        .collect();
    let transfer_ns = t.elapsed().as_nanos() as u64;
    let t = Instant::now();
    let all_match = guests
        .iter_mut()
        .all(|(g, at)| g.sum(*at, size / 8) == expected);
    let sum_ns = t.elapsed().as_nanos() as u64;
    let (after, sys_after) = (footprint(), system_internal_bytes());
    for ((g, _), grant) in guests.iter().zip(grants) {
        if let Some(grant) = grant {
            g.cow.release_host_view(grant).expect("release");
        }
    }
    json!({
        "mode": mode, "bytes": size, "worlds": worlds, "all_sums_match": all_match,
        "transfer_all_ns": transfer_ns, "first_full_sum_all_ns": sum_ns,
        "added_process": {
            "ri_phys_footprint": after.0 as i64 - before.0 as i64,
            "rss": after.1 as i64 - before.1 as i64,
        },
        "added_system_internal_bytes_noisy": sys_after as i64 - sys_before as i64,
    })
}

fn run_fanout(mode: &str, size: usize, worlds: usize) -> Json {
    let exe = std::env::current_exe().expect("exe");
    let out = std::process::Command::new(exe)
        .args(["--fanout", mode, &size.to_string(), &worlds.to_string()])
        .output()
        .expect("fanout process");
    assert!(
        out.status.success(),
        "fanout failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).expect("fanout json")
}

/// A wide Arrow-like table: per column a validity bitmap and a values buffer, each 64-byte
/// aligned but not page aligned. Make the whole table usable, then sum two columns.
fn wide_table(iters: usize, checks: &mut Vec<Check>) -> Json {
    const COLUMNS: usize = 64;
    const ROWS: usize = 2 << 20;
    let values = ROWS * 8;
    let bitmap = ROWS / 8;
    let stride = (values + bitmap + 64).next_multiple_of(64);
    let region = HostBuf::zeroed(COLUMNS * stride + page());
    let mut buffers = Vec::new();
    for c in 0..COLUMNS {
        let base = 192 + c * stride;
        // SAFETY: offsets stay inside `region`.
        let (vptr, bptr) = unsafe { (region.ptr.add(base), region.ptr.add(base + values)) };
        // SAFETY: 64-byte aligned f64 column inside the region.
        let col = unsafe { std::slice::from_raw_parts_mut(vptr.cast::<f64>(), ROWS) };
        for (i, v) in col.iter_mut().enumerate() {
            *v = ((i + c) % 1024) as f64;
        }
        // SAFETY: bitmap bytes inside the region.
        unsafe { std::ptr::write_bytes(bptr, 0xFF, bitmap) };
        buffers.push((vptr as *const u8, values));
        buffers.push((bptr as *const u8, bitmap));
    }
    let table_bytes: usize = buffers.iter().map(|b| b.1).sum();
    let expected: f64 = [3usize, 40]
        .iter()
        .map(|c| (0..ROWS).map(|i| ((i + c) % 1024) as f64).sum::<f64>())
        .sum();
    let mut guest = Guest::new();
    let landings: Vec<u32> = buffers
        .iter()
        .map(|(p, len)| guest.landing(*len, *p))
        .collect();
    let sum_two = |g: &mut Guest| g.sum(landings[6], ROWS) + g.sum(landings[80], ROWS);
    let mut copy_ns = Vec::new();
    let mut copy_total = Vec::new();
    let mut copy_result = 0.0;
    for _ in 0..iters {
        let t = Instant::now();
        let view = guest.memory.view(&guest.store);
        for ((p, len), at) in buffers.iter().zip(&landings) {
            // SAFETY: each buffer lies inside `region`.
            view.write(*at as u64, unsafe { std::slice::from_raw_parts(*p, *len) })
                .expect("write");
        }
        copy_ns.push(t.elapsed().as_nanos() as u64);
        copy_result = sum_two(&mut guest);
        copy_total.push(t.elapsed().as_nanos() as u64);
    }
    let (mut map_ns, mut map_total) = (Vec::new(), Vec::new());
    let (mut map_result, mut copied) = (0.0, 0);
    for _ in 0..iters {
        let t = Instant::now();
        let grants: Vec<_> = buffers
            .iter()
            .zip(&landings)
            .map(|((p, len), at)| {
                // SAFETY: each buffer lies inside the live `region`.
                unsafe {
                    guest.cow.map_host_view(
                        *at as usize,
                        *p,
                        *len,
                        HostViewAccess::ReadOnlySnapshot,
                    )
                }
                .expect("map")
            })
            .collect();
        map_ns.push(t.elapsed().as_nanos() as u64);
        map_result = sum_two(&mut guest);
        map_total.push(t.elapsed().as_nanos() as u64);
        copied = grants.iter().map(HostViewGrant::copied_bytes).sum();
        for g in grants {
            guest.cow.release_host_view(g).expect("release");
        }
    }
    check(
        checks,
        "Wide table: both paths give the same two-column sum",
        copy_result == expected && map_result == expected,
        format!(
            "expected {expected}, copy {copy_result}, map {map_result}; map copied {copied} of {table_bytes} bytes"
        ),
    );
    json!({
        "columns": COLUMNS, "rows": ROWS, "buffers": buffers.len(), "table_bytes": table_bytes,
        "map_bytes_copied_partial_pages": copied,
        "time_to_usable_ns": { "copy_all_buffers_warm": stats(copy_ns), "map_all_buffers_read_only": stats(map_ns) },
        "usable_plus_sum_two_columns_ns": { "copy_all_buffers_warm": stats(copy_total), "map_all_buffers_read_only": stats(map_total) },
    })
}

fn safety_checks(checks: &mut Vec<Check>) {
    let mut guest = Guest::new();
    let host = HostBuf::input(4 * page());
    let at = guest.landing(host.len, host.ptr);

    // Arrow and SIMD alignment: a 64-byte aligned host column lands 64-byte aligned.
    let col = unsafe { host.ptr.add(192) };
    let landing = host_view_landing_offset(at as usize + 8, col).expect("landing");
    // SAFETY: `col..col+2*page` lies inside `host`.
    let g = unsafe {
        guest
            .cow
            .map_host_view(landing, col, 2 * page(), HostViewAccess::ReadOnlySnapshot)
    }
    .expect("map column");
    check(
        checks,
        "Arrow 64-byte and SIMD alignment kept",
        landing % 64 == 0 && g.copied_bytes() < 2 * page(),
        format!(
            "guest offset {landing} (mod 64 = {}), copied {} of {} bytes",
            landing % 64,
            g.copied_bytes(),
            g.len()
        ),
    );
    guest.cow.release_host_view(g).expect("release");

    // Out-of-bounds guest reads trap; the host survives and keeps running guests.
    let size = guest.memory.view(&guest.store).data_size() as u32;
    let trap = guest.sum.call(&mut guest.store, size - 8, 16);
    check(
        checks,
        "Guest read past linear memory traps",
        trap.as_ref()
            .is_err_and(|e| e.to_string().contains("out of bounds")),
        format!("{:?}", trap.map_err(|e| e.to_string())),
    );
    // Out-of-bounds grants never map.
    let oob = unsafe {
        guest.cow.map_host_view(
            size as usize - page(),
            host.ptr,
            host.len,
            HostViewAccess::ReadOnlySnapshot,
        )
    };
    check(
        checks,
        "Grant past linear memory is refused",
        matches!(oob, Err(HostViewError::OutOfBounds { .. })),
        format!("{oob:?}"),
    );

    // Read-only: guest writes stay private.
    let g = guest.map(at, &host, HostViewAccess::ReadOnlySnapshot);
    let before = sha(host.bytes());
    guest
        .scale
        .call(&mut guest.store, at, at, (host.len / 8) as u32, 3.0)
        .expect("in-place scale");
    check(
        checks,
        "Read-only view: guest writes never reach the host",
        sha(host.bytes()) == before && sha(guest.guest_bytes(at, host.len)) != before,
        "host SHA-256 unchanged after an in-place guest write".into(),
    );
    guest.cow.release_host_view(g).expect("release");

    // Shared: snapshot and rewind are refused while live; release unmaps.
    let g = guest.map(at, &host, HostViewAccess::SharedReadWrite);
    let snap = guest.cow.snapshot_cow();
    check(
        checks,
        "Snapshot with a live shared view is refused with a typed error",
        matches!(snap, Err(MemoryError::UnsupportedOperation { .. })),
        format!("{:?}", snap.map(|_| ())),
    );
    let kept = sha(host.bytes());
    guest.cow.release_host_view(g.clone()).expect("release");
    let zeros = guest.guest_bytes(at, host.len).iter().all(|b| *b == 0);
    let twice = guest.cow.release_host_view(g);
    check(
        checks,
        "Use after release cannot reach host memory",
        zeros && sha(host.bytes()) == kept && matches!(twice, Err(HostViewError::UnknownGrant(_))),
        "range reads zero pages after release; second release is UnknownGrant".into(),
    );
    check(
        checks,
        "Snapshot succeeds after release",
        guest.cow.snapshot_cow().is_ok(),
        "snapshot_cow ok".into(),
    );
}

fn load_average() -> Json {
    let mut avg = [0f64; 3];
    // SAFETY: writes three doubles into a live array.
    let n = unsafe { libc::getloadavg(avg.as_mut_ptr(), 3) };
    if n == 3 { json!(avg) } else { Json::Null }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("--fanout") {
        println!(
            "{}",
            fanout(
                &args[2],
                args[3].parse().expect("size"),
                args[4].parse().expect("worlds")
            )
        );
        return;
    }
    if args.get(1).map(String::as_str) == Some("--probe") {
        let size = args[3].parse().expect("size");
        println!("{}", probe(&args[2], size));
        return;
    }
    let arg = |name: &str| {
        args.iter()
            .position(|a| a == name)
            .and_then(|i| args.get(i + 1))
            .cloned()
    };
    let sizes: Vec<usize> = arg("--sizes")
        .unwrap_or_else(|| "1048576,67108864,1073741824".into())
        .split(',')
        .map(|s| s.parse().expect("size"))
        .collect();
    let iters: usize = arg("--iters").map_or(41, |s| s.parse().expect("iters"));
    let load_start = load_average();
    let mut checks = Vec::new();
    safety_checks(&mut checks);
    let results: Vec<Json> = sizes
        .iter()
        .map(|s| {
            let it = if *s >= 1 << 30 { iters.min(21) } else { iters };
            measure_size(*s, it, &mut checks)
        })
        .collect();
    let fan_bytes = 256 << 20;
    let fan_worlds = 16;
    let fan = [
        run_fanout("copy", fan_bytes, fan_worlds),
        run_fanout("ro", fan_bytes, fan_worlds),
    ];
    check(
        &mut checks,
        "Fan-out: every world sums the shared array correctly",
        fan.iter().all(|f| f["all_sums_match"] == true),
        format!("{fan_worlds} worlds x {} MiB", fan_bytes >> 20),
    );
    let table = wide_table(iters, &mut checks);
    let out = json!({
        "memory_style": std::env::var("ENG19_MEMORY_STYLE").unwrap_or_else(|_| "static".into()),
        "load_average_start": load_start,
        "fanout": fan,
        "wide_table": table,
        "results": results,
        "load_average_end": load_average(),
        "checks": checks.iter().map(|c| json!({"name": c.name, "passed": c.passed, "detail": c.detail})).collect::<Vec<_>>(),
    });
    let text = serde_json::to_string_pretty(&out).expect("json");
    match arg("--out") {
        Some(path) => std::fs::write(path, text).expect("write output"),
        None => println!("{text}"),
    }
    if checks.iter().any(|c| !c.passed) {
        std::process::exit(1);
    }
}

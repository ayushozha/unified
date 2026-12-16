// Shared 1,000,000-Instance 3D Robotic Arm RL Benchmark & Trainer
// Compiled identically against Current Wasmer (7.x) and Wasmer 8 (wasmer-engine 8.0).

#[cfg(not(feature = "wasmer8"))]
use wasmer as rt;
#[cfg(feature = "wasmer8")]
use wasmer_engine as rt;

use rt::sys::NativeEngineExt;
use rt::{imports, Engine, Instance, Module, Store, TypedFunction};
use std::env;
use std::fs;
use std::mem;
use std::ptr::{self, NonNull};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Barrier};
use std::thread;
use std::time::Instant;
use wasmer_compiler::Tunables;
use wasmer_types::{MemoryError, MemoryStyle, MemoryType, Pages, TableStyle, TableType, WASM_PAGE_SIZE};
use wasmer_vm::{
    LinearMemory, VMConfig, VMMemory, VMMemoryDefinition, VMTable, VMTableDefinition,
};

const FORGE_IO_OFFSET: usize = 8192;
const FORGE_SENTINEL_OFF: usize = 16380;
const FORGE_SENTINEL_MAGIC: u32 = 0x5A17_0000;
const N_WEIGHTS: usize = 174;
const N_WEIGHTS_PAD: usize = 176;

const MODE_EVAL_ONLY: u32 = 0;
const MODE_EVAL_BRANCHED: u32 = 1;

#[repr(C)]
#[derive(Clone, Copy)]
struct ForgeIO {
    id: u32,
    mode: u32,
    rng: u32,
    regime: u32,
    steps: u32,
    substeps: u32,
    solved: u32,
    fault: u32,
    stage: u32,
    branches_used: u32,
    peak_force_n: f32,
    final_depth_mm: f32,
    reward: f32,
    min_tip_err_mm: f32,

    mass_kg: f32,
    friction_mu: f32,
    slap_fx_n: f32,
    slap_fy_n: f32,
    vis_err_x_m: f32,
    vis_err_y_m: f32,
    pick_x_m: f32,
    pick_y_m: f32,
    sock_x_m: f32,
    sock_y_m: f32,

    weights: [f32; N_WEIGHTS_PAD],
}

const _: () = assert!(mem::size_of::<ForgeIO>() == 800);

// Mach kernel physical memory footprint & resident set size on macOS arm64
#[repr(C)]
struct MachTaskBasicInfo {
    virtual_size: u64,
    resident_size: u64,
    resident_size_max: u64,
    user_time: [u32; 2],
    system_time: [u32; 2],
    policy: i32,
    suspend_count: i32,
}

unsafe extern "C" {
    fn mach_task_self() -> u32;
    fn task_info(
        target_task: u32,
        flavor: u32,
        task_info_out: *mut i32,
        task_info_outCnt: *mut u32,
    ) -> i32;
}

fn process_rss_and_virtual() -> (u64, u64) {
    const MACH_TASK_BASIC_INFO: u32 = 20;
    let mut info: MachTaskBasicInfo = unsafe { mem::zeroed() };
    let mut count = (mem::size_of::<MachTaskBasicInfo>() / mem::size_of::<u32>()) as u32;
    let kr = unsafe {
        task_info(
            mach_task_self(),
            MACH_TASK_BASIC_INFO,
            (&raw mut info) as *mut i32,
            &raw mut count,
        )
    };
    if kr == 0 {
        (info.resident_size, info.virtual_size)
    } else {
        (0, 0)
    }
}

// Demand-paged anonymous mmap arena holding `slots` x 64 KiB disjoint Wasm linear memories
struct MmapArena {
    base: *mut u8,
    total_bytes: usize,
    slots: usize,
    next_slot: AtomicUsize,
}

unsafe impl Send for MmapArena {}
unsafe impl Sync for MmapArena {}

impl MmapArena {
    fn new(slots: usize) -> Self {
        let total_bytes = slots.checked_mul(WASM_PAGE_SIZE as usize).unwrap();
        let ptr = unsafe {
            libc::mmap(
                ptr::null_mut(),
                total_bytes,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_PRIVATE | libc::MAP_ANON,
                -1,
                0,
            )
        };
        assert!(ptr != libc::MAP_FAILED, "mmap failed for {total_bytes} bytes");
        Self {
            base: ptr as *mut u8,
            total_bytes,
            slots,
            next_slot: AtomicUsize::new(0),
        }
    }

    fn alloc_slot(&self) -> *mut u8 {
        let idx = self.next_slot.fetch_add(1, Ordering::Relaxed);
        assert!(idx < self.slots, "Arena slot overflow: {idx} >= {}", self.slots);
        unsafe { self.base.add(idx * (WASM_PAGE_SIZE as usize)) }
    }
}

impl Drop for MmapArena {
    fn drop(&mut self) {
        unsafe {
            libc::munmap(self.base as *mut libc::c_void, self.total_bytes);
        }
    }
}

#[derive(Debug)]
struct ArenaSliceMemory {
    ty: MemoryType,
    vm_def_loc: NonNull<VMMemoryDefinition>,
}

unsafe impl Send for ArenaSliceMemory {}
unsafe impl Sync for ArenaSliceMemory {}

#[inline]
fn one_page() -> Pages {
    #[cfg(not(feature = "wasmer8"))]
    {
        Pages(1)
    }
    #[cfg(feature = "wasmer8")]
    {
        Pages::ONE
    }
}

impl LinearMemory for ArenaSliceMemory {
    fn ty(&self) -> MemoryType {
        self.ty
    }
    fn size(&self) -> Pages {
        one_page()
    }
    fn style(&self) -> MemoryStyle {
        MemoryStyle::Dynamic {
            offset_guard_size: 0,
        }
    }
    fn grow(&mut self, delta: Pages) -> Result<Pages, MemoryError> {
        #[cfg(not(feature = "wasmer8"))]
        let is_zero = delta.0 == 0;
        #[cfg(feature = "wasmer8")]
        let is_zero = delta.pages() == 0;
        if is_zero {
            return Ok(one_page());
        }
        Err(MemoryError::CouldNotGrow {
            current: one_page(),
            attempted_delta: delta,
        })
    }
    fn vmmemory(&self) -> NonNull<VMMemoryDefinition> {
        self.vm_def_loc
    }
    fn try_clone(&self) -> Result<Box<dyn LinearMemory + Send + Sync + 'static>, MemoryError> {
        Err(MemoryError::Generic("fixed arena memory".into()))
    }
    fn copy(&self) -> Result<Box<dyn LinearMemory + Send + Sync + 'static>, MemoryError> {
        Err(MemoryError::Generic("fixed arena memory".into()))
    }
}

struct ArenaDynamicTunables {
    arena: Arc<MmapArena>,
    vm_cfg: VMConfig,
}

impl ArenaDynamicTunables {
    fn new(arena: Arc<MmapArena>) -> Self {
        Self {
            arena,
            vm_cfg: VMConfig {
                wasm_stack_size: Some(32 * 1024),
            },
        }
    }
}

impl Tunables for ArenaDynamicTunables {
    fn memory_style(&self, _memory: &MemoryType) -> MemoryStyle {
        MemoryStyle::Dynamic {
            offset_guard_size: 0,
        }
    }
    fn table_style(&self, _table: &TableType) -> TableStyle {
        TableStyle::CallerChecksSignature
    }
    fn create_host_memory(
        &self,
        ty: &MemoryType,
        style: &MemoryStyle,
    ) -> Result<VMMemory, MemoryError> {
        VMMemory::new(ty, style)
    }
    unsafe fn create_vm_memory(
        &self,
        ty: &MemoryType,
        _style: &MemoryStyle,
        mut vm_definition_location: NonNull<VMMemoryDefinition>,
    ) -> Result<VMMemory, MemoryError> {
        let base = self.arena.alloc_slot();
        unsafe {
            let md = vm_definition_location.as_mut();
            md.base = base;
            md.current_length = WASM_PAGE_SIZE as usize;
        }
        let custom: Box<dyn LinearMemory + Send + Sync + 'static> = Box::new(ArenaSliceMemory {
            ty: *ty,
            vm_def_loc: vm_definition_location,
        });
        Ok(VMMemory::from_custom(custom))
    }
    fn create_host_table(&self, ty: &TableType, style: &TableStyle) -> Result<VMTable, String> {
        VMTable::new(ty, style)
    }
    unsafe fn create_vm_table(
        &self,
        ty: &TableType,
        style: &TableStyle,
        vm_definition_location: NonNull<VMTableDefinition>,
    ) -> Result<VMTable, String> {
        unsafe { VMTable::from_definition(ty, style, vm_definition_location) }
    }
    fn vmconfig(&self) -> &VMConfig {
        &self.vm_cfg
    }
}

fn make_engine(compiler_name: &str, tunables: Option<ArenaDynamicTunables>) -> Engine {
    let mut engine = match compiler_name {
        "singlepass" => {
            let c = wasmer_compiler_singlepass::Singlepass::default();
            Engine::new(Box::new(c), Default::default(), Default::default())
        }
        "cranelift" => {
            let c = wasmer_compiler_cranelift::Cranelift::default();
            Engine::new(Box::new(c), Default::default(), Default::default())
        }
        other => panic!("Unsupported compiler: {other}"),
    };
    if let Some(t) = tunables {
        engine.set_tunables(t);
    }
    engine
}

// Hand-assembled minimal Wasm binary exporting `memory` (1 page = 65536 B) and `oob(i32) -> i32` doing `i32.load`
const HOSTILE_OOB_WASM: &[u8] = &[
    0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00, // magic + version
    0x01, 0x06, 0x01, 0x60, 0x01, 0x7f, 0x01, 0x7f, // type 0: (i32) -> i32
    0x03, 0x02, 0x01, 0x00,                         // func 0 uses type 0
    0x05, 0x04, 0x01, 0x01, 0x01, 0x01,             // memory 0: min=1 max=1
    0x07, 0x10, 0x02,                               // exports: 2 (16 bytes)
    0x06, 0x6d, 0x65, 0x6d, 0x6f, 0x72, 0x79, 0x02, 0x00, // "memory"
    0x03, 0x6f, 0x6f, 0x62, 0x00, 0x00,             // "oob"
    0x0a, 0x09, 0x01, 0x07, 0x00, 0x20, 0x00, 0x28, 0x02, 0x00, 0x0b, // local.get 0; i32.load align=4 offset=0; end
];

fn verify_oob_bounds_isolation(compiler_name: &str) -> bool {
    let arena = Arc::new(MmapArena::new(2));
    let engine = make_engine(compiler_name, Some(ArenaDynamicTunables::new(arena.clone())));
    let mut store = Store::new(engine);
    let module = Module::new(&store, HOSTILE_OOB_WASM).expect("compile hostile oob wasm");
    let imp = imports! {};
    let inst0 = Instance::new(&mut store, &module, &imp).expect("inst0");
    let inst1 = Instance::new(&mut store, &module, &imp).expect("inst1");
    let ptr0 = arena.base;
    let ptr1 = unsafe { arena.base.add(WASM_PAGE_SIZE as usize) };
    unsafe {
        (ptr0.add(65532) as *mut u32).write_unaligned(0x1234_5678);
        (ptr1 as *mut u32).write_unaligned(0xDEAD_BEEF);
    }
    let oob0: TypedFunction<i32, i32> = inst0.exports.get_typed_function(&store, "oob").unwrap();
    let _keep1 = inst1;
    let ok_last = oob0.call(&mut store, 65532).expect("in-bounds read at 65532");
    assert_eq!(ok_last as u32, 0x1234_5678);
    // Attempt to read byte 0 of adjacent Sandbox #1 (offset 65536) and overlap boundary (offset 65533)
    let trap_65536 = oob0.call(&mut store, 65536);
    let trap_65533 = oob0.call(&mut store, 65533);
    let neighbor_intact = unsafe { (ptr1 as *const u32).read_unaligned() == 0xDEAD_BEEF };
    trap_65536.is_err() && trap_65533.is_err() && neighbor_intact
}

#[inline]
fn r01(state: &mut u32) -> f32 {
    let mut x = *state;
    if x == 0 {
        x = 1;
    }
    x ^= x << 13;
    x ^= x >> 17;
    x ^= x << 5;
    *state = x;
    ((x & 0x00FF_FFFF) as f32) * (1.0 / 16_777_216.0)
}

#[inline]
fn rsym(state: &mut u32) -> f32 {
    2.0 * r01(state) - 1.0
}

#[inline]
fn populate_workcell(
    io: &mut ForgeIO,
    id: u32,
    seed_salt: u32,
    ood_stress: bool,
    mode: u32,
    weights: &[f32; N_WEIGHTS_PAD],
) {
    let reg = id % 100;
    let m_tier = (reg / 10) as f32;
    let f_tier = (reg % 10) as f32;
    let mut s = (id.wrapping_add(1))
        .wrapping_mul(2_654_435_761)
        ^ seed_salt;
    if s == 0 {
        s = 0x9E37_79B9;
    }

    let mass_scale = if ood_stress { 1.10 } else { 1.0 };
    let vis_scale = if ood_stress { 0.0056 } else { 0.0052 };

    io.id = id;
    io.mode = mode;
    io.rng = s;
    io.regime = reg;
    io.steps = 0;
    io.substeps = 0;
    io.solved = 0;
    io.fault = 0;
    io.stage = 0;
    io.branches_used = 0;
    io.peak_force_n = 0.0;
    io.final_depth_mm = 0.0;
    io.reward = 0.0;
    io.min_tip_err_mm = 0.0;

    io.mass_kg = (0.15 + 0.15 * m_tier) * mass_scale;
    io.friction_mu = (0.92 - 0.077 * f_tier).max(0.18);
    io.slap_fx_n = (0.8 + 0.85 * f_tier) * if r01(&mut s) > 0.5 { 1.0 } else { -1.0 };
    io.slap_fy_n = (0.4 + 0.35 * f_tier) * rsym(&mut s);
    io.vis_err_x_m = vis_scale * rsym(&mut s);
    io.vis_err_y_m = vis_scale * rsym(&mut s);
    io.pick_x_m = 0.43 + 0.05 * rsym(&mut s);
    io.pick_y_m = -0.20 + 0.035 * rsym(&mut s);
    io.sock_x_m = 0.43 + 0.05 * rsym(&mut s);
    io.sock_y_m = 0.20 + 0.035 * rsym(&mut s);
    io.weights = *weights;
}

#[derive(Clone, Default)]
struct FleetMetrics {
    generation: usize,
    solved: u64,
    faults: [u64; 6],
    stages: [u64; 5],
    regime_solved: Vec<u32>,
    control_steps: u64,
    physics_substeps: u64,
    branches_forked: u64,
    sum_reward: f64,
    sum_peak_force: f64,
    sum_depth_mm: f64,
    solved_steps_hist: Vec<u32>,
    median_steps: u32,
    hash: u64,
    wall_sec: f64,
}

struct LiveSandbox {
    call: TypedFunction<(), i32>,
    mem_base: *mut u8,
}

// Safety: Each worker thread exclusively owns its Store, Arena, and Vec<LiveSandbox>.
// Only immutable policy tables and summary stats cross thread boundaries at barriers.

pub fn run_main(runtime_label: &str) {
    let args: Vec<String> = env::args().collect();
    let mut wasm_path = String::from("../guest/forge_arm.wasm");
    let mut compiler_name = String::from("cranelift");
    let mut run_mode = String::from("full-train");
    let mut out_path = String::from("../results/run.json");
    let mut total_agents: usize = 1_000_000;
    let mut generations: usize = 20;
    let mut eval_mode: u32 = MODE_EVAL_BRANCHED;

    let mut idx = 1;
    while idx < args.len() {
        match args[idx].as_str() {
            "--wasm" => {
                wasm_path = args[idx + 1].clone();
                idx += 2;
            }
            "--compiler" => {
                compiler_name = args[idx + 1].clone();
                idx += 2;
            }
            "--mode" => {
                run_mode = args[idx + 1].clone();
                idx += 2;
            }
            "--out" => {
                out_path = args[idx + 1].clone();
                idx += 2;
            }
            "--agents" => {
                total_agents = args[idx + 1].parse().unwrap();
                idx += 2;
            }
            "--generations" => {
                generations = args[idx + 1].parse().unwrap();
                idx += 2;
            }
            "--unbranched" => {
                eval_mode = MODE_EVAL_ONLY;
                idx += 1;
            }
            other => panic!("Unknown flag: {other}"),
        }
    }

    let num_threads: usize = 16;
    assert!(total_agents > 0, "need at least one fleet");
    assert_eq!(total_agents % num_threads, 0);
    let per_thread = total_agents / num_threads;

    let wasm_bytes = Arc::new(fs::read(&wasm_path).expect("read forge_arm.wasm"));

    // 1. Out-of-Bounds Isolation Trap Verification
    let oob_isolated = verify_oob_bounds_isolation(&compiler_name);
    assert!(oob_isolated, "OOB bounds isolation check failed!");

    // 2. Module Compile Latency Benchmark (9 trials, median, with Dynamic tunables matching 1M fleet)
    let mut compile_samples = Vec::with_capacity(9);
    for _ in 0..9 {
        let dummy_arena = Arc::new(MmapArena::new(1));
        let eng = make_engine(&compiler_name, Some(ArenaDynamicTunables::new(dummy_arena)));
        let st = Store::new(eng);
        let t0 = Instant::now();
        let m = Module::new(&st, wasm_bytes.as_slice()).expect("compile forge_arm.wasm");
        compile_samples.push(t0.elapsed().as_secs_f64() * 1000.0);
        drop(m);
    }
    compile_samples.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let compile_ms = compile_samples[4];

    // 3. Shared Policy Table: 100 Sim-to-Real Chaos Regimes x 176 floats
    let mut init_weights = [[0.0f32; N_WEIGHTS_PAD]; 100];
    let mut wrng: u32 = 424_242;
    for w in 0..N_WEIGHTS {
        let v = 0.02 * rsym(&mut wrng);
        for reg in 0..100 {
            init_weights[reg][w] = v;
        }
    }
    let shared_policies = Arc::new(std::sync::RwLock::new(init_weights));

    // Pre-compile ONE Engine + Module shared across all 16 worker Stores?
    // Wait: each worker thread has its OWN MmapArena in its Engine Tunables so lock-free slot allocation
    // has zero cross-thread contention and deterministic thread-local memory locality!
    let (rss_before, virt_before) = process_rss_and_virtual();

    let ready_barrier = Arc::new(Barrier::new(num_threads + 1));
    let step_start_barrier = Arc::new(Barrier::new(num_threads + 1));
    let step_done_barrier = Arc::new(Barrier::new(num_threads + 1));

    #[derive(Clone, Copy)]
    enum Command {
        FullSweep {
            generation: usize,
            seed_salt: u32,
            ood: bool,
            mode: u32,
        },
        TrainRound {
            generation: usize,
            mode: u32,
        },
        Shutdown,
    }

    let shared_cmd = Arc::new(std::sync::RwLock::new(Command::Shutdown));
    let worker_fleet_out: Arc<Vec<std::sync::Mutex<FleetMetrics>>> = Arc::new(
        (0..num_threads)
            .map(|_| std::sync::Mutex::new(FleetMetrics::default()))
            .collect(),
    );
    // For TrainRound: 16 threads split the 100 Chaos Regimes cleanly (threads 0..15 handle subsets of 0..100)
    let train_updates_out: Arc<std::sync::Mutex<(usize, u64, u64)>> =
        Arc::new(std::sync::Mutex::new((0, 0, 0))); // (accepted_regimes, train_episodes, train_substeps)

    let t_inst_start = Instant::now();
    let mut handles = Vec::with_capacity(num_threads);

    for tid in 0..num_threads {
        let wasm_bytes = wasm_bytes.clone();
        let compiler_name = compiler_name.clone();
        let ready_b = ready_barrier.clone();
        let start_b = step_start_barrier.clone();
        let done_b = step_done_barrier.clone();
        let cmd_lock = shared_cmd.clone();
        let policies_lock = shared_policies.clone();
        let fleet_out = worker_fleet_out.clone();
        let train_out = train_updates_out.clone();

        handles.push(thread::spawn(move || {
            let arena = Arc::new(MmapArena::new(per_thread));
            let engine = make_engine(&compiler_name, Some(ArenaDynamicTunables::new(arena.clone())));
            let mut store = Store::new(engine);
            let module = Module::new(&store, wasm_bytes.as_slice()).expect("worker compile");
            let imp = imports! {};

            let base_id = (tid * per_thread) as u32;
            let mut sandboxes: Vec<LiveSandbox> = Vec::with_capacity(per_thread);
            let mut first_sweep_ns = Vec::with_capacity(per_thread);

            for local_i in 0..per_thread {
                let id = base_id + (local_i as u32);
                let inst = Instance::new(&mut store, &module, &imp).expect("instantiate 1M guest");
                let call: TypedFunction<(), i32> = inst
                    .exports
                    .get_typed_function(&store, "episode")
                    .expect("get episode fn");
                let mem_base = unsafe { arena.base.add(local_i * (WASM_PAGE_SIZE as usize)) };
                if local_i > 0 {
                    assert_ne!(mem_base, sandboxes[local_i - 1].mem_base);
                }
                unsafe {
                    let sent_ptr = mem_base.add(FORGE_SENTINEL_OFF) as *mut u32;
                    sent_ptr.write_unaligned(FORGE_SENTINEL_MAGIC ^ id);
                }
                sandboxes.push(LiveSandbox { call, mem_base });
            }

            // Signal all 62,500 live instances in this worker are instantiated and resident!
            ready_b.wait();

            loop {
                start_b.wait();
                let cmd = *cmd_lock.read().unwrap();
                match cmd {
                    Command::Shutdown => {
                        done_b.wait();
                        break;
                    }
                    Command::FullSweep {
                        generation,
                        seed_salt,
                        ood,
                        mode,
                    } => {
                        let pols = *policies_lock.read().unwrap();
                        let mut m = FleetMetrics {
                            generation,
                            regime_solved: vec![0u32; 100],
                            solved_steps_hist: vec![0u32; 162],
                            hash: 14_695_981_039_346_656_037u64,
                            ..Default::default()
                        };

                        for (local_i, sb) in sandboxes.iter().enumerate() {
                            let id = base_id + (local_i as u32);
                            let reg = (id % 100) as usize;
                            unsafe {
                                let io = &mut *(sb.mem_base.add(FORGE_IO_OFFSET) as *mut ForgeIO);
                                populate_workcell(io, id, seed_salt, ood, mode, &pols[reg]);
                            }
                            let start = (generation == 0 && !ood).then(Instant::now);
                            let ret = sb.call.call(&mut store).expect("guest episode call");
                            if let Some(start) = start {
                                first_sweep_ns.push(start.elapsed().as_nanos() as u64);
                            }
                            assert_eq!(ret as u32, id);
                            unsafe {
                                let sent =
                                    (sb.mem_base.add(FORGE_SENTINEL_OFF) as *const u32).read_unaligned();
                                assert_eq!(sent, FORGE_SENTINEL_MAGIC ^ id, "Memory sentinel corrupted!");
                                let io = &*(sb.mem_base.add(FORGE_IO_OFFSET) as *const ForgeIO);
                                if io.solved == 1 {
                                    m.solved += 1;
                                    m.regime_solved[reg] += 1;
                                    let st_idx = (io.steps as usize).min(160);
                                    m.solved_steps_hist[st_idx] += 1;
                                } else {
                                    m.solved_steps_hist[161] += 1;
                                }
                                m.faults[(io.fault as usize).min(5)] += 1;
                                m.stages[(io.stage as usize).min(4)] += 1;
                                m.control_steps += io.steps as u64;
                                m.physics_substeps += io.substeps as u64;
                                m.branches_forked += io.branches_used as u64;
                                m.sum_reward += io.reward as f64;
                                m.sum_peak_force += io.peak_force_n as f64;
                                m.sum_depth_mm += io.final_depth_mm as f64;

                                let rec = ((io.solved as u64) << 32)
                                    | ((io.fault as u64) << 24)
                                    | ((io.steps as u64) << 8)
                                    | (io.stage as u64);
                                m.hash ^= rec;
                                m.hash = m.hash.wrapping_mul(1_099_511_628_211);
                            }
                        }

                        *fleet_out[tid].lock().unwrap() = m;
                        done_b.wait();
                    }
                    Command::TrainRound { generation, mode } => {
                        // Each worker thread optimizes its assigned subset of the 100 Chaos Regimes
                        // by executing episodes directly inside its live resident Wasmer sandboxes!
                        let cur_pols = *policies_lock.read().unwrap();
                        let mut updated_list: Vec<(usize, [f32; N_WEIGHTS_PAD])> = Vec::new();
                        let mut local_accepted = 0usize;
                        let mut local_eps = 0u64;
                        let mut local_subs = 0u64;

                        let sigma = (0.16_f32 / (1.0_f32 + 0.045_f32 * (generation as f32))).max(0.035_f32);
                        let lr = (0.11_f32 / (1.0_f32 + 0.025_f32 * (generation as f32))).max(0.03_f32);
                        let dirs = 24usize;
                        let tasks_per_dir = 10usize;
                        let val_tasks = 40usize;
                        let mut sb_cursor = 0usize;

                        let mut eval_candidate =
                            |reg: usize,
                             weights: &[f32; N_WEIGHTS_PAD],
                             task_offset: usize,
                             n_tasks: usize|
                             -> f32 {
                                let mut total_r = 0.0f32;
                                for t in 0..n_tasks {
                                    let sb = &sandboxes[sb_cursor % sandboxes.len()];
                                    sb_cursor += 1;
                                    let synthetic_id =
                                        ((task_offset + t) * 100 + reg) as u32;
                                    let expected_id = base_id + ((sb_cursor - 1) % sandboxes.len()) as u32;
                                    unsafe {
                                        let io = &mut *(sb.mem_base.add(FORGE_IO_OFFSET)
                                            as *mut ForgeIO);
                                        populate_workcell(
                                            io,
                                            synthetic_id,
                                            0xA5A5_0000,
                                            false,
                                            mode,
                                            weights,
                                        );
                                        // Keep io.id aligned with sandbox slot identity check while using regime `reg`
                                        io.id = expected_id;
                                        io.regime = reg as u32;
                                    }
                                    let ret = sb.call.call(&mut store).expect("train call");
                                    assert_eq!(ret as u32, expected_id);
                                    unsafe {
                                        let sent = (sb.mem_base.add(FORGE_SENTINEL_OFF)
                                            as *const u32)
                                            .read_unaligned();
                                        assert_eq!(sent, FORGE_SENTINEL_MAGIC ^ expected_id);
                                        let io = &*(sb.mem_base.add(FORGE_IO_OFFSET)
                                            as *const ForgeIO);
                                        total_r += io.reward;
                                        local_eps += 1;
                                        local_subs += io.substeps as u64;
                                    }
                                }
                                total_r / (n_tasks as f32)
                            };

                        for reg in (tid..100).step_by(num_threads) {
                            let base_w = cur_pols[reg];
                            let mut rng = ((generation as u32 + 1) * 7919) ^ ((reg as u32 + 1) * 1_047_29);
                            let mut eps_mat = [[0.0f32; N_WEIGHTS_PAD]; 24];
                            let mut diffs = [0.0f32; 24];
                            let mut best_sample_w = base_w;
                            let mut best_sample_score = f32::NEG_INFINITY;

                            let batch_base = (generation * 131 + 17) % 9000;
                            for k in 0..dirs {
                                for w in 0..N_WEIGHTS {
                                    eps_mat[k][w] = rsym(&mut rng);
                                }
                                let mut wp = [0.0f32; N_WEIGHTS_PAD];
                                let mut wm = [0.0f32; N_WEIGHTS_PAD];
                                for w in 0..N_WEIGHTS {
                                    wp[w] = base_w[w] + sigma * eps_mat[k][w];
                                    wm[w] = base_w[w] - sigma * eps_mat[k][w];
                                }
                                let sp = eval_candidate(reg, &wp, batch_base + k * 3, tasks_per_dir);
                                let sm = eval_candidate(reg, &wm, batch_base + k * 3, tasks_per_dir);
                                diffs[k] = sp - sm;
                                if sp > best_sample_score {
                                    best_sample_score = sp;
                                    best_sample_w = wp;
                                }
                                if sm > best_sample_score {
                                    best_sample_score = sm;
                                    best_sample_w = wm;
                                }
                            }

                            // Normalized Antithetic Natural-ES gradient step
                            let mut max_abs = 1e-5f32;
                            for &d in &diffs {
                                if d.abs() > max_abs {
                                    max_abs = d.abs();
                                }
                            }
                            let mut grad = [0.0f32; N_WEIGHTS_PAD];
                            for k in 0..dirs {
                                let adv = diffs[k] / max_abs;
                                for w in 0..N_WEIGHTS {
                                    grad[w] += adv * eps_mat[k][w];
                                }
                            }

                            // Line search + MAP-Elites neighbor migration on deterministic validation slice
                            let val_offset = 20_000;
                            let incumbent_val = eval_candidate(reg, &base_w, val_offset, val_tasks);
                            let mut winner_w = base_w;
                            let mut winner_val = incumbent_val;

                            for &step_mult in &[0.65f32, 1.15f32, 1.75f32] {
                                let mut cand = [0.0f32; N_WEIGHTS_PAD];
                                for w in 0..N_WEIGHTS {
                                    cand[w] = (base_w[w] + (lr * step_mult / (dirs as f32)) * grad[w])
                                        .clamp(-2.5, 2.5);
                                }
                                let v = eval_candidate(reg, &cand, val_offset, val_tasks);
                                if v > winner_val {
                                    winner_val = v;
                                    winner_w = cand;
                                }
                            }

                            let sample_val = eval_candidate(reg, &best_sample_w, val_offset, val_tasks);
                            if sample_val > winner_val {
                                winner_val = sample_val;
                                winner_w = best_sample_w;
                            }

                            // MAP-Elites cross-regime neighbor transfer every 2 generations
                            if generation % 2 == 0 {
                                let m_row = reg / 10;
                                let f_col = reg % 10;
                                let mut neighbors = Vec::with_capacity(4);
                                if m_row > 0 {
                                    neighbors.push((m_row - 1) * 10 + f_col);
                                }
                                if m_row + 1 < 10 {
                                    neighbors.push((m_row + 1) * 10 + f_col);
                                }
                                if f_col > 0 {
                                    neighbors.push(m_row * 10 + (f_col - 1));
                                }
                                if f_col + 1 < 10 {
                                    neighbors.push(m_row * 10 + (f_col + 1));
                                }
                                for nb in neighbors {
                                    let v = eval_candidate(reg, &cur_pols[nb], val_offset, val_tasks);
                                    if v > winner_val {
                                        winner_val = v;
                                        winner_w = cur_pols[nb];
                                    }
                                }
                            }

                            if winner_val > incumbent_val + 1e-4 {
                                local_accepted += 1;
                                updated_list.push((reg, winner_w));
                            }
                        }

                        if !updated_list.is_empty() {
                            let mut pols_mut = policies_lock.write().unwrap();
                            for (reg, w) in updated_list {
                                pols_mut[reg] = w;
                            }
                        }
                        {
                            let mut tout = train_out.lock().unwrap();
                            tout.0 += local_accepted;
                            tout.1 += local_eps;
                            tout.2 += local_subs;
                        }
                        done_b.wait();
                    }
                }
            }
            first_sweep_ns
        }));
    }

    // Wait for ALL 1,000,000 live Wasm sandboxes to finish instantiating and sit resident in RAM!
    ready_barrier.wait();
    let inst_1m_sec = t_inst_start.elapsed().as_secs_f64();
    let (rss_after_inst, virt_after_inst) = process_rss_and_virtual();

    let aggregate_sweep = |generation: usize, seed_salt: u32, ood: bool, mode: u32| -> FleetMetrics {
        let t0 = Instant::now();
        *shared_cmd.write().unwrap() = Command::FullSweep {
            generation,
            seed_salt,
            ood,
            mode,
        };
        step_start_barrier.wait();
        step_done_barrier.wait();
        let wall_sec = t0.elapsed().as_secs_f64();

        let mut agg = FleetMetrics {
            generation,
            regime_solved: vec![0u32; 100],
            solved_steps_hist: vec![0u32; 162],
            wall_sec,
            ..Default::default()
        };
        for tid in 0..num_threads {
            let wm = worker_fleet_out[tid].lock().unwrap();
            agg.solved += wm.solved;
            for i in 0..6 {
                agg.faults[i] += wm.faults[i];
            }
            for i in 0..5 {
                agg.stages[i] += wm.stages[i];
            }
            for r in 0..100 {
                agg.regime_solved[r] += wm.regime_solved[r];
            }
            for s in 0..162 {
                agg.solved_steps_hist[s] += wm.solved_steps_hist[s];
            }
            agg.control_steps += wm.control_steps;
            agg.physics_substeps += wm.physics_substeps;
            agg.branches_forked += wm.branches_forked;
            agg.sum_reward += wm.sum_reward;
            agg.sum_peak_force += wm.sum_peak_force;
            agg.sum_depth_mm += wm.sum_depth_mm;
            agg.hash ^= wm.hash.wrapping_add((tid as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15));
        }
        // Compute exact median steps across all 1,000,000 sandboxes (timeouts at 160)
        let half = (total_agents as u64) / 2;
        let mut cum = 0u64;
        agg.median_steps = 160;
        for s in 0..=160 {
            cum += agg.solved_steps_hist[s] as u64;
            if cum >= half {
                agg.median_steps = s as u32;
                break;
            }
        }
        agg
    };

    // Execute Generation 0 sweep across all 1,000,000 live sandboxes!
    let gen0 = aggregate_sweep(0, 0, false, eval_mode);
    let (rss_after_exec, _) = process_rss_and_virtual();

    let mut checkpoints: Vec<FleetMetrics> = vec![gen0.clone()];
    let mut total_accepted_regimes = 0usize;
    let mut total_train_episodes = 0u64;
    let mut total_train_substeps = 0u64;
    let mut ood_before = FleetMetrics::default();
    let mut ood_after = FleetMetrics::default();
    let mut total_train_wall_sec = gen0.wall_sec;

    if run_mode == "full-train" {
        ood_before = aggregate_sweep(0, 0x7777_1234, true, eval_mode);
        let train_loop_t0 = Instant::now();
        for g in 1..=generations {
            *train_updates_out.lock().unwrap() = (0, 0, 0);
            *shared_cmd.write().unwrap() = Command::TrainRound {
                generation: g,
                mode: eval_mode,
            };
            step_start_barrier.wait();
            step_done_barrier.wait();
            let (acc, eps, subs) = *train_updates_out.lock().unwrap();
            total_accepted_regimes += acc;
            total_train_episodes += eps;
            total_train_substeps += subs;

            if g % 4 == 0 || g == generations {
                let ck = aggregate_sweep(g, 0, false, eval_mode);
                println!(
                    "[{runtime_label} | {compiler_name} | mode={eval_mode}] Gen {g:02}/{generations} | Solved: {} / {} ({:.2}%) | Median steps: {} | Mean F_peak: {:.2}N | Sweep: {:.2}s",
                    ck.solved,
                    total_agents,
                    100.0 * (ck.solved as f64) / (total_agents as f64),
                    ck.median_steps,
                    ck.sum_peak_force / (total_agents as f64),
                    ck.wall_sec
                );
                checkpoints.push(ck);
            }
        }
        total_train_wall_sec += train_loop_t0.elapsed().as_secs_f64();
        ood_after = aggregate_sweep(generations, 0x7777_1234, true, eval_mode);
    }

    // Cleanly shut down all 1,000,000 live sandboxes
    *shared_cmd.write().unwrap() = Command::Shutdown;
    step_start_barrier.wait();
    step_done_barrier.wait();
    let mut first_sweep_ns = Vec::with_capacity(total_agents);
    for h in handles {
        first_sweep_ns.extend(h.join().expect("fleet worker"));
    }
    assert_eq!(first_sweep_ns.len(), total_agents);
    let episode_hdr = benchmark_latency::nanoseconds(&first_sweep_ns).expect("episode times");
    let compile_hdr = benchmark_latency::Unit::Milliseconds
        .summarize(&compile_samples)
        .expect("compile times");
    let sweep_seconds: Vec<_> = checkpoints.iter().map(|ck| ck.wall_sec).collect();
    let sweep_hdr = benchmark_latency::Unit::Seconds
        .summarize(&sweep_seconds)
        .expect("sweep times");

    let final_ck = checkpoints.last().unwrap();
    let rss_delta_inst = rss_after_inst.saturating_sub(rss_before);
    let rss_delta_exec = rss_after_exec.saturating_sub(rss_before);

    // Emit clean structured JSON report
    let mut history_json = String::from("[");
    for (i, ck) in checkpoints.iter().enumerate() {
        if i > 0 {
            history_json.push(',');
        }
        history_json.push_str(&format!(
            "{{\"gen\":{},\"solved\":{},\"solve_pct\":{:.4},\"median_steps\":{},\"mean_reward\":{:.2},\"mean_peak_force_n\":{:.2},\"mean_depth_mm\":{:.2},\"faults_drop\":{},\"faults_wall\":{},\"faults_crush\":{},\"faults_timeout\":{},\"control_steps\":{},\"physics_substeps\":{},\"branches_forked\":{},\"sweep_sec\":{:.3},\"hash\":\"0x{:016x}\"}}",
            ck.generation,
            ck.solved,
            100.0 * (ck.solved as f64) / (total_agents as f64),
            ck.median_steps,
            ck.sum_reward / (total_agents as f64),
            ck.sum_peak_force / (total_agents as f64),
            ck.sum_depth_mm / (total_agents as f64),
            ck.faults[1],
            ck.faults[2],
            ck.faults[3],
            ck.faults[5],
            ck.control_steps,
            ck.physics_substeps,
            ck.branches_forked,
            ck.wall_sec,
            ck.hash
        ));
    }
    history_json.push(']');

    let regime_grid_str = final_ck
        .regime_solved
        .iter()
        .map(|v| v.to_string())
        .collect::<Vec<_>>()
        .join(",");

    let json = format!(
        "{{\n  \"runtime\": \"{runtime_label}\",\n  \"compiler\": \"{compiler_name}\",\n  \"run_mode\": \"{run_mode}\",\n  \"eval_mode\": {eval_mode},\n  \"live_concurrent_instances\": {total_agents},\n  \"workers\": {num_threads},\n  \"oob_bounds_trap_verified\": {oob_isolated},\n  \"compile_ms\": {:.3},\n  \"latency_hdr\": {{\"compile\": {compile_hdr}, \"checkpoint_sweep\": {sweep_hdr}, \"gen0_episode\": {episode_hdr}}},\n  \"instantiate_1m_sec\": {:.3},\n  \"instantiate_rate_per_sec\": {:.0},\n  \"rss_before_mib\": {:.2},\n  \"rss_after_1m_inst_mib\": {:.2},\n  \"rss_after_1m_exec_mib\": {:.2},\n  \"rss_kib_per_live_inst_idle\": {:.2},\n  \"rss_kib_per_live_inst_active\": {:.2},\n  \"virt_before_gib\": {:.2},\n  \"virt_after_1m_inst_gib\": {:.2},\n  \"gen0_sweep_sec\": {:.3},\n  \"gen0_eps_per_sec\": {:.0},\n  \"gen0_substeps_per_sec\": {:.0},\n  \"gen0_solved\": {},\n  \"gen0_hash\": \"0x{:016x}\",\n  \"final_gen\": {},\n  \"final_solved\": {},\n  \"final_solve_pct\": {:.4},\n  \"final_median_steps\": {},\n  \"final_hash\": \"0x{:016x}\",\n  \"ood_unseen_1m_before\": {},\n  \"ood_unseen_1m_after\": {},\n  \"ood_unseen_1m_before_pct\": {:.4},\n  \"ood_unseen_1m_after_pct\": {:.4},\n  \"total_train_episodes\": {},\n  \"total_train_substeps\": {},\n  \"total_accepted_regime_updates\": {},\n  \"total_wall_sec\": {:.3},\n  \"final_regime_solved_per_10k\": [{}],\n  \"checkpoints\": {}\n}}\n",
        compile_ms,
        inst_1m_sec,
        (total_agents as f64) / inst_1m_sec,
        (rss_before as f64) / (1024.0 * 1024.0),
        (rss_after_inst as f64) / (1024.0 * 1024.0),
        (rss_after_exec as f64) / (1024.0 * 1024.0),
        (rss_delta_inst as f64) / 1024.0 / (total_agents as f64),
        (rss_delta_exec as f64) / 1024.0 / (total_agents as f64),
        (virt_before as f64) / (1024.0 * 1024.0 * 1024.0),
        (virt_after_inst as f64) / (1024.0 * 1024.0 * 1024.0),
        gen0.wall_sec,
        (total_agents as f64) / gen0.wall_sec,
        (gen0.physics_substeps as f64) / gen0.wall_sec,
        gen0.solved,
        gen0.hash,
        final_ck.generation,
        final_ck.solved,
        100.0 * (final_ck.solved as f64) / (total_agents as f64),
        final_ck.median_steps,
        final_ck.hash,
        ood_before.solved,
        ood_after.solved,
        100.0 * (ood_before.solved as f64) / (total_agents as f64),
        100.0 * (ood_after.solved as f64) / (total_agents as f64),
        total_train_episodes,
        total_train_substeps,
        total_accepted_regimes,
        total_train_wall_sec,
        regime_grid_str,
        history_json
    );

    fs::write(&out_path, &json).expect("write results json");
    println!("Saved results to {out_path}");
}

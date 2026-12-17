//! Engine-native Copy-on-Write [`WorldSlot`] and [`WorldExecutor`] multiplexer (`ENG-15` / `ENG-02`).
//!
//! Decouples per-instance immutable metadata (`VMCallerCheckedAnyfunc` tables, `StoreObjects`
//! exported function arenas, and `FrozenExports` string maps — `~3.1–4.1 MB` per eager
//! `python313.wasm` [`Instance`]) from per-world mutable execution state:
//! 1. Hardware Copy-on-Write linear memory ([`CowMemoryBuffer`] / [`CowLinearMemory`]),
//! 2. Multi-instance mutable globals and symbolic function tables ([`InstanceGroupSnapshot`]), and
//! 3. Arbitrary per-world embedder state `C` (such as a CoW virtual filesystem overlay, RNG seed,
//!    virtual clock, and dynamic-linking handle metadata).

use std::path::Path;
use std::sync::{Arc, OnceLock};

use wasmer_types::{MemoryError, Pages, Type};
pub use wasmer_vm::{
    CowLinearMemory, CowMemoryBuffer, CowSnapshotPool, HOST_VIEW_COPY_BELOW_BYTES,
    HOST_VIEW_PREFAULT_THREADS, HostViewAccess, HostViewError, HostViewGrant, HostViewOptions,
    host_view_landing_offset,
};

use crate::{
    CheckpointCompression, CowOverlayVfs, Engine, IncrementalWorldDelta, Instance,
    InstanceGroupSnapshot, Memory, Module, Store, Table, Value, WorldCheckpointArchive,
    WorldStateDiff, diff_world_slots,
};

/// Lightweight, `Store`-independent handle representing one live WebAssembly execution world
/// (`ENG-15` / `ENG-02`).
///
/// Thousands of `WorldSlot`s (`16,384 – 32,768+` per process) can remain resident simultaneously
/// in standby at `<2 KB` of physical RAM per world and be mounted onto any warm [`WorldExecutor`]
/// (even on a different OS worker thread) in tens of microseconds.
#[derive(Debug)]
pub struct WorldSlot<C = ()> {
    memory: Arc<CowMemoryBuffer>,
    group: Arc<InstanceGroupSnapshot>,
    modules: Option<Arc<[Module]>>,
    memory_group_digest: OnceLock<[u8; 32]>,
    context: C,
}

impl<C: Clone> Clone for WorldSlot<C> {
    fn clone(&self) -> Self {
        let memory_group_digest = OnceLock::new();
        if let Some(&d) = self.memory_group_digest.get() {
            let _ = memory_group_digest.set(d);
        }
        Self {
            memory: Arc::clone(&self.memory),
            group: Arc::clone(&self.group),
            modules: self.modules.as_ref().map(Arc::clone),
            memory_group_digest,
            context: self.context.clone(),
        }
    }
}

impl<C> WorldSlot<C> {
    /// Constructs a [`WorldSlot`] from a Copy-on-Write memory snapshot, a multi-instance group
    /// checkpoint, and embedder context `C`.
    pub fn new(memory: Arc<CowMemoryBuffer>, group: InstanceGroupSnapshot, context: C) -> Self {
        Self {
            memory,
            group: Arc::new(group),
            modules: None,
            memory_group_digest: OnceLock::new(),
            context,
        }
    }

    /// Constructs a [`WorldSlot`] from pre-wrapped `Arc` parts and optional [`Module`] identities
    /// for `[main_module, side_1_module, ..., side_k_module]`.
    pub fn from_parts(
        memory: Arc<CowMemoryBuffer>,
        group: Arc<InstanceGroupSnapshot>,
        modules: Option<Arc<[Module]>>,
        context: C,
    ) -> Self {
        Self {
            memory,
            group,
            modules,
            memory_group_digest: OnceLock::new(),
            context,
        }
    }

    pub(crate) fn cached_memory_group_digest(&self) -> Option<[u8; 32]> {
        self.memory_group_digest.get().copied()
    }

    pub(crate) fn set_cached_memory_group_digest(&self, digest: [u8; 32]) {
        let _ = self.memory_group_digest.set(digest);
    }

    /// Forks an independent OS Copy-on-Write virtual-memory mapping (`mach_vm_remap(..., copy = TRUE)`
    /// on macOS) while sharing the immutable [`InstanceGroupSnapshot`] and module list in `O(1)`,
    /// cloning `self.context()`.
    pub fn fork_cow(&self) -> Result<Self, MemoryError>
    where
        C: Clone,
    {
        self.fork_cow_with(self.context.clone())
    }

    /// Forks an independent OS Copy-on-Write virtual-memory mapping with a new embedder `context`.
    pub fn fork_cow_with(&self, context: C) -> Result<Self, MemoryError> {
        let forked_mem = Arc::new(self.memory.fork_cow()?);
        let memory_group_digest = OnceLock::new();
        if let Some(&d) = self.memory_group_digest.get() {
            let _ = memory_group_digest.set(d);
        }
        Ok(Self {
            memory: forked_mem,
            group: Arc::clone(&self.group),
            modules: self.modules.as_ref().map(Arc::clone),
            memory_group_digest,
            context,
        })
    }

    /// Creates an `O(1)` zero-syscall shared-snapshot slot referencing the same immutable
    /// [`CowMemoryBuffer`] and [`InstanceGroupSnapshot`] with a new embedder `context`.
    ///
    /// Mounting the returned slot onto a [`WorldExecutor`] remaps Copy-on-Write into the
    /// executor's private working [`CowLinearMemory`], so sibling slots never alias on mutation.
    pub fn share_snapshot_with(&self, context: C) -> Self {
        let memory_group_digest = OnceLock::new();
        if let Some(&d) = self.memory_group_digest.get() {
            let _ = memory_group_digest.set(d);
        }
        Self {
            memory: Arc::clone(&self.memory),
            group: Arc::clone(&self.group),
            modules: self.modules.as_ref().map(Arc::clone),
            memory_group_digest,
            context,
        }
    }

    /// Immutable Copy-on-Write linear memory buffer captured in this slot.
    pub fn memory(&self) -> &Arc<CowMemoryBuffer> {
        &self.memory
    }

    /// Committed WebAssembly [`Pages`] in this slot's linear memory snapshot.
    pub fn used_pages(&self) -> Pages {
        self.memory.used_pages()
    }

    /// Reservation capacity in WebAssembly [`Pages`] of this slot's snapshot buffer.
    pub fn reservation_pages(&self) -> Pages {
        self.memory.reservation_pages()
    }

    /// Multi-instance globals and symbolic function-table checkpoint (`CHK-04`).
    pub fn group(&self) -> &InstanceGroupSnapshot {
        &self.group
    }

    /// Shared `Arc` handle to the [`InstanceGroupSnapshot`].
    pub fn group_arc(&self) -> &Arc<InstanceGroupSnapshot> {
        &self.group
    }

    /// Optional ordered `[main_module, side_1_module, ...]` identity list captured at checkpoint time.
    pub fn modules(&self) -> Option<&[Module]> {
        self.modules.as_deref()
    }

    /// Number of [`Instance`]s (`1 + k`) captured in this world slot.
    pub fn instance_count(&self) -> usize {
        self.group.instance_count()
    }

    /// Number of shared `funcref` [`Table`]s captured in this world slot.
    pub fn table_count(&self) -> usize {
        self.group.table_count()
    }

    /// Shared reference to the embedder's per-world context `C`.
    pub fn context(&self) -> &C {
        &self.context
    }

    /// Mutable reference to the embedder's per-world context `C`.
    pub fn context_mut(&mut self) -> &mut C {
        &mut self.context
    }

    /// Consumes this slot into its `(memory, group, context)` components.
    pub fn into_parts(self) -> (Arc<CowMemoryBuffer>, Arc<InstanceGroupSnapshot>, C) {
        (self.memory, self.group, self.context)
    }

    /// Returns `true` if `SEC-23` Zero-Data-Retention (`zero_on_drop`) mode is enabled on this
    /// slot's linear-memory snapshot.
    pub fn zero_on_drop(&self) -> bool {
        self.memory.zero_on_drop()
    }

    /// Enables or disables `SEC-23` Zero-Data-Retention (`zero_on_drop`) mode on this slot's
    /// linear-memory snapshot (`CowMemoryBuffer`), cloning a private CoW mapping if shared.
    pub fn set_zero_on_drop(&mut self, enabled: bool) -> Result<(), String> {
        if self.memory.zero_on_drop() == enabled {
            return Ok(());
        }
        if let Some(buf_mut) = Arc::get_mut(&mut self.memory) {
            buf_mut.set_zero_on_drop(enabled);
        } else {
            let mut forked = self
                .memory
                .fork_cow()
                .map_err(|e| format!("fork_cow for set_zero_on_drop failed: {e}"))?;
            forked.set_zero_on_drop(enabled);
            self.memory = Arc::new(forked);
        }
        Ok(())
    }

    /// Serializes this [`WorldSlot`] into a versioned, `BLAKE3`-authenticated, sparse compressed
    /// [`WorldCheckpointArchive`] (`ENG-08`, `CHK-13`, `CHK-15`, `CHK-19`).
    pub fn save_checkpoint(
        &self,
        engine: &Engine,
        compression: CheckpointCompression,
        encode_ctx: impl FnOnce(&C) -> Result<Vec<u8>, String>,
    ) -> Result<WorldCheckpointArchive, String> {
        WorldCheckpointArchive::capture(self, engine, compression, encode_ctx)
    }

    /// Serializes this [`WorldSlot`] and writes the resulting `.wchk` runtime image directly to `path`.
    pub fn save_checkpoint_to_file(
        &self,
        path: impl AsRef<Path>,
        engine: &Engine,
        compression: CheckpointCompression,
        encode_ctx: impl FnOnce(&C) -> Result<Vec<u8>, String>,
    ) -> Result<WorldCheckpointArchive, String> {
        let archive = self.save_checkpoint(engine, compression, encode_ctx)?;
        archive.save_to_file(path)?;
        Ok(archive)
    }

    /// Restores a [`WorldSlot`] from a validated [`WorldCheckpointArchive`] against `engine`.
    pub fn restore_checkpoint(
        archive: &WorldCheckpointArchive,
        engine: &Engine,
        reservation_override: Option<Pages>,
        decode_ctx: impl FnOnce(&[u8]) -> Result<C, String>,
    ) -> Result<Self, String> {
        archive.restore(engine, reservation_override, decode_ctx)
    }

    /// Loads and restores a [`WorldSlot`] directly from a `.wchk` file on disk (`ENG-08` / `CHK-13`).
    pub fn load_checkpoint_from_file(
        path: impl AsRef<Path>,
        engine: &Engine,
        reservation_override: Option<Pages>,
        decode_ctx: impl FnOnce(&[u8]) -> Result<C, String>,
    ) -> Result<Self, String> {
        let archive = WorldCheckpointArchive::load_from_file(path)?;
        archive.restore(engine, reservation_override, decode_ctx)
    }

    /// Computes a `4 KiB`-granularity incremental checkpoint delta (`CHK-14`) from `parent` to `self`.
    pub fn diff_from_parent(
        &self,
        parent: &Self,
        engine: &Engine,
        compression: CheckpointCompression,
        encode_child_ctx: impl FnOnce(&C) -> Result<Vec<u8>, String>,
    ) -> Result<IncrementalWorldDelta, String> {
        IncrementalWorldDelta::capture(parent, self, engine, compression, encode_child_ctx)
    }

    /// Applies an [`IncrementalWorldDelta`] onto `self` (as parent), returning the reconstructed
    /// child [`WorldSlot`] while keeping clean `4 KiB` pages Copy-on-Write shared (`CHK-14`).
    pub fn apply_delta(
        &self,
        delta: &IncrementalWorldDelta,
        engine: &Engine,
        reservation_override: Option<Pages>,
        decode_child_ctx: impl FnOnce(&[u8]) -> Result<C, String>,
    ) -> Result<Self, String> {
        delta.apply_to_parent(self, engine, reservation_override, decode_child_ctx)
    }

    /// Computes a structured time-travel [`WorldStateDiff`] (`CHK-25`) from `self` (before) to
    /// `other` (after) across `4 KiB` linear memory pages, multi-instance globals, symbolic
    /// `funcref` tables, and optional [`CowOverlayVfs`] states.
    pub fn diff_inspect(
        &self,
        other: &Self,
        vfs_self: Option<&CowOverlayVfs>,
        vfs_other: Option<&CowOverlayVfs>,
    ) -> WorldStateDiff {
        diff_world_slots(self, other, vfs_self, vfs_other)
    }
}

/// Warm execution unit multiplexing many [`WorldSlot`]s onto a single [`Store`],
/// [`CowLinearMemory`], primary [`Instance`], optional dynamic-linking side-module [`Instance`]s,
/// and shared `funcref` [`Table`]s (`ENG-15` / `ENG-02`).
#[derive(Debug)]
pub struct WorldExecutor {
    store: Store,
    memory: Memory,
    cow_memory: CowLinearMemory,
    main_instance: Instance,
    side_instances: Vec<Instance>,
    tables: Vec<Table>,
}

/// Alias for [`WorldExecutor`] emphasizing multi-instance dynamic-linking (`CHK-04` + `ENG-15`)
/// multiplexing across `[main_instance, side_1, ..., side_k]`.
pub type InstanceGroupMultiplexer = WorldExecutor;

impl WorldExecutor {
    /// Creates a new [`WorldExecutor`] around an initialized `store`, Copy-on-Write `memory`,
    /// `main_instance`, optional dynamically linked `side_instances`, and shared `funcref` `tables`.
    pub fn new(
        store: Store,
        memory: Memory,
        main_instance: Instance,
        side_instances: Vec<Instance>,
        tables: Vec<Table>,
    ) -> Result<Self, String> {
        if !memory.is_from_store(&store) {
            return Err("memory does not belong to the provided Store".to_string());
        }
        let cow_memory = memory.as_cow(&store).ok_or_else(|| {
            "WorldExecutor requires a Copy-on-Write Memory (use Memory::new_cow or BaseTunables::with_cow_memory)"
                .to_string()
        })?;
        if !main_instance.is_from_store(&store) {
            return Err("main_instance does not belong to the provided Store".to_string());
        }
        for (idx, side) in side_instances.iter().enumerate() {
            if !side.is_from_store(&store) {
                return Err(format!(
                    "side_instances[{idx}] does not belong to the provided Store"
                ));
            }
        }
        for (idx, tbl) in tables.iter().enumerate() {
            if !tbl.is_from_store(&store) {
                return Err(format!("tables[{idx}] does not belong to the provided Store"));
            }
            if tbl.ty(&store).ty() != Type::FuncRef {
                return Err(format!(
                    "tables[{idx}] has element type {}; WorldExecutor only snapshots funcref tables",
                    tbl.ty(&store).ty()
                ));
            }
        }
        Ok(Self {
            store,
            memory,
            cow_memory,
            main_instance,
            side_instances,
            tables,
        })
    }

    /// Convenience constructor building a [`WorldExecutor`] from a single standalone [`Instance`]
    /// that exports exactly one [`CowLinearMemory`]-backed [`Memory`] and zero or more `funcref`
    /// [`Table`]s.
    pub fn from_single_instance(store: Store, instance: Instance) -> Result<Self, String> {
        if !instance.is_from_store(&store) {
            return Err("instance does not belong to the provided Store".to_string());
        }
        let mut memories: Vec<Memory> = instance
            .exports
            .iter()
            .memories()
            .map(|(_, m)| m.clone())
            .collect();
        if memories.len() != 1 {
            return Err(format!(
                "WorldExecutor::from_single_instance expected 1 exported Memory, found {}",
                memories.len()
            ));
        }
        let memory = memories.pop().unwrap();
        let tables: Vec<Table> = instance
            .exports
            .iter()
            .tables()
            .filter(|(_, t)| t.ty(&store).ty() == Type::FuncRef)
            .map(|(_, t)| t.clone())
            .collect();
        Self::new(store, memory, instance, Vec::new(), tables)
    }

    /// Captures the executor's current Copy-on-Write linear memory, all `1 + k` instance mutable
    /// global sets, all tracked shared `funcref` tables, and `[main_module, side_1_module, ...]`
    /// into a portable [`WorldSlot`].
    pub fn checkpoint_slot<C>(&self, context: C) -> Result<WorldSlot<C>, String> {
        let mem_snap = self
            .cow_memory
            .snapshot_cow()
            .map_err(|e| format!("CowLinearMemory::snapshot_cow failed: {e}"))?;
        self.capture_slot(mem_snap, context)
    }

    /// Capture a world using a preallocated linear-memory slot. Returns
    /// `Ok(None)` if memory is borrowed or all slots are busy. The module and instance metadata
    /// are captured as in [`Self::checkpoint_slot`] and can still allocate.
    /// The context is consumed even if the pool is busy.
    pub fn checkpoint_slot_in<C>(
        &self,
        pool: &mut CowSnapshotPool,
        context: C,
    ) -> Result<Option<WorldSlot<C>>, String> {
        let Some(memory) = pool
            .try_capture(&self.cow_memory)
            .map_err(|e| e.to_string())?
        else {
            return Ok(None);
        };
        self.capture_slot(memory, context).map(Some)
    }

    fn capture_slot<C>(
        &self,
        mem_snap: Arc<CowMemoryBuffer>,
        context: C,
    ) -> Result<WorldSlot<C>, String> {
        let mut inst_refs: Vec<&Instance> = Vec::with_capacity(1 + self.side_instances.len());
        let mut mods: Vec<Module> = Vec::with_capacity(1 + self.side_instances.len());
        inst_refs.push(&self.main_instance);
        mods.push(self.main_instance.module().clone());
        for side in &self.side_instances {
            inst_refs.push(side);
            mods.push(side.module().clone());
        }
        let tbl_refs: Vec<&Table> = self.tables.iter().collect();
        let group = InstanceGroupSnapshot::capture(&self.store, &inst_refs, &tbl_refs)?;

        Ok(WorldSlot::from_parts(
            mem_snap,
            Arc::new(group),
            Some(mods.into()),
            context,
        ))
    }

    /// Atomically mounts `slot` onto this warm [`WorldExecutor`], rewinding linear memory via
    /// Copy-on-Write, restoring all `1 + k` mutable global sets and shared `funcref` tables, and
    /// unwinding/reclaiming any extra post-snapshot `dlopen`ed side modules (`k + 1 .. m`).
    ///
    /// Guarantees all-or-nothing atomicity: if `slot` requires more side modules than currently
    /// loaded on this executor or fails schema/module validation, zero bytes of memory, globals,
    /// or tables are modified. Returns the number of unwound trailing side-module instances.
    pub fn mount_slot<C>(&mut self, slot: &WorldSlot<C>) -> Result<usize, String> {
        self.validate_memory_and_tables_for_slot(slot)?;
        let needed_total = slot.instance_count();
        let current_total = 1 + self.side_instances.len();
        if current_total < needed_total {
            return Err(format!(
                "executor currently has {current_total} loaded instance(s), but WorldSlot requires {needed_total} (use mount_slot_with_loader to instantiate missing side modules on demand)"
            ));
        }
        if let Some(mods) = slot.modules() {
            if mods.len() != needed_total {
                return Err(format!(
                    "WorldSlot modules length ({}) does not match group instance_count ({needed_total})",
                    mods.len()
                ));
            }
            if self.main_instance.module() != &mods[0] {
                return Err("WorldSlot main Module does not match WorldExecutor main_instance".to_string());
            }
            for (idx, expected_mod) in mods[1..].iter().enumerate() {
                if self.side_instances[idx].module() != expected_mod {
                    return Err(format!(
                        "WorldSlot side_instances[{idx}] Module does not match WorldExecutor (use mount_slot_with_loader to switch heterogeneous side-module graphs)"
                    ));
                }
            }
        }

        let needed_sides = needed_total - 1;
        {
            let mut prefix_refs: Vec<&Instance> = Vec::with_capacity(needed_total);
            prefix_refs.push(&self.main_instance);
            for side in &self.side_instances[..needed_sides] {
                prefix_refs.push(side);
            }
            let tbl_refs: Vec<&Table> = self.tables.iter().collect();
            // Pass-1 validation + Pass-2 globals/table commit runs before touching linear memory.
            slot.group().restore(&mut self.store, &prefix_refs, &tbl_refs)?;
        }

        self.cow_memory
            .rewind_from(slot.memory())
            .map_err(|e| format!("CowLinearMemory::rewind_from failed: {e}"))?;

        let unwound = self.side_instances.len() - needed_sides;
        if unwound > 0 {
            self.side_instances.truncate(needed_sides);
            let _ = self.store.reclaim();
        }
        Ok(unwound)
    }

    /// Bidirectional dynamic-linking context switch (`CHK-04` + `ENG-15`): mounts `slot` onto this
    /// warm [`WorldExecutor`], automatically unwinding any divergent or extra trailing side modules
    /// and invoking `loader` on demand only for missing side-module ordinals (`common .. needed_sides`).
    ///
    /// Returns `Ok((unwound_side_instances, newly_loaded_side_instances))`.
    pub fn mount_slot_with_loader<C, F>(
        &mut self,
        slot: &WorldSlot<C>,
        mut loader: F,
    ) -> Result<(usize, usize), String>
    where
        F: FnMut(
            &mut Store,
            &Instance,
            &[Instance],
            &Memory,
            &[Table],
            &C,
            usize,
            Option<&Module>,
        ) -> Result<Instance, String>,
    {
        self.validate_memory_and_tables_for_slot(slot)?;
        let needed_total = slot.instance_count();
        if let Some(mods) = slot.modules() {
            if mods.len() != needed_total {
                return Err(format!(
                    "WorldSlot modules length ({}) does not match group instance_count ({needed_total})",
                    mods.len()
                ));
            }
            if self.main_instance.module() != &mods[0] {
                return Err("WorldSlot main Module does not match WorldExecutor main_instance".to_string());
            }
        }

        let needed_sides = needed_total - 1;
        let max_common = self.side_instances.len().min(needed_sides);
        let mut common_sides = 0usize;
        while common_sides < max_common {
            if self.side_matches_slot(common_sides, slot) {
                common_sides += 1;
            } else {
                break;
            }
        }

        // Fast path: all required side modules are already warm and matching on this executor.
        if common_sides == needed_sides {
            let unwound = self.mount_slot(slot)?;
            return Ok((unwound, 0));
        }

        let unwound = self.side_instances.len() - common_sides;
        if unwound > 0 {
            self.side_instances.truncate(common_sides);
            let _ = self.store.reclaim();
        }

        // Pre-grow shared funcref tables if the target snapshot requires a larger table so any
        // active `(elem ...)` segments during side-module instantiation stay in bounds.
        for (tbl, tbl_snap) in self.tables.iter().zip(slot.group().tables().iter()) {
            let cur_sz = tbl.size(&self.store);
            if tbl_snap.table_size() > cur_sz {
                tbl.grow(
                    &mut self.store,
                    tbl_snap.table_size() - cur_sz,
                    Value::FuncRef(None),
                )
                .map_err(|e| format!("failed to pre-grow funcref table for side module: {e}"))?;
            }
        }

        // Map `slot.memory()` before instantiating missing side modules so `+atomics` WASIX `.so`
        // `(start $__wasm_init_memory)` checks see valid initialized memory (`EC-13`).
        self.cow_memory
            .rewind_from(slot.memory())
            .map_err(|e| format!("CowLinearMemory::rewind_from failed: {e}"))?;

        let mut loaded = 0usize;
        for side_idx in common_sides..needed_sides {
            let expected_mod = slot.modules().and_then(|m| m.get(1 + side_idx));
            let side_inst = match loader(
                &mut self.store,
                &self.main_instance,
                &self.side_instances,
                &self.memory,
                &self.tables,
                slot.context(),
                side_idx,
                expected_mod,
            ) {
                Ok(inst) => inst,
                Err(err) => {
                    self.side_instances.truncate(common_sides);
                    let _ = self.store.reclaim();
                    return Err(err);
                }
            };
            if !side_inst.is_from_store(&self.store) {
                self.side_instances.truncate(common_sides);
                let _ = self.store.reclaim();
                return Err(format!(
                    "loader returned side_instances[{side_idx}] belonging to a different Store"
                ));
            }
            if let Some(exp) = expected_mod
                && side_inst.module() != exp
            {
                self.side_instances.truncate(common_sides);
                let _ = self.store.reclaim();
                return Err(format!(
                    "loader returned side_instances[{side_idx}] with unexpected Module"
                ));
            }
            self.side_instances.push(side_inst);
            loaded += 1;
        }

        // Re-apply `slot.memory()` Copy-on-Write after side-module instantiation so any active
        // `(data ...)` initializers executed by `Instance::new` do not clobber post-`dlopen`
        // mutated static variables in `slot.memory()`.
        if loaded > 0 {
            self.cow_memory
                .rewind_from(slot.memory())
                .map_err(|e| format!("post-load CowLinearMemory::rewind_from failed: {e}"))?;
        }

        let mut inst_refs: Vec<&Instance> = Vec::with_capacity(needed_total);
        inst_refs.push(&self.main_instance);
        for side in &self.side_instances {
            inst_refs.push(side);
        }
        let tbl_refs: Vec<&Table> = self.tables.iter().collect();
        slot.group().restore(&mut self.store, &inst_refs, &tbl_refs)?;
        if unwound > 0 {
            // Reclaim unwound side-module VMInstances now that shared funcref tables have been
            // overwritten with the target slot's symbolic FuncRefs.
            let _ = self.store.reclaim();
        }

        Ok((unwound, loaded))
    }

    fn validate_memory_and_tables_for_slot<C>(&self, slot: &WorldSlot<C>) -> Result<(), String> {
        let used = slot.used_pages();
        let res = self.cow_memory.reservation_pages();
        if used > res {
            return Err(format!(
                "WorldSlot used_pages ({}) exceeds WorldExecutor CowLinearMemory reservation ({})",
                used.pages(),
                res.pages()
            ));
        }
        if let Some(max) = self.memory.ty(&self.store).maximum()
            && used > max
        {
            return Err(format!(
                "WorldSlot used_pages ({}) exceeds executor Memory declared maximum ({})",
                used.pages(),
                max.pages()
            ));
        }
        if slot.table_count() != self.tables.len() {
            return Err(format!(
                "WorldSlot table_count ({}) does not match WorldExecutor tables length ({})",
                slot.table_count(),
                self.tables.len()
            ));
        }
        Ok(())
    }

    fn side_matches_slot<C>(&self, side_idx: usize, slot: &WorldSlot<C>) -> bool {
        let side = &self.side_instances[side_idx];
        if let Some(mods) = slot.modules() {
            return mods.get(1 + side_idx) == Some(side.module());
        }
        let ord = 1 + side_idx;
        let Some(&(exp_imp_fns, exp_tot_fns)) = slot.group().instance_function_counts().get(ord)
        else {
            return false;
        };
        let Some(exp_globs) = slot.group().instance_globals().get(ord) else {
            return false;
        };
        let info = side.module().info();
        let Ok(act_imp_fns) = u32::try_from(info.num_imported_functions) else {
            return false;
        };
        let Ok(act_tot_fns) = u32::try_from(info.functions.len()) else {
            return false;
        };
        let Ok(act_globs) = u32::try_from(info.globals.len()) else {
            return false;
        };
        act_imp_fns == exp_imp_fns
            && act_tot_fns == exp_tot_fns
            && act_globs == exp_globs.module_global_count()
    }

    /// Appends a newly `dlopen`ed side-module [`Instance`] instantiated on `self.store`,
    /// returning its 0-based index in `self.side_instances()`.
    pub fn push_side_instance(&mut self, side_instance: Instance) -> Result<usize, String> {
        if !side_instance.is_from_store(&self.store) {
            return Err("side_instance does not belong to WorldExecutor Store".to_string());
        }
        let idx = self.side_instances.len();
        self.side_instances.push(side_instance);
        Ok(idx)
    }

    /// Replaces `self.side_instances` with an updated list (for example after host `dlopen`
    /// callbacks pushed new side modules during a guest call), reclaiming any dropped instances.
    pub fn sync_side_instances(&mut self, side_instances: Vec<Instance>) -> Result<(), String> {
        for (idx, side) in side_instances.iter().enumerate() {
            if !side.is_from_store(&self.store) {
                return Err(format!(
                    "side_instances[{idx}] does not belong to WorldExecutor Store"
                ));
            }
        }
        let prev_len = self.side_instances.len();
        self.side_instances = side_instances;
        if self.side_instances.len() < prev_len {
            let _ = self.store.reclaim();
        }
        Ok(())
    }

    /// Shared reference to the underlying [`Store`].
    pub fn store(&self) -> &Store {
        &self.store
    }

    /// Mutable reference to the underlying [`Store`].
    pub fn store_mut(&mut self) -> &mut Store {
        &mut self.store
    }

    /// Split mutable borrow returning `(&mut Store, &Instance, &[Instance], &CowLinearMemory, &[Table])`
    /// so callers can invoke exported functions on `main_instance` or `side_instances` directly.
    pub fn parts_mut(
        &mut self,
    ) -> (
        &mut Store,
        &Instance,
        &[Instance],
        &CowLinearMemory,
        &[Table],
    ) {
        (
            &mut self.store,
            &self.main_instance,
            &self.side_instances,
            &self.cow_memory,
            &self.tables,
        )
    }

    /// Working [`Memory`] attached to this executor's [`Store`].
    pub fn memory(&self) -> &Memory {
        &self.memory
    }

    /// Working [`CowLinearMemory`] handle backing [`Self::memory`].
    pub fn cow_memory(&self) -> &CowLinearMemory {
        &self.cow_memory
    }

    /// Primary [`Instance`] (`ordinal 0`) of this executor.
    pub fn main_instance(&self) -> &Instance {
        &self.main_instance
    }

    /// Currently loaded dynamic-linking side-module [`Instance`]s (`ordinals 1..=k`).
    pub fn side_instances(&self) -> &[Instance] {
        &self.side_instances
    }

    /// Tracked shared `funcref` [`Table`]s managed by this executor.
    pub fn tables(&self) -> &[Table] {
        &self.tables
    }

    /// Total number of currently loaded [`Instance`]s (`1 + side_instances.len()`).
    pub fn instance_count(&self) -> usize {
        1 + self.side_instances.len()
    }
}

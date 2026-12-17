use crate::{
    TableElement, VMExceptionObj, VMExternObj, VMFunction, VMFunctionEnvironment, VMGlobal,
    VMInstance, VMMemory, VMTable, VMTag,
};
use parking_lot::Mutex;
use std::{
    any::Any,
    cell::UnsafeCell,
    fmt,
    marker::PhantomData,
    num::NonZeroUsize,
    ops::{Index, IndexMut},
    ptr::NonNull,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
};
use wasmer_types::{CompilerKind, RawValue, StoreId};

/// Discriminator identifying each arena managed inside [`StoreObjects`].
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StoreObjectKind {
    /// Linear memory (`VMMemory`).
    Memory = 0,
    /// Element table (`VMTable`).
    Table = 1,
    /// Global variable (`VMGlobal`).
    Global = 2,
    /// Host or exported Wasm function (`VMFunction`).
    Function = 3,
    /// Instantiated Wasm module (`VMInstance`).
    Instance = 4,
    /// Host `externref` box (`VMExternObj`).
    ExternObj = 5,
    /// Wasm exception payload (`VMExceptionObj`).
    Exception = 6,
    /// Wasm exception tag (`VMTag`).
    Tag = 7,
    /// Host function environment state (`VMFunctionEnvironment`).
    FunctionEnvironment = 8,
}

/// Snapshot of live vs. high-water slot capacity and aggregate table-element usage in a [`StoreObjects`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct StoreObjectStats {
    /// Number of currently occupied `VMInstance` slots.
    pub live_instances: usize,
    /// Total allocated slot capacity (live + freelist) in the `VMInstance` arena.
    pub capacity_instances: usize,
    /// Number of currently occupied `VMMemory` slots.
    pub live_memories: usize,
    /// Total allocated slot capacity (live + freelist) in the `VMMemory` arena.
    pub capacity_memories: usize,
    /// Number of currently occupied `VMTable` slots.
    pub live_tables: usize,
    /// Total allocated slot capacity (live + freelist) in the `VMTable` arena.
    pub capacity_tables: usize,
    /// Number of currently occupied `VMGlobal` slots.
    pub live_globals: usize,
    /// Total allocated slot capacity (live + freelist) in the `VMGlobal` arena.
    pub capacity_globals: usize,
    /// Number of currently occupied `VMFunction` slots.
    pub live_functions: usize,
    /// Total allocated slot capacity (live + freelist) in the `VMFunction` arena.
    pub capacity_functions: usize,
    /// Number of currently occupied `VMTag` slots.
    pub live_tags: usize,
    /// Total allocated slot capacity (live + freelist) in the `VMTag` arena.
    pub capacity_tags: usize,
    /// Number of currently occupied `VMFunctionEnvironment` slots.
    pub live_function_environments: usize,
    /// Total allocated slot capacity (live + freelist) in the `VMFunctionEnvironment` arena.
    pub capacity_function_environments: usize,
    /// Number of currently occupied `VMExternObj` slots.
    pub live_extern_objs: usize,
    /// Total allocated slot capacity (live + freelist) in the `VMExternObj` arena.
    pub capacity_extern_objs: usize,
    /// Number of currently occupied `VMExceptionObj` slots.
    pub live_exceptions: usize,
    /// Total allocated slot capacity (live + freelist) in the `VMExceptionObj` arena.
    pub capacity_exceptions: usize,
    /// Aggregate table elements currently charged across all live tables in the store.
    pub table_elements_used: u32,
    /// Maximum aggregate table elements allowed across all live tables in the store.
    pub table_elements_max: u32,
}

impl StoreObjectStats {
    /// Sum of currently occupied object slots across all nine store arenas.
    pub fn total_live_objects(&self) -> usize {
        self.live_instances
            + self.live_memories
            + self.live_tables
            + self.live_globals
            + self.live_functions
            + self.live_tags
            + self.live_function_environments
            + self.live_extern_objs
            + self.live_exceptions
    }

    /// Sum of allocated slot capacities (live + freelist) across all nine store arenas.
    pub fn total_capacity_slots(&self) -> usize {
        self.capacity_instances
            + self.capacity_memories
            + self.capacity_tables
            + self.capacity_globals
            + self.capacity_functions
            + self.capacity_tags
            + self.capacity_function_environments
            + self.capacity_extern_objs
            + self.capacity_exceptions
    }
}

#[derive(Debug, Clone, Copy)]
struct DeadSlotEvent {
    kind: StoreObjectKind,
    slot_idx: u32,
    generation: u32,
}

/// Shared lock-free fast-flag and queue receiving notifications when the last external
/// [`StoreHandle`] for a slot generation is dropped.
#[derive(Debug, Default)]
pub(crate) struct StoreHandleTracker {
    has_pending: AtomicBool,
    pending: Mutex<Vec<DeadSlotEvent>>,
}

impl StoreHandleTracker {
    #[inline]
    fn enqueue_zero_ext_ref(&self, kind: StoreObjectKind, slot_idx: u32, generation: u32) {
        self.pending.lock().push(DeadSlotEvent {
            kind,
            slot_idx,
            generation,
        });
        self.has_pending.store(true, Ordering::Release);
    }

    #[inline]
    fn has_pending(&self) -> bool {
        self.has_pending.load(Ordering::Acquire)
    }

    fn take_pending(&self) -> Vec<DeadSlotEvent> {
        let mut guard = self.pending.lock();
        let taken = std::mem::take(&mut *guard);
        self.has_pending.store(false, Ordering::Release);
        taken
    }
}

/// Per-slot external reference-count lease shared across cloned [`StoreHandle`]s.
#[derive(Debug)]
struct SlotLease {
    kind: StoreObjectKind,
    slot_idx: u32,
    generation: u32,
    ext_refs: AtomicU32,
    drop_pending: AtomicBool,
    escaped_to_wasm: AtomicBool,
    tracker: Arc<StoreHandleTracker>,
}

#[inline]
const fn next_generation(current_gen: u32) -> u32 {
    let next = current_gen.wrapping_add(1);
    if next == 0 { 1 } else { next }
}

enum SlotState<T> {
    Occupied(T),
    Free { next_free: Option<u32> },
}

impl<T: fmt::Debug> fmt::Debug for SlotState<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Occupied(val) => f.debug_tuple("Occupied").field(val).finish(),
            Self::Free { next_free } => f
                .debug_struct("Free")
                .field("next_free", next_free)
                .finish(),
        }
    }
}

#[derive(Debug)]
struct ArenaSlot<T> {
    generation: u32,
    lease: OnceLock<Arc<SlotLease>>,
    importer_count: u32,
    owner_instance: Option<(InternalStoreHandle<VMInstance>, u32)>,
    parent_function: Option<(InternalStoreHandle<VMFunction>, u32)>,
    escaped_flag: AtomicBool,
    state: SlotState<T>,
}

impl<T> ArenaSlot<T> {
    fn new_occupied(val: T, generation: u32) -> Self {
        Self {
            generation,
            lease: OnceLock::new(),
            importer_count: 0,
            owner_instance: None,
            parent_function: None,
            escaped_flag: AtomicBool::new(false),
            state: SlotState::Occupied(val),
        }
    }

    #[inline]
    fn is_occupied(&self) -> bool {
        matches!(self.state, SlotState::Occupied(_))
    }

    /// A slot can be retained again while its last-drop notification waits.
    /// Clear the flag before examining the refcount so a concurrent final drop
    /// either participates in this pass or queues another notification.
    #[inline]
    fn consume_drop(&self, generation: u32) -> bool {
        if self.generation != generation || !self.is_occupied() {
            return false;
        }
        if let Some(lease) = self.lease.get() {
            lease.drop_pending.swap(false, Ordering::AcqRel);
        }
        true
    }

    #[inline]
    fn has_external_handles(&self) -> bool {
        self.lease
            .get()
            .is_some_and(|l| l.ext_refs.load(Ordering::Acquire) > 0)
    }

    fn live_outside(
        &self,
        dead: &[InternalStoreHandle<VMInstance>],
        imports_from_dead: u32,
    ) -> bool {
        self.has_external_handles()
            || self
                .owner_instance
                .is_some_and(|(owner, _)| !dead.contains(&owner))
            || self.importer_count > imports_from_dead
    }

    #[inline]
    fn is_escaped(&self) -> bool {
        self.escaped_flag.load(Ordering::Acquire)
            || self
                .lease
                .get()
                .is_some_and(|l| l.escaped_to_wasm.load(Ordering::Acquire))
    }

    #[inline]
    fn mark_escaped(&self) {
        self.escaped_flag.store(true, Ordering::Release);
    }
}

/// Generational freelist-backed arena storing objects of one [`StoreObject`] type inside [`StoreObjects`].
#[derive(Debug)]
pub struct StoreArena<T> {
    slots: Vec<ArenaSlot<T>>,
    free_head: Option<u32>,
    live_count: usize,
}

impl<T> Default for StoreArena<T> {
    fn default() -> Self {
        Self {
            slots: Vec::new(),
            free_head: None,
            live_count: 0,
        }
    }
}

impl<T> From<Vec<T>> for StoreArena<T> {
    fn from(items: Vec<T>) -> Self {
        let live_count = items.len();
        let slots = items
            .into_iter()
            .map(|item| ArenaSlot::new_occupied(item, 1))
            .collect();
        Self {
            slots,
            free_head: None,
            live_count,
        }
    }
}

/// Immutable iterator over occupied elements in a [`StoreArena`].
pub struct StoreArenaIter<'a, T> {
    inner: core::slice::Iter<'a, ArenaSlot<T>>,
}

impl<'a, T> Iterator for StoreArenaIter<'a, T> {
    type Item = &'a T;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        for slot in self.inner.by_ref() {
            if let SlotState::Occupied(ref val) = slot.state {
                return Some(val);
            }
        }
        None
    }
}

/// Mutable iterator over occupied elements in a [`StoreArena`].
pub struct StoreArenaIterMut<'a, T> {
    inner: core::slice::IterMut<'a, ArenaSlot<T>>,
}

impl<'a, T> Iterator for StoreArenaIterMut<'a, T> {
    type Item = &'a mut T;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        for slot in self.inner.by_ref() {
            if let SlotState::Occupied(ref mut val) = slot.state {
                return Some(val);
            }
        }
        None
    }
}

impl<'a, T> IntoIterator for &'a StoreArena<T> {
    type Item = &'a T;
    type IntoIter = StoreArenaIter<'a, T>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl<'a, T> IntoIterator for &'a mut StoreArena<T> {
    type Item = &'a mut T;
    type IntoIter = StoreArenaIterMut<'a, T>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter_mut()
    }
}

#[cold]
#[inline(never)]
#[track_caller]
fn invalid_or_reclaimed_slot(index: usize) -> ! {
    panic!("store handle slot {index} is out of bounds or has already been reclaimed")
}

#[cold]
#[inline(never)]
#[track_caller]
fn stale_handle_generation(index: usize, handle_gen: u32, slot_gen: u32) -> ! {
    panic!(
        "stale store handle accessed at slot {index}: handle generation {handle_gen} != slot generation {slot_gen}"
    )
}

impl<T> Index<usize> for StoreArena<T> {
    type Output = T;

    #[inline]
    fn index(&self, index: usize) -> &Self::Output {
        match self.slots.get(index) {
            Some(ArenaSlot {
                state: SlotState::Occupied(val),
                ..
            }) => val,
            _ => invalid_or_reclaimed_slot(index),
        }
    }
}

impl<T> IndexMut<usize> for StoreArena<T> {
    #[inline]
    fn index_mut(&mut self, index: usize) -> &mut Self::Output {
        match self.slots.get_mut(index) {
            Some(ArenaSlot {
                state: SlotState::Occupied(val),
                ..
            }) => val,
            _ => invalid_or_reclaimed_slot(index),
        }
    }
}

impl<T> StoreArena<T> {
    /// Number of currently occupied objects in this arena.
    #[inline]
    pub fn len(&self) -> usize {
        self.live_count
    }

    /// Returns `true` when zero objects are currently occupied in this arena.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.live_count == 0
    }

    /// Total slot capacity (live + freelist) currently allocated in this arena.
    #[inline]
    pub fn capacity_slots(&self) -> usize {
        self.slots.len()
    }

    /// Number of recycled free slots currently available in the arena freelist.
    #[inline]
    pub fn free_slots(&self) -> usize {
        self.slots.len().saturating_sub(self.live_count)
    }

    /// Returns an iterator over all currently occupied values in slot order.
    #[inline]
    pub fn iter(&self) -> StoreArenaIter<'_, T> {
        StoreArenaIter {
            inner: self.slots.iter(),
        }
    }

    /// Returns a mutable iterator over all currently occupied values in slot order.
    #[inline]
    pub fn iter_mut(&mut self) -> StoreArenaIterMut<'_, T> {
        StoreArenaIterMut {
            inner: self.slots.iter_mut(),
        }
    }

    /// Inserts `val` into either the head freelist slot or a freshly appended slot,
    /// returning `(1-based InternalStoreHandle, generation)`.
    fn insert(&mut self, val: T) -> (InternalStoreHandle<T>, u32) {
        if let Some(slot_u32) = self.free_head {
            let slot_idx = slot_u32 as usize;
            let slot = &mut self.slots[slot_idx];
            let next_free = match slot.state {
                SlotState::Free { next_free } => next_free,
                SlotState::Occupied(_) => unreachable!("freelist head pointed to occupied slot"),
            };
            self.free_head = next_free;
            let generation = slot.generation;
            slot.lease = OnceLock::new();
            slot.importer_count = 0;
            slot.owner_instance = None;
            slot.parent_function = None;
            slot.escaped_flag.store(false, Ordering::Relaxed);
            slot.state = SlotState::Occupied(val);
            self.live_count += 1;
            let handle = InternalStoreHandle {
                idx: NonZeroUsize::new(slot_idx + 1).unwrap(),
                marker: PhantomData,
            };
            (handle, generation)
        } else {
            let slot_idx = self.slots.len();
            let generation = 1;
            self.slots.push(ArenaSlot::new_occupied(val, generation));
            self.live_count += 1;
            let handle = InternalStoreHandle {
                idx: NonZeroUsize::new(slot_idx + 1).unwrap(),
                marker: PhantomData,
            };
            (handle, generation)
        }
    }

    /// Frees an occupied 0-based `slot_idx`, bumping its generation and pushing it onto the freelist.
    /// Returns the removed `T` if the slot was occupied.
    fn remove_slot(&mut self, slot_idx: usize) -> Option<T> {
        let slot = self.slots.get_mut(slot_idx)?;
        if !slot.is_occupied() {
            return None;
        }
        let slot_u32 = u32::try_from(slot_idx).ok()?;
        let next_gen = next_generation(slot.generation);
        slot.generation = next_gen;
        slot.lease = OnceLock::new();
        slot.importer_count = 0;
        slot.owner_instance = None;
        slot.parent_function = None;
        slot.escaped_flag.store(false, Ordering::Relaxed);
        let prev = std::mem::replace(
            &mut slot.state,
            SlotState::Free {
                next_free: self.free_head,
            },
        );
        self.free_head = Some(slot_u32);
        self.live_count -= 1;
        match prev {
            SlotState::Occupied(val) => Some(val),
            SlotState::Free { .. } => None,
        }
    }

    #[inline]
    fn get_occupied(&self, handle: InternalStoreHandle<T>) -> Option<&T> {
        match self.slots.get(handle.index() - 1) {
            Some(ArenaSlot {
                state: SlotState::Occupied(val),
                ..
            }) => Some(val),
            _ => None,
        }
    }

    #[inline]
    fn get_occupied_mut(&mut self, handle: InternalStoreHandle<T>) -> Option<&mut T> {
        match self.slots.get_mut(handle.index() - 1) {
            Some(ArenaSlot {
                state: SlotState::Occupied(val),
                ..
            }) => Some(val),
            _ => None,
        }
    }

    #[inline]
    fn get_checked(&self, handle: InternalStoreHandle<T>, expected_gen: u32) -> &T {
        let idx = handle.index() - 1;
        let Some(slot) = self.slots.get(idx) else {
            invalid_or_reclaimed_slot(idx);
        };
        if expected_gen != 0 && slot.generation != expected_gen {
            stale_handle_generation(idx, expected_gen, slot.generation);
        }
        match &slot.state {
            SlotState::Occupied(val) => val,
            SlotState::Free { .. } => invalid_or_reclaimed_slot(idx),
        }
    }

    #[inline]
    fn get_mut_checked(&mut self, handle: InternalStoreHandle<T>, expected_gen: u32) -> &mut T {
        let idx = handle.index() - 1;
        let Some(slot) = self.slots.get_mut(idx) else {
            invalid_or_reclaimed_slot(idx);
        };
        if expected_gen != 0 && slot.generation != expected_gen {
            stale_handle_generation(idx, expected_gen, slot.generation);
        }
        match &mut slot.state {
            SlotState::Occupied(val) => val,
            SlotState::Free { .. } => invalid_or_reclaimed_slot(idx),
        }
    }

    #[inline]
    fn slot(&self, handle: InternalStoreHandle<T>) -> Option<&ArenaSlot<T>> {
        self.slots
            .get(handle.index() - 1)
            .filter(|s| s.is_occupied())
    }

    #[inline]
    fn slot_mut(&mut self, handle: InternalStoreHandle<T>) -> Option<&mut ArenaSlot<T>> {
        self.slots
            .get_mut(handle.index() - 1)
            .filter(|s| s.is_occupied())
    }

    fn retain_lease(
        &self,
        kind: StoreObjectKind,
        handle: InternalStoreHandle<T>,
        tracker: &Arc<StoreHandleTracker>,
    ) -> (u32, Option<Arc<SlotLease>>) {
        let slot_idx = handle.index() - 1;
        let Some(slot) = self.slots.get(slot_idx) else {
            invalid_or_reclaimed_slot(slot_idx);
        };
        if !slot.is_occupied() {
            invalid_or_reclaimed_slot(slot_idx);
        }
        let generation = slot.generation;
        let Ok(slot_u32) = u32::try_from(slot_idx) else {
            return (generation, None);
        };
        let lease = slot.lease.get_or_init(|| {
            Arc::new(SlotLease {
                kind,
                slot_idx: slot_u32,
                generation,
                ext_refs: AtomicU32::new(0),
                drop_pending: AtomicBool::new(false),
                escaped_to_wasm: AtomicBool::new(false),
                tracker: Arc::clone(tracker),
            })
        });
        lease.ext_refs.fetch_add(1, Ordering::Relaxed);
        (generation, Some(Arc::clone(lease)))
    }
}

/// Trait to represent an object managed by a context. This is implemented on
/// the VM types managed by the context.
pub trait StoreObject: Sized {
    /// Arena kind discriminator for this VM object type.
    const KIND: StoreObjectKind;

    /// Access the arena storing objects of this type in `ctx`.
    fn list(ctx: &StoreObjects) -> &StoreArena<Self>;

    /// Mutably access the arena storing objects of this type in `ctx`.
    fn list_mut(ctx: &mut StoreObjects) -> &mut StoreArena<Self>;

    /// Hook invoked immediately after a newly inserted value is placed in `ctx`.
    fn on_inserted(
        _ctx: &mut StoreObjects,
        _handle: InternalStoreHandle<Self>,
        _generation: u32,
    ) {
    }
}

macro_rules! impl_context_object {
    ($($field:ident => ($ty:ty, $kind:ident),)*) => {
        $(
            impl StoreObject for $ty {
                const KIND: StoreObjectKind = StoreObjectKind::$kind;

                fn list(ctx: &StoreObjects) -> &StoreArena<Self> {
                    &ctx.$field
                }

                fn list_mut(ctx: &mut StoreObjects) -> &mut StoreArena<Self> {
                    &mut ctx.$field
                }
            }
        )*
    };
}

impl_context_object! {
    tables => (VMTable, Table),
    globals => (VMGlobal, Global),
    memories => (VMMemory, Memory),
    extern_objs => (VMExternObj, ExternObj),
    tags => (VMTag, Tag),
    function_environments => (VMFunctionEnvironment, FunctionEnvironment),
}

impl VMExceptionObj {
    /// Only a retained tag has a stable signature. For untyped legacy payloads
    /// conservatively inspect each initialized word as a possible reference.
    fn references<'a>(
        &'a mut self,
        tags: &'a StoreArena<VMTag>,
        kind: wasmer_types::Type,
    ) -> impl Iterator<Item = &'a wasmer_types::RawValue> {
        let types = self
            .tag_owner
            .as_ref()
            .and_then(|_| tags.get_occupied(self.tag()))
            .map(|tag| tag.signature.params());
        self.payload_mut()
            .iter()
            .enumerate()
            .filter_map(move |(i, value)| {
                types
                    .and_then(|params| params.get(i))
                    .is_none_or(|ty| *ty == kind)
                    .then_some(value)
            })
    }
}

impl StoreObject for VMExceptionObj {
    const KIND: StoreObjectKind = StoreObjectKind::Exception;

    fn list(ctx: &StoreObjects) -> &StoreArena<Self> {
        &ctx.exceptions
    }

    fn list_mut(ctx: &mut StoreObjects) -> &mut StoreArena<Self> {
        &mut ctx.exceptions
    }

    fn on_inserted(ctx: &mut StoreObjects, handle: InternalStoreHandle<Self>, _generation: u32) {
        // The payload needs the original signature even if the host drops
        // its tag or the tag belongs to an otherwise unreachable instance.
        let tag = handle.get(ctx).tag();
        if ctx.tags.slot(tag).is_some() {
            let owner = StoreHandle::retain_internal(ctx, tag);
            handle.get_mut(ctx).tag_owner = Some(owner);
            ctx.deferred_dirty = true;
        }
    }
}

impl StoreObject for VMInstance {
    const KIND: StoreObjectKind = StoreObjectKind::Instance;

    fn list(ctx: &StoreObjects) -> &StoreArena<Self> {
        &ctx.instances
    }

    fn list_mut(ctx: &mut StoreObjects) -> &mut StoreArena<Self> {
        &mut ctx.instances
    }

    fn on_inserted(ctx: &mut StoreObjects, handle: InternalStoreHandle<Self>, generation: u32) {
        ctx.register_instance_links(handle, generation);
    }
}

impl StoreObject for VMFunction {
    const KIND: StoreObjectKind = StoreObjectKind::Function;

    fn list(ctx: &StoreObjects) -> &StoreArena<Self> {
        &ctx.functions
    }

    fn list_mut(ctx: &mut StoreObjects) -> &mut StoreArena<Self> {
        &mut ctx.functions
    }

    fn on_inserted(ctx: &mut StoreObjects, handle: InternalStoreHandle<Self>, _generation: u32) {
        ctx.bind_inserted_function_owner(handle);
    }
}

/// Maximum deterministic fuel budget representable in a single `set_fuel` call (`i64::MAX`).
pub const MAX_STORE_FUEL: u64 = i64::MAX as u64;

/// Per-store non-atomic deterministic fuel counter referenced by `VMContext::vmctx_fuel_slot`.
///
/// Compiled code with `enable_fuel_metering(true)` reads and updates `remaining` directly via
/// plain non-atomic `i64` loads and stores while holding an exclusive `&mut Store` borrow.
#[repr(C)]
pub struct VMStoreFuel {
    remaining: std::cell::UnsafeCell<i64>,
    budget: u64,
}

// SAFETY: `VMStoreFuel` is owned uniquely inside `StoreObjects` (`Box<VMStoreFuel>`). Mutations
// happen exclusively when the caller holds `&mut StoreObjects` (either via `set_fuel` or during
// an active Wasm call holding `&mut Store`), matching `VMGlobal`'s borrow discipline.
unsafe impl Send for VMStoreFuel {}
unsafe impl Sync for VMStoreFuel {}

impl Default for VMStoreFuel {
    fn default() -> Self {
        Self {
            remaining: std::cell::UnsafeCell::new(i64::MAX),
            budget: MAX_STORE_FUEL,
        }
    }
}

impl fmt::Debug for VMStoreFuel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let rem = unsafe { *self.remaining.get() };
        f.debug_struct("VMStoreFuel")
            .field("remaining", &rem)
            .field("budget", &self.budget)
            .finish()
    }
}

/// How many table elements the tables of a store may hold together, and how
/// many they hold.
#[derive(Debug, Clone, Copy)]
struct TableElementBudget {
    max: u32,
    used: u32,
}

impl Default for TableElementBudget {
    fn default() -> Self {
        Self {
            max: u32::MAX,
            used: 0,
        }
    }
}

/// Set of objects managed by a context.
#[derive(Debug, Default)]
pub struct StoreObjects {
    id: StoreId,
    table_elements: TableElementBudget,
    tracker: Arc<StoreHandleTracker>,
    memories: StoreArena<VMMemory>,
    tables: StoreArena<VMTable>,
    globals: StoreArena<VMGlobal>,
    functions: StoreArena<VMFunction>,
    instances: StoreArena<VMInstance>,
    #[cfg(all(unix, not(feature = "baremetal")))]
    interrupts: crate::interrupt_registry::StoreInterrupts,
    #[cfg(not(all(unix, not(feature = "baremetal"))))]
    fallback_active_entries: Arc<std::sync::atomic::AtomicUsize>,
    extern_objs: StoreArena<VMExternObj>,
    exceptions: StoreArena<VMExceptionObj>,
    tags: StoreArena<VMTag>,
    function_environments: StoreArena<VMFunctionEnvironment>,
    /// Instances whose external handles dropped while another live funcref table or global
    /// still referenced one of their local `funcrefs`.
    deferred_instances: Vec<InternalStoreHandle<VMInstance>>,
    /// Standalone host functions whose external handles dropped while a live funcref table or
    /// global still referenced their `anyfunc`.
    deferred_functions: Vec<InternalStoreHandle<VMFunction>>,
    /// Slot and generation of external references still owned by guest state.
    deferred_externs: Vec<(u32, u32)>,
    /// Set when a reference table or global changes so deferred owners
    /// are re-evaluated on the next idle reclamation pass.
    deferred_dirty: bool,
    /// Per-store deterministic fuel counter pointed to by `VMContext::vmctx_fuel_slot`.
    fuel: Box<VMStoreFuel>,
    /// The compiler of the modules instantiated in the store.
    compiler: Option<CompilerKind>,
    /// What the objects above point into without owning it, such as the code
    /// of the modules instantiated in the store. Declared last, so that it is
    /// dropped after them.
    keep_alive: Vec<Arc<dyn Any + Send + Sync>>,
}

impl StoreObjects {
    /// Create a new instance of [`Self`].
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        id: StoreId,
        memories: Vec<VMMemory>,
        tables: Vec<VMTable>,
        globals: Vec<VMGlobal>,
        functions: Vec<VMFunction>,
        instances: Vec<VMInstance>,
        extern_objs: Vec<VMExternObj>,
        exceptions: Vec<VMExceptionObj>,
        tags: Vec<VMTag>,
        function_environments: Vec<VMFunctionEnvironment>,
    ) -> Self {
        Self {
            id,
            table_elements: Default::default(),
            tracker: Arc::new(StoreHandleTracker::default()),
            memories: memories.into(),
            tables: tables.into(),
            globals: globals.into(),
            functions: functions.into(),
            instances: instances.into(),
            #[cfg(all(unix, not(feature = "baremetal")))]
            interrupts: Default::default(),
            #[cfg(not(all(unix, not(feature = "baremetal"))))]
            fallback_active_entries: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            extern_objs: extern_objs.into(),
            function_environments: function_environments.into(),
            exceptions: exceptions.into(),
            tags: tags.into(),
            deferred_instances: Vec::new(),
            deferred_functions: Vec::new(),
            deferred_externs: Vec::new(),
            deferred_dirty: false,
            fuel: Box::default(),
            compiler: None,
            keep_alive: Vec::new(),
        }
    }

    /// Keeps `owner` alive as long as the store.
    ///
    /// The store's instances, tables and functions hold raw pointers into
    /// what `owner` owns, such as the native code of a module. Keeping the
    /// same owner again does nothing.
    pub fn keep_alive(&mut self, owner: Arc<dyn Any + Send + Sync>) {
        if !self
            .keep_alive
            .iter()
            .any(|kept| std::ptr::addr_eq(Arc::as_ptr(kept), Arc::as_ptr(&owner)))
        {
            self.keep_alive.push(owner);
        }
    }

    /// Records that the store runs code built by `compiler`.
    ///
    /// The first module instantiated in the store decides its compiler.
    /// Returns the compiler of the store if it is another one.
    pub fn use_compiler(&mut self, compiler: CompilerKind) -> Result<(), CompilerKind> {
        match *self.compiler.get_or_insert(compiler) {
            current if current == compiler => Ok(()),
            current => Err(current),
        }
    }

    /// The compiler of the modules instantiated in the store, if any.
    pub fn compiler(&self) -> Option<CompilerKind> {
        self.compiler
    }

    /// Returns the stable raw pointer to this store's `i64` remaining-fuel slot for `VMContext`.
    #[inline]
    pub fn fuel_counter_ptr(&self) -> *mut i64 {
        self.fuel.remaining.get()
    }

    /// Configures the deterministic fuel budget for Wasm modules compiled with
    /// `CompilerConfig::enable_fuel_metering(true)`.
    ///
    /// Budgets exceeding [`MAX_STORE_FUEL`] (`i64::MAX as u64`) are clamped to [`MAX_STORE_FUEL`].
    #[inline]
    pub fn set_fuel(&mut self, fuel: u64) {
        let clamped = fuel.min(MAX_STORE_FUEL);
        // SAFETY: `&mut self` guarantees no Wasm frame is currently accessing `remaining`.
        unsafe {
            *self.fuel.remaining.get() = clamped as i64;
        }
        self.fuel.budget = clamped;
    }

    /// Remaining deterministic fuel units in this store (`0` once exhausted).
    #[inline]
    pub fn remaining_fuel(&self) -> u64 {
        // SAFETY: `&self` cannot coexist with `&mut self` running Wasm.
        let rem = unsafe { *self.fuel.remaining.get() };
        if rem <= 0 { 0 } else { rem as u64 }
    }

    /// Deterministic fuel units consumed since the last [`Self::set_fuel`] call
    /// (or since store creation if `set_fuel` has not been called).
    #[inline]
    pub fn consumed_fuel(&self) -> u64 {
        self.fuel.budget.saturating_sub(self.remaining_fuel())
    }

    /// Returns the stable address read by compiled interrupt polls, allocating
    /// the poll page if needed, or null if the instance has no polls.
    pub fn interrupt_page_addr(&self, has_polls: bool) -> Result<*const u8, &str> {
        if !has_polls {
            return Ok(std::ptr::null());
        }
        #[cfg(all(unix, not(feature = "baremetal")))]
        {
            self.interrupts.page().as_ptr()
        }
        #[cfg(not(all(unix, not(feature = "baremetal"))))]
        {
            // Artifacts with polls can also run where interrupts are disabled.
            static READABLE_BYTE: u8 = 0;
            Ok(&raw const READABLE_BYTE)
        }
    }

    /// The interrupt state of this store.
    #[cfg(all(unix, not(feature = "baremetal")))]
    pub(crate) fn interrupts(&self) -> &crate::interrupt_registry::StoreInterrupts {
        &self.interrupts
    }

    /// Fallback entry counter for platforms without signal-page interrupts.
    #[cfg(not(all(unix, not(feature = "baremetal"))))]
    pub(crate) fn fallback_active_entries(&self) -> &Arc<std::sync::atomic::AtomicUsize> {
        &self.fallback_active_entries
    }

    /// Returns `true` if one or more Wasm calls or suspended async activations are currently
    /// installed on this store. Slot reclamation is deferred while active entries exist.
    #[inline]
    pub fn has_active_entries(&self) -> bool {
        #[cfg(all(unix, not(feature = "baremetal")))]
        {
            self.interrupts.has_active_entries()
        }
        #[cfg(not(all(unix, not(feature = "baremetal"))))]
        {
            self.fallback_active_entries.load(Ordering::Acquire) > 0
        }
    }

    /// A handle that can interrupt this store from any thread.
    #[cfg(all(unix, not(feature = "baremetal")))]
    pub fn interrupt_handle(&self) -> crate::interrupt_registry::InterruptHandle {
        self.interrupts.handle()
    }

    /// Returns the ID of this context.
    pub fn id(&self) -> StoreId {
        self.id
    }

    /// Sets the ID of this store.
    pub fn set_id(&mut self, id: StoreId) {
        self.id = id;
    }

    /// Sets how many table elements all the tables of the store may hold
    /// together. Without a limit set, they may hold any number.
    pub fn set_max_table_elements(&mut self, max: u32) {
        self.table_elements.max = max;
    }

    /// Maximum total number of table elements allowed across all tables in this store.
    pub fn max_table_elements(&self) -> u32 {
        self.table_elements.max
    }

    /// Total number of table elements currently allocated across all live tables in this store.
    pub fn table_elements_used(&self) -> u32 {
        self.table_elements.used
    }

    /// Returns how many more table elements the tables of the store may hold.
    pub fn table_elements_room(&self) -> u32 {
        self.table_elements
            .max
            .saturating_sub(self.table_elements.used)
    }

    /// Charges `count` table elements to the store, for a table that is
    /// created or grown. Returns an error, charging nothing, if the store has
    /// no room for them.
    pub fn reserve_table_elements(&mut self, count: u32) -> Result<(), String> {
        let room = self.table_elements_room();
        if count > room {
            return Err(format!(
                "Table elements ({count}) exceed the room left in the store ({room})"
            ));
        }
        self.table_elements.used += count;
        Ok(())
    }

    /// Credits `count` previously reserved table elements back to the store budget
    /// (for example when rolling back a failed instantiation or reclaiming a dropped table).
    pub fn unreserve_table_elements(&mut self, count: u32) {
        self.table_elements.used = self.table_elements.used.saturating_sub(count);
    }

    /// Rolls back local handles and reserved table elements created during an instantiation
    /// that failed before the owning `VMInstance` was inserted into `StoreObjects`.
    pub fn rollback_instantiation_handles(
        &mut self,
        memories: &[InternalStoreHandle<VMMemory>],
        tables: &[InternalStoreHandle<VMTable>],
        globals: &[InternalStoreHandle<VMGlobal>],
        local_tags: &[InternalStoreHandle<VMTag>],
        reserved_table_elements: u32,
    ) {
        for &m in memories {
            let _ = self.memories.remove_slot(m.index() - 1);
        }
        for &t in tables {
            let _ = self.tables.remove_slot(t.index() - 1);
        }
        for &g in globals {
            let _ = self.globals.remove_slot(g.index() - 1);
        }
        for &tag in local_tags {
            let _ = self.tags.remove_slot(tag.index() - 1);
        }
        self.unreserve_table_elements(reserved_table_elements);
    }

    /// Marks that a reference table or global changed so deferred owners
    /// can be re-checked on the next idle reclamation pass.
    #[inline]
    pub fn notify_funcref_table_mutated(&mut self) {
        if !self.deferred_instances.is_empty()
            || !self.deferred_functions.is_empty()
            || !self.deferred_externs.is_empty()
            || !self.exceptions.is_empty()
        {
            self.deferred_dirty = true;
        }
    }

    /// Marks that `table`'s `FuncRef` elements were read onto the host, meaning its defining
    /// instances' `FuncRef`s could be copied into other tables or globals.
    pub fn mark_table_funcrefs_read(&self, table: InternalStoreHandle<VMTable>) {
        if let Some(slot) = self.tables.slot(table)
            && let Some((inst_handle, _)) = slot.owner_instance
            && let Some(vm_inst) = self.instances.get_occupied(inst_handle)
        {
            vm_inst.mark_funcrefs_may_escape();
        }
    }

    /// Marks that `func` was converted into a raw `VMFuncRef` (`Value::FuncRef`), meaning
    /// its `anyfunc` pointer may be written into a `VMTable` or `VMGlobal`.
    pub fn mark_function_funcref_escaped(&self, func: InternalStoreHandle<VMFunction>) {
        if let Some(slot) = self.functions.slot(func) {
            slot.mark_escaped();
            if let Some((inst_handle, _)) = slot.owner_instance
                && let Some(vm_inst) = self.instances.get_occupied(inst_handle)
            {
                vm_inst.mark_funcrefs_may_escape();
            }
            if let Some((parent_fn, _)) = slot.parent_function
                && let Some(parent_slot) = self.functions.slot(parent_fn)
            {
                parent_slot.mark_escaped();
            }
        }
    }

    /// Returns a live vs. capacity telemetry snapshot across all nine store arenas.
    pub fn stats(&self) -> StoreObjectStats {
        StoreObjectStats {
            live_instances: self.instances.len(),
            capacity_instances: self.instances.capacity_slots(),
            live_memories: self.memories.len(),
            capacity_memories: self.memories.capacity_slots(),
            live_tables: self.tables.len(),
            capacity_tables: self.tables.capacity_slots(),
            live_globals: self.globals.len(),
            capacity_globals: self.globals.capacity_slots(),
            live_functions: self.functions.len(),
            capacity_functions: self.functions.capacity_slots(),
            live_tags: self.tags.len(),
            capacity_tags: self.tags.capacity_slots(),
            live_function_environments: self.function_environments.len(),
            capacity_function_environments: self.function_environments.capacity_slots(),
            live_extern_objs: self.extern_objs.len(),
            capacity_extern_objs: self.extern_objs.capacity_slots(),
            live_exceptions: self.exceptions.len(),
            capacity_exceptions: self.exceptions.capacity_slots(),
            table_elements_used: self.table_elements.used,
            table_elements_max: self.table_elements.max,
        }
    }

    /// Resolve a guest callback through its defining instance's lazy export map.
    /// Every conversion retains the same slot. The map owns no external leases.
    /// Host callbacks are outside the local function slice and use the host path.
    #[doc(hidden)]
    pub fn retain_guest_funcref(
        &mut self,
        reference: crate::VMFuncRef,
    ) -> Option<StoreHandle<VMFunction>> {
        for guest in &mut self.instances {
            let Some(local) = guest.local_funcref_index(reference) else {
                continue;
            };
            guest.mark_funcrefs_may_escape();
            let index = guest.module_ref().func_index(local);
            let crate::export::VMExtern::Function(handle) =
                guest.lookup_by_declaration(wasmer_types::ExportIndex::Function(index))
            else {
                unreachable!("a function declaration resolves to a function")
            };
            return Some(StoreHandle::retain_internal(self, handle));
        }
        None
    }

    /// Inserts a `VMFunction` backed by `owner` (`VMInstance::lookup_by_declaration`) directly
    /// into the `functions` arena without borrowing `self.instances`.
    pub(crate) fn insert_instance_owned_function(
        &mut self,
        vm_function: VMFunction,
        owner: Option<(InternalStoreHandle<VMInstance>, u32)>,
    ) -> InternalStoreHandle<VMFunction> {
        let (handle, _gen) = self.functions.insert(vm_function);
        if let Some(owner_pair) = owner
            && let Some(slot) = self.functions.slot_mut(handle)
        {
            slot.owner_instance = Some(owner_pair);
        }
        handle
    }

    /// Links a newly inserted `VMFunction` (such as from `Function::from_vm_funcref`) whose
    /// `anyfunc` is `MaybeInstanceOwned::Instance(ptr)` to its defining `VMInstance` or
    /// standalone host `VMFunction`.
    fn bind_inserted_function_owner(&mut self, fn_handle: InternalStoreHandle<VMFunction>) {
        let reference = {
            let Some(slot) = self.functions.slot(fn_handle) else {
                return;
            };
            if slot.owner_instance.is_some() || slot.parent_function.is_some() {
                return;
            }
            let SlotState::Occupied(ref vm_func) = slot.state else {
                return;
            };
            match vm_func.anyfunc {
                MaybeInstanceOwned::Host(_) => return,
                MaybeInstanceOwned::Instance(p) => crate::VMFuncRef(p),
            }
        };

        let mut matched_instance = None;
        for (idx, inst_slot) in self.instances.slots.iter().enumerate() {
            let SlotState::Occupied(ref vm_inst) = inst_slot.state else {
                continue;
            };
            if vm_inst.local_funcref_index(reference).is_some() {
                let inst_handle = InternalStoreHandle {
                    idx: NonZeroUsize::new(idx + 1).unwrap(),
                    marker: PhantomData,
                };
                vm_inst.add_owned_function(fn_handle);
                vm_inst.mark_funcrefs_may_escape();
                matched_instance = Some((inst_handle, inst_slot.generation));
                break;
            }
        }

        if let Some(owner_pair) = matched_instance {
            if let Some(slot) = self.functions.slot_mut(fn_handle) {
                slot.owner_instance = Some(owner_pair);
            }
            return;
        }

        let fn_slot_idx = fn_handle.index() - 1;
        let mut matched_parent_fn = None;
        for (idx, host_slot) in self.functions.slots.iter_mut().enumerate() {
            if idx == fn_slot_idx
                || host_slot.owner_instance.is_some()
                || host_slot.parent_function.is_some()
            {
                continue;
            }
            let SlotState::Occupied(ref host_fn) = host_slot.state else {
                continue;
            };
            if host_fn.anyfunc.as_ptr() == reference.0 {
                host_slot.importer_count += 1;
                host_slot.mark_escaped();
                let parent_handle = InternalStoreHandle {
                    idx: NonZeroUsize::new(idx + 1).unwrap(),
                    marker: PhantomData,
                };
                matched_parent_fn = Some((parent_handle, host_slot.generation));
                break;
            }
        }
        if let Some(parent_pair) = matched_parent_fn
            && let Some(slot) = self.functions.slot_mut(fn_handle)
        {
            slot.parent_function = Some(parent_pair);
        }
    }

    /// Links a newly inserted `VMInstance` to all of its local owned children and increments
    /// `importer_count` on every external object it imports.
    fn register_instance_links(
        &mut self,
        inst_handle: InternalStoreHandle<VMInstance>,
        inst_gen: u32,
    ) {
        let (
            inst_escapes,
            local_mems,
            local_tbls,
            local_globs,
            local_tags,
            owned_fns,
            imp_mems,
            imp_tbls,
            imp_globs,
            imp_fns,
            imp_tags,
        ) = {
            let Some(vm_inst) = self.instances.get_occupied(inst_handle) else {
                return;
            };
            vm_inst.set_self_handle(inst_handle, inst_gen);
            (
                vm_inst.funcrefs_may_escape(),
                vm_inst.local_memories_slice().to_vec(),
                vm_inst.local_tables_slice().to_vec(),
                vm_inst.local_globals_slice().to_vec(),
                vm_inst.local_tags_slice().to_vec(),
                vm_inst.owned_functions_vec(),
                vm_inst.imported_memories_vec(),
                vm_inst.imported_tables_vec(),
                vm_inst.imported_globals_vec(),
                vm_inst.imported_functions_vec(),
                vm_inst.imported_tags_slice().to_vec(),
            )
        };

        let owner_pair = Some((inst_handle, inst_gen));
        for m in local_mems {
            if let Some(slot) = self.memories.slot_mut(m) {
                slot.owner_instance = owner_pair;
            }
        }
        for t in local_tbls {
            if let Some(slot) = self.tables.slot_mut(t) {
                slot.owner_instance = owner_pair;
            }
        }
        for g in local_globs {
            if let Some(slot) = self.globals.slot_mut(g) {
                slot.owner_instance = owner_pair;
            }
        }
        for tag in local_tags {
            if let Some(slot) = self.tags.slot_mut(tag) {
                slot.owner_instance = owner_pair;
            }
        }
        for f in owned_fns {
            if let Some(slot) = self.functions.slot_mut(f) {
                slot.owner_instance = owner_pair;
            }
        }

        for m in imp_mems {
            if let Some(slot) = self.memories.slot_mut(m) {
                slot.importer_count += 1;
            }
        }
        for t in imp_tbls {
            let mut mark_owner = None;
            if let Some(slot) = self.tables.slot_mut(t) {
                slot.importer_count += 1;
                if let SlotState::Occupied(ref vm_tbl) = slot.state
                    && vm_tbl.ty().ty() == wasmer_types::Type::FuncRef
                {
                    mark_owner = slot.owner_instance.map(|(h, _)| h);
                }
            }
            if let Some(owner_inst) = mark_owner
                && let Some(vm_owner) = self.instances.get_occupied(owner_inst)
            {
                vm_owner.mark_funcrefs_may_escape();
            }
        }
        for g in imp_globs {
            let mut mark_owner = None;
            if let Some(slot) = self.globals.slot_mut(g) {
                slot.importer_count += 1;
                if let SlotState::Occupied(ref vm_glob) = slot.state
                    && vm_glob.ty().ty == wasmer_types::Type::FuncRef
                {
                    mark_owner = slot.owner_instance.map(|(h, _)| h);
                }
            }
            if let Some(owner_inst) = mark_owner
                && let Some(vm_owner) = self.instances.get_occupied(owner_inst)
            {
                vm_owner.mark_funcrefs_may_escape();
            }
        }
        for f in imp_fns {
            let mut mark_owner = None;
            if let Some(slot) = self.functions.slot_mut(f) {
                slot.importer_count += 1;
                if inst_escapes {
                    slot.mark_escaped();
                }
                mark_owner = slot.owner_instance.map(|(h, _)| h);
            }
            if let Some(owner_inst) = mark_owner
                && let Some(vm_owner) = self.instances.get_occupied(owner_inst)
            {
                vm_owner.mark_funcrefs_may_escape();
            }
        }
        for tag in imp_tags {
            if let Some(slot) = self.tags.slot_mut(tag) {
                slot.importer_count += 1;
            }
        }
    }

    /// Fast-path reclamation check invoked automatically before top-level store allocations.
    ///
    /// Performs a single `Acquire` boolean load when no handles have dropped since the last pass,
    /// and defers reclamation whenever a Wasm call or suspended async fiber is active.
    #[inline]
    pub fn reclaim_pending_if_idle(&mut self) -> usize {
        if (!self.tracker.has_pending() && !self.deferred_dirty) || self.has_active_entries() {
            return 0;
        }
        self.reclaim_unused()
    }

    /// Drains all dropped [`StoreHandle`] notifications and reclaims every unreachable object
    /// slot onto its generational freelist (crediting dropped `VMTable` sizes back to the
    /// store's table-element budget).
    ///
    /// Returns the total number of arena slots reclaimed, or `0` if the store currently has
    /// active Wasm calls or suspended async activations.
    pub fn reclaim_unused(&mut self) -> usize {
        if self.has_active_entries() {
            return 0;
        }
        self.deferred_dirty = false;
        let mut reclaimed = 0usize;

        let mut candidate_instances = std::mem::take(&mut self.deferred_instances);
        let mut candidate_functions = std::mem::take(&mut self.deferred_functions);

        loop {
            let events = self.tracker.take_pending();
            for ev in events {
                let idx = ev.slot_idx as usize;
                match ev.kind {
                    StoreObjectKind::Instance => {
                        if let Some(slot) = self.instances.slots.get(idx)
                            && slot.consume_drop(ev.generation)
                            && let Some(h) = InternalStoreHandle::from_index(idx + 1)
                            && !candidate_instances.contains(&h)
                        {
                            candidate_instances.push(h);
                        }
                    }
                    StoreObjectKind::Function => {
                        if let Some(slot) = self.functions.slots.get(idx)
                            && slot.consume_drop(ev.generation)
                        {
                            if let Some((owner_inst, _)) = slot.owner_instance {
                                if !candidate_instances.contains(&owner_inst) {
                                    candidate_instances.push(owner_inst);
                                }
                            } else if let Some(h) = InternalStoreHandle::from_index(idx + 1)
                                && !candidate_functions.contains(&h)
                            {
                                candidate_functions.push(h);
                            }
                        }
                    }
                    StoreObjectKind::Memory => {
                        if let Some(slot) = self.memories.slots.get(idx)
                            && slot.consume_drop(ev.generation)
                        {
                            if let Some((owner_inst, _)) = slot.owner_instance {
                                if !candidate_instances.contains(&owner_inst) {
                                    candidate_instances.push(owner_inst);
                                }
                            } else if !slot.has_external_handles()
                                && slot.importer_count == 0
                                && self.memories.remove_slot(idx).is_some()
                            {
                                reclaimed += 1;
                            }
                        }
                    }
                    StoreObjectKind::Table => {
                        if let Some(slot) = self.tables.slots.get(idx)
                            && slot.consume_drop(ev.generation)
                        {
                            if let Some((owner_inst, _)) = slot.owner_instance {
                                if !candidate_instances.contains(&owner_inst) {
                                    candidate_instances.push(owner_inst);
                                }
                            } else if !slot.has_external_handles()
                                && slot.importer_count == 0
                                && let Some(vm_tbl) = self.tables.remove_slot(idx)
                            {
                                self.unreserve_table_elements(vm_tbl.size());
                                reclaimed += 1;
                            }
                        }
                    }
                    StoreObjectKind::Global => {
                        if let Some(slot) = self.globals.slots.get(idx)
                            && slot.consume_drop(ev.generation)
                        {
                            if let Some((owner_inst, _)) = slot.owner_instance {
                                if !candidate_instances.contains(&owner_inst) {
                                    candidate_instances.push(owner_inst);
                                }
                            } else if !slot.has_external_handles()
                                && slot.importer_count == 0
                                && self.globals.remove_slot(idx).is_some()
                            {
                                reclaimed += 1;
                            }
                        }
                    }
                    StoreObjectKind::Tag => {
                        if let Some(slot) = self.tags.slots.get(idx)
                            && slot.consume_drop(ev.generation)
                        {
                            if let Some((owner_inst, _)) = slot.owner_instance {
                                if !candidate_instances.contains(&owner_inst) {
                                    candidate_instances.push(owner_inst);
                                }
                            } else if !slot.has_external_handles()
                                && slot.importer_count == 0
                                && self.tags.remove_slot(idx).is_some()
                            {
                                reclaimed += 1;
                            }
                        }
                    }
                    StoreObjectKind::FunctionEnvironment => {
                        if let Some(slot) = self.function_environments.slots.get(idx)
                            && slot.consume_drop(ev.generation)
                            && !slot.has_external_handles()
                            && slot.importer_count == 0
                            && self.function_environments.remove_slot(idx).is_some()
                        {
                            reclaimed += 1;
                        }
                    }
                    StoreObjectKind::ExternObj => {
                        if let Some(slot) = self.extern_objs.slots.get(idx)
                            && slot.consume_drop(ev.generation)
                            && !slot.has_external_handles()
                        {
                            if slot.is_escaped() {
                                self.deferred_externs.push((ev.slot_idx, ev.generation));
                            } else if self.extern_objs.remove_slot(idx).is_some() {
                                reclaimed += 1;
                            }
                        }
                    }
                    // Another exception or a global may still hold this raw index.
                    StoreObjectKind::Exception => {
                        if let Some(slot) = self.exceptions.slots.get(idx) {
                            slot.consume_drop(ev.generation);
                        }
                    }
                }
            }

            let mut made_progress = false;

            if !candidate_instances.is_empty() {
                let batch = std::mem::take(&mut candidate_instances);
                let (freed_count, deferred_batch) = self.reclaim_unreachable_instance_components(
                    batch,
                    &mut candidate_instances,
                    &mut candidate_functions,
                );
                if freed_count > 0 {
                    reclaimed += freed_count;
                    made_progress = true;
                }
                for d in deferred_batch {
                    if !self.deferred_instances.contains(&d) {
                        self.deferred_instances.push(d);
                    }
                }
            }

            let mut next_deferred_functions = Vec::new();
            while let Some(fn_handle) = candidate_functions.pop() {
                match self.try_reclaim_standalone_function(fn_handle, &mut candidate_functions) {
                    FunctionReclaimOutcome::Reclaimed => {
                        reclaimed += 1;
                        made_progress = true;
                    }
                    FunctionReclaimOutcome::DeferredByFuncref => {
                        if !next_deferred_functions.contains(&fn_handle) {
                            next_deferred_functions.push(fn_handle);
                        }
                    }
                    FunctionReclaimOutcome::StillLive => {}
                }
            }
            for d in next_deferred_functions {
                if !self.deferred_functions.contains(&d) {
                    self.deferred_functions.push(d);
                }
            }

            if made_progress
                && (!self.deferred_instances.is_empty() || !self.deferred_functions.is_empty())
            {
                // A reclaimed table or global may have released the last funcref pinning a
                // deferred instance or standalone function.
                candidate_instances.extend(self.deferred_instances.drain(..));
                candidate_functions.extend(self.deferred_functions.drain(..));
            }

            reclaimed += self.reclaim_exceptions();
            reclaimed += self.reclaim_externs();
            if !self.tracker.has_pending()
                && candidate_instances.is_empty()
                && candidate_functions.is_empty()
            {
                break;
            }
        }

        reclaimed
    }

    fn try_reclaim_standalone_function(
        &mut self,
        fn_handle: InternalStoreHandle<VMFunction>,
        candidate_functions: &mut Vec<InternalStoreHandle<VMFunction>>,
    ) -> FunctionReclaimOutcome {
        let idx = fn_handle.index() - 1;
        let (escaped, anyfunc_addr, parent_fn) = {
            let Some(slot) = self.functions.slots.get(idx) else {
                return FunctionReclaimOutcome::StillLive;
            };
            if !slot.is_occupied()
                || slot.owner_instance.is_some()
                || slot.has_external_handles()
                || slot.importer_count > 0
            {
                return FunctionReclaimOutcome::StillLive;
            }
            let SlotState::Occupied(ref vm_fn) = slot.state else {
                return FunctionReclaimOutcome::StillLive;
            };
            (
                slot.is_escaped(),
                vm_fn.anyfunc.as_ptr().as_ptr() as usize,
                slot.parent_function,
            )
        };

        if escaped
            && self.any_live_root_holds_funcref_range(
                &[],
                &std::collections::HashMap::new(),
                &std::collections::HashMap::new(),
                anyfunc_addr,
                anyfunc_addr + std::mem::size_of::<crate::VMCallerCheckedAnyfunc>(),
            )
        {
            return FunctionReclaimOutcome::DeferredByFuncref;
        }

        if self.functions.remove_slot(idx).is_some() {
            if let Some((p_handle, _)) = parent_fn
                && let Some(p_slot) = self.functions.slot_mut(p_handle)
            {
                p_slot.importer_count = p_slot.importer_count.saturating_sub(1);
                if p_slot.importer_count == 0
                    && !p_slot.has_external_handles()
                    && !candidate_functions.contains(&p_handle)
                {
                    candidate_functions.push(p_handle);
                }
            }
            FunctionReclaimOutcome::Reclaimed
        } else {
            FunctionReclaimOutcome::StillLive
        }
    }

    /// Computes the maximal subset `S_dead` of `batch` that has zero external host handles,
    /// zero importers outside `S_dead`, and zero escaped `VMFuncRef`s in any table or global
    /// reachable from outside `S_dead`, and atomically reclaims all `U(inst)` in `S_dead`
    /// along with any standalone host memories/tables/globals/tags exclusively imported by `S_dead`.
    fn reclaim_unreachable_instance_components(
        &mut self,
        batch: Vec<InternalStoreHandle<VMInstance>>,
        cascade_instances: &mut Vec<InternalStoreHandle<VMInstance>>,
        candidate_functions: &mut Vec<InternalStoreHandle<VMFunction>>,
    ) -> (usize, Vec<InternalStoreHandle<VMInstance>>) {
        if batch.len() == 1 {
            let inst_handle = batch[0];
            if let Some(fast_outcome) = self.try_fast_single_unescaped_instance(
                inst_handle,
                cascade_instances,
                candidate_functions,
            ) {
                return match fast_outcome {
                    InstanceReclaimOutcome::Reclaimed(n) => (n, Vec::new()),
                    InstanceReclaimOutcome::DeferredByFuncref => (0, vec![inst_handle]),
                    InstanceReclaimOutcome::StillLive => (0, Vec::new()),
                };
            }
        }

        let mut s_dead: Vec<InternalStoreHandle<VMInstance>> = Vec::with_capacity(batch.len());
        for inst_handle in batch {
            if s_dead.contains(&inst_handle) {
                continue;
            }
            if self.instance_unit_has_zero_external_handles(inst_handle) {
                s_dead.push(inst_handle);
            }
        }
        if s_dead.is_empty() {
            return (0, Vec::new());
        }

        let mut internally_pinned_deferred: Vec<InternalStoreHandle<VMInstance>> = Vec::new();

        loop {
            let mut dead_mem_imps: std::collections::HashMap<usize, u32> =
                std::collections::HashMap::new();
            let mut dead_tbl_imps: std::collections::HashMap<usize, u32> =
                std::collections::HashMap::new();
            let mut dead_glob_imps: std::collections::HashMap<usize, u32> =
                std::collections::HashMap::new();
            let mut dead_fn_imps: std::collections::HashMap<usize, u32> =
                std::collections::HashMap::new();
            let mut dead_tag_imps: std::collections::HashMap<usize, u32> =
                std::collections::HashMap::new();

            for &inst_h in &s_dead {
                let Some(vm_inst) = self.instances.get_occupied(inst_h) else {
                    continue;
                };
                for m in vm_inst.imported_memories_vec() {
                    *dead_mem_imps.entry(m.index()).or_insert(0) += 1;
                }
                for t in vm_inst.imported_tables_vec() {
                    *dead_tbl_imps.entry(t.index()).or_insert(0) += 1;
                }
                for g in vm_inst.imported_globals_vec() {
                    *dead_glob_imps.entry(g.index()).or_insert(0) += 1;
                }
                for f in vm_inst.imported_functions_vec() {
                    *dead_fn_imps.entry(f.index()).or_insert(0) += 1;
                }
                for &tag in vm_inst.imported_tags_slice() {
                    *dead_tag_imps.entry(tag.index()).or_insert(0) += 1;
                }
            }

            let mut pruned_any = false;
            let mut next_s_dead = Vec::with_capacity(s_dead.len());

            for &inst_h in &s_dead {
                let Some(vm_inst) = self.instances.get_occupied(inst_h) else {
                    pruned_any = true;
                    continue;
                };
                let ext_importer = vm_inst.local_memories_slice().iter().any(|m| {
                    self.memories.slot(*m).is_some_and(|s| {
                        s.importer_count > dead_mem_imps.get(&m.index()).copied().unwrap_or(0)
                    })
                }) || vm_inst.local_tables_slice().iter().any(|t| {
                    self.tables.slot(*t).is_some_and(|s| {
                        s.importer_count > dead_tbl_imps.get(&t.index()).copied().unwrap_or(0)
                    })
                }) || vm_inst.local_globals_slice().iter().any(|g| {
                    self.globals.slot(*g).is_some_and(|s| {
                        s.importer_count > dead_glob_imps.get(&g.index()).copied().unwrap_or(0)
                    })
                }) || vm_inst.local_tags_slice().iter().any(|tag| {
                    self.tags.slot(*tag).is_some_and(|s| {
                        s.importer_count > dead_tag_imps.get(&tag.index()).copied().unwrap_or(0)
                    })
                }) || vm_inst.owned_functions_vec().iter().any(|f| {
                    self.functions.slot(*f).is_some_and(|s| {
                        s.importer_count > dead_fn_imps.get(&f.index()).copied().unwrap_or(0)
                    })
                });

                if ext_importer {
                    pruned_any = true;
                    if !internally_pinned_deferred.contains(&inst_h) {
                        internally_pinned_deferred.push(inst_h);
                    }
                    continue;
                }

                if vm_inst.funcrefs_may_escape() || !self.exceptions.is_empty() {
                    let local_funcrefs = vm_inst.local_funcrefs_slice();
                    if !local_funcrefs.is_empty() {
                        let base = local_funcrefs.as_ptr() as usize;
                        let end = base + std::mem::size_of_val(local_funcrefs);
                        if self.any_live_root_holds_funcref_range(
                            &s_dead,
                            &dead_tbl_imps,
                            &dead_glob_imps,
                            base,
                            end,
                        ) {
                            pruned_any = true;
                            if !internally_pinned_deferred.contains(&inst_h) {
                                internally_pinned_deferred.push(inst_h);
                            }
                            continue;
                        }
                    }
                }

                next_s_dead.push(inst_h);
            }

            s_dead = next_s_dead;
            if !pruned_any || s_dead.is_empty() {
                break;
            }
        }

        if s_dead.is_empty() {
            return (0, internally_pinned_deferred);
        }

        let mut all_imp_mems = Vec::new();
        let mut all_imp_tbls = Vec::new();
        let mut all_imp_globs = Vec::new();
        let mut all_imp_fns = Vec::new();
        let mut all_imp_tags = Vec::new();
        let mut units_to_free = Vec::with_capacity(s_dead.len());

        for &inst_h in &s_dead {
            if let Some(vm_inst) = self.instances.get_occupied(inst_h) {
                all_imp_mems.extend(vm_inst.imported_memories_vec());
                all_imp_tbls.extend(vm_inst.imported_tables_vec());
                all_imp_globs.extend(vm_inst.imported_globals_vec());
                all_imp_fns.extend(vm_inst.imported_functions_vec());
                all_imp_tags.extend_from_slice(vm_inst.imported_tags_slice());
                units_to_free.push((
                    inst_h,
                    vm_inst.local_memories_slice().to_vec(),
                    vm_inst.local_tables_slice().to_vec(),
                    vm_inst.local_globals_slice().to_vec(),
                    vm_inst.local_tags_slice().to_vec(),
                    vm_inst.owned_functions_vec(),
                ));
            }
        }

        let mut freed = 0usize;
        for (inst_h, local_mems, local_tbls, local_globs, local_tags, owned_fns) in units_to_free {
            for f in owned_fns {
                if self.functions.remove_slot(f.index() - 1).is_some() {
                    freed += 1;
                }
            }
            for m in local_mems {
                if self.memories.remove_slot(m.index() - 1).is_some() {
                    freed += 1;
                }
            }
            for t in local_tbls {
                if let Some(vm_tbl) = self.tables.remove_slot(t.index() - 1) {
                    self.unreserve_table_elements(vm_tbl.size());
                    freed += 1;
                }
            }
            for g in local_globs {
                if self.globals.remove_slot(g.index() - 1).is_some() {
                    freed += 1;
                }
            }
            for tag in local_tags {
                if self.release_local_tag(tag) {
                    freed += 1;
                }
            }
            if self.instances.remove_slot(inst_h.index() - 1).is_some() {
                freed += 1;
            }
        }

        freed += self.release_imported_dependencies(
            &s_dead,
            all_imp_mems,
            all_imp_tbls,
            all_imp_globs,
            all_imp_fns,
            all_imp_tags,
            cascade_instances,
            candidate_functions,
        );

        (freed, internally_pinned_deferred)
    }

    /// A tag owns its signature and contains no pointers into its instance.
    /// A surviving handle keeps the same slot and generation independently.
    fn release_local_tag(&mut self, tag: InternalStoreHandle<VMTag>) -> bool {
        if let Some(slot) = self.tags.slot_mut(tag)
            && (slot.has_external_handles() || slot.importer_count > 0)
        {
            slot.owner_instance = None;
            return false;
        }
        self.tags.remove_slot(tag.index() - 1).is_some()
    }

    fn instance_unit_has_zero_external_handles(
        &self,
        inst_handle: InternalStoreHandle<VMInstance>,
    ) -> bool {
        let Some(inst_slot) = self.instances.slots.get(inst_handle.index() - 1) else {
            return false;
        };
        if !inst_slot.is_occupied() || inst_slot.has_external_handles() {
            return false;
        }
        let SlotState::Occupied(ref vm_inst) = inst_slot.state else {
            return false;
        };
        if vm_inst
            .local_memories_slice()
            .iter()
            .any(|m| self.memories.slot(*m).is_some_and(|s| s.has_external_handles()))
        {
            return false;
        }
        if vm_inst
            .local_tables_slice()
            .iter()
            .any(|t| self.tables.slot(*t).is_some_and(|s| s.has_external_handles()))
        {
            return false;
        }
        if vm_inst
            .local_globals_slice()
            .iter()
            .any(|g| self.globals.slot(*g).is_some_and(|s| s.has_external_handles()))
        {
            return false;
        }
        if vm_inst
            .owned_functions_vec()
            .iter()
            .any(|f| self.functions.slot(*f).is_some_and(|s| s.has_external_handles()))
        {
            return false;
        }
        true
    }

    fn try_fast_single_unescaped_instance(
        &mut self,
        inst_handle: InternalStoreHandle<VMInstance>,
        cascade_instances: &mut Vec<InternalStoreHandle<VMInstance>>,
        candidate_functions: &mut Vec<InternalStoreHandle<VMFunction>>,
    ) -> Option<InstanceReclaimOutcome> {
        let inst_idx = inst_handle.index() - 1;
        let (
            local_mems,
            local_tbls,
            local_globs,
            local_tags,
            owned_fns,
            imp_mems,
            imp_tbls,
            imp_globs,
            imp_fns,
            imp_tags,
        ) = {
            let Some(inst_slot) = self.instances.slots.get(inst_idx) else {
                return Some(InstanceReclaimOutcome::StillLive);
            };
            if !inst_slot.is_occupied() || inst_slot.has_external_handles() {
                return Some(InstanceReclaimOutcome::StillLive);
            };
            let SlotState::Occupied(ref vm_inst) = inst_slot.state else {
                return Some(InstanceReclaimOutcome::StillLive);
            };
            if vm_inst.funcrefs_may_escape() || !self.exceptions.is_empty() {
                return None;
            }
            for &m in vm_inst.local_memories_slice() {
                if let Some(s) = self.memories.slot(m) {
                    if s.has_external_handles() {
                        return Some(InstanceReclaimOutcome::StillLive);
                    }
                    if s.importer_count > 0 {
                        return Some(InstanceReclaimOutcome::DeferredByFuncref);
                    }
                }
            }
            for &t in vm_inst.local_tables_slice() {
                if let Some(s) = self.tables.slot(t) {
                    if s.has_external_handles() {
                        return Some(InstanceReclaimOutcome::StillLive);
                    }
                    if s.importer_count > 0 {
                        return Some(InstanceReclaimOutcome::DeferredByFuncref);
                    }
                }
            }
            for &g in vm_inst.local_globals_slice() {
                if let Some(s) = self.globals.slot(g) {
                    if s.has_external_handles() {
                        return Some(InstanceReclaimOutcome::StillLive);
                    }
                    if s.importer_count > 0 {
                        return Some(InstanceReclaimOutcome::DeferredByFuncref);
                    }
                }
            }
            for &tag in vm_inst.local_tags_slice() {
                if self.tags.slot(tag).is_some_and(|s| s.importer_count > 0) {
                    return Some(InstanceReclaimOutcome::DeferredByFuncref);
                }
            }
            let owned_fns = vm_inst.owned_functions_vec();
            for &f in &owned_fns {
                if let Some(s) = self.functions.slot(f) {
                    if s.has_external_handles() {
                        return Some(InstanceReclaimOutcome::StillLive);
                    }
                    if s.importer_count > 0 {
                        return Some(InstanceReclaimOutcome::DeferredByFuncref);
                    }
                }
            }
            (
                vm_inst.local_memories_slice().to_vec(),
                vm_inst.local_tables_slice().to_vec(),
                vm_inst.local_globals_slice().to_vec(),
                vm_inst.local_tags_slice().to_vec(),
                owned_fns,
                vm_inst.imported_memories_vec(),
                vm_inst.imported_tables_vec(),
                vm_inst.imported_globals_vec(),
                vm_inst.imported_functions_vec(),
                vm_inst.imported_tags_slice().to_vec(),
            )
        };

        let mut freed = 0usize;
        for f in owned_fns {
            if self.functions.remove_slot(f.index() - 1).is_some() {
                freed += 1;
            }
        }
        for m in local_mems {
            if self.memories.remove_slot(m.index() - 1).is_some() {
                freed += 1;
            }
        }
        for t in local_tbls {
            if let Some(vm_tbl) = self.tables.remove_slot(t.index() - 1) {
                self.unreserve_table_elements(vm_tbl.size());
                freed += 1;
            }
        }
        for g in local_globs {
            if self.globals.remove_slot(g.index() - 1).is_some() {
                freed += 1;
            }
        }
        for tag in local_tags {
            if self.release_local_tag(tag) {
                freed += 1;
            }
        }
        if self.instances.remove_slot(inst_idx).is_some() {
            freed += 1;
        }

        freed += self.release_imported_dependencies(
            &[inst_handle],
            imp_mems,
            imp_tbls,
            imp_globs,
            imp_fns,
            imp_tags,
            cascade_instances,
            candidate_functions,
        );

        Some(InstanceReclaimOutcome::Reclaimed(freed))
    }

    #[allow(clippy::too_many_arguments)]
    fn release_imported_dependencies(
        &mut self,
        freed_owners: &[InternalStoreHandle<VMInstance>],
        imp_mems: Vec<InternalStoreHandle<VMMemory>>,
        imp_tbls: Vec<InternalStoreHandle<VMTable>>,
        imp_globs: Vec<InternalStoreHandle<VMGlobal>>,
        imp_fns: Vec<InternalStoreHandle<VMFunction>>,
        imp_tags: Vec<InternalStoreHandle<VMTag>>,
        cascade_instances: &mut Vec<InternalStoreHandle<VMInstance>>,
        candidate_functions: &mut Vec<InternalStoreHandle<VMFunction>>,
    ) -> usize {
        let mut freed = 0usize;
        for m in imp_mems {
            let mut freed_standalone = false;
            let mut cascade_owner = None;
            if let Some(s) = self.memories.slot_mut(m) {
                s.importer_count = s.importer_count.saturating_sub(1);
                if s.importer_count == 0 && !s.has_external_handles() {
                    if let Some((owner, _)) = s.owner_instance {
                        if !freed_owners.contains(&owner) {
                            cascade_owner = Some(owner);
                        }
                    } else {
                        freed_standalone = true;
                    }
                }
            }
            if freed_standalone && self.memories.remove_slot(m.index() - 1).is_some() {
                freed += 1;
            }
            if let Some(owner) = cascade_owner
                && !cascade_instances.contains(&owner)
            {
                cascade_instances.push(owner);
            }
        }
        for t in imp_tbls {
            let mut freed_standalone = false;
            let mut cascade_owner = None;
            if let Some(s) = self.tables.slot_mut(t) {
                s.importer_count = s.importer_count.saturating_sub(1);
                if s.importer_count == 0 && !s.has_external_handles() {
                    if let Some((owner, _)) = s.owner_instance {
                        if !freed_owners.contains(&owner) {
                            cascade_owner = Some(owner);
                        }
                    } else {
                        freed_standalone = true;
                    }
                }
            }
            if freed_standalone && let Some(vm_tbl) = self.tables.remove_slot(t.index() - 1) {
                self.unreserve_table_elements(vm_tbl.size());
                freed += 1;
            }
            if let Some(owner) = cascade_owner
                && !cascade_instances.contains(&owner)
            {
                cascade_instances.push(owner);
            }
        }
        for g in imp_globs {
            let mut freed_standalone = false;
            let mut cascade_owner = None;
            if let Some(s) = self.globals.slot_mut(g) {
                s.importer_count = s.importer_count.saturating_sub(1);
                if s.importer_count == 0 && !s.has_external_handles() {
                    if let Some((owner, _)) = s.owner_instance {
                        if !freed_owners.contains(&owner) {
                            cascade_owner = Some(owner);
                        }
                    } else {
                        freed_standalone = true;
                    }
                }
            }
            if freed_standalone && self.globals.remove_slot(g.index() - 1).is_some() {
                freed += 1;
            }
            if let Some(owner) = cascade_owner
                && !cascade_instances.contains(&owner)
            {
                cascade_instances.push(owner);
            }
        }
        for f in imp_fns {
            let mut cascade_owner = None;
            let mut cascade_fn = false;
            if let Some(s) = self.functions.slot_mut(f) {
                s.importer_count = s.importer_count.saturating_sub(1);
                if s.importer_count == 0 && !s.has_external_handles() {
                    if let Some((owner, _)) = s.owner_instance {
                        if !freed_owners.contains(&owner) {
                            cascade_owner = Some(owner);
                        }
                    } else {
                        cascade_fn = true;
                    }
                }
            }
            if let Some(owner) = cascade_owner
                && !cascade_instances.contains(&owner)
            {
                cascade_instances.push(owner);
            }
            if cascade_fn && !candidate_functions.contains(&f) {
                candidate_functions.push(f);
            }
        }
        for tag in imp_tags {
            let mut freed_standalone = false;
            let mut cascade_owner = None;
            if let Some(s) = self.tags.slot_mut(tag) {
                s.importer_count = s.importer_count.saturating_sub(1);
                if s.importer_count == 0 {
                    if let Some((owner, _)) = s.owner_instance {
                        if !freed_owners.contains(&owner) {
                            cascade_owner = Some(owner);
                        }
                    } else if !s.has_external_handles() {
                        freed_standalone = true;
                    }
                }
            }
            if freed_standalone && self.tags.remove_slot(tag.index() - 1).is_some() {
                freed += 1;
            }
            if let Some(owner) = cascade_owner
                && !cascade_instances.contains(&owner)
            {
                cascade_instances.push(owner);
            }
        }

        freed
    }

    /// Checks whether a table, global or exception that remains **live outside
    /// `s_dead`** holds a `VMFuncRef` pointing into `[base, end)`.
    fn any_live_root_holds_funcref_range(
        &mut self,
        s_dead: &[InternalStoreHandle<VMInstance>],
        dead_tbl_imps: &std::collections::HashMap<usize, u32>,
        dead_glob_imps: &std::collections::HashMap<usize, u32>,
        base: usize,
        end: usize,
    ) -> bool {
        if !self.exceptions.is_empty() {
            let live = self.live_exception_slots(|i, slot| {
                slot.live_outside(s_dead, dead_glob_imps.get(&(i + 1)).copied().unwrap_or(0))
            });
            for (marked, slot) in live.into_iter().zip(&mut self.exceptions.slots) {
                if marked
                    && let SlotState::Occupied(exception) = &mut slot.state
                    && exception
                        .references(&self.tags, wasmer_types::Type::FuncRef)
                        .any(|value| (base..end).contains(&value.funcref()))
                {
                    return true;
                }
            }
        }
        for (tbl_idx, tbl_slot) in self.tables.slots.iter().enumerate() {
            let SlotState::Occupied(ref vm_tbl) = tbl_slot.state else {
                continue;
            };
            let one_based = tbl_idx + 1;
            let imps_from_dead = dead_tbl_imps.get(&one_based).copied().unwrap_or(0);
            if !tbl_slot.live_outside(s_dead, imps_from_dead) {
                continue;
            }
            let Ok(raw_slots) = vm_tbl.raw_funcref_slice() else {
                continue;
            };
            for raw in raw_slots {
                // SAFETY: `raw_funcref_slice` verified `vm_tbl.ty().ty() == Type::FuncRef`.
                if let Some(funcref) = unsafe { raw.func_ref } {
                    let addr = funcref.0.as_ptr() as usize;
                    if addr >= base && addr < end {
                        return true;
                    }
                }
            }
        }

        for (glob_idx, glob_slot) in self.globals.slots.iter().enumerate() {
            let SlotState::Occupied(ref vm_glob) = glob_slot.state else {
                continue;
            };
            if vm_glob.ty().ty != wasmer_types::Type::FuncRef {
                continue;
            }
            let one_based = glob_idx + 1;
            let imps_from_dead = dead_glob_imps.get(&one_based).copied().unwrap_or(0);
            if !glob_slot.live_outside(s_dead, imps_from_dead) {
                continue;
            }
            let addr = unsafe { vm_glob.vmglobal().as_ref().val.funcref() };
            if addr >= base && addr < end {
                return true;
            }
        }

        false
    }

    /// Guest catches may never create a host handle. Trace exception
    /// references from host handles and globals before recycling their slots.
    /// An explicit stack handles deep or cyclic graphs without recursion.
    fn live_exception_slots(
        &mut self,
        visible: impl Fn(usize, &ArenaSlot<VMGlobal>) -> bool,
    ) -> Vec<bool> {
        let mut live = vec![false; self.exceptions.capacity_slots()];
        let mut pending = Vec::new();
        for (i, slot) in self.exceptions.slots.iter().enumerate() {
            if let SlotState::Occupied(exception) = &slot.state
                && (slot.has_external_handles() || exception.tag_owner.is_none())
            {
                pending.push(i);
            }
        }
        for (i, slot) in self.globals.slots.iter().enumerate() {
            if let SlotState::Occupied(global) = &slot.state
                && global.ty().ty == wasmer_types::Type::ExceptionRef
                && visible(i, slot)
            {
                // SAFETY: the occupied global holds an initialized exnref.
                // The idle store is exclusively borrowed for this pass.
                let value = unsafe { global.vmglobal().as_ref().val.exnref() };
                if let Some(i) = value.checked_sub(1) {
                    pending.push(i as usize);
                }
            }
        }
        while let Some(i) = pending.pop() {
            let Some(mark) = live.get_mut(i) else {
                continue;
            };
            if std::mem::replace(mark, true) {
                continue;
            }
            if let SlotState::Occupied(exception) = &mut self.exceptions.slots[i].state {
                for value in exception.references(&self.tags, wasmer_types::Type::ExceptionRef) {
                    if let Some(index) = value.exnref().checked_sub(1) {
                        pending.push(index as usize);
                    }
                }
            }
        }
        live
    }

    fn reclaim_exceptions(&mut self) -> usize {
        if self.exceptions.is_empty() {
            return 0;
        }
        let live = self.live_exception_slots(|_, _| true);
        let mut freed = 0;
        for (i, marked) in live.into_iter().enumerate() {
            if !marked && self.exceptions.remove_slot(i).is_some() {
                freed += 1;
            }
        }
        freed
    }

    /// A raw externref in a table, global or exception can outlive its final host
    /// handle. Recheck the same generation until the last root goes away.
    /// Scan the roots once for the batch, after removing dead tables.
    fn reclaim_externs(&mut self) -> usize {
        if self.deferred_externs.is_empty() {
            return 0;
        }
        self.deferred_externs.sort_unstable();
        self.deferred_externs.dedup();
        let mut roots = vec![false; self.extern_objs.capacity_slots() + 1];
        for exception in self.exceptions.iter_mut() {
            for value in exception.references(&self.tags, wasmer_types::Type::ExternRef) {
                if let Some(root) = roots.get_mut(value.externref()) {
                    *root = true;
                }
            }
        }
        for table in self.tables.iter() {
            if table.ty().ty() == wasmer_types::Type::ExternRef {
                for i in 0..table.size() {
                    if let Some(TableElement::ExternRef(Some(ext))) = table.get(i)
                        && let Some(root) = roots.get_mut(ext.0.index())
                    {
                        *root = true;
                    }
                }
            }
        }
        for global in self.globals.iter() {
            if global.ty().ty == wasmer_types::Type::ExternRef {
                // SAFETY: the occupied global has externref type, and
                // collection runs only with exclusive access to an idle store.
                let idx = unsafe { global.vmglobal().as_ref().val.externref() };
                if let Some(root) = roots.get_mut(idx) {
                    *root = true;
                }
            }
        }
        let mut freed = 0;
        self.deferred_externs.retain(|&(index, generation)| {
            let idx = index as usize;
            let Some(slot) = self.extern_objs.slots.get(idx) else {
                return false;
            };
            if !slot.is_occupied() || slot.generation != generation || slot.has_external_handles() {
                return false;
            }
            if roots.get(idx + 1) == Some(&true) {
                return true;
            }
            if self.extern_objs.remove_slot(idx).is_some() {
                freed += 1;
            }
            false
        });
        freed
    }

    /// Grows `table` by `delta` elements, within the room the store has for
    /// table elements.
    ///
    /// Returns the previous size of the table, or `None` if the table or the
    /// store has no room for `delta` more elements.
    pub fn grow_table(
        &mut self,
        table: InternalStoreHandle<VMTable>,
        delta: u32,
        init_value: TableElement,
    ) -> Option<u32> {
        self.reserve_table_elements(delta).ok()?;
        let result = table.get_mut(self).grow(delta, init_value);
        if result.is_none() {
            // The table could not grow: give back what was reserved for it.
            self.table_elements.used -= delta;
        }
        result
    }

    /// Returns a pair of mutable references from two handles.
    ///
    /// Panics if both handles point to the same object.
    pub fn get_2_mut<T: StoreObject>(
        &mut self,
        a: InternalStoreHandle<T>,
        b: InternalStoreHandle<T>,
    ) -> (&mut T, &mut T) {
        assert_ne!(a.index(), b.index());
        // Handles are 1-based, like `InternalStoreHandle::get`.
        let [slot_a, slot_b] = T::list_mut(self)
            .slots
            .get_disjoint_mut([a.index() - 1, b.index() - 1])
            .expect("store handle out of range");
        let val_a = match &mut slot_a.state {
            SlotState::Occupied(v) => v,
            SlotState::Free { .. } => invalid_or_reclaimed_slot(a.index() - 1),
        };
        let val_b = match &mut slot_b.state {
            SlotState::Occupied(v) => v,
            SlotState::Free { .. } => invalid_or_reclaimed_slot(b.index() - 1),
        };
        (val_a, val_b)
    }

    /// Return an immutable iterator over all currently occupied globals.
    pub fn iter_globals(&self) -> StoreArenaIter<'_, VMGlobal> {
        self.globals.iter()
    }

    /// Return a vector of all currently occupied globals converted to `u128`.
    pub fn as_u128_globals(&self) -> Vec<u128> {
        self.iter_globals()
            .map(|v| unsafe { v.vmglobal().as_ref().val.u128() })
            .collect()
    }

    /// Set a global, at slot index `idx`. Will panic if `idx` is out of range or reclaimed.
    /// Safety: the caller should check that the raw value is compatible
    /// with destination `VMGlobal` type.
    pub fn set_global_unchecked(&self, idx: usize, val: u128) {
        unsafe {
            self.globals[idx].vmglobal().as_mut().val = RawValue::from(val);
        }
    }

    /// Captures a memory-safe symbolic snapshot of a `funcref` table across an ordered
    /// slice of owning `VMInstance` handles inside this store (`CHK-03`).
    #[allow(clippy::type_complexity)]
    pub fn snapshot_function_table(
        &self,
        table: InternalStoreHandle<VMTable>,
        instances: &[InternalStoreHandle<VMInstance>],
    ) -> Result<
        (
            u32,
            Box<[(u32, u32)]>,
            Box<[(u32, u32, wasmer_types::FunctionIndex)]>,
        ),
        String,
    > {
        struct LocalFuncrefRange {
            base: usize,
            end: usize,
            ordinal: u32,
            num_imported: u32,
        }

        let vm_table = self
            .tables
            .get_occupied(table)
            .ok_or_else(|| "table handle out of range or reclaimed in StoreObjects".to_string())?;
        let raw_slots = vm_table.raw_funcref_slice()?;
        let table_size = vm_table.size();

        let mut instance_counts = Vec::with_capacity(instances.len());
        let mut local_ranges = Vec::with_capacity(instances.len());
        for (ord_usize, &inst_handle) in instances.iter().enumerate() {
            let ordinal = u32::try_from(ord_usize)
                .map_err(|_| "instance group length exceeds u32".to_string())?;
            let vm_inst = self.instances.get_occupied(inst_handle).ok_or_else(|| {
                format!(
                    "instance handle at ordinal {ordinal} out of range or reclaimed in StoreObjects"
                )
            })?;
            let (num_imported, total_funcs) = vm_inst.function_counts()?;
            instance_counts.push((num_imported, total_funcs));
            let local_slice = vm_inst.local_funcrefs_slice();
            if !local_slice.is_empty() {
                let base = local_slice.as_ptr() as usize;
                let end = base + std::mem::size_of_val(local_slice);
                local_ranges.push(LocalFuncrefRange {
                    base,
                    end,
                    ordinal,
                    num_imported,
                });
            }
        }

        local_ranges.sort_unstable_by_key(|r| (r.base, r.ordinal));
        local_ranges.dedup_by_key(|r| r.base);

        let elem_size = std::mem::size_of::<crate::VMCallerCheckedAnyfunc>();
        let mut imported_lookup: Option<
            std::collections::HashMap<usize, (u32, wasmer_types::FunctionIndex)>,
        > = None;
        let mut entries = Vec::new();

        for (slot_usize, raw_elem) in raw_slots.iter().enumerate() {
            // SAFETY: `vm_table.raw_funcref_slice()` verified `vm_table.ty().ty() == Type::FuncRef`,
            // so every `RawTableElement` union in `raw_slots` holds a valid `Option<VMFuncRef>`.
            let Some(vm_funcref) = (unsafe { raw_elem.func_ref }) else {
                continue;
            };
            let slot_idx = u32::try_from(slot_usize)
                .map_err(|_| "table slot index exceeds u32".to_string())?;
            let ptr = vm_funcref.0.as_ptr() as usize;

            let matched_local = if local_ranges.len() <= 4 {
                local_ranges.iter().find(|r| ptr >= r.base && ptr < r.end)
            } else {
                let pos = local_ranges.partition_point(|r| r.base <= ptr);
                pos.checked_sub(1).and_then(|i| {
                    let r = &local_ranges[i];
                    (ptr < r.end).then_some(r)
                })
            };

            if let Some(r) = matched_local {
                let byte_off = ptr - r.base;
                if byte_off % elem_size == 0 {
                    let local_offset = u32::try_from(byte_off / elem_size)
                        .map_err(|_| "local function index exceeds u32".to_string())?;
                    let func_idx =
                        wasmer_types::FunctionIndex::from_u32(r.num_imported + local_offset);
                    entries.push((slot_idx, r.ordinal, func_idx));
                    continue;
                }
            }

            let map = imported_lookup.get_or_insert_with(|| {
                let mut m = std::collections::HashMap::new();
                for (ord_usize, &inst_handle) in instances.iter().enumerate() {
                    let ordinal = u32::try_from(ord_usize).unwrap_or(u32::MAX);
                    if let Some(vm_inst) = self.instances.get_occupied(inst_handle) {
                        for (imp_idx, imp_ptr) in
                            vm_inst.imported_funcrefs_slice().iter().enumerate()
                        {
                            if let Ok(imp_u32) = u32::try_from(imp_idx) {
                                m.entry(imp_ptr.as_ptr() as usize).or_insert((
                                    ordinal,
                                    wasmer_types::FunctionIndex::from_u32(imp_u32),
                                ));
                            }
                        }
                    }
                }
                m
            });

            if let Some(&(ord, func_idx)) = map.get(&ptr) {
                entries.push((slot_idx, ord, func_idx));
            } else {
                return Err(format!(
                    "table slot {slot_idx} holds an external FuncRef not owned or imported by any provided Instance"
                ));
            }
        }

        Ok((
            table_size,
            instance_counts.into_boxed_slice(),
            entries.into_boxed_slice(),
        ))
    }

    /// Atomically validates and restores a symbolic `funcref` table snapshot onto `table`,
    /// resolving every `(instance_ordinal, FunctionIndex)` against `instances` inside this store
    /// and resizing or truncating `table` to `target_table_size` (`CHK-03`).
    pub fn restore_function_table<I>(
        &mut self,
        table: InternalStoreHandle<VMTable>,
        instances: &[InternalStoreHandle<VMInstance>],
        target_table_size: u32,
        expected_instance_counts: &[(u32, u32)],
        entries: I,
    ) -> Result<(), String>
    where
        I: IntoIterator<Item = (u32, u32, wasmer_types::FunctionIndex)> + Clone,
    {
        let Some(vm_table) = self.tables.get_occupied(table) else {
            return Err("table handle out of range or reclaimed in StoreObjects".to_string());
        };
        if vm_table.ty().ty() != wasmer_types::Type::FuncRef {
            return Err(format!(
                "function table restore requires a funcref table, found {}",
                vm_table.ty().ty()
            ));
        }
        if vm_table.style().is_readonly() {
            return Err("cannot restore into a readonly fixed funcref table".to_string());
        }
        let min_size = vm_table.ty().minimum();
        if target_table_size < min_size {
            return Err(format!(
                "snapshot table size ({target_table_size}) is smaller than target table minimum ({min_size})"
            ));
        }
        if let Some(max_size) = vm_table.ty().maximum()
            && target_table_size > max_size
        {
            return Err(format!(
                "snapshot table size ({target_table_size}) exceeds target table maximum ({max_size})"
            ));
        }
        let old_size = vm_table.size();
        if target_table_size > old_size {
            let grow_delta = target_table_size - old_size;
            let room = self.table_elements_room();
            if grow_delta > room {
                return Err(format!(
                    "Table elements ({grow_delta}) exceed the room left in the store ({room})"
                ));
            }
        }

        if instances.len() != expected_instance_counts.len() {
            return Err(format!(
                "instance group length mismatch: provided {}, snapshot expected {}",
                instances.len(),
                expected_instance_counts.len()
            ));
        }
        for (ord_usize, (&inst_handle, &(exp_imported, exp_total))) in instances
            .iter()
            .zip(expected_instance_counts.iter())
            .enumerate()
        {
            let Some(vm_inst) = self.instances.get_occupied(inst_handle) else {
                return Err(format!(
                    "instance handle at ordinal {ord_usize} out of range or reclaimed in StoreObjects"
                ));
            };
            let (act_imported, act_total) = vm_inst.function_counts()?;
            if act_imported != exp_imported || act_total != exp_total {
                return Err(format!(
                    "instance ordinal {ord_usize} function count mismatch: instance has ({act_imported} imported, {act_total} total), snapshot expected ({exp_imported} imported, {exp_total} total)"
                ));
            }
        }

        // Pass 1: validate every slot and symbolic target before mutating any state.
        let mut prev_slot: Option<u32> = None;
        for (slot_idx, inst_ord, func_idx) in entries.clone() {
            if slot_idx >= target_table_size {
                return Err(format!(
                    "snapshot table slot {slot_idx} out of bounds for table size {target_table_size}"
                ));
            }
            if let Some(prev) = prev_slot
                && slot_idx <= prev
            {
                return Err(format!(
                    "snapshot table slots must be strictly ascending: {slot_idx} after {prev}"
                ));
            }
            prev_slot = Some(slot_idx);
            let Ok(ord_usize) = usize::try_from(inst_ord) else {
                return Err("instance ordinal exceeds usize".to_string());
            };
            let Some(&(_, exp_total)) = expected_instance_counts.get(ord_usize) else {
                return Err(format!(
                    "snapshot entry at slot {slot_idx} references out-of-bounds instance ordinal {inst_ord}"
                ));
            };
            if func_idx.as_u32() >= exp_total {
                return Err(format!(
                    "snapshot entry at slot {slot_idx} references out-of-bounds function index {} on instance ordinal {inst_ord} (total {exp_total})",
                    func_idx.as_u32()
                ));
            }
        }

        // Pass 2: split-borrow `self.instances`, `self.tables`, and `self.table_elements`
        // to resize/truncate, clear, and write resolved target `VMFuncRef`s with zero temporary allocations.
        let instances_storage = &self.instances;
        let vm_table_mut = self
            .tables
            .get_occupied_mut(table)
            .ok_or_else(|| "table handle out of range or reclaimed in StoreObjects".to_string())?;
        let (raw_slots, fixed_cache) = vm_table_mut.reset_funcrefs_for_restore(target_table_size)?;
        if target_table_size > old_size {
            self.table_elements.used += target_table_size - old_size;
        } else if target_table_size < old_size {
            self.table_elements.used = self
                .table_elements
                .used
                .saturating_sub(old_size - target_table_size);
        }

        for (slot_idx, inst_ord, func_idx) in entries {
            let inst_handle = instances[inst_ord as usize];
            let Some(vm_inst) = instances_storage.get_occupied(inst_handle) else {
                return Err(format!(
                    "instance ordinal {inst_ord} missing during table restore"
                ));
            };
            let Some(funcref) = vm_inst.checked_func_ref(func_idx) else {
                return Err(format!(
                    "failed to resolve function {} on instance ordinal {inst_ord}",
                    func_idx.as_u32()
                ));
            };
            let slot_usize = slot_idx as usize;
            raw_slots[slot_usize] = crate::table::RawTableElement {
                func_ref: Some(funcref),
            };
            if let Some(base) = fixed_cache {
                // SAFETY: `slot_usize < target_table_size` was validated in Pass 1 and
                // `base` points to `target_table_size` inline `VMCallerCheckedAnyfunc` records.
                unsafe {
                    *base.as_ptr().add(slot_usize) =
                        crate::table::anyfunc_from_funcref(Some(funcref));
                }
            }
        }
        self.notify_funcref_table_mutated();

        Ok(())
    }

    /// Atomically snapshots an ordered dynamic-linking group of unique `VMInstance`s
    /// (`[main, side_1, ..., side_k]`) together with zero or more shared `funcref` `VMTable`s (`CHK-04`).
    #[allow(clippy::type_complexity)]
    pub fn snapshot_instance_group(
        &self,
        instances: &[InternalStoreHandle<VMInstance>],
        tables: &[InternalStoreHandle<VMTable>],
    ) -> Result<
        (
            Box<[(u32, u32)]>,
            Box<[(u32, Box<[(u32, wasmer_types::Type, u128)]>)]>,
            Box<
                [(
                    u32,
                    Box<[(u32, u32)]>,
                    Box<[(u32, u32, wasmer_types::FunctionIndex)]>,
                )],
            >,
        ),
        String,
    > {
        if instances.is_empty() {
            return Err("instance group must contain at least one Instance".to_string());
        }
        for i in 0..instances.len() {
            for j in (i + 1)..instances.len() {
                if instances[i] == instances[j] {
                    return Err(format!(
                        "duplicate Instance handle in group at ordinals {i} and {j}"
                    ));
                }
            }
        }
        for i in 0..tables.len() {
            for j in (i + 1)..tables.len() {
                if tables[i] == tables[j] {
                    return Err(format!(
                        "duplicate Table handle in group at ordinals {i} and {j}"
                    ));
                }
            }
        }

        let mut func_counts = Vec::with_capacity(instances.len());
        let mut globals_snaps = Vec::with_capacity(instances.len());
        for (ord, &inst_handle) in instances.iter().enumerate() {
            let vm_inst = self.instances.get_occupied(inst_handle).ok_or_else(|| {
                format!("instance handle at ordinal {ord} out of range or reclaimed in StoreObjects")
            })?;
            func_counts.push(vm_inst.function_counts()?);
            let g_snap = vm_inst
                .snapshot_mutable_globals()
                .map_err(|e| format!("instance ordinal {ord}: {e}"))?;
            globals_snaps.push(g_snap);
        }

        let mut table_snaps = Vec::with_capacity(tables.len());
        for (t_ord, &tbl_handle) in tables.iter().enumerate() {
            let t_snap = self
                .snapshot_function_table(tbl_handle, instances)
                .map_err(|e| format!("table ordinal {t_ord}: {e}"))?;
            table_snaps.push(t_snap);
        }

        Ok((
            func_counts.into_boxed_slice(),
            globals_snaps.into_boxed_slice(),
            table_snaps.into_boxed_slice(),
        ))
    }

    /// Atomically validates across ALL instances and tables in Pass 1 and restores all
    /// mutable globals and symbolic `funcref` tables in Pass 2 (`CHK-04`).
    #[allow(clippy::too_many_arguments, clippy::type_complexity)]
    pub fn restore_instance_group<'a, TblIter, EntryIter>(
        &mut self,
        instances: &[InternalStoreHandle<VMInstance>],
        tables: &[InternalStoreHandle<VMTable>],
        expected_instance_counts: &[(u32, u32)],
        instance_globals: &[(u32, &'a [(u32, wasmer_types::Type, u128)])],
        table_snapshots: TblIter,
    ) -> Result<(), String>
    where
        TblIter: IntoIterator<Item = (u32, &'a [(u32, u32)], EntryIter)> + Clone,
        EntryIter: IntoIterator<Item = (u32, u32, wasmer_types::FunctionIndex)> + Clone,
    {
        if instances.is_empty() {
            return Err("instance group must contain at least one Instance".to_string());
        }
        if instances.len() != expected_instance_counts.len()
            || instances.len() != instance_globals.len()
        {
            return Err(format!(
                "instance group length mismatch: provided {}, snapshot expected {}",
                instances.len(),
                expected_instance_counts.len()
            ));
        }
        for i in 0..instances.len() {
            for j in (i + 1)..instances.len() {
                if instances[i] == instances[j] {
                    return Err(format!(
                        "duplicate Instance handle in group at ordinals {i} and {j}"
                    ));
                }
            }
        }
        for i in 0..tables.len() {
            for j in (i + 1)..tables.len() {
                if tables[i] == tables[j] {
                    return Err(format!(
                        "duplicate Table handle in group at ordinals {i} and {j}"
                    ));
                }
            }
        }

        // Global Pass 1A: validate every Instance's function counts and mutable globals schema.
        for (ord, &inst_handle) in instances.iter().enumerate() {
            let Some(vm_inst) = self.instances.get_occupied(inst_handle) else {
                return Err(format!(
                    "instance handle at ordinal {ord} out of range or reclaimed in StoreObjects"
                ));
            };
            let (act_imported, act_total) = vm_inst.function_counts()?;
            let (exp_imported, exp_total) = expected_instance_counts[ord];
            if act_imported != exp_imported || act_total != exp_total {
                return Err(format!(
                    "instance ordinal {ord} function count mismatch: instance has ({act_imported} imported, {act_total} total), snapshot expected ({exp_imported} imported, {exp_total} total)"
                ));
            }
            let (exp_total_globals, glob_entries) = instance_globals[ord];
            vm_inst
                .validate_mutable_globals_restore(exp_total_globals, glob_entries)
                .map_err(|e| format!("instance ordinal {ord}: {e}"))?;
        }

        // Global Pass 1B: validate every Table's type, bounds, entries, and aggregate Store budget.
        let mut snap_table_count = 0usize;
        let mut net_used = i64::from(self.table_elements.used);
        let mut tbl_iter_check = table_snapshots.clone().into_iter();
        for (t_ord, &tbl_handle) in tables.iter().enumerate() {
            let Some((target_table_size, tbl_inst_counts, entries)) = tbl_iter_check.next() else {
                return Err(format!(
                    "table count mismatch: provided {}, snapshot expected {snap_table_count}",
                    tables.len()
                ));
            };
            snap_table_count += 1;

            if tbl_inst_counts != expected_instance_counts {
                return Err(format!(
                    "table ordinal {t_ord} instance function counts do not match group snapshot"
                ));
            }
            let Some(vm_table) = self.tables.get_occupied(tbl_handle) else {
                return Err(format!(
                    "table handle at ordinal {t_ord} out of range or reclaimed in StoreObjects"
                ));
            };
            if vm_table.ty().ty() != wasmer_types::Type::FuncRef {
                return Err(format!(
                    "table ordinal {t_ord}: restore requires a funcref table, found {}",
                    vm_table.ty().ty()
                ));
            }
            if vm_table.style().is_readonly() {
                return Err(format!(
                    "table ordinal {t_ord}: cannot restore into a readonly fixed funcref table"
                ));
            }
            let min_size = vm_table.ty().minimum();
            if target_table_size < min_size {
                return Err(format!(
                    "table ordinal {t_ord}: snapshot table size ({target_table_size}) is smaller than target table minimum ({min_size})"
                ));
            }
            if let Some(max_size) = vm_table.ty().maximum()
                && target_table_size > max_size
            {
                return Err(format!(
                    "table ordinal {t_ord}: snapshot table size ({target_table_size}) exceeds target table maximum ({max_size})"
                ));
            }

            let mut prev_slot: Option<u32> = None;
            for (slot_idx, inst_ord, func_idx) in entries {
                if slot_idx >= target_table_size {
                    return Err(format!(
                        "table ordinal {t_ord}: snapshot slot {slot_idx} out of bounds for table size {target_table_size}"
                    ));
                }
                if let Some(prev) = prev_slot
                    && slot_idx <= prev
                {
                    return Err(format!(
                        "table ordinal {t_ord}: snapshot slots must be strictly ascending: {slot_idx} after {prev}"
                    ));
                }
                prev_slot = Some(slot_idx);
                let Ok(ord_usize) = usize::try_from(inst_ord) else {
                    return Err(format!(
                        "table ordinal {t_ord}: instance ordinal exceeds usize"
                    ));
                };
                let Some(&(_, exp_total)) = expected_instance_counts.get(ord_usize) else {
                    return Err(format!(
                        "table ordinal {t_ord}: slot {slot_idx} references out-of-bounds instance ordinal {inst_ord}"
                    ));
                };
                if func_idx.as_u32() >= exp_total {
                    return Err(format!(
                        "table ordinal {t_ord}: slot {slot_idx} references out-of-bounds function index {} on instance ordinal {inst_ord} (total {exp_total})",
                        func_idx.as_u32()
                    ));
                }
            }

            net_used += i64::from(target_table_size) - i64::from(vm_table.size());
        }
        let extra = tbl_iter_check.count();
        if extra > 0 {
            return Err(format!(
                "table count mismatch: provided {}, snapshot expected {}",
                tables.len(),
                snap_table_count + extra
            ));
        }

        if net_used > i64::from(self.table_elements.max) {
            let needed = net_used - i64::from(self.table_elements.used);
            let room = self.table_elements_room();
            return Err(format!(
                "Table elements ({needed}) exceed the room left in the store ({room})"
            ));
        }

        // Global Pass 2: all instances and all tables passed validation; commit atomically!
        for (ord, &inst_handle) in instances.iter().enumerate() {
            if let Some(vm_inst) = self.instances.get_occupied_mut(inst_handle) {
                vm_inst.apply_mutable_globals_restore_unchecked(instance_globals[ord].1);
            }
        }

        let instances_storage = &self.instances;
        let tables_storage = &mut self.tables;
        for (&tbl_handle, (target_table_size, _, entries)) in tables.iter().zip(table_snapshots) {
            let Some(vm_table_mut) = tables_storage.get_occupied_mut(tbl_handle) else {
                return Err("table missing during group restore".to_string());
            };
            let (raw_slots, fixed_cache) =
                vm_table_mut.reset_funcrefs_for_restore(target_table_size)?;
            for (slot_idx, inst_ord, func_idx) in entries {
                let inst_handle = instances[inst_ord as usize];
                let Some(vm_inst) = instances_storage.get_occupied(inst_handle) else {
                    return Err(format!(
                        "instance ordinal {inst_ord} missing during group restore"
                    ));
                };
                let Some(funcref) = vm_inst.checked_func_ref(func_idx) else {
                    return Err(format!(
                        "failed to resolve function {} on instance ordinal {inst_ord}",
                        func_idx.as_u32()
                    ));
                };
                let slot_usize = slot_idx as usize;
                raw_slots[slot_usize] = crate::table::RawTableElement {
                    func_ref: Some(funcref),
                };
                if let Some(base) = fixed_cache {
                    // SAFETY: `slot_usize < target_table_size` was validated in Pass 1B and
                    // `base` points to `target_table_size` inline `VMCallerCheckedAnyfunc` records.
                    unsafe {
                        *base.as_ptr().add(slot_usize) =
                            crate::table::anyfunc_from_funcref(Some(funcref));
                    }
                }
            }
        }
        self.table_elements.used = if net_used <= 0 {
            0
        } else {
            u32::try_from(net_used).unwrap_or(self.table_elements.max)
        };
        self.notify_funcref_table_mutated();

        Ok(())
    }
}

enum InstanceReclaimOutcome {
    Reclaimed(usize),
    DeferredByFuncref,
    StillLive,
}

enum FunctionReclaimOutcome {
    Reclaimed,
    DeferredByFuncref,
    StillLive,
}

/// Handle to an object managed by a context.
///
/// Tracks the owning [`StoreId`], the 1-based [`InternalStoreHandle`], the slot's
/// `generation` counter (for ABA protection), and an atomic external reference lease
/// so unreachable slots can be safely recycled when all handles drop.
pub struct StoreHandle<T> {
    id: StoreId,
    internal: InternalStoreHandle<T>,
    generation: u32,
    lease: Option<Arc<SlotLease>>,
}

#[cfg(feature = "artifact-size")]
impl<T> loupe::MemoryUsage for StoreHandle<T> {
    fn size_of_val(&self, _tracker: &mut dyn loupe::MemoryUsageTracker) -> usize {
        std::mem::size_of_val(self)
    }
}

impl<T> Clone for StoreHandle<T> {
    fn clone(&self) -> Self {
        if let Some(ref lease) = self.lease {
            lease.ext_refs.fetch_add(1, Ordering::Relaxed);
        }
        Self {
            id: self.id,
            internal: self.internal,
            generation: self.generation,
            lease: self.lease.clone(),
        }
    }
}

impl<T> Drop for StoreHandle<T> {
    fn drop(&mut self) {
        if let Some(ref lease) = self.lease
            && lease.ext_refs.fetch_sub(1, Ordering::AcqRel) == 1
            && !lease.drop_pending.swap(true, Ordering::AcqRel)
        {
            lease
                .tracker
                .enqueue_zero_ext_ref(lease.kind, lease.slot_idx, lease.generation);
        }
    }
}

impl<T> std::hash::Hash for StoreHandle<T> {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.id.hash(state);
        self.internal.idx.hash(state);
        self.generation.hash(state);
    }
}

impl<T: StoreObject> fmt::Debug for StoreHandle<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StoreHandle")
            .field("id", &self.id)
            .field("internal", &self.internal.index())
            .field("generation", &self.generation)
            .finish()
    }
}

impl<T: StoreObject> PartialEq for StoreHandle<T> {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
            && self.internal == other.internal
            && self.generation == other.generation
    }
}

impl<T: StoreObject> Eq for StoreHandle<T> {}

/// The panic of a [`StoreHandle`] used with another store's objects. Out of
/// line, and given the ids by value: an `assert_eq!` in place would take their
/// addresses, which keeps whatever holds the handle in memory on every lookup.
#[cold]
#[inline(never)]
#[track_caller]
fn wrong_context(handle: StoreId, ctx: StoreId) -> ! {
    panic!(
        "object used with the wrong context: the handle is of {handle:?}, the objects are {ctx:?}"
    )
}

impl<T> StoreHandle<T> {
    /// Marks on the handle's lease that its raw index or pointer was passed into Wasm
    /// (`externref` / `exnref`).
    #[inline]
    pub fn mark_escaped_to_wasm_untyped(&self) {
        if let Some(ref lease) = self.lease {
            lease.escaped_to_wasm.store(true, Ordering::Release);
        }
    }

    /// Generation counter recorded when this handle was created (`0` only for legacy untracked handles).
    #[inline]
    pub fn generation(&self) -> u32 {
        self.generation
    }
}

impl<T: StoreObject> StoreHandle<T> {
    /// Moves the given object into a context and returns a tracked handle to it.
    pub fn new(ctx: &mut StoreObjects, val: T) -> Self {
        ctx.reclaim_pending_if_idle();
        let id = ctx.id;
        let (internal, generation) = T::list_mut(ctx).insert(val);
        T::on_inserted(ctx, internal, generation);
        let (_, lease) = T::list(ctx).retain_lease(T::KIND, internal, &ctx.tracker);
        Self {
            id,
            internal,
            generation,
            lease,
        }
    }

    /// Constructs a refcount-tracked [`StoreHandle`] for an existing [`InternalStoreHandle`]
    /// inside `ctx` (such as an exported `Memory`, `Table`, `Global`, `Function`, or `Tag`).
    pub fn retain_internal(ctx: &StoreObjects, internal: InternalStoreHandle<T>) -> Self {
        let (generation, lease) = T::list(ctx).retain_lease(T::KIND, internal, &ctx.tracker);
        Self {
            id: ctx.id,
            internal,
            generation,
            lease,
        }
    }

    /// Returns a reference to the object that this handle points to.
    #[inline]
    pub fn get<'a>(&self, ctx: &'a StoreObjects) -> &'a T {
        if self.id != ctx.id {
            wrong_context(self.id, ctx.id);
        }
        T::list(ctx).get_checked(self.internal, self.generation)
    }

    /// Returns a mutable reference to the object that this handle points to.
    #[inline]
    pub fn get_mut<'a>(&self, ctx: &'a mut StoreObjects) -> &'a mut T {
        if self.id != ctx.id {
            wrong_context(self.id, ctx.id);
        }
        T::list_mut(ctx).get_mut_checked(self.internal, self.generation)
    }

    /// Returns the internal handle contained within this handle.
    pub fn internal_handle(&self) -> InternalStoreHandle<T> {
        self.internal
    }

    /// Returns the ID of the context associated with the handle.
    pub fn store_id(&self) -> StoreId {
        self.id
    }

    /// Overrides the store id with a new ID.
    pub fn set_store_id(&mut self, id: StoreId) {
        self.id = id;
    }

    /// Constructs an untracked `StoreHandle` from a `StoreId` and an `InternalStoreHandle`.
    ///
    /// Prefer [`Self::retain_internal`] whenever `&StoreObjects` is available so external
    /// reference lifetimes and slot generations are tracked automatically.
    ///
    /// # Safety
    /// Handling `InternalStoreHandle` values is unsafe because they do not track context ID
    /// or retain a live slot lease.
    pub unsafe fn from_internal(id: StoreId, internal: InternalStoreHandle<T>) -> Self {
        Self {
            id,
            internal,
            generation: 0,
            lease: None,
        }
    }
}

/// Internal handle to an object owned by the current context.
///
/// Unlike `StoreHandle` this does not track the context ID: it is only
/// intended to be used within objects already owned by a context.
#[repr(transparent)]
pub struct InternalStoreHandle<T> {
    // Use a NonZero here to reduce the size of Option<InternalStoreHandle>.
    idx: NonZeroUsize,
    marker: PhantomData<fn() -> T>,
}

#[cfg(feature = "artifact-size")]
impl<T> loupe::MemoryUsage for InternalStoreHandle<T> {
    fn size_of_val(&self, _tracker: &mut dyn loupe::MemoryUsageTracker) -> usize {
        std::mem::size_of_val(self)
    }
}

impl<T> Clone for InternalStoreHandle<T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T> Copy for InternalStoreHandle<T> {}

impl<T> fmt::Debug for InternalStoreHandle<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InternalStoreHandle")
            .field("idx", &self.idx)
            .finish()
    }
}
impl<T> PartialEq for InternalStoreHandle<T> {
    fn eq(&self, other: &Self) -> bool {
        self.idx == other.idx
    }
}
impl<T> Eq for InternalStoreHandle<T> {}

impl<T> InternalStoreHandle<T> {
    #[inline]
    pub(crate) fn index(&self) -> usize {
        self.idx.get()
    }

    #[inline]
    pub(crate) fn from_index(idx: usize) -> Option<Self> {
        NonZeroUsize::new(idx).map(|idx| Self {
            idx,
            marker: PhantomData,
        })
    }
}

impl<T: StoreObject> InternalStoreHandle<T> {
    /// Moves the given object into a context and returns an internal handle to it.
    pub fn new(ctx: &mut StoreObjects, val: T) -> Self {
        let (handle, generation) = T::list_mut(ctx).insert(val);
        T::on_inserted(ctx, handle, generation);
        handle
    }

    /// Returns a reference to the object that this handle points to.
    #[inline]
    pub fn get<'a>(&self, ctx: &'a StoreObjects) -> &'a T {
        T::list(ctx).get_checked(*self, 0)
    }

    /// Returns a mutable reference to the object that this handle points to.
    #[inline]
    pub fn get_mut<'a>(&self, ctx: &'a mut StoreObjects) -> &'a mut T {
        T::list_mut(ctx).get_mut_checked(*self, 0)
    }
}

/// Data used by the generated code is generally located inline within the
/// `VMContext` for items defined in an instance. Host-defined objects are
/// allocated separately and owned directly by the context.
pub enum MaybeInstanceOwned<T> {
    /// The data is owned here.
    Host(Box<UnsafeCell<T>>),

    /// The data is stored inline in the `VMContext` of an instance.
    Instance(NonNull<T>),
}

impl<T> MaybeInstanceOwned<T> {
    /// Returns underlying pointer to the VM data.
    pub fn as_ptr(&self) -> NonNull<T> {
        match self {
            Self::Host(p) => unsafe { NonNull::new_unchecked(p.get()) },
            Self::Instance(p) => *p,
        }
    }
}

impl<T> std::fmt::Debug for MaybeInstanceOwned<T>
where
    T: std::fmt::Debug,
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Host(p) => {
                write!(f, "host(")?;
                p.as_ref().fmt(f)?;
                write!(f, ")")
            }
            Self::Instance(p) => {
                write!(f, "instance(")?;
                unsafe { p.as_ref().fmt(f)? };
                write!(f, ")")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[should_panic(expected = "object used with the wrong context")]
    fn a_handle_used_with_other_objects_panics() {
        let mut ours = StoreObjects::default();
        let theirs = StoreObjects::default();
        let handle = StoreHandle::new(&mut ours, VMFunctionEnvironment::new(1u8));
        handle.get(&theirs);
    }

    #[test]
    fn dropped_handles_queue_once_per_slot_until_collection() {
        let mut objects = StoreObjects::default();
        let first = StoreHandle::new(&mut objects, VMFunctionEnvironment::new(10u32));
        let second = StoreHandle::new(&mut objects, VMFunctionEnvironment::new(20u32));
        let a = first.internal_handle();
        let b = second.internal_handle();
        drop((first, second));
        for _ in 0..1024 {
            drop(StoreHandle::retain_internal(&objects, a));
            drop(StoreHandle::retain_internal(&objects, b));
        }
        assert_eq!(objects.tracker.pending.lock().len(), 2);
        // A revived slot must survive the pending notification and queue a
        // fresh one once its final external handle is released again.
        let held = StoreHandle::retain_internal(&objects, a);
        assert_eq!(objects.reclaim_unused(), 1);
        assert!(objects.function_environments.get_occupied(a).is_some());
        assert!(objects.function_environments.get_occupied(b).is_none());
        assert!(objects.tracker.pending.lock().is_empty());
        drop(held);
        assert_eq!(objects.tracker.pending.lock().len(), 1);
        assert_eq!(objects.reclaim_unused(), 1);
        assert!(objects.function_environments.is_empty());
    }

    #[test]
    fn arena_reclaims_dropped_handles_and_increments_generations() {
        let mut objects = StoreObjects::default();
        let h1 = StoreHandle::new(&mut objects, VMFunctionEnvironment::new(10u32));
        let idx1 = h1.internal_handle();
        let gen1 = h1.generation();
        assert_eq!(gen1, 1);
        assert_eq!(objects.stats().live_function_environments, 1);
        assert_eq!(objects.stats().capacity_function_environments, 1);

        // Forge an untracked copy with gen1 to verify ABA detection after slot reuse.
        let stale = StoreHandle {
            id: objects.id(),
            internal: idx1,
            generation: gen1,
            lease: None,
        };

        drop(h1);
        // Next top-level allocation reclaims slot 0 and reuses it at generation 2!
        let h2 = StoreHandle::new(&mut objects, VMFunctionEnvironment::new(99u64));
        assert_eq!(h2.internal_handle(), idx1);
        assert_eq!(h2.generation(), 2);
        assert_eq!(objects.stats().live_function_environments, 1);
        assert_eq!(objects.stats().capacity_function_environments, 1);
        assert_eq!(h2.get(&objects).downcast_ref::<u64>(), Some(&99));

        // Stale handle with generation 1 must panic rather than silently aliasing h2!
        let aba_attempt =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| stale.get(&objects)));
        assert!(aba_attempt.is_err());
    }
}

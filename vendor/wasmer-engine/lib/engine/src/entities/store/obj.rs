use wasmer_types::StoreId;

use crate::{BackendStore, macros::backend::match_rt};

/// Snapshot of live vs. high-water slot capacity and aggregate table-element usage in a [`crate::Store`].
#[cfg(feature = "sys")]
pub use wasmer_vm::StoreObjectStats;

/// Snapshot of live vs. high-water slot capacity and aggregate table-element usage in a [`crate::Store`].
#[cfg(not(feature = "sys"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct StoreObjectStats {
    /// Number of currently occupied instance slots.
    pub live_instances: usize,
    /// Total allocated slot capacity in the instance arena.
    pub capacity_instances: usize,
    /// Number of currently occupied memory slots.
    pub live_memories: usize,
    /// Total allocated slot capacity in the memory arena.
    pub capacity_memories: usize,
    /// Number of currently occupied table slots.
    pub live_tables: usize,
    /// Total allocated slot capacity in the table arena.
    pub capacity_tables: usize,
    /// Number of currently occupied global slots.
    pub live_globals: usize,
    /// Total allocated slot capacity in the global arena.
    pub capacity_globals: usize,
    /// Number of currently occupied function slots.
    pub live_functions: usize,
    /// Total allocated slot capacity in the function arena.
    pub capacity_functions: usize,
    /// Number of currently occupied tag slots.
    pub live_tags: usize,
    /// Total allocated slot capacity in the tag arena.
    pub capacity_tags: usize,
    /// Number of currently occupied function-environment slots.
    pub live_function_environments: usize,
    /// Total allocated slot capacity in the function-environment arena.
    pub capacity_function_environments: usize,
    /// Number of currently occupied externref slots.
    pub live_extern_objs: usize,
    /// Total allocated slot capacity in the externref arena.
    pub capacity_extern_objs: usize,
    /// Number of currently occupied exception slots.
    pub live_exceptions: usize,
    /// Total allocated slot capacity in the exception arena.
    pub capacity_exceptions: usize,
    /// Aggregate table elements currently charged across all live tables in the store.
    pub table_elements_used: u32,
    /// Maximum aggregate table elements allowed across all live tables in the store.
    pub table_elements_max: u32,
}

/// Set of objects managed by a context.
#[derive(Debug)]
pub enum StoreObjects {
    #[cfg(feature = "sys")]
    /// Store objects for the `sys` runtime.
    Sys(crate::backend::sys::store::StoreObjects),

    #[cfg(feature = "v8")]
    /// Store objects for the `v8` runtime.
    V8(crate::backend::v8::store::StoreObjects),

    #[cfg(feature = "js")]
    /// Store objects for the `js` runtime.
    Js(crate::backend::js::store::StoreObjects),
}

impl StoreObjects {
    /// Checks whether two handles are of the same store. Stores of different
    /// backends are never the same.
    #[inline]
    pub fn same(a: &Self, b: &Self) -> bool {
        match (a, b) {
            #[cfg(feature = "sys")]
            (Self::Sys(a), Self::Sys(b)) => a.id() == b.id(),
            #[cfg(feature = "v8")]
            (Self::V8(a), Self::V8(b)) => a.id() == b.id(),
            #[cfg(feature = "js")]
            (Self::Js(a), Self::Js(b)) => a.id() == b.id(),
            _ => false,
        }
    }

    /// Returns the ID of this store
    #[inline]
    pub fn id(&self) -> StoreId {
        match_rt!(on self => s {
            s.id()
        })
    }

    #[inline]
    pub(crate) fn from_store_ref(store: &BackendStore) -> Self {
        match store {
            #[cfg(feature = "sys")]
            BackendStore::Sys(store) => {
                use crate::backend::sys::entities::engine::NativeEngineExt;
                let mut objects = crate::backend::sys::store::StoreObjects::default();
                // All the tables of the store, local, imported or of the host,
                // share one limit on how many elements they hold.
                objects.set_max_table_elements(store.engine().tunables().max_table_elements());
                Self::Sys(objects)
            }
            #[cfg(feature = "v8")]
            BackendStore::V8(_) => Self::V8(Default::default()),
            #[cfg(feature = "js")]
            BackendStore::Js(_) => Self::Js(Default::default()),
        }
    }

    /// Return a vector of all globals and converted to u128
    #[inline]
    pub fn as_u128_globals(&self) -> Vec<u128> {
        match_rt!(on self => s {
            s.as_u128_globals()
        })
    }

    /// Set a global, at index idx. Will panic if idx is out of range
    /// Safety: the caller should check that the raw value is compatible
    /// with destination VMGlobal type
    #[inline]
    pub fn set_global_unchecked(&self, idx: usize, val: u128) {
        match_rt!(on self => s {
            s.set_global_unchecked(idx, val)
        })
    }

    /// Sets the maximum total number of table elements allowed across all tables of this store.
    #[inline]
    pub fn set_max_table_elements(&mut self, max: u32) {
        #[allow(unreachable_patterns)]
        match self {
            #[cfg(feature = "sys")]
            Self::Sys(s) => s.set_max_table_elements(max),
            _ => {
                let _ = max;
            }
        }
    }

    /// Maximum total number of table elements allowed across all tables of this store.
    #[inline]
    pub fn max_table_elements(&self) -> u32 {
        #[allow(unreachable_patterns)]
        match self {
            #[cfg(feature = "sys")]
            Self::Sys(s) => s.max_table_elements(),
            _ => u32::MAX,
        }
    }

    /// Total number of table elements currently charged across all live tables of this store.
    #[inline]
    pub fn table_elements_used(&self) -> u32 {
        #[allow(unreachable_patterns)]
        match self {
            #[cfg(feature = "sys")]
            Self::Sys(s) => s.table_elements_used(),
            _ => 0,
        }
    }

    /// Remaining room in this store's aggregate table-element budget.
    #[inline]
    pub fn table_elements_room(&self) -> u32 {
        #[allow(unreachable_patterns)]
        match self {
            #[cfg(feature = "sys")]
            Self::Sys(s) => s.table_elements_room(),
            _ => u32::MAX,
        }
    }

    /// Reclaims unreachable object slots onto generational freelists and credits dropped tables
    /// back to the store's table-element budget. Returns the number of arena slots freed.
    #[inline]
    pub fn reclaim_unused(&mut self) -> usize {
        #[allow(unreachable_patterns)]
        match self {
            #[cfg(feature = "sys")]
            Self::Sys(s) => s.reclaim_unused(),
            _ => 0,
        }
    }

    /// Returns a live vs. capacity telemetry snapshot across all store object arenas.
    #[inline]
    pub fn stats(&self) -> StoreObjectStats {
        #[allow(unreachable_patterns)]
        match self {
            #[cfg(feature = "sys")]
            Self::Sys(s) => s.stats(),
            _ => StoreObjectStats::default(),
        }
    }

    /// Configures the deterministic fuel budget on this store (`sys` backend).
    #[inline]
    pub fn set_fuel(&mut self, fuel: u64) {
        #[allow(unreachable_patterns)]
        match self {
            #[cfg(feature = "sys")]
            Self::Sys(s) => s.set_fuel(fuel),
            _ => {
                let _ = fuel;
            }
        }
    }

    /// Remaining deterministic fuel units on this store (`0` once exhausted).
    #[inline]
    pub fn remaining_fuel(&self) -> u64 {
        #[allow(unreachable_patterns)]
        match self {
            #[cfg(feature = "sys")]
            Self::Sys(s) => s.remaining_fuel(),
            _ => 0,
        }
    }

    /// Deterministic fuel units consumed since the last [`Self::set_fuel`] call.
    #[inline]
    pub fn consumed_fuel(&self) -> u64 {
        #[allow(unreachable_patterns)]
        match self {
            #[cfg(feature = "sys")]
            Self::Sys(s) => s.consumed_fuel(),
            _ => 0,
        }
    }

    #[cfg(all(unix, feature = "sys", not(feature = "baremetal")))]
    /// Builds an [`Interrupter`] for this store
    pub fn interrupter(&self) -> Interrupter {
        #[allow(unreachable_patterns)]
        match self {
            Self::Sys(s) => Interrupter(InterrupterInner::Sys(
                crate::backend::sys::store::Interrupter::new(s),
            )),
            _ => panic!("Interrupters can only be built for stores from the sys backend"),
        }
    }
}

/// Allows embedders to interrupt a running WASM instance.
#[cfg(all(unix, feature = "sys", not(feature = "baremetal")))]
#[derive(Clone)]
pub struct Interrupter(InterrupterInner);

#[cfg(all(unix, feature = "sys", not(feature = "baremetal")))]
impl Interrupter {
    /// Interrupts running WASM instances from the owning [`Store`](crate::Store).
    pub fn interrupt(&self) {
        self.0.interrupt()
    }
}

/// Allows embedders to interrupt a running WASM instance.
#[cfg(all(unix, feature = "sys", not(feature = "baremetal")))]
#[derive(Clone)]
pub enum InterrupterInner {
    /// Interrupter for the `sys` runtime.
    Sys(crate::backend::sys::store::Interrupter),
}

#[cfg(all(unix, feature = "sys", not(feature = "baremetal")))]
impl InterrupterInner {
    /// Interrupts running WASM instances from the owning [`Store`](crate::Store).
    pub fn interrupt(&self) {
        match self {
            Self::Sys(i) => i.interrupt(),
        }
    }
}

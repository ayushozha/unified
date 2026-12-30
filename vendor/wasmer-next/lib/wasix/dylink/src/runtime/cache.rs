//! Host-owned preparation, shared by opt-in native loader roots.

use std::{
    collections::HashMap,
    sync::{Arc, Condvar, Mutex, Weak},
    time::{Duration, Instant},
};

use async_lock::OnceCell;
use wasmer::{Engine, EngineId, MemoryStyle, Module};
use wlk_syscalls::{ContentHash, Image, ImageId};

use super::{LoadPolicy, Result, graph::Library, lock, policy::main_library};

/// In-memory retention limits for one shared dylink cache.
#[derive(Clone, Copy, Debug, Default)]
pub struct DylinkCacheConfig {
    /// Maximum bytes charged to resident entries. Zero disables in-memory retention.
    pub max_bytes: usize,
    /// Optional additional entry limit. Zero disables the cache.
    pub max_entries: Option<usize>,
    /// Time since the last lookup before eviction. Zero retains no completed entries.
    pub time_to_idle: Option<Duration>,
}

/// Cumulative preparation events and current resident payload.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DylinkCacheStats {
    pub hits: u64,
    pub misses: u64,
    pub evictions: u64,
    pub bytes: usize,
    pub entries: usize,
}

type SourceOwner = Weak<dyn AsRef<[u8]> + Send + Sync>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum SourceKey {
    Shared(ImageId),
    Copied(ContentHash),
}

impl SourceKey {
    pub(super) fn of(image: &Image) -> (Self, Option<SourceOwner>) {
        match image.identity() {
            Some(id) => (Self::Shared(id), Some(Arc::downgrade(&image.keep_alive()))),
            None => (Self::Copied(image.content_hash()), None),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum Key {
    Main(String, bool),
    Side(SourceKey, EngineId, bool),
    // Exact generated code, including signatures, slots and table limits.
    Forward(EngineId, String, Arc<[u8]>),
}

impl Key {
    fn entry_bytes(&self) -> usize {
        let heap = match self {
            Self::Main(id, _) => id.capacity(),
            Self::Side(..) => 0,
            Self::Forward(_, profile, bytes) => profile.capacity().saturating_add(bytes.len()),
        };
        size_of::<(Self, Resident, Payload)>().saturating_add(heap)
    }
}

pub(super) enum Payload {
    Library(Box<Library>),
    Forward(Box<Module>),
}

struct Resident {
    source: Option<SourceOwner>,
    value: Arc<Payload>,
    bytes: usize,
    last_use: Instant,
    order: u64,
}

type Flight = OnceCell<Result<Arc<Payload>>>;

#[derive(Default)]
struct State {
    entries: HashMap<Key, Resident>,
    flights: HashMap<Key, Weak<Flight>>,
    stats: DylinkCacheStats,
    order: u64,
    stopping: bool,
}

impl State {
    fn remove(&mut self, key: &Key) {
        if let Some(entry) = self.entries.remove(key) {
            self.stats.bytes -= entry.bytes;
            self.stats.entries -= 1;
            self.stats.evictions += 1;
        }
    }
}

struct Shared {
    config: DylinkCacheConfig,
    state: Mutex<State>,
    changed: Condvar,
}

/// The layout ([`wasix_exec::SideRequest::layout`]) a later load keys the side-only image
/// `source` by, to compile it ahead of time from its bytes as they are. Call only for images
/// classified by [`crate::is_side_only`]. Returns `None` if the engine is not native or a
/// memory style cannot be determined.
pub fn prepare_side_for_prewarm(engine: &Engine, source: &[u8]) -> Result<Option<String>> {
    if !engine.is_sys() {
        return Ok(None);
    }
    let library = Library::new(source.to_vec(), None)?;
    Ok(memory_styles(engine, &library).map(|memories| super::side_layout(Some(&memories))))
}

pub(super) fn memory_styles(engine: &Engine, library: &Library) -> Option<Vec<MemoryStyle>> {
    let tunables = engine.as_sys().tunables();
    library
        .metadata
        .memory_types
        .iter()
        .map(|ty| {
            let min = u32::try_from(ty.initial).ok()?;
            let max = match ty.maximum {
                Some(max) => Some(u32::try_from(max).ok()?),
                None => None,
            };
            Some(tunables.memory_style(&wasmer::MemoryType::new(min, max, ty.shared).ok()?))
        })
        .collect()
}

/// Bounded, in-memory dylink preparation for machines that share this object.
///
/// Cached state owns its parsed and compiled outputs. Its image identity keys
/// hold weak owners, so the cache does not extend the lifetime of package files
/// or their backing WEBC. Once an entry is evicted, already running images may
/// still use their own references to the parsed state.
pub struct DylinkCache {
    shared: Arc<Shared>,
    forwarders: bool,
}

impl std::fmt::Debug for DylinkCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DylinkCache")
            .field("config", &self.shared.config)
            .field("stats", &self.stats())
            .finish()
    }
}

impl DylinkCache {
    /// Creates an empty cache. A positive idle timeout starts its expiry worker.
    pub fn new(config: DylinkCacheConfig) -> Self {
        let cache = Self {
            forwarders: false,
            shared: Arc::new(Shared {
                config,
                state: Mutex::default(),
                changed: Condvar::new(),
            }),
        };
        if cache.enabled()
            && let Some(idle) = config.time_to_idle.filter(|idle| !idle.is_zero())
        {
            let shared = cache.shared.clone();
            std::thread::spawn(move || expire_idle(&shared, idle));
        }
        cache
    }

    /// Reuse validated, generated forwarder modules within this native cache's
    /// byte budget. Each Store still creates its own instance and table imports.
    pub fn with_forwarders(mut self) -> Self {
        self.forwarders = true;
        self
    }

    pub(super) fn forwarder(&self, engine: &Engine, bytes: &[u8]) -> Result<Option<Module>> {
        if !self.forwarders
            || !self.enabled()
            || !engine.is_sys()
            || bytes.len() > self.shared.config.max_bytes
        {
            return Ok(None);
        }
        let key = Key::Forward(engine.id(), engine.deterministic_id(), Arc::from(bytes));
        let value = self.get_or_prepare(key, None, || {
            let module = Module::new(engine, bytes).map_err(super::failure)?;
            // Decline retention if the engine cannot account for this native image.
            let size = module
                .sys_artifact()
                .and_then(|artifact| artifact.size().ok())
                .map(|size| size.saturating_add(size_of::<Module>()));
            Ok((Payload::Forward(Box::new(module)), size))
        })?;
        match value.as_ref() {
            Payload::Forward(module) => Ok(Some((**module).clone())),
            Payload::Library(_) => Err(super::failure("expected a forwarder module")),
        }
    }

    /// Takes a snapshot of preparation counters and current resident entries.
    pub fn stats(&self) -> DylinkCacheStats {
        lock(&self.shared.state).stats
    }

    pub(super) fn enabled(&self) -> bool {
        self.shared.config.max_bytes != 0 && self.shared.config.max_entries != Some(0)
    }

    /// The main's parsed metadata, kept by its compiled artifact's identity.
    pub(super) fn main_library(
        &self,
        artifact: &wasmer::sys::Artifact,
        module: &Module,
        policy: &dyn LoadPolicy,
    ) -> Result<Library> {
        let honor_visibility = policy.honor_export_visibility();
        let key = Key::Main(artifact.id().id(), honor_visibility);
        self.library(key, None, || main_library(module, honor_visibility))
    }

    pub(super) fn prepare_library(
        &self,
        image: &Image,
        engine: EngineId,
        policy: &dyn LoadPolicy,
    ) -> Result<Library> {
        let (source, owner) = SourceKey::of(image);
        let honor_visibility = policy.honor_export_visibility();
        let key = Key::Side(source, engine, honor_visibility);
        self.library(key, owner, || {
            Library::with_visibility(image.bytes().to_vec(), None, honor_visibility)
        })
    }

    fn library(
        &self,
        key: Key,
        owner: Option<SourceOwner>,
        prepare: impl FnOnce() -> Result<Library> + Unpin,
    ) -> Result<Library> {
        if !self.enabled() {
            return prepare();
        }
        let budget = self
            .shared
            .config
            .max_bytes
            .saturating_sub(key.entry_bytes());
        let value = self.get_or_prepare(key, owner, || {
            let mut library = prepare()?;
            let bytes = library.prepare_for_cache(budget);
            Ok((Payload::Library(Box::new(library)), Some(bytes)))
        })?;
        match value.as_ref() {
            Payload::Library(library) => Ok((**library).clone()),
            Payload::Forward(_) => Err(super::failure("expected library metadata")),
        }
    }

    fn get_or_prepare(
        &self,
        key: Key,
        source: Option<SourceOwner>,
        prepare: impl FnOnce() -> Result<(Payload, Option<usize>)> + Unpin,
    ) -> Result<Arc<Payload>> {
        match self.begin(&key) {
            Ok(value) => Ok(value),
            Err(flight) => flight
                .get_or_init_blocking(|| self.finish(key, source, prepare()))
                .clone(),
        }
    }

    fn begin(&self, key: &Key) -> std::result::Result<Arc<Payload>, Arc<Flight>> {
        debug_assert!(self.enabled());
        let config = self.shared.config;
        let mut state = lock(&self.shared.state);
        let order = state.order;
        state.order += 1;
        let now = Instant::now();
        if let Some(entry) = state.entries.get_mut(key) {
            if entry
                .source
                .as_ref()
                .is_none_or(|owner| owner.upgrade().is_some())
                && config
                    .time_to_idle
                    .is_none_or(|idle| now.duration_since(entry.last_use) < idle)
            {
                entry.last_use = now;
                entry.order = order;
                let value = entry.value.clone();
                state.stats.hits += 1;
                return Ok(value);
            }
            state.remove(key);
        }
        if let Some(flight) = state.flights.get(key).and_then(Weak::upgrade) {
            state.stats.hits += 1;
            Err(flight)
        } else {
            state.stats.misses += 1;
            state.flights.retain(|_, flight| flight.strong_count() != 0);
            let flight = Arc::new(OnceCell::new());
            state.flights.insert(key.clone(), Arc::downgrade(&flight));
            Err(flight)
        }
    }

    fn finish(
        &self,
        key: Key,
        source: Option<SourceOwner>,
        output: Result<(Payload, Option<usize>)>,
    ) -> Result<Arc<Payload>> {
        let config = self.shared.config;
        let mut state = lock(&self.shared.state);
        state.flights.remove(&key);
        let (value, bytes) = output?;
        let value = Arc::new(value);
        if let Some(bytes) = bytes.map(|bytes| bytes.saturating_add(key.entry_bytes()))
            && bytes <= config.max_bytes
            && config.time_to_idle != Some(Duration::ZERO)
        {
            while state.stats.bytes > config.max_bytes - bytes
                || config
                    .max_entries
                    .is_some_and(|max| state.entries.len() >= max)
            {
                let oldest = state
                    .entries
                    .iter()
                    .min_by_key(|(_, entry)| entry.order)
                    .map(|(key, _)| key.clone())
                    .expect("a resident entry exceeds the cache budget");
                state.remove(&oldest);
            }
            let order = state.order;
            state.order += 1;
            state.entries.insert(
                key,
                Resident {
                    source,
                    value: value.clone(),
                    bytes,
                    last_use: Instant::now(),
                    order,
                },
            );
            state.stats.bytes += bytes;
            state.stats.entries += 1;
            self.shared.changed.notify_one();
        }
        Ok(value)
    }
}

impl Drop for DylinkCache {
    fn drop(&mut self) {
        let mut state = lock(&self.shared.state);
        state.stopping = true;
        state.entries.clear();
        self.shared.changed.notify_one();
    }
}

fn expire_idle(shared: &Shared, idle: Duration) {
    let mut state = lock(&shared.state);
    while !state.stopping {
        let now = Instant::now();
        let mut next = None;
        state.entries.retain(|_, entry| {
            if let Some(remaining) = idle
                .checked_sub(now.duration_since(entry.last_use))
                .filter(|remaining| !remaining.is_zero())
            {
                next = Some(next.map_or(remaining, |next: Duration| next.min(remaining)));
                true
            } else {
                false
            }
        });
        let removed = state.stats.entries - state.entries.len();
        if removed != 0 {
            state.stats.bytes = state.entries.values().map(|entry| entry.bytes).sum();
            state.stats.entries -= removed;
            state.stats.evictions += removed as u64;
        }
        state = match next {
            Some(timeout) => {
                shared
                    .changed
                    .wait_timeout(state, timeout)
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .0
            }
            None => shared
                .changed
                .wait(state)
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        Barrier,
        atomic::{AtomicUsize, Ordering},
    };

    fn code() -> Result<(Payload, Option<usize>)> {
        let library = Library::new(crate::tests::bytes("(module)", [0; 4], &[], &[], &[]), None)?;
        Ok((Payload::Library(Box::new(library)), Some(1024)))
    }

    #[test]
    fn byte_limit_evicts_the_least_recently_used_entry_and_does_not_pin_source() {
        let cache = DylinkCache::new(DylinkCacheConfig {
            max_bytes: 3000,
            ..DylinkCacheConfig::default()
        });
        let data = Arc::new(vec![0_u8; 64]);
        let source = Arc::downgrade(&data);
        let image = Image::shared(data);
        let (source_key, owner) = SourceKey::of(&image);
        let first = Key::Side(source_key, Engine::default().id(), true);
        let value = cache.get_or_prepare(first.clone(), owner, code).unwrap();
        let old_value = Arc::downgrade(&value);
        drop(value);
        let second = Key::Main("second".to_owned(), true);
        let recent = cache.get_or_prepare(second.clone(), None, code).unwrap();
        assert!(Arc::ptr_eq(
            &recent,
            &cache.get_or_prepare(second, None, code).unwrap()
        ));
        drop(image);
        assert!(
            source.upgrade().is_none(),
            "even a resident entry must not pin package bytes"
        );
        assert!(old_value.upgrade().is_some());
        cache
            .get_or_prepare(Key::Main("third".to_owned(), true), None, code)
            .unwrap();
        assert!(old_value.upgrade().is_none());
        let stats = cache.stats();
        assert_eq!(stats.entries, 2);
        assert_eq!(stats.evictions, 1);
        assert!(stats.bytes <= 3000);
    }

    #[test]
    fn shared_identity_requires_a_live_owner() {
        let cache = DylinkCache::new(DylinkCacheConfig {
            max_bytes: 4096,
            ..DylinkCacheConfig::default()
        });
        static DATA: &[u8] = b"same address, separate byte owners";
        let engine = Engine::default().id();
        let image = Image::shared(Arc::new(DATA));
        let (source_key, owner) = SourceKey::of(&image);
        let first = cache
            .get_or_prepare(Key::Side(source_key, engine, true), owner, code)
            .unwrap();
        drop(image);
        let replacement = Image::shared(Arc::new(DATA));
        let (new_key, owner) = SourceKey::of(&replacement);
        assert_eq!(source_key, new_key);
        let second = cache
            .get_or_prepare(Key::Side(new_key, engine, true), owner, code)
            .unwrap();
        assert!(!Arc::ptr_eq(&first, &second));
        assert_eq!(cache.stats().hits, 0);
        assert_eq!(cache.stats().misses, 2);
    }

    #[test]
    fn idle_expiry_releases_payload_without_another_lookup() {
        let cache = DylinkCache::new(DylinkCacheConfig {
            max_bytes: 4096,
            time_to_idle: Some(Duration::from_millis(30)),
            ..DylinkCacheConfig::default()
        });
        let value = cache
            .get_or_prepare(Key::Main("idle".to_owned(), true), None, code)
            .unwrap();
        let observer = Arc::downgrade(&value);
        drop(value);
        let start = Instant::now();
        while observer.strong_count() != 0 && start.elapsed() < Duration::from_secs(2) {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(observer.upgrade().is_none());
        assert_eq!(cache.stats().bytes, 0);
        assert_eq!(cache.stats().evictions, 1);
    }

    #[test]
    fn concurrent_preparation_is_single_flight() {
        let cache = DylinkCache::new(DylinkCacheConfig {
            max_bytes: 4096,
            ..DylinkCacheConfig::default()
        });
        let threads = 8;
        let begin = Barrier::new(threads);
        let preparations = AtomicUsize::new(0);
        std::thread::scope(|scope| {
            for _ in 0..threads {
                scope.spawn(|| {
                    begin.wait();
                    cache
                        .get_or_prepare(Key::Main("one".to_owned(), true), None, || {
                            preparations.fetch_add(1, Ordering::Relaxed);
                            std::thread::sleep(Duration::from_millis(10));
                            code()
                        })
                        .unwrap();
                });
            }
        });
        assert_eq!(preparations.load(Ordering::Relaxed), 1);
        let stats = cache.stats();
        assert_eq!(stats.misses, 1);
        assert_eq!(stats.hits, threads as u64 - 1);
    }
}

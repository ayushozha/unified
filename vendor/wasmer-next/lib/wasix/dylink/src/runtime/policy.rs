//! Guest ABI conventions, separate from graph publication and store ownership.
use super::*;
use wasmer::{FrozenExports, Function};
use wlk_syscalls::UserMemory;

/// Conventions supplied by an ABI composing the common dynamic loader.
pub trait LoadPolicy: Send + Sync + 'static {
    /// Candidate guest VFS paths, in search order. `origin` is the successful
    /// guest path of the requesting image, never a host filesystem path.
    fn paths(
        &self,
        name: &[u8],
        search: Option<&[u8]>,
        runtime: &[String],
        origin: &[u8],
    ) -> std::result::Result<Vec<Vec<u8>>, String>;

    /// The module indices searched by this ABI's public symbol handle.
    fn scope(&self, handle: u32, count: usize, native: Vec<usize>) -> Option<Vec<usize>>;

    /// Refuses a library image this ABI cannot load, before it is linked; the error says why.
    /// By default every image is accepted.
    fn check_library(&self, image: &[u8]) -> std::result::Result<(), String> {
        let _ = image;
        Ok(())
    }
    /// Whether dynamic lookup honors hidden/local flags on actual Wasm exports.
    /// Legacy v1 resolved every export by name; native images keep visibility strict.
    fn honor_export_visibility(&self) -> bool {
        true
    }

    /// Startup environment policy; `None` distinguishes no variable from an
    /// explicitly empty search path in guest ABIs that give it meaning.
    fn startup_search(&self, environment: Option<&[u8]>) -> Option<Vec<u8>> {
        let mut search = Vec::new();
        if let Some(path) = environment.filter(|path| !path.is_empty()) {
            search.extend_from_slice(path);
            search.push(b':');
        }
        search.extend_from_slice(b"/lib:/usr/local/lib:/usr/lib");
        Some(search)
    }
    fn open_runtime<'a>(&self, runtime: &'a [String]) -> &'a [String] {
        runtime
    }
    fn preloads(&self) -> bool {
        true
    }
    /// Whether the unchanged guest needs the host to call side constructors.
    fn host_constructors(&self) -> bool {
        false
    }
    /// Resident handles remain valid independently of native reference counts.
    fn resident_handles(&self) -> bool {
        false
    }
    /// Use the v1 reflection contract for slots outside the closure pool.
    fn cache_library_signatures(&self) -> bool {
        false
    }
    /// Whether a request's exact guest name, rather than inode identity, is its
    /// resident-library key. Independent from native global/local scopes.
    fn reuse_by_name(&self) -> bool {
        false
    }
    /// Number newly loaded dependencies before their request root.
    fn dependency_first_handles(&self) -> bool {
        false
    }
    /// Missing infrastructure tags this ABI explicitly supplies to its main.
    fn main_tag(&self, _module: &str, _name: &str) -> Option<&'static [Type]> {
        None
    }
    /// Whether the ABI uses explicit Linux heap/VMA layout rather than a
    /// linear memory.grow heap. Existing native images use the mapped layout.
    fn mapped_memory(&self) -> bool {
        true
    }
    fn memory_limit(&self) -> u64 {
        1 << 32
    }
    /// ABI-owned absolute infrastructure globals, if any.
    fn main_global(&self, _name: &str, _stack: u32, _data_end: u32) -> Option<u32> {
        None
    }
    /// The main TLS base of a thread about to start as `start` says: by default the
    /// `__tls_base` the host sets before the entry runs. An ABI whose guest sets it up itself
    /// finds it in guest memory, which `read` reads a `u32` of. Asked only when a side module
    /// imports a main TLS variable.
    fn thread_tls_base(
        &self,
        start: &wlk_syscalls::ThreadStart,
        read: &dyn Fn(u32) -> Option<u32>,
    ) -> Option<u32> {
        let _ = read;
        start.registers?.tls_base
    }
    /// Allocates new threads' TLS blocks in the guest; `None`, the default: the host reserves
    /// them.
    fn thread_tls(&self) -> Option<&dyn ThreadTls> {
        None
    }
}

/// Allocates a new thread's TLS blocks of side modules in the guest, for an ABI whose guest
/// grows its heap itself and breaks if the host grows memory meanwhile
/// ([`LoadPolicy::thread_tls`]). The loader then reserves no such block for a new thread.
pub trait ThreadTls: Send + Sync {
    /// Before the entry of `thread`, about to start with `start_arg`, runs: allocates and
    /// initializes its blocks of [`GuestThread::pending_tls`], and records them with
    /// [`GuestThread::set_tls`]. No loader lock is held.
    fn init<'a>(
        &'a self,
        thread: &'a dyn GuestThread,
        start_arg: u32,
    ) -> LocalFuture<'a, Result<()>>;
}

/// A thread about to start, as a [`ThreadTls`] hook drives it.
pub trait GuestThread {
    /// The libraries with TLS that have no block in this thread yet, in initialization
    /// order: each one's index and exports.
    fn pending_tls(&self) -> Vec<(usize, FrozenExports)>;
    /// Records each `(index, base)` as this thread's block of library `index`, and fills in
    /// the imports of their TLS variables.
    fn set_tls(&self, blocks: &[(usize, u32)]) -> Result<()>;
    /// The main's exports.
    fn main(&self) -> FrozenExports;
    /// Reads the thread's memory at `address`.
    fn read<'a>(&'a self, address: u32, buf: &'a mut [u8]) -> LocalFuture<'a, Result<()>>;
    /// Runs `f` on the thread's store.
    fn with_store(&self, f: &mut dyn FnMut(&mut StoreMut<'_>) -> Result<()>) -> Result<()>;
    /// Calls `function` with no arguments in the thread.
    fn call<'a>(&'a self, function: &'a Function) -> LocalFuture<'a, Result<Box<[Value]>>>;
}

/// A store's thread about to start, with its entry.
pub(super) struct StartingThread<'a, S: Send + Sync + 'static> {
    pub(super) image: &'a StoreImage<S>,
    pub(super) entry: &'a Entry<'a, S>,
}
impl<S: Syscalls + Control + Send + Sync + 'static> GuestThread for StartingThread<'_, S> {
    fn pending_tls(&self) -> Vec<(usize, FrozenExports)> {
        let graph = self.image.root.graph();
        let local = lock(&self.image.local);
        graph
            .initialization
            .iter()
            .copied()
            .filter(|&index| {
                index > 0 && graph.libraries[index].tls_size > 0 && local.tls.get(index) == Some(&0)
            })
            .map(|index| (index, local.instances[index].exports.clone()))
            .collect()
    }
    fn set_tls(&self, blocks: &[(usize, u32)]) -> Result<()> {
        let graph = self.image.root.graph();
        self.entry.with_env(|mut env| {
            let mut local = lock(&self.image.local);
            for &(index, base) in blocks {
                let block = local.tls.get_mut(index);
                *block.ok_or_else(|| failure("no such library"))? = base;
            }
            local.bind_waiting_tls(&mut env.as_store_mut(), &graph)
        })?
    }
    fn main(&self) -> FrozenExports {
        lock(&self.image.local).instances[0].exports.clone()
    }
    fn read<'a>(&'a self, address: u32, buf: &'a mut [u8]) -> LocalFuture<'a, Result<()>> {
        Box::pin(async move {
            let memory = self.entry.memory();
            memory.read(address, buf).await.map_err(failure)
        })
    }
    fn with_store(&self, f: &mut dyn FnMut(&mut StoreMut<'_>) -> Result<()>) -> Result<()> {
        self.entry.with_env(|mut env| f(&mut env.as_store_mut()))?
    }
    fn call<'a>(&'a self, function: &'a Function) -> LocalFuture<'a, Result<Box<[Value]>>> {
        Box::pin(self.entry.call_once(function, &[]))
    }
}

pub(super) struct NativePolicy;
impl LoadPolicy for NativePolicy {
    fn paths(
        &self,
        name: &[u8],
        search: Option<&[u8]>,
        runtime: &[String],
        _: &[u8],
    ) -> std::result::Result<Vec<Vec<u8>>, String> {
        if name.contains(&b'/') {
            return Ok(vec![name.to_vec()]);
        }
        runtime
            .iter()
            .flat_map(|p| p.as_bytes().split(|b| *b == b':'))
            .chain(search.unwrap_or_default().split(|b| *b == b':'))
            .map(|path| {
                if path.contains(&b'$') {
                    return Err("runtime path expansion is unsupported".into());
                }
                let mut candidate = path.to_vec();
                if !candidate.is_empty() {
                    candidate.push(b'/');
                }
                candidate.extend_from_slice(name);
                Ok(candidate)
            })
            .collect()
    }
    fn scope(&self, handle: u32, count: usize, native: Vec<usize>) -> Option<Vec<usize>> {
        handle
            .checked_sub(1)
            .filter(|index| (*index as usize) < count)?;
        Some(native)
    }
    /// A library speaks the ABI version its descriptor declares, as a main does (D4).
    fn check_library(&self, image: &[u8]) -> std::result::Result<(), String> {
        use wasmparser::{Parser, Payload};
        let sections = Parser::new(0)
            .parse_all(image)
            .map_while(|payload| payload.ok())
            .filter_map(|payload| match payload {
                Payload::CustomSection(s) if s.name() == ABI_SECTION => Some(s.data()),
                _ => None,
            })
            .collect::<Vec<_>>();
        wasix_exec::descriptor::check(ABI_SECTION, sections.into_iter())
            .map_err(|error| error.to_string())
    }
}
/// The `wasixv2` ABI descriptor's custom section (`abi-descriptor` in the canonical WIT).
const ABI_SECTION: &str = "wasixv2.abi";

/// Compose a dynamically linked main with a guest ABI, such as Wasix1; `None` for a module
/// that is not dynamically linked. Its host-only preparation runs before dynamic startup and
/// custom binding hooks. The base must not have an independent pre-instantiation loader.
/// Bound entry, signal, return and teardown behavior stay with the base instance.
///
/// The loader reads the main's linking metadata from `module` itself: nothing else of the
/// image it was compiled from is needed.
pub fn compose<S: Syscalls + Control + Send + Sync + 'static>(
    module: &Module,
    base: Arc<dyn Abi<S>>,
    policy: Arc<dyn LoadPolicy>,
) -> Option<Arc<dyn Abi<S>>> {
    compose_root(
        module,
        base,
        policy,
        #[cfg(all(feature = "sys", not(target_arch = "wasm32")))]
        None,
        None,
    )
}

/// Compose the ABI with a shared cache for native modules.
#[cfg(all(feature = "sys", not(target_arch = "wasm32")))]
pub fn compose_with_cache<S: Syscalls + Control + Send + Sync + 'static>(
    module: &Module,
    base: Arc<dyn Abi<S>>,
    policy: Arc<dyn LoadPolicy>,
    cache: Arc<DylinkCache>,
) -> Option<Arc<dyn Abi<S>>> {
    compose_root(module, base, policy, Some(cache), None)
}

pub(super) fn compose_root<S: Syscalls + Control + Send + Sync + 'static>(
    module: &Module,
    base: Arc<dyn Abi<S>>,
    policy: Arc<dyn LoadPolicy>,
    #[cfg(all(feature = "sys", not(target_arch = "wasm32")))] cache: Option<Arc<DylinkCache>>,
    analysis: Option<wasix_exec::table_analysis::TableAnalysis>,
) -> Option<Arc<dyn Abi<S>>> {
    if !is_dynamic(module) {
        return None;
    }
    #[cfg(all(feature = "sys", not(target_arch = "wasm32")))]
    let cache = cache.filter(|cache| cache.enabled() && module.sys_artifact().is_some());
    #[cfg(all(feature = "sys", not(target_arch = "wasm32")))]
    let main = match (&cache, module.sys_artifact()) {
        (Some(cache), Some(compiled)) => cache.main_library(compiled, module, policy.as_ref()),
        _ => main_library(module, policy.honor_export_visibility()),
    };
    #[cfg(not(all(feature = "sys", not(target_arch = "wasm32"))))]
    let main = main_library(module, policy.honor_export_visibility());
    let main = main.map(|mut main| {
        if let Some(analysis) = analysis {
            main.table_analysis = analysis;
        }
        main
    });
    let root = Root::from_main(
        main,
        policy,
        #[cfg(all(feature = "sys", not(target_arch = "wasm32")))]
        cache,
    );
    Some(Arc::new(Image { root, base }))
}

/// The main's metadata, read from what the engine keeps of its compiled module
/// (`Module::info`), the same way on every backend.
pub(super) fn main_library(module: &Module, honor_visibility: bool) -> Result<Library> {
    let dylink = module.custom_sections("dylink.0").collect::<Vec<_>>();
    let [dylink] = dylink.as_slice() else {
        return Err(failure("a dynamic main has one dylink.0 section"));
    };
    let info = module.info();
    // An engine that never saw a module's bytes has an empty description of it, such as of
    // a JS module made from a `WebAssembly.Module`.
    if info.imports.len() != module.imports().len() || info.exports.len() != module.exports().len()
    {
        return Err(failure(
            "the engine has no description of this module: compile a dynamic main from bytes",
        ));
    }
    let metadata = crate::Module::from_compiled(info, dylink).map_err(failure)?;
    let mut library = Library::from_metadata(Vec::new(), metadata, None)?;
    if !honor_visibility {
        Arc::make_mut(&mut library.metadata).honor_export_visibility = false;
    }
    Ok(library)
}

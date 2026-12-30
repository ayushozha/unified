use super::{Result, failure};
use crate::{BindingMode, BindingTarget, ExternType, Fixup, Module, Plan};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::{Arc, OnceLock, Weak},
};
use wasmparser::{Operator, Parser, Payload, SymbolFlags};

/// A loader-owned direct-call slot, retained after its first concrete binding.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct LazyFunction {
    pub slot: u32,
    pub root: usize,
    pub target: Option<(usize, u32)>,
}

type SlotMap = Arc<BTreeMap<u32, u32>>;

/// One successful assignment per charged template. The weak owner binds both
/// the size bound and the result to the original, immutable metadata.
struct SlotCache {
    metadata: Weak<Module>,
    ready: OnceLock<SlotLayout>,
}

struct SlotLayout {
    base: u32,
    table: u32,
    incoming: u32,
    outgoing: u32,
    slots: SlotMap,
    placed: SlotMap,
}

#[derive(Clone)]
pub(super) struct Library {
    /// The module's bytes. Empty for a main read from its compiled module, which nothing
    /// compiles again.
    pub source: Arc<Vec<u8>>,
    pub table_analysis: wasix_exec::table_analysis::TableAnalysis,
    pub metadata: Arc<Module>,
    /// Function index to import ordinal. Locally defined functions follow these indices.
    function_imports: Arc<[usize]>,
    /// The source's [`ContentHash`], computed only when asked for if no image recorded it.
    pub hash: wlk_syscalls::ContentHashCell,
    /// The source, compiled as it is: set for side modules, which this loader instantiates.
    pub code: Option<wasmer::Module>,
    pub identity: Option<(u64, u64)>,
    pub path: Vec<u8>,
    pub request: Vec<u8>,
    pub backing: Option<wlk_syscalls::Image>,
    pub dependencies: Vec<usize>,
    pub fixups: Vec<Fixup>,
    pub lazy: BTreeMap<usize, LazyFunction>,
    pub base: u32,
    pub table: u32,
    /// The table slot of each function that has one.
    pub slots: SlotMap,
    /// The slots the module's own element segments fill, and with which function.
    pub placed: SlotMap,
    slot_cache: Option<Arc<SlotCache>>,
    pub tls_size: u32,
    pub tls_align: u32,
}
impl Library {
    #[cfg(all(feature = "sys", not(target_arch = "wasm32")))]
    pub(super) fn prepare_for_cache(&mut self, budget: usize) -> usize {
        const ARC_HEADER: usize = 2 * size_of::<usize>();
        const MAP: usize = ARC_HEADER + size_of::<BTreeMap<u32, u32>>();
        let bytes = size_of::<Self>()
            + self.source.capacity()
            + self.metadata.retained_bytes()
            + size_of_val(self.function_imports.as_ref())
            + 2 * MAP; // Empty maps held by the template.

        // Each active slot falls inside the reservation and contributes at most
        // one entry to each map. Each export adds at most one more function.
        // As in Module::retained_bytes, charge a whole node per entry.
        const NODE: usize = 12 * size_of::<(u32, u32, usize)>() + size_of::<(usize, u16, u16)>();
        let extra = (self.metadata.memory_info().table_size as usize)
            .saturating_mul(2)
            .saturating_add(self.metadata.exports().len())
            .saturating_mul(NODE)
            .saturating_add(ARC_HEADER + size_of::<SlotCache>() + 2 * MAP);
        if extra > budget.saturating_sub(bytes) {
            return bytes;
        }
        self.slot_cache = Some(Arc::new(SlotCache {
            metadata: Arc::downgrade(&self.metadata),
            ready: OnceLock::new(),
        }));
        bytes + extra
    }

    fn fixup(&self, ordinal: usize) -> Option<&Fixup> {
        // A full plan records one fixup per import in order. The main library
        // can instead hold a sparse list of weak imports.
        self.fixups
            .get(ordinal)
            .filter(|fixup| fixup.import == ordinal)
            .or_else(|| self.fixups.iter().find(|fixup| fixup.import == ordinal))
    }

    /// The source as an image, for a loader to compile.
    pub fn image(&self) -> wlk_syscalls::Image {
        match &self.backing {
            Some(image) => image.clone(),
            None => wlk_syscalls::Image::shared(self.source.clone())
                .with_content_hash(self.hash.clone()),
        }
    }

    pub fn content_hash(&self) -> wlk_syscalls::ContentHash {
        *self
            .hash
            .get_or_init(|| wlk_syscalls::ContentHash::of(&self.source))
    }

    pub fn with_policy(
        source: Vec<u8>,
        identity: Option<(u64, u64)>,
        policy: &dyn super::LoadPolicy,
    ) -> Result<Self> {
        Self::with_visibility(source, identity, policy.honor_export_visibility())
    }

    pub fn with_visibility(
        source: Vec<u8>,
        identity: Option<(u64, u64)>,
        honor_visibility: bool,
    ) -> Result<Self> {
        let mut library = Self::new(source, identity)?;
        if !honor_visibility {
            Arc::make_mut(&mut library.metadata).honor_export_visibility = false;
        }
        Ok(library)
    }
    pub fn new(source: Vec<u8>, identity: Option<(u64, u64)>) -> Result<Self> {
        let metadata = Module::parse(&source).map_err(failure)?;
        Self::from_metadata(source, metadata, identity)
    }

    /// The library `metadata` describes, read from `source` or from a compiled module.
    pub fn from_metadata(
        source: Vec<u8>,
        metadata: Module,
        identity: Option<(u64, u64)>,
    ) -> Result<Self> {
        helper_signatures(&metadata)?;
        if metadata
            .exports()
            .keys()
            .any(|name| name.starts_with("asyncify_"))
        {
            return Err(failure("asyncify dynamic image"));
        }
        let scalar = |name: &str, default| -> Result<u32> {
            metadata.exports().get(name).map_or(Ok(default), |symbol| {
                symbol
                    .offset
                    .ok_or_else(|| failure("nonliteral TLS layout"))
            })
        };
        let tls_size = scalar("__tls_size", 0)?;
        // lld exports alignment zero when no TLS block exists. No allocation or
        // alignment is needed for that shape; normalize the unused internal value.
        let tls_align = if tls_size == 0 {
            1
        } else {
            scalar("__tls_align", 1)?
        };
        if !tls_align.is_power_of_two() {
            return Err(failure("invalid TLS alignment"));
        }
        let table_analysis = wasix_exec::table_analysis::TableAnalysis::scan(&source);
        Ok(Self {
            source: Arc::new(source),
            table_analysis,
            function_imports: metadata
                .imports()
                .iter()
                .enumerate()
                .filter_map(|(ordinal, import)| {
                    matches!(import.ty, ExternType::Function(_)).then_some(ordinal)
                })
                .collect(),
            metadata: Arc::new(metadata),
            hash: Default::default(),
            code: None,
            identity,
            backing: None,
            path: b"./main.wasm".to_vec(),
            request: Vec::new(),
            dependencies: Vec::new(),
            fixups: Vec::new(),
            lazy: BTreeMap::new(),
            base: 0,
            table: 3,
            slots: Default::default(),
            placed: Default::default(),
            slot_cache: None,
            tls_size,
            tls_align,
        })
    }
}
/// The linker's helpers are called by name, so a module that exports one of these names must
/// export a function of the helper's type.
fn helper_signatures(metadata: &Module) -> Result<()> {
    use wasmparser::ValType;
    for (name, params) in [
        ("__wasm_init_tls", &[ValType::I32][..]),
        ("__wasm_apply_tls_relocs", &[]),
        ("__wasm_apply_data_relocs", &[]),
        ("__wasm_call_ctors", &[]),
    ] {
        match metadata.exports().get(name).map(|export| &export.ty) {
            None => {}
            Some(ExternType::Function(ty)) if ty.params() == params && ty.results().is_empty() => {}
            Some(_) => return Err(failure(format!("{name} is not the linker's helper"))),
        }
    }
    Ok(())
}

#[derive(Clone)]
pub(super) struct Graph {
    pub closures: super::closures::Ledger,
    pub host_imports: Option<wasix_exec::ImportDeclarations>,
    pub libraries: Vec<Library>,
    pub global: Vec<usize>,
    pub cursor: u32,
    pub initialization: Vec<usize>,
}
impl Graph {
    /// Reorders only unpublished nodes. Existing handles/slots never move.
    /// Iterative DFS marks on discovery, so a back edge cannot recurse forever.
    pub fn dependencies_first(&mut self, previous: usize) -> Vec<usize> {
        let mut seen = (0..previous).collect::<BTreeSet<_>>();
        let mut order = (0..previous).collect::<Vec<_>>();
        for root in previous..self.libraries.len() {
            let mut stack = vec![(root, false)];
            while let Some((index, done)) = stack.pop() {
                if done {
                    order.push(index);
                } else if seen.insert(index) {
                    stack.push((index, true));
                    stack.extend(
                        self.libraries[index]
                            .dependencies
                            .iter()
                            .rev()
                            .map(|index| (*index, false)),
                    );
                }
            }
        }
        let mut indices = vec![0; order.len()];
        for (new, old) in order.iter().copied().enumerate() {
            indices[old] = new;
        }
        self.libraries = order
            .into_iter()
            .map(|index| self.libraries[index].clone())
            .collect();
        for lib in &mut self.libraries {
            for index in &mut lib.dependencies {
                *index = indices[*index];
            }
        }
        for index in self.global.iter_mut().chain(&mut self.initialization) {
            *index = indices[*index];
        }
        indices
    }

    pub fn scope(&self, root: usize) -> Vec<usize> {
        let mut result = Vec::new();
        let mut seen = BTreeSet::new();
        let mut queue = VecDeque::from([root]);
        while let Some(index) = queue.pop_front() {
            if seen.insert(index) {
                result.push(index);
                queue.extend(self.libraries[index].dependencies.iter().copied());
            }
        }
        result
    }
    #[cfg(test)]
    pub fn plan(&self, root: usize, previously_bound: usize) -> Result<Plan> {
        self.plan_mode(root, previously_bound, BindingMode::Now)
    }
    fn plan_mode(&self, root: usize, previously_bound: usize, mode: BindingMode) -> Result<Plan> {
        Plan::for_load_with_host_imports(
            &self
                .libraries
                .iter()
                .map(|lib| &*lib.metadata)
                .collect::<Vec<_>>(),
            &self
                .libraries
                .iter()
                .map(|lib| lib.dependencies.clone())
                .collect::<Vec<_>>(),
            root,
            &self.global,
            mode,
            previously_bound,
            &|namespace, name| {
                self.host_imports
                    .as_ref()
                    .is_some_and(|hosts| hosts.provides_import(namespace, name))
            },
        )
        .map_err(failure)
    }
    /// Freeze NOW bindings and dependency order when each load group joins the image.
    /// Future stores replay every group, including earlier RTLD_LOCAL groups, without
    /// rebinding old imports against a later RTLD_GLOBAL scope (musl do_dlsym/reloc_all).
    pub fn seal(&mut self, root: usize, previous: usize) -> Result<()> {
        self.seal_mode(root, previous, BindingMode::Now)
    }
    /// Only new strong direct-function misses defer. Startup and NOW remain eager.
    pub fn seal_lazy(&mut self, root: usize, previous: usize) -> Result<()> {
        self.seal_mode(root, previous, BindingMode::Lazy)
    }
    fn seal_mode(&mut self, root: usize, previous: usize, mode: BindingMode) -> Result<()> {
        if previous > self.libraries.len() {
            return Err(failure("previous graph length exceeds current graph"));
        }
        let plan = self.plan_mode(root, previous, mode)?;
        for index in previous..self.libraries.len() {
            self.libraries[index].fixups = plan
                .fixups
                .iter()
                .filter(|fixup| fixup.module == index)
                .cloned()
                .collect();
        }
        for module in previous..self.libraries.len() {
            let deferred = self.libraries[module]
                .fixups
                .iter()
                .filter(|fixup| fixup.target == BindingTarget::Deferred)
                .map(|fixup| fixup.import)
                .collect::<Vec<_>>();
            for ordinal in deferred {
                if deferred_identity(&self.libraries[module], ordinal)? {
                    return Err(failure(
                        "deferred function requires a concrete exported or referenced identity",
                    ));
                }
                let slot = self.cursor;
                if slot < 3 {
                    return Err(failure("signal sentinel lazy slot"));
                }
                self.cursor = slot
                    .checked_add(1)
                    .ok_or_else(|| failure("table overflow"))?;
                self.libraries[module].lazy.insert(
                    ordinal,
                    LazyFunction {
                        slot,
                        root,
                        target: None,
                    },
                );
            }
        }
        // Re-exports name module-local imported functions. Resolve them before
        // instantiation so a cycle never forwards to its own imported alias.
        for module in previous..self.libraries.len() {
            let mut fixups = self.libraries[module].fixups.clone();
            for fixup in &mut fixups {
                if let BindingTarget::Function { module, index, .. } = &mut fixup.target {
                    (*module, *index) = self.function_definition(*module, *index)?;
                }
            }
            self.libraries[module].fixups = fixups;
        }
        // musl ldso/dynlink.c:redo_lazy_relocs retries unresolved references after
        // scope extension. Preserve original groups and never revisit frozen NOW or
        // previously resolved lazy targets. Metadata-only promotion has no new imports.
        let modules = self
            .libraries
            .iter()
            .map(|lib| lib.metadata.clone())
            .collect::<Vec<_>>();
        let dependencies = self
            .libraries
            .iter()
            .map(|lib| lib.dependencies.clone())
            .collect::<Vec<_>>();
        let unresolved = self
            .libraries
            .iter()
            .take(previous)
            .enumerate()
            .flat_map(|(module, lib)| {
                lib.lazy
                    .iter()
                    .filter(|(_, lazy)| lazy.target.is_none())
                    .map(move |(ordinal, lazy)| (module, *ordinal, lazy.root))
            })
            .collect::<Vec<_>>();
        for (module, ordinal, group) in unresolved {
            let Some(mut target) = Plan::retry_direct(
                &modules,
                &dependencies,
                group,
                &self.global,
                module,
                ordinal,
            )
            .map_err(failure)?
            else {
                continue;
            };
            let BindingTarget::Function {
                module: provider,
                index,
                ..
            } = &mut target
            else {
                return Err(failure("deferred function resolved to a non-function"));
            };
            (*provider, *index) = self.function_definition(*provider, *index)?;
            let concrete = (*provider, *index);
            let lib = &mut self.libraries[module];
            let fixup = lib
                .fixups
                .iter_mut()
                .find(|fixup| fixup.import == ordinal)
                .ok_or_else(|| failure("missing deferred fixup"))?;
            if fixup.target != BindingTarget::Deferred {
                return Err(failure("unresolved lazy edge lost its deferred fixup"));
            }
            fixup.target = target;
            lib.lazy.get_mut(&ordinal).unwrap().target = Some(concrete);
        }
        self.initialization.extend(
            plan.initialization_order
                .into_iter()
                .filter(|index| *index >= previous),
        );
        if (previous..self.libraries.len()).any(|index| !self.initialization.contains(&index)) {
            return Err(failure("new library missing from publication order"));
        }
        Ok(())
    }
    pub fn function_definition(&self, mut module: usize, mut index: u32) -> Result<(usize, u32)> {
        let mut seen = BTreeSet::new();
        loop {
            if !seen.insert((module, index)) {
                return Err(failure("function alias cycle has no definition"));
            }
            let lib = self
                .libraries
                .get(module)
                .ok_or_else(|| failure("function module out of bounds"))?;
            let signature = lib
                .metadata
                .functions
                .get(index as usize)
                .ok_or_else(|| failure("function index out of bounds"))?;
            let Some(&ordinal) = lib.function_imports.get(index as usize) else {
                return Ok((module, index));
            };
            match lib.fixup(ordinal).map(|fixup| &fixup.target) {
                None if module == 0 => return Ok((module, index)),
                // Main host imports already have concrete engine functions.
                Some(BindingTarget::Host) => return Ok((module, index)),
                Some(BindingTarget::Function {
                    module: next,
                    index: function,
                    ..
                }) => {
                    if self
                        .libraries
                        .get(*next)
                        .and_then(|next| next.metadata.functions.get(*function as usize))
                        != Some(signature)
                    {
                        return Err(failure("function alias signature mismatch"));
                    }
                    (module, index) = (*next, *function);
                }
                _ => return Err(failure("function alias has no resolved definition")),
            }
        }
    }
    pub fn assign_slots(&mut self, index: usize) -> Result<()> {
        let lib = &mut self.libraries[index];
        let incoming = self.cursor;
        let cache = lib
            .slot_cache
            .as_ref()
            .filter(|cache| std::ptr::eq(cache.metadata.as_ptr(), Arc::as_ptr(&lib.metadata)));
        if let Some(layout) = cache.and_then(|cache| cache.ready.get())
            && layout.base == lib.base
            && layout.table == lib.table
            && layout.incoming == incoming
        {
            lib.slots = layout.slots.clone();
            lib.placed = layout.placed.clone();
            self.cursor = layout.outgoing;
            return Ok(());
        }
        let globals = lib
            .metadata
            .initial_globals(infrastructure(lib, 0, 0))
            .map_err(failure)?;
        let end = u64::from(lib.table) + u64::from(lib.metadata.memory_info().table_size);
        let placements = lib
            .metadata
            .placements(&globals, std::slice::from_ref(&(u64::from(lib.table)..end)))
            .map_err(failure)?;
        let mut slots = BTreeMap::new();
        let mut occupied = BTreeMap::new();
        for placement in placements {
            for (offset, function) in placement.functions.iter().enumerate() {
                if let Some(function) = function {
                    let slot = placement
                        .index
                        .checked_add(offset as u32)
                        .ok_or_else(|| failure("table overflow"))?;
                    if slot < 3 {
                        return Err(failure("signal sentinel element"));
                    }
                    if occupied
                        .insert(slot, *function)
                        .is_some_and(|old| old != *function)
                    {
                        return Err(failure("overlapping distinct element functions"));
                    }
                    slots.entry(*function).or_insert(slot);
                }
            }
        }
        for export in lib.metadata.exports().values() {
            if matches!(export.ty, ExternType::Function(_))
                && let std::collections::btree_map::Entry::Vacant(entry) = slots.entry(export.index)
            {
                let slot = self.cursor;
                self.cursor = self
                    .cursor
                    .checked_add(1)
                    .ok_or_else(|| failure("table overflow"))?;
                entry.insert(slot);
            }
        }
        lib.slots = Arc::new(slots);
        lib.placed = Arc::new(occupied);
        if let Some(cache) = cache {
            // Concurrent misses may compute independently. Publish only the first
            // successful result, never a partial assignment or a live table.
            cache.ready.get_or_init(|| SlotLayout {
                base: lib.base,
                table: lib.table,
                incoming,
                outgoing: self.cursor,
                slots: lib.slots.clone(),
                placed: lib.placed.clone(),
            });
        }
        Ok(())
    }

    /// The function `index` of library `module`, from that library's instance `provider`: by
    /// the name the library exports it by, as a symbol's definition always is.
    pub fn function(
        &self,
        module: usize,
        provider: &crate::store::BoundModule,
        index: u32,
    ) -> Result<wasmer::Function> {
        let name = self.libraries[module]
            .metadata
            .function_name(index)
            .ok_or_else(|| failure(format!("function {index} of module {module} has no export")))?;
        provider
            .exports
            .get_function(name)
            .cloned()
            .map_err(failure)
    }
    pub fn address(
        &self,
        module: usize,
        index: u32,
        offset: Option<u32>,
        tls: bool,
        absolute: bool,
        tls_bases: &[u32],
    ) -> Result<u32> {
        let offset = offset.ok_or_else(|| failure(format!("deferred data global {index}")))?;
        let base = if absolute {
            0
        } else if tls {
            let base = *tls_bases
                .get(module)
                .ok_or_else(|| failure("missing store TLS"))?;
            if module == 0 && base == 0 {
                return Err(failure("main TLS is not initialized"));
            }
            base
        } else {
            self.libraries[module].base
        };
        base.checked_add(offset)
            .ok_or_else(|| failure("symbol address overflow"))
    }
    /// Original global indices whose code reads follow the current store's main TLS.
    /// Keep scalar address resolution fail-closed: initializer snapshots cannot use this.
    pub fn main_tls_imports(&self, module: usize) -> Result<BTreeMap<u32, u32>> {
        let library = &self.libraries[module];
        let main = &self.libraries[0];
        let mut result = BTreeMap::new();
        let mut global = 0u32;
        for (ordinal, import) in library.metadata.imports().iter().enumerate() {
            let ExternType::Global(ty) = &import.ty else {
                continue;
            };
            let index = global;
            global = global
                .checked_add(1)
                .ok_or_else(|| failure("global overflow"))?;
            let Some(fixup) = library.fixup(ordinal) else {
                continue;
            };
            let BindingTarget::Data {
                module: 0,
                tls: true,
                absolute: false,
                offset,
                ..
            } = &fixup.target
            else {
                continue;
            };
            let offset = offset.ok_or_else(|| failure("nonliteral main TLS offset"))?;
            if import.module != "GOT.mem"
                || fixup.kind != crate::FixupKind::GotMemory
                || ty.content_type != wasmparser::ValType::I32
                || !ty.mutable
                || ty.shared
                || offset >= main.tls_size
                || !matches!(main.metadata.exports().get("__tls_base").map(|e| &e.ty),
                    Some(ExternType::Global(base)) if base.content_type == wasmparser::ValType::I32
                        && base.mutable && !base.shared)
            {
                return Err(failure("invalid main TLS code binding"));
            }
            result.insert(index, offset);
        }
        Ok(result)
    }

    pub fn target_address(&self, target: &BindingTarget, tls: &[u32]) -> Result<u32> {
        match target {
            BindingTarget::Function { module, index, .. } => {
                let (module, index) = self.function_definition(*module, *index)?;
                self.libraries[module]
                    .slots
                    .get(&index)
                    .copied()
                    .ok_or_else(|| failure("unassigned function slot"))
            }
            BindingTarget::Data {
                module: 0,
                tls: true,
                absolute: false,
                ..
            } => Err(failure(
                "side import of main TLS requires post-libc binding",
            )),
            BindingTarget::Data {
                module,
                index,
                offset,
                tls: is_tls,
                absolute,
            } => self.address(*module, *index, *offset, *is_tls, *absolute, tls),
            BindingTarget::WeakZero => Ok(0),
            _ => Err(failure("unresolved import")),
        }
    }
    #[cfg(test)]
    pub fn symbol(&self, handle: usize, name: &str, tls: &[u32]) -> Result<u32> {
        // musl do_dlsym(head): dlopen(NULL)'s explicit main handle searches
        // global scope, including preloads, without enabling DEFAULT/NEXT.
        let mut scope = if handle == 0 {
            self.global.clone()
        } else {
            Vec::new()
        };
        for index in self.scope(handle) {
            if !scope.contains(&index) {
                scope.push(index);
            }
        }
        self.symbol_in_scope(&scope, name, tls)
    }
    pub fn symbol_in_scope(&self, scope: &[usize], name: &str, tls: &[u32]) -> Result<u32> {
        for &index in scope {
            if let Some(export) = self.libraries[index].metadata.exports().get(name) {
                if export
                    .flags
                    .intersects(SymbolFlags::VISIBILITY_HIDDEN | SymbolFlags::BINDING_LOCAL)
                {
                    continue;
                }
                return match export.ty {
                    ExternType::Function(_) => self.target_address(
                        &BindingTarget::Function {
                            module: index,
                            index: export.index,
                            slot: None,
                        },
                        tls,
                    ),
                    ExternType::Global(_) => self.address(
                        index,
                        export.index,
                        export.offset,
                        export.flags.contains(SymbolFlags::TLS),
                        export.flags.contains(SymbolFlags::ABSOLUTE),
                        tls,
                    ),
                    _ => Err(failure("symbol is not a function or data")),
                };
            }
        }
        Err(failure(format!("missing symbol {name}")))
    }
}
/// Deferred calls are not function identities: reject address-taking and every
/// element form, including the inactive segments, which no placement lists.
fn deferred_identity(lib: &Library, ordinal: usize) -> Result<bool> {
    let function = lib
        .metadata
        .imports()
        .iter()
        .take(ordinal)
        .filter(|import| matches!(import.ty, ExternType::Function(_)))
        .count() as u32;
    if lib.slots.contains_key(&function)
        || lib
            .metadata
            .exports()
            .values()
            .any(|export| export.index == function && matches!(export.ty, ExternType::Function(_)))
    {
        return Ok(true);
    }
    // Only a library defers an import, and a library is read from its bytes.
    if lib.source.is_empty() {
        return Err(failure("a deferred import needs its module's bytes"));
    }
    let references = |reader: wasmparser::OperatorsReader<'_>| -> Result<bool> {
        for op in reader {
            if matches!(op.map_err(failure)?, Operator::RefFunc { function_index } if function_index == function)
            {
                return Ok(true);
            }
        }
        Ok(false)
    };
    for payload in Parser::new(0).parse_all(&lib.source) {
        match payload.map_err(failure)? {
            Payload::ElementSection(section) => {
                for element in section {
                    match element.map_err(failure)?.items {
                        wasmparser::ElementItems::Functions(items) => {
                            for index in items {
                                if index.map_err(failure)? == function {
                                    return Ok(true);
                                }
                            }
                        }
                        wasmparser::ElementItems::Expressions(_, items) => {
                            for expr in items {
                                if references(expr.map_err(failure)?.get_operators_reader())? {
                                    return Ok(true);
                                }
                            }
                        }
                    }
                }
            }
            Payload::GlobalSection(section) => {
                for global in section {
                    if references(global.map_err(failure)?.init_expr.get_operators_reader())? {
                        return Ok(true);
                    }
                }
            }
            Payload::TableSection(section) => {
                for table in section {
                    if let wasmparser::TableInit::Expr(expr) = table.map_err(failure)?.init
                        && references(expr.get_operators_reader())?
                    {
                        return Ok(true);
                    }
                }
            }
            Payload::CodeSectionEntry(body)
                if references(body.get_operators_reader().map_err(failure)?)? =>
            {
                return Ok(true);
            }
            _ => {}
        }
    }
    Ok(false)
}

/// The literal values of a library's base imports, to evaluate where its element segments go
/// before the engine instantiates it. Every other imported global reads as zero here.
pub(super) fn infrastructure(lib: &Library, stack: u32, tls: u32) -> BTreeMap<u32, u64> {
    let mut index = 0;
    let mut globals = BTreeMap::new();
    for import in lib.metadata.imports() {
        if matches!(import.ty, ExternType::Global(_)) {
            globals.insert(
                index,
                u64::from(match import.name.as_str() {
                    "__memory_base" => lib.base,
                    "__table_base" => lib.table,
                    "__stack_pointer" => stack,
                    "__tls_base" => tls,
                    _ => 0,
                }),
            );
            index += 1;
        }
    }
    globals
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_helper_name_must_export_the_linkers_function() {
        // The loader calls these by name: a global, or a function of another type, is not one.
        for wat in [
            "(module (global (export \"__wasm_init_tls\") i32 (i32.const 0)))",
            "(module (func (export \"__wasm_call_ctors\") (param i32)))",
            "(module (func (export \"__wasm_apply_data_relocs\") (result i32) i32.const 0))",
        ] {
            let source = crate::tests::bytes(wat, [0; 4], &[], &[], &[]);
            assert!(Library::new(source, None).is_err(), "{wat}");
        }
        let helpers = r#"(module
            (func (export "__wasm_init_tls") (param i32))
            (func (export "__wasm_apply_data_relocs"))
            (func (export "__wasm_apply_tls_relocs"))
            (func (export "__wasm_call_ctors")))"#;
        let source = crate::tests::bytes(helpers, [0; 4], &[], &[], &[]);
        assert!(Library::new(source, None).is_ok());
    }

    fn lazy_library(wat: &str) -> Library {
        Library::new(crate::tests::bytes(wat, [0; 4], &[], &[], &[]), None).unwrap()
    }
    #[test]
    fn mixed_import_indices_include_only_functions_and_preserve_sparse_fixups() {
        let mut graph = missing_direct();
        let library = lazy_library(
            r#"(module
            (import "env" "g" (global i32))
            (import "env" "a" (func))
            (import "env" "mem" (memory 1))
            (import "env" "b" (func))
            (func))"#,
        );
        assert_eq!(&*library.function_imports, &[1, 3]);
        assert!(Arc::ptr_eq(
            &library.function_imports,
            &library.clone().function_imports
        ));
        graph.libraries[1] = library;
        assert!(graph.function_definition(1, 0).is_err());
        assert_eq!(graph.function_definition(1, 2).unwrap(), (1, 2));
        assert!(graph.function_definition(1, 3).is_err());
        assert!(graph.function_definition(usize::MAX, 0).is_err());
        let host = |import| Fixup {
            module: 1,
            import,
            kind: crate::FixupKind::Host,
            target: BindingTarget::Host,
        };
        graph.libraries[1].fixups = vec![host(3)];
        assert_eq!(graph.function_definition(1, 1).unwrap(), (1, 1));
        assert!(graph.function_definition(1, 0).is_err());
        graph.libraries[1].fixups = (0..4).map(host).collect();
        assert_eq!(graph.function_definition(1, 0).unwrap(), (1, 0));
        graph.libraries[1].fixups[3].target = BindingTarget::Function {
            module: 2,
            index: 0,
            slot: None,
        };
        assert!(graph.function_definition(1, 1).is_err());
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    #[ignore = "run via benchmarks/wlk/wasix_imports.py"]
    fn measure_function_imports() {
        use std::{hint::black_box, io::Write, time::Instant};

        let mode = std::env::var("UNIFIED_LOOKUP").ok();
        let indexed = mode.as_deref() != Some("scan");
        let mut source = String::from("(module");
        for i in 0..1024 {
            source.push_str(&format!(
                r#"(import "env" "g{i}" (global i32))(import "env" "f{i}" (func))"#
            ));
        }
        source.push_str(&"(func)".repeat(1024));
        source.push(')');
        let begin = Instant::now();
        let mut library = lazy_library(&source);
        library.fixups = (0..library.metadata.imports().len())
            .map(|import| Fixup {
                module: 0,
                import,
                kind: crate::FixupKind::Host,
                target: BindingTarget::Host,
            })
            .collect();
        let setup = begin.elapsed().as_nanos();
        let mut results = vec![0; library.metadata.functions.len()];
        let mut times = Vec::new();
        for _ in 0..33 {
            let start = Instant::now();
            for (i, out) in results.iter_mut().enumerate() {
                let lib = black_box(&library);
                let fixup = if indexed {
                    lib.function_imports.get(i).and_then(|n| lib.fixup(*n))
                } else {
                    lib.metadata
                        .imports()
                        .iter()
                        .enumerate()
                        .filter(|(_, entry)| matches!(entry.ty, ExternType::Function(_)))
                        .nth(i)
                        .and_then(|(n, _)| lib.fixups.iter().find(|f| f.import == n))
                };
                *out = fixup.map_or(0, |f| f.import + 1);
            }
            times.push(start.elapsed().as_nanos());
            for (i, value) in results.iter().enumerate() {
                assert_eq!(*value, if i < 1024 { i * 2 + 2 } else { 0 });
            }
        }
        println!("LOOKUP [{setup},{times:?},{results:?}]");
        std::io::stdout().flush().unwrap();
        // The driver samples this process while the library is resident.
        if mode.is_some() {
            std::io::stdin().read_line(&mut String::new()).unwrap();
        }
        black_box(library);
    }

    fn missing_direct() -> Graph {
        Graph {
            closures: Default::default(),
            host_imports: None,
            libraries: vec![
                lazy_library("(module)"),
                lazy_library(r#"(module (import "env" "f" (func (param i32) (result i32))))"#),
            ],
            global: vec![0],
            cursor: 3,
            initialization: vec![0],
        }
    }
    fn append_library(graph: &mut Graph, wat: &str) -> usize {
        let index = graph.libraries.len();
        graph.libraries.push(lazy_library(wat));
        graph.assign_slots(index).unwrap();
        index
    }
    #[test]
    fn export_slots_follow_name_order_and_advance_only_for_new_functions() {
        let mut graph = missing_direct();
        let source = crate::tests::bytes(
            r#"(module
                (import "env" "__indirect_function_table" (table 3 funcref))
                (global (export "0") i32 (i32.const 7))
                (func (export "z") (export "b"))
                (func (export "a"))
                (func $placed (export "c"))
                (elem (i32.const 3) func $placed))"#,
            [0, 0, 1, 0],
            &[],
            &[],
            &[],
        );
        graph.libraries[1] = Library::new(source, None).unwrap();
        graph.cursor = u32::MAX - 2;
        graph.assign_slots(1).unwrap();
        let slots = BTreeMap::from([(0, u32::MAX - 1), (1, u32::MAX - 2), (2, 3)]);
        assert_eq!(*graph.libraries[1].slots, slots);
        assert_eq!(graph.cursor, u32::MAX);
        let error = graph.assign_slots(1).unwrap_err();
        assert!(error.to_string().contains("table overflow"));
        assert_eq!(*graph.libraries[1].slots, slots);
        assert_eq!(graph.cursor, u32::MAX);
    }

    #[cfg(all(feature = "sys", not(target_arch = "wasm32")))]
    mod slot_layout {
        use super::*;
        use crate::runtime::{DylinkCache, DylinkCacheConfig, policy::NativePolicy};

        fn source() -> Vec<u8> {
            crate::tests::bytes(
                r#"(module
                    (import "env" "__indirect_function_table" (table 16 funcref))
                    (import "env" "__table_base" (global $table i32))
                    (import "env" "__memory_base" (global $base i32))
                    (func $placed)
                    (func (export "a"))
                    (func (export "b"))
                    (elem (global.get $table) func $placed)
                    (elem (global.get $base) func $placed))"#,
                [0, 0, 2, 0],
                &[],
                &[],
                &[],
            )
        }

        fn template() -> Library {
            let mut library = Library::new(source(), None).unwrap();
            library.base = 4;
            library.prepare_for_cache(usize::MAX);
            library
        }

        fn assign(library: &Library, cursor: u32) -> Graph {
            let mut graph = missing_direct();
            graph.libraries[1] = library.clone();
            graph.cursor = cursor;
            graph.assign_slots(1).unwrap();
            graph
        }

        #[test]
        fn reuse_requires_both_bases_and_cursor_even_when_libraries_move() {
            let library = template();
            let first = assign(&library, 6);
            let original = &first.libraries[1];
            assert_eq!(*original.placed, BTreeMap::from([(3, 0), (4, 0)]));
            assert_eq!(*original.slots, BTreeMap::from([(0, 3), (1, 6), (2, 7)]));

            let mut changed = library.clone();
            changed.base = 3;
            assert_eq!(
                *assign(&changed, 6).libraries[1].placed,
                BTreeMap::from([(3, 0)])
            );
            changed = library.clone();
            changed.table = 4;
            assert_eq!(
                *assign(&changed, 6).libraries[1].placed,
                BTreeMap::from([(4, 0)])
            );
            assert_eq!(assign(&library, 7).libraries[1].slots[&1], 7);

            let mut reordered = missing_direct();
            reordered.libraries[1] = lazy_library(r#"(module (func (export "earlier")))"#);
            reordered.assign_slots(1).unwrap();
            changed.table = reordered.cursor;
            changed.base = changed.table + 1;
            reordered.cursor += changed.metadata.memory_info().table_size;
            reordered.libraries.push(changed);
            reordered.assign_slots(2).unwrap();
            assert_eq!(
                *reordered.libraries[2].placed,
                BTreeMap::from([(4, 0), (5, 0)])
            );
            assert_eq!(reordered.cursor, 8);

            let hit = assign(&library, 6);
            assert!(Arc::ptr_eq(&original.slots, &hit.libraries[1].slots));
            assert!(Arc::ptr_eq(&original.placed, &hit.libraries[1].placed));
            assert_eq!(hit.cursor, 8);
        }

        #[test]
        fn failed_assignments_and_replaced_metadata_cannot_publish_or_reuse_a_layout() {
            let library = template();
            let cell = &library.slot_cache.as_ref().unwrap().ready;
            let mut other = library.clone();
            other.metadata = lazy_library(r#"(module (func (export "x")))"#).metadata;
            assert_eq!(assign(&other, 6).cursor, 7);
            let mut graph = missing_direct();
            graph.libraries[1] = library.clone();
            graph.cursor = u32::MAX - 1;
            assert!(graph.assign_slots(1).is_err());
            assert_eq!(graph.cursor, u32::MAX);
            assert!(graph.libraries[1].slots.is_empty());
            assert!(cell.get().is_none());

            let first = assign(&library, 6);
            assert_eq!(assign(&other, 6).cursor, 7);
            let mut staged = first.clone();
            staged.libraries[1].base = 5; // Outside the reservation.
            staged.cursor = 6;
            assert!(staged.assign_slots(1).is_err());
            assert!(Arc::ptr_eq(
                &first.libraries[1].placed,
                &staged.libraries[1].placed
            ));
            staged.libraries[1].base = 4;
            staged.cursor = 7;
            staged.assign_slots(1).unwrap();
            assert_eq!(staged.libraries[1].slots[&1], 7);
            drop(staged); // Roll back the unpublished graph.
            assert_eq!(first.libraries[1].slots[&1], 6);
            let retried = assign(&library, 6);
            assert!(Arc::ptr_eq(
                &first.libraries[1].slots,
                &retried.libraries[1].slots
            ));
            assert_eq!(retried.cursor, 8);
        }

        #[test]
        fn concurrent_first_assignments_keep_their_own_cursor_and_one_ready_layout() {
            let library = template();
            let begin = std::sync::Barrier::new(4);
            std::thread::scope(|scope| {
                for cursor in 5..9 {
                    let begin = &begin;
                    let mut graph = missing_direct();
                    graph.libraries[1] = library.clone();
                    graph.cursor = cursor;
                    scope.spawn(move || {
                        begin.wait();
                        graph.assign_slots(1).unwrap();
                        assert_eq!(graph.cursor, cursor + 2);
                        assert_eq!(graph.libraries[1].slots[&1], cursor);
                    });
                }
            });
            let ready = library.slot_cache.as_ref().unwrap().ready.get().unwrap();
            let hit = assign(&library, ready.incoming);
            assert!(Arc::ptr_eq(&ready.slots, &hit.libraries[1].slots));
            assert_eq!(hit.cursor, ready.incoming + 2);
        }

        #[test]
        fn exact_charge_retains_maps_tight_budget_keeps_metadata_and_eviction_releases_maps() {
            let image = wlk_syscalls::Image::shared(Arc::new(source()));
            let engine = wasmer::Engine::default().id();
            let cache = |max_bytes| {
                DylinkCache::new(DylinkCacheConfig {
                    max_bytes,
                    max_entries: Some(1),
                    ..Default::default()
                })
            };
            let prepare = |cache: &DylinkCache| {
                let mut library = cache
                    .prepare_library(&image, engine, &NativePolicy)
                    .unwrap();
                library.base = 4;
                library
            };

            let probe = cache(usize::MAX);
            drop(prepare(&probe));
            let full = probe.stats().bytes;
            let tight = cache(full - 1);
            let plain = prepare(&tight);
            assert!(plain.slot_cache.is_none());
            assert!(Arc::ptr_eq(&plain.metadata, &prepare(&tight).metadata));
            // Two reserved slots in each map plus two exported functions.
            let maps = 2 * size_of::<BTreeMap<u32, u32>>();
            let nodes = 6 * 12 * size_of::<(u32, u32, usize)>();
            assert!(full - tight.stats().bytes >= size_of::<SlotCache>() + maps + nodes);
            let too_small = cache(tight.stats().bytes - 1);
            assert!(prepare(&too_small).slot_cache.is_none());
            assert_eq!(too_small.stats().entries, 0);

            let exact = cache(full);
            let first = assign(&prepare(&exact), 6);
            let slots = Arc::downgrade(&first.libraries[1].slots);
            drop(first);
            let hit = assign(&prepare(&exact), 6);
            assert!(Arc::ptr_eq(
                &slots.upgrade().unwrap(),
                &hit.libraries[1].slots
            ));
            assert_eq!(exact.stats().bytes, full);
            let replacement = wlk_syscalls::Image::shared(Arc::new(source()));
            exact
                .prepare_library(&replacement, engine, &NativePolicy)
                .unwrap();
            assert_eq!(exact.stats().evictions, 1);
            assert_eq!(hit.libraries[1].slots[&1], 6);
            drop(hit);
            assert!(slots.upgrade().is_none());
        }
    }

    #[test]
    fn unpublished_dependency_order_preserves_old_handles_and_terminates_cycles() {
        let mut graph = missing_direct();
        graph.libraries.push(lazy_library("(module)"));
        graph.libraries.push(lazy_library("(module)"));
        graph.libraries[0].table = 99;
        graph.libraries[1].request = b"root".to_vec();
        graph.libraries[2].request = b"dependency".to_vec();
        graph.libraries[3].request = b"leaf".to_vec();
        graph.libraries[1].dependencies = vec![2, 3];
        graph.libraries[2].dependencies = vec![1];
        graph.global = vec![0, 1];
        graph.initialization = vec![0];
        assert_eq!(graph.dependencies_first(1), vec![0, 3, 1, 2]);
        assert_eq!(graph.libraries[0].table, 99);
        assert_eq!(graph.libraries[1].request, b"dependency");
        assert_eq!(graph.libraries[2].request, b"leaf");
        assert_eq!(graph.libraries[3].request, b"root");
        assert_eq!(graph.libraries[3].dependencies, vec![1, 2]);
        assert_eq!(graph.libraries[1].dependencies, vec![3]);
        assert_eq!(graph.global, vec![0, 3]);
        assert_eq!(graph.initialization, vec![0]);
    }

    #[test]
    fn lazy_defers_only_missing_strong_direct_edges_with_stable_import_ordinal_slots() {
        let mut graph = missing_direct();
        graph.libraries[1] = lazy_library(
            r#"(module
            (import "env" "__memory_base" (global i32))
            (import "wasixv2" "host" (func))
            (import "env" "f" (func (param i32) (result i32))))"#,
        );
        assert!(
            graph
                .clone()
                .seal(1, 1)
                .unwrap_err()
                .to_string()
                .contains("MissingSymbol")
        );
        graph.seal_lazy(1, 1).unwrap();
        let edge = graph.libraries[1].lazy[&2].clone();
        assert_eq!(
            edge,
            LazyFunction {
                slot: 3,
                root: 1,
                target: None
            }
        );
        assert_eq!(graph.libraries[1].fixups[2].target, BindingTarget::Deferred);
        assert_eq!(graph.cursor, 4);
        assert!(graph.function_definition(1, 1).is_err());
        graph.seal(1, 2).unwrap();
        assert_eq!(graph.libraries[1].lazy[&2], edge);
        assert_eq!(graph.cursor, 4, "retry must not allocate another slot");
        for cursor in [0, u32::MAX] {
            let mut invalid = missing_direct();
            invalid.cursor = cursor;
            assert!(invalid.seal_lazy(1, 1).is_err());
        }
    }
    #[test]
    fn deferred_dependency_keeps_the_requested_lookup_group() {
        let root = Library::new(
            crate::tests::bytes("(module)", [0; 4], &["dep"], &[], &[]),
            None,
        )
        .unwrap();
        let mut graph = missing_direct();
        graph.libraries.push(graph.libraries[1].clone());
        graph.libraries[1] = root;
        graph.libraries[1].dependencies = vec![2];
        graph.seal_lazy(1, 1).unwrap();
        assert_eq!(graph.libraries[2].lazy[&0].root, 1);
        assert_eq!(graph.libraries[2].lazy[&0].target, None);
        let unrelated = append_library(
            &mut graph,
            r#"(module (func (export "f") (param i32) (result i32) local.get 0))"#,
        );
        graph.seal(unrelated, unrelated).unwrap();
        assert_eq!(graph.libraries[2].lazy[&0].target, None);
    }

    #[test]
    fn unrelated_local_definition_does_not_resolve_until_global_promotion_then_freezes() {
        let mut graph = missing_direct();
        graph.seal_lazy(1, 1).unwrap();
        let slot = graph.libraries[1].lazy[&0].slot;
        let provider = append_library(
            &mut graph,
            r#"(module (func (export "f") (param i32) (result i32) local.get 0))"#,
        );
        graph.seal(provider, provider).unwrap();
        assert_eq!(graph.libraries[1].lazy[&0].target, None);
        assert_eq!(graph.libraries[1].fixups[0].target, BindingTarget::Deferred);
        graph.global.push(provider);
        graph.seal(provider, graph.libraries.len()).unwrap();
        assert_eq!(
            graph.libraries[1].lazy[&0],
            LazyFunction {
                slot,
                root: 1,
                target: Some((provider, 0))
            }
        );
        assert!(matches!(graph.libraries[1].fixups[0].target,
            BindingTarget::Function { module, index: 0, slot: None } if module == provider));
        let frozen = graph.libraries[1].fixups.clone();
        let incompatible = append_library(&mut graph, "(module (func (export \"f\")))");
        // Deliberately change current lookup priority: even a now-incompatible first
        // definition must not cause a resolved edge to be looked up or typechecked again.
        graph.global.insert(1, incompatible);
        graph.seal_lazy(incompatible, incompatible).unwrap();
        assert_eq!(graph.libraries[1].fixups, frozen);
        assert_eq!(graph.libraries[1].lazy[&0].slot, slot);
        assert_eq!(graph.libraries[1].lazy[&0].target, Some((provider, 0)));
    }
    #[test]
    fn lazy_retry_typechecks_first_visible_definition_without_mutating_old_binding() {
        let mut graph = missing_direct();
        graph.seal_lazy(1, 1).unwrap();
        let original = graph.libraries[1].lazy.clone();
        let wrong = append_library(&mut graph, "(module (func (export \"f\")))");
        graph.global.push(wrong);
        assert!(
            graph
                .seal(wrong, wrong)
                .unwrap_err()
                .to_string()
                .contains("TypeMismatch")
        );
        assert_eq!(graph.libraries[1].lazy, original);
        assert_eq!(graph.libraries[1].fixups[0].target, BindingTarget::Deferred);
    }
    #[test]
    fn old_now_imports_are_not_revalidated_when_lazy_edges_are_retried() {
        let mut graph = missing_direct();
        graph.libraries[1] = lazy_library(
            r#"(module
            (import "env" "f" (func (param i32) (result i32)))
            (func (export "f") (param i32) (result i32) local.get 0))"#,
        );
        graph.assign_slots(1).unwrap();
        graph.seal(1, 1).unwrap();
        let frozen = graph.libraries[1].fixups.clone();
        let wrong = append_library(&mut graph, "(module (func (export \"f\")))");
        graph.seal(wrong, wrong).unwrap();
        graph.global.push(wrong);
        assert!(
            graph.plan(1, 0).is_err(),
            "fresh planning would see an incompatible global"
        );
        graph.seal_lazy(1, graph.libraries.len()).unwrap();
        assert_eq!(graph.libraries[1].fixups, frozen);
        assert!(graph.libraries[1].lazy.is_empty());
    }
    #[test]
    fn lazy_rejects_missing_got_but_keeps_existing_weak_zero_policy() {
        for namespace in ["GOT.func", "GOT.mem"] {
            let mut graph = missing_direct();
            graph.libraries[1] = lazy_library(&format!(
                "(module (import \"{namespace}\" \"missing\" (global (mut i32))))"
            ));
            assert!(
                graph
                    .seal_lazy(1, 1)
                    .unwrap_err()
                    .to_string()
                    .contains("MissingSymbol")
            );
        }
        let mut graph = missing_direct();
        graph.libraries[1] = Library::new(
            crate::tests::bytes(
                r#"(module (import "env" "f" (func (param i32) (result i32))))"#,
                [0; 4],
                &[],
                &[],
                &[(
                    "env",
                    "f",
                    SymbolFlags::BINDING_WEAK | SymbolFlags::UNDEFINED,
                )],
            ),
            None,
        )
        .unwrap();
        graph.seal_lazy(1, 1).unwrap();
        assert_eq!(graph.libraries[1].fixups[0].target, BindingTarget::WeakZero);
        assert!(graph.libraries[1].lazy.is_empty());
    }
    #[test]
    fn deferred_imports_cannot_supply_export_element_or_ref_func_identities() {
        for use_ in [
            r#"(export "alias" (func $f))"#,
            r#"(table 4 funcref) (elem (i32.const 3) $f)"#,
            r#"(elem func $f)"#,
            r#"(elem declare func $f)"#,
            r#"(elem funcref (ref.func $f))"#,
            r#"(elem declare funcref (ref.func $f))"#,
            r#"(global funcref (ref.func $f)) (func ref.func $f drop)"#,
        ] {
            let mut graph = missing_direct();
            graph.libraries[1] = lazy_library(&format!(
                r#"(module (import "env" "missing" (func $f)) {use_})"#
            ));
            assert!(
                graph
                    .seal_lazy(1, 1)
                    .unwrap_err()
                    .to_string()
                    .contains("concrete exported or referenced identity"),
                "{use_}"
            );
        }
        let mut alias = missing_direct();
        alias.libraries[1] =
            lazy_library(r#"(module (import "env" "f" (func $f)) (export "f" (func $f)))"#);
        assert!(
            alias
                .seal_lazy(1, 1)
                .unwrap_err()
                .to_string()
                .contains("alias cycle")
        );
    }

    #[test]
    fn native_policy_keeps_hidden_tls_exports_private() {
        let source = crate::tests::bytes(
            r#"(module (global (export "errno") i32 (i32.const 0)))"#,
            [0; 4],
            &[],
            &[("errno", SymbolFlags::VISIBILITY_HIDDEN | SymbolFlags::TLS)],
            &[],
        );
        let main = Library::with_policy(source.clone(), None, &super::super::policy::NativePolicy)
            .unwrap();
        let side = lazy_library(r#"(module (import "GOT.mem" "errno" (global (mut i32))))"#);
        let mut graph = Graph {
            closures: Default::default(),
            host_imports: None,
            libraries: vec![main, side],
            global: vec![0],
            cursor: 3,
            initialization: vec![0, 1],
        };
        assert!(graph.plan(1, 0).unwrap_err().to_string().contains("errno"));
        assert!(graph.symbol(0, "errno", &[4096, 0]).is_err());

        graph.libraries[0] = Library::with_visibility(source, None, false).unwrap();
        assert!(graph.plan(1, 0).is_ok());
        assert!(graph.symbol(0, "errno", &[4096, 0]).is_err());
    }

    #[test]
    fn main_tls_lookup_uses_store_base_but_early_relocations_stay_rejected() {
        let main = Library::new(
            crate::tests::bytes(
                r#"(module (global (export "value") i32 (i32.const 8)))"#,
                [0; 4],
                &[],
                &[("value", SymbolFlags::TLS)],
                &[],
            ),
            None,
        )
        .unwrap();
        let graph = Graph {
            closures: Default::default(),
            host_imports: None,
            libraries: vec![main],
            global: vec![0],
            cursor: 3,
            initialization: vec![0],
        };
        assert_eq!(graph.symbol(0, "value", &[2048]).unwrap(), 2056);
        assert_eq!(graph.symbol(0, "value", &[4096]).unwrap(), 4104);
        for bases in [&[][..], &[0][..], &[u32::MAX - 7][..]] {
            assert!(graph.symbol(0, "value", bases).is_err());
        }
        let target = BindingTarget::Data {
            module: 0,
            index: 0,
            offset: Some(8),
            tls: true,
            absolute: false,
        };
        assert!(
            graph
                .target_address(&target, &[2048])
                .unwrap_err()
                .to_string()
                .contains("post-libc binding")
        );
    }

    #[test]
    fn function_aliases_require_a_concrete_typed_definition_and_canonical_slot() {
        let library = |wat: &str| {
            Library::new(crate::tests::bytes(wat, [0; 4], &[], &[], &[]), None).unwrap()
        };
        let mut graph = Graph {
            closures: Default::default(),
            host_imports: None,
            libraries: vec![
                library("(module)"),
                library(
                    r#"(module (import "env" "f" (func $f (param i32) (result i32))) (export "f" (func $f)))"#,
                ),
            ],
            global: vec![0],
            cursor: 3,
            initialization: vec![0],
        };
        graph.libraries[1].dependencies = vec![];
        // A self-re-export is not an actual NOW definition.
        assert!(
            graph
                .seal(1, 1)
                .unwrap_err()
                .to_string()
                .contains("alias cycle")
        );
        graph.libraries.push(library(
            "(module (func (export \"f\") (param i32) (result i32) local.get 0))",
        ));
        graph.libraries[1].fixups[0].target = BindingTarget::Function {
            module: 2,
            index: 0,
            slot: None,
        };
        graph.assign_slots(2).unwrap();
        let slot = graph.libraries[2].slots[&0];
        assert_eq!(graph.function_definition(1, 0).unwrap(), (2, 0));
        assert_eq!(graph.symbol(1, "f", &[0; 3]).unwrap(), slot);
        Arc::make_mut(&mut graph.libraries[2].metadata).functions[0] =
            wasmparser::FuncType::new([], []);
        assert!(
            graph
                .function_definition(1, 0)
                .unwrap_err()
                .to_string()
                .contains("signature mismatch")
        );
    }

    #[test]
    fn empty_tls_needs_no_alignment_but_nonempty_tls_requires_a_power_of_two() {
        let library = |size, align| {
            Library::new(
                crate::tests::bytes(
                    &format!(
                        "(module (global (export \"__tls_size\") i32 (i32.const {size})) (global (export \"__tls_align\") i32 (i32.const {align})))"
                    ),
                    [0; 4],
                    &[],
                    &[],
                    &[],
                ),
                None,
            )
        };
        for align in [0, 3] {
            let empty = library(0, align).unwrap();
            assert_eq!((empty.tls_size, empty.tls_align), (0, 1));
            assert!(library(4, align).is_err());
        }
        let nonempty = library(4, 4).unwrap();
        assert_eq!((nonempty.tls_size, nonempty.tls_align), (4, 4));
    }

    #[test]
    fn later_global_definitions_do_not_revalidate_previously_bound_weak_imports() {
        let library = |wat: &str, imports: &[(&str, &str, SymbolFlags)]| {
            Library::new(crate::tests::bytes(wat, [0; 4], &[], &[], imports), None).unwrap()
        };
        let mut graph = Graph {
            closures: Default::default(),
            host_imports: None,
            libraries: vec![
                library("(module)", &[]),
                library(
                    "(module (import \"GOT.mem\" \"late\" (global (mut i32))))",
                    &[(
                        "env",
                        "late",
                        SymbolFlags::UNDEFINED | SymbolFlags::BINDING_WEAK,
                    )],
                ),
            ],
            global: vec![0, 1],
            cursor: 3,
            initialization: vec![0],
        };
        graph.seal(1, 1).unwrap();
        assert_eq!(graph.libraries[1].fixups[0].target, BindingTarget::WeakZero);
        graph
            .libraries
            .push(library("(module (func (export \"late\")))", &[]));
        graph.global.push(2);
        assert!(graph.plan(2, 0).is_err());
        graph.seal(2, 2).unwrap();
        assert_eq!(graph.libraries[1].fixups[0].target, BindingTarget::WeakZero);
    }

    #[test]
    fn future_stores_replay_all_local_groups_and_preserve_original_now_bindings() {
        let library = |wat: &str| {
            Library::new(crate::tests::bytes(wat, [0; 4], &[], &[], &[]), None).unwrap()
        };
        let mut graph = Graph {
            closures: Default::default(),
            host_imports: None,
            libraries: vec![
                library("(module)"),
                library("(module (import \"env\" \"choice\" (func)) (func (export \"choice\")))"),
            ],
            global: vec![0],
            cursor: 3,
            initialization: vec![0],
        };
        graph.seal(1, 1).unwrap();
        assert!(matches!(
            graph.libraries[1].fixups[0].target,
            BindingTarget::Function { module: 1, .. }
        ));
        graph
            .libraries
            .push(library("(module (func (export \"choice\")))"));
        graph.global.push(2);
        graph.seal(2, 2).unwrap();
        // Replanning the latest root alone omits the earlier local group entirely.
        assert!(!graph.plan(2, 0).unwrap().initialization_order.contains(&1));
        assert_eq!(graph.initialization, [0, 1, 2]);
        // A later global definition must not change a prior NOW import on a new peer.
        assert!(matches!(
            graph.libraries[1].fixups[0].target,
            BindingTarget::Function { module: 1, .. }
        ));
    }
}

use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
};

use wasm_encoder::Encode;
use wasmparser::{
    BinaryReader, DataKind, Dylink0SectionReader, Dylink0Subsection, ElementItems, ElementKind,
    ExternalKind, FuncType, GlobalType, MemoryType, Operator, Parser, Payload, SymbolFlags,
    TableType, TypeRef, ValType, Validator,
};

use crate::PlanError;

/// A fully typed core wasm import/export. Module-local type indices are not compared.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExternType {
    Function(FuncType),
    Global(GlobalType),
    Memory(MemoryType),
    Table(TableType),
    Tag(FuncType),
}

/// One import, in wasm import-section order (including host-supplied imports).
#[derive(Clone, Debug)]
pub struct Import {
    pub module: String,
    pub name: String,
    pub ty: ExternType,
    pub flags: SymbolFlags,
}

/// One export. `index` is in its wasm kind's index space, not a guest function pointer.
#[derive(Clone, Debug)]
pub struct Export {
    pub index: u32,
    pub ty: ExternType,
    pub flags: SymbolFlags,
    /// Literal i32 initializer if known; imported/global.get/extended initializers are deferred.
    /// Whether this is data-relative, TLS-relative or absolute is in `flags`.
    pub offset: Option<u32>,
}

/// Validated wasm32 module metadata. Unknown dylink subsections are retained, not interpreted.
#[derive(Clone, Debug)]
pub struct Module {
    pub(crate) memory: wasmparser::MemInfo,
    #[cfg(all(feature = "sys", not(target_arch = "wasm32")))]
    pub(crate) memory_types: Vec<MemoryType>,
    pub(crate) needed: Vec<String>,
    runtime_path: Vec<String>,
    pub(crate) imports: Vec<Import>,
    pub(crate) functions: Vec<FuncType>,
    pub(crate) exports: BTreeMap<String, Export>,
    pub(crate) honor_export_visibility: bool,
    unknown: Vec<(u8, Vec<u8>)>,
    omitted_weak_imports: BTreeMap<(String, String), SymbolFlags>,
    start: Option<u32>,
    /// The active element segments.
    elements: Vec<Segment>,
    /// The first export name of each exported function.
    function_names: FunctionNames,
    /// Tables the module defines itself.
    pub(crate) defined_tables: u32,
    /// How each global the module defines starts.
    initial: Vec<Initial>,
}

/// The first alias of each exported function, indexed directly when the
/// range (including holes) fits in the existing map's key/value storage.
#[derive(Clone, Debug)]
enum FunctionNames {
    Sparse(BTreeMap<u32, String>),
    Dense {
        first: u32,
        names: Box<[Option<Box<str>>]>,
        #[cfg(all(feature = "sys", not(target_arch = "wasm32")))]
        charge: usize,
    },
}

impl FunctionNames {
    fn new(names: BTreeMap<u32, String>) -> Self {
        let Some(((&first, _), (&last, _))) = names.first_key_value().zip(names.last_key_value())
        else {
            return Self::Sparse(names);
        };
        let budget = names.len().saturating_mul(size_of::<(u32, String)>());
        let max_offset = (last - first) as usize;
        let mut slots = Vec::new();
        // Check the offset before adding one, even for a full u32 span.
        if max_offset >= budget / size_of::<Option<Box<str>>>()
            || slots.try_reserve_exact(max_offset + 1).is_err()
        {
            return Self::Sparse(names);
        }
        #[cfg(all(feature = "sys", not(target_arch = "wasm32")))]
        let charge = Self::tree_bytes(&names);
        slots.resize_with(max_offset + 1, || None);
        for (index, name) in names {
            slots[(index - first) as usize] = Some(name.into_boxed_str());
        }
        Self::Dense {
            first,
            names: slots.into_boxed_slice(),
            #[cfg(all(feature = "sys", not(target_arch = "wasm32")))]
            charge,
        }
    }

    // Keep the original conservative admission charge when compacting.
    #[cfg(all(feature = "sys", not(target_arch = "wasm32")))]
    fn tree_bytes(names: &BTreeMap<u32, String>) -> usize {
        names
            .values()
            .map(|name| 12 * size_of::<(u32, String, usize)>() + name.capacity())
            .sum()
    }
}

/// How a defined global starts, as far as the planner follows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Initial {
    Const(u64),
    /// Another global's value: an import of the module.
    Global(u32),
    Other,
}

/// What a module's sections say, before its `dylink.0` flags are applied to it.
struct Raw {
    functions: Vec<FuncType>,
    /// Every global's type, and its initializer if that is one `i32.const`.
    globals: Vec<(GlobalType, Option<u32>)>,
    tables: Vec<TableType>,
    memories: Vec<MemoryType>,
    tags: Vec<FuncType>,
    imports: Vec<(String, String, ExternType)>,
    exports: Vec<(String, ExternalKind, u32)>,
    dylink: Option<Dylink>,
    start: Option<u32>,
    elements: Vec<Segment>,
    defined_tables: u32,
    initial: Vec<Initial>,
}

/// An active element segment: where it goes, and the functions it places.
#[derive(Clone, Debug)]
struct Segment {
    offset: Address,
    functions: Vec<Option<u32>>,
}

/// The slots one active element segment fills, as module-local function indices.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Placement {
    pub index: u32,
    pub functions: Vec<Option<u32>>,
}

impl Module {
    /// Validates a core module, requires exactly one `dylink.0` section and its memory-info
    /// subsection, and retains type information without compiling or evaluating initializers.
    /// GC/typed-reference signatures and wasm64 are not supported by this planner.
    pub fn parse(bytes: &[u8]) -> Result<Self, PlanError> {
        Validator::new().validate_all(bytes)?;
        let mut types = Vec::new();
        let mut functions = Vec::new();
        let mut globals = Vec::new();
        let mut tables = Vec::new();
        let mut memories = Vec::new();
        let mut tags = Vec::new();
        let mut raw_imports = Vec::new();
        let mut raw_exports = Vec::new();
        let mut dylink = None;
        let mut start = None;
        let mut elements = Vec::new();
        let mut defined_tables = 0;
        let mut initial = Vec::new();
        for payload in Parser::new(0).parse_all(bytes) {
            match payload? {
                Payload::Version {
                    encoding: wasmparser::Encoding::Module,
                    ..
                } => {}
                Payload::Version { .. } => return Err(PlanError::Unsupported("component")),
                Payload::TypeSection(section) => {
                    for ty in section.into_iter_err_on_gc_types() {
                        let ty = ty?;
                        if ty.params().iter().chain(ty.results()).any(|t| matches!(t, ValType::Ref(r) if !matches!(r.heap_type(), wasmparser::HeapType::Abstract { .. }))) {
                            return Err(PlanError::Unsupported("typed-reference signature"));
                        }
                        types.push(ty);
                    }
                }
                Payload::ImportSection(section) => {
                    for import in section.into_imports() {
                        let import = import?;
                        let ty = match import.ty {
                            TypeRef::FuncExact(_) => {
                                return Err(PlanError::Unsupported("exact function import"));
                            }
                            TypeRef::Func(i) => {
                                let ty = types[i as usize].clone();
                                functions.push(ty.clone());
                                ExternType::Function(ty)
                            }
                            TypeRef::Global(ty) => {
                                globals.push((ty, None));
                                ExternType::Global(ty)
                            }
                            TypeRef::Table(ty) => {
                                tables.push(ty);
                                ExternType::Table(ty)
                            }
                            TypeRef::Memory(ty) => {
                                memories.push(ty);
                                ExternType::Memory(ty)
                            }
                            TypeRef::Tag(ty) => {
                                let ty = types[ty.func_type_idx as usize].clone();
                                tags.push(ty.clone());
                                ExternType::Tag(ty)
                            }
                        };
                        raw_imports.push((import.module.to_owned(), import.name.to_owned(), ty));
                    }
                }
                Payload::FunctionSection(section) => {
                    for i in section {
                        functions.push(types[i? as usize].clone());
                    }
                }
                Payload::GlobalSection(section) => {
                    for global in section {
                        let global = global?;
                        let mut ops = global.init_expr.get_operators_reader();
                        let first = ops.read()?;
                        initial.push(match first {
                            Operator::I32Const { value } => Initial::Const(u64::from(value as u32)),
                            Operator::I64Const { value } => Initial::Const(value as u64),
                            Operator::GlobalGet { global_index } => Initial::Global(global_index),
                            _ => Initial::Other,
                        });
                        let offset = match (first, ops.read()?) {
                            (Operator::I32Const { value }, Operator::End) => Some(value as u32),
                            _ => None,
                        };
                        globals.push((global.ty, offset));
                    }
                }
                Payload::MemorySection(section) => {
                    for ty in section {
                        memories.push(ty?);
                    }
                }
                Payload::TableSection(section) => {
                    defined_tables = section.count();
                    for table in section {
                        tables.push(table?.ty);
                    }
                }
                // Every instance of the module would apply an active segment again, over
                // data its threads already changed. lld emits passive segments for a shared
                // memory, copied once by the module's start function.
                Payload::DataSection(section) => {
                    for data in section {
                        if matches!(data?.kind, DataKind::Active { .. }) {
                            return Err(PlanError::Unsupported(
                                "active data segment in a dynamic module",
                            ));
                        }
                    }
                }
                Payload::ElementSection(section) => {
                    for element in section {
                        if let Some(placement) = active_element(element?)? {
                            elements.push(placement);
                        }
                    }
                }
                Payload::TagSection(section) => {
                    for tag in section {
                        tags.push(types[tag?.func_type_idx as usize].clone());
                    }
                }
                Payload::ExportSection(section) => {
                    for export in section {
                        let export = export?;
                        raw_exports.push((export.name.to_owned(), export.kind, export.index));
                    }
                }
                Payload::StartSection { func, .. } => start = Some(func),
                Payload::CustomSection(section) if section.name() == "dylink.0" => {
                    if dylink.is_some() {
                        return Err(PlanError::Metadata("duplicate dylink.0 section"));
                    }
                    dylink = Some(parse_dylink(section.data(), section.data_offset())?);
                }
                _ => {}
            }
        }
        Self::assemble(Raw {
            functions,
            globals,
            tables,
            memories,
            tags,
            imports: raw_imports,
            exports: raw_exports,
            dylink,
            start,
            elements,
            defined_tables,
            initial,
        })
    }

    /// Applies a module's `dylink.0` flags to what its sections say.
    fn assemble(raw: Raw) -> Result<Self, PlanError> {
        let Raw {
            functions,
            globals,
            tables,
            memories,
            tags,
            imports: raw_imports,
            exports: raw_exports,
            dylink,
            start,
            elements,
            defined_tables,
            initial,
        } = raw;
        if memories.iter().any(|m| m.memory64) || tables.iter().any(|t| t.table64) {
            return Err(PlanError::Unsupported("wasm64"));
        }
        let Dylink {
            memory,
            needed,
            runtime_path,
            mut import_flags,
            mut export_flags,
            unknown,
        } = dylink.ok_or(PlanError::Metadata("missing dylink.0 section"))?;
        let mut imports = Vec::new();
        let mut consumed = BTreeSet::new();
        for (module, name, ty) in raw_imports {
            let direct = (module.clone(), name.clone());
            let semantic = ("env".to_string(), name.clone());
            let exact = import_flags.get(&direct).copied();
            let got = if matches!(module.as_str(), "GOT.mem" | "GOT.func") {
                import_flags.get(&semantic).copied()
            } else {
                None
            };
            if exact.zip(got).is_some_and(|(a, b)| a != b) {
                return Err(PlanError::Metadata("ambiguous GOT import flags"));
            }
            if exact.is_some() {
                consumed.insert(direct);
            }
            if got.is_some() {
                consumed.insert(semantic);
            }
            imports.push(Import {
                module,
                name,
                ty,
                flags: exact.or(got).unwrap_or_default(),
            });
        }
        for key in consumed {
            import_flags.remove(&key);
        }
        // lld/wasm/SyntheticSections.cpp:DylinkSection::writeBody emits all live
        // undefined weak symbols, including data resolved to zero without a wasm import.
        // Preserve those annotations; a dangling strong/non-undefined entry is malformed.
        if import_flags
            .values()
            .any(|flags| !flags.contains(SymbolFlags::UNDEFINED | SymbolFlags::BINDING_WEAK))
        {
            return Err(PlanError::Metadata(
                "dylink metadata names a missing import",
            ));
        }
        let mut exports = BTreeMap::new();
        let mut function_names = BTreeMap::new();
        for (name, kind, index) in raw_exports {
            let i = index as usize;
            let (ty, offset) = match kind {
                ExternalKind::FuncExact => {
                    return Err(PlanError::Unsupported("exact function export"));
                }
                ExternalKind::Func => (ExternType::Function(functions[i].clone()), None),
                ExternalKind::Global => (ExternType::Global(globals[i].0), globals[i].1),
                ExternalKind::Memory => (ExternType::Memory(memories[i]), None),
                ExternalKind::Table => (ExternType::Table(tables[i]), None),
                ExternalKind::Tag => (ExternType::Tag(tags[i].clone()), None),
            };
            let flags = export_flags.remove(&name).unwrap_or_default();
            if flags.contains(SymbolFlags::UNDEFINED) {
                return Err(PlanError::Metadata("export marked undefined"));
            }
            if kind == ExternalKind::Func {
                function_names.entry(index).or_insert_with(|| name.clone());
            }
            exports.insert(
                name,
                Export {
                    index,
                    ty,
                    flags,
                    offset,
                },
            );
        }
        if !export_flags.is_empty() {
            return Err(PlanError::Metadata(
                "dylink metadata names a missing export",
            ));
        }
        Ok(Self {
            memory,
            #[cfg(all(feature = "sys", not(target_arch = "wasm32")))]
            memory_types: memories,
            needed,
            runtime_path,
            imports,
            functions,
            exports,
            honor_export_visibility: true,
            unknown,
            omitted_weak_imports: import_flags,
            start,
            elements,
            function_names: FunctionNames::new(function_names),
            defined_tables,
            initial,
        })
    }

    /// The value every global starts with, given the values of the imported ones: a literal,
    /// or the imported global its initializer reads first.
    pub(crate) fn initial_globals(
        &self,
        mut globals: BTreeMap<u32, u64>,
    ) -> Result<BTreeMap<u32, u64>, PlanError> {
        let imported = |import: &&Import| matches!(import.ty, ExternType::Global(_));
        let first = self.imports.iter().filter(imported).count() as u32;
        for (index, initial) in (first..).zip(&self.initial) {
            let value = match initial {
                Initial::Const(value) => *value,
                Initial::Global(global) => *globals
                    .get(global)
                    .ok_or(PlanError::Unsupported("missing initializer global"))?,
                Initial::Other => return Err(PlanError::Unsupported("global initializer")),
            };
            globals.insert(index, value);
        }
        Ok(globals)
    }

    /// The name the module exports its function `index` by, if it exports it.
    pub(crate) fn function_name(&self, index: u32) -> Option<&str> {
        match &self.function_names {
            FunctionNames::Sparse(names) => names.get(&index).map(String::as_str),
            FunctionNames::Dense { first, names, .. } => {
                names.get(index.checked_sub(*first)? as usize)?.as_deref()
            }
        }
    }

    /// Where the engine puts the module's active element segments when it instantiates it,
    /// given the values of the globals their offsets read. Every slot must be inside `fresh`.
    pub(crate) fn placements(
        &self,
        globals: &BTreeMap<u32, u64>,
        fresh: &[Range<u64>],
    ) -> Result<Vec<Placement>, PlanError> {
        let mut result = Vec::new();
        for Segment { offset, functions } in &self.elements {
            let index = offset.value(globals)?;
            let end = u64::from(index) + functions.len() as u64;
            if !fresh
                .iter()
                .any(|range| u64::from(index) >= range.start && end <= range.end)
            {
                return Err(PlanError::Unsupported(
                    "element segment outside the module's table reservation",
                ));
            }
            result.push(Placement {
                index,
                functions: functions.clone(),
            });
        }
        Ok(result)
    }

    #[cfg(all(feature = "sys", not(target_arch = "wasm32")))]
    pub(crate) fn retained_bytes(&self) -> usize {
        let signature = |ty: &FuncType| {
            std::mem::size_of_val(ty.params()) + std::mem::size_of_val(ty.results())
        };
        let external = |ty: &ExternType| match ty {
            ExternType::Function(ty) | ExternType::Tag(ty) => signature(ty),
            _ => 0,
        };
        let strings = |strings: &Vec<String>| {
            strings.capacity() * size_of::<String>()
                + strings.iter().map(String::capacity).sum::<usize>()
        };
        size_of::<Self>()
            + self.memory_types.capacity() * size_of::<MemoryType>()
            + strings(&self.needed)
            + strings(&self.runtime_path)
            + self.imports.capacity() * size_of::<Import>()
            + self
                .imports
                .iter()
                .map(|item| item.name.capacity() + item.module.capacity() + external(&item.ty))
                .sum::<usize>()
            + self.functions.capacity() * size_of::<FuncType>()
            + self.functions.iter().map(signature).sum::<usize>()
            + self
                .exports
                .iter()
                .map(|(key, item)| {
                    // Charge a B-tree node per entry as a conservative allocation bound.
                    12 * size_of::<(String, Export, usize)>() + key.capacity() + external(&item.ty)
                })
                .sum::<usize>()
            + self.unknown.capacity() * size_of::<(u8, Vec<u8>)>()
            + self
                .unknown
                .iter()
                .map(|(_, bytes)| bytes.capacity())
                .sum::<usize>()
            + self.initial.capacity() * size_of::<Initial>()
            + self.elements.capacity() * size_of::<Segment>()
            + self
                .elements
                .iter()
                .map(|segment| segment.functions.capacity() * size_of::<Option<u32>>())
                .sum::<usize>()
            + match &self.function_names {
                FunctionNames::Sparse(names) => FunctionNames::tree_bytes(names),
                FunctionNames::Dense { charge, .. } => *charge,
            }
            + self
                .omitted_weak_imports
                .keys()
                .map(|(module, name)| {
                    12 * size_of::<(String, String, SymbolFlags, usize)>()
                        + module.capacity()
                        + name.capacity()
                })
                .sum::<usize>()
    }

    pub fn omitted_weak_imports(&self) -> &BTreeMap<(String, String), SymbolFlags> {
        &self.omitted_weak_imports
    }

    pub fn memory_info(&self) -> wasmparser::MemInfo {
        self.memory
    }
    pub fn needed(&self) -> &[String] {
        &self.needed
    }
    pub fn runtime_path(&self) -> &[String] {
        &self.runtime_path
    }
    pub fn imports(&self) -> &[Import] {
        &self.imports
    }
    pub fn exports(&self) -> &BTreeMap<String, Export> {
        &self.exports
    }
    pub fn unknown_subsections(&self) -> &[(u8, Vec<u8>)] {
        &self.unknown
    }
    /// The module's start function, which the engine runs when it instantiates the module.
    pub fn start(&self) -> Option<u32> {
        self.start
    }
}

/// An active segment's placement in table 0, or `None` for a passive or declared one.
fn active_element(element: wasmparser::Element<'_>) -> Result<Option<Segment>, PlanError> {
    let ElementKind::Active {
        table_index,
        offset_expr,
    } = element.kind
    else {
        return Ok(None);
    };
    let unsupported = || PlanError::Unsupported("element segment form");
    if table_index.unwrap_or(0) != 0 {
        return Err(unsupported());
    }
    let functions = match element.items {
        ElementItems::Functions(items) => items
            .into_iter()
            .map(|index| index.map(Some))
            .collect::<Result<Vec<_>, _>>()?,
        ElementItems::Expressions(ty, items) if ty == wasmparser::RefType::FUNCREF => {
            let mut functions = Vec::new();
            for expr in items {
                let mut ops = expr?.get_operators_reader();
                let function = match ops.read()? {
                    Operator::RefFunc { function_index } => Some(function_index),
                    Operator::RefNull { .. } => None,
                    _ => return Err(unsupported()),
                };
                if !matches!(ops.read()?, Operator::End) || !ops.eof() {
                    return Err(unsupported());
                }
                functions.push(function);
            }
            functions
        }
        _ => return Err(unsupported()),
    };
    let offset = Address::parse(offset_expr)?;
    Ok(Some(Segment { offset, functions }))
}

/// A constant expression of wasm32 addresses: literals, globals and their sums.
#[derive(Clone, Debug)]
enum Address {
    Constant(u32),
    Global(u32),
    Add(Box<Address>, Box<Address>),
}

impl Address {
    fn parse(expr: wasmparser::ConstExpr<'_>) -> Result<Self, PlanError> {
        let unsupported = || PlanError::Unsupported("element offset expression");
        let mut ops = expr.get_operators_reader();
        let mut stack = Vec::new();
        let mut count = 0;
        while !ops.eof() {
            count += 1;
            if count > 64 {
                return Err(unsupported());
            }
            match ops.read()? {
                Operator::I32Const { value } => stack.push(Self::Constant(value as u32)),
                Operator::GlobalGet { global_index } => stack.push(Self::Global(global_index)),
                Operator::I32Add => {
                    let b = stack.pop().ok_or_else(unsupported)?;
                    let a = stack.pop().ok_or_else(unsupported)?;
                    stack.push(Self::Add(Box::new(a), Box::new(b)));
                }
                Operator::End if ops.eof() => {}
                _ => return Err(unsupported()),
            }
            if stack.len() > 16 {
                return Err(unsupported());
            }
        }
        match (stack.pop(), stack.is_empty()) {
            (Some(address), true) => Ok(address),
            _ => Err(unsupported()),
        }
    }

    fn value(&self, globals: &BTreeMap<u32, u64>) -> Result<u32, PlanError> {
        let unknown = || PlanError::Unsupported("element offset reads an unknown global");
        Ok(match self {
            Self::Constant(value) => *value,
            Self::Global(index) => {
                u32::try_from(*globals.get(index).ok_or_else(unknown)?).map_err(|_| unknown())?
            }
            Self::Add(a, b) => a.value(globals)?.wrapping_add(b.value(globals)?),
        })
    }
}

struct Dylink {
    memory: wasmparser::MemInfo,
    needed: Vec<String>,
    runtime_path: Vec<String>,
    import_flags: BTreeMap<(String, String), SymbolFlags>,
    export_flags: BTreeMap<String, SymbolFlags>,
    unknown: Vec<(u8, Vec<u8>)>,
}

fn flags(flags: SymbolFlags) -> Result<SymbolFlags, PlanError> {
    if flags.bits() & !SymbolFlags::all().bits() != 0
        || flags.contains(SymbolFlags::BINDING_LOCAL | SymbolFlags::BINDING_WEAK)
    {
        return Err(PlanError::Metadata(
            "unsupported or conflicting symbol flags",
        ));
    }
    Ok(flags)
}

fn parse_dylink(bytes: &[u8], offset: u64) -> Result<Dylink, PlanError> {
    check_subsection_lengths(bytes, offset)?;
    let mut memory = None;
    let mut needed = Vec::new();
    let mut runtime_path = Vec::new();
    let mut import_flags = BTreeMap::new();
    let mut export_flags = BTreeMap::new();
    let mut unknown = Vec::new();
    let mut seen = BTreeSet::new();
    for subsection in Dylink0SectionReader::new(BinaryReader::new(bytes, offset)) {
        let subsection = subsection?;
        let id = match &subsection {
            Dylink0Subsection::MemInfo(_) => 1,
            Dylink0Subsection::Needed(_) => 2,
            Dylink0Subsection::ExportInfo(_) => 3,
            Dylink0Subsection::ImportInfo(_) => 4,
            Dylink0Subsection::RuntimePath(_) => 5,
            Dylink0Subsection::TargetArch(_) => 6,
            Dylink0Subsection::Unknown { ty, .. } => *ty,
        };
        if id <= 5 && !seen.insert(id) {
            return Err(PlanError::Metadata("duplicate dylink subsection"));
        }
        match subsection {
            Dylink0Subsection::MemInfo(info) => {
                if info.memory_alignment >= 32 || info.table_alignment >= 32 {
                    return Err(PlanError::Metadata(
                        "wasm32 alignment exponent out of range",
                    ));
                }
                memory = Some(info);
            }
            Dylink0Subsection::Needed(names) => {
                needed = names.into_iter().map(str::to_owned).collect()
            }
            Dylink0Subsection::RuntimePath(paths) => {
                runtime_path = paths.into_iter().map(str::to_owned).collect()
            }
            Dylink0Subsection::ImportInfo(entries) => {
                for entry in entries {
                    if import_flags
                        .insert(
                            (entry.module.to_owned(), entry.field.to_owned()),
                            flags(entry.flags)?,
                        )
                        .is_some()
                    {
                        return Err(PlanError::Metadata("duplicate import flags"));
                    }
                }
            }
            Dylink0Subsection::ExportInfo(entries) => {
                for entry in entries {
                    if export_flags
                        .insert(entry.name.to_owned(), flags(entry.flags)?)
                        .is_some()
                    {
                        return Err(PlanError::Metadata("duplicate export flags"));
                    }
                }
            }
            Dylink0Subsection::TargetArch(arch) => {
                // Retain this advisory subsection as opaque metadata, as before wasmparser 0.263.
                let mut data = Vec::new();
                arch.encode(&mut data);
                unknown.push((6, data));
            }
            Dylink0Subsection::Unknown { ty, data, .. } => unknown.push((ty, data.to_vec())),
        }
    }
    Ok(Dylink {
        memory: memory.ok_or(PlanError::Metadata("missing memory-info subsection"))?,
        needed,
        runtime_path,
        import_flags,
        export_flags,
        unknown,
    })
}

// wasmparser's dylink reader intentionally ignores trailing bytes in known subsections.
// A link plan must not silently accept two different interpretations of the same metadata.
fn check_subsection_lengths(bytes: &[u8], offset: u64) -> Result<(), PlanError> {
    let mut reader = BinaryReader::new(bytes, offset);
    while !reader.eof() {
        let id = reader.read_u8()?;
        let mut body = reader.read_reader()?;
        match id {
            1 => {
                for _ in 0..4 {
                    body.read_var_u32()?;
                }
            }
            2..=5 => {
                let count = body.read_var_u32()?;
                for _ in 0..count {
                    body.read_string()?;
                    if id == 4 {
                        body.read_string()?;
                    }
                    if id == 3 || id == 4 {
                        body.read_var_u32()?;
                    }
                }
            }
            _ => continue,
        }
        if !body.eof() {
            return Err(PlanError::Metadata("trailing bytes in dylink subsection"));
        }
    }
    Ok(())
}

/// The same metadata read from a compiled module: what the module's sections said is in
/// the engine's `ModuleInfo`, whichever backend compiled it. A main is read this way, so it
/// starts from its compiled form alone, such as one read back from an artifact.
#[cfg(any(feature = "sys", feature = "js"))]
mod compiled {
    use super::*;
    use wasmer_types::{
        ExportIndex, GlobalInit, ImportIndex, InitExpr, InitExprOp, ModuleInfo, Type,
        entity::{EntityRef, packed_option::ReservedValue},
    };

    fn value(ty: Type) -> ValType {
        match ty {
            Type::I32 => ValType::I32,
            Type::I64 => ValType::I64,
            Type::F32 => ValType::F32,
            Type::F64 => ValType::F64,
            Type::V128 => ValType::V128,
            Type::ExternRef => ValType::Ref(wasmparser::RefType::EXTERNREF),
            Type::FuncRef => ValType::Ref(wasmparser::RefType::FUNCREF),
            Type::ExceptionRef => ValType::Ref(wasmparser::RefType::EXNREF),
        }
    }

    fn function(ty: &wasmer_types::FunctionType) -> FuncType {
        let (params, results) = (ty.params().iter(), ty.results().iter());
        FuncType::new(params.copied().map(value), results.copied().map(value))
    }

    fn global(ty: &wasmer_types::GlobalType) -> GlobalType {
        GlobalType {
            content_type: value(ty.ty),
            mutable: ty.mutability.is_mutable(),
            shared: false,
        }
    }

    fn table(ty: &wasmer_types::TableType) -> Result<TableType, PlanError> {
        let ValType::Ref(element_type) = value(ty.ty()) else {
            return Err(PlanError::Unsupported("table element type"));
        };
        Ok(TableType {
            element_type,
            table64: false,
            initial: u64::from(ty.minimum()),
            maximum: ty.maximum().map(u64::from),
            shared: false,
        })
    }

    fn memory(ty: &wasmer_types::MemoryType) -> MemoryType {
        MemoryType {
            memory64: false,
            shared: ty.is_shared(),
            initial: u64::from(ty.minimum().pages()),
            maximum: ty.maximum().map(|pages| u64::from(pages.pages())),
            page_size_log2: None,
        }
    }

    /// As [`Address::parse`] reads a constant expression.
    fn address(expr: &InitExpr) -> Result<Address, PlanError> {
        let unsupported = || PlanError::Unsupported("element offset expression");
        let mut stack = Vec::new();
        for op in expr.ops.iter() {
            match op {
                InitExprOp::I32Const(value) => stack.push(Address::Constant(*value as u32)),
                InitExprOp::GlobalGetI32(index) => stack.push(Address::Global(index.as_u32())),
                InitExprOp::I32Add => {
                    let b = stack.pop().ok_or_else(unsupported)?;
                    let a = stack.pop().ok_or_else(unsupported)?;
                    stack.push(Address::Add(Box::new(a), Box::new(b)));
                }
                _ => return Err(unsupported()),
            }
        }
        match (stack.pop(), stack.is_empty()) {
            (Some(address), true) => Ok(address),
            _ => Err(unsupported()),
        }
    }

    /// As [`Module::parse`] reads the first operator of a global's initializer.
    fn initial(init: &GlobalInit) -> Initial {
        match init {
            GlobalInit::I32Const(value) => Initial::Const(u64::from(*value as u32)),
            GlobalInit::I64Const(value) => Initial::Const(*value as u64),
            GlobalInit::GetGlobal(index) => Initial::Global(index.as_u32()),
            GlobalInit::Expr(expr) => match expr.ops.first() {
                Some(InitExprOp::I32Const(value)) => Initial::Const(u64::from(*value as u32)),
                Some(InitExprOp::I64Const(value)) => Initial::Const(*value as u64),
                Some(InitExprOp::GlobalGetI32(index) | InitExprOp::GlobalGetI64(index)) => {
                    Initial::Global(index.as_u32())
                }
                _ => Initial::Other,
            },
            _ => Initial::Other,
        }
    }

    impl Module {
        /// The metadata of the module `info` describes, whose `dylink.0` section is `dylink`.
        pub(crate) fn from_compiled(info: &ModuleInfo, dylink: &[u8]) -> Result<Self, PlanError> {
            // As [`Module::parse`] refuses them: every thread's instance would apply one again.
            if info.num_active_data_segments != 0 {
                return Err(PlanError::Unsupported(
                    "active data segment in a dynamic module",
                ));
            }
            let signature = |index| function(&info.signatures[index]);
            let globals = info.globals.iter().map(|(index, ty)| {
                let init = info.local_global_index(index);
                let init = init.and_then(|local| info.global_initializers.get(local));
                let offset = match init {
                    Some(GlobalInit::I32Const(value)) => Some(*value as u32),
                    _ => None,
                };
                (global(ty), offset)
            });
            let tables = info.tables.values().map(table);
            let tables = tables.collect::<Result<Vec<_>, _>>()?;
            let memories = info.memories.values().map(memory).collect::<Vec<_>>();
            let tags = info.tags.values().map(|index| signature(*index));
            let tags = tags.collect::<Vec<_>>();
            let mut imports = Vec::new();
            for (key, index) in &info.imports {
                let ty = match index {
                    ImportIndex::Function(index) => {
                        ExternType::Function(signature(info.functions[*index]))
                    }
                    ImportIndex::Global(index) => ExternType::Global(global(&info.globals[*index])),
                    ImportIndex::Table(index) => ExternType::Table(tables[index.index()]),
                    ImportIndex::Memory(index) => ExternType::Memory(memories[index.index()]),
                    ImportIndex::Tag(index) => ExternType::Tag(tags[index.index()].clone()),
                };
                imports.push((key.module.clone(), key.field.clone(), ty));
            }
            let exports = info.exports.iter().map(|(name, index)| {
                let (kind, index) = match index {
                    ExportIndex::Function(index) => (ExternalKind::Func, index.as_u32()),
                    ExportIndex::Global(index) => (ExternalKind::Global, index.as_u32()),
                    ExportIndex::Table(index) => (ExternalKind::Table, index.as_u32()),
                    ExportIndex::Memory(index) => (ExternalKind::Memory, index.as_u32()),
                    ExportIndex::Tag(index) => (ExternalKind::Tag, index.as_u32()),
                };
                (name.clone(), kind, index)
            });
            // A backend whose host compiled the module describes every local global's
            // initializer or none of them (`ModuleInfo::global_initializers`).
            let locals = info.globals.len() - info.num_imported_globals;
            let initial = if info.global_initializers.len() == locals {
                info.global_initializers.values().map(initial).collect()
            } else {
                vec![Initial::Other; locals]
            };
            let mut elements = Vec::new();
            for segment in &info.table_initializers {
                if segment.table_index.index() != 0 {
                    return Err(PlanError::Unsupported("element segment form"));
                }
                let function = |index: &wasmer_types::FunctionIndex| {
                    (!index.is_reserved_value()).then(|| index.as_u32())
                };
                elements.push(Segment {
                    offset: address(&segment.offset_expr)?,
                    functions: segment.elements.iter().map(function).collect(),
                });
            }
            Self::assemble(Raw {
                functions: info
                    .functions
                    .values()
                    .map(|index| signature(*index))
                    .collect(),
                globals: globals.collect(),
                defined_tables: (tables.len() - info.num_imported_tables) as u32,
                tables,
                memories,
                tags,
                imports,
                exports: exports.collect(),
                dylink: Some(parse_dylink(dylink, 0)?),
                start: info.start_function.map(|index| index.as_u32()),
                elements,
                initial,
            })
        }
    }
}

#[cfg(test)]
mod function_name_tests {
    use super::*;

    fn parse(wat: &str) -> Module {
        Module::parse(&crate::tests::bytes(wat, [0; 4], &[], &[], &[])).unwrap()
    }

    #[test]
    fn dense_names_keep_the_first_alias_empty_names_and_holes() {
        let module = parse(
            r#"(module
                (func)
                (func (export "z") (export "a"))
                (func)
                (func (export "")))"#,
        );
        assert!(matches!(
            &module.function_names,
            FunctionNames::Dense { first: 1, .. }
        ));
        assert_eq!(module.function_name(1), Some("z"));
        assert_eq!(module.function_name(3), Some(""));
        for index in [0, 2, 4, u32::MAX] {
            assert_eq!(module.function_name(index), None);
        }
    }

    #[test]
    fn sparse_names_and_extreme_spans_keep_the_original_tree() {
        let module = parse(
            r#"(module
                (func (export "z") (export "a"))
                (func) (func) (func) (func)
                (func (export "end")))"#,
        );
        assert!(matches!(&module.function_names, FunctionNames::Sparse(_)));
        assert_eq!(module.function_name(0), Some("z"));
        assert_eq!(module.function_name(4), None);
        assert_eq!(module.function_name(5), Some("end"));
        for names in [
            BTreeMap::new(),
            BTreeMap::from([(0, "first".to_owned()), (u32::MAX, "last".to_owned())]),
        ] {
            assert!(matches!(
                FunctionNames::new(names),
                FunctionNames::Sparse(_)
            ));
        }
    }

    #[cfg(all(feature = "sys", not(target_arch = "wasm32")))]
    #[test]
    fn compact_names_charge_the_previous_tree_including_spare_string_capacity() {
        let mut first = String::with_capacity(64);
        first.push('x');
        let names = BTreeMap::from([(0, first), (3, String::from("last"))]);
        let expected = 2 * 12 * size_of::<(u32, String, usize)>()
            + names.values().map(String::capacity).sum::<usize>();
        let mut module = parse("(module)");
        let empty = module.retained_bytes();
        module.function_names = FunctionNames::new(names);
        let FunctionNames::Dense { names, .. } = &module.function_names else {
            panic!("two names in four slots fit in the original key and value storage")
        };
        assert!(size_of_val(names.as_ref()) <= 2 * size_of::<(u32, String)>());
        assert_eq!(module.retained_bytes() - empty, expected);
    }
}

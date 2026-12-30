//! Host-derived table stability. Never read a guest assertion or retain its module bytes.

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use wasmer::{EngineId, Module};
use wasmparser::{
    ConstExpr, ElementItems, ElementKind, ExternalKind, Operator, Parser, Payload, TableInit,
    TypeRef,
};
use wlk_syscalls::{Image, ImageId};

/// A load-time proof for a static table and for a loader-owned shared table, respectively.
/// Missing source or an unrecognized shape is conservatively unproven.
#[derive(Clone, Copy, Debug, Default)]
pub struct TableAnalysis {
    pub static_table: bool,
    pub dynamic_table: bool,
}

/// One raw table scan for the last immutable executable loaded by this owner.
/// Process-local table promises and instantiation hooks are never shared.
#[derive(Default)]
pub struct TableAnalysisCache(Mutex<Option<Entry>>);

struct Entry {
    owner: Weak<dyn AsRef<[u8]> + Send + Sync>,
    bytes: ImageId,
    engine: EngineId,
    module: String,
    analysis: Arc<OnceLock<TableAnalysis>>,
}

impl TableAnalysisCache {
    pub(crate) fn scan(&self, engine: EngineId, module: &Module, image: &Image) -> TableAnalysis {
        let Some(slot) = self.slot(engine, module.info().id.id(), image) else {
            return TableAnalysis::scan(image.bytes());
        };
        // Peers with the same key share the work. A different image can replace
        // the slot without waiting on this scan or changing its result.
        *slot.get_or_init(|| TableAnalysis::scan(image.bytes()))
    }

    fn slot(
        &self,
        engine: EngineId,
        module: String,
        image: &Image,
    ) -> Option<Arc<OnceLock<TableAnalysis>>> {
        // Only shared immutable images have an identity. Match both the byte
        // range and its live owner so address reuse cannot select a stale scan.
        let bytes = image.identity()?;
        let owner = Arc::downgrade(&image.keep_alive());
        let mut current = self.0.lock().ok()?;
        if let Some(entry) = current.as_ref()
            && entry.bytes == bytes
            && entry.owner.ptr_eq(&owner)
            && entry.engine == engine
            && entry.module == module
        {
            return Some(entry.analysis.clone());
        }
        let analysis = Arc::new(OnceLock::new());
        *current = Some(Entry {
            owner,
            bytes,
            engine,
            module,
            analysis: analysis.clone(),
        });
        Some(analysis)
    }
}

impl TableAnalysis {
    /// One bounded pass over borrowed source. The dynamic loader separately validates that
    /// table-base-relative active elements fit the new module's reserved slot range.
    pub fn scan(wasm: &[u8]) -> Self {
        Self::parse(wasm).unwrap_or_default()
    }

    fn parse(wasm: &[u8]) -> Result<Self, wasmparser::BinaryReaderError> {
        let mut selected = BTreeSet::new();
        let mut variable_initializers = BTreeSet::new();
        let mut tables = 0;
        let mut globals = 0;
        let mut table_base = None;
        let mut imported = false;
        let mut external = false;
        let mut exported = false;
        let mut writes = false;
        let mut relocated = true;
        for payload in Parser::new(0).parse_all(wasm) {
            match payload? {
                Payload::Version { encoding, .. } if encoding != wasmparser::Encoding::Module => {
                    return Ok(Self::default());
                }
                Payload::ImportSection(section) => {
                    for import in section.into_imports() {
                        let import = import?;
                        match import.ty {
                            TypeRef::Table(_) => {
                                imported = true;
                                if import.module == "env"
                                    && import.name == "__indirect_function_table"
                                {
                                    selected.insert(tables);
                                } else {
                                    external = true;
                                }
                                tables += 1;
                            }
                            TypeRef::Global(_) => {
                                if import.module == "env" && import.name == "__table_base" {
                                    table_base = Some(globals);
                                }
                                globals += 1;
                            }
                            _ => {}
                        }
                    }
                }
                Payload::ExportSection(section) => {
                    for export in section {
                        let export = export?;
                        if export.kind == ExternalKind::Table {
                            if export.name == "__indirect_function_table" {
                                selected.insert(export.index);
                                exported = true;
                            } else {
                                // An alias exposed outside the trusted ABI runtime may be mutated.
                                external = true;
                            }
                        }
                    }
                }
                Payload::TableSection(section) => {
                    for table in section {
                        if let TableInit::Expr(expr) = table?.init
                            && !Self::fixed_reference(expr)?
                        {
                            variable_initializers.insert(tables);
                        }
                        tables += 1;
                    }
                }
                Payload::ElementSection(section) => {
                    for element in section {
                        let element = element?;
                        if let ElementKind::Active {
                            table_index,
                            offset_expr,
                        } = element.kind
                            && selected.contains(&table_index.unwrap_or(0))
                        {
                            let mut ops = offset_expr.get_operators_reader();
                            relocated &= matches!(ops.read()?, Operator::GlobalGet { global_index } if Some(global_index) == table_base)
                                && matches!(ops.read()?, Operator::End)
                                && ops.eof();
                            if let ElementItems::Expressions(_, expressions) = element.items {
                                for expr in expressions {
                                    if !Self::fixed_reference(expr?)? {
                                        variable_initializers.insert(table_index.unwrap_or(0));
                                    }
                                }
                            }
                        }
                    }
                }
                Payload::CodeSectionEntry(body) => {
                    let mut ops = body.get_operators_reader()?;
                    while !ops.eof() {
                        let target = match ops.read()? {
                            Operator::TableSet { table }
                            | Operator::TableFill { table }
                            | Operator::TableGrow { table }
                            | Operator::TableInit { table, .. } => Some(table),
                            Operator::TableCopy { dst_table, .. } => Some(dst_table),
                            Operator::TableAtomicSet { table_index, .. }
                            | Operator::TableAtomicRmwXchg { table_index, .. }
                            | Operator::TableAtomicRmwCmpxchg { table_index, .. } => {
                                Some(table_index)
                            }
                            _ => None,
                        };
                        writes |= target.is_some_and(|table| selected.contains(&table));
                    }
                }
                _ => {}
            }
        }
        let safe = !external && !writes && selected.is_disjoint(&variable_initializers);
        Ok(Self {
            static_table: safe && exported && !imported,
            dynamic_table: safe && relocated,
        })
    }

    /// Reinstantiation for another thread must reproduce each slot's signature. An imported
    /// funcref global or an extended initializer cannot establish that proof.
    fn fixed_reference(expr: ConstExpr<'_>) -> Result<bool, wasmparser::BinaryReaderError> {
        let mut ops = expr.get_operators_reader();
        Ok(matches!(
            ops.read()?,
            Operator::RefFunc { .. } | Operator::RefNull { .. }
        ) && matches!(ops.read()?, Operator::End)
            && ops.eof())
    }
}

/// A process-wide promise, synchronized with admission of new modules before they execute.
/// Once sealed, admitting a writer fails instead of revoking earlier reflection answers.
pub struct TableStability(AtomicU8);

impl TableStability {
    pub fn new(proven: bool) -> Self {
        Self(AtomicU8::new(u8::from(proven)))
    }

    pub fn report(&self) -> bool {
        match self.0.load(Ordering::Acquire) {
            0 => return false,
            2 => return true,
            _ => {}
        }
        match self
            .0
            .compare_exchange(1, 2, Ordering::AcqRel, Ordering::Acquire)
        {
            Ok(_) | Err(2) => true,
            Err(_) => false,
        }
    }

    /// False means a prior promise forbids the new module. No guest code may run first.
    pub fn admit(&self, proven: bool) -> bool {
        proven
            || self
                .0
                .compare_exchange(1, 0, Ordering::AcqRel, Ordering::Acquire)
                != Err(2)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "sys")]
    #[test]
    fn analysis_cache_matches_owner_engine_and_module_and_releases_old_entries() {
        let cache = TableAnalysisCache::default();
        let engine = wasmer::Engine::default().id();
        let other = wasmer::Engine::default().id();
        let bytes = b"\0asm\x01\0\0\0".as_slice();
        let image = Image::shared(Arc::new(bytes));
        let owner = Arc::downgrade(&image.keep_alive());
        let same_bytes = Image::shared(Arc::new(bytes));
        assert_eq!(image.identity(), same_bytes.identity());
        let slot =
            |engine, name: &str, image: &Image| cache.slot(engine, name.into(), image).unwrap();
        let first = slot(engine, "a", &image);
        assert!(Arc::ptr_eq(&first, &slot(engine, "a", &image.clone())));
        let second = slot(engine, "a", &same_bytes);
        assert!(!Arc::ptr_eq(&first, &second));
        let third = slot(other, "a", &same_bytes);
        assert!(!Arc::ptr_eq(&second, &third));
        let fourth = slot(other, "b", &same_bytes);
        assert!(!Arc::ptr_eq(&third, &fourth));
        assert_eq!(Arc::strong_count(&first), 1);
        assert_eq!(Arc::strong_count(&fourth), 2);
        let _ = slot(engine, "a", &image);
        drop(image);
        assert!(owner.upgrade().is_none());
        assert!(
            cache
                .slot(engine, "a".into(), &Image::copied(bytes.to_vec()))
                .is_none()
        );
    }

    #[cfg(feature = "sys")]
    #[test]
    fn analysis_cache_uses_actual_bytes_even_with_the_same_recorded_hash() {
        let cache = TableAnalysisCache::default();
        let engine = wasmer::Engine::default();
        let table = r#"(table (export "__indirect_function_table") 1 funcref)"#;
        let stable = Image::shared(Arc::new(
            wat::parse_str(format!("(module {table})")).unwrap(),
        ));
        let writer = wat::parse_str(format!(
            "(module {table} (func i32.const 0 ref.null func table.set 0))"
        ))
        .unwrap();
        let module = Module::new(&engine, stable.bytes()).unwrap();
        let scan = |image: &Image| cache.scan(engine.id(), &module, image);
        assert!(scan(&stable).static_table);
        let alias = Image::shared(Arc::new(writer)).with_content_hash(stable.content_hash_cell());
        assert_eq!(stable.content_hash(), alias.content_hash());
        assert!(!scan(&alias).static_table);
        assert!(!scan(&Image::shared(Arc::new(vec![0u8]))).dynamic_table);
        assert!(scan(&stable).static_table);
    }

    #[cfg(all(feature = "sys", not(target_arch = "wasm32")))]
    #[test]
    fn concurrent_admissions_share_one_analysis_slot() {
        let cache = TableAnalysisCache::default();
        let engine = wasmer::Engine::default().id();
        let image = Image::shared(Arc::new(wat::parse_str("(module)").unwrap()));
        let ready = std::sync::Barrier::new(4);
        std::thread::scope(|scope| {
            let workers: Vec<_> = (0..4)
                .map(|_| {
                    scope.spawn(|| {
                        ready.wait();
                        let slot = cache.slot(engine, "a".into(), &image).unwrap();
                        assert!(
                            slot.get_or_init(|| TableAnalysis::scan(image.bytes()))
                                .dynamic_table
                        );
                        slot
                    })
                })
                .collect();
            let mut workers = workers.into_iter();
            let shared = workers.next().unwrap().join().unwrap();
            for worker in workers {
                assert!(Arc::ptr_eq(&worker.join().unwrap(), &shared));
            }
        });
    }

    #[test]
    fn scan_tracks_writers_and_external_aliases() {
        for (extra, body, stable) in [
            ("", "", true),
            ("", "i32.const 0 ref.null func table.set 0", false),
            (
                "",
                "i32.const 0 ref.null func table.atomic.set seqcst 0",
                false,
            ),
            (
                "",
                "i32.const 0 ref.null func table.atomic.rmw.xchg seqcst 0 drop",
                false,
            ),
            (
                "",
                "i32.const 0 ref.null func ref.null func table.atomic.rmw.cmpxchg seqcst 0 drop",
                false,
            ),
            (
                "",
                "i32.const 0 ref.null func i32.const 1 table.fill 0",
                false,
            ),
            ("", "ref.null func i32.const 1 table.grow 0 drop", false),
            (
                "",
                "i32.const 0 i32.const 0 i32.const 1 table.copy 0 0",
                false,
            ),
            (
                "(elem $e func $f)",
                "i32.const 0 i32.const 0 i32.const 1 table.init $e",
                false,
            ),
            ("(export \"alias\" (table 0))", "", false),
            (
                "(table $private 1 funcref)",
                "i32.const 0 ref.null func table.set $private",
                true,
            ),
        ] {
            let wasm = wat::parse_str(format!("(module (table (export \"__indirect_function_table\") 2 funcref) (func $f) {extra} (func {body}))")).unwrap();
            assert_eq!(
                TableAnalysis::scan(&wasm).static_table,
                stable,
                "{extra} {body}"
            );
        }
    }

    #[test]
    fn shared_table_requires_loader_controlled_placement() {
        for (module, offset, safe) in [
            ("env", "global.get 0", true),
            ("env", "i32.const 0", false),
            ("untrusted", "global.get 0", false),
        ] {
            let wasm = wat::parse_str(format!("(module (import \"{module}\" \"__indirect_function_table\" (table 4 funcref)) (import \"env\" \"__table_base\" (global i32)) (func $f) (elem ({offset}) $f))")).unwrap();
            let analysis = TableAnalysis::scan(&wasm);
            assert!(!analysis.static_table);
            assert_eq!(analysis.dynamic_table, safe);
        }
        let imported_reference = wat::parse_str(
            r#"(module
            (import "env" "callback" (global $callback funcref))
            (table (export "__indirect_function_table") 1 funcref)
            (elem (i32.const 0) funcref (global.get $callback)))"#,
        )
        .unwrap();
        assert!(!TableAnalysis::scan(&imported_reference).static_table);
        assert!(TableAnalysis::scan(&wat::parse_str("(module)").unwrap()).dynamic_table);
        assert!(!TableAnalysis::scan(&[]).dynamic_table);
    }

    #[test]
    fn published_promises_survive_loader_admission() {
        let stable = TableStability::new(true);
        assert!(stable.admit(true));
        assert!(stable.report());
        assert!(!stable.admit(false));
        assert!(stable.report());
        let mutable = TableStability::new(true);
        assert!(mutable.admit(false));
        assert!(!mutable.report());
        assert!(mutable.admit(true));
        assert!(!mutable.report());
    }
}

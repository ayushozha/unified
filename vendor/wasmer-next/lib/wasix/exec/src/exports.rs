//! The guest exports the host calls into or reads, as the `guest` interface of the canonical WIT
//! declares them ([`crate::generated::guest_exports`]).
//!
//! An export the module has must have the declared type, which [`check_declared`] verifies when
//! an image is bound. A missing export fails only the use that needs it: `_start` the process,
//! the thread entry `thread_spawn` and the vfork return a vfork, each before any side effect.

use wasmer::{ExternType, Module, Mutability, Type};
use wlk_syscalls::GuestEntries;

use crate::generated::guest_exports;

/// When the host needs an export.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportUse {
    Process,
    Thread,
    Vfork,
    Signal,
    FunctionTable,
}

#[derive(Clone, Copy, Debug)]
pub struct FunctionExport {
    pub name: &'static str,
    pub params: &'static [Type],
    pub results: &'static [Type],
    /// The guest never returns from it; a return is a fault.
    pub noreturn: bool,
    pub required_for: ExportUse,
}

#[derive(Clone, Copy, Debug)]
pub struct GlobalExport {
    pub name: &'static str,
    pub ty: Type,
    pub mutable: bool,
    pub required_for: ExportUse,
}

#[derive(Clone, Copy, Debug)]
pub struct TableExport {
    pub name: &'static str,
    pub required_for: ExportUse,
}

/// An export the module has with a type other than the declared one.
#[derive(Debug, thiserror::Error)]
#[error("export `{name}` has type {found}, the wasixv2 ABI declares {expected}")]
pub struct ExportTypeError {
    pub name: &'static str,
    pub expected: String,
    pub found: String,
}

/// Checks every declared export `module` has against its declared type.
pub fn check_declared(module: &Module) -> Result<(), ExportTypeError> {
    for export in module.exports() {
        let name = export.name();
        if let Some(f) = guest_exports::FUNCTIONS.iter().find(|f| f.name == name) {
            match export.ty() {
                ExternType::Function(ty)
                    if ty.params() == f.params && ty.results() == f.results => {}
                other => return Err(mismatch(f.name, describe_function(f), other)),
            }
        } else if let Some(g) = guest_exports::GLOBALS.iter().find(|g| g.name == name) {
            let mutability = if g.mutable {
                Mutability::Var
            } else {
                Mutability::Const
            };
            match export.ty() {
                ExternType::Global(ty) if ty.ty == g.ty && ty.mutability == mutability => {}
                other => {
                    let expected = format!("global {mutability:?} {:?}", g.ty);
                    return Err(mismatch(g.name, expected, other));
                }
            }
        } else if let Some(t) = guest_exports::TABLES.iter().find(|t| t.name == name) {
            match export.ty() {
                ExternType::Table(ty) if ty.ty() == Type::FuncRef => {}
                other => return Err(mismatch(t.name, "table funcref".into(), other)),
            }
        }
    }
    Ok(())
}

/// Whether `module` exports `f`. Its type was checked by [`check_declared`].
pub fn has_function(module: &Module, f: &FunctionExport) -> bool {
    module
        .exports()
        .any(|e| e.name() == f.name && matches!(e.ty(), ExternType::Function(_)))
}

/// The entry points `module` provides for uses after it has started: each use has every export
/// the `guest` interface requires for it.
pub fn guest_entries(module: &Module) -> GuestEntries {
    let has = |u: ExportUse| {
        guest_exports::FUNCTIONS
            .iter()
            .filter(|f| f.required_for == u)
            .all(|f| has_function(module, f))
            && guest_exports::GLOBALS
                .iter()
                .filter(|g| g.required_for == u)
                .all(|g| has_global(module, g))
            && guest_exports::TABLES
                .iter()
                .filter(|t| t.required_for == u)
                .all(|t| has_table(module, t))
    };
    // A signal frame and a new task's start both set `__stack_pointer` (`signal`). The table a
    // trampoline is a slot of is checked with the trampoline, by the function authority.
    let signal = has(ExportUse::Signal);
    GuestEntries {
        thread_start: has(ExportUse::Thread) && signal,
        vfork_return: has(ExportUse::Vfork),
        signal,
    }
}

pub fn has_table(module: &Module, t: &TableExport) -> bool {
    module
        .exports()
        .any(|e| e.name() == t.name && matches!(e.ty(), ExternType::Table(_)))
}

/// Whether `module` has the global `g`: it exports it, or, as a dynamically linked image does,
/// imports it from `env`, where its loader supplies it.
pub fn has_global(module: &Module, g: &GlobalExport) -> bool {
    module
        .exports()
        .any(|e| e.name() == g.name && matches!(e.ty(), ExternType::Global(_)))
        || module.imports().any(|i| {
            i.module() == "env" && i.name() == g.name && matches!(i.ty(), ExternType::Global(_))
        })
}

fn describe_function(f: &FunctionExport) -> String {
    format!("func {:?} -> {:?}", f.params, f.results)
}

fn mismatch(name: &'static str, expected: String, found: &ExternType) -> ExportTypeError {
    ExportTypeError {
        name,
        expected,
        found: format!("{found:?}"),
    }
}

#[cfg(test)]
mod tests {
    use wasmer::{Engine, Module};

    use super::*;
    use crate::{Abi, Wasixv2};

    /// A wasixv2 module with `exports` and the custom sections `sections` (name, bytes).
    fn module(exports: &str, sections: &[(&str, Vec<u8>)]) -> Vec<u8> {
        let mut wasm = wat::parse_str(format!(
            "(module (import \"wasixv2\" \"exit_group\" (func (param i32))) {exports})"
        ))
        .unwrap();
        for (name, data) in sections {
            let mut payload = Vec::new();
            leb(&mut payload, name.len());
            payload.extend(name.as_bytes());
            payload.extend(data);
            wasm.push(0);
            leb(&mut wasm, payload.len());
            wasm.extend(payload);
        }
        wasm
    }

    fn leb(out: &mut Vec<u8>, mut n: usize) {
        loop {
            let byte = (n & 0x7f) as u8;
            n >>= 7;
            out.push(if n == 0 { byte } else { byte | 0x80 });
            if n == 0 {
                break;
            }
        }
    }

    fn descriptor(version: u32, required: u64) -> Vec<u8> {
        let mut out = vec![24, 0, 0, 0];
        out.extend(version.to_le_bytes());
        out.extend(required.to_le_bytes());
        out.extend(0u64.to_le_bytes());
        out
    }

    #[test]
    fn modules_with_a_refused_descriptor_match_no_abi() {
        type R = crate::process::tests::Recorder;
        let image = |wasm: &[u8]| <Wasixv2 as Abi<R>>::matches_image(&Wasixv2, wasm);
        let abi = |wasm: &[u8]| {
            let module = Module::new(&Engine::default(), wasm).unwrap();
            let matched = <Wasixv2 as Abi<R>>::matches(&Wasixv2, &module);
            assert_eq!(image(wasm), matched);
            matched
        };
        let section = generated_section();
        assert!(abi(&module("", &[])));
        assert!(abi(&module("", &[(section, descriptor(1, 0))])));
        assert!(!abi(&module("", &[(section, descriptor(2, 0))])));
        assert!(!abi(&module("", &[(section, descriptor(1, 1))])));
        // A compiled module keeps one section per name, so only the image shows duplicates.
        assert!(!image(&module(
            "",
            &[(section, descriptor(1, 0)), (section, descriptor(1, 0))]
        )));
    }

    fn generated_section() -> &'static str {
        crate::generated::ABI_SECTION
    }

    #[test]
    fn declared_exports_must_have_their_declared_type() {
        // A refused module never starts, so only an accepted one has entries.
        let check = |exports: &str| {
            let wasm = module(exports, &[]);
            let module = Module::new(&Engine::default(), wasm).unwrap();
            check_declared(&module)
                .map(|()| guest_entries(&module))
                .map_err(|e| e.name)
        };
        let none = GuestEntries {
            thread_start: false,
            vfork_return: false,
            signal: false,
        };
        let entries = [
            ("", Ok(none)),
            // A thread entry needs the globals the host sets before it runs.
            (
                "(func (export \"wasixv2_thread_start\") (param i32 i32) unreachable)",
                Ok(none),
            ),
            (
                "(global (export \"__tls_base\") (mut i32) (i32.const 0)) \
                 (func (export \"wasixv2_thread_start\") (param i32 i32) unreachable)",
                Ok(none),
            ),
            (
                "(global (export \"__stack_pointer\") (mut i32) (i32.const 0)) \
                 (global (export \"__tls_base\") (mut i32) (i32.const 0)) \
                 (func (export \"wasixv2_thread_start\") (param i32 i32) unreachable)",
                Ok(GuestEntries {
                    thread_start: true,
                    signal: true,
                    ..none
                }),
            ),
            // A dynamically linked main imports `__stack_pointer` from `env`.
            (
                "(import \"env\" \"__stack_pointer\" (global (mut i32))) \
                 (global (export \"__tls_base\") (mut i32) (i32.const 0)) \
                 (func (export \"wasixv2_thread_start\") (param i32 i32) unreachable)",
                Ok(GuestEntries {
                    thread_start: true,
                    signal: true,
                    ..none
                }),
            ),
            // A signal frame sets `__stack_pointer`; the TLS base is optional for it.
            (
                "(global (export \"__stack_pointer\") (mut i32) (i32.const 0))",
                Ok(GuestEntries {
                    signal: true,
                    ..none
                }),
            ),
            (
                "(func (export \"wasixv2_thread_start\") (param i32) unreachable)",
                Err("wasixv2_thread_start"),
            ),
            (
                "(func (export \"_start\") (result i32) i32.const 0)",
                Err("_start"),
            ),
            (
                "(global (export \"__stack_pointer\") i32 (i32.const 0))",
                Err("__stack_pointer"),
            ),
            (
                "(global (export \"__tls_base\") (mut i32) (i32.const 0)) \
                 (func (export \"wasixv2_vfork_return\") (param i32) unreachable)",
                Ok(GuestEntries {
                    vfork_return: true,
                    ..none
                }),
            ),
        ];
        for (exports, entries) in entries {
            assert_eq!(check(exports), entries, "{exports}");
        }
    }
}

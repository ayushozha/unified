//! [`Model`] -> libc2's extension header (`arch/<arch>/wasixv2_ext.h`): the namespace's
//! extension imports (functions without `@nr`), the types defined next to them in their
//! interface, and the guest exports (`@guest-exports`) the host calls into.
//!
//! Like `wasixv2_syscalls.h` it includes nothing and uses only builtin C types, so any libc
//! translation unit can include it.

use std::fmt::Write as _;

use anyhow::Result;

use crate::c::{CType, HEADER, c_literal};
use crate::ir::{
    ConstKind, Constant, Constants, ExportUse, Function, GuestExports, Interface, Model, Prim,
    Record, TyRef, TypeDef, TypeKind, names,
};

pub fn header(model: &Model) -> Result<String> {
    let ns = &model.namespace;
    let ext: Vec<&Interface> = model
        .interfaces
        .iter()
        .filter(|i| i.module.as_deref() == Some(ns.module))
        .filter(|i| i.functions.iter().any(|f| f.nr.is_none()))
        .collect();
    let mut out = String::from(HEADER);
    let _ = write!(
        out,
        "\n#ifndef _WASIXV2_EXT_H\n#define _WASIXV2_EXT_H\n\n\
         /* The wasm-specific extensions of import module \"{module}\", the records and\n \
         * constants they use, and the exports the host calls into. Generated from the\n \
         * canonical WIT (lib/wasix/codegen in the wasmer repository). */\n\n\
         #define __WASIXV2_EXT_IMPORT(name) \\\n\
         \t__attribute__((__import_module__(\"{module}\"), __import_name__(#name)))\n\
         #define __WASIXV2_EXPORT(name) __attribute__((__export_name__(#name)))\n\n\
         /* The custom section that declares the ABI version a module speaks\n \
         * (see abi-descriptor). */\n\
         #define __WASIXV2_ABI_SECTION \".custom_section.{section}\"\n",
        module = ns.module,
        section = ns.abi_section(),
    );
    for iface in &ext {
        for t in model.types.iter().filter(|t| t.interface == iface.name) {
            type_def(&mut out, model, t)?;
        }
    }
    let header = Header { model, ext: &ext };
    for iface in &ext {
        for f in iface.functions.iter().filter(|f| f.nr.is_none()) {
            header.import(&mut out, f);
        }
    }
    if let Some(guest) = &model.guest {
        header.exports(&mut out, guest);
    }
    out.push_str("\n#endif\n");
    Ok(out)
}

fn comment(out: &mut String, docs: &[String], extra: &[String]) {
    let lines: Vec<String> = docs
        .iter()
        .chain(extra)
        .map(|l| l.trim_end().replace("*/", "* /"))
        .collect();
    match &lines[..] {
        [] => {}
        [line] => {
            let _ = writeln!(out, "/* {line} */");
        }
        _ => {
            out.push_str("/*\n");
            for line in &lines {
                match line.as_str() {
                    "" => out.push_str(" *\n"),
                    l => {
                        let _ = writeln!(out, " * {l}");
                    }
                }
            }
            out.push_str(" */\n");
        }
    }
}

fn type_def(out: &mut String, model: &Model, t: &TypeDef) -> Result<()> {
    match &t.kind {
        TypeKind::Pointer(_) => Ok(()),
        TypeKind::Alias(_) => {
            out.push('\n');
            comment(out, &t.docs, &[]);
            let _ = writeln!(
                out,
                "typedef {} __wasixv2_{}_t;",
                CType::of(model, &TyRef::Named(t.name.clone())).spelling(),
                names::snake(&t.name)
            );
            Ok(())
        }
        TypeKind::Constants(c) => {
            constants(out, t, c);
            Ok(())
        }
        TypeKind::Record(r) => {
            record(out, model, t, r);
            Ok(())
        }
    }
}

fn constants(out: &mut String, t: &TypeDef, c: &Constants) {
    out.push('\n');
    comment(out, &t.docs, &[]);
    for m in &c.members {
        comment(out, &m.docs, &[]);
        let _ = writeln!(out, "#define {} {}", m.c_name, typed_literal(c, m));
    }
}

/// The value with the C type of the family's `@repr`: unsigned families get a `U` (`ULL` for
/// `u64`) suffix, so that `0xffffffffU` is an `unsigned int`, not a `long long`. Flags and values
/// above `INT_MAX` read best in hex.
fn typed_literal(c: &Constants, m: &Constant) -> String {
    let suffix = match c.repr {
        Prim::U64 => "ULL",
        p if !p.is_signed() => "U",
        _ => return c_literal(c, m),
    };
    let v = m.value;
    if c.kind == ConstKind::Flags || v > i128::from(i32::MAX) {
        format!("{v:#x}{suffix}")
    } else {
        format!("{v}{suffix}")
    }
}

fn struct_name(t: &TypeDef) -> String {
    format!("__wasixv2_{}", names::snake(&t.name))
}

fn record(out: &mut String, model: &Model, t: &TypeDef, r: &Record) {
    if t.c_type.is_some() {
        // A record musl defines is asserted in wasixv2_asserts.c instead.
        return;
    }
    let kw = if r.is_union { "union" } else { "struct" };
    let name = struct_name(t);
    out.push('\n');
    comment(out, &t.docs, &[]);
    let _ = writeln!(out, "{kw} {name} {{");
    for f in &r.fields {
        for line in &f.docs {
            let _ = writeln!(out, "\t/* {} */", line.replace("*/", "* /"));
        }
        let member = f.c_name.clone().unwrap_or_else(|| names::snake(&f.name));
        let _ = writeln!(out, "\t{};", declarator(model, &f.ty, &member));
    }
    match r.aligned {
        Some(n) => {
            let _ = writeln!(out, "}} __attribute__((__aligned__({n})));");
        }
        None => out.push_str("};\n"),
    }
    let ty = format!("{kw} {name}");
    let _ = writeln!(
        out,
        "_Static_assert(sizeof({ty}) == {}, \"wasixv2: sizeof({ty})\");\n\
         _Static_assert(_Alignof({ty}) == {}, \"wasixv2: alignof({ty})\");",
        t.layout.size, t.layout.align
    );
    for f in &r.fields {
        let member = f.c_name.clone().unwrap_or_else(|| names::snake(&f.name));
        let _ = writeln!(
            out,
            "_Static_assert(__builtin_offsetof({ty}, {member}) == {}, \
             \"wasixv2: offsetof({ty}, {member})\");",
            f.offset
        );
    }
}

fn prim(p: Prim) -> &'static str {
    match p {
        Prim::U8 => "unsigned char",
        Prim::U16 => "unsigned short",
        Prim::U32 => "unsigned int",
        Prim::U64 => "unsigned long long",
        Prim::S8 => "signed char",
        Prim::S16 => "short",
        Prim::S32 => "int",
        Prim::S64 => "long long",
    }
}

/// `T name` (or `T name[N]`) for a record member of type `ty`.
fn declarator(model: &Model, ty: &TyRef, name: &str) -> String {
    match ty {
        TyRef::Prim(p) => format!("{} {name}", prim(*p)),
        TyRef::Array(elem, n) => format!("{}[{n}]", declarator(model, elem, name)),
        TyRef::Named(n) => {
            let def = model.type_def(n).expect("validated reference");
            match &def.kind {
                TypeKind::Record(r) => match &def.c_type {
                    Some(c) => format!("{c} {name}"),
                    // Defined earlier in this header (types keep their WIT order).
                    None => {
                        let kw = if r.is_union { "union" } else { "struct" };
                        format!("{kw} {} {name}", struct_name(def))
                    }
                },
                _ => {
                    let c = CType::of(model, ty).spelling();
                    let sep = if c.ends_with('*') { "" } else { " " };
                    format!("{c}{sep}{name}")
                }
            }
        }
    }
}

fn use_text(u: ExportUse) -> &'static str {
    match u {
        ExportUse::Process => "every process image",
        ExportUse::Thread => "thread_spawn",
        ExportUse::Vfork => "vfork",
        ExportUse::Signal => "signal_callback_register and signal delivery",
        ExportUse::FunctionTable => "function-table operations and signal delivery",
    }
}

/// Prototypes and typedefs of the functions crossing the boundary.
struct Header<'a> {
    model: &'a Model,
    /// The interfaces whose types this header defines.
    ext: &'a [&'a Interface],
}

impl Header<'_> {
    /// The C type of a param or result: `__wasixv2_<name>_t` for a scalar alias this header
    /// defines, else the builtin type of its wasm signature. Pointers stay `void *`: libc passes
    /// its own types to some of them (`jmp_buf` storage as the stack snapshot).
    fn spelling(&self, ty: &TyRef) -> String {
        if let TyRef::Named(n) = ty {
            let def = self.model.type_def(n).expect("validated reference");
            if matches!(def.kind, TypeKind::Alias(_))
                && self.ext.iter().any(|i| i.name == def.interface)
            {
                return format!("__wasixv2_{}_t", names::snake(n));
            }
        }
        CType::of(self.model, ty).spelling().to_string()
    }

    fn import(&self, out: &mut String, f: &Function) {
        let params: Vec<String> = f
            .params
            .iter()
            .map(|p| {
                f.c_params
                    .iter()
                    .find(|(n, _)| n == &p.name)
                    .map_or_else(|| self.spelling(&p.ty), |(_, c)| c.clone())
            })
            .collect();
        let ret = f
            .result
            .as_ref()
            .map_or("void".into(), |r| self.spelling(r));
        let noreturn = if f.noreturn { "_Noreturn " } else { "" };
        out.push('\n');
        comment(out, &f.docs, &[]);
        let _ = writeln!(
            out,
            "__WASIXV2_EXT_IMPORT({name})\n{noreturn}{ret} __wasixv2_ext_{name}({params});",
            name = f.import_name,
            params = param_list(params),
        );
    }

    fn exports(&self, out: &mut String, guest: &GuestExports) {
        let _ = write!(out, "\n/* ==== Guest exports ==== */\n\n");
        let mut required = vec!["Globals and tables the host needs:".to_string()];
        for g in &guest.globals {
            let ty = self.spelling(&g.ty);
            let m = if g.mutable { "mutable " } else { "" };
            required.push(format!(
                "- {} ({m}{ty}), for {}",
                g.name,
                use_text(g.required_for)
            ));
        }
        for t in &guest.tables {
            required.push(format!(
                "- {} (funcref table), for {}",
                t.name,
                use_text(t.required_for)
            ));
        }
        comment(out, &guest.docs, &[]);
        comment(out, &required, &[]);
        for f in &guest.functions {
            let params = f.params.iter().map(|p| self.spelling(&p.ty)).collect();
            let ret = f
                .result
                .as_ref()
                .map_or("void".into(), |r| self.spelling(r));
            out.push('\n');
            comment(
                out,
                &f.docs,
                &[format!("Required for {}.", use_text(f.required_for))],
            );
            let _ = writeln!(
                out,
                "typedef {ret} __wasixv2_export_{}_t({});",
                names::export_typedef(&f.export_name),
                param_list(params),
            );
        }
    }
}

fn param_list(params: Vec<String>) -> String {
    if params.is_empty() {
        "void".to_string()
    } else {
        params.join(", ")
    }
}

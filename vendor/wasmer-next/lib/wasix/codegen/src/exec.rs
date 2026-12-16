//! [`Model`] -> Rust source for `wasix-exec`: the import module name, `imports()` and one async
//! import shim per function. A shim decodes the wasm32 arguments, calls the `Syscalls` method,
//! then takes the return-to-guest path.

use std::fmt::Write as _;

use anyhow::{Result, bail};

use crate::ir::{ExportUse, Model, names};
use crate::rust::{header, prim};
use crate::shape::{Method, Param, decode, decode_types, encode, methods, slice_type, uses_slice};

/// Items the generated module names, which ABI types must not shadow.
const LOCAL_ITEMS: &[&str] = &[
    "Arc",
    "AsyncEnv",
    "Caller",
    "Control",
    "ExecEnv",
    "Function",
    "FunctionEnv",
    "GuestMemory",
    "ImportEnv",
    "Imports",
    "Module",
    "RuntimeError",
    "StoreMut",
    "Syscalls",
    "TaskId",
    "UserSlice",
    "UserSliceMut",
];

/// Generates the (unformatted) module for `model`.
pub fn generate(model: &Model, source: &str) -> Result<String> {
    let methods = methods(model)?;
    let types = decode_types(model, &methods);
    if let Some(t) = types.iter().find(|t| LOCAL_ITEMS.contains(&t.as_str())) {
        bail!("ABI type `{t}` collides with an item of wasix-exec");
    }
    let mut g = Gen {
        model,
        out: String::new(),
    };
    g.out.push_str(&header(source));
    g.prelude(&methods, &types);
    g.imports(&methods);
    g.guest_exports();
    for m in &methods {
        g.shim(m);
    }
    Ok(g.out)
}

struct Gen<'a> {
    model: &'a Model,
    out: String,
}

impl Gen<'_> {
    fn line(&mut self, s: &str) {
        self.out.push_str(s);
        self.out.push('\n');
    }

    fn prelude(&mut self, methods: &[Method], types: &std::collections::BTreeSet<String>) {
        self.line("");
        if !types.is_empty() {
            let types: Vec<&str> = types.iter().map(String::as_str).collect();
            let _ = writeln!(self.out, "use wlk_abi::{{{}}};", types.join(", "));
        }
        let mut items = vec!["Caller", "Control", "Syscalls"];
        items.extend(
            [false, true]
                .into_iter()
                .filter(|m| uses_slice(methods, *m))
                .map(slice_type),
        );
        let _ = writeln!(self.out, "use wlk_syscalls::{{{}}};", items.join(", "));
        self.line(
            "use wasmer::{AsyncEnv, Function, FunctionEnv, Imports, Module, RuntimeError, StoreMut};",
        );
        self.line("");
        self.line(
            "use crate::{ExecEnv, ImportEnv, caller_parts, memory::GuestMemory, return_to_guest, syscall_import::syscall_import};",
        );
        let module = methods.first().map_or("", |m| m.module);
        self.line("");
        self.line("/// Name of the import module that holds every syscall and extension.");
        let _ = writeln!(self.out, "pub const IMPORT_MODULE: &str = \"{module}\";");
        self.line("");
        self.line("/// Name of the custom section that declares the ABI version a module speaks.");
        let _ = writeln!(
            self.out,
            "pub const ABI_SECTION: &str = \"{}\";",
            self.model.namespace.abi_section()
        );
    }

    /// `guest_exports`: what the host calls into or reads from the guest, from `@guest-exports`.
    fn guest_exports(&mut self) {
        let Some(guest) = &self.model.guest else {
            return;
        };
        let valtype = |ty: &crate::ir::TyRef| match self.model.valtype(ty) {
            Some(crate::ir::ValType::I64) => "Type::I64",
            _ => "Type::I32",
        };
        let usage = |u: ExportUse| match u {
            ExportUse::Process => "ExportUse::Process",
            ExportUse::Thread => "ExportUse::Thread",
            ExportUse::Vfork => "ExportUse::Vfork",
            ExportUse::Signal => "ExportUse::Signal",
            ExportUse::FunctionTable => "ExportUse::FunctionTable",
        };
        let mut out = String::new();
        let _ = writeln!(
            out,
            "\n/// The guest exports the host needs (`{}`).",
            guest.name
        );
        out.push_str("pub mod guest_exports {\n");
        out.push_str("use wasmer::Type;\n");
        out.push_str(
            "use crate::exports::{ExportUse, FunctionExport, GlobalExport, TableExport};\n",
        );
        let mut functions = Vec::new();
        for f in &guest.functions {
            let name = names::export_const(&f.name);
            let params: Vec<_> = f.params.iter().map(|p| valtype(&p.ty)).collect();
            let results: Vec<_> = f.result.iter().map(valtype).collect();
            for line in &f.docs {
                let _ = writeln!(out, "/// {line}");
            }
            let _ = writeln!(
                out,
                "pub const {name}: FunctionExport = FunctionExport {{ name: \"{}\", params: &[{}], \
                 results: &[{}], noreturn: {}, required_for: {} }};",
                f.export_name,
                params.join(", "),
                results.join(", "),
                f.noreturn,
                usage(f.required_for),
            );
            functions.push(name);
        }
        let mut globals = Vec::new();
        for g in &guest.globals {
            let name = names::export_const(&g.name);
            let _ = writeln!(
                out,
                "pub const {name}: GlobalExport = GlobalExport {{ name: \"{}\", ty: {}, \
                 mutable: {}, required_for: {} }};",
                g.name,
                valtype(&g.ty),
                g.mutable,
                usage(g.required_for),
            );
            globals.push(name);
        }
        let mut tables = Vec::new();
        for t in &guest.tables {
            let name = names::export_const(&t.name);
            let _ = writeln!(
                out,
                "pub const {name}: TableExport = TableExport {{ name: \"{}\", required_for: {} }};",
                t.name,
                usage(t.required_for),
            );
            tables.push(name);
        }
        let _ = writeln!(
            out,
            "pub const FUNCTIONS: &[FunctionExport] = &[{}];\n\
             pub const GLOBALS: &[GlobalExport] = &[{}];\n\
             pub const TABLES: &[TableExport] = &[{}];\n}}",
            functions.join(", "),
            globals.join(", "),
            tables.join(", ")
        );
        self.out.push_str(&out);
    }

    fn imports(&mut self, methods: &[Method]) {
        self.line("");
        self.line(
            "/// The functions of [`IMPORT_MODULE`] that `module` imports, for an instance whose environment",
        );
        self.line(
            "/// is `env`. Only those: every instance (each thread, each image) defines its own. An import",
        );
        self.line("/// no syscall answers to stays undefined, and the module fails to link.");
        self.line(
            "pub(crate) fn imports<S>(store: &mut StoreMut<'_>, env: &FunctionEnv<ExecEnv<S>>, module: &Module) -> Imports",
        );
        self.line("where S: Syscalls + Control + Send + Sync + 'static,");
        self.line("{");
        self.line("let mut imports = Imports::new();");
        self.line("for import in module.imports().functions() {");
        self.line("if import.module() != IMPORT_MODULE { continue; }");
        self.line("let function = match import.name() {");
        for m in methods {
            // A syscall ends inside its own call ([`syscall_import`]); the imports that switch
            // the guest's stack must suspend it.
            let make = if matches!(m.name.as_str(), "context_create" | "context_switch") {
                "Function::new_typed_async"
            } else {
                "syscall_import"
            };
            let _ = writeln!(
                self.out,
                "\"{}\" => {make}(store, env, {}::<S>),",
                m.f.import_name, m.name
            );
        }
        self.line("_ => continue,");
        self.line("};");
        self.line("imports.define(IMPORT_MODULE, import.name(), function);");
        self.line("}");
        self.line("imports");
        self.line("}");
    }

    fn shim(&mut self, m: &Method) {
        let mut params = vec!["cx: &mut AsyncEnv<ExecEnv<S>>".to_string()];
        params.extend(
            m.raw
                .iter()
                .map(|r| format!("{}: {}", r.name, prim(r.prim))),
        );
        let result = if m.ret.is_some() {
            prim(m.raw_ret)
        } else {
            "()"
        };
        self.line("");
        if params.len() > 7 {
            self.line("#[allow(clippy::too_many_arguments)]");
        }
        let contexts = matches!(
            m.name.as_str(),
            "context_create" | "context_switch" | "context_destroy"
        );
        let _ = writeln!(
            self.out,
            "async fn {}<S>({}) -> Result<{result}, RuntimeError>",
            m.name,
            params.join(", ")
        );
        self.line("where S: Syscalls + Control + Send + Sync + 'static,");
        self.line("{");
        self.line("let env = ImportEnv::new(cx);");
        self.line("let (syscalls, task, eligibility) = caller_parts(&env);");
        self.line("let memory = GuestMemory { env: &env };");
        let functions = matches!(
            m.name.as_str(),
            "call_dynamic"
                | "reflect_signature"
                | "closure_allocate"
                | "closure_prepare"
                | "closure_free"
                | "context_create"
                | "context_switch"
                | "context_destroy"
                | "signal_callback_register"
        );
        if functions {
            self.line("let unwind = crate::GuestUnwind::new(&env).await;");
            if contexts {
                self.line("let functions = crate::GuestFunctionOperations::new(&env, &unwind).with_context_support(crate::context_operations_supported(&env));");
            } else {
                self.line("let functions = crate::GuestFunctionOperations::new(&env, &unwind);");
            }
            self.line("let caller = Caller::new(task, &memory).with_functions(&functions);");
        } else if matches!(
            m.name.as_str(),
            "dl_open" | "dl_sym" | "dl_close" | "dl_next_init"
        ) {
            self.line("let dynamic_linker = crate::GuestDynamicLinker::new(&env);");
            self.line(
                "let caller = Caller::new(task, &memory).with_dynamic_linker(&dynamic_linker);",
            );
        } else {
            self.line("let caller = Caller::new(task, &memory);");
        }
        self.line("let caller = eligibility.apply(caller);");
        // Qualified, since method syntax would find `Arc::clone` before `Syscalls::clone`.
        let mut args = vec!["&*syscalls".to_string(), "&caller".to_string()];
        args.extend(m.params.iter().map(|p| self.arg(m, p)));
        // The return-to-guest path answers `None` when a signal handler asks for the call to be
        // restarted (`SA_RESTART`), so the call runs again with the same arguments.
        self.line("loop {");
        let _ = writeln!(
            self.out,
            "let ret = Syscalls::{}({}).await;",
            m.name,
            args.join(", ")
        );
        if functions {
            self.line("let ret = unwind.finish(&env, ret).await?;");
        }
        match &m.ret {
            Some(t) => {
                let ret = match encode(self.model, t, "v", m.raw_ret) {
                    Some(expr) => format!("ret.map(|v| {expr})"),
                    None => "ret".to_string(),
                };
                let _ = writeln!(
                    self.out,
                    "if let Some(ret) = return_to_guest(&env, &*syscalls, task, {ret}).await {{ return ret; }}"
                );
            }
            None => {
                // TODO: a vfork child's `exit`, `exit_group` and successful `execve` resume the
                // parent, so the call returns to the guest; the return path needs a
                // `GuestAction` for that instead of this trap.
                self.line(
                    "if let Some(ret) = return_to_guest(&env, &*syscalls, task, ret.map(|()| 0)).await {",
                );
                self.line("ret?;");
                let _ = writeln!(
                    self.out,
                    "return Err(RuntimeError::new(\"`{}` returned to the guest\"));",
                    m.f.import_name
                );
                self.line("}");
            }
        }
        self.line("}");
        self.line("}");
    }

    fn arg(&self, m: &Method, p: &Param) -> String {
        match p {
            Param::Value { raw, .. } => decode(self.model, &m.raw[*raw]),
            Param::Slice {
                mutable, ptr, len, ..
            } => format!(
                "{}::new({} as u32, {} as u32)",
                slice_type(*mutable),
                m.raw[*ptr].name,
                m.raw[*len].name
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::syscalls::tests::model;

    #[test]
    fn shims_decode_and_encode() {
        let out = generate(
            &model(
                "/// @slice(buf, count)\n/// @returns(u32)\nread: func(fd: fd, buf: buf, count: usize) -> slong;\n\
                 /// @returns(fd)\nopenat: func(dfd: fd, path: cstr, mode: u32, pos: s64) -> slong;\n\
                 /// @noreturn\nexit-group: func(error-code: s32);\ngetpid: func() -> slong;\n\
                 lseek: func(fd: fd, offset: s64, whence: u32) -> s64;",
            ),
            "t.wit",
        )
        .unwrap();
        for want in [
            "pub const IMPORT_MODULE: &str = \"m\";",
            "pub(crate) fn imports<S>(store: &mut StoreMut<'_>, env: &FunctionEnv<ExecEnv<S>>, module: &Module) -> Imports",
            "if import.module() != IMPORT_MODULE { continue; }",
            "\"exit_group\" => syscall_import(store, env, exit_group::<S>),",
            "_ => continue,",
            "imports.define(IMPORT_MODULE, import.name(), function);",
            "async fn read<S>(cx: &mut AsyncEnv<ExecEnv<S>>, fd: i32, buf: i32, count: i32) -> Result<i32, RuntimeError>",
            "let env = ImportEnv::new(cx);",
            "let ret = Syscalls::read(&*syscalls, &caller, Fd(fd), UserSliceMut::new(buf as u32, count as u32)).await;",
            "if let Some(ret) = return_to_guest(&env, &*syscalls, task, ret.map(|v| v as i32)).await { return ret; }",
            "let ret = Syscalls::openat(&*syscalls, &caller, Fd(dfd), Cstr::new(path as u32), mode as u32, pos).await;",
            "if let Some(ret) = return_to_guest(&env, &*syscalls, task, ret.map(|v| v.0)).await { return ret; }",
            "async fn exit_group<S>(cx: &mut AsyncEnv<ExecEnv<S>>, error_code: i32) -> Result<(), RuntimeError>",
            "return Err(RuntimeError::new(\"`exit_group` returned to the guest\"));",
            "if let Some(ret) = return_to_guest(&env, &*syscalls, task, ret).await { return ret; }\n",
            "async fn lseek<S>(cx: &mut AsyncEnv<ExecEnv<S>>, fd: i32, offset: i64, whence: i32) -> Result<i64, RuntimeError>",
            "use wlk_abi::{Cstr, Fd};",
            "use wlk_syscalls::{Caller, Control, Syscalls, UserSliceMut};",
            "use crate::{ExecEnv, ImportEnv, caller_parts, memory::GuestMemory, return_to_guest, syscall_import::syscall_import};",
            "use wasmer::{AsyncEnv, Function, FunctionEnv, Imports, Module, RuntimeError, StoreMut};",
        ] {
            assert!(out.contains(want), "missing `{want}` in:\n{out}");
        }
    }
}

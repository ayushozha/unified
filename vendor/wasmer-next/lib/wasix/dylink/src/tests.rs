use crate::{BindingMode, BindingTarget, FixupKind, Module, Plan, PlanError};
use wasmparser::SymbolFlags;

fn leb(mut n: u32, out: &mut Vec<u8>) {
    loop {
        let byte = (n & 127) as u8;
        n >>= 7;
        out.push(byte | if n != 0 { 128 } else { 0 });
        if n == 0 {
            break;
        }
    }
}

fn string(s: &str, out: &mut Vec<u8>) {
    leb(s.len() as u32, out);
    out.extend_from_slice(s.as_bytes());
}

fn section(id: u8, body: &[u8], out: &mut Vec<u8>) {
    out.push(id);
    leb(body.len() as u32, out);
    out.extend_from_slice(body);
}

pub(crate) fn bytes(
    wat: &str,
    size: [u32; 4],
    needed: &[&str],
    exports: &[(&str, SymbolFlags)],
    imports: &[(&str, &str, SymbolFlags)],
) -> Vec<u8> {
    let mut info = Vec::new();
    for value in size {
        leb(value, &mut info);
    }
    let mut data = Vec::new();
    string("dylink.0", &mut data);
    section(1, &info, &mut data);
    let mut info = Vec::new();
    leb(needed.len() as u32, &mut info);
    for name in needed {
        string(name, &mut info);
    }
    section(2, &info, &mut data);
    let mut info = Vec::new();
    leb(exports.len() as u32, &mut info);
    for (name, flags) in exports {
        string(name, &mut info);
        leb(flags.bits(), &mut info);
    }
    section(3, &info, &mut data);
    let mut info = Vec::new();
    leb(imports.len() as u32, &mut info);
    for (module, name, flags) in imports {
        string(module, &mut info);
        string(name, &mut info);
        leb(flags.bits(), &mut info);
    }
    section(4, &info, &mut data);
    let mut wasm = wat::parse_str(wat).unwrap();
    section(0, &data, &mut wasm);
    wasm
}

fn module(wat: &str, needed: &[&str]) -> Module {
    Module::parse(&bytes(wat, [16, 2, 2, 0], needed, &[], &[])).unwrap()
}

#[test]
fn rejects_invalid_wasm_missing_and_duplicate_metadata() {
    assert!(Module::parse(b"not wasm").is_err());
    assert!(Module::parse(&wat::parse_str("(module)").unwrap()).is_err());
    let mut wasm = bytes("(module)", [0; 4], &[], &[], &[]);
    let custom = wasm[8..].to_vec();
    wasm.extend(custom);
    assert!(Module::parse(&wasm).is_err());
    assert!(Module::parse(&bytes("(module)", [0, 32, 0, 0], &[], &[], &[])).is_err());
    assert!(
        Module::parse(&bytes(
            "(module)",
            [0; 4],
            &[],
            &[("absent", SymbolFlags::empty())],
            &[]
        ))
        .is_err()
    );
}

#[test]
fn cycles_diamonds_and_layouts_are_deterministic() {
    let modules = [
        module("(module)", &["b", "c"]),
        module("(module)", &["c"]),
        module("(module)", &["a"]),
    ];
    let deps = [vec![1, 2], vec![2], vec![0]];
    let plan = Plan::new(&modules, &deps, 0, &[], BindingMode::Now).unwrap();
    assert_eq!(plan.load_order, [0, 1, 2]);
    assert_eq!(plan.initialization_order, [2, 1, 0]);
    assert_eq!(plan.layouts[0].memory.start, 0);
    assert_eq!(plan.layouts[2].memory, 32..48);
    assert_eq!(plan.layouts[0].table.start, 3);
    assert_eq!(plan.layouts[2].table, 7..9);
    assert!(
        Plan::new(
            &modules,
            &[vec![1], vec![2], vec![0]],
            0,
            &[],
            BindingMode::Now
        )
        .is_err()
    );
    assert!(
        Plan::new(
            &modules,
            &[vec![1, 9], vec![2], vec![0]],
            0,
            &[],
            BindingMode::Now
        )
        .is_err()
    );
}

#[test]
fn layout_catches_wasm32_overflow_and_respects_alignment() {
    let first = Module::parse(&bytes("(module)", [3, 0, 1, 0], &["b"], &[], &[])).unwrap();
    let second = Module::parse(&bytes("(module)", [4, 4, 1, 3], &[], &[], &[])).unwrap();
    let p = Plan::new(
        &[first, second],
        &[vec![1], vec![]],
        0,
        &[],
        BindingMode::Now,
    )
    .unwrap();
    assert_eq!(p.layouts[1].memory, 16..20);
    assert_eq!(p.layouts[1].table, 8..9);
    let huge = Module::parse(&bytes(
        "(module)",
        [u32::MAX, 0, u32::MAX, 0],
        &["b"],
        &[],
        &[],
    ))
    .unwrap();
    assert!(matches!(
        Plan::new(
            &[huge, module("(module)", &[])],
            &[vec![1], vec![]],
            0,
            &[],
            BindingMode::Now
        ),
        Err(PlanError::LayoutOverflow)
    ));
}

#[test]
fn direct_and_got_bindings_reuse_function_slots() {
    let modules = [
        module(
            r#"(module
      (import "env" "f" (func (param i32) (result i32)))
      (import "GOT.func" "f" (global (mut i32)))
      (import "GOT.func" "f" (global (mut i32)))
      (import "GOT.mem" "data" (global (mut i32))))"#,
            &["lib"],
        ),
        module(
            r#"(module (func (export "f") (param i32) (result i32) local.get 0)
        (global (export "data") i32 (i32.const 4)))"#,
            &[],
        ),
    ];
    let p = Plan::new(&modules, &[vec![1], vec![]], 0, &[], BindingMode::Now).unwrap();
    assert_eq!(p.fixups.len(), 4);
    assert_eq!(p.fixups[0].kind, FixupKind::DirectFunction);
    assert_eq!(p.fixups[1].kind, FixupKind::GotFunction);
    assert_eq!(p.fixups[1].target, p.fixups[2].target);
    assert!(matches!(
        p.fixups[1].target,
        BindingTarget::Function { module: 1, .. }
    ));
    assert!(matches!(
        p.fixups[3].target,
        BindingTarget::Data {
            module: 1,
            offset: Some(4),
            ..
        }
    ));
}

#[test]
fn missing_strong_weak_lazy_and_host_imports_are_distinct() {
    let m = Module::parse(&bytes(
        r#"(module
      (import "env" "missing" (func))
      (import "GOT.mem" "weak" (global (mut i32)))
      (import "wasixv2" "dl_open" (func)))"#,
        [0; 4],
        &[],
        &[],
        &[("GOT.mem", "weak", SymbolFlags::BINDING_WEAK)],
    ))
    .unwrap();
    assert!(matches!(
        Plan::new(
            std::slice::from_ref(&m),
            &[vec![]],
            0,
            &[],
            BindingMode::Now
        ),
        Err(PlanError::MissingSymbol { .. })
    ));
    let p = Plan::new(&[m], &[vec![]], 0, &[], BindingMode::Lazy).unwrap();
    assert_eq!(p.fixups[0].target, BindingTarget::Deferred);
    assert_eq!(p.fixups[1].target, BindingTarget::WeakZero);
    assert_eq!(p.fixups[2].target, BindingTarget::Host);
}

#[test]
fn visibility_scope_and_first_definition_follow_musl() {
    let caller = module("(module (import \"env\" \"f\" (func)))", &["local"]);
    let hidden = Module::parse(&bytes(
        "(module (func (export \"f\")))",
        [0; 4],
        &[],
        &[("f", SymbolFlags::VISIBILITY_HIDDEN)],
        &[],
    ))
    .unwrap();
    let local = module("(module (func (export \"f\")))", &[]);
    let weak = Module::parse(&bytes(
        "(module (func (export \"f\")))",
        [0; 4],
        &[],
        &[("f", SymbolFlags::BINDING_WEAK)],
        &[],
    ))
    .unwrap();
    let modules = [caller, local, hidden, weak];
    let deps = [vec![1], vec![], vec![], vec![]];
    let p = Plan::new(&modules, &deps, 0, &[2, 3], BindingMode::Now).unwrap();
    assert!(matches!(
        p.fixups[0].target,
        BindingTarget::Function { module: 3, .. }
    ));
    let p = Plan::new(&modules, &deps, 0, &[], BindingMode::Now).unwrap();
    assert!(matches!(
        p.fixups[0].target,
        BindingTarget::Function { module: 1, .. }
    ));
}

#[test]
fn type_mismatch_is_not_a_missing_lazy_symbol() {
    let modules = [
        module("(module (import \"env\" \"f\" (func (param i32))))", &["b"]),
        module("(module (func (export \"f\")))", &[]),
    ];
    assert!(matches!(
        Plan::new(&modules, &[vec![1], vec![]], 0, &[], BindingMode::Lazy),
        Err(PlanError::TypeMismatch { .. })
    ));
}

#[test]
fn runtime_paths_unknown_sections_and_untrusted_helpers_are_retained() {
    let mut data = Vec::new();
    string("dylink.0", &mut data);
    section(1, &[0; 4], &mut data);
    let mut paths = Vec::new();
    leb(2, &mut paths);
    string("$ORIGIN", &mut paths);
    string("/lib", &mut paths);
    section(5, &paths, &mut data);
    let mut arch = Vec::new();
    string("wasm32", &mut arch);
    section(6, &arch, &mut data);
    section(99, &[1, 2, 3], &mut data);
    let mut wasm = wat::parse_str(include_str!("fixtures/initialization.wat")).unwrap();
    section(0, &data, &mut wasm);
    let m = Module::parse(&wasm).unwrap();
    assert_eq!(m.runtime_path(), ["$ORIGIN", "/lib"]);
    assert_eq!(m.unknown_subsections(), [(6, arch), (99, vec![1, 2, 3])]);
    assert!(m.start().is_some());
    assert!(m.exports().contains_key("__wasm_init_tls"));
    let p = Plan::new(&[m], &[vec![]], 0, &[], BindingMode::Now).unwrap();
    assert_eq!(p.fixups[0].target, BindingTarget::Host);
}

#[test]
fn caller_and_asyncify_fixtures_do_not_imply_a_runtime_contract() {
    let m = module(include_str!("fixtures/provenance.wat"), &[]);
    assert_eq!(m.exports()["__dso_handle"].offset, None);
    assert_eq!(m.imports()[0].name, "__memory_base");
    let m = module(include_str!("fixtures/asyncify.wat"), &[]);
    assert!(m.exports().contains_key("asyncify_start_unwind"));
    assert!(matches!(
        Plan::new(&[m], &[vec![]], 0, &[], BindingMode::Now),
        Err(PlanError::MissingSymbol { .. })
    ));
}

#[test]
fn rejects_malformed_subsection_flags_and_nonmutable_got() {
    let invalid = SymbolFlags::BINDING_LOCAL | SymbolFlags::BINDING_WEAK;
    assert!(
        Module::parse(&bytes(
            "(module (func (export \"f\")))",
            [0; 4],
            &[],
            &[("f", invalid)],
            &[]
        ))
        .is_err()
    );
    let m = module("(module (import \"GOT.mem\" \"data\" (global i32)))", &[]);
    assert!(Plan::new(&[m], &[vec![]], 0, &[], BindingMode::Lazy).is_err());
    for body in [&[0, 0, 0][..], &[0, 0, 0, 0, 1][..]] {
        let mut data = Vec::new();
        string("dylink.0", &mut data);
        section(1, body, &mut data);
        let mut wasm = wat::parse_str("(module)").unwrap();
        section(0, &data, &mut wasm);
        assert!(
            Module::parse(&wasm).is_err(),
            "accepted a truncated or trailing memory-info field"
        );
    }
}

#[test]
fn dependency_relocations_see_the_local_load_group() {
    let modules = [
        module("(module (func (export \"main_fn\")))", &["child"]),
        module("(module (import \"env\" \"main_fn\" (func)))", &[]),
    ];
    let p = Plan::new(&modules, &[vec![1], vec![]], 0, &[], BindingMode::Now).unwrap();
    assert!(matches!(
        p.fixups[0].target,
        BindingTarget::Function { module: 0, .. }
    ));
}

#[test]
fn tls_absolute_and_deferred_global_values_stay_distinct() {
    let caller = module(
        r#"(module
      (import "GOT.mem" "tls" (global (mut i32)))
      (import "GOT.mem" "absolute" (global (mut i32)))
      (import "GOT.mem" "dynamic" (global (mut i32))))"#,
        &["b"],
    );
    let provider = Module::parse(&bytes(
        r#"(module
      (import "env" "__memory_base" (global i32))
      (global (export "tls") i32 (i32.const 8))
      (global (export "absolute") i32 (i32.const 64))
      (global (export "dynamic") i32 (global.get 0)))"#,
        [16, 0, 0, 0],
        &[],
        &[
            ("tls", SymbolFlags::TLS),
            ("absolute", SymbolFlags::ABSOLUTE),
        ],
        &[],
    ))
    .unwrap();
    let p = Plan::new(
        &[caller, provider],
        &[vec![1], vec![]],
        0,
        &[],
        BindingMode::Now,
    )
    .unwrap();
    assert!(matches!(
        p.fixups[0].target,
        BindingTarget::Data {
            tls: true,
            absolute: false,
            offset: Some(8),
            ..
        }
    ));
    assert!(matches!(
        p.fixups[1].target,
        BindingTarget::Data {
            tls: false,
            absolute: true,
            offset: Some(64),
            ..
        }
    ));
    assert!(matches!(
        p.fixups[2].target,
        BindingTarget::Data { offset: None, .. }
    ));
    assert!(
        p.deferred_checks
            .contains(&crate::DeferredCheck::GlobalValue {
                module: 1,
                index: 3
            })
    );
}

#[test]
fn hidden_definition_binds_locally_even_in_a_preempting_global_scope() {
    let caller = Module::parse(&bytes(
        r#"(module
      (import "GOT.func" "f" (global (mut i32)))
      (func (export "f")))"#,
        [0; 4],
        &[],
        &[("f", SymbolFlags::VISIBILITY_HIDDEN)],
        &[],
    ))
    .unwrap();
    let preemptor = module("(module (func (export \"f\")))", &[]);
    let p = Plan::new(
        &[caller, preemptor],
        &[vec![], vec![]],
        0,
        &[1],
        BindingMode::Now,
    )
    .unwrap();
    assert!(matches!(
        p.fixups[0].target,
        BindingTarget::Function { module: 0, .. }
    ));
    assert!(p.deferred_checks.iter().any(|check| matches!(
        check,
        crate::DeferredCheck::FunctionIdentity { module: 0, .. }
    )));
}

#[test]
fn duplicate_subsections_unknown_flags_and_missing_import_metadata_are_rejected() {
    let mut data = Vec::new();
    string("dylink.0", &mut data);
    section(1, &[0; 4], &mut data);
    section(1, &[0; 4], &mut data);
    let mut wasm = wat::parse_str("(module)").unwrap();
    section(0, &data, &mut wasm);
    assert!(Module::parse(&wasm).is_err());
    let unknown = SymbolFlags::from_bits_retain(1 << 31);
    assert!(
        Module::parse(&bytes(
            "(module (func (export \"f\")))",
            [0; 4],
            &[],
            &[("f", unknown)],
            &[]
        ))
        .is_err()
    );
    assert!(
        Module::parse(&bytes(
            "(module)",
            [0; 4],
            &[],
            &[],
            &[("env", "missing", SymbolFlags::BINDING_WEAK)]
        ))
        .is_err()
    );
}

#[test]
fn graph_indices_and_wasm_indices_have_separate_validation() {
    let m = module("(module)", &[]);
    assert!(
        Plan::new(
            std::slice::from_ref(&m),
            &[vec![]],
            1,
            &[],
            BindingMode::Now
        )
        .is_err()
    );
    assert!(Plan::new(std::slice::from_ref(&m), &[], 0, &[], BindingMode::Now).is_err());
    assert!(Plan::new(&[m], &[vec![]], 0, &[1], BindingMode::Now).is_err());
    // Hand-authored export of an absent function. Validation must fail before metadata indexing.
    let mut wasm = wat::parse_str("(module)").unwrap();
    section(7, &[1, 1, b'f', 0, 99], &mut wasm);
    assert!(Module::parse(&wasm).is_err());
}

fn reservation(range: std::ops::Range<u64>) -> [std::ops::Range<u64>; 1] {
    [range]
}

#[test]
fn signal_handler_sentinels_are_not_dynamic_table_slots() {
    let m = Module::parse(&bytes(
        "(module (import \"GOT.func\" \"f\" (global (mut i32))) (func (export \"f\")))",
        [0; 4],
        &[],
        &[],
        &[],
    ))
    .unwrap();
    let plan = Plan::new(&[m], &[vec![]], 0, &[], BindingMode::Now).unwrap();
    assert!(plan.layouts[0].table.start >= 3);
    assert!(matches!(
        plan.fixups[0].target,
        BindingTarget::Function {
            slot: Some(3..),
            ..
        }
    ));
}

#[test]
fn side_only_classification_requires_a_core_module_without_an_entry() {
    let component =
        wat::parse_str(r#"(component (core module (@custom "dylink.0" "\01\04\00\00\00\00")))"#)
            .unwrap();
    assert!(!crate::is_side_only(&component).unwrap());
    for entry in ["_start", "_initialize"] {
        let source = bytes(
            &format!(r#"(module (func (export "{entry}")))"#),
            [0; 4],
            &[],
            &[],
            &[],
        );
        assert!(!crate::is_side_only(&source).unwrap());
    }
}

#[test]
fn lld_omitted_undefined_weak_annotations_do_not_create_imports() {
    let flags = SymbolFlags::UNDEFINED | SymbolFlags::BINDING_WEAK | SymbolFlags::VISIBILITY_HIDDEN;
    let wasm = bytes(
        "(module)",
        [0; 4],
        &[],
        &[],
        &[("env", "__init_array_start", flags)],
    );
    let module = Module::parse(&wasm).unwrap();
    assert!(module.imports().is_empty());
    assert_eq!(
        module.omitted_weak_imports()[&("env".into(), "__init_array_start".into())],
        flags
    );
    assert!(
        Module::parse(&bytes(
            "(module)",
            [0; 4],
            &[],
            &[],
            &[("env", "strong", SymbolFlags::UNDEFINED)]
        ))
        .is_err()
    );
}

#[test]
fn semantic_weak_import_flags_apply_to_got_and_ambiguous_flags_fail() {
    let flags = SymbolFlags::UNDEFINED | SymbolFlags::BINDING_WEAK;
    let wat = "(module (import \"GOT.mem\" \"weak\" (global (mut i32))))";
    let wasm = bytes(wat, [0; 4], &[], &[], &[("env", "weak", flags)]);
    let module = Module::parse(&wasm).unwrap();
    assert_eq!(module.imports()[0].flags, flags);
    assert!(module.omitted_weak_imports().is_empty());
    let plan = Plan::new(&[module], &[vec![]], 0, &[], BindingMode::Now).unwrap();
    assert_eq!(plan.fixups[0].target, BindingTarget::WeakZero);
    let wasm = bytes(
        wat,
        [0; 4],
        &[],
        &[],
        &[
            ("env", "weak", flags),
            ("GOT.mem", "weak", SymbolFlags::empty()),
        ],
    );
    assert!(Module::parse(&wasm).is_err());
}

#[test]
fn a_dynamic_module_with_an_active_data_segment_is_refused() {
    // Every thread's instance would apply it again, over data the program changed.
    let active = bytes(
        r#"(module (memory 1) (data (i32.const 0) "x"))"#,
        [0; 4],
        &[],
        &[],
        &[],
    );
    assert!(matches!(
        Module::parse(&active),
        Err(PlanError::Unsupported(
            "active data segment in a dynamic module"
        ))
    ));
    let passive = bytes(r#"(module (memory 1) (data "x"))"#, [0; 4], &[], &[], &[]);
    assert!(Module::parse(&passive).is_ok());
}

#[test]
fn element_segments_are_placed_from_metadata_and_functions_named_by_their_exports() {
    use crate::metadata::Placement;
    let module = Module::parse(&bytes(
        r#"(module
          (import "env" "__table_base" (global $table i32))
          (import "env" "host" (func $host))
          (table 8 funcref)
          (func $a (export "a") (export "alias"))
          (func $b)
          (elem (global.get $table) func $a $host)
          (elem (i32.const 7) funcref (ref.func $b) (ref.null func))
          (elem declare func $b))"#,
        [0; 4],
        &[],
        &[],
        &[],
    ))
    .unwrap();
    let globals = std::collections::BTreeMap::from([(0, 5)]);
    assert_eq!(
        module.placements(&globals, &reservation(5..9)).unwrap(),
        [
            Placement {
                index: 5,
                functions: vec![Some(1), Some(0)]
            },
            Placement {
                index: 7,
                functions: vec![Some(2), None]
            },
        ]
    );
    // A segment outside the module's own part of the table, or at an unknown base.
    assert!(module.placements(&globals, &reservation(5..8)).is_err());
    assert!(
        module
            .placements(&Default::default(), &reservation(0..9))
            .is_err()
    );
    assert_eq!(module.function_name(1), Some("a"));
    assert_eq!(module.function_name(2), None);
    assert_eq!(module.defined_tables, 1);
}

/// A main is read from its compiled module, such as one read back from an artifact: that
/// says of the module what its own bytes say, whichever backend compiled it.
#[cfg(any(feature = "engine-tests", all(feature = "js", target_arch = "wasm32")))]
#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn a_compiled_module_gives_the_metadata_its_bytes_do() {
    use wasmer::{Engine, Module as Compiled};
    // What a linked program has: every kind of import and export, globals that start from
    // constants, from imports and from a sum, and element segments at a constant, at a
    // base, past a base, and with an empty slot.
    let main = bytes(
        r#"(module
          (import "env" "memory" (memory 1 4 shared))
          (import "env" "__indirect_function_table" (table 4 funcref))
          (import "env" "__memory_base" (global $base i32))
          (import "env" "__table_base" (global $table i32))
          (import "env" "__stack_pointer" (global $sp (mut i32)))
          (import "env" "puts" (func $puts (param i32) (result i32)))
          (import "env" "__cpp_exception" (tag $thrown (param i32)))
          (import "GOT.mem" "environ" (global (mut i32)))
          (import "GOT.func" "puts" (global (mut i32)))
          (tag $own (export "own_tag") (param i64 f32))
          (global (export "data") i32 (i32.const 8))
          (global (export "copy") i32 (global.get $base))
          (global $tls (export "__tls_base") (mut i32) (i32.const 0))
          (global (mut i64) (i64.const -1))
          (global f64 (f64.const 1.5))
          (global i32 (i32.add (global.get $base) (i32.const 4)))
          (func $f (export "f") (result i32) i32.const 42)
          (func $g (param i64 f32) (result f64) f64.const 0)
          (func $init)
          (func (export "_start") (drop (call $puts (global.get $base))))
          (elem (global.get $table) func $f $g)
          (elem (i32.const 2) funcref (ref.func $g) (ref.null func))
          (elem (i32.add (global.get $table) (i32.const 3)) func $f)
          (data $passive "data")
          (start $init))"#,
        [64, 4, 4, 2],
        &["libc.so"],
        &[
            ("f", SymbolFlags::VISIBILITY_HIDDEN),
            ("data", SymbolFlags::TLS),
        ],
        &[("env", "puts", SymbolFlags::BINDING_WEAK)],
    );
    let engine = Engine::default();
    #[cfg_attr(not(feature = "engine-tests"), allow(unused_mut))]
    let mut sources = vec![main];
    #[cfg(feature = "engine-tests")]
    sources.push(library::source());
    for source in sources {
        let parsed = format!("{:#?}", Module::parse(&source).unwrap());
        let compiled = Compiled::new(&engine, &source).unwrap();
        let artifact = compiled.serialize().unwrap();
        let read_back = unsafe { Compiled::deserialize(&engine, artifact) }.unwrap();
        for module in [compiled, read_back] {
            let section = module.custom_sections("dylink.0").next().unwrap();
            let metadata = Module::from_compiled(module.info(), &section).unwrap();
            assert_eq!(format!("{metadata:#?}"), parsed);
        }
    }
    // Refused as its bytes are: every thread's instance would write the segment again.
    let active = bytes(
        r#"(module (memory 1) (data (i32.const 0) "x"))"#,
        [0; 4],
        &[],
        &[],
        &[],
    );
    let module = Compiled::new(&engine, &active).unwrap();
    let section = module.custom_sections("dylink.0").next().unwrap();
    assert!(matches!(
        Module::from_compiled(module.info(), &section),
        Err(PlanError::Unsupported(
            "active data segment in a dynamic module"
        ))
    ));
}

/// A library shaped like linker output, and what one store gives it.
#[cfg(feature = "engine-tests")]
pub(crate) mod library {
    use super::bytes;
    use crate::store::StagedExports;
    use std::collections::BTreeMap;
    use wasmer::{
        Engine, Global, Imports, Memory, MemoryType, Module, RuntimeError, SharedMemory, Store,
        Table, TableType, Type, Value,
    };

    pub const BASE: u32 = 128;
    pub const SLOT: u32 = 3;
    /// What the loader resolved the library's import of `ext` to.
    pub const EXT: u32 = 1000;

    pub fn source() -> Vec<u8> {
        bytes(
            include_str!("fixtures/library.wat"),
            [16, 2, 1, 0],
            &[],
            &[],
            &[],
        )
    }

    /// One thread's store on the address space's memory, with a table of its own.
    pub struct Thread {
        pub store: Store,
        pub memory: Memory,
        pub table: Table,
        pub imports: Imports,
    }

    impl Thread {
        pub fn new(engine: &Engine, shared: Option<&SharedMemory>) -> Self {
            let mut store = Store::new(engine.clone());
            let memory = match shared {
                Some(shared) => shared.clone().try_attach(&mut store).unwrap(),
                None => {
                    Memory::new(&mut store, MemoryType::new(1, Some(4), true).unwrap()).unwrap()
                }
            };
            let table = Table::new(
                &mut store,
                TableType::new(Type::FuncRef, 3, Some(64)),
                Value::FuncRef(None),
            )
            .unwrap();
            let mut imports = Imports::new();
            imports.define("env", "memory", memory.clone());
            imports.define("env", "__indirect_function_table", table.clone());
            for (name, value) in [("__memory_base", BASE), ("__table_base", SLOT)] {
                let global = Global::new(&mut store, Value::I32(value as i32)).unwrap();
                imports.define("env", name, global);
            }
            let ext = Global::new_mut(&mut store, Value::I32(EXT as i32)).unwrap();
            imports.define("GOT.mem", "ext", ext);
            Self {
                store,
                memory,
                table,
                imports,
            }
        }

        pub fn shared(&self) -> SharedMemory {
            self.memory.as_shared(&self.store).unwrap()
        }

        /// Instantiates `module` here. `fresh` is what its own code may write: the library's
        /// data in the loading store, this thread's TLS block in any other.
        pub fn instantiate(
            &mut self,
            module: &Module,
            fresh: std::ops::Range<u64>,
        ) -> Result<StagedExports, RuntimeError> {
            StagedExports::instantiate(
                &mut self.store,
                module,
                &mut self.imports,
                self.memory.clone(),
                self.table.clone(),
                &[fresh],
                &[u64::from(SLOT)..u64::from(SLOT) + 1],
                &BTreeMap::from([(SLOT, 0)]),
                None,
            )
        }

        pub fn read<const N: usize>(&self, address: u32) -> [u8; N] {
            let mut bytes = [0; N];
            let view = self.memory.view(&self.store);
            view.read(u64::from(address), &mut bytes).unwrap();
            bytes
        }

        pub fn slot(&mut self) -> Option<wasmer::Function> {
            match self.table.get(&mut self.store, SLOT) {
                Some(Value::FuncRef(function)) => function,
                _ => None,
            }
        }
    }
}

#[cfg(feature = "engine-tests")]
#[test]
fn a_library_runs_as_built_and_copies_its_data_once_for_every_store() {
    use library::{BASE, EXT, Thread};
    use wasmer::Value;
    let engine = wasmer::Engine::default();
    let source = library::source();
    let module = wasmer::Module::new(&engine, &source).unwrap();
    // The engine compiled the library's own bytes.
    let hash = wasmer_types::ModuleHash::new(&source);
    assert_eq!(module.info().hash, Some(hash));

    let data = u64::from(BASE)..u64::from(BASE) + 16;
    let mut first = Thread::new(&engine, None);
    let mut staged = first.instantiate(&module, data).unwrap();
    // Its start function copied its data and pointed `__tls_base` at the static TLS image,
    // and the engine placed its element segment.
    assert_eq!(first.read(BASE), 11u32.to_le_bytes());
    assert_eq!(&first.read::<3>(BASE + 4), b"new");
    assert!(first.slot().is_some());
    let tls = |staged: &crate::store::StagedExports, thread: &mut Thread| {
        let exports = &staged.instance().exports;
        let base = exports.get_global("__tls_base").unwrap();
        base.get(&mut thread.store).unwrap_i32()
    };
    assert_eq!(tls(&staged, &mut first), BASE as i32);
    // The loader calls the relocation helper once, in the loading store.
    assert_eq!(first.read(BASE + 8), [0; 4]);
    let relocate = "__wasm_apply_data_relocs";
    (staged
        .instance()
        .call_helper(&mut first.store, relocate, &[]))
    .unwrap();
    assert_eq!(first.read(BASE + 8), EXT.to_le_bytes());
    // A helper the library does not have is skipped.
    (staged
        .instance()
        .call_helper(&mut first.store, "__wasm_apply_tls_relocs", &[]))
    .unwrap();
    staged.apply(&mut first.store).unwrap();
    let published = staged.publish().unwrap();

    // The program changes its data. Another thread's instance of the library leaves it be.
    first
        .memory
        .view(&first.store)
        .write(u64::from(BASE) + 4, b"old")
        .unwrap();
    let mut peer = Thread::new(&engine, Some(&first.shared()));
    let block = 512u32;
    let mut staged = peer
        .instantiate(&module, u64::from(block)..u64::from(block) + 4)
        .unwrap();
    assert_eq!(&peer.read::<3>(BASE + 4), b"old");
    assert_eq!(peer.read(BASE + 8), EXT.to_le_bytes());
    assert!(peer.slot().is_some());
    // It gets a TLS block of its own through the library's `__wasm_init_tls`.
    assert_eq!(tls(&staged, &mut peer), 0);
    let init_tls = "__wasm_init_tls";
    let block_arg = [Value::I32(block as i32)];
    (staged
        .instance()
        .call_helper(&mut peer.store, init_tls, &block_arg))
    .unwrap();
    assert_eq!(tls(&staged, &mut peer), block as i32);
    assert_eq!(peer.read(block), 11u32.to_le_bytes());
    staged.apply(&mut peer.store).unwrap();
    let peer_published = staged.publish().unwrap();

    for (thread, exports, value) in [
        (&mut first, &published.exports, 11),
        (&mut peer, &peer_published.exports, 11),
    ] {
        let f = exports.get_typed_function::<(), i32>(&thread.store, "f");
        assert_eq!(f.unwrap().call(&mut thread.store).unwrap(), 42);
        let read = exports.get_typed_function::<(), i32>(&thread.store, "tls_value");
        assert_eq!(read.unwrap().call(&mut thread.store).unwrap(), value);
    }
}

#[cfg(feature = "engine-tests")]
#[test]
fn a_rolled_back_library_leaves_its_range_for_the_next_one_to_initialize() {
    use library::{BASE, Thread};
    use wasmer::Value;
    let engine = wasmer::Engine::default();
    let module = wasmer::Module::new(&engine, library::source()).unwrap();
    let data = u64::from(BASE)..u64::from(BASE) + 16;
    let mut thread = Thread::new(&engine, None);

    let staged = thread.instantiate(&module, data.clone()).unwrap();
    assert!(staged.publish().is_err(), "publication needs apply");
    assert_eq!(&thread.read::<3>(BASE + 4), b"new");
    // That instance was dropped unpublished; the coordinator rolls a staged one back.
    let mut thread = Thread::new(&engine, None);
    let mut staged = thread.instantiate(&module, data.clone()).unwrap();
    staged.apply(&mut thread.store).unwrap();
    assert!(staged.apply(&mut thread.store).is_err());
    staged.rollback(&mut thread.store).unwrap();
    // Its data and the linker's once flag are gone, and its slot is empty.
    assert_eq!(thread.read::<16>(BASE), [0; 16]);
    assert!(thread.slot().is_none());

    // The same range initializes again: the flag did not survive.
    let staged = thread.instantiate(&module, data.clone()).unwrap();
    assert_eq!(&thread.read::<3>(BASE + 4), b"new");
    let function = thread.slot().unwrap();
    drop(staged);

    // An occupied slot stops a load before the engine runs anything.
    let mut other = Thread::new(&engine, None);
    let taken = wasmer::Function::new_typed(&mut other.store, || {});
    let taken = Value::FuncRef(Some(taken));
    other.table.grow(&mut other.store, 1, taken).unwrap();
    assert!(other.instantiate(&module, data.clone()).is_err());
    assert_eq!(other.read::<16>(BASE), [0; 16]);
    let _ = function;

    // A start function that traps after it wrote: the load fails and leaves nothing.
    let trapping = bytes(
        r#"(module
          (import "env" "memory" (memory 1 4 shared))
          (import "env" "__indirect_function_table" (table 3 funcref))
          (import "env" "__memory_base" (global $base i32))
          (import "env" "__table_base" (global $table i32))
          (func $f)
          (func $start global.get $base i32.const 7 i32.store unreachable)
          (elem (global.get $table) func $f)
          (start $start))"#,
        [16, 2, 1, 0],
        &[],
        &[],
        &[],
    );
    let trapping = wasmer::Module::new(&engine, trapping).unwrap();
    let mut fresh = Thread::new(&engine, None);
    assert!(fresh.instantiate(&trapping, data).is_err());
    assert_eq!(fresh.read::<16>(BASE), [0; 16]);
    assert!(fresh.slot().is_none());
}

#[cfg(feature = "engine-tests")]
#[test]
fn a_start_function_of_any_shape_runs_and_slots_stay_inside_the_reservation() {
    use library::{BASE, SLOT, Thread};
    let engine = wasmer::Engine::default();
    // No linker emits this start function: it loops and reads memory.
    let source = bytes(
        r#"(module
          (import "env" "memory" (memory 1 4 shared))
          (import "env" "__memory_base" (global $base i32))
          (global $sum (export "sum") (mut i32) (i32.const 0))
          (func (export "f") (result i32) i32.const 9)
          (func $start (local i32)
            i32.const 10 local.set 0
            (loop $again
              global.get $sum local.get 0 i32.add global.get $base i32.load i32.add
              global.set $sum
              local.get 0 i32.const 1 i32.sub local.tee 0 br_if $again))
          (start $start))"#,
        [16, 2, 0, 0],
        &[],
        &[],
        &[],
    );
    let module = wasmer::Module::new(&engine, source).unwrap();
    let mut thread = Thread::new(&engine, None);
    let data = u64::from(BASE)..u64::from(BASE) + 16;
    let placed = Default::default();
    let fresh_table = reservation(u64::from(SLOT)..u64::from(SLOT) + 1);
    let mut staged = crate::store::StagedExports::instantiate(
        &mut thread.store,
        &module,
        &mut thread.imports,
        thread.memory.clone(),
        thread.table.clone(),
        &[data],
        &fresh_table,
        &placed,
        None,
    )
    .unwrap();
    let exports = staged.instance().exports.clone();
    let sum = exports.get_global("sum").unwrap();
    assert_eq!(sum.get(&mut thread.store).unwrap_i32(), 55);

    // An exported function gets the slot the planner chose, inside the reservation only.
    let f = exports.get_function("f").unwrap().clone();
    let store = &mut thread.store;
    assert!(
        staged
            .bind_slot(store, 2, 0, f.clone(), &fresh_table)
            .is_err()
    );
    assert!(
        staged
            .bind_slot(store, SLOT + 1, 0, f.clone(), &fresh_table)
            .is_err()
    );
    staged
        .bind_slot(store, SLOT, 0, f.clone(), &fresh_table)
        .unwrap();
    assert!(staged.bind_slot(store, SLOT, 1, f, &fresh_table).is_err());
    assert!(thread.slot().is_none(), "a slot is filled at apply");
    staged.apply(&mut thread.store).unwrap();
    assert!(thread.slot().is_some());
}

use crate::translator::{MemoryAliasRegion, set_memflags_alias_region};
use cranelift_codegen::ir::{Function, InstBuilder, MemFlagsData, types};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext};

#[derive(Clone, Copy, Default)]
struct Case {
    fence: bool,
    second_store: bool,
    offset: i32,
    alternate_predecessor: bool,
    narrow: bool,
}

fn check(case: Case, expected: usize) {
    let mut f = Function::new();
    let mut flags = MemFlagsData::new();
    set_memflags_alias_region(&mut f, &mut flags, MemoryAliasRegion::Heap);
    let flags = f.dfg.mem_flags.insert(flags).unwrap();
    let mut ctx = FunctionBuilderContext::new();
    let mut b = FunctionBuilder::new(&mut f, &mut ctx);
    let entry = b.create_block();
    let head = b.create_block();
    let body = b.create_block();
    let exit = b.create_block();
    b.switch_to_block(entry);
    let address = b.ins().iconst(types::I64, 16);
    let initial = b.ins().iconst(types::I32, 1);
    b.ins().store(flags, initial, address, 0);
    if case.alternate_predecessor {
        let side = b.create_block();
        b.ins().brif(initial, head, &[], side, &[]);
        b.switch_to_block(side);
        b.ins().jump(head, &[]);
    } else {
        b.ins().jump(head, &[]);
    }
    b.switch_to_block(head);
    if case.fence {
        b.ins().fence();
    }
    b.ins().brif(initial, body, &[], exit, &[]);
    b.switch_to_block(body);
    let val = if case.narrow {
        b.ins().uload8(types::I32, flags, address, 0)
    } else {
        b.ins().load(types::I32, flags, address, case.offset)
    };
    let next = b.ins().iadd_imm(val, 1);
    b.ins().store(flags, next, address, 0);
    if case.second_store {
        b.ins().store(flags, initial, address, 0);
    }
    b.ins().jump(head, &[]);
    b.switch_to_block(exit);
    b.ins().return_(&[]);
    b.seal_all_blocks();
    b.finalize();
    let count = |f: &Function| {
        f.layout
            .blocks()
            .flat_map(|block| f.layout.block_insts(block))
            .filter(|&inst| f.dfg.insts[inst].opcode().can_load())
            .count()
    };
    assert_eq!(count(&f), 1);
    super::forward(&mut f);
    assert_eq!(count(&f), expected);
    assert_eq!(f.dfg.block_params(head).len(), 1 - expected);
    let flags = cranelift_codegen::settings::Flags::new(cranelift_codegen::settings::builder());
    cranelift_codegen::verify_function(&f, &flags).unwrap();
}

#[test]
fn a_unique_prior_store_supplies_the_next_iteration() {
    check(Case::default(), 0);
}

#[test]
fn preserve_ambiguous_stores_effects_widths_offsets_and_entries() {
    for case in [
        Case {
            fence: true,
            ..Case::default()
        },
        Case {
            second_store: true,
            ..Case::default()
        },
        Case {
            offset: 4,
            ..Case::default()
        },
        Case {
            alternate_predecessor: true,
            ..Case::default()
        },
        Case {
            narrow: true,
            ..Case::default()
        },
    ] {
        check(case, 1);
    }
}

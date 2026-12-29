//! A module may name a type or a constant twice in the next one, and that one
//! again: its text doubles with each of them.

use llvm_rust_ir::{
    BinOp, ConstExpr, ConstId, ConstKind, Constant, Module, Operand, TEXT_TOO_LARGE, TypeId,
    parse_module, print_module, print_module_chunks, print_module_within, verify_module,
};

/// A long name, so that few steps give a long text.
fn name() -> String {
    "a".repeat(40_000)
}

/// `@g = global <ty> <value>`.
fn module_with(ty: TypeId, value: ConstId, mut module: Module) -> Module {
    let id = module.ordered_globals()[0];
    let global = &mut module.globals[id];
    global.ty = ty;
    global.init = Some(value);
    module
}

/// `depth` arrays of two, each holding the one before it.
fn arrays(depth: usize) -> Module {
    let mut module = parse_module("@g = global i8 0\n").unwrap();
    let byte = module.types.int(8);
    let mut ty = module.types.array(byte, 40_000);
    let mut value = module.add_constant(Constant {
        ty,
        kind: ConstKind::String(name().into_bytes()),
    });
    for _ in 0..depth {
        ty = module.types.array(ty, 2);
        value = module.add_constant(Constant {
            ty,
            kind: ConstKind::Aggregate(vec![value, value]),
        });
    }
    module_with(ty, value, module)
}

/// `depth` sums, each of the one before it and itself.
fn sums(depth: usize) -> Module {
    let source = format!("@g = global i64 ptrtoint (ptr @{} to i64)\n", name());
    let source = format!("{source}@{} = external global i8\n", name());
    let mut module = parse_module(&source).unwrap();
    let ty = module.types.int(64);
    let mut value = module.globals[module.ordered_globals()[0]].init.unwrap();
    for _ in 0..depth {
        let operand = Operand::constant(ty, value);
        value = module.add_constant(Constant {
            ty,
            kind: ConstKind::Expr(ConstExpr::Binary {
                op: BinOp::Add,
                lhs: operand,
                rhs: operand,
                flags: 0,
            }),
        });
    }
    module_with(ty, value, module)
}

/// `depth` types with two parameters, each the one before it, and `rest`,
/// which can name the last as `%t`.
fn target_types(depth: usize, rest: &str) -> String {
    let mut source = format!("%t0 = type target(\"{}\")\n", name());
    for index in 0..depth {
        let next = index + 1;
        source.push_str(&format!(
            "%t{next} = type target(\"t\", %t{index}, %t{index})\n"
        ));
    }
    source + &rest.replace("%t", &format!("%t{depth}"))
}

fn types(depth: usize) -> Module {
    parse_module(&target_types(depth, "@g = external global %t\n")).unwrap()
}

/// divergence D-0053: the text of `make(60)` would have over 2^60 bytes.
fn check_doubling(make: fn(usize) -> Module) {
    let error = print_module_within(&make(60), 50_000).expect_err("too large");
    assert_eq!(error.to_string(), TEXT_TOO_LARGE);
    // 8 of them are fine.
    let module = make(8);
    let text = print_module_within(&module, 50_000).expect("not too large");
    assert!(text.len() > 256 * 40_000 && text == print_module(&module));
}

#[test]
fn types_that_double_are_an_error() {
    check_doubling(types);
}

#[test]
fn arrays_that_double_are_an_error() {
    check_doubling(arrays);
}

#[test]
fn expressions_that_double_are_an_error() {
    check_doubling(sums);
    // Nothing of such a value is given out.
    let error = print_module_chunks(&sums(60), 50_000, &mut |chunk| {
        assert_eq!(chunk, "");
        Ok(())
    })
    .expect_err("too large");
    assert_eq!(error.to_string(), TEXT_TOO_LARGE);
}

/// divergence D-0053: many short lines that repeat one name.
#[test]
fn a_name_that_many_lines_repeat_is_an_error() {
    let mut source = format!("declare void @{}()\ndefine void @f() {{\n", name());
    // As bitcode has it: the name once, and a few bits for each call.
    for _ in 0..10_000 {
        source.push_str("  call void @g()\n");
    }
    source.push_str("  ret void\n}\ndeclare void @g()\n");
    let mut module = parse_module(&source).unwrap();
    let [long, f, short] = module.ordered_functions()[..] else {
        panic!("three functions");
    };
    module.functions[short].name = module.functions[long].name;
    assert_eq!(module.functions[f].insts.len(), 10_001);
    let mut written = 0;
    let error = print_module_chunks(&module, 80_000, &mut |chunk| {
        written += chunk.len();
        Ok(())
    })
    .expect_err("too large");
    assert_eq!(error.to_string(), TEXT_TOO_LARGE);
    assert!((200 << 20..=256 << 20).contains(&written), "{written}");
    // The same text of a larger file.
    let mut written = 0;
    print_module_chunks(&module, 1 << 20, &mut |chunk| {
        written += chunk.len();
        Ok(())
    })
    .expect("not too large");
    assert!(written > 400_000_000, "{written}");
}

/// divergence D-0042: the same for the values after a message.
#[test]
fn values_after_a_message_have_short_types() {
    let source = target_types(
        60,
        "define void @f(%t %a, ptr %p) {\n  store atomic %t %a, ptr %p seq_cst, align 8\n  ret void\n}\n",
    );
    let errors = verify_module(&parse_module(&source).unwrap()).expect_err("no atomic type");
    let text = format!("{errors:?}");
    assert!(text.contains("aaa... %a, ptr %p seq_cst, align 8"));
    assert!(text.len() < 200_000, "{}", text.len());
}

/// An attribute names its type by number if that is long.
#[test]
fn types_of_attributes_count() {
    let source = target_types(60, "declare void @f(ptr byref(%t))\n");
    let module = parse_module(&source).unwrap();
    assert!(print_module_within(&module, source.len()).is_err());
}

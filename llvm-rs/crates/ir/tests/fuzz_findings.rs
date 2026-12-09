//! Textual IR on which `cargo xtask fuzz assemble` found panics, reduced by
//! hand. Each test asserts what Rust does; the files under
//! `fuzz/regressions/assemble` only check that nothing panics.

use llvm_rust_ir::{parse_module, print_module, verify_module};

fn parse_error(source: &str) -> String {
    match parse_module(source) {
        Ok(module) => panic!("parsed:\n{}", print_module(&module)),
        Err(error) => error.to_string(),
    }
}

#[test]
fn an_aliasee_needs_a_type_unless_it_starts_with_a_cast_or_gep() {
    // LLParser::parseAliasOrIFunc omits the type only before bitcast,
    // getelementptr, addrspacecast and inttoptr.
    for source in [
        "@r = linkonce alias i2, 2\n",
        "@g = global i32 0\n@a = alias i32, @g\n",
    ] {
        let error = parse_error(source);
        assert!(error.contains("expected a type"), "{source}: {error}");
    }
    let source = "@g = global [2 x i8] zeroinitializer\n\
                  @a = alias i8, getelementptr (i8, ptr @g, i64 1)\n";
    let module = parse_module(source).expect("a typeless gep aliasee parses");
    verify_module(&module).expect("verifies");
    assert!(print_module(&module).contains("@a = alias i8, getelementptr (i8, ptr @g, i64 1)"));
}

#[test]
fn an_ifunc_with_an_undefined_resolver_does_not_verify() {
    // LLParser rejects the reference ("use of undefined value '@i'"); the
    // Rust parser leaves it to the verifier.
    let module = parse_module("@t = ifunc void (), ptr @i\n").expect("parses");
    let errors = verify_module(&module).expect_err("an undefined resolver");
    assert!(
        format!("{errors:?}").contains("ifunc @t resolver is undefined"),
        "{errors:?}"
    );
}

#[test]
fn an_nvvm_upgrade_that_reads_a_missing_argument_rejects_the_module() {
    // divergence D-0002: C++ fails an assertion on each of these.
    let cases = [
        (
            "declare float @llvm.nvvm.atomic.add.gen.f.sys.f32(ptr)\n\
             define float @f(ptr %p) {\n\
               %r = call float @llvm.nvvm.atomic.add.gen.f.sys.f32(ptr %p)\n\
               ret float %r\n\
             }\n",
            "call to @llvm.nvvm.atomic.add.gen.f.sys.f32 has no argument 1, which its upgrade reads",
        ),
        (
            "declare i32 @llvm.nvvm.atomic.cas.gen.i.sys.i32(ptr, i32)\n\
             define i32 @f(ptr %p) {\n\
               %r = call i32 @llvm.nvvm.atomic.cas.gen.i.sys.i32(ptr %p, i32 1)\n\
               ret i32 %r\n\
             }\n",
            "call to @llvm.nvvm.atomic.cas.gen.i.sys.i32 has no argument 2",
        ),
        (
            "declare void @llvm.nvvm.cp.async.bulk.global.to.shared.cluster()\n\
             define void @f() {\n\
               call void @llvm.nvvm.cp.async.bulk.global.to.shared.cluster()\n\
               ret void\n\
             }\n",
            "call to @llvm.nvvm.cp.async.bulk.global.to.shared.cluster has no argument 0",
        ),
    ];
    for (source, expected) in cases {
        let error = parse_error(source);
        assert!(error.contains(expected), "{error}");
    }
}

#[test]
fn nvvm_upgrades_gated_on_arity_leave_other_declarations_alone() {
    // AutoUpgrade.cpp maps brev32, brev64, clz.i and popc.i to an LLVM
    // intrinsic only with one parameter, and min.* and max.* only with two.
    for (declaration, call) in [
        ("i32 @llvm.nvvm.brev32()", "i32 @llvm.nvvm.brev32()"),
        ("i32 @llvm.nvvm.max.i(i32)", "i32 @llvm.nvvm.max.i(i32 1)"),
    ] {
        let source = format!(
            "declare {declaration}\ndefine i32 @f() {{\n  %r = call {call}\n  ret i32 %r\n}}\n"
        );
        let module = parse_module(&source).expect("parses");
        verify_module(&module).expect("verifies");
        let printed = print_module(&module);
        assert!(printed.contains(&format!("call {call}")), "{printed}");
    }
}

#[test]
fn a_vp_strided_declaration_without_parameters_keeps_its_name() {
    // C++ remangles the name only when the signature matches the intrinsic
    // (its verifier then reports the wrong number of arguments).
    let source = "declare <4 x i32> @llvm.experimental.vp.strided.load.v4i32.i64()\n\
                  define void @f() {\n\
                    call <4 x i32> @llvm.experimental.vp.strided.load.v4i32.i64()\n\
                    ret void\n\
                  }\n";
    let module = parse_module(source).expect("parses");
    assert!(print_module(&module).contains("@llvm.experimental.vp.strided.load.v4i32.i64()"));
}

#[test]
fn an_attribute_group_ends_at_a_token_that_is_not_an_attribute() {
    // LLParser::parseFnAttributeValuePairs: in a group, a keyword that
    // tokenToAttribute does not know reports an unterminated group. The fuzz
    // inputs had a group run into the rest of the file, which the verifier
    // then expanded for every reference to it.
    for (source, expected) in [
        (
            "attributes #0 = { noinline foo }\n",
            "unterminated attribute group",
        ),
        (
            "attributes #0 = { noinline\ndefine void @f() {\n  ret void\n}\n",
            "unterminated attribute group",
        ),
        (
            // Removed in favour of captures(none); C++ no longer knows it.
            "attributes #0 = { nocapture }\n",
            "unterminated attribute group",
        ),
        (
            "attributes #0 = { #1 }\nattributes #1 = { noinline }\n",
            "cannot have an attribute group reference in an attribute group",
        ),
    ] {
        let error = parse_error(source);
        assert!(error.contains(expected), "{source}: {error}");
    }
    let source = "define void @f() #0 {\n  ret void\n}\n\
                  attributes #0 = { noinline readonly \"k\"=\"v\" }\n";
    let module = parse_module(source).expect("parses");
    verify_module(&module).expect("verifies");
    let printed = print_module(&module);
    assert!(
        printed.contains("attributes #0 = { noinline memory(read) \"k\"=\"v\" }"),
        "{printed}"
    );
}

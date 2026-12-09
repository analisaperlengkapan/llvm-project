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
        (
            "declare i32 @llvm.nvvm.ldg.global.i.i32.p0(ptr)\n\
             define i32 @f(ptr %p) {\n\
               %r = call i32 @llvm.nvvm.ldg.global.i.i32.p0(ptr %p)\n\
               ret i32 %r\n\
             }\n",
            "call to @llvm.nvvm.ldg.global.i.i32.p0 has no argument 1",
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

fn nvvm_call(ret: &str, name: &str, params: &str, args: &str) -> String {
    format!(
        "declare {ret} @llvm.nvvm.{name}({params})\n\
         define {ret} @f(ptr %p, i32 %a) {{\n  \
           %r = call {ret} @llvm.nvvm.{name}({args})\n  \
           ret {ret} %r\n}}\n"
    )
}

#[test]
fn an_nvvm_upgrade_to_an_alignment_that_is_not_a_power_of_two_rejects_the_module() {
    // divergence D-0004: C++ fails an assertion on each of these.
    let cases = [
        (
            nvvm_call(
                "i24",
                "atomic.add.gen.i.sys.i24",
                "ptr, i24",
                "ptr %p, i24 1",
            ),
            "call to @llvm.nvvm.atomic.add.gen.i.sys.i24 upgrades to an alignment of 3, \
             which is not a power of two",
        ),
        (
            nvvm_call(
                "{}",
                "atomic.add.gen.i.sys.s",
                "ptr, {}",
                "ptr %p, {} zeroinitializer",
            ),
            "upgrades to an alignment of 0, which is not a power of two",
        ),
        (
            nvvm_call("i32", "ldg.global.i.i32.p0", "ptr, i32", "ptr %p, i32 3"),
            "call to @llvm.nvvm.ldg.global.i.i32.p0 upgrades to an alignment of 3",
        ),
        (
            nvvm_call("i32", "ldg.global.i.i32.p0", "ptr, i32", "ptr %p, i32 %a"),
            "call to @llvm.nvvm.ldg.global.i.i32.p0 takes a constant alignment",
        ),
    ];
    for (source, expected) in cases {
        let error = parse_error(&source);
        assert!(error.contains(expected), "{source}: {error}");
    }
}

#[test]
fn an_nvvm_upgrade_whose_value_type_is_not_the_call_type_rejects_the_module() {
    // divergence D-0005: C++ fails an assertion in replaceAllUsesWith. Rust
    // rejects the call even when its result has no uses.
    let source = nvvm_call(
        "double",
        "atomic.load.add.f64.p0",
        "ptr, i1",
        "ptr %p, i1 false",
    );
    let error = parse_error(&source);
    assert!(
        error.contains(
            "call to @llvm.nvvm.atomic.load.add.f64.p0 returns double, but its upgrade produces i1"
        ),
        "{error}"
    );
    let unused = "declare double @llvm.nvvm.atomic.load.add.f64.p0(ptr, i1)\n\
                  define void @f(ptr %p) {\n\
                    %r = call double @llvm.nvvm.atomic.load.add.f64.p0(ptr %p, i1 false)\n\
                    ret void\n\
                  }\n";
    let error = parse_error(unused);
    assert!(
        error.contains("returns double, but its upgrade produces i1"),
        "{error}"
    );
}

#[test]
fn nvvm_upgrades_align_to_the_store_size_as_in_cxx() {
    // IRBuilder aligns the upgraded atomics to DL.getTypeStoreSize, which is
    // 1 for i1 (the fuzz input computed 0 and panicked); ldg.global with an
    // alignment of 0 loads with align 1.
    for (source, expected) in [
        (
            nvvm_call("i1", "atomic.load.inc.32.p0", "ptr, i1", "ptr %p, i1 true"),
            "atomicrmw uinc_wrap ptr %p, i1 true syncscope(\"device\") monotonic, align 1",
        ),
        (
            nvvm_call("i32", "atomic.load.inc.32.p0", "ptr, i32", "ptr %p, i32 %a"),
            "atomicrmw uinc_wrap ptr %p, i32 %a syncscope(\"device\") monotonic, align 4",
        ),
        (
            nvvm_call("i32", "ldg.global.i.i32.p0", "ptr, i32", "ptr %p, i32 0"),
            "load i32, ptr addrspace(1) %1, align 1, !invariant.load !0",
        ),
    ] {
        let module = parse_module(&source).expect("parses");
        let printed = print_module(&module);
        assert!(printed.contains(expected), "{printed}");
    }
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

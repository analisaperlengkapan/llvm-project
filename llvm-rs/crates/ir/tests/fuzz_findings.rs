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
        assert!(error.ends_with("expected type"), "{source}: {error}");
    }
    let source = "@g = global [2 x i8] zeroinitializer\n\
                  @a = alias i8, getelementptr (i8, ptr @g, i64 1)\n";
    let module = parse_module(source).expect("a typeless gep aliasee parses");
    verify_module(&module).expect("verifies");
    assert!(print_module(&module).contains("@a = alias i8, getelementptr (i8, ptr @g, i64 1)"));
}

#[test]
fn an_ifunc_with_an_undefined_resolver_does_not_parse() {
    let error = parse_error("@t = ifunc void (), ptr @i\n");
    assert!(error.ends_with("use of undefined value '@i'"), "{error}");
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
    // An intrinsic that kept its name is an old one only with the old types.
    let source = "declare void @llvm.nvvm.cp.async.bulk.global.to.shared.cluster()\n\
                  define void @f() {\n\
                    call void @llvm.nvvm.cp.async.bulk.global.to.shared.cluster()\n\
                    ret void\n\
                  }\n";
    let module = parse_module(source).expect("parses");
    let errors = verify_module(&module).expect_err("no signature of the intrinsic");
    assert_eq!(
        errors[0].message,
        "intrinsic has incorrect number of args. Expected 9, but got 0"
    );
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
fn an_old_memory_intrinsic_without_an_alignment_rejects_the_module() {
    // divergence D-0032: C++ fails an assertion on each of these.
    for align in ["%n", "3", "-1", "undef"] {
        let source = format!(
            "declare void @llvm.memset.p0.i32(ptr, i8, i32, i32, i1)\n\
             define void @f(ptr %p, i32 %n) {{\n  \
               call void @llvm.memset.p0.i32(ptr %p, i8 0, i32 8, i32 {align}, i1 false)\n  \
               ret void\n}}\n"
        );
        let error = parse_error(&source);
        assert!(
            error.ends_with("memory intrinsic call has no alignment to upgrade"),
            "{align}: {error}"
        );
    }
    let error = parse_error(
        "declare void @llvm.memset.p0.i64(ptr, i8, i64, i64, i1)\n\
         define void @f(ptr %p) {\n  \
           call void @llvm.memset.p0.i64(ptr %p, i8 0, i64 8, i64 8589934592, i1 false)\n  \
           ret void\n}\n",
    );
    assert!(error.ends_with("no alignment to upgrade"), "{error}");
}

#[test]
fn a_constant_getelementptr_with_scalable_lanes_rejects_the_module() {
    // divergence D-0035: C++ fails an assertion on each of these.
    for operands in [
        "<vscale x 2 x ptr> zeroinitializer, i64 1",
        "ptr null, <vscale x 2 x i64> zeroinitializer",
        "ptr null, <vscale x 2 x i64> splat (i64 1)",
    ] {
        let error = parse_error(&format!(
            "@g = global <vscale x 2 x ptr> getelementptr (i8, {operands})\n"
        ));
        assert!(error.ends_with("cannot make a scalable vector"), "{error}");
    }
}

#[test]
fn a_key_that_needs_escapes_is_printed_with_them() {
    // divergence D-0034: C++ prints the bytes of the key, and reads another
    // key back.
    let source = "define void @f() \"a\\\\bc\" \"q\\22\"=\"v\\22\" {\n  ret void\n}\n";
    let printed = print_module(&parse_module(source).expect("parses"));
    assert!(
        printed.contains("{ \"a\\\\bc\" \"q\\22\"=\"v\\22\" }"),
        "{printed}"
    );
    let again = print_module(&parse_module(&printed).expect("parses again"));
    assert_eq!(printed, again);
}

#[test]
fn a_nul_character_from_a_type_in_the_name_of_an_intrinsic_rejects_the_module() {
    // divergence D-0033: C++ fails an assertion on each of these.
    let declared = "declare ptr @llvm.dx.resource.getbasepointer.p0.old(target(\"a\\00b\", i32))\n";
    let called = "define ptr @f(target(\"a\\00b\", i32) %a) {\n  \
                    %p = call ptr @llvm.dx.resource.getbasepointer(target(\"a\\00b\", i32) %a)\n  \
                    ret ptr %p\n}\n";
    for source in [declared, called] {
        let error = parse_error(source);
        assert!(error.ends_with("a name with a NUL character"), "{error}");
    }
    // The type itself is valid.
    let module = parse_module("declare void @f(target(\"a\\00b\"))\n").expect("parses");
    assert!(print_module(&module).contains("@f(target(\"a\\00b\"))"));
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

#[test]
fn attribute_argument_lists_follow_the_cxx_grammar() {
    // LLParser::parseEnumAttribute: each attribute that takes an argument
    // list parses it with a grammar of its own. Rust used to take any
    // balanced tokens, so a list could run into the rest of the file (fuzz
    // inputs of 18 and 76 KB, 1.5 s and 40 s, where C++ stops at once).
    // Expected messages and columns are the oracle's.
    let cases: &[(&str, usize, &str)] = &[
        (
            "define void @f() denormal_fpenv(preservesign| i32) {",
            47,
            "expected denormal behavior kind (ieee, preservesign, positivezero, dynamic)",
        ),
        (
            "define void @f() denormal_fpenv(float preservesign) {",
            39,
            "expected ':' before float denormal_fpenv",
        ),
        (
            "define void @f() denormal_fpenv(ieee float: dynamic) {",
            38,
            "expected ',' before float:",
        ),
        (
            "define void @f() denormal_fpenv(double: dynamic) {",
            39,
            "expected float:",
        ),
        (
            "define void @f() denormal_fpenv(ieee, float: dynamic, ieee) {",
            53,
            "unterminated denormal_fpenv",
        ),
        (
            "define void @f(float nofpclass(nan, inf) %x) {",
            35,
            "expected nofpclass test mask",
        ),
        (
            "define void @f(float nofpclass(0) %x) {",
            33,
            "invalid mask value for 'nofpclass'",
        ),
        (
            "define void @f(float nofpclass(1024) %x) {",
            36,
            "invalid mask value for 'nofpclass'",
        ),
        (
            "define void @f(float nofpclass(nan 3) %x) {",
            36,
            "expected nofpclass test mask",
        ),
        (
            "define void @f(float nofpclass(3 nan) %x) {",
            34,
            "expected ')'",
        ),
        (
            "define void @f(ptr captures(none, address) %p) {",
            35,
            "cannot use 'none' with other component",
        ),
        (
            "define void @f(ptr captures(address, none) %p) {",
            42,
            "cannot use 'none' with other component",
        ),
        (
            "define void @f(ptr captures(ret: address, ret: none) %p) {",
            48,
            "duplicate 'ret' location",
        ),
        (
            "define void @f(ptr captures(address provenance) %p) {",
            37,
            "expected ',' or ')'",
        ),
        (
            "define void @f(ptr captures(full) %p) {",
            29,
            "expected one of 'none', 'address', 'address_is_null', 'provenance' or 'read_provenance'",
        ),
        (
            "define void @f(ptr dereferenceable(0) %p) {",
            36,
            "byte count specified must be non-zero",
        ),
        (
            "define void @f(ptr dereferenceable %p) {",
            36,
            "expected '('",
        ),
        (
            "define void @f(ptr dereferenceable(-1) %p) {",
            36,
            "expected integer",
        ),
        (
            "define void @f(ptr dereferenceable_or_null(8 %p) {",
            46,
            "expected ')'",
        ),
        (
            "define void @f(ptr dead_on_return(0) %p) {",
            35,
            "byte count specified must be non-zero",
        ),
        (
            "define void @f() uwtable(full) {",
            26,
            "expected unwind table kind",
        ),
        ("define void @f() uwtable(sync {", 31, "expected ')'"),
        (
            "define void @f() alignstack(3) {",
            29,
            "stack alignment is not a power of two",
        ),
        (
            "define void @f() alignstack(4294967296) {",
            29,
            "expected 32-bit integer (too large)",
        ),
        ("define void @f() alignstack {", 29, "expected '('"),
        (
            "define void @f(ptr align(3) %p) {",
            25,
            "alignment is not a power of two",
        ),
        ("define void @f(ptr align(8 %p) {", 25, "expected ')'"),
        (
            "define void @f() noinline(foo bar) {",
            26,
            "expected '{' in function body",
        ),
        (
            "declare void @f() noinline(foo)",
            27,
            "expected top-level entity",
        ),
        (
            "define void @f() noinline =",
            27,
            "expected '{' in function body",
        ),
        (
            "declare void @f() noinline =",
            28,
            "expected top-level entity",
        ),
    ];
    for &(first_line, column, expected) in cases {
        let source = if first_line.starts_with("define") {
            format!("{first_line}\n  ret void\n}}\n")
        } else {
            format!("{first_line}\n")
        };
        let error = match parse_module(&source) {
            Ok(_) => panic!("{first_line}: parsed"),
            Err(error) => error,
        };
        assert_eq!(error.message, expected, "{first_line}");
        let span = error.span.expect("a parse error has a span");
        assert_eq!(span.start as usize + 1, column, "{first_line}: column");
    }
}

#[test]
fn attribute_argument_lists_keep_their_spelling() {
    // The printer and the bitcode writer read the text that
    // consume_balanced_text spelled; the grammars keep it. (The printer
    // still shows `align(8)` and `nofpclass(3)` as written, where C++ prints
    // `align 8` and `nofpclass(nan)`; llvm-dis, through bitcode, matches.)
    let source = "define ptr @f(ptr dereferenceable(8) %q, ptr dead_on_return(32) %t, \
                  ptr captures(ret: address, provenance) %u, float nofpclass(nan inf) %x) \
                  uwtable(sync) denormal_fpenv(preservesign|ieee, float: dynamic) #0 {\n  \
                    ret ptr null\n}\n\
                  attributes #0 = { alignstack=16 }\n";
    let module = parse_module(source).expect("parses");
    verify_module(&module).expect("verifies");
    let printed = print_module(&module);
    for expected in [
        "ptr dereferenceable(8) %q",
        "ptr dead_on_return(32) %t",
        "ptr captures(ret: address, provenance) %u",
        "float nofpclass(nan inf) %x",
        "denormal_fpenv(preservesign|ieee, float: dynamic)",
        "uwtable(sync)",
        "alignstack=16",
    ] {
        assert!(printed.contains(expected), "{expected}:\n{printed}");
    }
}

#[test]
fn recursive_structs_are_found_in_one_walk() {
    // The parser names the struct whose definition closed the first cycle.
    fn first_recursive(source: &str) -> Option<String> {
        match parse_module(source) {
            Ok(module) => {
                assert!(verify_module(&module).is_ok(), "{source}");
                None
            }
            Err(error) => {
                let rest = error
                    .message
                    .strip_prefix("identified structure type '")
                    .unwrap_or_else(|| panic!("{source}: {error}"));
                Some(rest.strip_suffix("' is recursive")?.to_string())
            }
        }
    }
    assert_eq!(
        first_recursive("%a = type { %b }\n%b = type { [2 x %a] }\n").as_deref(),
        Some("b")
    );
    assert_eq!(first_recursive("%a = type { %a }\n").as_deref(), Some("a"));
    assert_eq!(
        first_recursive("%a = type { %b }\n%b = type { ptr }\n%c = type { [0 x %c] }\n").as_deref(),
        Some("c")
    );
    assert_eq!(
        first_recursive("%a = type { ptr, <2 x i8> }\n%b = type { %a, [3 x %a] }\n"),
        None
    );

    // A chain of 20,000 structs: the check per struct was cubic in its
    // length (8,000 took 8.9 s), and a recursive walk would overflow.
    let mut source = String::new();
    for index in 0..20_000 {
        source.push_str(&format!("%s{index} = type {{ %s{} }}\n", index + 1));
    }
    source.push_str("%s20000 = type { i8 }\n");
    assert_eq!(first_recursive(&source), None);

    // The verifier names every struct that reaches a cycle through what it
    // contains directly, for modules the parser did not build.
    let mut module = llvm_rust_ir::Module::new();
    let types = &mut module.types;
    let [a, b] = ["a", "b"].map(|name| types.named(name));
    let vector = types.intern(llvm_rust_ir::Type::Vector {
        elem: a,
        len: 1,
        scalable: false,
    });
    types.define_named("c", vec![a], false).unwrap();
    types.define_named("a", vec![b], false).unwrap();
    types.define_named("b", vec![vector], false).unwrap();
    let mut names: Vec<String> = verify_module(&module)
        .err()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|error| {
            let rest = error.message.strip_prefix("identified structure type '")?;
            Some(rest.strip_suffix("' is recursive")?.to_string())
        })
        .collect();
    names.sort();
    assert_eq!(names, ["a", "b", "c"]);
}

#[test]
fn a_recursive_struct_is_rejected_where_its_definition_closes_the_cycle() {
    // StructType::checkBody, as LLParser sets the body: the error names the
    // struct whose definition closed the cycle, and comes before any later
    // error. The NVVM upgrade used to size %T first, and overflowed the stack.
    let cases = [
        (
            "%T = type { %T }\n\
             declare %T @llvm.nvvm.atomic.load.add.f32.p0(ptr, %T)\n\
             define %T @f(ptr %p, %T %v) {\n\
             \x20 %r = call %T @llvm.nvvm.atomic.load.add.f32.p0(ptr %p, %T %v)\n\
             \x20 ret %T %r\n\
             }\n",
            "'T'",
        ),
        (
            "%rt1 = type { i32, { i8, %rt2, i8 }, i32 }\n\
             %rt2 = type { i64, { i6, %rt3 } }\n\
             %rt3 = type { %rt1 }\n\
             define void @f(ptr %p) {\n\
             \x20 %v = load %rt1, ptr %p\n\
             \x20 ret void\n\
             }\n",
            "'rt3'",
        ),
        // A later parse error is never reached.
        (
            "%a = type { %b }\n%b = type { %a }\n@g = global i32 x\n",
            "'b'",
        ),
    ];
    for (source, name) in cases {
        let error = parse_error(source);
        assert!(
            error.contains(&format!("identified structure type {name} is recursive")),
            "{source}: {error}"
        );
    }
    // The same error before the cycle closes stays the parse error.
    let error = parse_error("%a = type { %b }\n@g = global i32 x\n%b = type { %a }\n");
    assert!(!error.contains("recursive"), "{error}");
}

#[test]
fn layout_of_a_recursive_struct_terminates() {
    // The verifier rejects such a struct; layout queries made before it
    // runs must still return.
    let mut module = llvm_rust_ir::Module::new();
    let t = module.types.named("T");
    let i32_ty = module.types.int(32);
    module
        .types
        .define_named("T", vec![i32_ty, t], false)
        .unwrap();
    let _ = module.type_store_size(t);
    let _ = module.type_alloc_size(t);
    let _ = module.preferred_alignment(t);
}

#[test]
fn an_integer_zeroinitializer_is_the_integer_zero() {
    // C++ parses `i32 zeroinitializer` as ConstantInt 0: the NVVM ldg
    // upgrade takes it as an alignment, like `i32 0`.
    for zero in ["0", "zeroinitializer"] {
        let source = format!(
            "declare i32 @llvm.nvvm.ldg.global.i.i32.p0(ptr, i32)\n\
             define i32 @f(ptr %p) {{\n\
             \x20 %r = call i32 @llvm.nvvm.ldg.global.i.i32.p0(ptr %p, i32 {zero})\n\
             \x20 ret i32 %r\n\
             }}\n"
        );
        let module = parse_module(&source).unwrap_or_else(|error| panic!("{zero}: {error}"));
        let printed = print_module(&module);
        assert!(
            printed.contains("load i32, ptr addrspace(1) %1, align 1, !invariant.load"),
            "{zero}:\n{printed}"
        );
    }
}

#[test]
fn an_upgrade_to_a_254th_custom_sync_scope_rejects_the_module() {
    // divergence D-0007: the NVVM upgrade of a `.cta.` atomic interns the
    // `block` scope, and the AMDGPU one `agent`. Past LLVM's limit of 253
    // custom scopes the upgrades fell back to the system scope; C++ fails
    // an assertion there.
    let mut fences = String::from("define void @scopes() {\n");
    for index in 0..253 {
        fences.push_str(&format!("  fence syncscope(\"s{index}\") seq_cst\n"));
    }
    fences.push_str("  ret void\n}\n");
    let nvvm = format!(
        "{fences}{}",
        nvvm_call(
            "float",
            "atomic.add.gen.f.cta.f32",
            "ptr, float",
            "ptr %p, float 1.0"
        )
    );
    let error = parse_error(&nvvm);
    assert!(
        error.contains(
            "call to @llvm.nvvm.atomic.add.gen.f.cta.f32 upgrades to a 254th custom \
             synchronization scope, past LLVM's limit"
        ),
        "{error}"
    );
    let amdgpu = format!(
        "{fences}declare float @llvm.amdgcn.global.atomic.fadd.f32.p1.f32(ptr addrspace(1), float)\n\
         define float @f(ptr addrspace(1) %p) {{\n\
           %r = call float @llvm.amdgcn.global.atomic.fadd.f32.p1.f32(ptr addrspace(1) %p, float 1.0)\n\
           ret float %r\n\
         }}\n"
    );
    let error = parse_error(&amdgpu);
    assert!(
        error.contains(
            "the AMDGPU atomic upgrade needs a 254th custom synchronization scope, \
             past LLVM's limit"
        ),
        "{error}"
    );
}

#[test]
fn a_masked_intrinsic_declaration_without_its_pointer_parameter_keeps_its_name() {
    // The remangling read the pointer parameter of every `llvm.masked.*`
    // declaration. C++ remangles only a declaration whose signature
    // matches the intrinsic.
    let module =
        parse_module("declare void @llvm.masked.scatter.v2f64(<2 x i1>)\n").expect("parses");
    let text = print_module(&module);
    assert!(
        text.contains("declare void @llvm.masked.scatter.v2f64(<2 x i1>)"),
        "{text}"
    );
}

#[test]
fn an_fp16_conversion_is_upgraded_only_where_cpp_upgrades_it() {
    // upgradeIntrinsicFunction1 needs one parameter and valid casts
    // (convertIntrinsicValidType); llvm/test/Bitcode/
    // autoupgrade-convert-fp16-intrinsics-malformed.ll checks that every
    // other declaration keeps its calls.
    for (ret, name, param, arg) in [
        ("i16", "to.fp16.f32", "", ""),
        ("float", "from.fp16.f32", "", ""),
        ("void", "to.fp16.f32", "float", "float %x"),
        ("void", "from.fp16.f32", "i16", "i16 %x"),
        ("i16", "to.fp16.bf16", "bfloat", "bfloat %x"),
        ("bfloat", "from.fp16.bf16", "i16", "i16 %x"),
        ("i16", "to.fp16.f16", "half", "half %x"),
        ("half", "from.fp16.f16", "i16", "i16 %x"),
        (
            "<2 x i16>",
            "to.fp16.v2f32",
            "<2 x float>",
            "<2 x float> %x",
        ),
        (
            "<2 x float>",
            "from.fp16.v2f32",
            "<2 x i16>",
            "<2 x i16> %x",
        ),
    ] {
        let (result, ret_line) = if ret == "void" {
            ("", "ret void".to_string())
        } else {
            ("%r = ", format!("ret {ret} %r"))
        };
        let parameter = if param.is_empty() {
            String::new()
        } else {
            format!("{param} %x")
        };
        let source = format!(
            "declare {ret} @llvm.convert.{name}({param})\n\
             define {ret} @f({parameter}) {{\n\
               {result}call {ret} @llvm.convert.{name}({arg})\n\
               {ret_line}\n\
             }}\n"
        );
        let module = parse_module(&source).unwrap_or_else(|error| panic!("{source}: {error}"));
        let call = format!("{result}call {ret} @llvm.convert.{name}({arg})");
        let text = print_module(&module);
        assert!(text.contains(&call), "{source}\n{text}");
    }

    // A valid declaration: the bitcast goes to the call's type, as
    // CreateBitCast(Cast, CI->getType()) does.
    let module = parse_module(
        "declare bfloat @llvm.convert.to.fp16.f32(float)\n\
         define bfloat @f(float %x) {\n\
           %r = call bfloat @llvm.convert.to.fp16.f32(float %x)\n\
           ret bfloat %r\n\
         }\n",
    )
    .expect("parses");
    verify_module(&module).expect("verifies");
    let text = print_module(&module);
    assert!(
        text.contains("%1 = fptrunc float %x to half\n  %2 = bitcast half %1 to bfloat\n"),
        "{text}"
    );
    assert!(!text.contains("@llvm.convert"), "{text}");
}

#[test]
fn an_fp16_conversion_casts_each_call_from_its_argument_to_its_type() {
    // upgradeConvertIntrinsicCall casts the call's own argument to the
    // call's own type, and IRBuilder::CreateCast skips a cast between equal
    // types. The declaration is `i16 (float)` / `float (i16)` throughout.
    for (call, expected) in [
        (
            "%r = call i16 @llvm.convert.to.fp16.f32(half %h)",
            "%1 = bitcast half %h to i16\n  ret void",
        ),
        (
            "%r = call float @llvm.convert.from.fp16.f32(half %h)",
            "%1 = fpext half %h to float\n  ret void",
        ),
    ] {
        let source = format!(
            "declare i16 @llvm.convert.to.fp16.f32(float)\n\
             declare float @llvm.convert.from.fp16.f32(i16)\n\
             define void @f(half %h) {{\n\
               {call}\n\
               ret void\n\
             }}\n"
        );
        let module = parse_module(&source).unwrap_or_else(|error| panic!("{source}: {error}"));
        verify_module(&module).expect("verifies");
        let text = print_module(&module);
        assert!(text.contains(expected), "{source}\n{text}");
    }
}

#[test]
fn an_fp16_conversion_call_without_an_argument_or_a_valid_cast_rejects_the_module() {
    // divergence D-0010: C++ reads the missing argument, or creates a cast
    // that is not valid, and fails an assertion.
    for (call, message) in [
        (
            "%r = call i16 @llvm.convert.to.fp16.f32()",
            "call to @llvm.convert.to.fp16.f32 has no argument 0, which its upgrade reads",
        ),
        (
            "call void @llvm.convert.to.fp16.f32(float %x)",
            "call to @llvm.convert.to.fp16.f32 upgrades to an invalid cast from 'half' to 'void'",
        ),
        (
            "%r = call i32 @llvm.convert.to.fp16.f32(float %x)",
            "call to @llvm.convert.to.fp16.f32 upgrades to an invalid cast from 'half' to 'i32'",
        ),
        (
            "%r = call i16 @llvm.convert.to.fp16.f32(i32 1)",
            "call to @llvm.convert.to.fp16.f32 upgrades to an invalid cast from 'i32' to 'half'",
        ),
    ] {
        let source = format!(
            "declare i16 @llvm.convert.to.fp16.f32(float)\n\
             define void @f(float %x) {{\n\
               {call}\n\
               ret void\n\
             }}\n"
        );
        let error = parse_error(&source);
        assert!(error.contains(message), "{source}: {error}");
    }
}

#[test]
fn convert_fp16_upgrades_follow_the_declaration() {
    // C++ upgradeIntrinsicFunction1 replaces a `llvm.convert.*.fp16`
    // declaration only with one parameter and two valid casts
    // (convertIntrinsicValidType); every other one stays, with its calls.
    // The upstream test Bitcode/autoupgrade-convert-fp16-intrinsics-malformed.ll
    // starts with the declaration without parameters that used to panic.
    let source = "define i16 @f(half %h, float %x) {\n\
                    %a = call i16 @llvm.convert.to.fp16.f32()\n\
                    %b = call i16 @llvm.convert.to.fp16.f16(half %h)\n\
                    %c = call i16 @llvm.convert.to.fp16(float %x)\n\
                    ret i16 %a\n\
                  }\n\
                  declare i16 @llvm.convert.to.fp16.f32()\n\
                  declare i16 @llvm.convert.to.fp16.f16(half)\n\
                  declare i16 @llvm.convert.to.fp16(float)\n";
    let module = parse_module(source).expect("parses");
    verify_module(&module).expect("verifies");
    let printed = print_module(&module);
    for kept in [
        "%a = call i16 @llvm.convert.to.fp16.f32()",
        "%b = call i16 @llvm.convert.to.fp16.f16(half %h)",
        "declare i16 @llvm.convert.to.fp16.f32()",
        "declare i16 @llvm.convert.to.fp16.f16(half)",
    ] {
        assert!(printed.contains(kept), "{kept}\n{printed}");
    }
    // The name needs no type suffix.
    assert!(printed.contains("fptrunc float %x to half"), "{printed}");
    assert!(!printed.contains("@llvm.convert.to.fp16("), "{printed}");
}

#[test]
fn a_convert_fp16_upgrade_casts_to_the_type_of_the_call() {
    // upgradeConvertIntrinsicCall bitcasts the `half` to `CI->getType()`:
    // any 16-bit type that a bitcast from `half` reaches, not only i16.
    let source = "define <2 x i8> @f(float %x) {\n\
                    %r = call <2 x i8> @llvm.convert.to.fp16(float %x)\n\
                    ret <2 x i8> %r\n\
                  }\n\
                  declare <2 x i8> @llvm.convert.to.fp16(float)\n";
    let module = parse_module(source).expect("parses");
    verify_module(&module).expect("verifies");
    let printed = print_module(&module);
    assert!(
        printed.contains(
            "%1 = fptrunc float %x to half\n  %2 = bitcast half %1 to <2 x i8>\n  ret <2 x i8> %2"
        ),
        "{printed}"
    );
}

#[test]
fn convert_fp16_casts_take_the_place_of_each_call() {
    // The casts replace each call where it stands, in every function.
    // Instruction ids are per function: @b's `fadd` has the id of @a's
    // call.
    let source = "declare i16 @llvm.convert.to.fp16(float)\n\
                  define i16 @a(float %x) {\n\
                    %r = call i16 @llvm.convert.to.fp16(float %x)\n\
                    ret i16 %r\n\
                  }\n\
                  define i16 @b(float %x) {\n\
                    %p = fadd float %x, %x\n\
                    %r = call i16 @llvm.convert.to.fp16(float %p)\n\
                    %s = call i16 @llvm.convert.to.fp16(float %x)\n\
                    %t = add i16 %r, %s\n\
                    ret i16 %t\n\
                  }\n";
    let module = parse_module(source).expect("parses");
    verify_module(&module).expect("verifies");
    let printed = print_module(&module);
    assert!(
        printed.contains(
            "define i16 @a(float %x) {\n  %1 = fptrunc float %x to half\n  \
             %2 = bitcast half %1 to i16\n  ret i16 %2\n}"
        ),
        "{printed}"
    );
    assert!(
        printed.contains(
            "  %p = fadd float %x, %x\n  %1 = fptrunc float %p to half\n  \
             %2 = bitcast half %1 to i16\n  %3 = fptrunc float %x to half\n  \
             %4 = bitcast half %3 to i16\n  %t = add i16 %2, %4\n  ret i16 %t\n"
        ),
        "{printed}"
    );
}

#[test]
fn a_call_to_a_variadic_convert_fp16_without_argument_rejects_the_module() {
    // divergence D-0010 for a declaration with `...`: arg_size() counts the
    // fixed parameter, so C++ upgrades it and reads the missing argument.
    let error = parse_error(
        "define i16 @f() {\n\
           %r = call i16 @llvm.convert.to.fp16.f32()\n\
           ret i16 %r\n\
         }\n\
         declare i16 @llvm.convert.to.fp16.f32(float, ...)\n",
    );
    assert!(
        error.contains(
            "call to @llvm.convert.to.fp16.f32 has no argument 0, which its upgrade reads"
        ),
        "{error}"
    );
}

#[test]
fn a_variadic_intrinsic_call_needs_its_fixed_parameters() {
    // C++ rejects any call to an `llvm.*` function whose type differs from
    // the declaration. A short-form call's type comes from its arguments,
    // so it misses the fixed parameter and the `...`; a call written with
    // the variadic type may pass more arguments.
    let declaration = "declare void @llvm.experimental.stackmap(i64, i32, ...)\n";
    let module = parse_module(&format!(
        "{declaration}define void @f() {{\n  call void @llvm.experimental.stackmap(i64 0)\n  ret void\n}}\n"
    ))
    .expect("parses");
    let errors = verify_module(&module).expect_err("a fixed parameter is missing");
    assert!(
        format!("{errors:?}").contains("Intrinsic called with incompatible signature"),
        "{errors:?}"
    );
    let module = parse_module(&format!(
        "{declaration}define void @f() {{\n  \
         call void (i64, i32, ...) @llvm.experimental.stackmap(i64 0, i32 0, i32 7)\n  \
         ret void\n}}\n"
    ))
    .expect("parses");
    verify_module(&module).expect("an extra argument is allowed");
}

const SUMMARY_FLAGS: &str = "flags: (linkage: external, visibility: default, \
     notEligibleToImport: 0, live: 0, dsoLocal: 0, canAutoHide: 0, importType: definition, \
     noRenameOnPromotion: 0)";

const VAR_FLAGS: &str = "varFlags: (readonly: 0, writeonly: 0, constant: 0)";

/// The lines of the summary index of a module, printed after it was parsed
/// from the text of `globals` and `entries`.
fn summary_lines(globals: &str, entries: &str) -> Vec<String> {
    let entries = entries
        .replace(
            "VAR",
            &format!("variable: (module: ^0, {SUMMARY_FLAGS}, {VAR_FLAGS}"),
        )
        .replace(
            "FUNC",
            &format!("function: (module: ^0, {SUMMARY_FLAGS}, insts: 1"),
        );
    let text = format!(
        "{globals}\n^0 = module: (path: \"m.o\", hash: (0, 0, 0, 0, 0))\n{entries}^9 = blockcount: 0\n"
    );
    let printed = print_module(&parse_module(&text).expect("parses"));
    let again = print_module(&parse_module(&printed).expect("the printed text parses"));
    assert_eq!(again, printed);
    printed
        .lines()
        .filter(|line| line.starts_with('^') && !line.contains(" = module: "))
        .map(str::to_string)
        .collect()
}

#[test]
fn summary_entries_with_one_number_stay_apart() {
    // LLParser takes a number twice. Each entry is about what it names.
    let globals = "@v = global i32 0\n@w = global i32 0\n@x = global i32 0\n";
    let lines = summary_lines(
        globals,
        "^1 = gv: (name: \"v\", summaries: (VAR)))\n\
         ^2 = gv: (name: \"w\", summaries: (VAR)))\n\
         ^4 = typeidCompatibleVTable: (name: \"A\", summary: ((offset: 16, ^1)))\n\
         ^4 = typeidCompatibleVTable: (name: \"B\", summary: ((offset: 16, ^2)))\n",
    );
    assert_eq!(
        lines[2..],
        [
            "^3 = typeidCompatibleVTable: (name: \"A\", summary: ((offset: 16, ^2))) ; guid = 12110082535487358335",
            "^4 = typeidCompatibleVTable: (name: \"B\", summary: ((offset: 16, ^1))) ; guid = 14608648041743670941",
            "^5 = blockcount: 0",
        ]
    );
    // A reference means the last entry before it with that number, or the
    // next one if there is none.
    let lines = summary_lines(
        globals,
        "^1 = gv: (name: \"v\", summaries: (VAR, refs: (^1))))\n\
         ^1 = gv: (name: \"w\", summaries: (VAR, refs: (^1))))\n\
         ^1 = gv: (name: \"x\", summaries: (VAR, refs: (^1))))\n",
    );
    let number = |name: &str| {
        let line = lines
            .iter()
            .find(|line| line.contains(&format!("(name: \"{name}\"")))
            .expect("the global has an entry");
        (
            line.split(' ').next().expect("a number").to_string(),
            line.split("refs: (").nth(1).expect("a reference")[..2].to_string(),
        )
    };
    assert_eq!(number("v").1, number("v").0);
    assert_eq!(number("w").1, number("v").0);
    assert_eq!(number("x").1, number("w").0);
}

#[test]
fn summary_entries_with_one_name_are_one() {
    // ModuleSummaryIndex::getOrInsertTypeIdSummary and its counterpart for
    // vtables; the maps of the resolutions are ordered.
    let lines = summary_lines(
        "@v = global i32 0\n",
        "^1 = gv: (name: \"v\", summaries: (VAR)))\n\
         ^2 = typeidCompatibleVTable: (name: \"A\", summary: ((offset: 16, ^1)))\n\
         ^3 = typeidCompatibleVTable: (name: \"A\", summary: ((offset: 8, ^1)))\n\
         ^4 = typeid: (name: \"T\", summary: (typeTestRes: (kind: single, sizeM1BitWidth: 3, alignLog2: 4), \
         wpdResolutions: ((offset: 8, wpdRes: (kind: branchFunnel)), (offset: 0, wpdRes: (kind: indir)))))\n\
         ^5 = typeid: (name: \"T\", summary: (typeTestRes: (kind: unknown, sizeM1BitWidth: 7), \
         wpdResolutions: ((offset: 8, wpdRes: (kind: indir)))))\n",
    );
    assert_eq!(
        lines[1..],
        [
            "^3 = typeid: (name: \"T\", summary: (typeTestRes: (kind: unknown, sizeM1BitWidth: 7, alignLog2: 4), \
             wpdResolutions: ((offset: 0, wpdRes: (kind: indir)), (offset: 8, wpdRes: (kind: indir))))) ; guid = 18085060366066379961",
            "^2 = typeidCompatibleVTable: (name: \"A\", summary: ((offset: 16, ^1), (offset: 8, ^1))) ; guid = 12110082535487358335",
            "^4 = blockcount: 0",
        ]
    );
}

#[test]
fn a_summary_names_a_type_without_an_entry_by_its_guid() {
    let lines = summary_lines(
        "define void @f() {\n  ret void\n}\n",
        "^1 = gv: (name: \"f\", summaries: (FUNC, typeIdInfo: (typeTests: (^2, 5), \
         typeTestAssumeVCalls: (vFuncId: (^2, offset: 16), vFuncId: (guid: 7, offset: 8))))))\n\
         ^2 = typeidCompatibleVTable: (name: \"A\", summary: ((offset: 16, ^1)))\n",
    );
    assert!(
        lines[0].contains(
            "typeTests: (12110082535487358335, 5), typeTestAssumeVCalls: \
             (vFuncId: (guid: 12110082535487358335, offset: 16), vFuncId: (guid: 7, offset: 8))"
        ),
        "{}",
        lines[0]
    );
}

#[test]
fn the_names_of_types_in_a_summary_hold_any_byte() {
    let lines = summary_lines(
        "@v = global i32 0\n",
        "^1 = gv: (name: \"v\", summaries: (VAR)))\n\
         ^2 = typeidCompatibleVTable: (name: \"\\C3\\A9\\FF\\22\", summary: ((offset: 16, ^1)))\n\
         ^3 = typeid: (name: \"T\\22\", summary: (typeTestRes: (kind: unsat, sizeM1BitWidth: 7), \
         wpdResolutions: ((offset: 0, wpdRes: (kind: singleImpl, singleImplName: \"\\22\\FF\")))))\n",
    );
    assert!(
        lines[2].contains("(name: \"\\C3\\A9\\FF\\22\", ")
            && lines[2].ends_with(" ; guid = 6315781131506405576"),
        "{}",
        lines[2]
    );
    assert!(
        lines[1].starts_with("^3 = typeid: (name: \"T\\22\", ")
            && lines[1].contains("singleImplName: \"\\22\\FF\"")
            && lines[1].ends_with(" ; guid = 14713580764813601904"),
        "{}",
        lines[1]
    );
}

#[test]
fn a_summary_of_a_global_that_is_not_there_is_an_error() {
    // Also if a later entry has the same number and names another one.
    let error = parse_error(
        "@v = global i32 0\n\
         ^0 = module: (path: \"m.o\", hash: (0, 0, 0, 0, 0))\n\
         ^1 = gv: (name: \"missing\")\n\
         ^1 = gv: (name: \"v\")\n",
    );
    assert!(
        error.ends_with("Reference to undefined global \"missing\""),
        "{error}"
    );
}

#[test]
fn an_error_in_the_name_of_a_summary_entry_is_at_its_first_summary() {
    let source = format!(
        "^0 = module: (path: \"m.o\", hash: (0, 0, 0, 0, 0))\n\
         ^1 = gv: (name: \"zz\", summaries: (variable: (module: ^0, {SUMMARY_FLAGS}, {VAR_FLAGS})))\n"
    );
    let error = parse_module(&source).expect_err("is an error");
    assert_eq!(error.message, "Reference to undefined global \"zz\"");
    let span = error.span.expect("a position");
    assert!(source[span.start as usize..].starts_with("variable: "));
}

/// The error for a module with the summary `entries`, and the text where it is.
fn summary_error(globals: &str, entries: &str) -> (String, String) {
    let entries = entries
        .replace(
            "VAR",
            &format!("variable: (module: ^0, {SUMMARY_FLAGS}, {VAR_FLAGS}"),
        )
        .replace(
            "FUNC",
            &format!("function: (module: ^0, {SUMMARY_FLAGS}, insts: 1"),
        );
    let source = format!("{globals}^0 = module: (path: \"m.o\", hash: (0, 0, 0, 0, 0))\n{entries}");
    let error = parse_module(&source).expect_err("is an error");
    let start = error.span.expect("a position").start as usize;
    (error.message, source[start..].to_string())
}

#[test]
fn a_number_that_a_summary_does_not_define_is_an_error_where_it_is_used() {
    let function = "define void @f() {\n  ret void\n}\n";
    let gv = |fields: &str| format!("^1 = gv: (name: \"f\", summaries: (FUNC, {fields})))\n");
    let calls = "typeIdInfo: (typeTestAssumeVCalls: (vFuncId: (^9, offset: 0)), typeTests: (^9))";
    let vtable = "^2 = typeidCompatibleVTable: (name: \"A\", summary: ((offset: 0, ^77)))\n";
    let undefined = |slot: u32| format!("use of undefined summary '^{slot}'");
    let undefined_type = "use of undefined type id summary '^9'".to_string();
    for (entries, message, at) in [
        (gv("refs: (^88, ^77, ^77)"), undefined(77), "^77, ^77)"),
        (gv("refs: (readonly ^77)"), undefined(77), "readonly ^77)"),
        (gv("calls: ((callee: ^77))"), undefined(77), "^77)"),
        // The first use of a type, wherever it is.
        (gv(calls), undefined_type, "^9, offset: 0)"),
        // The other numbers come before those of types.
        (gv(calls) + vtable, undefined(77), "^77)))"),
        (
            vtable.replace("77", "78")
                + "^3 = gv: (name: \"f\", summaries: (alias: (module: ^0, FLAGS, aliasee: ^5)))\n",
            undefined(78),
            "^78)))",
        ),
        (
            "^3 = gv: (name: \"f\", summaries: (alias: (module: ^0, FLAGS, aliasee: ^5)))\n"
                .to_string(),
            undefined(5),
            "alias: (",
        ),
    ] {
        let (found, text) = summary_error(function, &entries.replace("FLAGS", SUMMARY_FLAGS));
        assert_eq!(found, message, "{entries}");
        assert!(text.starts_with(at), "{entries}{text}");
    }
}

#[test]
fn a_name_of_a_summary_is_checked_after_its_first_summary() {
    let entry = "^1 = gv: (name: \"zz\", summaries: (FUNC), FUNC, oops: 1)))\n";
    let (message, at) = summary_error("", entry);
    assert_eq!(message, "Reference to undefined global \"zz\"");
    assert!(at.starts_with("function: "), "{at}");
    // The name that `@0` has here is none.
    let (message, _) = summary_error("@0 = global i32 0\n", "^1 = gv: (name: \"\\00unnamed0\")\n");
    assert_eq!(message, "Reference to undefined global \"\0unnamed0\"");
}

#[test]
fn the_plain_references_of_a_summary_come_first() {
    let entry = "^1 = gv: (name: \"f\", summaries: (FUNC, refs: (readonly ^77, ^77))))\n";
    let (message, at) = summary_error("define void @f() {\n  ret void\n}\n", entry);
    assert_eq!(message, "use of undefined summary '^77'");
    assert!(at.starts_with("^77)"), "{at}");
}

#[test]
fn the_lists_of_a_summary_are_not_empty() {
    let function = "define void @f() {\n  ret void\n}\n";
    for (fields, at) in [
        ("refs: ()", ")))"),
        ("refs: (^1,)", ")))"),
        ("calls: ()", ")))"),
        ("calls: ((callee: ^1),)", ")))"),
        ("typeIdInfo: ()", ")))"),
        ("callsites: ()", ")))"),
        ("allocs: ()", ")))"),
    ] {
        let entry = format!("^1 = gv: (name: \"f\", summaries: (FUNC, {fields})))\n");
        let (message, text) = summary_error(function, &entry);
        assert!(text.starts_with(at), "{fields}: {message} at {text}");
    }
    let entries = "^1 = gv: (name: \"f\", summaries: (FUNC)))\n\
                   ^2 = typeidCompatibleVTable: (name: \"A\", summary: ())\n";
    let (message, text) = summary_error(function, entries);
    assert!(text.starts_with("))\n"), "{message} at {text}");
}

#[test]
fn a_summary_entry_is_about_a_global_above_it() {
    let (message, at) = summary_error(
        "",
        "^1 = gv: (name: \"w\", summaries: (VAR)))\n@w = global i32 0\n)",
    );
    assert_eq!(message, "Reference to undefined global \"w\"");
    assert!(at.starts_with("variable: "), "{at}");
    // A use does not define it.
    let (message, _) = summary_error("@v = global ptr @w\n", "^1 = gv: (name: \"w\")\n");
    assert_eq!(message, "Reference to undefined global \"w\"");
}

#[test]
fn a_summary_entry_has_a_name_or_a_guid_and_then_summaries() {
    let globals = "@v = global i32 0\n";
    for (entry, message, at) in [
        ("gv: ()", "expected name or guid tag", ")"),
        (
            "gv: (summaries: (VAR)))",
            "expected name or guid tag",
            "sum",
        ),
        ("gv: (name: \"v\", )", "expected 'summaries' here", ")"),
        (
            "gv: (name: \"v\", guid: 1)",
            "expected 'summaries' here",
            "guid",
        ),
        ("gv: (guid: 1, summaries: ())", "expected summary type", ")"),
        (
            "gv: (guid: 1, summaries: (VAR), ))",
            "expected summary type",
            ")",
        ),
    ] {
        let (found, text) = summary_error(globals, &format!("^1 = {entry}\n"));
        assert_eq!(found, message, "{entry}");
        assert!(text.starts_with(at), "{entry}: {text}");
    }
}

#[test]
fn a_type_number_in_a_summary_is_that_of_the_next_entry() {
    // LLParser::parseTypeTests takes every number for a forward reference.
    let function = "define void @f() {\n  ret void\n}\n";
    let entry = "^1 = gv: (name: \"f\", summaries: (FUNC, typeIdInfo: (typeTests: (^2)))))\n";
    let a = "^2 = typeidCompatibleVTable: (name: \"A\", summary: ((offset: 0, ^1)))\n";
    let b = "^2 = typeidCompatibleVTable: (name: \"B\", summary: ((offset: 0, ^1)))\n";
    let lines = summary_lines(function, &format!("{a}{entry}{b}"));
    assert!(
        lines[0].contains("typeTests: (14608648041743670941)"),
        "{}",
        lines[0]
    );
    let entry = entry.replace(
        "FUNC",
        &format!("function: (module: ^0, {SUMMARY_FLAGS}, insts: 1"),
    );
    let source =
        format!("{function}^0 = module: (path: \"m.o\", hash: (0, 0, 0, 0, 0))\n{a}{entry}");
    let error = parse_module(&source).expect_err("is an error");
    assert_eq!(error.message, "use of undefined type id summary '^2'");
    let span = error.span.expect("a position");
    assert!(source[span.start as usize..].starts_with("^2))))"));
}

#[test]
fn a_summary_that_llparser_asserts_on_is_read() {
    // divergence D-0043: the entries of the globals follow those of one type.
    let lines = summary_lines(
        "@v = global i32 0\n",
        "^3 = typeidCompatibleVTable: (name: \"A\", summary: ((offset: 16, ^1)))\n\
         ^4 = typeidCompatibleVTable: (name: \"A\", summary: ((offset: 8, ^1)))\n\
         ^1 = gv: (name: \"v\", summaries: (VAR)))\n",
    );
    assert!(
        lines[1].contains("summary: ((offset: 16, ^1), (offset: 8, ^1))"),
        "{}",
        lines[1]
    );
    // One number twice for a type, and the GUID 0.
    let lines = summary_lines(
        "define void @f() {\n  ret void\n}\n",
        "^1 = gv: (guid: 0)\n\
         ^2 = gv: (name: \"f\", summaries: (FUNC, typeIdInfo: (typeTests: (^3), typeTests: (^3)))))\n\
         ^3 = typeidCompatibleVTable: (name: \"A\", summary: ((offset: 16, ^2)))\n",
    );
    assert_eq!(lines[0], "^1 = gv: (guid: 0)");
    assert!(lines[1].contains("typeTests: ("), "{}", lines[1]);
}

#[test]
fn a_second_line_of_summary_flags_adds_to_the_first() {
    let lines = summary_lines("@v = global i32 0\n", "^1 = flags: 8\n^2 = flags: 5\n");
    assert_eq!(lines, ["^1 = flags: 9", "^2 = blockcount: 0"]);
}

#[test]
fn many_references_of_one_kind_keep_their_order() {
    // divergence D-0045: std::sort moves equal elements when there are more than 16.
    let globals: String = (0..20)
        .map(|number| format!("@v{number} = global i32 0\n"))
        .collect();
    let entries: String = (0..20)
        .map(|number| {
            format!(
                "^{} = gv: (name: \"v{number}\", summaries: (VAR)))\n",
                number + 1
            )
        })
        .collect();
    let refs: Vec<String> = (1..=20).map(|slot| format!("^{slot}")).collect();
    let refs = refs.join(", ");
    let lines = summary_lines(
        &format!("{globals}define void @f() {{\n  ret void\n}}\n"),
        &format!("{entries}^21 = gv: (name: \"f\", summaries: (FUNC, refs: ({refs}))))\n"),
    );
    let printed: Vec<&str> = lines
        .iter()
        .find_map(|line| line.split_once("refs: (")?.1.split_once(')'))
        .map(|(refs, _)| refs.split(", ").collect())
        .expect("references");
    let name = |slot: &str| {
        let start = format!("{slot} = gv: (name: \"");
        let line = lines.iter().find(|line| line.starts_with(&start));
        let rest = line.expect("an entry")[start.len()..].split_once('"');
        rest.expect("a name").0.to_string()
    };
    let names: Vec<String> = printed.into_iter().map(name).collect();
    let expected: Vec<String> = (0..20).map(|number| format!("v{number}")).collect();
    assert_eq!(names, expected);
}

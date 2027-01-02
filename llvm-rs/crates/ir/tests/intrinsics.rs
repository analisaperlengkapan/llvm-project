//! Types, names and declarations of intrinsics. Every expected text is what
//! C++ `llvm-as` reports, or what it assembles and `llvm-dis` prints.

use llvm_rust_ir::{Module, parse_module, print_module, verify_module};

fn assemble(source: &str) -> Module {
    let module = parse_module(source)
        .unwrap_or_else(|error| panic!("{}\n{source}", error.render("test.ll", source)));
    if let Err(errors) = verify_module(&module) {
        panic!("{errors:?}\n{source}");
    }
    module
}

/// The calls and casts of the only function, without their arguments.
fn body(printed: &str) -> Vec<&str> {
    printed
        .lines()
        .filter(|line| line.starts_with("  ") && !line.starts_with("  ret "))
        .map(|line| line.split('(').next().unwrap_or(line).trim())
        .collect()
}

/// The names of the declared functions, in order.
fn declared(printed: &str) -> Vec<&str> {
    printed
        .lines()
        .filter_map(|line| line.strip_prefix("declare "))
        .map(|line| {
            let name = &line[line.find('@').expect("name") + 1..];
            name.split('(').next().unwrap_or(name)
        })
        .collect()
}

/// The error for a function that has only `call`: LLParser's, with its line
/// and column, or else the verifier's.
fn call_error(call: &str) -> String {
    let source = format!("define void @f() {{\n  {call}\n  ret void\n}}\n");
    match parse_module(&source) {
        Err(error) => error
            .render("", &source)
            .lines()
            .next()
            .unwrap_or_default()
            .trim_start_matches(':')
            .replace("error: parse error: ", "error: "),
        Ok(module) => verify_module(&module).expect_err(&source)[0]
            .message
            .clone(),
    }
}

#[test]
fn one_short_name_gets_a_declaration_for_each_type() {
    let module = assemble(
        "define void @f(i32 %a, i64 %b, <2 x i8> %c) {\n\
         \x20 %x = call i32 @llvm.abs(i32 %a, i1 false)\n\
         \x20 %y = call i64 @llvm.abs(i64 %b, i1 false)\n\
         \x20 %z = call i32 @llvm.abs.i32(i32 %a, i1 true)\n\
         \x20 %w = call <2 x i8> @llvm.umax(<2 x i8> %c, <2 x i8> %c)\n\
         \x20 %v = call i8 @llvm.umax(i8 1, i8 2)\n\
         \x20 ret void\n}\n",
    );
    let printed = print_module(&module);
    assert_eq!(
        body(&printed),
        [
            "%x = call i32 @llvm.abs.i32",
            "%y = call i64 @llvm.abs.i64",
            "%z = call i32 @llvm.abs.i32",
            "%w = call <2 x i8> @llvm.umax.v2i8",
            "%v = call i8 @llvm.umax.i8",
        ]
    );
    assert_eq!(
        declared(&printed),
        [
            "llvm.abs.i64",
            "llvm.abs.i32",
            "llvm.umax.i8",
            "llvm.umax.v2i8"
        ]
    );
}

#[test]
fn a_call_whose_type_is_no_signature_is_rejected() {
    for (call, expected) in [
        (
            "%x = call float @llvm.vscale.f32()",
            "2:19: error: intrinsic return type (overload type 0) expected any integer type, but got float",
        ),
        (
            "%x = call i32 @llvm.vscale.i32(i32 1)",
            "2:17: error: intrinsic has incorrect number of args. Expected 0, but got 1",
        ),
        (
            "%x = call i32 @llvm.stepvector.i32()",
            "2:17: error: intrinsic return type (overload type 0) expected any integer vector, but got i32",
        ),
        (
            "%x = call <4 x i7> @llvm.stepvector.v4i7()",
            "stepvector only supported for vectors of integers with a bitwidth of at least 8.",
        ),
        (
            "%x = call i32 @llvm.umax(i32 1, i16 2)",
            "2:17: error: intrinsic argument 1 type (matching overload type 0) expected i32, but got i16",
        ),
        (
            "%x = call { i32, i8 } @llvm.sadd.with.overflow(i32 1, i32 2)",
            "2:25: error: intrinsic return struct element 1 type expected i1, but got i8",
        ),
        (
            "%x = call { i32, i32 } @llvm.frexp(float 0.0)",
            "2:26: error: intrinsic return struct element 0 type (overload type 0) expected any fp or fp vector, but got i32",
        ),
        (
            "%x = call i32 @llvm.no.such.intrinsic()",
            "2:17: error: unknown intrinsic 'llvm.no.such.intrinsic'",
        ),
    ] {
        assert_eq!(call_error(call), expected, "{call}");
    }
}

#[test]
fn a_declaration_must_have_the_type_of_its_intrinsic() {
    // Also one that nothing calls.
    for (source, expected) in [
        (
            "declare i8 @llvm.abs.i8(i32)\n",
            "intrinsic has incorrect number of args. Expected 2, but got 1",
        ),
        (
            "declare <4 x i32> @llvm.vector.extract.v4i32.v8i32(<8 x i32>, i32)\n",
            "intrinsic argument 1 type expected i64, but got i32",
        ),
        (
            "declare <2 x i64> @llvm.smul.fix.v2i64(<2 x i64>, <2 x i64>, i64)\n",
            "intrinsic argument 2 type expected i32, but got i64",
        ),
        (
            "declare void @llvm.assume(i1, ...)\n",
            "intrinsic was defined with variable arguments!",
        ),
    ] {
        let module = parse_module(source).expect(source);
        let errors = verify_module(&module).expect_err(source);
        assert_eq!(errors[0].message, expected, "{source}");
    }
    // The name follows the types.
    let module = assemble("declare i32 @llvm.vscale.i64()\n");
    assert_eq!(declared(&print_module(&module)), ["llvm.vscale.i32"]);
}

#[test]
fn a_call_that_breaks_a_rule_of_its_intrinsic_is_rejected() {
    for (call, expected) in [
        (
            "%x = call <4 x i32> @llvm.vector.shuffle.v4i32.v2i32(<4 x i32> poison, <2 x i32> poison)",
            "vector_shuffle mask must have the same number of elements as the result.",
        ),
        (
            "%x = call <vscale x 4 x i32> @llvm.vector.repeat.nxv4i32.v4f32(<4 x float> poison)",
            "vector_repeat argument and result must have the same element type.",
        ),
        (
            "%x = call <vscale x 4 x i32> @llvm.vector.repeat.nxv4i32.v2i32(<2 x i32> poison)",
            "vector_repeat argument and result must have the same minimum element count.",
        ),
        (
            "%x = call <4 x i8> @llvm.mask.beforefirst.v4i8(<4 x i8> poison)",
            "mask.beforefirst element type must be i1",
        ),
        (
            "call void @llvm.experimental.memset.pattern.p0.i24.i64(ptr null, i24 0, i64 1, i1 false)",
            "memset pattern type must have equal store and allocation sizes",
        ),
        (
            "%x = call ptr addrspace(5) @llvm.sponentry.p5()",
            "llvm.sponentry must return a pointer to the stack",
        ),
        (
            "%x = call <4 x float> @llvm.amdgcn.mfma.scale.f32.16x16x128.f8f6f4.v6i32.v8i32(<6 x i32> poison, <8 x i32> poison, <4 x float> poison, i32 0, i32 0, i32 0, i32 0, i32 0, i32 0)",
            "invalid vector type for format",
        ),
        (
            "%x = call <4 x float> @llvm.amdgcn.mfma.scale.f32.16x16x128.f8f6f4.v5i32.v8i32(<5 x i32> poison, <8 x i32> poison, <4 x float> poison, i32 0, i32 0, i32 0, i32 0, i32 0, i32 0)",
            "operand 0 must be 4, 6 or 8 element i32 vector",
        ),
        (
            "%x = call <4 x float> @llvm.amdgcn.mfma.scale.f32.16x16x128.f8f6f4.v8i32.v8i32(<8 x i32> poison, <8 x i32> poison, <4 x float> poison, i32 0, i32 5, i32 0, i32 0, i32 0, i32 0)",
            "invalid value for blgp format",
        ),
    ] {
        assert_eq!(call_error(call), expected, "{call}");
    }
}

#[test]
fn replaced_declarations_go_to_the_end_in_order() {
    let module = assemble(
        "declare i32 @llvm.abs.foo(i32, i1)\n\
         declare void @g()\n\
         declare i64 @llvm.abs.i64(i64, i1)\n\
         declare i8 @llvm.umax(i8, i8)\n\
         declare i32 @llvm.ctlz.i32(i32)\n\
         declare void @h()\n\
         define void @f(i32 %a, i64 %b) {\n\
         \x20 %x = call i32 @llvm.abs.foo(i32 %a, i1 false)\n\
         \x20 %y = call i64 @llvm.abs.i64(i64 %b, i1 false)\n\
         \x20 %z = call i8 @llvm.umax(i8 1, i8 2)\n\
         \x20 %w = call i32 @llvm.ctlz.i32(i32 %a)\n\
         \x20 ret void\n}\n",
    );
    let printed = print_module(&module);
    assert_eq!(
        declared(&printed),
        [
            "g",
            "llvm.abs.i64",
            "h",
            "llvm.abs.i32",
            "llvm.umax.i8",
            "llvm.ctlz.i32",
        ]
    );
    assert!(printed.contains("%w = call i32 @llvm.ctlz.i32(i32 %a, i1 false)"));
}

#[test]
fn intrinsics_named_like_old_ones_stay_as_they_are() {
    // AutoUpgrade.cpp replaces sve.rev.nxv*, vector.splice.*, fmax.*,
    // vector.extract.* and the addp of floating-point vectors, but not these.
    let module = assemble(
        "define void @f(<vscale x 16 x i1> %p, <4 x i32> %v, ptr %q, half %h, <4 x i16> %s) {\n\
         \x20 %a = call <vscale x 16 x i1> @llvm.aarch64.sve.rev.b16(<vscale x 16 x i1> %p)\n\
         \x20 %b = call <4 x i32> @llvm.vector.splice.right(<4 x i32> %v, <4 x i32> %v, i32 1)\n\
         \x20 %c = call half @llvm.amdgcn.flat.atomic.fmax.num(ptr %q, half %h)\n\
         \x20 %d = call i32 @llvm.experimental.vector.extract.last.active(<4 x i32> %v, <4 x i1> splat (i1 true), i32 0)\n\
         \x20 %e = call <4 x i16> @llvm.aarch64.neon.addp(<4 x i16> %s, <4 x i16> %s)\n\
         \x20 %g = call ptr addrspace(7) @llvm.nvvm.mapa.shared.cluster(ptr addrspace(3) null, i32 0)\n\
         \x20 call void @llvm.nvvm.cp.async.bulk.tensor.g2s.cta.tile.1d(ptr addrspace(3) null, ptr addrspace(3) null, ptr null, i32 0, i64 0, i1 false, i32 0)\n\
         \x20 ret void\n}\n",
    );
    assert_eq!(
        body(&print_module(&module)),
        [
            "%a = call <vscale x 16 x i1> @llvm.aarch64.sve.rev.b16",
            "%b = call <4 x i32> @llvm.vector.splice.right.v4i32",
            "%c = call half @llvm.amdgcn.flat.atomic.fmax.num.f16.p0.f16",
            "%d = call i32 @llvm.experimental.vector.extract.last.active.v4i32",
            "%e = call <4 x i16> @llvm.aarch64.neon.addp.v4i16",
            "%g = call ptr addrspace",
            "call void @llvm.nvvm.cp.async.bulk.tensor.g2s.cta.tile.1d",
        ]
    );
}

#[test]
fn nvvm_copies_with_the_old_types_are_upgraded() {
    let module = assemble(
        "declare void @llvm.nvvm.cp.async.bulk.global.to.shared.cluster(ptr addrspace(3), ptr addrspace(3), ptr addrspace(1), i32, i16, i64, i1, i1)\n\
         define void @f(ptr addrspace(3) %d, ptr addrspace(3) %b, ptr addrspace(1) %s, ptr %t, i32 %n) {\n\
         \x20 call void @llvm.nvvm.cp.async.bulk.global.to.shared.cluster(ptr addrspace(3) %d, ptr addrspace(3) %b, ptr addrspace(1) %s, i32 %n, i16 0, i64 0, i1 false, i1 false)\n\
         \x20 call void @llvm.nvvm.cp.async.bulk.global.to.shared.cta(ptr addrspace(3) %d, ptr addrspace(3) %b, ptr addrspace(1) %s, i32 %n, i64 0, i1 true)\n\
         \x20 call void @llvm.nvvm.cp.async.bulk.shared.cta.to.cluster(ptr addrspace(3) %d, ptr addrspace(3) %b, ptr addrspace(3) %b, i32 %n)\n\
         \x20 call void @llvm.nvvm.cp.async.bulk.tensor.g2s.tile.1d(ptr addrspace(3) %d, ptr addrspace(3) %b, ptr %t, i32 %n, i16 0, i64 0, i1 false, i1 false)\n\
         \x20 call void @llvm.nvvm.cp.async.bulk.tensor.g2s.cta.tile.1d(ptr addrspace(3) %d, ptr addrspace(3) %b, ptr %t, i32 %n, i64 0, i1 false)\n\
         \x20 %m = call ptr addrspace(3) @llvm.nvvm.mapa.shared.cluster(ptr addrspace(3) %d, i32 0)\n\
         \x20 ret void\n}\n",
    );
    let printed = print_module(&module);
    let calls: Vec<String> = printed
        .lines()
        .filter(|line| line.starts_with("  ") && !line.starts_with("  ret "))
        // The printer names some arguments in a comment.
        .map(|line| {
            line.trim()
                .replace("/* flag_valid_pattern=disabled */ ", "")
        })
        .collect();
    assert_eq!(
        calls,
        [
            "%1 = addrspacecast ptr addrspace(3) %d to ptr addrspace(7)",
            "call void @llvm.nvvm.cp.async.bulk.global.to.shared.cluster.i16(ptr addrspace(7) %1, ptr addrspace(3) %b, ptr addrspace(1) %s, i32 %n, i16 0, i64 0, i1 false, i1 false, i32 0)",
            "call void @llvm.nvvm.cp.async.bulk.global.to.shared.cta(ptr addrspace(3) %d, ptr addrspace(3) %b, ptr addrspace(1) %s, i32 %n, i32 0, i32 0, i64 0, i1 true, i1 false, i32 0)",
            "%2 = addrspacecast ptr addrspace(3) %d to ptr addrspace(7)",
            "call void @llvm.nvvm.cp.async.bulk.shared.cta.to.cluster(ptr addrspace(7) %2, ptr addrspace(3) %b, ptr addrspace(3) %b, i32 %n)",
            "%3 = addrspacecast ptr addrspace(3) %d to ptr addrspace(7)",
            "call void @llvm.nvvm.cp.async.bulk.tensor.g2s.tile.1d.i16(ptr addrspace(7) %3, ptr addrspace(3) %b, ptr %t, i32 %n, i16 0, i64 0, i1 false, i1 false, i32 0, i32 0)",
            "call void @llvm.nvvm.cp.async.bulk.tensor.g2s.cta.tile.1d(ptr addrspace(3) %d, ptr addrspace(3) %b, ptr %t, i32 %n, i64 0, i1 false, i32 0)",
            "%m = call ptr addrspace(7) @llvm.nvvm.mapa.shared.cluster(ptr addrspace(3) %d, i32 0)",
            "%4 = addrspacecast ptr addrspace(7) %m to ptr addrspace(3)",
        ]
    );
}

#[test]
fn old_forms_that_have_no_upgrade_yet_are_accepted() {
    // C++ replaces each of these; the types are no signature of the new
    // intrinsic, so the verifier must know them.
    for source in [
        "declare void @llvm.dbg.value(metadata, i64, metadata, metadata)\n",
        "declare <4 x i32> @llvm.masked.load.v4i32.p0(ptr, i32, <4 x i1>, <4 x i32>)\n",
        "declare <4 x float> @llvm.vp.fadd.v4f32(<4 x float>, <4 x float>, <4 x i1>, i32)\n",
        "declare i1 @llvm.coro.end(ptr, i1, token)\n",
        "declare <16 x i8> @llvm.x86.avx512.mask.compress.b.128(<16 x i8>, <16 x i8>, i16)\n",
    ] {
        assemble(source);
    }
}

/// Checks what a module prints as, without comments and attribute groups.
fn assert_prints(source: &str, expected: &str) {
    let printed = print_module(&assemble(source));
    let lines: Vec<&str> = printed
        .lines()
        .filter(|line| {
            !line.is_empty()
                && !["source_filename", ";", "attributes ", "!"]
                    .iter()
                    .any(|start| line.starts_with(start))
        })
        .collect();
    let expected: Vec<&str> = expected.trim().lines().collect();
    assert_eq!(lines, expected, "{source}");
}

#[test]
fn a_named_struct_return_becomes_a_literal_one() {
    // The new call keeps the location and the attributes; `tail`, `fastcc`
    // and the other metadata go. Several types share one declaration.
    assert_prints(
        r#"%s = type { i32, i1 }
declare %s @llvm.uadd.with.overflow.i32(i32, i32)
declare void @use(%s)
define i32 @f(i32 %a) !dbg !5 {
  %r = tail call fastcc %s @llvm.uadd.with.overflow.i32(i32 %a, i32 noundef 1) nounwind, !dbg !8, !foo !0
  %name = call %s @llvm.uadd.with.overflow.i32(i32 %a, i32 3), !dbg !8
    #dbg_value(i32 %a, !9, !DIExpression(), !8)
  %last = call %s @llvm.uadd.with.overflow.i32(i32 %a, i32 4)
  call void @use(%s %r)
  call void @use(%s %name)
  %e = extractvalue %s %last, 0
  ret i32 %e
}
!llvm.dbg.cu = !{!1}
!llvm.module.flags = !{!3}
!0 = !{}
!1 = distinct !DICompileUnit(language: DW_LANG_C99, file: !2, emissionKind: FullDebug)
!2 = !DIFile(filename: "a.c", directory: "/")
!3 = !{i32 2, !"Debug Info Version", i32 3}
!4 = !DISubroutineType(types: !0)
!5 = distinct !DISubprogram(name: "f", scope: !2, file: !2, line: 1, type: !4, unit: !1, spFlags: DISPFlagDefinition)
!8 = !DILocation(line: 1, scope: !5)
!9 = !DILocalVariable(name: "x", scope: !5, file: !2, line: 1, type: !10)
!10 = !DIBasicType(name: "int", size: 32, encoding: DW_ATE_signed)
"#,
        r"%s = type { i32, i1 }
declare void @use(%s)
define i32 @f(i32 %a) !dbg !3 {
  %1 = call { i32, i1 } @llvm.uadd.with.overflow.i32(i32 %a, i32 noundef 1) #1, !dbg !6
  %2 = extractvalue { i32, i1 } %1, 0, !dbg !6
  %3 = insertvalue %s poison, i32 %2, 0, !dbg !6
  %4 = extractvalue { i32, i1 } %1, 1, !dbg !6
  %5 = insertvalue %s %3, i1 %4, 1, !dbg !6
  %6 = call { i32, i1 } @llvm.uadd.with.overflow.i32(i32 %a, i32 3), !dbg !6
  %7 = extractvalue { i32, i1 } %6, 0, !dbg !6
  %8 = insertvalue %s poison, i32 %7, 0, !dbg !6
  %9 = extractvalue { i32, i1 } %6, 1, !dbg !6
  %10 = insertvalue %s %8, i1 %9, 1, !dbg !6
    #dbg_value(i32 %a, !7, !DIExpression(), !6)
  %11 = call { i32, i1 } @llvm.uadd.with.overflow.i32(i32 %a, i32 4)
  %12 = extractvalue { i32, i1 } %11, 0
  %13 = insertvalue %s poison, i32 %12, 0
  %14 = extractvalue { i32, i1 } %11, 1
  %15 = insertvalue %s %13, i1 %14, 1
  call void @use(%s %5)
  call void @use(%s %10)
  %e = extractvalue %s %15, 0
  ret i32 %e
}
declare { i32, i1 } @llvm.uadd.with.overflow.i32(i32, i32) #0
",
    );
    assert_prints(
        r"%s = type { i32, i1 }
%t = type <{ i32, i1 }>
define %s @f(i32 %a) {
  %x = call %s @llvm.sadd.with.overflow(i32 %a, i32 1)
  %y = call { i32, i1 } @llvm.sadd.with.overflow(i32 %a, i32 2)
  %z = call %t @llvm.sadd.with.overflow.i32(i32 %a, i32 3)
  ret %s %x
}
",
        r"%s = type { i32, i1 }
%t = type <{ i32, i1 }>
define %s @f(i32 %a) {
  %1 = call { i32, i1 } @llvm.sadd.with.overflow.i32(i32 %a, i32 1)
  %2 = extractvalue { i32, i1 } %1, 0
  %3 = insertvalue %s poison, i32 %2, 0
  %4 = extractvalue { i32, i1 } %1, 1
  %5 = insertvalue %s %3, i1 %4, 1
  %y = call { i32, i1 } @llvm.sadd.with.overflow.i32(i32 %a, i32 2)
  %6 = call { i32, i1 } @llvm.sadd.with.overflow.i32(i32 %a, i32 3)
  %7 = extractvalue { i32, i1 } %6, 0
  %8 = insertvalue %t poison, i32 %7, 0
  %9 = extractvalue { i32, i1 } %6, 1
  %10 = insertvalue %t %8, i1 %9, 1
  ret %s %5
}
declare { i32, i1 } @llvm.sadd.with.overflow.i32(i32, i32) #0
",
    );
    assert_prints(
        r"%s = type { i32, i1 }
declare { i32, i1 } @llvm.uadd.with.overflow.i32(i32, i32)
declare %s @llvm.uadd.with.overflow.foo(i32, i32)
define void @f(i32 %a) {
  %x = call { i32, i1 } @llvm.uadd.with.overflow.i32(i32 %a, i32 1)
  %y = call %s @llvm.uadd.with.overflow.foo(i32 %a, i32 2)
  ret void
}
",
        r"%s = type { i32, i1 }
declare { i32, i1 } @llvm.uadd.with.overflow.i32(i32, i32) #0
define void @f(i32 %a) {
  %x = call { i32, i1 } @llvm.uadd.with.overflow.i32(i32 %a, i32 1)
  %1 = call { i32, i1 } @llvm.uadd.with.overflow.i32(i32 %a, i32 2)
  %2 = extractvalue { i32, i1 } %1, 0
  %3 = insertvalue %s poison, i32 %2, 0
  %4 = extractvalue { i32, i1 } %1, 1
  %5 = insertvalue %s %3, i1 %4, 1
  ret void
}
",
    );
}

#[test]
fn one_undeclared_name_has_old_and_new_calls() {
    // Each type gets a declaration, and each old one its upgrade.
    assert_prints(
        r"define void @f(ptr %p, <8 x i32> %v, <4 x i32> %w) {
  call void @llvm.masked.store.v8i32.p0(<8 x i32> %v, ptr %p, <8 x i1> splat (i1 true))
  call void @llvm.masked.store.v8i32.p0(<4 x i32> %w, ptr %p, i32 4, <4 x i1> splat (i1 true))
  call void @llvm.memcpy.p0i8.p0i8.i64(ptr %p, ptr %p, i64 8, i32 4, i1 false)
  call void @llvm.memcpy.p0i8.p0i8.i64(ptr %p, ptr %p, i32 8, i1 false)
  %o = call i64 @llvm.objectsize.i64.p0i8(ptr %p, i1 false, i1 false)
  %q = call i32 @llvm.objectsize.i64.p0i8(ptr %p, i1 false, i1 false, i1 false)
  ret void
}
",
        r"define void @f(ptr %p, <8 x i32> %v, <4 x i32> %w) {
  call void @llvm.masked.store.v8i32.p0(<8 x i32> %v, ptr %p, <8 x i1> splat (i1 true))
  call void @llvm.masked.store.v4i32.p0(<4 x i32> %w, ptr align 4 %p, <4 x i1> splat (i1 true))
  call void @llvm.memcpy.p0.p0.i64(ptr align 4 %p, ptr align 4 %p, i64 8, i1 false)
  call void @llvm.memcpy.p0.p0.i32(ptr %p, ptr %p, i32 8, i1 false)
  %o = call i64 @llvm.objectsize.i64.p0(ptr %p, i1 false, i1 false, i1 false)
  %q = call i32 @llvm.objectsize.i32.p0(ptr %p, i1 false, i1 false, i1 false)
  ret void
}
declare void @llvm.masked.store.v4i32.p0(<4 x i32>, ptr captures(none), <4 x i1>) #0
declare void @llvm.masked.store.v8i32.p0(<8 x i32>, ptr captures(none), <8 x i1>) #0
declare void @llvm.memcpy.p0.p0.i32(ptr noalias writeonly captures(none), ptr noalias readonly captures(none), i32, i1 immarg) #1
declare void @llvm.memcpy.p0.p0.i64(ptr noalias writeonly captures(none), ptr noalias readonly captures(none), i64, i1 immarg) #1
declare i32 @llvm.objectsize.i32.p0(ptr, i1 immarg, i1 immarg, i1 immarg) #2
declare i64 @llvm.objectsize.i64.p0(ptr, i1 immarg, i1 immarg, i1 immarg) #2
",
    );
}

#[test]
fn a_declaration_of_another_type_gives_up_its_name() {
    assert_prints(
        r"declare i32 @llvm.umax.i64(i32, i32)
define void @f(i64 %b, i32 %a) {
  %x = call i64 @llvm.umax(i64 %b, i64 1)
  %y = call i32 @llvm.umax.i64(i32 %a, i32 1)
  ret void
}
",
        r"define void @f(i64 %b, i32 %a) {
  %x = call i64 @llvm.umax.i64(i64 %b, i64 1)
  %y = call i32 @llvm.umax.i32(i32 %a, i32 1)
  ret void
}
declare i64 @llvm.umax.i64(i64, i64) #0
declare i32 @llvm.umax.i32(i32, i32) #0
",
    );
}

#[test]
fn replaced_old_declarations_follow_the_order_of_the_old_ones() {
    assert_prints(
        r"declare i64 @llvm.cttz.i64(i64)
declare i64 @llvm.objectsize.i64.p0i8(ptr, i1, i1)
define void @f(i64 %a, ptr %p) {
  %x = call i64 @llvm.cttz.i64(i64 %a)
  %y = call i64 @llvm.objectsize.i64.p0i8(ptr %p, i1 false, i1 false)
  ret void
}
",
        r"define void @f(i64 %a, ptr %p) {
  %x = call i64 @llvm.cttz.i64(i64 %a, i1 false)
  %y = call i64 @llvm.objectsize.i64.p0(ptr %p, i1 false, i1 false, i1 false)
  ret void
}
declare i64 @llvm.cttz.i64(i64, i1 immarg) #0
declare i64 @llvm.objectsize.i64.p0(ptr, i1 immarg, i1 immarg, i1 immarg) #0
",
    );
    assert_prints(
        r"declare void @llvm.lifetime.start(i64, ptr)
declare i32 @llvm.umax.foo(i32, i32)
declare void @llvm.memcpy.p0i8.p0i8.i64(ptr, ptr, i64, i32, i1)
declare i64 @llvm.objectsize.i64.p0i8(ptr, i1, i1)
declare <4 x i32> @llvm.masked.load.v4i32(ptr, i32, <4 x i1>, <4 x i32>)
declare i64 @llvm.ctlz.i64(i64)
declare <2 x i32> @llvm.experimental.vector.extract.v2i32.v4i32(<4 x i32>, i64)
declare void @g()
define void @f(ptr %p, <4 x i32> %v) {
  call void @llvm.lifetime.start(i64 8, ptr %p)
  %x = call i32 @llvm.umax.foo(i32 1, i32 2)
  call void @llvm.memcpy.p0i8.p0i8.i64(ptr %p, ptr %p, i64 8, i32 4, i1 false)
  %o = call i64 @llvm.objectsize.i64.p0i8(ptr %p, i1 false, i1 false)
  %m = call <4 x i32> @llvm.masked.load.v4i32(ptr %p, i32 4, <4 x i1> splat (i1 true), <4 x i32> poison)
  %c = call i64 @llvm.ctlz.i64(i64 5)
  %e = call <2 x i32> @llvm.experimental.vector.extract.v2i32.v4i32(<4 x i32> %v, i64 0)
  ret void
}
",
        r"declare void @g()
define void @f(ptr %p, <4 x i32> %v) {
  %x = call i32 @llvm.umax.i32(i32 1, i32 2)
  call void @llvm.memcpy.p0.p0.i64(ptr align 4 %p, ptr align 4 %p, i64 8, i1 false)
  %o = call i64 @llvm.objectsize.i64.p0(ptr %p, i1 false, i1 false, i1 false)
  %m = call <4 x i32> @llvm.masked.load.v4i32.p0(ptr align 4 %p, <4 x i1> splat (i1 true), <4 x i32> poison)
  %c = call i64 @llvm.ctlz.i64(i64 5, i1 false)
  %e = call <2 x i32> @llvm.vector.extract.v2i32.v4i32(<4 x i32> %v, i64 0)
  ret void
}
declare void @llvm.lifetime.start.p0(ptr captures(none)) #0
declare i32 @llvm.umax.i32(i32, i32) #1
declare void @llvm.memcpy.p0.p0.i64(ptr noalias writeonly captures(none), ptr noalias readonly captures(none), i64, i1 immarg) #0
declare i64 @llvm.objectsize.i64.p0(ptr, i1 immarg, i1 immarg, i1 immarg) #2
declare <4 x i32> @llvm.masked.load.v4i32.p0(ptr captures(none), <4 x i1>, <4 x i32>) #3
declare i64 @llvm.ctlz.i64(i64, i1 immarg) #2
declare <2 x i32> @llvm.vector.extract.v2i32.v4i32(<4 x i32>, i64 immarg) #2
",
    );
}

#[test]
fn a_masked_declaration_with_an_alignment_gets_the_name_of_its_types() {
    // UpgradeIntrinsicFunction reads no more of the name than which intrinsic
    // it is, and of the types only the value and the pointer.
    for name in [
        "v4f32",
        "v4f32.p0",
        "v4f32.p0.renamed",
        "v4f32.renamed",
        "v8i8.p3",
    ] {
        for (align, passthru) in [("i32", "<4 x float>"), ("i16", "<4 x i32>")] {
            assert_prints(
                &format!(
                    "declare <4 x float> @llvm.masked.load.{name}(ptr, {align}, <4 x i1>, {passthru})\n"
                ),
                "declare <4 x float> @llvm.masked.load.v4f32.p0(ptr captures(none), <4 x i1>, <4 x float>) #0",
            );
        }
    }
    assert_prints(
        "declare void @llvm.masked.scatter.v4f32.old(<4 x float>, <4 x ptr addrspace(1)>, i32, <4 x i1>)\n",
        "declare void @llvm.masked.scatter.v4f32.v4p1(<4 x float>, <4 x ptr addrspace(1)>, <4 x i1>) #0",
    );
}

#[test]
fn masked_calls_with_and_without_an_alignment_get_one_declaration() {
    // None is declared, both ways around.
    let old =
        "call <4 x i32> @llvm.masked.load.v4i32.p0(ptr %p, i32 8, <4 x i1> %m, <4 x i32> poison)";
    let new = "call <4 x i32> @llvm.masked.load.v4i32.p0(ptr %p, <4 x i1> %m, <4 x i32> poison)";
    let upgraded = new.replace("ptr %p", "ptr align 8 %p");
    for (first, second, upgrades) in [(old, new, [&*upgraded, new]), (new, old, [new, &*upgraded])]
    {
        assert_prints(
            &format!(
                "define void @f(ptr %p, <4 x i1> %m) {{\n  %a = {first}\n  %b = {second}\n  ret void\n}}\n"
            ),
            &format!(
                "define void @f(ptr %p, <4 x i1> %m) {{\n  %a = {}\n  %b = {}\n  ret void\n}}\n\
                 declare <4 x i32> @llvm.masked.load.v4i32.p0(ptr captures(none), <4 x i1>, <4 x i32>) #0",
                upgrades[0], upgrades[1]
            ),
        );
    }
    // One name is declared and the other is not.
    assert_prints(
        r"define void @f(<4 x i1> %m, <4 x ptr> %q) {
  %a = call <4 x i32> @llvm.masked.gather.v4i32.v4p0(<4 x ptr> %q, i32 8, <4 x i1> %m, <4 x i32> poison)
  %b = call <4 x i32> @llvm.masked.gather.v4i32(<4 x ptr> %q, i32 4, <4 x i1> %m, <4 x i32> poison)
  ret void
}
declare <4 x i32> @llvm.masked.gather.v4i32(<4 x ptr>, i32, <4 x i1>, <4 x i32>)
",
        r"define void @f(<4 x i1> %m, <4 x ptr> %q) {
  %a = call <4 x i32> @llvm.masked.gather.v4i32.v4p0(<4 x ptr> align 8 %q, <4 x i1> %m, <4 x i32> poison)
  %b = call <4 x i32> @llvm.masked.gather.v4i32.v4p0(<4 x ptr> align 4 %q, <4 x i1> %m, <4 x i32> poison)
  ret void
}
declare <4 x i32> @llvm.masked.gather.v4i32.v4p0(<4 x ptr>, <4 x i1>, <4 x i32>) #0
",
    );
}

#[test]
fn a_masked_declaration_takes_its_name_from_one_of_another_type() {
    let source = r"declare <4 x i32> @llvm.masked.load.v4i32(ptr, i32, <4 x i1>, <4 x i32>)
declare <4 x i32> @llvm.masked.load.v4i32.p0(ptr, i32)
";
    let printed = print_module(&parse_module(source).expect("parses"));
    for line in [
        "declare <4 x i32> @llvm.masked.load.v4i32.p0.invalid(ptr, i32)",
        "@llvm.masked.load.v4i32.p0(ptr captures(none), <4 x i1>, <4 x i32>)",
    ] {
        assert!(printed.contains(line), "{printed}");
    }
}

#[test]
fn a_masked_declaration_that_matches_nothing_keeps_its_name() {
    let source = "declare <4 x float> @llvm.masked.load.v4f32(ptr, <4 x i1>, <8 x float>)\n";
    let module = parse_module(source).expect("parses");
    assert!(
        llvm_rust_ir::verify_module(&module).is_err()
            && print_module(&module).contains(source.trim())
    );
}

#[test]
fn a_renamed_declaration_keeps_only_its_calling_convention() {
    assert_prints(
        r#"$c = comdat any
declare hidden i32 @llvm.umax.foo(i32, i32) unnamed_addr section "x" comdat($c) align 8
declare extern_weak fastcc i32 @llvm.umin.foo(i32, i32) partition "p" gc "g"
define void @f() {
  %x = call i32 @llvm.umax.foo(i32 1, i32 2)
  %y = call fastcc i32 @llvm.umin.foo(i32 1, i32 2)
  ret void
}
"#,
        r"define void @f() {
  %x = call i32 @llvm.umax.i32(i32 1, i32 2)
  %y = call fastcc i32 @llvm.umin.i32(i32 1, i32 2)
  ret void
}
declare i32 @llvm.umax.i32(i32, i32) #0
declare fastcc i32 @llvm.umin.i32(i32, i32) #0
",
    );
}

#[test]
fn a_new_declaration_is_in_the_address_space_of_the_program() {
    assert_prints(
        r#"target datalayout = "P2"
define void @f() addrspace(2) {
  %x = call addrspace(0) i32 @llvm.umax(i32 1, i32 2)
  ret void
}
"#,
        r#"target datalayout = "P2"
define void @f() addrspace(2) {
  %x = call addrspace(2) i32 @llvm.umax.i32(i32 1, i32 2)
  ret void
}
declare i32 @llvm.umax.i32(i32, i32) addrspace(2) #0
"#,
    );
    assert_prints(
        r#"target datalayout = "P2"
declare i32 @llvm.umax.foo(i32, i32) addrspace(0)
define void @f() addrspace(2) {
  %x = call addrspace(0) i32 @llvm.umax.foo(i32 1, i32 2)
  ret void
}
"#,
        r#"target datalayout = "P2"
define void @f() addrspace(2) {
  %x = call addrspace(2) i32 @llvm.umax.i32(i32 1, i32 2)
  ret void
}
declare i32 @llvm.umax.i32(i32, i32) addrspace(2) #0
"#,
    );
}

#[test]
fn an_uncalled_nvvm_declaration_is_replaced_too() {
    assert_prints(
        r"declare i32 @llvm.nvvm.brev32(i32)
declare i32 @llvm.nvvm.max.i(i32, i32)
declare i32 @llvm.nvvm.popc.i(i32)
declare i32 @llvm.nvvm.clz.i(i32)
declare i64 @llvm.nvvm.min.ull(i64, i64)
declare ptr addrspace(3) @llvm.nvvm.mapa.shared.cluster(ptr addrspace(3), i32)
declare void @llvm.nvvm.cp.async.bulk.shared.cta.to.cluster(ptr addrspace(3), ptr addrspace(3), ptr addrspace(3), i32)
declare i64 @llvm.nvvm.brev64(i64)
declare i32 @llvm.nvvm.clz.ll(i64)
define i64 @f(i64 %a) {
  %b = call i64 @llvm.nvvm.brev64(i64 %a)
  ret i64 %b
}
",
        r"define i64 @f(i64 %a) {
  %b = call i64 @llvm.bitreverse.i64(i64 %a)
  ret i64 %b
}
declare i32 @llvm.bitreverse.i32(i32) #0
declare i32 @llvm.smax.i32(i32, i32) #0
declare i32 @llvm.ctpop.i32(i32) #0
declare i32 @llvm.ctlz.i32(i32, i1 immarg) #1
declare i64 @llvm.umin.i64(i64, i64) #0
declare ptr addrspace(7) @llvm.nvvm.mapa.shared.cluster(ptr addrspace(3) captures(none), i32) #1
declare void @llvm.nvvm.cp.async.bulk.shared.cta.to.cluster(ptr addrspace(7) writeonly, ptr addrspace(3), ptr addrspace(3) readonly, i32) #2
declare i64 @llvm.bitreverse.i64(i64) #0
",
    );
}

#[test]
fn invalid_lifetime_declarations_are_deleted_with_their_calls() {
    assert_prints(
        r"define void @f(ptr %p) {
  %a = alloca i32
  call void @llvm.lifetime.start.i64(i64 4)
  call void @llvm.lifetime.start.p0(i64 4, ptr %a)
  ret void
}
declare void @llvm.lifetime.start.i64(i64)
declare void @llvm.lifetime.end.i64(ptr)
declare void @llvm.lifetime.start.p0(i64, ptr)
",
        r"define void @f(ptr %p) {
  %a = alloca i32, align 4
  call void @llvm.lifetime.start.p0(ptr %a)
  ret void
}
declare void @llvm.lifetime.start.p0(ptr captures(none)) #0
",
    );
}

#[test]
fn names_with_unnamed_structs_get_a_number() {
    // The struct has no name to tell the types apart.
    assert_prints(
        r"%0 = type { i32 }
%1 = type { i64 }
define void @f(%0 %a, %1 %b) {
  %x = call %0 @llvm.ssa.copy(%0 %a)
  %y = call %1 @llvm.ssa.copy.foo(%1 %b)
  %z = call %1 @llvm.ssa.copy.s_s.3(%1 %b)
  ret void
}
declare %1 @llvm.ssa.copy.s_s.3(%1)
",
        r"%0 = type { i32 }
%1 = type { i64 }
define void @f(%0 %a, %1 %b) {
  %x = call %0 @llvm.ssa.copy.s_s.0(%0 %a)
  %y = call %1 @llvm.ssa.copy.s_s.1(%1 %b)
  %z = call %1 @llvm.ssa.copy.s_s.1(%1 %b)
  ret void
}
declare %0 @llvm.ssa.copy.s_s.0(%0 returned) #0
declare %1 @llvm.ssa.copy.s_s.1(%1 returned) #0
",
    );
    assert_prints(
        r"%0 = type { i64 }
%1 = type { i32 }
%2 = type { i8 }
declare %0 @llvm.ssa.copy.s_s.1(%0)
declare %1 @llvm.ssa.copy.s_s.0(%1)
declare %2 @llvm.ssa.copy.s_s.7(%2)
declare { %2 } @llvm.ssa.copy.sl_s_ss.7({ %2 })
",
        r"%0 = type { i64 }
%1 = type { i32 }
%2 = type { i8 }
declare %0 @llvm.ssa.copy.s_s.1(%0 returned) #0
declare %1 @llvm.ssa.copy.s_s.0(%1 returned) #0
declare %2 @llvm.ssa.copy.s_s.2(%2 returned) #0
declare { %2 } @llvm.ssa.copy.sl_s_ss.0({ %2 } returned) #0
",
    );
    assert_prints(
        r"%0 = type { i32 }
%1 = type { i64 }
%n = type { %1 }
@llvm.ssa.copy.sl_s_ss.0 = global i32 0
declare { %1 } @llvm.ssa.copy({ %1 })
declare %n @llvm.ssa.copy.nn(%n)
define void @f(%0 %a, %1 %b, { %0 } %c, { %1 } %d) {
  %x = call %0 @llvm.ssa.copy.s_s.1(%0 %a)
  %y = call %1 @llvm.ssa.copy.s_s.0(%1 %b)
  %w = call { %0 } @llvm.ssa.copy.zz({ %0 } %c)
  %v = call { %1 } @llvm.ssa.copy({ %1 } %d)
  ret void
}
",
        r"%0 = type { i32 }
%1 = type { i64 }
%n = type { %1 }
@llvm.ssa.copy.sl_s_ss.0 = global i32 0
define void @f(%0 %a, %1 %b, { %0 } %c, { %1 } %d) {
  %x = call %0 @llvm.ssa.copy.s_s.1(%0 %a)
  %y = call %1 @llvm.ssa.copy.s_s.0(%1 %b)
  %w = call { %0 } @llvm.ssa.copy.sl_s_ss.1({ %0 } %c)
  %v = call { %1 } @llvm.ssa.copy.sl_s_ss.2({ %1 } %d)
  ret void
}
declare %1 @llvm.ssa.copy.s_s.0(%1 returned) #0
declare %0 @llvm.ssa.copy.s_s.1(%0 returned) #0
declare { %0 } @llvm.ssa.copy.sl_s_ss.1({ %0 } returned) #0
declare { %1 } @llvm.ssa.copy.sl_s_ss.2({ %1 } returned) #0
declare %n @llvm.ssa.copy.s_ns(%n returned) #0
",
    );
}

#[test]
fn byte_types_are_not_integers_in_names() {
    assert_prints(
        r"declare b8 @llvm.ssa.copy.b8(b8 returned)
declare i8 @llvm.ssa.copy.i8(i8 returned)
define void @f(b8 %a, i8 %b, ptr %p) {
  %x = call b8 @llvm.ssa.copy.b8(b8 %a)
  %y = call i8 @llvm.ssa.copy.i8(i8 %b)
  %z = call <4 x b8> @llvm.masked.load(ptr %p, <4 x i1> splat (i1 true), <4 x b8> poison)
  %w = call <4 x i8> @llvm.masked.load(ptr %p, <4 x i1> splat (i1 true), <4 x i8> poison)
  ret void
}
",
        r"declare b8 @llvm.ssa.copy.b8(b8 returned) #0
declare i8 @llvm.ssa.copy.i8(i8 returned) #0
define void @f(b8 %a, i8 %b, ptr %p) {
  %x = call b8 @llvm.ssa.copy.b8(b8 %a)
  %y = call i8 @llvm.ssa.copy.i8(i8 %b)
  %z = call <4 x b8> @llvm.masked.load.v4b8.p0(ptr %p, <4 x i1> splat (i1 true), <4 x b8> poison)
  %w = call <4 x i8> @llvm.masked.load.v4i8.p0(ptr %p, <4 x i1> splat (i1 true), <4 x i8> poison)
  ret void
}
declare <4 x i8> @llvm.masked.load.v4i8.p0(ptr captures(none), <4 x i1>, <4 x i8>) #1
declare <4 x b8> @llvm.masked.load.v4b8.p0(ptr captures(none), <4 x i1>, <4 x b8>) #1
",
    );
}

#[test]
fn the_verifier_reports_intrinsics_in_function_order() {
    // C++ checks a declaration when it gets to it, so the wrong signature
    // comes before the error of the next function.
    let errors = |source: &str| -> Vec<String> {
        verify_module(&parse_module(source).expect(source))
            .expect_err(source)
            .into_iter()
            .map(|error| error.message.clone())
            .collect()
    };
    assert_eq!(
        errors(
            "declare i32 @llvm.umax.i32(i32)\n\
             define void @f(i32 nonnull %a) {\n  ret void\n}\n"
        ),
        [
            "intrinsic has incorrect number of args. Expected 2, but got 1",
            "Attribute 'nonnull' applied to incompatible type!",
        ]
    );
    assert_eq!(
        errors("define i32 @llvm.umax.i32(i32 %a, i32 %b) {\n  ret i32 %a\n}\n"),
        ["llvm intrinsics cannot be defined!"]
    );
}

#[test]
fn old_nvvm_forms_without_an_upgrade_are_accepted() {
    for declaration in [
        "declare float @llvm.nvvm.fma.rz.f(float, float, float)",
        "declare float @llvm.nvvm.fma.rp.ftz.sat.f(float, float, float)",
        "declare void @llvm.nvvm.mbarrier.init(ptr, i32)",
        "declare void @llvm.dbg.declare(metadata, metadata)",
    ] {
        assemble(&format!("{declaration}\n"));
    }
}

#[test]
fn new_declarations_follow_the_text_not_the_first_reference() {
    // A branch or a call can name a block or a function before its place in
    // the text, and that must not change the order or the numbers.
    assert_prints(
        r"define void @f(i32 %n, i64 %m) {
entry:
  br label %cond
cond:
  %c = icmp eq i32 %n, 0
  br i1 %c, label %body, label %end
body:
  %a = call i32 @llvm.smax(i32 %n, i32 2)
  br label %inc
inc:
  %b = call i8 @llvm.smax(i8 1, i8 2)
  br label %cond
end:
  %d = call i64 @llvm.smax(i64 %m, i64 2)
  ret void
}
",
        r"define void @f(i32 %n, i64 %m) {
entry:
  br label %cond
cond:                                             ; preds = %inc, %entry
  %c = icmp eq i32 %n, 0
  br i1 %c, label %body, label %end
body:                                             ; preds = %cond
  %a = call i32 @llvm.smax.i32(i32 %n, i32 2)
  br label %inc
inc:                                              ; preds = %body
  %b = call i8 @llvm.smax.i8(i8 1, i8 2)
  br label %cond
end:                                              ; preds = %cond
  %d = call i64 @llvm.smax.i64(i64 %m, i64 2)
  ret void
}
declare i64 @llvm.smax.i64(i64, i64) #0
declare i8 @llvm.smax.i8(i8, i8) #0
declare i32 @llvm.smax.i32(i32, i32) #0
",
    );
    assert_prints(
        r"define void @f(i1 %c) {
  call void @h()
  call void @g()
  %a = call i32 @llvm.smax(i32 1, i32 2)
  ret void
}
define void @g() {
  %b = call i64 @llvm.smax(i64 1, i64 2)
  ret void
}
define void @h() {
  %b = call i8 @llvm.smax(i8 1, i8 2)
  ret void
}
",
        r"define void @f(i1 %c) {
  call void @h()
  call void @g()
  %a = call i32 @llvm.smax.i32(i32 1, i32 2)
  ret void
}
define void @g() {
  %b = call i64 @llvm.smax.i64(i64 1, i64 2)
  ret void
}
define void @h() {
  %b = call i8 @llvm.smax.i8(i8 1, i8 2)
  ret void
}
declare i8 @llvm.smax.i8(i8, i8) #0
declare i64 @llvm.smax.i64(i64, i64) #0
declare i32 @llvm.smax.i32(i32, i32) #0
",
    );
    assert_prints(
        r"%0 = type { i32 }
%1 = type { i64 }
%2 = type { i8 }
define void @f(i1 %c) {
  call void @h()
  call void @g()
  %a = call %0 @llvm.ssa.copy(%0 zeroinitializer)
  ret void
}
define void @g() {
  br i1 true, label %y, label %x
x:
  %b = call %1 @llvm.ssa.copy(%1 zeroinitializer)
  ret void
y:
  %b2 = call { %1 } @llvm.ssa.copy({ %1 } zeroinitializer)
  %b3 = call { %0 } @llvm.ssa.copy({ %0 } zeroinitializer)
  ret void
}
define void @h() {
  %b = call %2 @llvm.ssa.copy(%2 zeroinitializer)
  ret void
}
",
        r"%0 = type { i32 }
%1 = type { i64 }
%2 = type { i8 }
define void @f(i1 %c) {
  call void @h()
  call void @g()
  %a = call %0 @llvm.ssa.copy.s_s.2(%0 zeroinitializer)
  ret void
}
define void @g() {
  br i1 true, label %y, label %x
x:                                                ; preds = %0
  %b = call %1 @llvm.ssa.copy.s_s.1(%1 zeroinitializer)
  ret void
y:                                                ; preds = %0
  %b2 = call { %1 } @llvm.ssa.copy.sl_s_ss.1({ %1 } zeroinitializer)
  %b3 = call { %0 } @llvm.ssa.copy.sl_s_ss.0({ %0 } zeroinitializer)
  ret void
}
define void @h() {
  %b = call %2 @llvm.ssa.copy.s_s.0(%2 zeroinitializer)
  ret void
}
declare %2 @llvm.ssa.copy.s_s.0(%2 returned) #0
declare { %0 } @llvm.ssa.copy.sl_s_ss.0({ %0 } returned) #0
declare { %1 } @llvm.ssa.copy.sl_s_ss.1({ %1 } returned) #0
declare %1 @llvm.ssa.copy.s_s.1(%1 returned) #0
declare %0 @llvm.ssa.copy.s_s.2(%0 returned) #0
",
    );
}

#[test]
fn calls_before_the_declaration_come_oldest_first() {
    // The declaration takes these uses from a forward reference, one by one.
    assert_prints(
        r"define <4 x i32> @f(<4 x i32> %a) {
  %1 = call <4 x i32> @llvm.experimental.vector.splice.v4i32(<4 x i32> %a, <4 x i32> %a, i32 1)
  %2 = call <4 x i32> @llvm.experimental.vector.splice.v4i32(<4 x i32> %a, <4 x i32> %a, i32 -1)
  ret <4 x i32> %2
}
declare <4 x i32> @llvm.experimental.vector.splice.v4i32(<4 x i32>, <4 x i32>, i32)
",
        r"define <4 x i32> @f(<4 x i32> %a) {
  %1 = call <4 x i32> @llvm.vector.splice.left.v4i32(<4 x i32> %a, <4 x i32> %a, i32 1)
  %2 = call <4 x i32> @llvm.vector.splice.right.v4i32(<4 x i32> %a, <4 x i32> %a, i32 1)
  ret <4 x i32> %2
}
declare <4 x i32> @llvm.vector.splice.left.v4i32(<4 x i32>, <4 x i32>, i32) #0
declare <4 x i32> @llvm.vector.splice.right.v4i32(<4 x i32>, <4 x i32>, i32) #0
",
    );
}

#[test]
fn an_undeclared_call_makes_the_declaration_first() {
    assert_prints(
        r#"%S = type { i32, i1 }
define %S @f(i32 %x) {
  %r = tail call %S @llvm.sadd.with.overflow.i32(i32 %x, i32 1) #0, !foo !0
  %q = call %S @llvm.sadd.with.overflow(i32 %x, i32 1)
  %z = call <{ i32, i1 }> @llvm.uadd.with.overflow(i32 %x, i32 1)
  ret %S %r
}
define %S @g(i32 %x) {
  %1 = call %S @llvm.sadd.with.overflow.i32(i32 %x, i32 1)
  %2 = call %S @llvm.sadd.with.overflow.i32(i32 %x, i32 2)
  ret %S %2
}
define void @h(i32 %x) {
  call %S @llvm.sadd.with.overflow.i32(i32 %x, i32 1) [ "foo"(i32 1) ]
  ret void
}
declare %S @llvm.sadd.with.overflow.i32(i32, i32)
attributes #0 = { nounwind }
!0 = !{}
"#,
        r"%S = type { i32, i1 }
define %S @f(i32 %x) {
  %1 = call { i32, i1 } @llvm.sadd.with.overflow.i32(i32 %x, i32 1) #1
  %2 = extractvalue { i32, i1 } %1, 0
  %3 = insertvalue %S poison, i32 %2, 0
  %4 = extractvalue { i32, i1 } %1, 1
  %5 = insertvalue %S %3, i1 %4, 1
  %6 = call { i32, i1 } @llvm.sadd.with.overflow.i32(i32 %x, i32 1)
  %7 = extractvalue { i32, i1 } %6, 0
  %8 = insertvalue %S poison, i32 %7, 0
  %9 = extractvalue { i32, i1 } %6, 1
  %10 = insertvalue %S %8, i1 %9, 1
  %11 = call { i32, i1 } @llvm.uadd.with.overflow.i32(i32 %x, i32 1)
  %12 = extractvalue { i32, i1 } %11, 0
  %13 = insertvalue <{ i32, i1 }> poison, i32 %12, 0
  %14 = extractvalue { i32, i1 } %11, 1
  %15 = insertvalue <{ i32, i1 }> %13, i1 %14, 1
  ret %S %5
}
define %S @g(i32 %x) {
  %1 = call { i32, i1 } @llvm.sadd.with.overflow.i32(i32 %x, i32 1)
  %2 = extractvalue { i32, i1 } %1, 0
  %3 = insertvalue %S poison, i32 %2, 0
  %4 = extractvalue { i32, i1 } %1, 1
  %5 = insertvalue %S %3, i1 %4, 1
  %6 = call { i32, i1 } @llvm.sadd.with.overflow.i32(i32 %x, i32 2)
  %7 = extractvalue { i32, i1 } %6, 0
  %8 = insertvalue %S poison, i32 %7, 0
  %9 = extractvalue { i32, i1 } %6, 1
  %10 = insertvalue %S %8, i1 %9, 1
  ret %S %10
}
define void @h(i32 %x) {
  %1 = call { i32, i1 } @llvm.sadd.with.overflow.i32(i32 %x, i32 1)
  %2 = extractvalue { i32, i1 } %1, 0
  %3 = insertvalue %S poison, i32 %2, 0
  %4 = extractvalue { i32, i1 } %1, 1
  %5 = insertvalue %S %3, i1 %4, 1
  ret void
}
declare { i32, i1 } @llvm.sadd.with.overflow.i32(i32, i32) #0
declare { i32, i1 } @llvm.uadd.with.overflow.i32(i32, i32) #0
",
    );
}

#[test]
fn an_upgraded_struct_return_is_a_new_declaration() {
    // It keeps the linkage and the address space.
    assert_prints(
        r#"%S = type { i32, i1 }
declare external fastcc %S @llvm.sadd.with.overflow.i32(i32 zeroext, i32) addrspace(2) section "foo"
define void @f(ptr %p) {
  %c = call fastcc addrspace(2) %S @llvm.sadd.with.overflow.i32(i32 zeroext 1, i32 2)
  ret void
}
"#,
        r"%S = type { i32, i1 }
define void @f(ptr %p) {
  %1 = call addrspace(2) { i32, i1 } @llvm.sadd.with.overflow.i32(i32 zeroext 1, i32 2)
  %2 = extractvalue { i32, i1 } %1, 0
  %3 = insertvalue %S poison, i32 %2, 0
  %4 = extractvalue { i32, i1 } %1, 1
  %5 = insertvalue %S %3, i1 %4, 1
  ret void
}
declare { i32, i1 } @llvm.sadd.with.overflow.i32(i32, i32) addrspace(2) #0
",
    );
}

#[test]
fn a_name_without_its_number_gets_one() {
    assert_prints(
        r"%0 = type { i32, i64 }
declare %0 @llvm.ssa.copy.s_s(%0)
define void @f() {
  %a = call %0 @llvm.ssa.copy.s_s(%0 zeroinitializer)
  ret void
}
",
        r"%0 = type { i32, i64 }
define void @f() {
  %a = call %0 @llvm.ssa.copy.s_s.0(%0 zeroinitializer)
  ret void
}
declare %0 @llvm.ssa.copy.s_s.0(%0 returned) #0
",
    );
}

#[test]
fn unique_names_have_no_dot_on_nvptx() {
    assert_prints(
        r#"target triple = "nvptx64-nvidia-cuda"
@llvm.smax.i32 = global i32 0
@llvm.smax.i32.renamed = global i32 0
declare i32 @llvm.smax.foo(i32, i32)
define i32 @f() {
  %a = call i32 @llvm.smax.foo(i32 1, i32 2)
  ret i32 %a
}
"#,
        r#"target triple = "nvptx64-nvidia-cuda"
@llvm.smax.i32.renamed1 = global i32 0
@llvm.smax.i32.renamed = global i32 0
define i32 @f() {
  %a = call i32 @llvm.smax.i32(i32 1, i32 2)
  ret i32 %a
}
declare i32 @llvm.smax.i32(i32, i32) #0
"#,
    );
}

#[test]
fn an_uncalled_nvvm_declaration_gets_the_types_of_the_intrinsic() {
    assert_prints(
        r"declare void @llvm.nvvm.cp.async.bulk.global.to.shared.cta(ptr addrspace(3), i32, ptr addrspace(1), i64, i1, i1)
",
        r"declare void @llvm.nvvm.cp.async.bulk.global.to.shared.cta(ptr addrspace(3) writeonly, ptr addrspace(3), ptr addrspace(1) readonly, i32, i32, i32, i64, i1 immarg, i1 immarg, i32 immarg range(i32 0, 6)) #0
",
    );
}

#[test]
fn a_global_gives_up_the_name_of_an_undeclared_intrinsic() {
    // C++ fails an assertion here (divergence D-0026).
    let printed = print_module(&assemble(
        "@llvm.smax.i32 = global i32 0\n\
         define i32 @f() {\n  %a = call i32 @llvm.smax(i32 1, i32 2)\n  ret i32 %a\n}\n",
    ));
    assert!(printed.contains("@llvm.smax.i32.invalid = global i32 0"));
    assert_eq!(declared(&printed), ["llvm.smax.i32"]);
}

#[test]
fn calls_of_one_undeclared_struct_intrinsic_share_its_declaration() {
    // C++ declares `@llvm.x86.addcarry.64.1` for one of them, which is no
    // intrinsic (divergence D-0027).
    let printed = print_module(&assemble(
        "%S = type { i8, i64 }\n\
         define void @f() {\n\
         \x20 %a = call %S @llvm.x86.addcarry.64(i8 1, i64 1, i64 2)\n\
         \x20 %b = call %S @llvm.x86.addcarry.64(i8 1, i64 1, i64 2)\n\
         \x20 ret void\n}\n",
    ));
    assert_eq!(declared(&printed), ["llvm.x86.addcarry.64"]);
}

#[test]
fn a_literal_call_of_a_named_struct_intrinsic_stays() {
    // C++ crashes here (divergence D-0028).
    let printed = print_module(&assemble(
        "%S = type { i32, i1 }\n\
         declare %S @llvm.sadd.with.overflow.i32(i32, i32)\n\
         define void @f() {\n\
         \x20 %a = call { i32, i1 } @llvm.sadd.with.overflow.i32(i32 1, i32 2)\n\
         \x20 ret void\n}\n",
    ));
    assert!(printed.contains("%a = call { i32, i1 } @llvm.sadd.with.overflow.i32(i32 1, i32 2)"));
}

#[test]
fn a_replacement_has_the_types_of_the_new_intrinsic() {
    // The old declaration is wrong in a type that the new one does not take.
    for (old, new) in [
        ("declare void @llvm.flt.rounds()", "llvm.get.rounding"),
        (
            "declare ptr @llvm.var.annotation(ptr, ptr, ptr, i32)",
            "llvm.var.annotation.p0.p0",
        ),
        (
            "declare i32 @llvm.ptr.annotation.p0(ptr, ptr, ptr, i32)",
            "llvm.ptr.annotation.p0.p0",
        ),
        (
            "declare void @llvm.experimental.vector.reduce.add.v4i32(<4 x i32>)",
            "llvm.vector.reduce.add.v4i32",
        ),
        (
            "declare float @llvm.experimental.vector.reduce.v2.fmul.f32.v4f32(double, <4 x float>)",
            "llvm.vector.reduce.fmul.v4f32",
        ),
        (
            "declare i64 @llvm.objectsize.i64.p0(ptr, i1, i8)",
            "llvm.objectsize.i64.p0",
        ),
        (
            "declare i32 @llvm.memcpy.p0.p0.i64(ptr, ptr, i64, i32, i1)",
            "llvm.memcpy.p0.p0.i64",
        ),
        (
            "declare void @llvm.memset.p0.i64(ptr, i32, i64, i32, i1)",
            "llvm.memset.p0.i64",
        ),
        (
            "declare void @llvm.experimental.vector.insert.v4i32.v2i32(<4 x i32>, <2 x i32>, i64)",
            "llvm.vector.insert.v4i32.v2i32",
        ),
        (
            "declare i32 @llvm.experimental.vector.reverse.v4i32(<4 x i32>)",
            "llvm.vector.reverse.v4i32",
        ),
        (
            "declare i64 @llvm.x86.sse41.ptestc(<4 x float>, <4 x float>)",
            "llvm.x86.sse41.ptestc",
        ),
        (
            "declare i32 @llvm.arm.neon.vcnt.v8i8(<8 x i8>)",
            "llvm.ctpop.v8i8",
        ),
        (
            "declare <2 x i64> @llvm.experimental.vector.interleave2.v4i32(<2 x i32>, <2 x i32>)",
            "llvm.vector.interleave2.v2i64",
        ),
        (
            "declare i32 @llvm.experimental.vector.deinterleave2.v4i32(<4 x i32>)",
            "llvm.vector.deinterleave2.v4i32",
        ),
        (
            "declare <4 x i32> @llvm.experimental.stepvector.v4i32(i32)",
            "llvm.stepvector.v4i32",
        ),
        (
            "declare i32 @llvm.invariant.group.barrier(ptr)",
            "llvm.launder.invariant.group.p0",
        ),
        (
            "declare <4 x float> @llvm.aarch64.neon.addp.v4f32(<4 x float>, i32)",
            "llvm.aarch64.neon.faddp.v4f32",
        ),
        (
            "declare ptr @llvm.aarch64.thread.pointer(i32)",
            "llvm.thread.pointer.p0",
        ),
        (
            "declare i32 @llvm.amdgcn.alignbit(i32, i32, i8)",
            "llvm.fshr.i32",
        ),
        (
            "declare float @llvm.amdgcn.ldexp.f32(double, i32)",
            "llvm.ldexp.f32.i32",
        ),
        (
            "declare <4 x float> @llvm.wasm.fma.v4f32(<4 x float>, <4 x float>, i32)",
            "llvm.wasm.relaxed.madd.v4f32",
        ),
        (
            "declare <4 x i32> @llvm.wasm.laneselect.v4i32(<4 x i32>, <4 x i32>, i32)",
            "llvm.wasm.relaxed.laneselect.v4i32",
        ),
        (
            "declare <8 x i16> @llvm.wasm.dot.i8x16.i7x16.signed(<16 x i8>, i32)",
            "llvm.wasm.relaxed.dot.i8x16.i7x16.signed",
        ),
        ("declare void @llvm.coro.end(ptr, i8)", "llvm.coro.end"),
        (
            "declare i8 @llvm.experimental.vector.partial.reduce.add.v4i32.v16i32(<4 x i32>, <16 x i32>)",
            "llvm.vector.partial.reduce.add.v4i32.v16i32",
        ),
        (
            "declare <vscale x 4 x i32> @llvm.aarch64.sve.rev.nxv4i32(i32)",
            "llvm.vector.reverse.nxv4i32",
        ),
        (
            "declare ptr @llvm.arm.thread.pointer(i32)",
            "llvm.thread.pointer.p0",
        ),
        (
            "declare <2 x float> @llvm.aarch64.neon.bfdot.v2f32.v8i8(<2 x float>, <8 x i8>, i32)",
            "llvm.aarch64.neon.bfdot.v2f32.v4bf16",
        ),
        (
            "declare i32 @llvm.aarch64.neon.bfmmla.v4f32.v16i8(<4 x float>, <16 x i8>, <16 x i8>)",
            "llvm.aarch64.neon.bfmmla",
        ),
    ] {
        let printed = print_module(&assemble(&format!("{old}\n")));
        assert_eq!(declared(&printed), [new], "{old}");
    }
}

#[test]
fn a_renamed_intrinsic_is_not_a_replacement() {
    // C++ only renames these, which needs a valid type.
    for source in [
        "declare i32 @llvm.va_start(ptr)\n",
        "declare void @llvm.va_copy(ptr, i32)\n",
        "declare float @llvm.powi.f32(double, i32)\n",
        "declare i32 @llvm.annotation.i32(i32, ptr, i32, i32)\n",
        "declare i32 @llvm.annotation.i32(i32)\n",
        "declare ptr @llvm.ptr.annotation.p0(ptr)\n",
    ] {
        let module = parse_module(source).expect(source);
        assert!(verify_module(&module).is_err(), "{source}");
    }
}

#[test]
fn annotations_take_a_pointer_of_the_string_type() {
    assert_prints(
        r"declare ptr addrspace(1) @llvm.ptr.annotation.p1(ptr addrspace(1), ptr, ptr, i32)
declare void @llvm.var.annotation(ptr addrspace(5), ptr, ptr, i32)
define ptr addrspace(1) @f(ptr addrspace(1) %p, ptr addrspace(5) %q, ptr %s) {
  %a = call ptr addrspace(1) @llvm.ptr.annotation.p1(ptr addrspace(1) %p, ptr %s, ptr %s, i32 1)
  call void @llvm.var.annotation(ptr addrspace(5) %q, ptr %s, ptr %s, i32 1)
  ret ptr addrspace(1) %a
}
",
        r"define ptr addrspace(1) @f(ptr addrspace(1) %p, ptr addrspace(5) %q, ptr %s) {
  %a = call ptr addrspace(1) @llvm.ptr.annotation.p1.p0(ptr addrspace(1) %p, ptr %s, ptr %s, i32 1, ptr null)
  call void @llvm.var.annotation.p5.p0(ptr addrspace(5) %q, ptr %s, ptr %s, i32 1, ptr null)
  ret ptr addrspace(1) %a
}
declare ptr addrspace(1) @llvm.ptr.annotation.p1.p0(ptr addrspace(1), ptr, ptr, i32, ptr) #0
declare void @llvm.var.annotation.p5.p0(ptr addrspace(5), ptr, ptr, i32, ptr) #0
",
    );
}

#[test]
fn an_old_and_a_new_declaration_become_one() {
    assert_prints(
        r"declare <vscale x 4 x i32> @llvm.stepvector.nxv4i32()
declare <vscale x 4 x i32> @llvm.experimental.stepvector.nxv4i32()
declare ptr @llvm.launder.invariant.group.p0(ptr)
declare ptr @llvm.invariant.group.barrier(ptr)
declare <4 x i32> @llvm.vector.reverse.v4i32(<4 x i32>)
declare <4 x i32> @llvm.experimental.vector.reverse.v4i32(<4 x i32>)
declare <4 x i32> @llvm.vector.insert.v4i32.v2i32(<4 x i32>, <2 x i32>, i64)
declare <4 x i32> @llvm.experimental.vector.insert.v4i32.v2i32(<4 x i32>, <2 x i32>, i64)
declare void @llvm.memset.p0.i64(ptr, i8, i64, i1)
declare void @llvm.memset.p0i8.i64(ptr, i8, i64, i32, i1)
declare i32 @llvm.ctlz.i32(i32, i1)
declare void @llvm.va_start(ptr)
declare void @llvm.va_start.p0(ptr)
declare <4 x float> @llvm.aarch64.neon.faddp.v4f32(<4 x float>, <4 x float>)
declare <4 x float> @llvm.aarch64.neon.addp.v4f32(<4 x float>, <4 x float>)
define void @f(ptr %p, <4 x i32> %a, ...) {
  %1 = call <vscale x 4 x i32> @llvm.experimental.stepvector.nxv4i32()
  %2 = call ptr @llvm.invariant.group.barrier(ptr %p)
  %3 = call <4 x i32> @llvm.experimental.vector.reverse.v4i32(<4 x i32> %a)
  %4 = call <4 x i32> @llvm.experimental.vector.insert.v4i32.v2i32(<4 x i32> %a, <2 x i32> zeroinitializer, i64 0)
  call void @llvm.memset.p0i8.i64(ptr %p, i8 0, i64 8, i32 4, i1 false)
  call void @llvm.va_start(ptr %p)
  %5 = call <4 x float> @llvm.aarch64.neon.addp.v4f32(<4 x float> zeroinitializer, <4 x float> zeroinitializer)
  ret void
}
",
        r"declare <vscale x 4 x i32> @llvm.stepvector.nxv4i32() #0
declare ptr @llvm.launder.invariant.group.p0(ptr) #1
declare <4 x i32> @llvm.vector.reverse.v4i32(<4 x i32>) #2
declare <4 x i32> @llvm.vector.insert.v4i32.v2i32(<4 x i32>, <2 x i32>, i64 immarg) #2
declare void @llvm.memset.p0.i64(ptr writeonly captures(none), i8, i64, i1 immarg) #3
declare i32 @llvm.ctlz.i32(i32, i1 immarg) #2
declare void @llvm.va_start.p0(ptr) #4
declare <4 x float> @llvm.aarch64.neon.faddp.v4f32(<4 x float>, <4 x float>) #5
define void @f(ptr %p, <4 x i32> %a, ...) {
  %1 = call <vscale x 4 x i32> @llvm.stepvector.nxv4i32()
  %2 = call ptr @llvm.launder.invariant.group.p0(ptr %p)
  %3 = call <4 x i32> @llvm.vector.reverse.v4i32(<4 x i32> %a)
  %4 = call <4 x i32> @llvm.vector.insert.v4i32.v2i32(<4 x i32> %a, <2 x i32> zeroinitializer, i64 0)
  call void @llvm.memset.p0.i64(ptr align 4 %p, i8 0, i64 8, i1 false)
  call void @llvm.va_start.p0(ptr %p)
  %5 = call <4 x float> @llvm.aarch64.neon.faddp.v4f32(<4 x float> zeroinitializer, <4 x float> zeroinitializer)
  ret void
}
",
    );
}

#[test]
fn an_undeclared_intrinsic_that_is_upgraded_comes_last() {
    // C++ first declares `addp` under its own name. `laneselect` is no
    // intrinsic any more and is replaced at once.
    assert_prints(
        r"define void @f(<4 x float> %a, <4 x i32> %b) {
  %1 = call <4 x float> @llvm.aarch64.neon.addp.v4f32(<4 x float> %a, <4 x float> %a)
  %2 = call i32 @llvm.smax.i32(i32 1, i32 2)
  %3 = call <4 x i32> @llvm.wasm.laneselect.v4i32(<4 x i32> %b, <4 x i32> %b, <4 x i32> %b)
  ret void
}
declare void @llvm.va_end(ptr)
",
        r"define void @f(<4 x float> %a, <4 x i32> %b) {
  %1 = call <4 x float> @llvm.aarch64.neon.faddp.v4f32(<4 x float> %a, <4 x float> %a)
  %2 = call i32 @llvm.smax.i32(i32 1, i32 2)
  %3 = call <4 x i32> @llvm.wasm.relaxed.laneselect.v4i32(<4 x i32> %b, <4 x i32> %b, <4 x i32> %b)
  ret void
}
declare i32 @llvm.smax.i32(i32, i32) #0
declare <4 x i32> @llvm.wasm.relaxed.laneselect.v4i32(<4 x i32>, <4 x i32>, <4 x i32>) #1
declare void @llvm.va_end.p0(ptr) #2
declare <4 x float> @llvm.aarch64.neon.faddp.v4f32(<4 x float>, <4 x float>) #3
",
    );
}

#[test]
fn no_later_upgrade_sees_a_replaced_declaration() {
    assert_prints(
        r"declare <4 x i32> @llvm.wasm.laneselect.v4i32(<4 x i32>, <4 x i32>, <4 x i32>)
declare <4 x i32> @llvm.wasm.relaxed.laneselect.v4i32(<4 x i32>, <4 x i32>, <4 x i32>)
",
        r"declare <4 x i32> @llvm.wasm.relaxed.laneselect.v4i32(<4 x i32>, <4 x i32>, <4 x i32>) #0
",
    );
}

#[test]
fn a_global_gives_up_the_name_of_a_renamed_intrinsic() {
    assert_prints(
        r"@llvm.va_end.p0 = global i8 0
declare void @llvm.va_end(ptr)
",
        r"@llvm.va_end.p0.renamed = global i8 0
declare void @llvm.va_end.p0(ptr) #0
",
    );
}

#[test]
fn a_call_can_name_a_variable() {
    assert_prints(
        r"define i32 @f() {
  %a = call i32 @llvm.smax.i32(i32 1, i32 2)
  ret i32 %a
}
@llvm.smax.i32 = alias i32, ptr @g
@g = global i32 0
",
        r"@g = global i32 0
@llvm.smax.i32 = alias i32, ptr @g
define i32 @f() {
  %a = call i32 @llvm.smax.i32(i32 1, i32 2)
  ret i32 %a
}
",
    );
}

#[test]
fn annotation_strings_in_another_address_space_are_accepted() {
    // C++ fails an assertion here (divergence D-0029).
    let printed = print_module(&assemble(
        "declare void @llvm.var.annotation(ptr, ptr addrspace(4), ptr addrspace(4), i32)\n\
         define void @f(ptr %q) {\n\
         \x20 call void @llvm.var.annotation(ptr %q, ptr addrspace(4) null, ptr addrspace(4) null, i32 1)\n\
         \x20 ret void\n}\n",
    ));
    assert_eq!(declared(&printed), ["llvm.var.annotation.p0.p4"]);
}

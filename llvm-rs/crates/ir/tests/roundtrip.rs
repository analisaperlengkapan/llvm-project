use llvm_rust_ir::{
    DebugInfoUpgrade, InstKind, Metadata, Module, Operand, Type, TypeId, UseListTarget,
    canonicalize_data_layout, parse_module, parse_module_without_debug_info_upgrade, print_module,
    upgrade_bf16_intrinsics, validate_data_layout, verify_module,
};

fn roundtrip(source: &str) -> String {
    let module = parse_module(source)
        .unwrap_or_else(|error| panic!("parse failed: {}", error.render("test.ll", source)));
    if let Err(errors) = verify_module(&module) {
        panic!("verification failed: {errors:?}");
    }
    let printed = print_module(&module);
    let reparsed = parse_module(&printed)
        .unwrap_or_else(|error| panic!("reparse failed: {error}\n--- printed ---\n{printed}"));
    if let Err(errors) = verify_module(&reparsed) {
        panic!("re-verification failed: {errors:?}\n--- printed ---\n{printed}");
    }
    let printed_again = print_module(&reparsed);
    assert_eq!(printed, printed_again, "printer is not idempotent");
    printed
}

#[test]
fn verifier_rejects_callees_metadata_on_inline_asm_calls() {
    // llvm/test/Verifier/callees-inline-asm.ll (upstream 198656e89).
    let module = parse_module(
        r#"
define void @f() {
  call void asm sideeffect "", ""(), !callees !0
  call void @g(), !callees !0
  ret void
}
declare void @g()
!0 = !{ptr @g}
"#,
    )
    .expect("parse callees module");
    let errors = verify_module(&module).expect_err("inline asm call with !callees");
    assert_eq!(
        errors
            .iter()
            .map(|error| error.message.as_str())
            .collect::<Vec<_>>(),
        ["!callees metadata is not allowed on inline asm calls"]
    );
}

#[test]
fn verifier_rejects_nonpointer_call_callee() {
    let mut module = parse_module(
        r#"
define void @f() {
entry:
  call void @f()
  ret void
}
"#,
    )
    .expect("parse call module");
    let i32_ty = module.types.intern(Type::Int(32));
    let constant = module.const_int(i32_ty, 0);
    let mut rewrote = false;
    for function in module.functions.values_mut() {
        for instruction in function.insts.values_mut() {
            if let InstKind::Call { data, .. } = &mut instruction.kind {
                data.callee = Operand::constant(i32_ty, constant);
                rewrote = true;
            }
        }
    }
    assert!(rewrote, "expected a call instruction");
    let errors = verify_module(&module).expect_err("non-pointer call callee");
    assert!(
        errors
            .iter()
            .any(|error| error.message.contains("callee") && error.message.contains("pointer")),
        "{errors:?}"
    );
}

#[test]
fn verifier_rejects_nonpointer_invoke_callee() {
    let mut module = parse_module(
        r#"
declare i32 @may_throw()
declare i32 @__gxx_personality_v0(...)

define i32 @f() personality ptr @__gxx_personality_v0 {
entry:
  %r = invoke i32 @may_throw() to label %normal unwind label %lpad

normal:
  ret i32 %r

lpad:
  %lp = landingpad { ptr, i32 } cleanup catch ptr null filter [0 x ptr] zeroinitializer
  resume { ptr, i32 } %lp
}
"#,
    )
    .expect("parse invoke module");
    let i32_ty = module.types.intern(Type::Int(32));
    let constant = module.const_int(i32_ty, 0);
    let mut rewrote = false;
    for function in module.functions.values_mut() {
        for instruction in function.insts.values_mut() {
            if let InstKind::Invoke { data, .. } = &mut instruction.kind {
                data.callee = Operand::constant(i32_ty, constant);
                rewrote = true;
            }
        }
    }
    assert!(rewrote, "expected an invoke instruction");
    let errors = verify_module(&module).expect_err("non-pointer invoke callee");
    assert!(
        errors
            .iter()
            .any(|error| error.message.contains("callee") && error.message.contains("pointer")),
        "{errors:?}"
    );
}

#[test]
fn simple_add() {
    let source = r#"
define i32 @add(i32 %a, i32 %b) {
entry:
  %sum = add nsw i32 %a, %b
  ret i32 %sum
}
"#;
    let printed = roundtrip(source);
    assert!(printed.contains("define i32 @add(i32 %a, i32 %b)"));
    assert!(printed.contains("%sum = add nsw i32 %a, %b"));
}

#[test]
fn headers_types_and_globals() {
    let source = r#"
source_filename = "t.c"
target datalayout = "e-m:e-p270:32:32-p271:32:32-p272:64:64-i64:64-i128:128-f80:128-n8:16:32:64-S128"
target triple = "x86_64-unknown-linux-gnu"

%struct.pair = type { i32, i8 }

@g = global i32 0, align 4
@ext = external global i32
@s = private constant [4 x i8] c"abc\00", align 1
@pair = global %struct.pair zeroinitializer, align 8
"#;
    let printed = roundtrip(source);
    assert!(printed.contains("%struct.pair = type { i32, i8 }"));
    assert!(printed.contains("@g = global i32 0, align 4"));
    assert!(printed.contains("@ext = external global i32"));
    assert!(printed.contains("@s = private constant [4 x i8] c\"abc\\00\", align 1"));
    assert!(printed.contains("@pair = global %struct.pair zeroinitializer, align 8"));
}

#[test]
fn control_flow_and_calls() {
    let source = r#"
@s = private constant [4 x i8] c"abc\00", align 1
declare i32 @puts(ptr)

define i32 @f(i32 %n) {
entry:
  %p = alloca i32, align 4
  store i32 %n, ptr %p, align 4
  %v = load i32, ptr %p, align 4
  %cmp = icmp sgt i32 %v, 0
  br i1 %cmp, label %then, label %else

then:
  %r = call i32 @puts(ptr @s)
  br label %exit

else:
  %r2 = add i32 %v, 1
  br label %exit

exit:
  %phi = phi i32 [ %r, %then ], [ %r2, %else ]
  ret i32 %phi
}
"#;
    let printed = roundtrip(source);
    assert!(printed.contains("%p = alloca i32, align 4"));
    assert!(printed.contains("store i32 %n, ptr %p, align 4"));
    assert!(printed.contains("%r = call i32 @puts(ptr @s)"));
    assert!(printed.contains("%phi = phi i32 [ %r, %then ], [ %r2, %else ]"));
}

#[test]
fn inline_asm_and_callbr() {
    let source = r#"
define void @jump() {
entry:
  callbr void asm sideeffect "jmp ${0:l}", "!i"() to label %fallthrough [label %indirect]

fallthrough:
  ret void

indirect:
  ret void
}

define i32 @with_result(i32 %x) {
entry:
  %r = callbr i32 asm "add $0, $1", "=r,r,!i"(i32 %x) to label %fallthrough [label %indirect]

fallthrough:
  ret i32 %r

indirect:
  ret i32 0
}

define void @asm_call() {
entry:
  call void asm sideeffect "nop", ""()
  ret void
}
"#;
    let printed = roundtrip(source);
    assert!(
        printed.contains(
            "callbr void asm sideeffect \"jmp ${0:l}\", \"!i\"()\n          to label %fallthrough [label %indirect]"
        ),
        "{printed}"
    );
    assert!(
        printed.contains(
            "%r = callbr i32 asm \"add $0, $1\", \"=r,r,!i\"(i32 %x)\n          to label %fallthrough [label %indirect]"
        ),
        "{printed}"
    );
    assert!(
        printed.contains("call void asm sideeffect \"nop\", \"\"()"),
        "{printed}"
    );
}

#[test]
fn exception_handling_roundtrip() {
    let source = r#"
declare i32 @may_throw()
declare i32 @__gxx_personality_v0(...)

define i32 @f() personality ptr @__gxx_personality_v0 {
entry:
  %r = invoke i32 @may_throw() to label %normal unwind label %lpad

normal:
  ret i32 %r

lpad:
  %lp = landingpad { ptr, i32 } cleanup catch ptr null filter [0 x ptr] zeroinitializer
  resume { ptr, i32 } %lp
}
"#;
    let printed = roundtrip(source);
    assert!(
        printed.contains("personality ptr @__gxx_personality_v0"),
        "{printed}"
    );
    assert!(
        printed.contains(
            "%r = invoke i32 @may_throw()\n          to label %normal unwind label %lpad"
        ),
        "{printed}"
    );
    assert!(
        printed.contains(
            "landingpad { ptr, i32 }\n          cleanup\n          catch ptr null\n          filter [0 x ptr] zeroinitializer"
        ),
        "{printed}"
    );
    assert!(printed.contains("resume { ptr, i32 } %lp"), "{printed}");
}

#[test]
fn windows_exception_handling_roundtrip() {
    let source = r#"
declare void @may_throw()
declare i32 @__CxxFrameHandler3(...)
declare void @dtor(ptr)

define void @f() personality ptr @__CxxFrameHandler3 {
entry:
  invoke void @may_throw() to label %cont unwind label %dispatch

dispatch:
  %cs = catchswitch within none [label %catch1, label %catch2] unwind label %cleanup

catch1:
  %cp1 = catchpad within %cs [ptr null, i32 64, ptr null]
  catchret from %cp1 to label %cont

catch2:
  %cp2 = catchpad within %cs [ptr null, i32 64, ptr null]
  catchret from %cp2 to label %cont

cleanup:
  %lp = cleanuppad within none [ptr @dtor]
  cleanupret from %lp unwind to caller

cont:
  ret void
}
"#;
    let printed = roundtrip(source);
    assert!(
        printed.contains(
            "%cs = catchswitch within none [label %catch1, label %catch2] unwind label %cleanup"
        ),
        "{printed}"
    );
    assert!(
        printed.contains("%cp1 = catchpad within %cs [ptr null, i32 64, ptr null]"),
        "{printed}"
    );
    assert!(
        printed.contains("catchret from %cp1 to label %cont"),
        "{printed}"
    );
    assert!(
        printed.contains("%lp = cleanuppad within none [ptr @dtor]"),
        "{printed}"
    );
    assert!(
        printed.contains("cleanupret from %lp unwind to caller"),
        "{printed}"
    );
}

#[test]
fn verifier_requires_personality_for_landingpad() {
    let source = r#"
declare i32 @may_throw()

define i32 @f() {
entry:
  %r = invoke i32 @may_throw() to label %normal unwind label %lpad

normal:
  ret i32 %r

lpad:
  %lp = landingpad { ptr, i32 } cleanup
  resume { ptr, i32 } %lp
}
"#;
    let module = parse_module(source).expect("parse");
    let errors = verify_module(&module).expect_err("missing personality");
    assert!(
        errors
            .iter()
            .any(|error| error.to_string().contains("requires a personality")),
        "{errors:?}"
    );
}

#[test]
fn gep_switch_select_and_casts() {
    let source = r#"
%struct.pair = type { i32, i8 }
@pair = global %struct.pair zeroinitializer, align 8

define i32 @g(i32 %x, ptr %p) {
entry:
  %slot = getelementptr inbounds %struct.pair, ptr %p, i64 0, i32 0
  %v = load i32, ptr %slot, align 4
  %sel = select i1 true, i32 %v, i32 %x
  switch i32 %sel, label %default [ i32 0, label %zero i32 1, label %one ]

zero:
  ret i32 0

one:
  ret i32 1

default:
  %z = zext i32 %sel to i64
  %t = trunc i64 %z to i32
  ret i32 %t
}
"#;
    let printed = roundtrip(source);
    assert!(printed.contains("%slot = getelementptr inbounds %struct.pair, ptr %p, i64 0, i32 0"));
    assert!(printed.contains("%sel = select i1 true, i32 %v, i32 %x"));
    assert!(printed.contains(
        "switch i32 %sel, label %default [\n    i32 0, label %zero\n    i32 1, label %one\n  ]"
    ));
    assert!(printed.contains("%z = zext i32 %sel to i64"));
}

#[test]
fn floating_point() {
    let source = r#"
define double @fmul(double %a, double %b) {
entry:
  %m = fmul fast double %a, %b
  %n = fneg double %m
  %c = fcmp oeq double %n, 0.0
  %s = select i1 %c, double 1.0, double %n
  ret double %s
}
"#;
    let printed = roundtrip(source);
    assert!(printed.contains("fmul fast double %a, %b"));
    assert!(printed.contains("fcmp oeq double %n, 0.000000e+00"));
    assert!(printed.contains("select i1 %c, double 1.000000e+00, double %n"));
}

#[test]
fn floating_point_constants_print_as_cpp_prints_them() {
    // Each line is what C++ llvm-as and llvm-dis print (oracle at
    // ac29bd5be837). C++ truncates to an estimated number of digits before
    // it rounds, so some values read back only in hex (9.6 as a double), and
    // some get digits that correct rounding would not give.
    let source = r#"
@double = global double 9.6
@float = global float 9.6
@x86 = global x86_fp80 0xK4002999999999999999A
@half = global half 0xH0072
@bfloat = global bfloat 0xR6720
@float_hex = global float 0x44E890EA20000000
@double_hex = global double 0x76524ACE82F69EB1
@x86_tiny = global x86_fp80 0xK856DA913E10D6D7468BE
@fp128_hex = global fp128 f0xAE169A3E3DCF6A7058FF8983E5E3B43A
@fp128_min = global fp128 f0x00000000000000000000000000000001
@fp128_max = global fp128 f0x7FFEFFFFFFFFFFFFFFFFFFFFFFFFFFFF
@fp128_tenth = global fp128 f0x3FFB999999999999999999999999999A
@fp128_big = global fp128 f0x7DAB1705A0EC20A546210F4B8156E772
@x86_big = global x86_fp80 0xK7D43E25E9972B4C4E81B
@double_big = global double 0x7E9EE96A84193F48
@half_big = global half 0xH781D
@x86_pseudo_denormal = global x86_fp80 0xK00008000111BB71F724F
@x86_pseudo_denormal_canonical = global x86_fp80 0xK00018000111BB71F724F
@x86_pseudo_denormal_hex = global x86_fp80 0xK80008000000000000001
"#;
    let printed = roundtrip(source);
    for line in [
        "@double = global double f0x4023333333333333",
        "@float = global float 9.600000e+00",
        "@x86 = global x86_fp80 9.600000e+00",
        "@half = global half 6.794920e-06",
        "@bfloat = global bfloat 7.555780e+23",
        "@float_hex = global float f0x67448751",
        "@double_hex = global double f0x76524ACE82F69EB1",
        "@x86_tiny = global x86_fp80 -3.000000e-4514",
        "@fp128_hex = global fp128 f0xAE169A3E3DCF6A7058FF8983E5E3B43A",
        "@fp128_min = global fp128 6.475180e-4966",
        "@fp128_max = global fp128 f0x7FFEFFFFFFFFFFFFFFFFFFFFFFFFFFFF",
        "@fp128_tenth = global fp128 1.000000e-01",
        "@fp128_big = global fp128 5.000000e+4752",
        "@x86_big = global x86_fp80 4.000000e+4721",
        "@double_big = global double 8.280560e+301",
        "@half_big = global half 3.369600e+04",
        // An x87 pseudo-denormal (exponent field zero, integer bit set) is
        // the value with exponent field one: C++ compares values, so both
        // print the same decimal, and a pseudo-denormal whose decimal does
        // not read back prints as the encoding C++ writes back. These three
        // follow the C++ source (APFloat.cpp initFromAPInt and
        // convertIEEEFloatToAPInt, AsmWriter.cpp), not an oracle run.
        "@x86_pseudo_denormal = global x86_fp80 3.362110e-4932",
        "@x86_pseudo_denormal_canonical = global x86_fp80 3.362110e-4932",
        "@x86_pseudo_denormal_hex = global x86_fp80 f0x80018000000000000001",
    ] {
        assert!(printed.contains(line), "missing `{line}` in\n{printed}");
    }
}

#[test]
fn advanced_ir_features() {
    let source = r#"
%opaque = type opaque
%node = type { ptr, i32 }

@tls = thread_local(localexec) global i32 0, section ".tdata", align 4
@wide = global i128 170141183460469231731687303715884105727
@neg = global i128 -1
@one = global float 1.000000e+00
@op = external global %opaque

declare void @sink(ptr byval(%node) align 8, i32 signext)

define i32 @f(i32 %x) align 16 {
  %1 = add i32 %x, 1
  br label %2

2:
  %3 = phi i32 [ %1, %0 ], [ %3, %2 ]
  %4 = add i32 %3, 1
  %5 = icmp slt i32 %4, 10
  call void @sink(ptr null, i32 signext %4)
  br i1 %5, label %2, label %6

6:
  ret i32 %4
}
"#;
    let printed = roundtrip(source);
    assert!(printed.contains("%opaque = type opaque"));
    assert!(
        printed
            .contains("@tls = thread_local(localexec) global i32 0, section \".tdata\", align 4")
    );
    assert!(printed.contains("@wide = global i128 170141183460469231731687303715884105727"));
    assert!(printed.contains("@neg = global i128 -1"));
    assert!(printed.contains("@one = global float 1.000000e+00"));
    assert!(printed.contains("declare void @sink(ptr byval(%node) align 8, i32 signext)"));
    assert!(printed.contains("define i32 @f(i32 %x) align 16"));
    assert!(printed.contains("%3 = phi i32 [ %1, %0 ], [ %3, %2 ]"));
    assert!(printed.contains("call void @sink(ptr null, i32 signext %4)"));
}

#[test]
fn aggregate_and_vector_element_ops() {
    let source = r#"
%pair = type { i32, [2 x i8] }

define i32 @extract_pair(%pair %p) {
entry:
  %v = extractvalue %pair %p, 1, 0
  %x = sext i8 %v to i32
  ret i32 %x
}

define %pair @insert_pair(%pair %p, i8 %v) {
entry:
  %q = insertvalue %pair %p, i8 %v, 1, 1
  ret %pair %q
}

define i32 @vector_ops(<4 x i32> %v, i32 %idx) {
entry:
  %e = extractelement <4 x i32> %v, i32 %idx
  %n = insertelement <4 x i32> %v, i32 %e, i32 0
  %r = extractelement <4 x i32> %n, i32 0
  ret i32 %r
}
"#;
    let printed = roundtrip(source);
    assert!(printed.contains("%v = extractvalue %pair %p, 1, 0"));
    assert!(printed.contains("%q = insertvalue %pair %p, i8 %v, 1, 1"));
    assert!(printed.contains("%e = extractelement <4 x i32> %v, i32 %idx"));
    assert!(printed.contains("%n = insertelement <4 x i32> %v, i32 %e, i32 0"));
}

#[test]
fn vector_arithmetic_and_shufflevector() {
    let source = r#"
define <4 x i32> @vector_int(<4 x i32> %a, <4 x i32> %b) {
entry:
  %sum = add <4 x i32> %a, %b
  %cmp = icmp slt <4 x i32> %sum, %a
  %sel = select <4 x i1> %cmp, <4 x i32> %sum, <4 x i32> %a
  ret <4 x i32> %sel
}

define <2 x double> @vector_float(<2 x double> %a, <2 x double> %b) {
entry:
  %sum = fadd <2 x double> %a, %b
  %cmp = fcmp olt <2 x double> %sum, %a
  %sel = select <2 x i1> %cmp, <2 x double> %sum, <2 x double> %a
  ret <2 x double> %sel
}

define <4 x i32> @vector_shuffle(<4 x i32> %a, <4 x i32> %b) {
entry:
  %r = shufflevector <4 x i32> %a, <4 x i32> %b, <4 x i32> <i32 0, i32 5, i32 2, i32 7>
  ret <4 x i32> %r
}

define <2 x i32> @vector_undef_mask(<4 x i32> %a, <4 x i32> %b) {
entry:
  %r = shufflevector <4 x i32> %a, <4 x i32> %b, <2 x i32> undef
  ret <2 x i32> %r
}
"#;
    let printed = roundtrip(source);
    assert!(printed.contains("%cmp = icmp slt <4 x i32> %sum, %a"));
    assert!(printed.contains("%sel = select <4 x i1> %cmp, <4 x i32> %sum, <4 x i32> %a"));
    assert!(printed.contains("%sum = fadd <2 x double> %a, %b"));
    assert!(printed.contains("%cmp = fcmp olt <2 x double> %sum, %a"));
    assert!(printed.contains(
        "%r = shufflevector <4 x i32> %a, <4 x i32> %b, <4 x i32> <i32 0, i32 5, i32 2, i32 7>"
    ));
    assert!(printed.contains("%r = shufflevector <4 x i32> %a, <4 x i32> %b, <2 x i32> poison"));
}

#[test]
fn freeze_and_fences() {
    let source = r#"
define i32 @freeze_int(i32 %x) {
entry:
  %f = freeze i32 %x
  ret i32 %f
}

define <4 x i32> @freeze_vector(<4 x i32> %v) {
entry:
  %f = freeze <4 x i32> %v
  ret <4 x i32> %f
}

define void @fences() {
entry:
  fence acquire
  fence release
  fence acq_rel
  fence seq_cst
  fence syncscope("singlethread") seq_cst
  ret void
}
"#;
    let printed = roundtrip(source);
    assert!(printed.contains("%f = freeze i32 %x"));
    assert!(printed.contains("%f = freeze <4 x i32> %v"));
    assert!(printed.contains("fence acquire"));
    assert!(printed.contains("fence release"));
    assert!(printed.contains("fence acq_rel"));
    assert!(printed.contains("fence seq_cst"));
    assert!(printed.contains("fence syncscope(\"singlethread\") seq_cst"));
}

#[test]
fn atomic_load_store() {
    let source = r#"
define i32 @load_seq_cst(ptr %p) {
entry:
  %v = load atomic i32, ptr %p seq_cst, align 4
  ret i32 %v
}

define void @store_release(ptr %p, i32 %v) {
entry:
  store atomic i32 %v, ptr %p release, align 4
  ret void
}

define i32 @load_single(ptr %p) {
entry:
  %v = load atomic i32, ptr %p syncscope("singlethread") acquire, align 4
  ret i32 %v
}

define void @store_volatile(ptr %p, i32 %v) {
entry:
  store atomic volatile i32 %v, ptr %p seq_cst, align 4
  ret void
}
"#;
    let printed = roundtrip(source);
    assert!(printed.contains("%v = load atomic i32, ptr %p seq_cst, align 4"));
    assert!(printed.contains("store atomic i32 %v, ptr %p release, align 4"));
    assert!(
        printed
            .contains("%v = load atomic i32, ptr %p syncscope(\"singlethread\") acquire, align 4")
    );
    assert!(printed.contains("store atomic volatile i32 %v, ptr %p seq_cst, align 4"));
}

#[test]
fn atomic_rmw_and_cmpxchg() {
    let source = r#"
define i32 @rmw(ptr %p, i32 %v) {
entry:
  %a = atomicrmw add ptr %p, i32 %v seq_cst, align 4
  %b = atomicrmw volatile xchg ptr %p, i32 %v syncscope("singlethread") acquire, align 4
  %c = atomicrmw fadd ptr %p, float 1.000000e+00 release, align 4
  ret i32 %a
}

define {i32, i1} @cx(ptr %p, i32 %c, i32 %n) {
entry:
  %r = cmpxchg ptr %p, i32 %c, i32 %n seq_cst seq_cst, align 4
  %r2 = cmpxchg weak volatile ptr %p, i32 %c, i32 %n acquire monotonic, align 4
  ret {i32, i1} %r
}
"#;
    let printed = roundtrip(source);
    assert!(printed.contains("%a = atomicrmw add ptr %p, i32 %v seq_cst, align 4"));
    assert!(printed.contains(
        "%b = atomicrmw volatile xchg ptr %p, i32 %v syncscope(\"singlethread\") acquire, align 4"
    ));
    assert!(printed.contains("%c = atomicrmw fadd ptr %p, float 1.000000e+00 release, align 4"));
    assert!(printed.contains("%r = cmpxchg ptr %p, i32 %c, i32 %n seq_cst seq_cst, align 4"));
    assert!(
        printed.contains(
            "%r2 = cmpxchg weak volatile ptr %p, i32 %c, i32 %n acquire monotonic, align 4"
        )
    );
}

#[test]
fn rejects_invalid_atomic_rmw_and_cmpxchg() {
    let rmw_unordered = r#"
define i32 @bad(ptr %p, i32 %v) {
entry:
  %a = atomicrmw add ptr %p, i32 %v unordered, align 4
  ret i32 %a
}
"#;
    assert!(parse_module(rmw_unordered).is_err());

    let cmpxchg_bad_failure = r#"
define {i32, i1} @bad(ptr %p, i32 %c, i32 %n) {
entry:
  %r = cmpxchg ptr %p, i32 %c, i32 %n seq_cst release, align 4
  ret {i32, i1} %r
}
"#;
    assert!(parse_module(cmpxchg_bad_failure).is_err());

    let rmw_no_align = r#"
define i32 @bad(ptr %p, i32 %v) {
entry:
  %a = atomicrmw add ptr %p, i32 %v seq_cst
  ret i32 %a
}
"#;
    let module = parse_module(rmw_no_align).expect("atomicrmw alignment is optional");
    assert!(print_module(&module).contains("atomicrmw add ptr %p, i32 %v seq_cst, align 4"));
}

#[test]
fn rejects_non_power_of_two_atomic_sizes_and_alignments() {
    let rmw_i24 = r#"
define void @bad(ptr %p, i24 %v) {
entry:
  %a = atomicrmw xchg ptr %p, i24 %v seq_cst
  ret void
}
"#;
    let error = parse_module(rmw_i24).expect_err("i24 atomicrmw");
    assert_eq!(
        error.message,
        "atomicrmw operand must have a power-of-two byte size"
    );

    let cmpxchg_i24 = r#"
define {i24, i1} @bad(ptr %p, i24 %c, i24 %n) {
entry:
  %r = cmpxchg ptr %p, i24 %c, i24 %n seq_cst seq_cst
  ret {i24, i1} %r
}
"#;
    // divergence D-0049: C++ fails an assertion.
    let error = parse_module(cmpxchg_i24).expect_err("i24 cmpxchg");
    assert_eq!(
        error.message,
        "atomic alignment cannot be inferred for this operand type"
    );

    let sizes = [
        ("i1", "atomic memory access' size must be byte-sized"),
        (
            "i15",
            "atomic memory access' operand must have a power-of-two size",
        ),
        // divergence D-0049: C++ fails an assertion for these.
        (
            "i24",
            "atomic memory access' operand must have a power-of-two size",
        ),
        (
            "[0 x i8]",
            "cmpxchg operand must have integer or pointer type",
        ),
        (
            "<vscale x 1 x i8>",
            "cmpxchg operand must have integer or pointer type",
        ),
    ];
    for (ty, message) in sizes {
        let source = format!(
            "define {{ {ty}, i1 }} @bad(ptr %p, {ty} %c, {ty} %n) {{\nentry:\n  %r = cmpxchg ptr %p, {ty} %c, {ty} %n seq_cst seq_cst, align 8\n  ret {{ {ty}, i1 }} %r\n}}\n"
        );
        let module = parse_module(&source).expect("parse narrow cmpxchg");
        let errors = verify_module(&module).expect_err("narrow cmpxchg must fail");
        assert!(errors[0].message.starts_with(message), "{errors:?}");
    }

    let bad_align = r#"
define i32 @bad(ptr %p, i32 %v) {
entry:
  %a = atomicrmw add ptr %p, i32 %v seq_cst, align 3
  ret i32 %a
}
"#;
    let error = parse_module(bad_align).expect_err("align 3 must fail");
    assert!(error.to_string().contains("power of two"), "{error}");
}

#[test]
fn rejects_sub_byte_atomic_sizes_and_recursive_operands() {
    let sizes = [
        ("i1", "atomic memory access' size must be byte-sized"),
        (
            "i15",
            "atomic memory access' operand must have a power-of-two size",
        ),
    ];
    for (ty, message) in sizes {
        let source = format!(
            "define void @bad(ptr %p, {ty} %v) {{\nentry:\n  %a = atomicrmw xchg ptr %p, {ty} %v seq_cst, align 8\n  ret void\n}}\n"
        );
        let module = parse_module(&source).expect("parse narrow atomicrmw");
        let errors = verify_module(&module).expect_err("narrow atomicrmw must fail");
        assert!(errors[0].message.starts_with(message), "{errors:?}");
    }

    let recursive = r#"
define void @bad(ptr %p, %T %v) {
entry:
  %a = atomicrmw xchg ptr %p, %T %v seq_cst, align 8
  ret void
}

%T = type { %T }
"#;
    // The argument type, which has no body yet, is rejected first; %T is
    // never sized.
    let error = parse_module(recursive).expect_err("recursive atomicrmw must fail");
    assert!(
        error.message.contains("invalid type for function argument"),
        "{error}"
    );

    let recursive_cmpxchg = r#"
define { %T, i1 } @bad(ptr %p, %T %c, %T %n) {
entry:
  %r = cmpxchg ptr %p, %T %c, %T %n seq_cst seq_cst, align 8
  ret { %T, i1 } %r
}

%T = type { %T }
"#;
    let error = parse_module(recursive_cmpxchg).expect_err("recursive cmpxchg must fail");
    assert!(
        error.message.contains("invalid type for function argument"),
        "{error}"
    );
}

#[test]
fn rejects_invalid_atomic_load_store() {
    let load_release = r#"
define i32 @bad(ptr %p) {
entry:
  %v = load atomic i32, ptr %p release, align 4
  ret i32 %v
}
"#;
    assert!(parse_module(load_release).is_err());

    let store_acquire = r#"
define void @bad(ptr %p, i32 %v) {
entry:
  store atomic i32 %v, ptr %p acquire, align 4
  ret void
}
"#;
    assert!(parse_module(store_acquire).is_err());

    let load_no_align = r#"
define i32 @bad(ptr %p) {
entry:
  %v = load atomic i32, ptr %p seq_cst
  ret i32 %v
}
"#;
    assert!(parse_module(load_no_align).is_err());
}

#[test]
fn integer_pair_attributes_canonicalize() {
    let source = r#"
declare ptr @alloc(i64, i64) allocsize(1, 2) vscale_range(2, 32)
"#;
    let module = parse_module(source).expect("parse allocsize and vscale_range");
    let printed = print_module(&module);
    assert!(printed.contains("allocsize(1,2)"), "{printed}");
    assert!(printed.contains("vscale_range(2,32)"), "{printed}");

    let too_wide = r#"
declare ptr @alloc(i64, i64) allocsize(4294967296, 0)
"#;
    let error = parse_module(too_wide).expect_err("allocsize must fit in 32 bits");
    assert!(
        error
            .to_string()
            .contains("expected 32-bit integer (too large)"),
        "{error}"
    );
}

#[test]
fn optional_integer_attribute_forms() {
    let source = r#"
declare ptr @malloc(i64) allocsize(0)
declare void @single() vscale_range(2)
declare void @unbounded() vscale_range(2, 0)
declare ptr @hex(i64, i64) allocsize(u0x0, u0x1) vscale_range(u0x2, u0x10)
declare ptr @sentinel(i64) allocsize(0, 4294967295)

attributes #0 = {
  allocsize(
    1,
    2)
  vscale_range(
    2,
    16
  )
}
declare ptr @wrapped(i64, i64, i64) #0
"#;
    let printed = roundtrip(source);
    assert!(printed.contains("allocsize(0)"), "{printed}");
    assert!(printed.contains("vscale_range(2,2)"), "{printed}");
    assert!(printed.contains("vscale_range(2,0)"), "{printed}");
    assert!(printed.contains("allocsize(0,1)"), "{printed}");
    assert!(printed.contains("vscale_range(2,16)"), "{printed}");
    assert!(!printed.contains("4294967295"), "{printed}");
}

#[test]
fn function_only_attributes_are_rejected_in_value_slots() {
    for source in [
        "declare void @f(allocsize(0) i64)",
        "declare allocsize(0) ptr @f()",
        "declare void @f(vscale_range(2) i64)",
        "declare vscale_range(2) void @f()",
    ] {
        assert!(parse_module(source).is_err(), "{source}");
    }
}

#[test]
fn extractelement_constants_fold_like_llvm() {
    let source = r#"
@a = global i32 extractelement (<4 x i32> <i32 10, i32 20, i32 30, i32 40>, i32 2)
@b = global i32 extractelement (<4 x i32> zeroinitializer, i32 2)
@c = global i32 extractelement (<4 x i32> undef, i32 2)
@d = global i32 extractelement (<4 x i32> poison, i32 2)
@e = global i32 extractelement (<4 x i32> <i32 1, i32 2, i32 3, i32 4>, i32 7)
@f = global i32 extractelement (<4 x i32> <i32 1, i32 2, i32 3, i32 4>, i32 undef)
"#;
    let module = parse_module(source).expect("parse extractelement constants");
    let printed = print_module(&module);
    for expected in [
        "@a = global i32 30",
        "@b = global i32 0",
        "@c = global i32 undef",
        "@d = global i32 poison",
        "@e = global i32 poison",
        "@f = global i32 poison",
    ] {
        assert!(printed.contains(expected), "{printed}");
    }
}

#[test]
fn scalable_extractelement_folds_undef_and_guaranteed_lanes() {
    let source = r#"
@a = global i32 extractelement (<vscale x 2 x i32> zeroinitializer, i32 1)
@b = global i32 extractelement (<vscale x 2 x i32> poison, i32 2)
@c = global i32 extractelement (<vscale x 2 x i32> undef, i32 2)
@d = global i32 extractelement (<2 x i32> undef, i32 7)
@e = global i32 extractelement (<vscale x 2 x i32> zeroinitializer, i32 2)
"#;
    let printed = roundtrip(source);
    assert!(printed.contains("@a = global i32 0"), "{printed}");
    assert!(printed.contains("@b = global i32 poison"), "{printed}");
    assert!(printed.contains("@c = global i32 undef"), "{printed}");
    assert!(printed.contains("@d = global i32 undef"), "{printed}");
    assert!(
        printed
            .contains("@e = global i32 extractelement (<vscale x 2 x i32> zeroinitializer, i32 2)"),
        "{printed}"
    );
}

#[test]
fn no_cfi_constant_expression_roundtrips() {
    let source = r#"
@a = global ptr no_cfi @f
define void @g() {
entry:
  call void no_cfi @f()
  ret void
}
declare void @f()
"#;
    let printed = roundtrip(source);
    assert!(printed.contains("@a = global ptr no_cfi @f"), "{printed}");
    assert!(printed.contains("call void no_cfi @f()"), "{printed}");
    assert!(printed.contains("declare void @f()"), "{printed}");
}

#[test]
fn empty_module_with_header_has_no_blank_line() {
    let module = parse_module(r#"source_filename = "empty.ll""#).expect("parse empty module");
    assert_eq!(print_module(&module), "source_filename = \"empty.ll\"\n");
}

#[test]
fn narrow_range_bounds_are_sign_extended() {
    let source = r#"
declare void @f(i8 range(i8 128, 130), i8 range(i8 -128, -126))
declare void @g(i32 range(i32 0, s0xF))
declare void @h(ptr initializes((s0x0, u0x4)))
"#;
    let printed = roundtrip(source);
    assert!(printed.contains("i8 range(i8 -128, -126)"), "{printed}");
    assert!(printed.contains("i32 range(i32 0, -1)"), "{printed}");
    assert!(printed.contains("initializes((0, 4))"), "{printed}");
}

#[test]
fn invalid_range_and_initializes_bounds_are_rejected() {
    for source in [
        "declare void @f(i8 range(i8 0, 256))",
        "declare void @f(i8 range(i8 -129, 0))",
        "declare void @f(ptr initializes((0, 4), (4, 8)))",
        "declare void @f(ptr initializes((0, 8), (4, 12)))",
        "declare void @f(ptr initializes((4, 4)))",
    ] {
        assert!(parse_module(source).is_err(), "{source}");
    }
}

#[test]
fn constant_vector_index_edges_fold_like_llvm() {
    let source = r#"
@a = global i32 extractelement (<2 x i32> zeroinitializer, i32 0)
@b = global i32 extractelement (<2 x i32> zeroinitializer, i32 2)
@c = global <2 x i32> insertelement (<2 x i32> zeroinitializer, i32 0, i32 0)
@d = global <2 x i32> insertelement (<2 x i32> zeroinitializer, i32 0, i32 2)
@e = global <2 x i32> shufflevector (<2 x i32> <i32 1, i32 2>, <2 x i32> <i32 3, i32 4>, <2 x i32> <i32 undef, i32 1>)
"#;
    let printed = roundtrip(source);
    for expected in [
        "@a = global i32 0",
        "@b = global i32 poison",
        "@c = global <2 x i32> zeroinitializer",
        "@d = global <2 x i32> zeroinitializer",
        "@e = global <2 x i32> <i32 poison, i32 2>",
    ] {
        assert!(printed.contains(expected), "{printed}");
    }
}

#[test]
fn nonfoldable_insertelement_index_stays_a_constant_expression() {
    let source = r#"
@g = extern_weak global i32
define <2 x i8> @f() {
  ret <2 x i8> insertelement (<2 x i8> poison, i8 42, i32 ptrtoint (ptr @g to i32))
}
"#;
    let printed = roundtrip(source);
    assert!(
        printed.contains(
            "ret <2 x i8> insertelement (<2 x i8> poison, i8 42, i32 ptrtoint (ptr @g to i32))"
        ),
        "{printed}"
    );
}

#[test]
fn callbr_allows_no_indirect_destinations() {
    let source = r#"
define void @f(ptr %p) {
  callbr void asm "", "=*rm"(ptr elementtype(i32) %p)
          to label %cont []
cont:
  ret void
}
"#;
    let printed = roundtrip(source);
    assert!(printed.contains("to label %cont []"), "{printed}");
}

#[test]
fn callbr_allows_repeated_indirect_destinations() {
    // The C++ verifier has no check for a repeated destination, and C++
    // llvm-as accepts this module.
    let source = r#"
define void @f() {
entry:
  callbr void asm "", "!i,!i"() to label %d [label %a, label %a]
d:
  ret void
a:
  ret void
}
"#;
    let printed = roundtrip(source);
    assert!(
        printed.contains("to label %d [label %a, label %a]"),
        "{printed}"
    );
}

#[test]
fn global_variable_fragments_keep_debug_info() {
    let source = r#"
@g = common global i8 0, align 4, !dbg !0

!llvm.dbg.cu = !{!2}
!llvm.module.flags = !{!7, !8}

!0 = distinct !DIGlobalVariableExpression(var: !1, expr: !DIExpression(DW_OP_LLVM_fragment, 8, 8))
!1 = distinct !DIGlobalVariable(name: "g", scope: !2, file: !3, line: 1, type: !6, isLocal: false, isDefinition: true)
!2 = distinct !DICompileUnit(language: DW_LANG_C99, file: !3, producer: "clang", isOptimized: false, runtimeVersion: 0, emissionKind: FullDebug, enums: !4, globals: !5)
!3 = !DIFile(filename: "a.c", directory: "/")
!4 = !{}
!5 = !{!0}
!6 = !DIBasicType(name: "int", size: 32, encoding: DW_ATE_signed)
!7 = !{i32 2, !"Dwarf Version", i32 4}
!8 = !{i32 2, !"Debug Info Version", i32 3}
"#;
    let printed = roundtrip(source);
    assert!(printed.contains("!llvm.dbg.cu = !{!2}"), "{printed}");
    assert!(printed.contains("DW_OP_LLVM_fragment, 8, 8"), "{printed}");
}

/// Both print as their bits, which read back as the same value. C++
/// prints the signaling one as `+snan(0x1)` and then fails an assertion
/// reading it (divergence D-0012). C++ prints the quiet one as `+nan(0x1)`,
/// which reads back without its payload; lit `Assembler/float-literals.ll`
/// still fails on that difference.
#[test]
fn ppc_fp128_nan_payloads_print_as_bits() {
    let source = r#"
@signaling = global ppc_fp128 f0x00000000000000007FF0000000000001
@quiet = global ppc_fp128 f0x00000000000000007FF8000000000001
"#;
    let module = parse_module(source).expect("parse ppc_fp128 NaNs");
    let printed = print_module(&module);
    assert!(
        printed.contains("@signaling = global ppc_fp128 f0x00000000000000007FF0000000000001"),
        "{printed}"
    );
    assert!(
        printed.contains("@quiet = global ppc_fp128 f0x00000000000000007FF8000000000001"),
        "{printed}"
    );
    assert_eq!(print_module(&parse_module(&printed).unwrap()), printed);
}

#[test]
fn metadata_attachment_kinds_are_unescaped_and_deduplicated() {
    let source = r#"
define void @f(ptr %p) {
entry:
  %v = load i32, ptr %p, !r\61nge !0, !with\20space !1, !foo !0, !foo !1
  ret void
}
!0 = !{i32 0, i32 10}
!1 = !{i32 1}
"#;
    let printed = roundtrip(source);
    assert!(printed.contains("!range !0"), "{printed}");
    assert!(printed.contains(r#"!with\20space !1"#), "{printed}");
    assert_eq!(printed.matches("!foo").count(), 1, "{printed}");
}

#[test]
fn ifunc_partition_and_attachment_print() {
    let source = r#"
define ptr @resolver() {
entry:
  ret ptr null
}
@f = ifunc i32 (), ptr @resolver, partition "p", !custom !0
!0 = !{i32 1}
"#;
    let printed = roundtrip(source);
    assert!(
        printed.contains(r#"@f = ifunc i32 (), ptr @resolver, partition "p", !custom !0"#),
        "{printed}"
    );
}

#[test]
fn partition_names_preserve_arbitrary_bytes() {
    let source = r#"
@g = global i32 0, partition "p\FF"

declare void @f() partition "é\FE"
"#;
    let printed = roundtrip(source);
    assert!(printed.contains(r#"partition "p\FF""#), "{printed}");
    assert!(printed.contains(r#"partition "\C3\A9\FE""#), "{printed}");
}

#[test]
fn allockind_repeated_flags_are_idempotent() {
    let source = r#"
declare ptr @alloc(i64) allockind("alloc,alloc,zeroed")
"#;
    let printed = roundtrip(source);
    assert!(
        printed.contains(r#"allockind("alloc,zeroed")"#),
        "{printed}"
    );
}

#[test]
fn attribute_slots_and_types_are_verified() {
    for (source, expected) in [
        ("declare void @f(i32 range(i16 0, 10))", "range"),
        ("declare void @f(ptr allocalign)", "allocalign"),
        ("declare void @f(i64 allocptr)", "allocptr"),
        ("declare void @f(i32 initializes((0, 4)))", "initializes"),
        ("declare range(i32 0, 10) void @f()", "range"),
    ] {
        let module = parse_module(source).expect("parse invalid attribute placement");
        let errors = verify_module(&module).expect_err("attribute placement must be rejected");
        assert!(
            errors
                .iter()
                .any(|error| format!("{error}").contains(expected)),
            "{source}: {errors:?}"
        );
    }
}

#[test]
fn personality_rejects_global_address_space_mismatch() {
    let source =
        "@g = global i32 0\ndefine void @f() personality ptr addrspace(1) @g {\n  ret void\n}\n";
    let error = parse_module(source).expect_err("mismatched personality address space must fail");
    assert_eq!(
        error.message,
        "'@g' defined with type 'ptr' but expected 'ptr addrspace(1)'"
    );

    let valid = "@g = global i32 0\ndefine void @f() personality ptr @g {\n  ret void\n}\n";
    let module = parse_module(valid).expect("matching personality address space");
    assert_eq!(module.functions.iter().count(), 1);
}

#[test]
fn function_header_properties_reject_local_operands() {
    for property in ["prefix", "prologue", "personality"] {
        for name in ["x", "0"] {
            let source =
                format!("define void @f(ptr %{name}) {property} ptr %{name} {{\n  ret void\n}}\n");
            let error = parse_module(&source).expect_err("header local operand must be rejected");
            assert!(
                error.message.contains("function-local"),
                "{property} %{name}: {error}"
            );
        }
    }
}

#[test]
fn forward_metadata_attachment_is_rejected() {
    let source = r#"
define void @f() {
entry:
  ret void, !custom !0
}
!0 = !"text"
"#;
    assert!(parse_module(source).is_err(), "{source}");
}

#[test]
fn legacy_constant_range_attributes_keep_spacing() {
    let source = r#"
declare void @writeback(ptr dead_on_unwind writable sret(i32) align 4)
declare void @bounded(i32 range(i32 0, 10))
declare void @initialized(ptr initializes((0, 4), (8, 12)))
declare range(i32 -5, 5) i32 @ret_bounded()
declare void @wide_range(i128 range(i128 0, 10))
declare void @wide_negative(i128 range(i128 -5, 5))
"#;
    let module = parse_module(source).expect("parse legacy attributes");
    let printed = print_module(&module);
    for expected in [
        "ptr dead_on_unwind writable sret(i32) align 4",
        "i32 range(i32 0, 10)",
        "ptr initializes((0, 4), (8, 12))",
        "declare range(i32 -5, 5) i32 @ret_bounded()",
        "i128 range(i128 0, 10)",
        "i128 range(i128 -5, 5)",
    ] {
        assert!(printed.contains(expected), "{printed}");
    }
}

#[test]
fn vector_constants_fold_like_llvm() {
    let source = r#"
@a = global <4 x i32> insertelement (<4 x i32> <i32 1, i32 2, i32 3, i32 4>, i32 7, i32 2)
@b = global i32 extractelement (<4 x i32> insertelement (<4 x i32> <i32 1, i32 2, i32 3, i32 4>, i32 7, i32 2), i32 2)
@c = global <4 x i32> shufflevector (<4 x i32> <i32 1, i32 2, i32 3, i32 4>, <4 x i32> <i32 5, i32 6, i32 7, i32 8>, <4 x i32> <i32 0, i32 5, i32 2, i32 7>)
@d = global i32 extractelement (<4 x i32> shufflevector (<4 x i32> <i32 1, i32 2, i32 3, i32 4>, <4 x i32> <i32 5, i32 6, i32 7, i32 8>, <4 x i32> <i32 0, i32 5, i32 2, i32 7>), i32 1)
@e = global <4 x i32> insertelement (<4 x i32> zeroinitializer, i32 7, i32 2)
@f = global <4 x i32> insertelement (<4 x i32> undef, i32 7, i32 2)
@g = global <4 x i32> insertelement (<4 x i32> poison, i32 7, i32 2)
@h = global <4 x i32> insertelement (<4 x i32> <i32 1, i32 2, i32 3, i32 4>, i32 7, i32 7)
@i = global <4 x i32> shufflevector (<4 x i32> undef, <4 x i32> <i32 5, i32 6, i32 7, i32 8>, <4 x i32> <i32 0, i32 5, i32 2, i32 7>)
@j = global <4 x i32> shufflevector (<4 x i32> <i32 1, i32 2, i32 3, i32 4>, <4 x i32> <i32 5, i32 6, i32 7, i32 8>, <4 x i32> undef)
"#;
    let module = parse_module(source).expect("parse vector constants");
    let printed = print_module(&module);
    for expected in [
        "@a = global <4 x i32> <i32 1, i32 2, i32 7, i32 4>",
        "@b = global i32 7",
        "@c = global <4 x i32> <i32 1, i32 6, i32 3, i32 8>",
        "@d = global i32 6",
        "@e = global <4 x i32> <i32 0, i32 0, i32 7, i32 0>",
        "@f = global <4 x i32> <i32 undef, i32 undef, i32 7, i32 undef>",
        "@g = global <4 x i32> <i32 poison, i32 poison, i32 7, i32 poison>",
        "@h = global <4 x i32> poison",
        "@i = global <4 x i32> <i32 undef, i32 6, i32 undef, i32 8>",
        "@j = global <4 x i32> poison",
    ] {
        assert!(printed.contains(expected), "{printed}");
    }
}

#[test]
fn global_properties_roundtrip_in_canonical_order() {
    let source = r#"
@g = global i32 0, align 8, sanitize_memtag, code_model "large", no_sanitize_hwaddress, partition "p", section "s", no_sanitize_address, sanitize_address_dyninit
"#;
    let module = parse_module(source).expect("parse global properties");
    let printed = print_module(&module);
    assert!(
        printed.contains(
            r#"@g = global i32 0, section "s", partition "p", code_model "large", no_sanitize_address, no_sanitize_hwaddress, sanitize_memtag, sanitize_address_dyninit, align 8"#
        ),
        "{printed}"
    );
    let reparsed = parse_module(&printed).expect("reparse global properties");
    assert_eq!(print_module(&reparsed), printed);
}

#[test]
fn alias_partition_roundtrips() {
    let source = r#"
@g = global i32 0
@a = alias i32, ptr @g, partition "p"
"#;
    let module = parse_module(source).expect("parse alias partition");
    let printed = print_module(&module);
    assert!(
        printed.contains(r#"@a = alias i32, ptr @g, partition "p""#),
        "{printed}"
    );
}

#[test]
fn ifunc_partition_roundtrips() {
    let source = r#"
@g = global i32 0
@f = ifunc i32 (), ptr @g, partition "p"
"#;
    let module = parse_module(source).expect("parse ifunc partition");
    let printed = print_module(&module);
    assert!(
        printed.contains(r#"@f = ifunc i32 (), ptr @g, partition "p""#),
        "{printed}"
    );
}

#[test]
fn global_property_errors_match_llvm() {
    for source in [
        "@g = global i32 0, code_model \"bogus\"",
        "@g = global i32 0, no_sanitize_memory",
        "@g = global i32 0, no_sanitize_thread",
        "@a = alias i32, ptr @g, code_model \"large\"",
        "@a = alias i32, ptr @g, sanitize_memtag",
    ] {
        assert!(parse_module(source).is_err(), "{source}");
    }
}

#[test]
fn allockind_roundtrips_with_canonical_order() {
    let source = r#"
declare ptr @alloc(i64) allockind("zeroed,alloc")

define ptr @f(i64 %n) {
entry:
  %p = call ptr @alloc(i64 %n) allockind("aligned,realloc")
  ret ptr %p
}
"#;
    let module = parse_module(source).expect("parse allockind");
    let printed = print_module(&module);
    assert!(
        printed.contains(r#"allockind("alloc,zeroed")"#),
        "{printed}"
    );
    assert!(
        printed.contains(r#"allockind("realloc,aligned")"#),
        "{printed}"
    );
    assert!(!printed.contains("zeroed,alloc"), "{printed}");
}

#[test]
fn invalid_allockind_is_rejected() {
    // LLParser rejects unknown or missing names; the Verifier rejects the
    // combinations, with C++'s messages.
    for source in [
        "declare ptr @a(i64) allockind(\"bogus\")",
        "declare ptr @a(i64) allockind",
        "declare ptr @a(i64) allockind(\"\")",
    ] {
        assert!(parse_module(source).is_err(), "{source}");
    }
    for (source, message) in [
        (
            "declare ptr @a(i64) allockind(\"alloc,free\")",
            "'allockind()' requires exactly one of alloc, realloc, and free",
        ),
        (
            "declare void @a(i64) allockind(\"free,zeroed\")",
            "'allockind(\"free\")' doesn't allow uninitialized, zeroed, or aligned modifiers.",
        ),
        (
            "declare ptr @a(i64) allockind(\"alloc,zeroed,uninitialized\")",
            "'allockind()' can't be both zeroed and uninitialized",
        ),
        (
            "declare ptr @a(ptr) allockind(\"free\")",
            "'allockind(\"free\")' requires a void or integer return type",
        ),
    ] {
        let module = parse_module(source).expect(source);
        let errors = verify_module(&module).expect_err(source);
        assert!(
            errors
                .iter()
                .any(|error| error.message.starts_with(message)),
            "{source}: {errors:?}"
        );
    }
}

#[test]
fn allocsize_and_vscale_are_verified() {
    assert!(
        parse_module("declare ptr @c(i64, i64) allocsize(0,0)").is_err(),
        "allocsize indices must differ"
    );
    for (source, needle) in [
        ("declare ptr @a(i64) allocsize(1)", "out of bounds"),
        ("declare ptr @b(i64) allocsize(0,1)", "out of bounds"),
        (
            "declare void @d() vscale_range(8,2)",
            "greater than maximum",
        ),
        (
            "declare void @e() vscale_range(2,3)",
            "maximum must be power-of-two",
        ),
        (
            "declare void @f() vscale_range(3,16)",
            "minimum must be power-of-two",
        ),
    ] {
        let module = parse_module(source).expect(source);
        let errors = verify_module(&module).expect_err(source);
        assert!(
            errors
                .iter()
                .any(|error| error.to_string().contains(needle)),
            "{source}: {errors:?}"
        );
    }
}

#[test]
fn numbered_allocsize_group_is_checked_for_each_signature() {
    let source = r#"
declare ptr @wide(i64, i64) #0
declare ptr @narrow(i64) #0
attributes #0 = { allocsize(1) }
"#;
    let module = parse_module(source).expect("parse shared allocsize group");
    let errors = verify_module(&module).expect_err("narrow signature must be checked");
    assert!(
        errors
            .iter()
            .any(|error| error.to_string().contains("out of bounds")),
        "{errors:?}"
    );
}

#[test]
fn call_site_allocsize_is_verified() {
    let source = r#"
declare ptr @alloc(i64, i64)

define ptr @f(i64 %n) {
entry:
  %p = call ptr @alloc(i64 %n, i64 8) allocsize(0,2)
  ret ptr %p
}
"#;
    let module = parse_module(source).expect("parse call-site allocsize");
    let errors = verify_module(&module).expect_err("call-site allocsize must be bounded");
    assert!(
        errors
            .iter()
            .any(|error| error.to_string().contains("out of bounds")),
        "{errors:?}"
    );
}

#[test]
fn hex_like_block_labels_remain_identifiers() {
    let source = r#"
define i32 @f() {
entry:
  br label %u0xA
u0xA:
  ret i32 0
}
"#;
    let printed = roundtrip(source);
    assert!(printed.contains("br label %u0xA"), "{printed}");
    assert!(printed.contains("u0xA:"), "{printed}");
}

#[test]
fn later_attribute_group_wins_before_verification() {
    let valid = r#"
declare ptr @f(i64) #0 #1
attributes #0 = { allocsize(1) }
attributes #1 = { allocsize(0) }
"#;
    roundtrip(valid);

    let invalid = r#"
declare ptr @f(i64) #0 #1
attributes #0 = { allocsize(0) }
attributes #1 = { allocsize(1) }
"#;
    let module = parse_module(invalid).expect("parse overriding groups");
    let errors = verify_module(&module).expect_err("winning allocsize must be verified");
    assert!(
        errors
            .iter()
            .any(|error| error.to_string().contains("out of bounds")),
        "{errors:?}"
    );
}

#[test]
fn duplicate_attribute_groups_keep_last_definition() {
    let source = r#"
define void @f() #0 {
entry:
  ret void
}

attributes #0 = { null_pointer_is_valid }
attributes #0 = { nounwind "custom"="one" }
attributes #0 = { nounwind "custom"="two" cold }
"#;
    let module = parse_module(source).expect("parse duplicate groups");
    assert_eq!(
        module.attr_group_text(0),
        Some(r#"nounwind "custom"="two" cold"#)
    );
    let printed = print_module(&module);
    assert!(!printed.contains("null_pointer_is_valid"), "{printed}");
    assert!(printed.contains("nounwind"), "{printed}");
    assert!(printed.contains(r#""custom"="two""#), "{printed}");
    assert!(printed.contains("cold"), "{printed}");

    let quoted = r#"
define void @g() #0 {
entry:
  ret void
}

attributes #0 = { "custom"="keep align 16 here" }
attributes #0 = { align=16 }
"#;
    let module = parse_module(quoted).expect("parse quoted duplicate group");
    let printed = print_module(&module);
    assert!(
        !printed.contains(r#""custom"="keep align 16 here""#),
        "{printed}"
    );
    let id = module.ordered_functions()[0];
    assert_eq!(module.functions[id].align(), Some(16));
}

#[test]
fn repeated_group_memory_effects_replace_legacy_spelling() {
    let source = r#"
declare i32 @load(ptr) #0

attributes #0 = { readnone }
attributes #0 = { memory(read) }
"#;
    let module = parse_module(source).expect("parse repeated memory groups");
    assert_eq!(module.attr_group_text(0), Some("memory(read)"));
}

#[test]
fn repeated_group_legacy_memory_is_replaced_by_later_group() {
    let source = r#"
declare void @f() #0

attributes #0 = { readonly argmemonly }
attributes #0 = { memory(readwrite) }
"#;
    let module = parse_module(source).expect("parse legacy memory groups");
    assert_eq!(module.attr_group_text(0), Some("memory(readwrite)"));

    let intersection = r#"
declare void @g() #0

attributes #0 = { readnone }
attributes #0 = { readonly argmemonly }
"#;
    let module = parse_module(intersection).expect("parse legacy memory intersection");
    assert_eq!(module.attr_group_text(0), Some("memory(argmem: read)"));
}

#[test]
fn repeated_group_preserves_target_memory_from_later_definition() {
    let source = r#"
declare void @f() #0

attributes #0 = { readnone }
attributes #0 = { memory(argmem: read, target_mem0: read) }
"#;
    let module = parse_module(source).expect("parse target memory groups");
    assert_eq!(
        module.attr_group_text(0),
        Some("memory(argmem: read, target_mem0: read)")
    );
}

#[test]
fn malformed_memory_clause_is_rejected_before_legacy_merge() {
    let cases = [
        r#"
declare void @f() #0
attributes #0 = { memory(raed) }
"#,
        r#"
declare void @f() #0
attributes #0 = { nounwind }
attributes #0 = { readonly memory(raed) }
"#,
    ];
    for source in cases {
        let error = parse_module(source).expect_err("malformed memory must fail");
        assert!(
            error.message.contains("memory"),
            "unexpected error: {error}"
        );
    }
}

#[test]
fn repeated_group_keeps_absent_vscale_range_out_of_later_group() {
    let source = r#"
declare void @f() #0

attributes #0 = { nounwind }
attributes #0 = { vscale_range(2) vscale_range(0) }
"#;
    let module = parse_module(source).expect("parse vscale groups");
    assert_eq!(module.attr_group_text(0), Some("vscale_range(2,2)"));

    let zero_first = r#"
declare void @g() #0

attributes #0 = { vscale_range(0) nounwind }
attributes #0 = { vscale_range(2) }
"#;
    let module = parse_module(zero_first).expect("parse zero-first vscale groups");
    assert_eq!(module.attr_group_text(0), Some("vscale_range(2,2)"));
}

#[test]
fn zero_vscale_group_does_not_replace_a_range() {
    let source = r#"
declare void @f() #0 #1
attributes #0 = { vscale_range(2) }
attributes #1 = { vscale_range(0) nounwind }
"#;
    let module = parse_module(source).expect("parse zero vscale group");
    verify_module(&module).expect("zero vscale is absent");

    let invalid = r#"
declare void @f() #0 #1
attributes #0 = { vscale_range(3) }
attributes #1 = { vscale_range(0) nounwind }
"#;
    let module = parse_module(invalid).expect("parse invalid range with zero group");
    let errors = verify_module(&module).expect_err("zero must not hide an earlier range");
    assert!(
        errors
            .iter()
            .any(|error| error.to_string().contains("minimum must be power-of-two")),
        "{errors:?}"
    );
}

#[test]
fn varargs_and_attribute_groups() {
    let source = r#"
declare i32 @printf(ptr, ...)

attributes #0 = { nounwind "frame-pointer"="all" }

define void @h(ptr %p) #0 {
entry:
  %x = call i32 (ptr, ...) @printf(ptr %p)
  ret void
}
"#;
    let printed = roundtrip(source);
    assert!(printed.contains("declare i32 @printf(ptr, ...)"));
    assert!(printed.contains("attributes #0 = { nounwind \"frame-pointer\"=\"all\" }"));
    assert!(printed.contains("define void @h(ptr %p) #0"));
}

#[test]
fn verifier_rejects_missing_terminator() {
    // LLParser does not accept such text, so drop the terminator afterwards.
    let source = r#"
define i32 @bad() {
entry:
  %x = add i32 1, 2
  ret i32 %x
}
"#;
    let mut module = parse_module(source).expect("parse should succeed");
    for function in module.functions.values_mut() {
        for block in function.blocks.values_mut() {
            block.insts.pop();
        }
    }
    let errors = verify_module(&module).expect_err("verifier should reject the block");
    assert!(
        errors
            .iter()
            .any(|error| error.message.contains("terminator"))
    );
}

#[test]
fn parser_rejects_undefined_local() {
    let source = r#"
define i32 @bad() {
entry:
  %x = add i32 %missing, 1
  ret i32 %x
}
"#;
    let error = parse_module(source).expect_err("a value that nothing defines");
    assert_eq!(error.message, "use of undefined value '%missing'");
}

#[test]
fn aggregate_indices_can_wrap_lines() {
    let source = r#"
%pair = type { i32, [2 x i8] }

define i8 @extract(%pair %p) {
entry:
  %v = extractvalue %pair %p,
    1,
    0
  ret i8 %v
}

define %pair @insert(%pair %p, i8 %v) {
entry:
  %q = insertvalue %pair %p, i8 %v,
    1, 1
  ret %pair %q
}
"#;
    let printed = roundtrip(source);
    assert!(printed.contains("%v = extractvalue %pair %p, 1, 0"));
    assert!(printed.contains("%q = insertvalue %pair %p, i8 %v, 1, 1"));
}

#[test]
fn parser_rejects_mistyped_element_operands() {
    let cases = [
        r#"
define i32 @extractvalue_type(i32 %p) {
entry:
  %x = extractvalue { i32, i32 } %p, 0
  ret i32 %x
}
"#,
        r#"
define i32 @insertvalue_type({ i32, i32 } %p) {
entry:
  %x = insertvalue { i32, i32 } %p, i64 1, 0
  ret i32 0
}
"#,
        r#"
define i32 @extractelement_type(<2 x i64> %v) {
entry:
  %x = extractelement <2 x i32> %v, i32 0
  ret i32 %x
}
"#,
        r#"
define i32 @insertelement_type(<2 x i32> %v) {
entry:
  %x = insertelement <2 x i32> %v, i64 1, i32 0
  ret i32 0
}
"#,
    ];
    for source in cases {
        let error = parse_module(source).expect_err("mistyped operand must fail");
        assert!(
            error.message.contains("defined with type")
                || error.message.contains("disagree in type")
                || error.message == "invalid insertelement operands",
            "unexpected error: {error}"
        );
    }
}

#[test]
fn forward_element_reference_roundtrips() {
    let source = r#"
define i32 @f(i32 %n) {
entry:
  br label %def
use:
  %x = extractelement <2 x i32> %v, i32 0
  ret i32 %x
def:
  %v = insertelement <2 x i32> zeroinitializer, i32 %n, i32 0
  ret i32 0
}
"#;
    let printed = roundtrip(source);
    assert!(printed.contains("%x = extractelement <2 x i32> %v, i32 0"));
    assert!(printed.contains("%v = insertelement <2 x i32> zeroinitializer, i32 %n, i32 0"));
}

#[test]
fn constant_expressions_roundtrip() {
    let source = r#"
@a = global i32 0, align 4
@arr = global [4 x i32] zeroinitializer, align 4
@b = global ptr getelementptr (i32, ptr @a, i64 1)
@c = global ptr getelementptr inbounds ([4 x i32], ptr @arr, i64 0, i64 2)
@d = global i64 ptrtoint (ptr @a to i64)
@e = global ptr inttoptr (i64 8 to ptr)
@nested = global i64 ptrtoint (ptr getelementptr (i32, ptr @a, i64 1) to i64)
@nested_gep = global ptr getelementptr inbounds (i32, ptr getelementptr (i32, ptr @a, i64 1), i64 2)

define ptr @f() {
entry:
  ret ptr getelementptr (i32, ptr @a, i64 2)
}
"#;
    let printed = roundtrip(source);
    assert!(printed.contains("@b = global ptr getelementptr (i32, ptr @a, i64 1)"));
    assert!(
        printed
            .contains("@c = global ptr getelementptr inbounds ([4 x i32], ptr @arr, i64 0, i64 2)")
    );
    assert!(printed.contains("@d = global i64 ptrtoint (ptr @a to i64)"));
    assert!(printed.contains("@e = global ptr inttoptr (i64 8 to ptr)"));
    assert!(
        printed.contains(
            "@nested = global i64 ptrtoint (ptr getelementptr (i32, ptr @a, i64 1) to i64)"
        )
    );
    assert!(printed.contains(
        "@nested_gep = global ptr getelementptr inbounds (i32, ptr getelementptr (i32, ptr @a, i64 1), i64 2)"
    ));
    assert!(printed.contains("ret ptr getelementptr (i32, ptr @a, i64 2)"));
}

#[test]
fn forward_constant_expression_reference_roundtrips() {
    let source = r#"
@b = global ptr getelementptr (i32, ptr @a, i64 1)
@a = global i32 0, align 4

define ptr @f() {
entry:
  ret ptr @b
}
"#;
    let printed = roundtrip(source);
    assert!(printed.contains("@b = global ptr getelementptr (i32, ptr @a, i64 1)"));
}

#[test]
fn va_arg_roundtrip() {
    let source = r#"
define void @f(ptr %ap) {
entry:
  %a = va_arg ptr %ap, i32
  %b = va_arg ptr %ap, <4 x i32>
  %c = va_arg ptr %ap, ptr
  ret void
}
"#;
    let printed = roundtrip(source);
    assert!(printed.contains("%a = va_arg ptr %ap, i32"));
    assert!(printed.contains("%b = va_arg ptr %ap, <4 x i32>"));
    assert!(printed.contains("%c = va_arg ptr %ap, ptr"));
}

#[test]
fn captures_through_the_return_value_need_a_pointer_return() {
    for source in [
        "declare void @f(ptr captures(ret: address, provenance))\n",
        "declare { ptr, i64 } @f(ptr captures(ret: address))\n",
        "declare <2 x ptr> @f(ptr captures(address_is_null, ret: address, provenance))\n",
        "declare void @g(ptr)\n\
define void @f(ptr %p) {\n\
  call void @g(ptr captures(ret: provenance) %p)\n\
  ret void\n\
}\n",
        // A fixed parameter of a variadic callee.
        "declare void @g(ptr, ...)\n\
define void @f(ptr %p) {\n\
  call void (ptr, ...) @g(ptr captures(ret: address) %p, i32 0)\n\
  ret void\n\
}\n",
    ] {
        let module = parse_module(source).expect("parse captures");
        let errors = verify_module(&module).expect_err("captures(ret: ...) must fail");
        assert!(
            errors
                .iter()
                .any(|error| error.to_string().contains("requires a pointer return type")),
            "{source}: {errors:?}"
        );
    }
    for source in [
        "declare ptr @f(ptr captures(ret: address, provenance))\n",
        "declare void @f(ptr captures(address, ret: none))\n",
        "declare void @f(ptr captures(address, ret: address_is_null))\n",
        "declare void @f(ptr captures(provenance, ret: read_provenance))\n",
        "declare void @f(ptr captures(address, provenance))\n",
        // C++ checks only the parameters of the call's function type, so a
        // variadic argument may be captured through any return.
        "declare void @g(i32, ...)\n\
define void @f(ptr %p) {\n\
  call void (i32, ...) @g(i32 0, ptr captures(ret: address) %p)\n\
  ret void\n\
}\n",
    ] {
        roundtrip(source);
    }
}

/// Verifier::verifyFunctionAttrs on parameters, and visitCallBase on the
/// variadic arguments of a call: each source fails with C++'s message.
#[test]
fn parameter_attributes_are_limited_like_verify_function_attrs() {
    let call = |declare: &str, call: &str| {
        format!("{declare}\ndefine void @h(ptr %p, i64 %x) {{\n  {call}\n  ret void\n}}\n")
    };
    let cases = [
        (
            "declare void @f(i32 immarg)\n".to_owned(),
            "immarg attribute only applies to intrinsics",
        ),
        (
            "declare void @f(ptr elementtype(i32))\n".to_owned(),
            "Attribute 'elementtype' can only be applied to intrinsics and inline asm.",
        ),
        (
            "declare void @f(ptr nest, ptr nest)\n".to_owned(),
            "More than one parameter has attribute nest!",
        ),
        (
            "declare i32 @f(i32 returned, i32 returned)\n".to_owned(),
            "More than one parameter has attribute returned!",
        ),
        (
            "declare i32 @f(i64 returned)\n".to_owned(),
            "Incompatible argument and return types for 'returned' attribute",
        ),
        (
            "declare ptr @f(ptr addrspace(1) returned)\n".to_owned(),
            "Incompatible argument and return types for 'returned' attribute",
        ),
        (
            "declare void @f(ptr sret(i32), ptr sret(i32))\n".to_owned(),
            "Cannot have multiple 'sret' parameters!",
        ),
        (
            "declare void @f(i32, i32, ptr sret(i32))\n".to_owned(),
            "Attribute 'sret' is not on first or second parameter!",
        ),
        (
            "declare i32 @f(i32, ptr sret(i32))\n".to_owned(),
            "Invalid struct return type!",
        ),
        (
            "declare void @f(ptr swiftself, ptr swiftself)\n".to_owned(),
            "Cannot have multiple 'swiftself' parameters!",
        ),
        (
            "declare void @f(ptr swiftasync, ptr swiftasync)\n".to_owned(),
            "Cannot have multiple 'swiftasync' parameters!",
        ),
        (
            "declare void @f(ptr swifterror, ptr swifterror)\n".to_owned(),
            "Cannot have multiple 'swifterror' parameters!",
        ),
        (
            "declare void @f(ptr inalloca(i32), i32)\n".to_owned(),
            "inalloca isn't on the last parameter!",
        ),
        (
            call("declare void @g(i32)", "call void @g(i32 immarg 1)"),
            "immarg attribute only applies to intrinsics",
        ),
        // An indirect callee is no intrinsic either.
        (
            "define void @h(ptr %g) {\n  call void %g(i32 immarg 1)\n  ret void\n}\n".to_owned(),
            "immarg attribute only applies to intrinsics",
        ),
        (
            call(
                "declare void @g(ptr)",
                "call void @g(ptr elementtype(i32) %p)",
            ),
            "Attribute 'elementtype' can only be applied to intrinsics and inline asm.",
        ),
        (
            call(
                "declare void @g(ptr, ptr)",
                "call void @g(ptr sret(i32) %p, ptr sret(i32) %p)",
            ),
            "Cannot have multiple 'sret' parameters!",
        ),
        (
            call(
                "declare void @v(...)",
                "call void (...) @v(ptr sret(i32) %p)",
            ),
            "Attribute 'sret' cannot be used for vararg call arguments!",
        ),
        (
            call(
                "declare void @v(...)",
                "call void (...) @v(ptr inalloca(i32) %p, i32 1)",
            ),
            "inalloca isn't on the last argument!",
        ),
        (
            call(
                "declare void @v(ptr, ...)",
                "call void (ptr, ...) @v(ptr nest %p, ptr nest %p)",
            ),
            "More than one parameter has attribute nest!",
        ),
        (
            call(
                "declare i32 @v(...)",
                "%r = call i32 (...) @v(i64 returned %x)",
            ),
            "Incompatible argument and return types for 'returned' attribute",
        ),
    ];
    for (source, message) in &cases {
        let module = parse_module(source).expect("parse parameter attributes");
        let errors = verify_module(&module).expect_err(message);
        assert!(
            errors
                .iter()
                .any(|error| error.to_string().contains(message)),
            "{source}: {errors:?}"
        );
    }
    for source in [
        "declare void @llvm.foo(i32 immarg)\n".to_owned(),
        "declare void @f(i32, ptr sret(i32))\n".to_owned(),
        "declare <2 x i32> @f(<4 x i16> returned)\n".to_owned(),
        "declare ptr @f(ptr returned, ptr nest)\n".to_owned(),
        "declare void @f(i32, ptr inalloca(i32))\n".to_owned(),
        "define void @h(ptr %p) {\n  call void asm \"\", \"=*m\"(ptr elementtype(i32) %p)\n  ret void\n}\n"
            .to_owned(),
        // divergence D-0020: C++ crashes on a variadic inalloca argument.
        call("declare void @v(...)", "call void (...) @v(i32 1, ptr inalloca(i32) %p)"),
        // visitCallBrInst never reaches the attribute checks of a call.
        "define void @f(ptr %p) {\n  callbr void asm \"\", \"r,r,!i\"(ptr nest %p, ptr nest %p) \
         to label %a [label %b]\na:\n  ret void\nb:\n  ret void\n}\n"
            .to_owned(),
        "define void @f() {\n  callbr void asm \"\", \"r,!i\"(i32 immarg 1) \
         to label %a [label %b]\na:\n  ret void\nb:\n  ret void\n}\n"
            .to_owned(),
    ] {
        roundtrip(&source);
    }
    // LLParser::parseFunctionHeader rejects sret on the first parameter of a
    // function that returns a value, at the return type.
    let error =
        parse_module("declare i32 @f(ptr sret(i32))\n").expect_err("sret with a return value");
    assert_eq!(
        error.message,
        "functions with 'sret' argument must return void"
    );
    assert_eq!(error.span.expect("a located error").start, 8);
}

/// UpgradeIntrinsicFunction replaces the attributes of an intrinsic's
/// declaration before the verifier runs, so none it was written with counts.
#[test]
fn an_intrinsic_declaration_keeps_only_the_intrinsics_attributes() {
    for (written, kept) in [
        (
            "declare i64 @llvm.objectsize.i64.p0(ptr returned, i1, i1, i1)",
            "declare i64 @llvm.objectsize.i64.p0(ptr, i1 immarg, i1 immarg, i1 immarg) #0",
        ),
        (
            "declare ptr @llvm.ptrmask.p0.i64(ptr nest, i64 sret(i32)) \"k\"=\"v\"",
            "declare ptr @llvm.ptrmask.p0.i64(ptr, i64) #0",
        ),
        (
            "declare void @llvm.memcpy.p0.p0.i64(ptr nest, ptr nest, i64, i1 immarg)",
            "declare void @llvm.memcpy.p0.p0.i64(ptr noalias writeonly captures(none), \
             ptr noalias readonly captures(none), i64, i1 immarg) #0",
        ),
        (
            "declare ptr @llvm.returnaddress.p0(i32) allocsize(4) vscale_range(0,3)",
            "declare ptr @llvm.returnaddress.p0(i32 immarg) #0",
        ),
        // The range is as wide as the type it is on, written or not.
        (
            "declare range(i8 -1, 2) i8 @llvm.ucmp.i8.i64(i64, i64)",
            "declare range(i8 -1, 2) i8 @llvm.ucmp.i8.i64(i64, i64) #0",
        ),
        (
            "declare <2 x i16> @llvm.scmp.v2i16.v2i64(<2 x i64>, <2 x i64>)",
            "declare range(i16 -1, 2) <2 x i16> @llvm.scmp.v2i16.v2i64(<2 x i64>, <2 x i64>) #0",
        ),
    ] {
        let printed = roundtrip(&format!("{written}\n"));
        assert!(printed.contains(kept), "{written}:\n{printed}");
        assert!(!printed.contains("\"k\""), "{printed}");
    }
}

/// LLParser::parseFunctionHeader checks the linkage at the header's first
/// token before anything after the return type, and `builtin` at the
/// attribute before `sret`.
#[test]
fn function_headers_fail_like_parse_function_header() {
    for (source, message, start) in [
        (
            "declare private i32 @g(ptr sret(i32))\n",
            "invalid linkage for function declaration",
            8,
        ),
        (
            "declare available_externally hidden void @g()\n",
            "invalid linkage for function declaration",
            8,
        ),
        (
            "define extern_weak void @g() {\n  ret void\n}\n",
            "invalid linkage for function definition",
            7,
        ),
        (
            "define common void @g() {\n  ret void\n}\n",
            "invalid function linkage type",
            7,
        ),
        (
            "declare appending void @g()\n",
            "invalid function linkage type",
            8,
        ),
        (
            "declare i32 @g(ptr sret(i32)) builtin\n",
            "'builtin' attribute not valid on function",
            30,
        ),
    ] {
        let error = parse_module(source).expect_err(message);
        assert_eq!(error.message, message, "{source}");
        assert_eq!(
            error.span.expect("a located error").start,
            start,
            "{source}"
        );
    }
    roundtrip("declare extern_weak void @g()\n");
}

/// ConstantStruct, ConstantArray and ConstantVector::get turn an aggregate
/// of only undef or only poison elements into undef or poison.
#[test]
fn uniform_undef_and_poison_aggregates_are_undef_and_poison() {
    let printed = roundtrip(
        "@a = global <2 x i32> <i32 undef, i32 undef>
@b = global { i32, float } { i32 poison, float poison }
@c = global [2 x [2 x i32]] [[2 x i32] [i32 undef, i32 undef], [2 x i32] undef]
@d = global { i32, ptr } { i32 undef, ptr poison }
@e = global i64 bitcast (<2 x i32> <i32 undef, i32 undef> to i64)
@f = global i256 bitcast (<2 x fp128> <fp128 0.0, fp128 0.0> to i256)
",
    );
    for line in [
        "@a = global <2 x i32> undef\n",
        "@b = global { i32, float } poison\n",
        "@c = global [2 x [2 x i32]] undef\n",
        "@d = global { i32, ptr } { i32 undef, ptr poison }\n",
        "@e = global i64 undef\n",
        "@f = global i256 0\n",
    ] {
        assert!(printed.contains(line), "{line}{printed}");
    }
}

/// `APFloat` holds an x87 unnormal as a NaN and a pseudo-denormal as the
/// value with exponent field one, so a constant's bits change when it is
/// read. All-ones values above 128 bits stay expressions.
#[test]
fn bitcasts_of_x87_encodings_and_wide_all_ones_fold_like_llvm() {
    // C++ prints the pseudo-infinity as snan(0x0) and reads that back with a
    // payload, so `roundtrip` does not apply.
    let module = parse_module("@c = global x86_fp80 0xK3FFF0000000000000000\n").expect("parse");
    assert!(print_module(&module).contains("@c = global x86_fp80 +snan(0x0)\n"));
    let printed = roundtrip(
        "@a = global i80 bitcast (x86_fp80 0xK00010000000000000001 to i80)
@b = global i80 bitcast (x86_fp80 0xK00008000000000000000 to i80)
@d = global x86_fp80 bitcast (i80 18446744073709551617 to x86_fp80)
@e = global i256 bitcast (<4 x i64> splat (i64 -1) to i256)
@f = global i128 bitcast (<1 x ppc_fp128> <ppc_fp128 0xM3FF00000000000000000000000000000> to i128)
",
    );
    for line in [
        "@a = global i80 604444463063240877801473\n",
        "@b = global i80 27670116110564327424\n",
        "@d = global x86_fp80 +snan(0x1)\n",
        "@e = global i256 bitcast (<4 x i64> splat (i64 -1) to i256)\n",
        "@f = global i128 4607182418800017408\n",
    ] {
        assert!(printed.contains(line), "{line}{printed}");
    }
}

/// LLParser checks the arguments of a call, invoke or callbr against an
/// explicit function type, with these messages and locations.
#[test]
fn explicit_call_types_check_their_arguments() {
    const PERSONALITY: &str = "declare i32 @personality(...)\n";
    let invoke = |call: &str| {
        format!(
            "{PERSONALITY}define void @f(ptr %fp) personality ptr @personality {{\n\
  {call} to label %ok unwind label %bad\n\
ok:\n\
  ret void\n\
bad:\n\
  %lp = landingpad {{ ptr, i32 }} cleanup\n\
  ret void\n\
}}\n"
        )
    };
    let call = |call: &str| format!("define void @f(ptr %fp) {{\n  {call}\n  ret void\n}}\n");
    // (source, message, the last text in the source the error points at)
    let cases = [
        // A capture through the return of a non-variadic call's extra
        // argument is not a variadic argument: the call itself is wrong.
        (
            call("call void (i32) %fp(i32 0, ptr captures(ret: address) %fp)"),
            "too many arguments specified",
            "ptr captures",
        ),
        (
            call("call void (i32) %fp(i32 0, ptr %fp)"),
            "too many arguments specified",
            "ptr %fp)",
        ),
        (
            call("call void (i32) %fp(i64 0)"),
            "argument is not of expected type 'i32'",
            "i64 0",
        ),
        (
            call("call void (i32) %fp(metadata !{})"),
            "argument is not of expected type 'i32'",
            "metadata",
        ),
        (
            call("call void (i32, i32) %fp(i32 0)"),
            "not enough parameters specified for call",
            "void (i32, i32)",
        ),
        (
            call("call void (i32, ...) %fp()"),
            "not enough parameters specified for call",
            "void (i32, ...)",
        ),
        // After `tail`, the call's location is the `call` keyword.
        (
            call("tail call void (i32, i32) %fp(i32 0)"),
            "not enough parameters specified for call",
            "call void",
        ),
        (
            invoke("invoke void (i32) %fp(i32 0, i32 1)"),
            "too many arguments specified",
            "i32 1",
        ),
        (
            invoke("invoke void (i32) %fp()"),
            "not enough parameters specified for call",
            "void (i32) %fp()",
        ),
        (
            "define void @f(ptr %fp) {\n  callbr void (i32) %fp(i32 0, i32 1) to label %a []\n\
a:\n  ret void\n}\n"
                .to_string(),
            "too many arguments specified",
            "i32 1",
        ),
    ];
    for (source, message, at) in &cases {
        let error = parse_module(source).expect_err("the call must not parse");
        assert_eq!(error.message, *message, "{source}");
        let span = error.span.expect("a located error");
        assert_eq!(
            span.start as usize,
            source.rfind(at).expect("location text"),
            "{source}"
        );
    }
    for source in [
        // Without an explicit type, the arguments give the call its type.
        "declare void @g(i32)\n\
define void @f(ptr %p) {\n\
  call void @g(i32 0, ptr %p)\n\
  ret void\n\
}\n",
        "define void @f(ptr %fp) {\n\
  call void (i32, ...) %fp(i32 1, i64 2, ptr %fp)\n\
  ret void\n\
}\n",
        // The ctlz upgrade adds the flag to an explicit type too.
        "define i32 @f(i32 %x) {\n\
  %r = call i32 (i32) @llvm.ctlz.i32(i32 %x)\n\
  ret i32 %r\n\
}\n\
declare i32 @llvm.ctlz.i32(i32)\n",
    ] {
        roundtrip(source);
    }
}

/// Verifier::visitCallBase checks IR built in memory the same way.
#[test]
fn verifier_checks_call_arguments_against_the_function_type() {
    let source = "define void @f(ptr %fp) {\n\
  call void (i32, ptr) %fp(i32 0, ptr captures(ret: address) %fp)\n\
  ret void\n\
}\n";
    let cases: [(fn(&mut llvm_rust_ir::Module) -> llvm_rust_ir::TypeId, &str); 3] = [
        (
            |module| {
                let void = module.types.void();
                let i32_ty = module.types.int(32);
                module.types.function(void, vec![i32_ty], false)
            },
            "Incorrect number of arguments passed to called function!",
        ),
        (
            |module| {
                let void = module.types.void();
                let i32_ty = module.types.int(32);
                module
                    .types
                    .function(void, vec![i32_ty, i32_ty, i32_ty], true)
            },
            "Called function requires more parameters than were provided!",
        ),
        (
            |module| {
                let void = module.types.void();
                let i32_ty = module.types.int(32);
                module.types.function(void, vec![i32_ty, i32_ty], false)
            },
            "Call parameter type does not match function signature!",
        ),
    ];
    for (fn_ty, message) in cases {
        let mut module = parse_module(source).expect("parse call module");
        let fn_ty = fn_ty(&mut module);
        let mut rewrote = false;
        for function in module.functions.values_mut() {
            for instruction in function.insts.values_mut() {
                if let InstKind::Call { data, .. } = &mut instruction.kind {
                    data.fn_ty = fn_ty;
                    rewrote = true;
                }
            }
        }
        assert!(rewrote, "expected a call instruction");
        let errors = verify_module(&module).expect_err(message);
        assert_eq!(
            errors
                .iter()
                .map(|error| error.message.as_str())
                .collect::<Vec<_>>(),
            [message],
            "{errors:?}"
        );
    }
}

/// AutoUpgrade.cpp `UpgradeInstructionMetadata` (upstream test
/// Bitcode/upgrade-alias-scope-domains.ll): a domain without the `i1`
/// disjoint flag gets `i1 false`, keeping its identity, and only through the
/// scope lists that instructions use.
#[test]
fn alias_scope_domains_gain_a_disjoint_flag() {
    let source = r#"
define void @f(ptr %p, ptr %q) {
  call void @llvm.experimental.noalias.scope.decl(metadata !0)
  %v = load i8, ptr %p, !alias.scope !0, !noalias !3
  store i8 %v, ptr %q, !alias.scope !6, !noalias !9
  ret void
}

declare void @llvm.experimental.noalias.scope.decl(metadata)

!named = !{!5}
!0 = !{!1}
!1 = distinct !{!1, !2, !"self-referential scope"}
!2 = distinct !{!2, !"self-referential domain"}
!3 = !{!4}
!4 = !{!"named scope", !5}
!5 = !{!"named domain"}
!6 = !{!7}
!7 = distinct !{!"same name", !8}
!8 = distinct !{!"same domain name"}
!9 = !{!10}
!10 = distinct !{!"same name", !11}
!11 = distinct !{!"same domain name", i1 true}
"#;
    let printed = roundtrip(source);
    let lines: Vec<&str> = printed.lines().collect();
    for expected in [
        r#"!{!"named domain"}"#,
        r#"!{!"named domain", i1 false}"#,
        r#", i1 false, !"self-referential domain"}"#,
        r#"distinct !{!"same domain name", i1 false}"#,
        r#"distinct !{!"same domain name", i1 true}"#,
    ] {
        assert_eq!(
            lines.iter().filter(|line| line.ends_with(expected)).count(),
            1,
            "{expected}\n{printed}"
        );
    }
    // The upgraded self-referential domain still names itself.
    let domain = lines
        .iter()
        .find(|line| line.ends_with(r#", i1 false, !"self-referential domain"}"#))
        .expect("upgraded domain");
    let (slot, body) = domain.split_once(" = ").expect("numbered node");
    assert_eq!(
        body,
        format!("distinct !{{{slot}, i1 false, !\"self-referential domain\"}}")
    );
    assert!(printed.contains("!named = !{"), "{printed}");
}

/// C++ verifies a module with debug info before it upgrades the domains,
/// and aborts (divergence D-0011). Rust upgrades them as it does without
/// debug info.
#[test]
fn alias_scope_domains_upgrade_in_a_module_with_debug_info() {
    let source = r#"
define void @f(ptr %p) {
  %v = load i8, ptr %p, !alias.scope !0
  ret void
}

!llvm.module.flags = !{!3}
!0 = !{!1}
!1 = distinct !{!1, !2, !"scope"}
!2 = distinct !{!2, !"domain"}
!3 = !{i32 2, !"Debug Info Version", i32 3}
"#;
    let printed = roundtrip(source);
    assert!(
        printed
            .lines()
            .any(|line| line.ends_with(r#", i1 false, !"domain"}"#)),
        "{printed}"
    );
    assert_eq!(printed.matches(r#"!"domain""#).count(), 1, "{printed}");
}

/// C++ fails an assertion when a type's `specification` is a forward
/// reference, which is how C++ itself numbers it (divergence D-0013). Rust
/// reads it and prints what C++ prints.
#[test]
fn composite_specification_may_be_a_forward_reference() {
    let source = r#"@g = global i32 0, !type !0

!0 = !DICompositeType(tag: DW_TAG_array_type, specification: !1)
!1 = !DICompositeType(tag: DW_TAG_structure_type, name: "S")
"#;
    let printed = roundtrip(source);
    assert!(printed.ends_with(source), "{printed}");
}

/// C++ casts each element of a composite type to a debug-info node while
/// verifying it, and fails an assertion on any other node (divergence D-0014).
/// Rust checks only the elements tuple, as the C++ checks do.
#[test]
fn composite_elements_that_are_not_debug_nodes_verify() {
    let source = r#"!named = !{!0}

!0 = !DICompositeType(tag: DW_TAG_structure_type, name: "C", elements: !1)
!1 = !{!2}
!2 = !{i32 1}
"#;
    let printed = roundtrip(source);
    assert!(printed.ends_with(source), "{printed}");
}

#[test]
fn verifier_rejects_aggregate_va_arg() {
    for ty in ["%struct.S", "{ i32 }", "[2 x i32]"] {
        let source = format!(
            "%struct.S = type {{ i32, i64 }}\n\
define void @f(ptr %ap) {{\n\
  %v = va_arg ptr %ap, {ty}\n\
  ret void\n\
}}\n"
        );
        let module = parse_module(&source).expect("parse aggregate va_arg");
        let errors = verify_module(&module).expect_err("aggregate va_arg must fail");
        assert!(
            errors
                .iter()
                .any(|error| error.to_string().contains("va_arg with an aggregate type")),
            "{errors:?}"
        );
    }
}

/// `LLParser::parseVAArg` takes any value as the list.
#[test]
fn va_arg_list_of_any_type() {
    let source = "define void @f(i32 %not_a_pointer) {\n  %v = va_arg i32 %not_a_pointer, i32\n  ret void\n}\n";
    assert!(roundtrip(source).contains("va_arg i32 %not_a_pointer, i32"));
}

#[test]
fn parser_rejects_invalid_constant_gep() {
    let source = r#"
@a = global i32 0
@b = global i32 getelementptr (i32, ptr @a, i64 1)
"#;
    parse_module(source).expect_err("invalid constant GEP must fail");

    let folded = r#"
@a = global i32 0
@b = global ptr getelementptr (i32, ptr @a)
"#;
    let module = parse_module(folded).expect("zero-index GEP folds to its pointer");
    assert_eq!(
        print_module(&module).matches("@b = global ptr @a").count(),
        1
    );
}

#[test]
fn blockaddress_and_indirectbr_roundtrip() {
    let source = r#"
@dispatch = global ptr blockaddress(@f, %case_a)

define void @f(i1 %c) {
entry:
  br i1 %c, label %case_a, label %case_b

case_a:
  br label %exit

case_b:
  br label %exit

exit:
  %target = phi ptr [ blockaddress(@f, %case_a), %case_a ], [ blockaddress(@f, %case_b), %case_b ]
  indirectbr ptr %target, [label %case_a, label %case_b]
}

define void @empty(ptr %target) {
entry:
  indirectbr ptr %target, []
}
"#;
    let printed = roundtrip(source);
    assert!(printed.contains("@dispatch = global ptr blockaddress(@f, %case_a)"));
    assert!(
        printed.contains(
            "%target = phi ptr [ blockaddress(@f, %case_a), %case_a ], [ blockaddress(@f, %case_b), %case_b ]"
        )
    );
    assert!(printed.contains("indirectbr ptr %target, [label %case_a, label %case_b]"));
    assert!(printed.contains("indirectbr ptr %target, []"));
}

#[test]
fn parser_rejects_unknown_blockaddress_block() {
    let source = r#"
@dispatch = global ptr blockaddress(@f, %missing)

define void @f() {
entry:
  ret void
}
"#;
    let error = parse_module(source).expect_err("a block that nothing defines");
    assert_eq!(error.message, "use of undefined value '%missing'");
}

#[test]
fn parser_rejects_non_pointer_blockaddress() {
    let source = r#"
define void @f() {
entry:
  ret void
}

@bad = global i32 blockaddress(@f, %entry)
"#;
    parse_module(source).expect_err("blockaddress must produce a pointer");
}

#[test]
fn parser_rejects_non_pointer_indirectbr_address() {
    let source = r#"
define void @f(i32 %target) {
entry:
  indirectbr i32 %target, []
}
"#;
    parse_module(source).expect_err("indirectbr address must be a pointer");
}

#[test]
fn aliases_and_ifuncs() {
    let source = r#"
@target = global i32 7, align 4
@arr = global [4 x i8] zeroinitializer, align 1
@alias_int = alias i32, ptr @target
@weak_alias = weak alias i32, ptr @target
@hidden_alias = hidden alias i32, ptr @target
@gep_alias = alias i8, getelementptr ([4 x i8], ptr @arr, i64 0, i64 2)
@tls_alias = thread_local(initialexec) alias i32, ptr @target

define void @f() {
  ret void
}

@alias_fn = alias void (), ptr @f
@foo = thread_local ifunc i32 (), ptr @resolver

define ptr @resolver() {
  ret ptr @impl
}

define i32 @impl() {
  ret i32 7
}
"#;
    let printed = roundtrip(source);
    let globals = printed.find("@target = global").expect("global");
    let aliases = printed.find("@alias_int = alias").expect("alias");
    let functions = printed.find("define void @f").expect("function");
    assert!(globals < aliases && aliases < functions);
    assert!(printed.contains("@weak_alias = weak alias i32, ptr @target"));
    assert!(printed.contains("@hidden_alias = hidden alias i32, ptr @target"));
    assert!(
        printed.contains("@gep_alias = alias i8, getelementptr ([4 x i8], ptr @arr, i64 0, i64 2)")
    );
    assert!(printed.contains("@tls_alias = thread_local(initialexec) alias i32, ptr @target"));
    assert!(printed.contains("@alias_fn = alias void (), ptr @f"));
    assert!(printed.contains("@foo = ifunc i32 (), ptr @resolver"));
}

#[test]
fn verifier_rejects_alias_to_declaration() {
    let source = r#"
@target = external global i32
@alias_int = alias i32, ptr @target
"#;
    let module = parse_module(source).expect("parse alias");
    verify_module(&module).expect_err("alias to a declaration must fail verification");
}

#[test]
fn rejects_alias_without_target() {
    let source = r#"
@alias_int = alias i32, ptr @missing
"#;
    let error = parse_module(source).expect_err("alias to a missing target");
    assert_eq!(error.message, "use of undefined value '@missing'");
}

#[test]
fn verifier_checks_ifunc_resolvers() {
    let bad_return = r#"
define i32 @resolver() {
  ret i32 0
}

@foo = ifunc i32 (), ptr @resolver
"#;
    let module = parse_module(bad_return).expect("parse ifunc");
    let errors = verify_module(&module).expect_err("resolver must return a pointer");
    assert!(
        errors
            .iter()
            .any(|error| error.to_string().contains("return a pointer"))
    );

    let bad_resolver = r#"
@g = global i32 1
@foo = ifunc i32 (), ptr @g
"#;
    let module = parse_module(bad_resolver).expect("parse ifunc");
    let errors = verify_module(&module).expect_err("resolver must be a function");
    assert!(
        errors
            .iter()
            .any(|error| error.to_string().contains("Function resolver"))
    );

    let declaration = r#"
declare ptr @resolver()

@foo = ifunc i32 (), ptr @resolver
"#;
    let module = parse_module(declaration).expect("parse ifunc");
    let errors = verify_module(&module).expect_err("resolver must be defined");
    assert!(
        errors
            .iter()
            .any(|error| error.to_string().contains("must be a definition"))
    );

    let through_alias = r#"
define ptr @impl() {
  ret ptr null
}

@resolver = alias ptr (), ptr @impl
@foo = ifunc i32 (), ptr @resolver
"#;
    let module = parse_module(through_alias).expect("parse ifunc alias resolver");
    verify_module(&module).expect("alias resolver should verify");
}

#[test]
fn verifier_checks_alias_linkage_and_interposition() {
    let interposable = r#"
@g = global i32 1
@first = alias i32, ptr @g
@second = alias i32, ptr @first
"#;
    let module = parse_module(interposable).expect("parse aliases");
    verify_module(&module).expect("alias to an interposable alias is allowed");

    let hidden_target = r#"
@g = global i32 1
@first = hidden alias i32, ptr @g
@second = alias i32, ptr @first
"#;
    let module = parse_module(hidden_target).expect("parse aliases");
    verify_module(&module).expect("hidden alias target is not interposable");

    let common = r#"
@g = global i32 1
@a = common alias i32, ptr @g
"#;
    let error = parse_module(common).expect_err("common alias linkage must fail");
    assert_eq!(error.message, "invalid linkage type for alias");
}

#[test]
fn comdat_selection_kinds_and_references() {
    let source = r#"
$any = comdat any
$exact = comdat exactmatch
$largest = comdat largest
$nodedup = comdat nodeduplicate
$samesize = comdat samesize
$"quoted name" = comdat any

@any = global i32 0, comdat
@exact = global i32 1, comdat($exact)
@largest = global i32 2, section ".data.largest", comdat($largest), align 8
@nodedup = global i32 3, comdat($nodedup)
@samesize = global i32 4, comdat($samesize)
@"quoted global" = global i32 5, comdat($"quoted name")

define void @f() comdat($any) {
  ret void
}

define void @g() comdat($largest) align 16 {
  ret void
}
"#;
    let printed = roundtrip(source);
    for expected in [
        "$any = comdat any",
        "$exact = comdat exactmatch",
        "$largest = comdat largest",
        "$nodedup = comdat nodeduplicate",
        "$samesize = comdat samesize",
        "$\"quoted name\" = comdat any",
        "@any = global i32 0, comdat",
        "@exact = global i32 1, comdat",
        "@largest = global i32 2, section \".data.largest\", comdat, align 8",
        "@\"quoted global\" = global i32 5, comdat($\"quoted name\")",
        "define void @f() comdat($any) {",
        "define void @g() comdat($largest) align 16 {",
    ] {
        assert!(
            printed.contains(expected),
            "missing `{expected}` in:\n{printed}"
        );
    }
}

#[test]
fn verifier_rejects_invalid_comdat_uses() {
    let undefined = r#"
@g = global i32 0, comdat($missing)
"#;
    let error = parse_module(undefined).expect_err("undefined comdat must fail");
    assert_eq!(error.message, "use of undefined comdat '$missing'");

    let declaration = r#"
$d = comdat any

@d = external global i32, comdat
"#;
    let module = parse_module(declaration).expect("parse comdat declaration");
    let errors = verify_module(&module).expect_err("declaration in comdat must fail");
    assert_eq!(errors[0].message, "Declaration may not be in a Comdat!");

    let function_declaration = r#"
$d = comdat any

declare void @d() comdat
"#;
    let module = parse_module(function_declaration).expect("parse comdat function declaration");
    let errors = verify_module(&module).expect_err("function declaration in comdat must fail");
    assert_eq!(errors[0].message, "Declaration may not be in a Comdat!");

    let common = r#"
$c = comdat any

@c = common global i32 0, comdat
"#;
    let module = parse_module(common).expect("parse common comdat global");
    let errors = verify_module(&module).expect_err("common global in comdat must fail");
    assert!(
        errors
            .iter()
            .any(|error| error.to_string().contains("'common' global"))
    );

    let duplicate = "$d = comdat any\n$d = comdat exactmatch\n";
    assert!(
        parse_module(duplicate).is_err(),
        "duplicate comdat must fail"
    );

    let alias = "$c = comdat any\n@g = global i32 0\n@a = alias i32, ptr @g, comdat\n";
    assert!(
        parse_module(alias).is_err(),
        "alias comdat must fail to parse"
    );
}

#[test]
fn data_layout_drives_default_instruction_alignments() {
    let source = r#"
target datalayout = "e-m:e-i64:32-f64:64-n8:16:32-S128"

define void @f() {
entry:
  %a = alloca i64
  %b = alloca { i64 }
  %l = load i64, ptr %a
  store i64 %l, ptr %a
  ret void
}
"#;
    let module = parse_module(source).expect("parse data layout module");
    let text = print_module(&module);
    assert!(text.contains("%a = alloca i64, align 4"), "{text}");
    assert!(text.contains("%b = alloca { i64 }, align 8"), "{text}");
    assert!(text.contains("%l = load i64, ptr %a, align 4"), "{text}");
    assert!(text.contains("store i64 %l, ptr %a, align 4"), "{text}");
}

#[test]
fn data_layout_canonicalization_matches_llvm_target_rules() {
    // UpgradeDataLayoutString, which the bitcode reader applies.
    assert_eq!(
        canonicalize_data_layout(
            "e-m:e-p:32:32-i64:64-n8:16:32-S128",
            Some("i386-unknown-linux-gnu")
        ),
        "e-m:e-p:32:32-p270:32:32-p271:32:32-p272:64:64-i64:64-i128:128-n8:16:32-S128"
    );
    assert_eq!(
        canonicalize_data_layout(
            "e-m:e-p:32:32-i64:64-n32-S128",
            Some("riscv32-unknown-linux-gnu")
        ),
        "e-m:e-p:32:32-i64:64-n32-S128"
    );

    // LLParser does not upgrade: textual IR keeps the layout it spells.
    let x86 = r#"
target datalayout = "e-m:e-p:32:32-i64:64-n8:16:32-S128"
target triple = "i386-unknown-linux-gnu"
"#;
    let module = parse_module(x86).expect("parse x86 module");
    let text = print_module(&module);
    assert!(
        text.contains(r#"target datalayout = "e-m:e-p:32:32-i64:64-n8:16:32-S128""#),
        "{text}"
    );
}

#[test]
fn block_label_numbering_matches_llvm() {
    let source = r#"
define i32 @test1(i32 %X) {
  %1 = alloca i32
  br label %2
  br label %3

3:
  br label %"2"

"2":
  br label %-3

-3:
  br label %-N-

-N-:
  br label %$N

$N:
  %4 = add i32 1, 1
  ret i32 %4
}
"#;
    let printed = roundtrip(source);
    assert!(printed.contains("br label %2\n\n2:"), "{printed}");
    assert!(
        printed.contains("2:                                                ; preds = %0"),
        "{printed}"
    );
    assert!(
        printed.contains("3:                                                ; preds = %2"),
        "{printed}"
    );
    assert!(printed.contains(r#"br label %"2""#), "{printed}");
    assert!(
        printed.contains(r#""2":                                              ; preds = %3"#),
        "{printed}"
    );
    assert!(printed.contains("%4 = add i32 1, 1"), "{printed}");
}

#[test]
fn data_layout_aligns_pointers_vectors_and_allocas() {
    let source = r#"
target datalayout = "e-p:128:64-p1:32:16-i32:64-i64:32:64"
define void @f(ptr %p, ptr addrspace(1) %q, ptr addrspace(2) %r) {
entry:
  %v = load <4 x i32>, ptr %p
  %a = alloca i64
  %l = load i64, ptr %a
  %s = alloca { i64 }
  %x = load ptr, ptr %p
  %y = load ptr addrspace(1), ptr addrspace(1) %q
  %z = load ptr addrspace(2), ptr addrspace(2) %r
  ret void
}
"#;
    let printed = roundtrip(source);
    assert!(
        printed.contains("%v = load <4 x i32>, ptr %p, align 16"),
        "{printed}"
    );
    assert!(printed.contains("%a = alloca i64, align 8"), "{printed}");
    assert!(
        printed.contains("%l = load i64, ptr %a, align 4"),
        "{printed}"
    );
    assert!(
        printed.contains("%s = alloca { i64 }, align 8"),
        "{printed}"
    );
    assert!(
        printed.contains("%x = load ptr, ptr %p, align 8"),
        "{printed}"
    );
    assert!(
        printed.contains("%y = load ptr addrspace(1), ptr addrspace(1) %q, align 2"),
        "{printed}"
    );
    assert!(
        printed.contains("%z = load ptr addrspace(2), ptr addrspace(2) %r, align 8"),
        "{printed}"
    );
}

/// DataLayout::parsePointerSpec: a name in parentheses may follow the number
/// of an address space, and the last specification of one wins.
#[test]
fn named_address_spaces_have_their_own_layout() {
    let printed = roundtrip(
        "target datalayout = \"e-p1(global):32:32-p2:64:64-p2:16:16\"\n\
         define void @f(ptr addrspace(1) %p) {\n  %a = load ptr addrspace(1), ptr addrspace(1) %p\n  \
         %b = load ptr addrspace(2), ptr addrspace(1) %p\n  ret void\n}\n",
    );
    assert!(
        printed.contains("%a = load ptr addrspace(1), ptr addrspace(1) %p, align 4\n"),
        "{printed}"
    );
    assert!(
        printed.contains("%b = load ptr addrspace(2), ptr addrspace(1) %p, align 2\n"),
        "{printed}"
    );
    // An empty layout is none.
    let printed = roundtrip("target datalayout = \"\"\n@g = global i32 0\n");
    assert!(!printed.contains("datalayout"), "{printed}");
    let error = parse_module("target triple = 5\n").expect_err("a number for a string");
    assert_eq!(error.message, "expected string constant");
}

#[test]
fn vector_alignment_uses_explicit_vector_spec() {
    let source = r#"
target datalayout = "e-i32:64-v128:32"
define void @f(ptr %p) {
entry:
  %v = load <4 x i32>, ptr %p
  ret void
}
"#;
    let printed = roundtrip(source);
    assert!(
        printed.contains("%v = load <4 x i32>, ptr %p, align 4"),
        "{printed}"
    );
}

#[test]
fn operand_bundles_accept_forward_values_and_later_functions() {
    let source = r#"
declare void @g()

define void @caller(i1 %c) {
entry:
  br label %def

use:
  call void @g() [
    "tag"(
      ptr @later,
      i32 %x
    )
  ]
  ret void

def:
  %x = add i32 1, 2
  br label %use
}

declare void @later()
"#;
    let printed = roundtrip(source);
    assert!(
        printed.contains(r#""tag"(ptr @later, i32 %x)"#),
        "{printed}"
    );
}

#[test]
fn operand_bundle_types_are_declared() {
    let source = r#"
%T = type { i32 }
declare void @g()
define void @f() {
entry:
  call void @g() [ "tag"(%T zeroinitializer) ]
  ret void
}
"#;
    let printed = roundtrip(source);
    assert!(printed.contains("%T = type { i32 }"), "{printed}");
    assert!(
        printed.contains(r#""tag"(%T zeroinitializer)"#),
        "{printed}"
    );
}

#[test]
fn blockaddress_uses_slot_aware_block_labels() {
    let source = r#"
define void @f() {
entry:
  br label %"2"

"2":
  ret void
}

define void @g() {
entry:
  %x = add i32 1, 2
  br label %2

2:
  ret void
}

@quoted = global ptr blockaddress(@f, %"2")
@slot = global ptr blockaddress(@g, %2)
"#;
    let printed = roundtrip(source);
    assert!(printed.contains(r#"blockaddress(@f, %"2")"#), "{printed}");
    assert!(printed.contains("blockaddress(@g, %0)"), "{printed}");
}

#[test]
fn cleanupret_unwind_uses_slot_numbers() {
    let source = r#"
declare void @may_throw()
declare i32 @__CxxFrameHandler3(...)
declare void @dtor(ptr)

define void @f() personality ptr @__CxxFrameHandler3 {
entry:
  invoke void @may_throw() to label %cont unwind label %dispatch

dispatch:
  %cs = catchswitch within none [label %catch] unwind label %cleanup

catch:
  %cp = catchpad within %cs [ptr null, i32 64, ptr null]
  catchret from %cp to label %cont

cleanup:
  %1 = cleanuppad within none [ptr @dtor]
  cleanupret from %1 unwind label %5

5:
  %6 = cleanuppad within none []
  cleanupret from %6 unwind to caller

cont:
  ret void
}
"#;
    let printed = roundtrip(source);
    assert!(
        printed.contains("cleanupret from %0 unwind label %1"),
        "{printed}"
    );
}

#[test]
fn byte_escapes_survive_bundle_and_syncscope_names() {
    let source = r#"
declare void @g()
define void @f() {
entry:
  call void @g() [ "\FF"(i32 1) ]
  fence syncscope("\FE") seq_cst
  ret void
}
"#;
    let printed = roundtrip(source);
    assert!(printed.contains(r#""\FF"(i32 1)"#), "{printed}");
    assert!(printed.contains(r#"syncscope("\FE")"#), "{printed}");
}

#[test]
fn packed_struct_accesses_use_byte_abi_alignment() {
    let source = r#"
target datalayout = "e-a:64:64"
define void @f(ptr %p) {
  %v = load <{ i32, i8 }>, ptr %p
  store <{ i32, i8 }> zeroinitializer, ptr %p
  ret void
}
"#;
    let printed = roundtrip(source);
    assert!(
        printed.contains("load <{ i32, i8 }>, ptr %p, align 1"),
        "{printed}"
    );
    assert!(
        printed.contains("store <{ i32, i8 }> zeroinitializer, ptr %p, align 1"),
        "{printed}"
    );
}

#[test]
fn wide_integer_allocas_use_largest_integer_alignment() {
    let source = r#"
define void @f() {
  %a = alloca i128
  %b = alloca { i128 }
  ret void
}
"#;
    let printed = roundtrip(source);
    assert!(printed.contains("alloca i128, align 8"), "{printed}");
    assert!(printed.contains("alloca { i128 }, align 8"), "{printed}");
}

#[test]
fn alloca_of_recursive_struct_is_a_parse_error() {
    let source = r#"
%T = type { %T }
define void @f() {
  %p = alloca %T
  ret void
}
"#;
    // C++ rejects %T as its body is set, before the alloca.
    let error = parse_module(source).expect_err("recursive alloca must fail");
    assert!(
        error
            .message
            .contains("identified structure type 'T' is recursive"),
        "{error}"
    );
}

#[test]
fn bundle_forward_declaration_preserves_address_space() {
    let source = r#"
declare void @g()
define void @f() {
  call void @g() [ "tag"(ptr addrspace(1) @later) ]
  ret void
}
declare void @later() addrspace(1)
"#;
    let printed = roundtrip(source);
    assert!(
        printed.contains(r#"call void @g() [ "tag"(ptr addrspace(1) @later) ]"#),
        "{printed}"
    );
    assert!(
        printed.contains("declare void @later() addrspace(1)"),
        "{printed}"
    );
}

#[test]
fn bundle_forward_declaration_rejects_address_space_mismatch() {
    let source = r#"
declare void @g()
define void @f() {
  call void @g() [ "tag"(ptr @later) ]
  ret void
}
declare void @later() addrspace(1)
"#;
    let error = parse_module(source).expect_err("address space mismatch must fail");
    assert_eq!(
        error.message,
        "invalid forward reference to function 'later' with wrong type: \
         expected 'ptr addrspace(1)' but was 'ptr'"
    );
}

#[test]
fn quoted_named_type_in_attribute_keeps_its_definition() {
    let source = r#"
%"a b" = type { i64 }
declare void @take(ptr byval(%"a b"))
"#;
    let printed = roundtrip(source);
    assert!(printed.contains(r#"%"a b" = type { i64 }"#), "{printed}");
    assert!(printed.contains(r#"ptr byval(%"a b")"#), "{printed}");
}

#[test]
fn shared_struct_alloca_is_checked_once() {
    let mut source = String::from("%T0 = type {}\n");
    for index in 1..=40 {
        let prev = index - 1;
        source.push_str(&format!("%T{index} = type {{ %T{prev}, %T{prev} }}\n"));
    }
    source.push_str("define void @f() {\nentry:\n  %p = alloca %T40\n  ret void\n}\n");
    let module = parse_module(&source).expect("parse shared struct alloca");
    assert!(print_module(&module).contains("alloca %T40"));
}

#[test]
fn spirv_image_alloca_is_sized() {
    let source = r#"
define void @f() {
entry:
  %p = alloca target("spirv.Image", void, 1, 0, 0, 0, 0, 0, 0), align 8
  ret void
}
"#;
    let module = parse_module(source).expect("parse spirv.Image alloca");
    assert!(
        print_module(&module)
            .contains("alloca target(\"spirv.Image\", void, 1, 0, 0, 0, 0, 0, 0), align 8")
    );
}

#[test]
fn spirv_image_loads_use_pointer_alignment() {
    let source = r#"
target datalayout = "e-p:32:32"

define void @f(ptr %p) {
entry:
  %v = load target("spirv.Image", void, 1, 0, 0, 0, 0, 0, 0), ptr %p
  store target("spirv.Image", void, 1, 0, 0, 0, 0, 0, 0) %v, ptr %p
  ret void
}
"#;
    let module = parse_module(source).expect("parse spirv.Image load");
    verify_module(&module).expect("image load should verify");
    let printed = print_module(&module);
    assert_eq!(printed.matches("align 4").count(), 2, "{printed}");
}

#[test]
fn unsized_target_extension_alloca_is_rejected() {
    let source = r#"
define void @f() {
entry:
  %p = alloca target("spirv.Literal"), align 8
  ret void
}
"#;
    // With an alignment, LLParser leaves the size to the Verifier.
    let module = parse_module(source).expect("an aligned alloca parses");
    let errors = verify_module(&module).expect_err("an unsized alloca");
    assert!(
        errors
            .iter()
            .any(|error| error.message == "Cannot allocate unsized type"),
        "{errors:?}"
    );
}

#[test]
fn atomic_target_extension_types_are_rejected() {
    let source = r#"
define void @f(ptr %p) {
entry:
  %v = load target("spirv.Image", void, 1, 0, 0, 0, 0, 0, 0), ptr %p, align 8
  %a = load atomic target("spirv.Image", void, 1, 0, 0, 0, 0, 0, 0), ptr %p monotonic, align 8
  store atomic target("spirv.Image", void, 1, 0, 0, 0, 0, 0, 0) %v, ptr %p monotonic, align 8
  %c = cmpxchg ptr %p, target("spirv.Image", void, 1, 0, 0, 0, 0, 0, 0) %v, target("spirv.Image", void, 1, 0, 0, 0, 0, 0, 0) %v monotonic monotonic, align 8
  ret void
}
"#;
    let module = parse_module(source).expect("parse atomic target extensions");
    let errors = verify_module(&module).expect_err("atomic target extensions must fail");
    assert_eq!(errors.len(), 3, "{errors:?}");
}

/// C++ lays `amdgcn.named.barrier` out as an `i8`, so a load of it is
/// byte-aligned even where vectors take their element's alignment.
#[test]
fn named_barrier_load_uses_its_byte_layout() {
    let source = "target datalayout = \"e-i32:64-ve\"\n\
define void @f(ptr %p) {\n\
entry:\n\
  %v = load target(\"amdgcn.named.barrier\", 1), ptr %p\n\
  ret void\n\
}\n";
    let module = parse_module(source).expect("parse target barrier load");
    let text = print_module(&module);
    assert!(text.contains("named.barrier"), "{text}");
    assert!(text.contains("align 1\n"), "{text}");
}

#[test]
fn ve_vector_loads_use_element_alignment() {
    let float_source = "target datalayout = \"e-i32:64-ve\"\n\
define <1 x float> @f(ptr %p) {\n\
entry:\n\
  %v = load <1 x float>, ptr %p\n\
  ret <1 x float> %v\n\
}\n";
    let module = parse_module(float_source).expect("parse float vector load");
    let text = print_module(&module);
    assert!(text.contains("load <1 x float>, ptr %p, align 4"), "{text}");

    let pointer_source = "target datalayout = \"e-p:64:64-p1:32:32-ve\"\n\
define <1 x ptr addrspace(1)> @f(ptr %p) {\n\
entry:\n\
  %v = load <1 x ptr addrspace(1)>, ptr %p\n\
  ret <1 x ptr addrspace(1)> %v\n\
}\n";
    let module = parse_module(pointer_source).expect("parse pointer vector load");
    let text = print_module(&module);
    assert!(
        text.contains("load <1 x ptr addrspace(1)>, ptr %p, align 4"),
        "{text}"
    );

    let override_source = "target datalayout = \"e-f32:64-f32:32-ve\"\n\
define <1 x float> @f(ptr %p) {\n\
entry:\n\
  %v = load <1 x float>, ptr %p\n\
  ret <1 x float> %v\n\
}\n";
    let module = parse_module(override_source).expect("parse float override load");
    let text = print_module(&module);
    assert!(text.contains("load <1 x float>, ptr %p, align 4"), "{text}");
}

#[test]
fn layout_spellings_use_last_matching_entry_for_implicit_alignment() {
    let source = "target datalayout = \"e-p0:32:32-p0:32:64-p:32:32-f32:32-f32:64-f032:32-a:64:64-a0:32:32\"\n\
%S = type { i32 }\n\
define ptr @p_load(ptr %p) {\n\
entry:\n\
  %v = load ptr, ptr %p\n\
  ret ptr %v\n\
}\n\
define float @f_load(ptr %p) {\n\
entry:\n\
  %v = load float, ptr %p\n\
  ret float %v\n\
}\n\
define void @s_alloca() {\n\
entry:\n\
  %v = alloca %S\n\
  ret void\n\
}\n";
    let module = parse_module(source).expect("parse spelling layout");
    let text = print_module(&module);
    assert!(text.contains("load ptr, ptr %p, align 4"), "{text}");
    assert!(text.contains("load float, ptr %p, align 4"), "{text}");
    assert!(text.contains("alloca %S, align 4"), "{text}");
}

#[test]
fn pointer_width_and_flags_feed_implicit_alignment() {
    let nonbyte_source = "target datalayout = \"e-p0:36:32-v64:256\"\n\
define void @f(ptr %p) {\n\
entry:\n\
  %v = load <2 x ptr addrspace(2)>, ptr %p\n\
  ret void\n\
}\n";
    let module = parse_module(nonbyte_source).expect("parse non-byte pointer vector");
    let text = print_module(&module);
    assert!(
        text.contains("load <2 x ptr addrspace(2)>, ptr %p, align 16"),
        "{text}"
    );

    let flagged_source = "target datalayout = \"e-p0:32:32-pe200:64:64:64:32\"\n\
define ptr addrspace(200) @f(ptr %p) {\n\
entry:\n\
  %v = load ptr addrspace(200), ptr %p\n\
  ret ptr addrspace(200) %v\n\
}\n";
    let module = parse_module(flagged_source).expect("parse flagged pointer");
    let text = print_module(&module);
    assert!(
        text.contains("load ptr addrspace(200), ptr %p, align 8"),
        "{text}"
    );
}

#[test]
fn atomic_defaults_use_store_size_not_abi_alignment() {
    let source = "target datalayout = \"e-p:64:128\"\n\
define void @f(ptr %slot, ptr %value) {\n\
entry:\n\
  %old = atomicrmw xchg ptr %slot, ptr %value seq_cst\n\
  ret void\n\
}\n\
define void @g(ptr %slot, ptr %compare, ptr %new) {\n\
entry:\n\
  %r = cmpxchg ptr %slot, ptr %compare, ptr %new seq_cst seq_cst\n\
  ret void\n\
}\n";
    let module = parse_module(source).expect("parse atomic pointers");
    let text = print_module(&module);
    assert!(
        text.contains("atomicrmw xchg ptr %slot, ptr %value seq_cst, align 8"),
        "{text}"
    );
    assert!(
        text.contains("cmpxchg ptr %slot, ptr %compare, ptr %new seq_cst seq_cst, align 8"),
        "{text}"
    );

    let flagged_source = "target datalayout = \"e-p0:64:64-pe200:64:128\"\n\
define void @f(ptr addrspace(200) %slot, ptr addrspace(200) %value) {\n\
entry:\n\
  %old = atomicrmw xchg ptr addrspace(200) %slot, ptr addrspace(200) %value seq_cst\n\
  ret void\n\
}\n";
    let module = parse_module(flagged_source).expect("parse flagged atomic pointer");
    let text = print_module(&module);
    assert!(
        text.contains(
            "atomicrmw xchg ptr addrspace(200) %slot, ptr addrspace(200) %value seq_cst, align 8"
        ),
        "{text}"
    );
}

#[test]
fn oversized_pointer_width_is_a_parse_error() {
    let source = "target datalayout = \"e-p0:18446744073709551615:32\"\n\
define void @f(ptr %p) {\n\
entry:\n\
  %v = load <1 x ptr>, ptr %p\n\
  ret void\n\
}\n";
    let error = parse_module(source).expect_err("oversized pointer width must fail");
    assert!(error.to_string().contains("pointer size"), "{error}");
}

#[test]
fn module_metadata_roundtrip() {
    let source = r#"
!llvm.module.flags = !{!0, !1}
!llvm.ident = !{!2}
!rust.metadata = !{!3}

!0 = !{i32 2, !"Debug Info Version", i32 3}
!1 = !{i32 8, !"PIC Level", i32 2}
!2 = !{!"llvm-rust"}
!3 = !{i8 7, i64 -1, !"nested", null}
"#;
    let printed = roundtrip(source);
    assert!(
        printed.contains("!llvm.module.flags = !{!0, !1}"),
        "{printed}"
    );
    assert!(
        printed.contains("!0 = !{i32 2, !\"Debug Info Version\", i32 3}"),
        "{printed}"
    );
    assert!(
        printed.contains("!3 = !{i8 7, i64 -1, !\"nested\", null}"),
        "{printed}"
    );
}

#[test]
fn instruction_metadata_attachments_roundtrip() {
    let source = r#"
define i32 @f(i32 %a) {
entry:
  %x = load i32, ptr null, !range !{i32 0, i32 10}, !custom !0
  call void @g(), !foo !1
  ret i32 %x, !bar !2
}

declare void @g()

!0 = !{!"custom"}
!1 = !{!"foo"}
!2 = !{!"bar"}
"#;
    let module = parse_module(source).expect("parse attachments");
    verify_module(&module).expect("verify attachments");
    let kinds: Vec<_> = module
        .functions
        .iter()
        .filter(|(_, function)| !function.is_declaration)
        .flat_map(|(_, function)| {
            function.insts.iter().flat_map(|(inst, _)| {
                function
                    .inst_metadata
                    .metadata_other_than_dbg(inst)
                    .iter()
                    .map(|attachment| attachment.kind.as_str())
            })
        })
        .collect();
    assert_eq!(kinds, ["range", "custom", "foo", "bar"]);

    let printed = roundtrip(source);
    assert!(
        printed.contains("!range !0, !custom !1"),
        "range and custom attachments must print in order\n{printed}"
    );
    assert!(printed.contains("call void @g(), !foo !2"), "{printed}");
    assert!(printed.contains("ret i32 %x, !bar !3"), "{printed}");
}

#[test]
fn object_metadata_attachments_roundtrip() {
    let source = r#"
@g = global i32 0, !custom !0, !other !1

define i32 @f() !function !2 {
entry:
  %x = load i32, ptr @g, !inst !2
  ret i32 %x, !ret !1
}

!0 = !{!"g"}
!1 = !{!"one"}
!2 = !{!"two"}
"#;
    let module = parse_module(source).expect("parse object attachments");
    verify_module(&module).expect("verify object attachments");
    let global_kinds: Vec<_> = module
        .globals
        .iter()
        .flat_map(|(_, global)| {
            global
                .metadata()
                .iter()
                .map(|attachment| attachment.kind.as_str())
        })
        .collect();
    assert_eq!(global_kinds, ["custom", "other"]);
    let function = module
        .functions
        .iter()
        .find(|(_, function)| !function.is_declaration)
        .map(|(_, function)| function)
        .expect("function");
    let function_kinds: Vec<_> = function
        .metadata()
        .iter()
        .map(|attachment| attachment.kind.as_str())
        .collect();
    assert_eq!(function_kinds, ["function"]);

    let printed = roundtrip(source);
    assert!(
        printed.contains("@g = global i32 0, !custom !0, !other !1"),
        "{printed}"
    );
    assert!(
        printed.contains("define i32 @f() !function !2"),
        "{printed}"
    );
    assert!(
        printed.contains("load i32, ptr @g, align 4, !inst !2"),
        "{printed}"
    );
    assert!(printed.contains("ret i32 %x, !ret !1"), "{printed}");
}

#[test]
fn declaration_metadata_must_follow_declare() {
    let source = "declare void @h() !foo !0\n!0 = !{!\"h\"}\n";
    let error = parse_module(source).expect_err("trailing declaration attachment must fail");
    assert!(error.to_string().contains("expected '=' here"), "{error}");
}

#[test]
fn metadata_forward_reference_and_distinct_node() {
    let source = r#"
!rust.metadata = !{!0, !1}

!0 = distinct !{!1, !"later"}
!1 = !{i32 1}
"#;
    let printed = roundtrip(source);
    assert!(
        printed.contains("!0 = distinct !{!1, !\"later\"}"),
        "{printed}"
    );
    assert!(printed.contains("!1 = !{i32 1}"), "{printed}");
}

#[test]
fn undefined_metadata_reference_is_an_error() {
    let source = "!rust.metadata = !{!0}\n";
    let error = parse_module(source).expect_err("undefined metadata must fail");
    assert_eq!(error.message, "use of undefined metadata '!0'");
}

#[test]
fn duplicate_named_metadata_is_an_error() {
    let source = "!rust.metadata = !{}\n!rust.metadata = !{}\n";
    let error = parse_module(source).expect_err("duplicate named metadata must fail");
    assert!(error.to_string().contains("redefinition"), "{error}");
}

#[test]
fn metadata_only_named_struct_definition_is_printed() {
    let source = r#"
%S = type { i32 }
!root = !{!0}
!0 = !{%S zeroinitializer}
"#;
    let printed = roundtrip(source);
    assert!(printed.contains("%S = type { i32 }"), "{printed}");
    assert!(printed.contains("!0 = !{%S zeroinitializer}"), "{printed}");
}

#[test]
fn escaped_metadata_names_are_decoded_and_reencoded() {
    let source = r#"
!llvm\2Emodule.flags = !{!0}
!llvm\20flags = !{!1}
!\31foo = !{!2}
!0 = !{i32 1, !"x", i32 0}
!1 = !{i32 2}
!2 = !{i32 3}
"#;
    let printed = roundtrip(source);
    assert!(printed.contains("!llvm.module.flags = !{!0}"), "{printed}");
    assert!(printed.contains(r"!llvm\20flags = !{!1}"), "{printed}");
    assert!(printed.contains(r"!\31foo = !{!2}"), "{printed}");
}

#[test]
fn metadata_strings_preserve_arbitrary_bytes() {
    let source = r#"
!root = !{!0}
!0 = !{!"\FF", !"\00", !"ascii"}
"#;
    let printed = roundtrip(source);
    assert!(printed.contains(r#"!"\FF""#), "{printed}");
    assert!(printed.contains(r#"!"\00""#), "{printed}");
    assert!(printed.contains(r#"!"ascii""#), "{printed}");
}

#[test]
fn multiline_metadata_is_accepted() {
    let source = r#"
!root = !{
  !0,
  !1
}
!0 = !{
  i32 1,
  !"x"
}
!1 = !{null}
"#;
    let printed = roundtrip(source);
    assert!(printed.contains("!root = !{!0, !1}"), "{printed}");
    assert!(printed.contains("!0 = !{i32 1, !\"x\"}"), "{printed}");
}

#[test]
fn metadata_numbering_is_depth_first_from_named_roots() {
    let source = r#"
!a = !{!1}
!b = !{!0}
!0 = !{i32 0}
!1 = !{i32 1}
"#;
    let printed = roundtrip(source);
    assert!(printed.contains("!a = !{!0}"), "{printed}");
    assert!(printed.contains("!b = !{!1}"), "{printed}");
    assert!(printed.contains("!0 = !{i32 1}"), "{printed}");
    assert!(printed.contains("!1 = !{i32 0}"), "{printed}");
}

#[test]
fn quoted_metadata_call_arguments_are_consumed() {
    let source = r#"
declare i1 @llvm.type.test(ptr, metadata)

define i1 @f(ptr %p) {
entry:
  %a = call i1 @llvm.type.test(ptr %p, metadata !"vtable1")
  %b = call i1 @llvm.type.test(ptr %p, metadata !"\FF")
  %c = and i1 %a, %b
  ret i1 %c
}
"#;
    let module = parse_module(source).expect("parse quoted metadata call arguments");
    verify_module(&module).expect("verify quoted metadata call arguments");
    let printed = print_module(&module);
    parse_module(&printed).expect("reparse printed calls");
}

#[test]
fn repeated_inline_metadata_strings_share_one_value() {
    let source = r#"
declare i1 @llvm.type.test(ptr, metadata)

define i1 @f(ptr %p) {
entry:
  %a = call i1 @llvm.type.test(ptr %p, metadata !"vtable")
  %b = call i1 @llvm.type.test(ptr %p, metadata !"vtable")
  %c = and i1 %a, %b
  ret i1 %c
}
"#;
    let module = parse_module(source).expect("parse repeated metadata strings");
    let strings = module
        .metadata
        .iter()
        .filter(|(_, metadata)| matches!(metadata, Metadata::String(_)))
        .count();
    assert_eq!(strings, 1, "identical metadata strings must be uniqued");
    let printed = print_module(&module);
    assert_eq!(
        printed.matches(r#"metadata !"vtable""#).count(),
        2,
        "{printed}"
    );
}

#[test]
fn trailing_metadata_commas_are_rejected() {
    let cases = [
        "!0 = !{i32 12,}\n",
        "!0 = !{\n  i32 12,\n}\n",
        "!root = !{!0,}\n!0 = !{i32 1}\n",
        "!root = !{\n  !0,\n}\n!0 = !{i32 1}\n",
    ];
    for source in cases {
        assert!(
            parse_module(source).is_err(),
            "trailing comma accepted in:\n{source}"
        );
    }
    parse_module("!root = !{}\n!0 = !{}\n").expect("empty metadata lists");
}

#[test]
fn rooted_metadata_follows_depth_first_order() {
    let source = r#"
!named = !{!0, !1, !2}
!0 = !{!2}
!1 = distinct !{i32 1}
!2 = distinct !{i32 2}
"#;
    let printed = roundtrip(source);
    let first = printed.find("!0 = !{!1}").expect("!0 definition");
    let second = printed
        .find("!1 = distinct !{i32 2}")
        .expect("!1 definition");
    let third = printed
        .find("!2 = distinct !{i32 1}")
        .expect("!2 definition");
    assert!(first < second && second < third, "{printed}");
}

#[test]
fn inline_metadata_tuples_are_numbered() {
    let source = r#"
!root = !{!0}
!0 = !{!{i32 1}, !{i32 2}}
"#;
    let printed = roundtrip(source);
    assert!(printed.contains("!0 = !{!1, !2}"), "{printed}");
    assert!(printed.contains("!1 = !{i32 1}"), "{printed}");
    assert!(printed.contains("!2 = !{i32 2}"), "{printed}");
}

#[test]
fn identical_metadata_nodes_are_uniqued() {
    let source = r#"
!named = !{!0, !1, !2}
!0 = !{i32 1}
!1 = !{i32 1}
!2 = distinct !{i32 1}
"#;
    let printed = roundtrip(source);
    assert!(printed.contains("!named = !{!0, !0, !1}"), "{printed}");
    assert_eq!(
        printed.matches("!{i32 1}").count(),
        2,
        "one uniqued node plus one distinct node: {printed}"
    );
    assert!(printed.contains("!0 = !{i32 1}"), "{printed}");
    assert!(printed.contains("!1 = distinct !{i32 1}"), "{printed}");
}

#[test]
fn repeated_metadata_definition_lines_are_uniqued() {
    let source = r#"
!named = !{!0, !1, !2, !3}
!0 = !{i32 1, !"dbg"}
!1 = !{i32 1, !"dbg"}
!2 = !{i32 1, !"dbg"}
!3 = !{i32 1, !"dbg"}
"#;
    let printed = roundtrip(source);
    assert!(printed.contains("!named = !{!0, !0, !0, !0}"), "{printed}");
    assert_eq!(
        printed.matches("!{i32 1, !\"dbg\"}").count(),
        1,
        "repeated definition lines must share one node: {printed}"
    );
}

#[test]
fn multiline_metadata_suffixes_are_not_line_cached() {
    let source = r#"
!named = !{!0, !1}
!0 = !{i32 1,
  i32 2}
!1 = !{i32 1,
  i32 3}
"#;
    let printed = roundtrip(source);
    assert!(printed.contains("i32 3"), "{printed}");
}

#[test]
fn metadata_number_with_letter_is_an_error() {
    assert!(parse_module("!0abc = !{i32 1}\n").is_err());
}

#[test]
fn module_level_arg_list_is_an_error() {
    assert!(parse_module("!0 = !{!DIArgList(i32 1)}\n").is_err());
}

#[test]
fn repeated_metadata_number_is_an_error() {
    let source = r#"
!0 = !{i32 1}
!0 = !{i32 1}
"#;
    assert!(parse_module(source).is_err());
}

#[test]
fn nested_identical_metadata_nodes_are_uniqued() {
    let source = r#"
!named = !{!0, !1}
!0 = !{!{i32 1}}
!1 = !{!{i32 1}}
"#;
    let printed = roundtrip(source);
    assert!(printed.contains("!named = !{!0, !0}"), "{printed}");
    assert_eq!(
        printed.matches("!{i32 1}").count(),
        1,
        "nested node must be uniqued: {printed}"
    );
}

#[test]
fn inline_metadata_tuples_follow_depth_first_order() {
    let source = r#"
!named = !{!0, !1}
!0 = !{!{i32 1}}
!1 = distinct !{i32 2}
"#;
    let printed = roundtrip(source);
    let first = printed.find("!0 = !{!1}").expect("!0 definition");
    let second = printed.find("!1 = !{i32 1}").expect("inline definition");
    let third = printed
        .find("!2 = distinct !{i32 2}")
        .expect("!2 definition");
    assert!(first < second && second < third, "{printed}");
}

#[test]
fn deeply_nested_types_parse_without_recursion() {
    // C++ reads 20,000 nested arrays on its 8 MiB main stack; a test thread
    // has 2 MiB, so a parser that recurses per level cannot pass this.
    const DEPTH: usize = 20_000;
    for (open, close) in [
        ("[1 x ", "]"),
        ("{ ", " }"),
        ("<{ ", " }>"),
        ("{ i8, [2 x ", "], i8 }"),
        ("target(\"x\", ", ", 1)"),
        ("void (", ")*"),
    ] {
        let ty = format!("{}i32{}", open.repeat(DEPTH), close.repeat(DEPTH));
        let source = format!("declare void @f({ty})\n");
        let module = parse_module(&source).unwrap_or_else(|error| panic!("{open}: {error}"));
        // A typed pointer is an opaque one, so only its last level is kept.
        let expected = if open == "void (" { "ptr" } else { &ty };
        let printed = print_module(&module);
        assert!(
            printed.contains(&format!("declare void @f({expected})")),
            "{open}"
        );
        // The error is found at the innermost level and returned through none.
        let source = format!("declare void @f({}foo", open.repeat(DEPTH));
        let error = parse_module(&source).expect_err(open);
        assert!(error.to_string().contains("expected type"), "{open}");
    }
}

#[test]
fn deeply_nested_constants_parse_without_recursion() {
    // C++ recurses per level: the oracle crashes on 6,000 nested `add`s.
    const DEPTH: usize = 20_000;
    for (ty, open, inner, close) in [
        ("ptr", "getelementptr (i8, ptr ", "@g", ", i64 1)"),
        (
            "ptr",
            "getelementptr (i8, ptr @g, i64 ptrtoint (ptr ",
            "@g",
            " to i64))",
        ),
        ("i64", "add (i64 ", "ptrtoint (ptr @g to i64)", ", i64 1)"),
        (
            "ptr",
            "inttoptr (i32 trunc (i64 ptrtoint (ptr ",
            "@g",
            " to i64) to i32) to ptr)",
        ),
        ("ptr", "ptrauth (ptr @g, i32 0, i64 1, ptr ", "@g", ")"),
        (
            "i64",
            "extractelement (<vscale x 2 x i64> insertelement \
             (<vscale x 2 x i64> poison, i64 ",
            "ptrtoint (ptr @g to i64)",
            ", i32 1), i32 0)",
        ),
    ] {
        let value = format!("{}{inner}{}", open.repeat(DEPTH), close.repeat(DEPTH));
        let source = format!("@g = global i8 0\n@p = global {ty} {value}\n");
        let module = parse_module(&source).unwrap_or_else(|error| panic!("{open}: {error}"));
        verify_module(&module).unwrap_or_else(|errors| panic!("{open}: {errors:?}"));
        // The levels stay, except where C++ folds them too (`i8` offsets).
        let printed = print_module(&module);
        let reparsed = parse_module(&printed).unwrap_or_else(|error| panic!("{open}: {error}"));
        assert_eq!(printed, print_module(&reparsed), "{open}");
        // The error is found at the innermost level and returned through none.
        let source = format!(
            "@g = global i8 0\n@p = global {ty} {}foo",
            open.repeat(DEPTH)
        );
        let error = parse_module(&source).expect_err(open);
        assert_eq!(error.message, "expected value token", "{open}");
        let at = error.span.expect("a position").start as usize;
        assert_eq!(&source[at..], "foo", "{open}");
    }
}

#[test]
fn deeply_nested_metadata_parses_without_recursion() {
    // C++ recurses per level: the oracle crashes on 18,000 nested tuples.
    const DEPTH: usize = 20_000;
    for (open, inner, close) in [
        ("!{", "", "}"),
        ("!{null, !{i32 1}, ", "null", ", !\"a\"}"),
        ("!GenericDINode(tag: 1, operands: {", "", "})"),
        ("!DILocation(line: 1, scope: !2, inlinedAt: ", "null", ")"),
    ] {
        let value = format!("{}{inner}{}", open.repeat(DEPTH), close.repeat(DEPTH));
        let source = format!("!named = !{{!0}}\n!0 = !{{{value}}}\n!2 = distinct !{{}}\n");
        let module = parse_module(&source).unwrap_or_else(|error| panic!("{open}: {error}"));
        let printed = print_module(&module);
        assert!(printed.lines().count() > DEPTH, "{open}");
        let source = format!("!0 = !{{{}foo", open.repeat(DEPTH));
        parse_module(&source).expect_err(open);
    }
}

#[test]
fn named_metadata_lists_take_numbers_and_expressions() {
    // LLParser::parseNamedMetadata.
    let printed = roundtrip("!n = !{!DIExpression(), !DIExpression(), !0}\n!0 = !{}\n");
    assert!(
        printed.contains("!n = !{!DIExpression(), !DIExpression(), !0}"),
        "{printed}"
    );
    // The lexer reads `!` apart from a number or a brace.
    let printed = roundtrip("! 1 = ! {! 0}\n!n = !{! 1}\n!0 = !{}\n");
    assert!(
        printed.contains("!n = !{!0}") && printed.contains("!0 = !{!1}"),
        "{printed}"
    );
    for (list, message, column) in [
        ("!0, ", "Expected '!' here", 12),
        ("!{!0}", "expected integer", 9),
        ("!", "expected integer", 9),
        ("!\"s\"", "expected integer", 9),
        ("!99999999999", "expected 32-bit integer (too large)", 9),
        ("! 99999999999", "expected 32-bit integer (too large)", 10),
        ("! -1", "expected integer", 10),
        ("!foo", "Expected '!' here", 8),
        ("!0 !0", "expected end of metadata node", 11),
        (
            "!DIArgList(i32 0)",
            "found DIArgList outside of function",
            8,
        ),
    ] {
        let source = format!("!n = !{{{list}}}\n!0 = !{{}}\n");
        let error = parse_module(&source).expect_err(list);
        let rendered = error.render("t.ll", &source);
        assert!(
            rendered.starts_with(&format!("t.ll:1:{column}: error: parse error: {message}")),
            "{rendered}"
        );
    }
}

#[test]
fn debug_arg_lists_hold_typed_values() {
    // LLParser::parseDIArgList: every operand is a type and a value.
    let call = |list: &str| {
        format!(
            "define void @f(i32 %x) {{\n  call void @llvm.dbg.value(metadata !DIArgList({list}), \
             metadata !0, metadata !DIExpression())\n  ret void\n}}\n\
             declare void @llvm.dbg.value(metadata, metadata, metadata)\n!0 = !{{}}\n"
        )
    };
    for list in ["", "i32 %x", "ptr null, i32 %x"] {
        parse_module(&call(list)).expect(list);
    }
    let value = "expected value-as-metadata operand";
    for (list, message, column) in [
        ("i32 %x, ", value, 57),
        ("i32 %x, !DIExpression()", value, 57),
        ("null", value, 49),
        ("i32 %x, null", value, 57),
        ("!0", value, 49),
        ("i32 %x !0", "expected ')' here", 56),
    ] {
        let source = call(list);
        let error = parse_module(&source).expect_err(list);
        let rendered = error.render("t.ll", &source);
        assert!(
            rendered.starts_with(&format!("t.ll:2:{column}: error: parse error: {message}")),
            "{list}: {rendered}"
        );
    }
}

#[test]
fn a_folded_getelementptr_callee_is_a_use() {
    // The callee is `@g`, or an expression equal to the one stored: a use of
    // it either way. Two directives of C++'s own output for these modules.
    for (stored, callee) in [
        ("ptr @g", "getelementptr (i8, ptr @g, i64 0)"),
        (
            "ptr getelementptr (i8, ptr @g, i64 4)",
            "getelementptr (i8, ptr @g, i64 4)",
        ),
    ] {
        let source = format!(
            "@g = external global i8\ndefine void @f(ptr %p) {{\n  store {stored}, ptr %p\n  \
             call void {callee}()\n  ret void\n}}\nuselistorder {stored}, {{ 1, 0 }}\n"
        );
        parse_module(&source).unwrap_or_else(|error| panic!("{stored}: {error}"));
    }
}

#[test]
fn a_struct_has_no_size_before_its_definition() {
    // LLParser needs the size of a type for an alignment that is not written
    // and for the indices of a getelementptr, at the instruction.
    let module = |ty: &str, inst: &str| {
        format!(
            "{ty}@g = external global i8\ndefine void @f(ptr %p) {{\n  {inst}\n  ret void\n}}\n"
        )
    };
    let late = "%w = type { i32, %late }\n";
    let opaque = "%w = type { i32, %late }\n%late = type opaque\n";
    for inst in [
        "load %w, ptr %p, align 4",
        "store %w zeroinitializer, ptr %p, align 4",
        "alloca %w, align 4",
        "alloca %late, align 4",
        "getelementptr %w, ptr %p",
    ] {
        let source = module(late, inst) + "%late = type { i8 }\n";
        roundtrip(&source);
        // Without a definition, the verifier rejects it.
        let parsed = parse_module(&module(opaque, inst)).expect(inst);
        assert!(verify_module(&parsed).is_err(), "{inst}");
    }
    for (inst, message, column) in [
        ("load %w, ptr %p", "loading unsized types is not allowed", 8),
        (
            "load %late, ptr %p, align 4",
            "load operand must be a pointer to a first class type",
            15,
        ),
        (
            "store %w zeroinitializer, ptr %p",
            "storing unsized types is not allowed",
            9,
        ),
        ("alloca %w", "Cannot allocate unsized type", 10),
        // The operands are read first.
        (
            "cmpxchg ptr %p, %w, i32 0 seq_cst seq_cst",
            "expected value token",
            21,
        ),
        (
            "atomicrmw xchg ptr %p, %w zeroinitializer seq_cst",
            "atomicrmw xchg operand must be an integer type, a floating-point type, a pointer type, \
             or a fixed vector of any of these types",
            26,
        ),
        (
            "getelementptr %w, ptr %p, i64 1",
            "base element of getelementptr must be sized",
            21,
        ),
        (
            "store ptr getelementptr (%w, ptr @g, i64 1), ptr %p",
            "base element of getelementptr must be sized",
            13,
        ),
    ] {
        for (types, line) in [(late, 4), (opaque, 5)] {
            let source = module(types, inst)
                + if types == late {
                    "%late = type { i8 }\n"
                } else {
                    ""
                };
            let error = parse_module(&source).expect_err(inst);
            let rendered = error.render("t.ll", &source);
            assert!(
                rendered.starts_with(&format!(
                    "t.ll:{line}:{column}: error: parse error: {message}"
                )),
                "{inst}: {rendered}"
            );
        }
    }
}

#[test]
fn memory_intrinsic_spellings_that_upgrade_to_one_merge() {
    // Both declarations become `@llvm.memcpy.p0.p0.i64`, which has no
    // alignment operand. The calls of the second one kept the old signature
    // and were rejected: "Expected 4, but got 5".
    let source = r#"
declare void @llvm.memcpy.p0i8.p0i8.a0.i64(ptr, ptr, i64, i32, i1)
declare void @llvm.memcpy.p0i8.p0i8.a1.i64(ptr, ptr, i64, i32, i1)
define void @f(ptr %a, ptr %b) {
  call void @llvm.memcpy.p0i8.p0i8.a0.i64(ptr %a, ptr %b, i64 8, i32 1, i1 false)
  call void @llvm.memcpy.p0i8.p0i8.a1.i64(ptr %a, ptr %b, i64 8, i32 4, i1 false)
  ret void
}
"#;
    let printed = roundtrip(source);
    let lines = |prefix: &str| {
        printed
            .lines()
            .map(str::trim)
            .filter(|line| line.starts_with(prefix))
            .collect::<Vec<_>>()
    };
    assert_eq!(lines("declare").len(), 1, "{printed}");
    assert_eq!(
        lines("call"),
        [
            "call void @llvm.memcpy.p0.p0.i64(ptr align 1 %a, ptr align 1 %b, i64 8, i1 false)",
            "call void @llvm.memcpy.p0.p0.i64(ptr align 4 %a, ptr align 4 %b, i64 8, i1 false)",
        ],
        "{printed}"
    );
}

#[test]
fn nested_inline_metadata_tuples_are_numbered() {
    let source = r#"
!root = !{!0}
!0 = !{!{!{i32 1}}}
"#;
    let printed = roundtrip(source);
    assert!(printed.contains("!0 = !{!1}"), "{printed}");
    assert!(printed.contains("!1 = !{!2}"), "{printed}");
    assert!(printed.contains("!2 = !{i32 1}"), "{printed}");
}

#[test]
fn missing_metadata_call_argument_is_rejected() {
    let source = r#"
declare i1 @llvm.type.test(ptr, metadata)

define i1 @f(ptr %p) {
entry:
  %a = call i1 @llvm.type.test(ptr %p)
  ret i1 %a
}
"#;
    let module = parse_module(source).expect("parse missing metadata argument");
    let errors = verify_module(&module).expect_err("missing metadata argument must fail");
    assert!(
        errors.iter().any(|error| error
            .to_string()
            .contains("Intrinsic called with incompatible signature")),
        "{errors:?}"
    );
}

#[test]
fn function_local_metadata_call_argument_round_trips() {
    let source = r#"
declare i64 @llvm.read_register.i64(metadata)

define i64 @f(i64 %x) {
entry:
  %a = add i64 %x, 1
  %r = call i64 @llvm.read_register.i64(metadata i64 %a)
  ret i64 %r
}
"#;
    let printed = roundtrip(source);
    assert!(
        printed.contains("call i64 @llvm.read_register.i64(metadata i64 %a)"),
        "{printed}"
    );
}

#[test]
fn numbered_metadata_call_argument_prints_as_reference() {
    let source = r#"
declare void @llvm.unknown(metadata)

!0 = !{i32 1}

define void @f() {
entry:
  call void @llvm.unknown(metadata !0)
  ret void
}
"#;
    let printed = roundtrip(source);
    assert!(
        printed.contains("call void @llvm.unknown(metadata !0)"),
        "{printed}"
    );
}

#[test]
fn metadata_cache_does_not_span_newline_after_equals() {
    let source = r#"
!named = !{!0, !1}
!0 =
!{i32 1}
!1 =
!{i32 2}
"#;
    let module = parse_module(source).expect("parse split metadata definitions");
    let roots = &module.named_metadata[0].1;
    assert_ne!(roots[0], roots[1], "split definitions must stay separate");
    let printed = print_module(&module);
    assert!(printed.contains("i32 1"), "{printed}");
    assert!(printed.contains("i32 2"), "{printed}");
}

#[test]
fn metadata_cache_ignores_closing_braces_in_comments() {
    let source = r#"
!named = !{!0, !1}
!0 = !{i32 1, ; }
  i32 2}
!1 = !{i32 1, ; }
  i32 3}
"#;
    let module = parse_module(source).expect("parse commented metadata bodies");
    let printed = print_module(&module);
    assert!(printed.contains("i32 2"), "{printed}");
    assert!(printed.contains("i32 3"), "{printed}");
}

#[test]
fn punctuation_adjacent_distinct_metadata_is_not_cached() {
    let source = r#"
!named = !{!0, !1}
!0 = distinct!{i32 1}
!1 = distinct!{i32 1}
"#;
    let module = parse_module(source).expect("parse distinct metadata");
    let roots = &module.named_metadata[0].1;
    assert_ne!(roots[0], roots[1], "distinct nodes must keep separate ids");
    for root in roots {
        assert!(
            matches!(
                module.metadata(*root),
                Metadata::Node { distinct: true, .. }
            ),
            "distinct flag lost"
        );
    }
}

#[test]
fn cyclic_metadata_keeps_shared_and_separate_nodes() {
    let source = r#"
!n = !{!1, !0, !2}
!0 = !{!0, !1}
!1 = !{!0, !2}
!2 = !{!0, !2}
"#;
    let module = parse_module(source).expect("parse cyclic metadata");
    let roots = &module.named_metadata[0].1;
    assert_eq!(
        roots[0], roots[2],
        "equivalent self-referential tuples share one distinct node"
    );
    assert_ne!(roots[0], roots[1], "the middle root must stay separate");
    assert!(
        matches!(
            module.metadata(roots[0]),
            Metadata::Node { distinct: true, .. }
        ),
        "shared self-referential node must be distinct"
    );
}

#[test]
fn shared_acyclic_metadata_around_forward_child() {
    let source = r#"
!n = !{!0, !2}
!0 = !{!1}
!1 = !{}
!2 = !{!1}
"#;
    let module = parse_module(source).expect("parse shared acyclic metadata");
    let roots = &module.named_metadata[0].1;
    assert_eq!(roots[0], roots[1]);
    assert!(
        matches!(
            module.metadata(roots[0]),
            Metadata::Node {
                distinct: false,
                ..
            }
        ),
        "shared acyclic tuple must stay non-distinct"
    );
    let printed = print_module(&module);
    assert!(printed.contains("!n = !{!0, !0}"), "{printed}");
}

#[test]
fn shared_cyclic_metadata_with_extra_operands_is_distinct() {
    let source = r#"
!n = !{!1, !2}
!1 = !{i32 1, !2}
!2 = !{i32 1, !2}
"#;
    let module = parse_module(source).expect("parse shared cyclic metadata");
    let roots = &module.named_metadata[0].1;
    assert_eq!(roots[0], roots[1]);
    assert!(
        matches!(
            module.metadata(roots[0]),
            Metadata::Node { distinct: true, .. }
        ),
        "shared self-referential node must be distinct"
    );
    let printed = print_module(&module);
    assert!(printed.contains("distinct !{i32 1"), "{printed}");
}

#[test]
fn self_referential_metadata_keeps_its_identity() {
    let source = r#"
!named = !{!0, !1}
!0 = !{!0}
!1 = !{!0}
"#;
    let module = parse_module(source).expect("parse self-referential metadata");
    let roots = &module.named_metadata[0].1;
    assert_ne!(
        roots[0], roots[1],
        "wrapping tuple must not absorb the cycle"
    );
    assert!(
        matches!(
            module.metadata(roots[0]),
            Metadata::Node { distinct: true, .. }
        ),
        "self-referential node must become distinct"
    );
    let printed = print_module(&module);
    assert!(printed.contains("distinct"), "{printed}");
}

#[test]
fn self_referencing_tuple_with_operands_is_distinct() {
    let source = r#"
!named = !{!0}
!0 = !{!0, i32 1}
"#;
    let module = parse_module(source).expect("parse self-referential tuple");
    let root = module.named_metadata[0].1[0];
    assert!(
        matches!(module.metadata(root), Metadata::Node { distinct: true, .. }),
        "any directly self-referential tuple must become distinct"
    );
    let printed = print_module(&module);
    assert!(printed.contains("!0 = distinct !{!0, i32 1}"), "{printed}");
    let reparsed = parse_module(&printed).expect("reparse distinct tuple");
    assert!(matches!(
        reparsed.metadata(reparsed.named_metadata[0].1[0]),
        Metadata::Node { distinct: true, .. }
    ));
}

#[test]
fn forward_phi_reference_does_not_consume_implicit_slot() {
    let source = r#"
declare i32 @g()

define i32 @f(i1 %c) {
entry:
  br label %loop
loop:
  %0 = phi i32 [ 0, %entry ], [ %1, %loop ]
  call i32 @g()
  br label %loop
}
"#;
    let module = parse_module(source).expect("parse forward phi reference");
    assert!(verify_module(&module).is_ok());
    let printed = print_module(&module);
    assert!(printed.contains("%1 = call i32 @g()"), "{printed}");
    let reparsed = parse_module(&printed).expect("reparse printed module");
    assert!(verify_module(&reparsed).is_ok());
    assert_eq!(printed, print_module(&reparsed));
}

#[test]
fn oversized_alignment_is_rejected() {
    let source = "declare void @f(ptr align 18446744073709551624)\n";
    let error = parse_module(source).expect_err("alignment above u64::MAX must fail");
    assert!(
        error
            .to_string()
            .contains("alignment is not a power of two"),
        "{error}"
    );
}

#[test]
fn string_only_forward_and_inline_metadata_tuples_share() {
    let source = r#"
define void @f() {
  ret void, !a !0, !b !{!"same"}
}
!0 = !{!"same"}
"#;
    let module = parse_module(source).expect("parse string-only metadata tuples");
    let printed = print_module(&module);
    assert!(printed.contains("!a !0, !b !0"), "{printed}");
}

#[test]
fn self_referential_tuple_stays_separate_from_forward_twin() {
    let source = r#"
!n = !{!1, !2, !3, !4}
!1 = !{!4, !2}
!2 = !{!3, !2}
!3 = !{}
!4 = !{}
"#;
    let module = parse_module(source).expect("parse self-referential metadata");
    let roots = &module.named_metadata[0].1;
    assert_ne!(roots[0], roots[1], "self-referential tuple was merged");
    assert_eq!(roots[2], roots[3], "identical empty tuples should share");
    assert!(
        matches!(
            module.metadata(roots[1]),
            Metadata::Node { distinct: true, .. }
        ),
        "{:?}",
        module.metadata(roots[1])
    );
    let printed = print_module(&module);
    assert!(printed.contains("!n = !{!0, !2, !1, !1}"), "{printed}");
}

#[test]
fn shared_cyclic_metadata_survives_earlier_substitution() {
    let source = r#"
!n = !{!0, !1, !2, !3}
!0 = !{}
!1 = !{!2, !3}
!2 = !{}
!3 = !{!2, !3}
"#;
    let module = parse_module(source).expect("parse shared cyclic metadata");
    let roots = &module.named_metadata[0].1;
    assert_eq!(roots[0], roots[2], "empty tuples should share");
    assert_eq!(
        roots[1], roots[3],
        "tuple should share across an earlier substitution"
    );
    assert!(
        matches!(
            module.metadata(roots[1]),
            Metadata::Node { distinct: true, .. }
        ),
        "{:?}",
        module.metadata(roots[1])
    );
    let printed = print_module(&module);
    assert!(printed.contains("!n = !{!0, !1, !0, !1}"), "{printed}");
    assert!(printed.contains("!1 = distinct !{!0, !1}"), "{printed}");
}

#[test]
fn forward_wrappers_share_the_distinct_cycle() {
    let source = r#"
!n = !{!0, !1, !2}
!0 = !{!2}
!1 = !{!2}
!2 = !{!2}
"#;
    let module = parse_module(source).expect("parse forward wrappers around a cycle");
    let roots = &module.named_metadata[0].1;
    assert_eq!(
        roots[0], roots[1],
        "identical forward wrappers should share"
    );
    assert_eq!(
        roots[0], roots[2],
        "the cycle should reuse the first wrapper"
    );
    assert!(
        matches!(
            module.metadata(roots[0]),
            Metadata::Node { distinct: true, .. }
        ),
        "{:?}",
        module.metadata(roots[0])
    );
    let printed = print_module(&module);
    assert!(printed.contains("!n = !{!0, !0, !0}"), "{printed}");
    assert!(printed.contains("!0 = distinct !{!0}"), "{printed}");
}

#[test]
fn late_substitution_does_not_merge_a_separate_wrapper() {
    let source = r#"
!n = !{!0, !1, !2, !3}
!0 = !{}
!1 = !{!0, !2}
!2 = !{!3, !2}
!3 = !{}
"#;
    let module = parse_module(source).expect("parse late metadata substitution");
    let roots = &module.named_metadata[0].1;
    assert_eq!(roots[0], roots[3], "late empty tuple should share");
    assert_ne!(
        roots[1], roots[2],
        "wrapper must stay separate from the cycle"
    );
    assert!(
        matches!(
            module.metadata(roots[1]),
            Metadata::Node {
                distinct: false,
                ..
            }
        ),
        "{:?}",
        module.metadata(roots[1])
    );
    assert!(
        matches!(
            module.metadata(roots[2]),
            Metadata::Node { distinct: true, .. }
        ),
        "{:?}",
        module.metadata(roots[2])
    );
    let printed = print_module(&module);
    assert!(printed.contains("!n = !{!0, !1, !2, !0}"), "{printed}");
    assert!(printed.contains("!2 = distinct !{!0, !2}"), "{printed}");
}

#[test]
fn shared_forward_tuples_are_identical_before_the_cycle() {
    let source = r#"
!n = !{!0, !1, !2, !3, !4}
!0 = !{!4}
!1 = !{!4}
!2 = !{!1, !3}
!3 = !{!0, !3}
!4 = !{}
"#;
    let module = parse_module(source).expect("parse shared forward tuples around a cycle");
    let roots = &module.named_metadata[0].1;
    assert_eq!(roots[0], roots[1], "forward twins should share");
    assert_eq!(roots[2], roots[3], "cycle should reuse the wrapper");
    assert!(
        matches!(
            module.metadata(roots[2]),
            Metadata::Node { distinct: true, .. }
        ),
        "{:?}",
        module.metadata(roots[2])
    );
    let printed = print_module(&module);
    assert!(printed.contains("!n = !{!0, !0, !2, !2, !1}"), "{printed}");
    assert!(printed.contains("!2 = distinct !{!0, !2}"), "{printed}");
}

#[test]
fn out_of_order_traversal_keeps_separate_wrapper() {
    let source = r#"
!n = !{!3, !0, !1, !2, !4}
!0 = !{!4}
!1 = !{!0, !2}
!2 = !{!3, !2}
!3 = !{!4}
!4 = !{}
"#;
    let module = parse_module(source).expect("parse out-of-order metadata roots");
    let roots = &module.named_metadata[0].1;
    assert_eq!(roots[0], roots[1], "forward twins should share");
    assert_ne!(
        roots[2], roots[3],
        "wrapper must stay separate from the cycle"
    );
    assert!(
        matches!(
            module.metadata(roots[2]),
            Metadata::Node {
                distinct: false,
                ..
            }
        ),
        "{:?}",
        module.metadata(roots[2])
    );
    assert!(
        matches!(
            module.metadata(roots[3]),
            Metadata::Node { distinct: true, .. }
        ),
        "{:?}",
        module.metadata(roots[3])
    );
    let printed = print_module(&module);
    assert!(printed.contains("!n = !{!0, !0, !2, !3, !1}"), "{printed}");
    assert!(printed.contains("!3 = distinct !{!0, !3}"), "{printed}");
}

#[test]
fn three_forward_twins_share_before_the_last_is_defined() {
    let source = r#"
!n = !{!4, !0, !1, !2, !3, !5}
!0 = !{!5}
!1 = !{!5}
!2 = !{!0, !3}
!3 = !{!1, !3}
!4 = !{!5}
!5 = !{}
"#;
    let module = parse_module(source).expect("parse three forward twins");
    let roots = &module.named_metadata[0].1;
    assert_eq!(roots[0], roots[1], "first two twins should share");
    assert_eq!(
        roots[0], roots[2],
        "the last twin should share the same node"
    );
    assert_eq!(roots[3], roots[4], "cycle should reuse the wrapper");
    assert!(
        matches!(
            module.metadata(roots[3]),
            Metadata::Node { distinct: true, .. }
        ),
        "{:?}",
        module.metadata(roots[3])
    );
    let printed = print_module(&module);
    assert!(
        printed.contains("!n = !{!0, !0, !0, !2, !2, !1}"),
        "{printed}"
    );
    assert!(printed.contains("!2 = distinct !{!0, !2}"), "{printed}");
}

#[test]
fn redirect_and_historical_group_agree_on_the_cycle_representative() {
    let source = r#"
!n = !{!1, !0, !2, !3, !4}
!0 = !{!4}
!1 = !{!4}
!2 = !{!0, !3}
!3 = !{!1, !3}
!4 = !{}
"#;
    let module = parse_module(source).expect("parse redirect/group cycle");
    let roots = &module.named_metadata[0].1;
    assert_eq!(roots[0], roots[1], "forward twins should share");
    assert_eq!(roots[2], roots[3], "cycle should reuse the wrapper");
    assert!(
        matches!(
            module.metadata(roots[2]),
            Metadata::Node { distinct: true, .. }
        ),
        "{:?}",
        module.metadata(roots[2])
    );
    let printed = print_module(&module);
    assert!(printed.contains("!n = !{!0, !0, !2, !2, !1}"), "{printed}");
    assert!(printed.contains("!2 = distinct !{!0, !2}"), "{printed}");
}

#[test]
fn equal_definition_and_inline_orders_share_the_cycle() {
    let source = r#"
!0 = !{!{!6}}
!1 = distinct !{}
!2 = !{!6}
!3 = !{!6}
!4 = !{!2, !5}
!5 = !{!3, !5}
!6 = !{}
!n = !{!0, !1, !2, !3, !4, !5, !6}
"#;
    let module = parse_module(source).expect("parse equal metadata orders");
    let roots = &module.named_metadata[0].1;
    assert_eq!(roots[2], roots[3], "forward twins should share");
    assert_eq!(roots[4], roots[5], "cyclic aliases should share");
    assert!(
        matches!(
            module.metadata(roots[4]),
            Metadata::Node { distinct: true, .. }
        ),
        "{:?}",
        module.metadata(roots[4])
    );
    let printed = print_module(&module);
    assert!(
        printed.contains("!n = !{!0, !3, !1, !1, !4, !4, !2}"),
        "{printed}"
    );
    assert!(printed.contains("!4 = distinct !{!1, !4}"), "{printed}");
}

#[test]
fn large_forward_metadata_group_parses() {
    const N: usize = 1000;
    let mut source = String::new();
    for i in 0..N {
        source.push_str(&format!("!{i} = !{{!{}}}\n", 2 * N));
    }
    for i in 0..N {
        source.push_str(&format!("!{} = !{{!{i}, i32 {i}}}\n", N + i));
    }
    source.push_str(&format!("!{} = !{{}}\n", 2 * N));
    source.push_str("!n = !{");
    for i in 0..N {
        if i != 0 {
            source.push_str(", ");
        }
        source.push_str(&format!("!{}", N + i));
    }
    source.push_str("}\n");

    let module = parse_module(&source).expect("parse large forward metadata group");
    assert_eq!(module.named_metadata[0].1.len(), N);
}

#[test]
fn repeated_global_and_function_attachments_are_preserved() {
    let source = r#"
@v = constant i8 0, !type !0, !type !1
define void @f() !type !0 !type !1 {
  ret void
}
declare !type !0 !type !1 void @g()
!0 = !{i32 1}
!1 = !{i32 2}
"#;
    let module = parse_module(source).expect("parse repeated attachments");
    let printed = print_module(&module);
    assert!(
        printed.contains("@v = constant i8 0, !type !0, !type !1"),
        "{printed}"
    );
    assert!(
        printed.contains("define void @f() !type !0 !type !1"),
        "{printed}"
    );
    assert!(
        printed.contains("declare !type !0 !type !1 void @g()"),
        "{printed}"
    );
    roundtrip(source);
}

#[test]
fn duplicate_function_singleton_metadata_is_rejected() {
    for kind in ["prof", "kcfi_type"] {
        let source = format!(
            r#"
define void @f() !{kind} !0 !{kind} !1 {{
  ret void
}}
!0 = !{{i32 1}}
!1 = !{{i32 2}}
"#
        );
        let module = parse_module(&source).expect("parse duplicate singleton attachment");
        let errors = verify_module(&module).expect_err("duplicate singleton must fail");
        assert!(
            errors.iter().any(|error| format!("{error}")
                .contains(&format!("function must have a single !{kind} attachment"))),
            "{errors:?}"
        );
    }
}

#[test]
fn repeated_type_metadata_on_function_stays_valid() {
    let source = r#"
define void @f() !type !0 !type !1 {
  ret void
}
!0 = !{i32 1}
!1 = !{i32 2}
"#;
    let module = parse_module(source).expect("parse repeated !type attachments");
    verify_module(&module).expect("repeated !type attachments are allowed");
}

#[test]
fn repeated_attribute_group_collapses_stale_keys() {
    let source = r#"
declare ptr @alloc(i64) #0
attributes #0 = { allocsize(0) allocsize(1) }
attributes #0 = { allocsize(0) }
"#;
    let module = parse_module(source).expect("parse repeated attribute group");
    assert_eq!(module.attr_group_text(0), Some("allocsize(0)"));
    verify_module(&module).expect("verify repeated attribute group");
    roundtrip(source);
}

#[test]
fn quoted_attribute_value_keeps_alignment_text() {
    let source = r#"
define void @f() #0 {
  ret void
}
attributes #0 = { "custom"="keep align 16 here" }
"#;
    let module = parse_module(source).expect("parse quoted alignment text");
    assert_eq!(
        module.attr_group_text(0),
        Some(r#""custom"="keep align 16 here""#)
    );
    roundtrip(source);

    let combined = r#"
define void @g() #0 {
  ret void
}
attributes #0 = { "custom"="keep align 16 here" align=16 }
"#;
    // In a group, LLParser takes `align=N` and rejects `align N` ("expected
    // '=' here").
    let module = parse_module(combined).expect("parse quoted text with real alignment");
    assert_eq!(
        module.attr_group_text(0),
        Some(r#""custom"="keep align 16 here""#)
    );
    let id = module.ordered_functions()[0];
    assert_eq!(module.functions[id].align(), Some(16));
    roundtrip(combined);
}

#[test]
fn equal_metadata_strings_are_uniqued() {
    let source = r#"
!named = !{!0}
!0 = !{!"same", !"same"}
"#;
    let module = parse_module(source).expect("parse metadata strings");
    let strings = module
        .metadata
        .iter()
        .filter(|(_, metadata)| matches!(metadata, Metadata::String(_)))
        .count();
    assert_eq!(strings, 1, "one metadata string expected");
}

#[test]
fn identical_aggregate_metadata_values_are_uniqued() {
    let source = r#"
!named = !{!0, !1}
!0 = !{[2 x i32] [i32 1, i32 2]}
!1 = !{[2 x i32] [i32 1, i32 2]}
"#;
    let module = parse_module(source).expect("parse aggregate metadata values");
    let roots = &module.named_metadata[0].1;
    assert_eq!(roots[0], roots[1], "identical aggregate tuples must merge");
}

#[test]
fn inline_and_numbered_children_use_the_same_parent_key() {
    let source = r#"
!named = !{!0, !1}
!0 = !{!{i32 1}}
!1 = !{!2}
!2 = !{i32 1}
"#;
    let module = parse_module(source).expect("parse inline and numbered children");
    let roots = &module.named_metadata[0].1;
    assert_eq!(
        roots[0], roots[1],
        "parents with equivalent children must merge"
    );
}

#[test]
fn escaped_string_does_not_reserve_the_rest_of_the_file() {
    let mut source = String::from("@s = private constant [2 x i8] c\"a\\00\"\n");
    for index in 0..2000 {
        source.push_str(&format!("@g{index} = global i32 {index}\n"));
    }
    let module = parse_module(&source).expect("parse escaped string");
    let (_, constant) = module
        .constants
        .iter()
        .find(|(_, constant)| matches!(constant.kind, llvm_rust_ir::ConstKind::String(_)))
        .expect("string constant");
    let llvm_rust_ir::ConstKind::String(bytes) = &constant.kind else {
        unreachable!();
    };
    assert_eq!(bytes.as_slice(), b"a\0");
    assert!(
        bytes.capacity() < 64,
        "escaped string capacity {} reserves the file tail",
        bytes.capacity()
    );
}

#[test]
fn forward_and_backward_metadata_children_share_after_resolution() {
    let source = r#"
!n = !{!1, !3}
!0 = !{}
!1 = !{!4}
!2 = !{!0}
!3 = !{!2}
!4 = !{!0}
"#;
    let module = parse_module(source).expect("parse forward/backward metadata");
    let roots = &module.named_metadata[0].1;
    assert_eq!(roots[0], roots[1]);
    let printed = print_module(&module);
    assert!(printed.contains("!n = !{!0, !0}"), "{printed}");
}

#[test]
fn successive_child_merges_requeue_parents() {
    let source = r#"
!n = !{!0, !1, !2, !3, !4, !5, !6, !7}
!0 = !{!4}
!1 = !{!2}
!2 = !{!5}
!3 = !{!6}
!5 = !{!7}
!7 = !{}
!6 = !{!7}
!4 = !{!6}
"#;
    let module = parse_module(source).expect("parse repeated child redirects");
    let roots = &module.named_metadata[0].1;
    assert_eq!(
        roots[0], roots[1],
        "parents of the first redirect must follow it"
    );
    assert_eq!(
        roots[2], roots[3],
        "middle tuple must share after the redirect"
    );
    assert_eq!(roots[3], roots[4], "the surviving child must share too");
    assert_eq!(roots[5], roots[6], "terminal tuples must share");
}

#[test]
fn wide_metadata_tuple_rekeys_without_retaining_obsolete_keys() {
    let layers = 1_000;
    let wide = layers * 2 + 1;
    let wide_operands = (0..layers)
        .map(|layer| format!("!{}", layer * 2 + 1))
        .collect::<Vec<_>>()
        .join(", ");
    let mut source = format!("!n = !{{!{wide}}}\n!{wide} = !{{{wide_operands}}}\n");
    for layer in 0..layers {
        let first = layer * 2;
        let second = first + 1;
        let child = first + 2;
        source.push_str(&format!("!{first} = !{{!{child}}}\n"));
        if layer + 1 == layers {
            source.push_str(&format!("!{child} = !{{}}\n"));
            source.push_str(&format!("!{second} = !{{!{child}}}\n"));
        } else {
            source.push_str(&format!("!{second} = !{{!{}}}\n", child + 1));
        }
    }
    let module = parse_module(&source).expect("parse wide metadata tuple");
    assert_eq!(module.named_metadata[0].1.len(), 1);
    let printed = print_module(&module);
    assert!(
        printed.contains("!n = !{!0}"),
        "wide tuple root was not preserved"
    );
}

#[test]
fn parent_first_metadata_chain_merges_without_rescanning() {
    let layers = 10_000;
    let mut source = String::from("!n = !{!0, !1}\n");
    for layer in 0..layers {
        let first = layer * 2;
        let second = first + 1;
        let child = first + 2;
        let second_child = if child < layers * 2 {
            child + 1
        } else {
            layers * 2
        };
        source.push_str(&format!("!{first} = !{{!{child}}}\n"));
        source.push_str(&format!("!{second} = !{{!{second_child}}}\n"));
    }
    source.push_str(&format!("!{} = !{{}}\n", layers * 2));
    let module = parse_module(&source).expect("parse parent-first metadata chain");
    let roots = &module.named_metadata[0].1;
    assert_eq!(roots[0], roots[1]);
    let printed = print_module(&module);
    assert!(printed.contains("!n = !{!0, !0}"), "roots were not shared");
}

#[test]
fn long_metadata_chain_does_not_overflow_the_stack() {
    let links = 30_000;
    let mut source = String::from("!named = !{!0}\n");
    for index in 0..links {
        source.push_str(&format!("!{index} = !{{!{}}}\n", index + 1));
    }
    source.push_str(&format!("!{links} = !{{i32 0}}\n"));
    let thread = std::thread::Builder::new()
        .stack_size(256 * 1024)
        .spawn(move || {
            let module = parse_module(&source).expect("parse long metadata chain");
            let printed = print_module(&module);
            assert!(printed.contains("i32 0"), "terminal metadata missing");
        })
        .expect("spawn parser thread");
    thread.join().expect("long metadata chain panicked");
}

#[test]
fn call_arg_attrs_have_one_slot_per_argument() {
    let source = r#"
declare void @g(i32, metadata)

define void @f() {
entry:
  call void @g(i32 1, metadata !"tag")
  ret void
}
"#;
    let module = parse_module(source).expect("parse call argument attributes");
    let function = module
        .functions
        .iter()
        .find_map(|(_, function)| (module.name(function.name) == "f").then_some(function))
        .expect("function f");
    let call = function
        .insts
        .iter()
        .find_map(|(_, inst)| match &inst.kind {
            llvm_rust_ir::InstKind::Call { data, .. } => Some(data),
            _ => None,
        })
        .expect("call instruction");
    assert_eq!(call.arg_attrs.len(), call.args.len());
}

#[test]
fn metadata_definitions_are_nodes_like_llparser() {
    // `parseStandaloneMetadata`: a number names a tuple or a specialized
    // node, never a string or a value.
    for (definition, message, at) in [
        ("!\"text\"", "expected '{' here", "\"text\""),
        ("!5", "expected '{' here", "5"),
        ("i32 5", "unexpected type in metadata definition", "i32"),
        (
            "metadata !{}",
            "unexpected type in metadata definition",
            "metadata",
        ),
        ("5", "Expected '!' here", "5"),
        ("distinct i32 5", "Expected '!' here", "i32"),
        ("!DIFoo(x: 1)", "expected metadata type", "!DIFoo"),
        ("!{!DIFoo()}", "expected metadata type", "!DIFoo"),
        (
            "!{}\n!0 = !{i32 1}\n!1 = !{}",
            "Metadata id is already used",
            "!1",
        ),
        (
            "!{}\n!0 = !{}\n!1 = !{}",
            "Metadata id is already used",
            "!1",
        ),
    ] {
        assert_debug_error(definition, message, at);
    }
}

/// `!0 = <definition>` fails with `message` where `at` was last written.
fn assert_debug_error(definition: &str, message: &str, at: &str) {
    let source = format!("!0 = {definition}\n");
    let error = parse_module(&source).expect_err(definition);
    assert_eq!(error.message, message, "{definition}");
    let start = error.span.expect("span").start as usize;
    assert!(
        source[start..].starts_with(at),
        "{definition}: at {:?}",
        &source[start..]
    );
}

#[test]
fn index_lists_and_record_types_fail_like_llparser() {
    for (line, message, at) in [
        (
            "extractvalue { i32 } undef",
            "expected ',' as start of index list",
            "ret void",
        ),
        (
            "extractvalue { i32 } undef, !dbg !0",
            "expected index",
            "!dbg",
        ),
        ("extractvalue { i32 } undef, -1", "expected integer", "-1"),
        (
            "extractvalue { i32 } undef, 4294967296",
            "expected 32-bit integer (too large)",
            "4294967296",
        ),
        (
            "#dbg_other(!0)",
            "expected debug record type here",
            "dbg_other",
        ),
    ] {
        let source = format!("define void @f() {{\n  {line}\n  ret void\n}}\n!0 = !{{}}\n");
        let error = parse_module(&source).expect_err(line);
        assert_eq!(error.message, message, "{line}");
        let start = error.span.expect("span").start as usize;
        assert!(
            source[start..].starts_with(at),
            "{line}: {:?}",
            &source[start..]
        );
    }
}

#[test]
fn debug_node_fields_are_checked_like_parse_md_field() {
    // LLParser checks each field's name and value as it reads them, and
    // the required fields at the closing parenthesis.
    for (definition, message, at) in [
        ("!DILocation(bad: 0)", "invalid field 'bad'", "bad"),
        ("!DILocation(line 1)", "expected field label here", "line"),
        (
            "!DILocation(line: 1, line: 2)",
            "field 'line' cannot be specified more than once",
            "line: 2",
        ),
        (
            "!DILocation(line: 1)",
            "missing required field 'scope'",
            ")",
        ),
        ("!DILocation(line: 1,)", "expected field label here", ")"),
        (
            "!DILocation(line: 1, !9)",
            "expected field label here",
            "!9",
        ),
        (
            "!DIExpression(DW_OP_constu, !2)",
            "expected unsigned integer",
            "!2",
        ),
        (
            "!GenericDINode(tag: 5, operands: {null,})",
            "expected metadata operand",
            "}",
        ),
        (
            "!GenericDINode(tag: 5, operands: {null !1})",
            "expected end of metadata node",
            "!1",
        ),
        (
            "!DIFile(filename: \"a\", directory: \"b\", checksumkind: null)",
            "invalid checksum kind 'checksumkind'",
            "null",
        ),
        ("!DIArgList()", "expected metadata type", "!DIArgList"),
        (
            "!DILocation(line: 1 scope: !1)",
            "expected ')' here",
            "scope",
        ),
        ("!DILocation(line: -1)", "expected unsigned integer", "-1"),
        (
            "!DILocation(column: 65536)",
            "value for 'column' too large, limit is 65535",
            "65536",
        ),
        ("!DILocation(scope: null)", "'scope' cannot be null", "null"),
        ("!DILocation(scope: 5)", "expected metadata operand", "5"),
        (
            "!DILocation(isImplicitCode: 1)",
            "expected 'true' or 'false'",
            "1",
        ),
        (
            "!DIFile(filename: null)",
            "expected string constant",
            "null",
        ),
        (
            "!DIFile(filename: \"a\", directory: \"b\", checksumkind: CSK_X)",
            "invalid checksum kind 'CSK_X'",
            "CSK_X",
        ),
        (
            "!DIGlobalVariable(name: \"\")",
            "'name' cannot be empty",
            "\"\"",
        ),
        (
            "!DISubrange(count: -2)",
            "value for 'count' too small, limit is -1",
            "-2",
        ),
        ("!DISubrange(count: null)", "'count' cannot be null", "null"),
        (
            "!DIBasicType(tag: DW_TAG_x)",
            "invalid DWARF tag 'DW_TAG_x'",
            "DW_TAG_x",
        ),
        (
            "!DIBasicType(tag: DW_ATE_signed)",
            "expected DWARF tag",
            "DW_ATE",
        ),
        (
            "!DIBasicType(flags: DIFlagPublic | DIFlagX)",
            "invalid debug info flag 'DIFlagX'",
            "DIFlagX",
        ),
        (
            "!DIBasicType(flags: DIFlagZero)",
            "invalid debug info flag 'DIFlagZero'",
            "DIFlagZero",
        ),
        (
            "!DISubprogram(spFlags: DISPFlagX)",
            "invalid subprogram debug info flag 'DISPFlagX'",
            "DISPFlagX",
        ),
        (
            "!DISubprogram(type: !{})",
            "missing 'distinct', required for !DISubprogram that is a Definition",
            "!DISubprogram",
        ),
        (
            "!DICompileUnit(bad: 1)",
            "missing 'distinct', required for !DICompileUnit",
            "!DICompileUnit",
        ),
        (
            "distinct !DICompileUnit(language: DW_LANG_x)",
            "invalid DWARF language 'DW_LANG_x'",
            "DW_LANG_x",
        ),
        (
            "distinct !DICompileUnit(dialect: \"simt\")",
            "expected DWARF language dialect",
            "\"simt\"",
        ),
        (
            "distinct !DICompileUnit(emissionKind: GNU)",
            "expected emission kind",
            "GNU",
        ),
        (
            "!DIAssignID()",
            "missing 'distinct', required for !DIAssignID()",
            "!DIAssignID",
        ),
        (
            "!DIExpression(DW_OP_x)",
            "invalid DWARF op 'DW_OP_x'",
            "DW_OP_x",
        ),
        ("!DIExpression(1, -1)", "expected unsigned integer", "-1"),
        ("!DIExpression(1,,2)", "expected unsigned integer", ",2"),
        (
            "!DIExpression(18446744073709551616)",
            "element too large, limit is 18446744073709551615",
            "18446744073709551616",
        ),
    ] {
        assert_debug_error(definition, message, at);
    }
}

#[test]
fn small_function_does_not_keep_a_large_body_arena() {
    let mut source = String::from("define void @large() {\nentry:\n");
    for index in 0..2000 {
        source.push_str(&format!("  %v{index} = add i32 {index}, 1\n"));
    }
    source.push_str("  ret void\n}\n\ndefine void @small() {\nentry:\n  ret void\n}\n");
    let module = parse_module(&source).expect("parse alternating function sizes");
    let small = module
        .functions
        .iter()
        .find_map(|(_, function)| (module.name(function.name) == "small").then_some(function))
        .expect("small function");
    assert!(
        small.insts.capacity() < 64,
        "small function retained {} instruction slots",
        small.insts.capacity()
    );
}

/// The values LLParser stores for debug-info fields, and how AsmWriter
/// prints them.
#[test]
fn debug_node_fields_keep_their_values_like_llvm() {
    for (node, printed_as) in [
        // An integer bound is an i64 constant; a written type stays.
        (
            r#"!DISubrangeType(name: "r", lowerBound: 1, upperBound: i32 10, stride: -2)"#,
            r#"!DISubrangeType(name: "r", baseType: null, lowerBound: i64 1, upperBound: i32 10, stride: i64 -2)"#,
        ),
        (
            "!DISubrange(count: i32 7, lowerBound: i8 -3)",
            "!DISubrange(count: 7, lowerBound: -3)",
        ),
        (
            "!DIBasicType(name: \"a\", size: 18446744073709551615)",
            "!DIBasicType(name: \"a\", size: 18446744073709551615)",
        ),
        // Without a key there is no PtrAuthData, and UINT32_MAX is no
        // address space.
        (
            "!DIDerivedType(tag: DW_TAG_pointer_type, baseType: null, align: 32, ptrAuthIsAddressDiscriminated: true)",
            "!DIDerivedType(tag: DW_TAG_pointer_type, baseType: null, align: 32)",
        ),
        (
            "!DIDerivedType(tag: DW_TAG_LLVM_ptrauth_type, baseType: null, ptrAuthKey: 2)",
            "!DIDerivedType(tag: DW_TAG_LLVM_ptrauth_type, baseType: null, ptrAuthKey: 2, ptrAuthIsAddressDiscriminated: false, ptrAuthIsaPointer: false, ptrAuthAuthenticatesNullValues: false)",
        ),
        (
            "!DIDerivedType(tag: DW_TAG_pointer_type, baseType: null, dwarfAddressSpace: 4294967295)",
            "!DIDerivedType(tag: DW_TAG_pointer_type, baseType: null)",
        ),
        // The packed flags print as one name each.
        (
            "!DIDerivedType(tag: DW_TAG_inheritance, baseType: null, flags: DIFlagIndirectVirtualBase |\nDIFlagVirtualInheritance\n| DIFlagPublic)",
            "!DIDerivedType(tag: DW_TAG_inheritance, baseType: null, flags: DIFlagPublic | DIFlagVirtualInheritance | DIFlagIndirectVirtualBase)",
        ),
        (
            "!GenericDINode(tag: DW_TAG_label, operands: {null, !DIExpression()})",
            "!GenericDINode(tag: DW_TAG_label, operands: {null, !DIExpression()})",
        ),
    ] {
        let printed = roundtrip(&format!("!n = !{{!0}}\n!0 = {node}\n"));
        assert!(
            printed.contains(&format!("!0 = {printed_as}\n")),
            "{node}:\n{printed}"
        );
    }
    let printed = roundtrip(
        r#"!n = !{!0}
!0 = distinct !DISubprogram(name: "f", type: !1, thisAdjustment: -4, spFlags: 0, unit: null)
!1 = !DISubroutineType(types: null)
"#,
    );
    assert!(printed.contains("thisAdjustment: -4,"), "{printed}");
    // A subrange's bounds compare by value.
    let printed = roundtrip(
        "!n = !{!0, !1, !2}\n!0 = !DISubrange(count: 16, stride: -2)\n\
         !1 = !DISubrange(count: i16 16, stride: i64 -2)\n!2 = !DISubrange(count: i64 16, stride: i8 -2)\n",
    );
    assert!(printed.contains("!n = !{!0, !0, !0}\n"), "{printed}");
    // `size: 0` is a constant and no size is null: two nodes, printed
    // alike, so the text does not read back as two.
    let module = parse_module(
        "!n = !{!0, !1}\n!0 = !DIBasicType(name: \"a\", size: 0)\n!1 = !DIBasicType(name: \"a\")\n",
    )
    .expect("parse sizes");
    let printed = print_module(&module);
    assert!(printed.contains("!n = !{!0, !1}\n"), "{printed}");
    assert!(
        printed.contains("!1 = !DIBasicType(name: \"a\")\n"),
        "{printed}"
    );
}

/// divergence D-0021: C++ fails an assertion on these field values, or
/// crashes on the last. Rust reads them as C++ without assertions does.
#[test]
fn debug_field_values_that_only_an_assertion_rejects_are_accepted() {
    for node in [
        "!DIBasicType(name: \"a\", flags: 2147483648)",
        "!DIStringType(name: \"a\", stringLength: !{})",
    ] {
        let printed = roundtrip(&format!("!n = !{{!0}}\n!0 = {node}\n"));
        assert!(printed.contains("!0 = !DI"), "{printed}");
    }
    let printed = roundtrip(
        "!n = !{!0}\n!0 = !DIFile(filename: \"a\", directory: \"b\", checksumkind: CSK_MD5, checksum: \"\")\n",
    );
    assert!(
        printed.contains("!0 = !DIFile(filename: \"a\", directory: \"b\")\n"),
        "{printed}"
    );
}

#[test]
fn separates_function_and_module_metadata_without_attribute_groups() {
    let source = r#"
define void @f() {
entry:
  ret void
}

!llvm.ident = !{!0}
!0 = !{!"example"}
"#;
    let module = parse_module(source).expect("parse metadata module");
    let text = print_module(&module);
    assert!(
        text.contains("}\n\n!llvm.ident = !{!0}"),
        "missing blank line before metadata: {text}"
    );
}

#[test]
fn wide_decimal_literals_round_once_at_target_precision() {
    let source = r#"
@next = global fp128 1.0000000000000000000000000000000002
@tenth = global fp128 0.1
@one = global fp128 1.0
@half_above = global half 1.0004882812500000000000001
"#;
    let printed = roundtrip(source);
    assert!(
        printed.contains("@next = global fp128 f0x3FFF0000000000000000000000000001"),
        "{printed}"
    );
    assert!(
        printed.contains("@tenth = global fp128 1.000000e-01"),
        "{printed}"
    );
    assert!(
        printed.contains("@one = global fp128 1.000000e+00"),
        "{printed}"
    );
    assert!(
        printed.contains("@half_above = global half 1.000980e+00"),
        "{printed}"
    );
}

#[test]
fn one_bit_byte_constants_print_as_integers() {
    let source = r#"
@zero = global b1 0
@one = global b1 1
"#;
    let printed = roundtrip(source);
    assert!(printed.contains("@zero = global b1 0"), "{printed}");
    assert!(printed.contains("@one = global b1 -1"), "{printed}");
    assert!(!printed.contains("true"), "{printed}");
    assert!(!printed.contains("false"), "{printed}");

    for source in ["@x = global b1 true", "@x = global b1 false"] {
        parse_module(source).expect_err("b1 does not accept i1 boolean spellings");
    }
    let i1 = roundtrip("@x = global i1 true\n@y = global i1 false\n");
    assert!(i1.contains("@x = global i1 true"), "{i1}");
    assert!(i1.contains("@y = global i1 false"), "{i1}");
}

#[test]
fn composite_debug_fields_roundtrip() {
    let source = r#"
@g = global i32 0, !type !0
!0 = !DICompositeType(tag: DW_TAG_array_type, size: 32, align: 64, num_extra_inhabitants: 7, specification: !1, enumKind: DW_APPLE_ENUM_KIND_Open, bitStride: !2)
!1 = !DICompositeType(tag: DW_TAG_structure_type, name: "S")
!2 = !DIExpression()
"#;
    let printed = roundtrip(source);
    assert!(printed.contains("num_extra_inhabitants: 7"), "{printed}");
    assert!(printed.contains("specification: !1"), "{printed}");
    assert!(
        printed.contains("enumKind: DW_APPLE_ENUM_KIND_Open"),
        "{printed}"
    );
    assert!(printed.contains("bitStride: !DIExpression()"), "{printed}");
}

#[test]
fn decimal_midpoint_and_subnormal_crossings_round_exactly() {
    let source = r#"
@double_long = global double 1.00000000000000011102230246251565404239
@fp128_long = global fp128 1.0000000000000000000000000000000000962965
@half_below_midpoint = global half 8.9406967e-8
@half_at_midpoint = global half 8.9406967163085938e-8
"#;
    let printed = roundtrip(source);
    assert!(
        printed.contains("@double_long = global double f0x3FF0000000000001"),
        "{printed}"
    );
    assert!(
        printed.contains("@fp128_long = global fp128 f0x3FFF0000000000000000000000000001"),
        "{printed}"
    );
    assert!(
        printed.contains("@half_below_midpoint = global half 5.960460e-08"),
        "{printed}"
    );
    assert!(
        printed.contains("@half_at_midpoint = global half 1.192090e-07"),
        "{printed}"
    );
}

#[test]
fn ppc_float_split_aligns_residual_after_high_carry() {
    let source = r#"
@below_two = global ppc_fp128 1.9999999999999999
@below_two_negative = global ppc_fp128 -1.9999999999999999
@below_one = global ppc_fp128 0.99999999999999999
@below_one_negative = global ppc_fp128 -0.99999999999999999
@tiny = global ppc_fp128 9.0e-324
@subnormal_below_midpoint = global ppc_fp128 7.4109846876186975e-324
@subnormal_below_midpoint_negative = global ppc_fp128 -7.4109846876186975e-324
"#;
    let printed = roundtrip(source);
    assert!(
        printed.contains("@below_two = global ppc_fp128 f0xBC9CD2B297D889BC4000000000000000"),
        "{printed}"
    );
    assert!(
        printed
            .contains("@below_two_negative = global ppc_fp128 f0x3C9CD2B297D889BCC000000000000000"),
        "{printed}"
    );
    assert!(
        printed.contains("@below_one = global ppc_fp128 f0xBC670EF54646D4983FF0000000000000"),
        "{printed}"
    );
    assert!(
        printed
            .contains("@below_one_negative = global ppc_fp128 f0x3C670EF54646D498BFF0000000000000"),
        "{printed}"
    );
    assert!(
        printed.contains("@tiny = global ppc_fp128 9.881310e-324"),
        "{printed}"
    );
    assert!(
        printed.contains("@subnormal_below_midpoint = global ppc_fp128 4.940660e-324"),
        "{printed}"
    );
    assert!(
        printed.contains("@subnormal_below_midpoint_negative = global ppc_fp128 -4.940660e-324"),
        "{printed}"
    );
}

#[test]
fn common_block_module_objc_and_generic_debug_nodes_roundtrip() {
    let source = r#"
!named = !{!0, !1, !2, !3, !4, !5}
!0 = !DIFile(filename: "a.c", directory: "/tmp")
!1 = !DICommonBlock(scope: null, declaration: null, name: "a", file: !0, line: 4)
!2 = !DIModule(scope: null, name: "M", configMacros: "-DNDEBUG", includePath: "/inc", apinotes: "/m.apinotes", file: !0, line: 1, isDecl: true)
!3 = !DIObjCProperty(name: "p", file: !0, line: 7, setter: "setP", getter: "getP", attributes: 7, type: null)
!4 = !GenericDINode(tag: DW_TAG_entry_point, header: "h", operands: {!0})
!5 = !DIExpression(DW_OP_LLVM_convert, 16, DW_ATE_unsigned, DW_OP_LLVM_convert, 32, DW_ATE_signed)
"#;
    let printed = roundtrip(source);
    assert!(
        printed.contains(
            "!DICommonBlock(scope: null, declaration: null, name: \"a\", file: !0, line: 4)"
        ),
        "{printed}"
    );
    assert!(
        printed.contains("!DIModule(scope: null, name: \"M\", configMacros: \"-DNDEBUG\", includePath: \"/inc\", apinotes: \"/m.apinotes\", file: !0, line: 1, isDecl: true)"),
        "{printed}"
    );
    assert!(
        printed.contains("!DIObjCProperty(name: \"p\", file: !0, line: 7, setter: \"setP\", getter: \"getP\", attributes: 7)"),
        "{printed}"
    );
    assert!(
        printed.contains("!GenericDINode(tag: DW_TAG_entry_point, header: \"h\", operands: {!0})"),
        "{printed}"
    );
    assert!(
        printed.contains("!DIExpression(DW_OP_LLVM_convert, 16, DW_ATE_unsigned, DW_OP_LLVM_convert, 32, DW_ATE_signed)"),
        "{printed}"
    );
}

fn rejects_or_fails_verification(source: &str) -> bool {
    match parse_module(source) {
        Err(_) => true,
        Ok(module) => verify_module(&module).is_err(),
    }
}

#[test]
fn rejects_invalid_debug_metadata_fields() {
    let cases = [
        r#"!0 = !DIFile(filename: "file")"#,
        r#"!0 = !DIFile(directory: "dir")"#,
        r#"!0 = !DIDerivedType(tag: DW_TAG_pointer_type)"#,
        r#"!0 = !DIDerivedType(baseType: !{})"#,
        r#"!0 = !DICompositeType(name: "Type")"#,
        r#"!0 = !DIEnumerator(value: 7)"#,
        r#"!0 = !DIEnumerator(name: "name")"#,
        r#"!0 = !DIImportedEntity(tag: DW_TAG_imported_module)"#,
        r#"!0 = !DILexicalBlock(line: 7)"#,
        r#"!0 = !DILexicalBlock(scope: null)"#,
        r#"!0 = !DILexicalBlockFile(scope: !{})"#,
        r#"!0 = !DILocalVariable()"#,
        r#"!0 = !DILocalVariable(scope: null)"#,
        r#"!0 = !DILocalVariable(scope: !{}, arg: 65536)"#,
        r#"!0 = !DILocalVariable(scope: !{}, arg: -1)"#,
        r#"!0 = !DILocation(line: 7)"#,
        r#"!0 = !DILocation(column: 65536, scope: !{})"#,
        r#"!0 = !DILocation(line: 3, scope: !{}, line: 3)"#,
        r#"!0 = !DINamespace(name: "Namespace")"#,
        r#"!0 = !DISubroutineType(flags: DIFlagPublic | DIFlagStaticMember)"#,
        r#"!0 = !DITemplateTypeParameter(name: "param")"#,
        r#"!0 = !DITemplateValueParameter(tag: DW_TAG_template_value_parameter, type: !{})"#,
        r#"!0 = !DISubrange(count: null)"#,
        r#"!0 = !GenericDINode(header: "header")"#,
        r#"!0 = !GenericDINode(tag: 65536)"#,
        r#"!0 = !GenericDINode(tag: "string")"#,
        r#"!0 = !GenericDINode(tag: DW_TAG_badtag)"#,
        r#"!0 = !DIGlobalVariable(name: "")"#,
        r#"!0 = !DISubprogram(flags: DIFlagUnknown, type: !1)
!1 = !DISubroutineType(types: null)"#,
        r#"!0 = distinct !DICompileUnit(language: 65536, file: !1)
!1 = !DIFile(filename: "a", directory: "b")"#,
        r#"!0 = distinct !DICompileUnit(language: DW_LANG_C99, emissionKind: 99, file: !1)
!1 = !DIFile(filename: "a", directory: "b")"#,
        r#"!0 = !DICompileUnit(language: DW_LANG_C99, file: !1)
!1 = !DIFile(filename: "a", directory: "b")"#,
        r#"!0 = !DISubprogram(isDefinition: true, type: !1)
!1 = !DISubroutineType(types: null)"#,
    ];
    for source in cases {
        assert!(
            rejects_or_fails_verification(source),
            "expected rejection for:\n{source}"
        );
    }
}

#[test]
fn rejects_local_linkage_with_nondefault_visibility() {
    let cases = [
        "define internal hidden void @f() {\nentry:\n  ret void\n}",
        "define private protected void @f() {\nentry:\n  ret void\n}",
        "@var = internal hidden global i32 0",
        "@var = private protected global i32 0",
        "@global = global i32 0\n@alias = internal hidden alias i32, ptr @global",
        "@global = global i32 0\n@alias = private protected alias i32, ptr @global",
    ];
    for source in cases {
        assert!(
            rejects_or_fails_verification(source),
            "expected rejection for:\n{source}"
        );
    }
}

#[test]
fn allows_valid_null_debug_operands_and_variant_part() {
    let source = r#"
!named = !{!0, !1, !2}
!0 = !DISubroutineType(types: null)
!1 = !DIDerivedType(tag: DW_TAG_pointer_type, baseType: null)
!2 = !DICompositeType(tag: DW_TAG_variant_part, scope: !3, size: 64, discriminator: !4)
!3 = !DICompositeType(tag: DW_TAG_structure_type, name: "S")
!4 = !DIDerivedType(tag: DW_TAG_member, name: "d", baseType: !5, flags: DIFlagArtificial)
!5 = !DIBasicType(name: "unsigned", size: 64, encoding: DW_ATE_unsigned)
"#;
    let printed = roundtrip(source);
    assert!(
        printed.contains("!DISubroutineType(types: null)"),
        "{printed}"
    );
    assert!(
        printed.contains("!DIDerivedType(tag: DW_TAG_pointer_type, baseType: null)"),
        "{printed}"
    );
    assert!(
        printed.contains("!DICompositeType(tag: DW_TAG_variant_part"),
        "{printed}"
    );
}

#[test]
fn rejects_invalid_casts_and_geps() {
    let cases = [
        r#"define <3 x i8> @f(<4 x i64> %x) {
  %y = trunc <4 x i64> %x to <3 x i8>
  ret <3 x i8> %y
}"#,
        r#"define i8 @f(<4 x i64> %x) {
  %y = trunc <4 x i64> %x to i8
  ret i8 %y
}"#,
        r#"define <2 x ptr> @f(<4 x ptr> %x) {
  %y = bitcast <4 x ptr> %x to <2 x ptr>
  ret <2 x ptr> %y
}"#,
        r#"define ptr @f(ptr %p) {
  %r = getelementptr {i32, i32}, ptr %p, i64 0, i64 1
  ret ptr %r
}"#,
        r#"define <2 x ptr> @f(<2 x ptr> %p) {
  %r = getelementptr [4 x i32], <2 x ptr> %p, i64 0, <3 x i32> zeroinitializer
  ret <2 x ptr> %r
}"#,
        r#"define <2 x ptr> @f(<2 x ptr> %p) {
  %r = getelementptr {i32, i32}, <2 x ptr> %p, <2 x i32> <i32 5, i32 9>, <2 x i32> <i32 0, i32 1>
  ret <2 x ptr> %r
}"#,
        r#"define <vscale x 2 x ptr> @f(<vscale x 2 x ptr> %p) {
  %r = getelementptr {i32, i32}, <vscale x 2 x ptr> %p, <vscale x 2 x i32> zeroinitializer, <vscale x 2 x i32> zeroinitializer
  ret <vscale x 2 x ptr> %r
}"#,
    ];
    for source in cases {
        assert!(
            rejects_or_fails_verification(source),
            "expected rejection for:\n{source}"
        );
    }
}

#[test]
fn allows_valid_casts_and_geps() {
    let cases = [
        r#"define b64 @f(ptr %p) {
  %r = bitcast ptr %p to b64
  ret b64 %r
}"#,
        r#"define <2 x float> @f(i64 %x) {
  %r = bitcast i64 %x to <2 x float>
  ret <2 x float> %r
}"#,
        r#"define <1 x i64> @f(<2 x i32> %x) {
  %r = bitcast <2 x i32> %x to <1 x i64>
  ret <1 x i64> %r
}"#,
        r#"@g = global [3 x {i32, i32}] zeroinitializer
@z = global <2 x ptr> getelementptr ([3 x {i32, i32}], <2 x ptr> zeroinitializer, <2 x i32> <i32 1, i32 2>, <2 x i32> <i32 2, i32 2>, <2 x i32> <i32 1, i32 1>)"#,
        r#"define <2 x ptr> @f(<2 x ptr> %p) {
  %r = getelementptr i32, <2 x ptr> %p, i64 1
  ret <2 x ptr> %r
}"#,
    ];
    for source in cases {
        let printed = roundtrip(source);
        assert!(!printed.is_empty(), "expected acceptance for:\n{source}");
    }
}

#[test]
fn rejects_invalid_uselistorder_directives() {
    let cases = [
        r#"define void @f() {
  %x = add i32 1, 2
  ret void
  uselistorder i32 %x, { 1, 0 }
}"#,
        r#"define void @f() {
  %x = add i32 1, 2
  %y = add i32 %x, 1
  ret void
  uselistorder i32 %x, { 1, 0 }
}"#,
        r#"define void @f(i32 %x) {
  ret void
  uselistorder float %x, { 1, 0 }
}"#,
        r#"define i32 @f(i32 %a) {
entry:
  br label %exit
  uselistorder i32 %a, { 1, 0 }
exit:
  ret i32 %a
}"#,
        r#"@g = global i32 0
@a1 = alias i32, ptr @g
@a2 = alias i32, ptr @g
@a3 = alias i32, ptr @g
uselistorder ptr @g, { 0, 0, 2 }"#,
        r#"@g = global i32 0
@a1 = alias i32, ptr @g
@a2 = alias i32, ptr @g
@a3 = alias i32, ptr @g
uselistorder ptr @g, { 0, 3, 1 }"#,
        r#"@g = global i32 0
@a1 = alias i32, ptr @g
@a2 = alias i32, ptr @g
@a3 = alias i32, ptr @g
uselistorder ptr @g, { 0, 1, 2 }"#,
        r#"@g = global i32 0
@a1 = alias i32, ptr @g
@a2 = alias i32, ptr @g
@a3 = alias i32, ptr @g
uselistorder ptr @g, { 1, 0 }"#,
        r#"@g = global i32 0
@a1 = alias i32, ptr @g
@a2 = alias i32, ptr @g
uselistorder ptr @g, { 1, 0, 2 }"#,
    ];
    for source in cases {
        assert!(
            rejects_or_fails_verification(source),
            "expected rejection for:\n{source}"
        );
    }
}

#[test]
fn a_function_body_ends_after_a_terminator() {
    // LLParser reads whole blocks until `}` or `uselistorder`.
    for (body, expected) in [
        ("", "2:1: function body requires at least one basic block"),
        (
            "  uselistorder i32 1, { 1, 0 }\n",
            "2:3: function body requires at least one basic block",
        ),
        ("  %x = add i32 1, 2\n", "3:1: expected instruction opcode"),
        (
            "  %x = add i32 1, 2\n  uselistorder i32 1, { 1, 0 }\n  ret void\n",
            "3:3: expected instruction opcode",
        ),
    ] {
        let source = format!("define void @f() {{\n{body}}}\n");
        assert_rejected_like_llparser(&source, expected);
    }
}

#[test]
fn allows_valid_uselistorder_directives() {
    let cases = [
        r#"define i32 @f(i32 %a) {
entry:
  %x = add i32 %a, 7
  %z = add i32 %a, 7
  %y = add i32 %x, %x
  br label %exit
exit:
  ret i32 %y
  uselistorder i32 7, { 1, 0 }
  uselistorder i32 %x, { 1, 0 }
}"#,
        r#"@g = global i32 0
@a1 = alias i32, ptr @g
@a2 = alias i32, ptr @g
uselistorder ptr @g, { 1, 0 }"#,
        r#"@g1 = global i5 7
@g2 = global i5 7
uselistorder i5 7, { 1, 0 }"#,
    ];
    for source in cases {
        let printed = roundtrip(source);
        assert!(!printed.is_empty(), "expected acceptance for:\n{source}");
    }
}

#[test]
fn rejects_invalid_address_spaces_pointer_to_pointer_and_names() {
    let cases = [
        r#"define void @f() {
  %y = alloca i32, addrspace(16777216)
  ret void
}"#,
        "target datalayout = \"A16777216\"\n",
        r#"define void @f(ptr %a) {
  %b = bitcast ptr %a to ptr*
  ret void
}"#,
        r#"define void @f(ptr addrspace(3) %a) {
  %b = bitcast ptr addrspace(3) %a to ptr addrspace(3)*
  ret void
}"#,
        "define void @f() {\n  %\"\0\" = add i32 1, 2\n  ret void\n}\n",
        "define void @f() {\n\"\0\":\n  ret void\n}\n",
        r#"define void @test(label %bb) {
bb:
  ret void
}"#,
        r#"define void @test() {
entry:
  ret void
bb:
  %phi = phi void ()
  ret void
}"#,
    ];
    for source in cases {
        assert!(
            rejects_or_fails_verification(source),
            "expected rejection for:\n{source:?}"
        );
    }
}

#[test]
fn allows_legacy_typed_pointers_and_max_address_space() {
    let cases = [
        r#"define void @f(i32* %p) {
  ret void
}"#,
        r#"define void @f() {
  %y = alloca i32, addrspace(16777215)
  ret void
}"#,
        r#"define void @f() {
  %x = add i32 1, 2
  ret void
}"#,
    ];
    for source in cases {
        let printed = roundtrip(source);
        assert!(!printed.is_empty(), "expected acceptance for:\n{source}");
    }
}

#[test]
fn rejects_musttail_ellipsis_mismatch_and_select_fastmath() {
    let cases = [
        r#"%struct.A = type { i32 }
declare ptr @f(ptr, ...)
define ptr @f_thunk(ptr %this) {
  %rv = musttail call ptr (ptr, ...) @f(ptr %this, ...)
  ret ptr %rv
}"#,
        r#"%struct.A = type { i32 }
declare ptr @f(ptr, ...)
define ptr @f_thunk(ptr %this, ...) {
  %rv = musttail call ptr (ptr, ...) @f(ptr %this)
  ret ptr %rv
}"#,
        r#"define i32 @f(i1 %c, i32 %v) {
  %s = select nnan i1 %c, i32 %v, i32 0
  ret i32 %s
}"#,
    ];
    for source in cases {
        assert!(
            rejects_or_fails_verification(source),
            "expected rejection for:\n{source}"
        );
    }
}

#[test]
fn allows_matching_musttail_ellipsis_and_float_select_fastmath() {
    let cases = [
        r#"declare ptr @f(ptr, ...)
define ptr @f_thunk(ptr %this, ...) {
  %rv = musttail call ptr (ptr, ...) @f(ptr %this, ...)
  ret ptr %rv
}"#,
        r#"define float @f(i1 %c, float %v) {
  %s = select nnan i1 %c, float %v, float 0.0
  ret float %s
}"#,
    ];
    for source in cases {
        let printed = roundtrip(source);
        assert!(!printed.is_empty(), "expected acceptance for:\n{source}");
    }
}

#[test]
fn rejects_duplicate_global_and_alias_definitions() {
    let cases = [
        "@g = global i32 0\n@g = global i32 0\n",
        "@g = global i32 0\n@a = alias i32, ptr @g\n@a = alias i32, ptr @g\n",
        "@g = external global i32\n@g = global i32 0\n",
    ];
    for source in cases {
        assert!(
            rejects_or_fails_verification(source),
            "expected rejection for:\n{source}"
        );
    }
}

#[test]
fn allows_forward_reference_then_global_definition() {
    let source = r#"@g = global ptr @h
@h = global i32 0
"#;
    let printed = roundtrip(source);
    assert!(printed.contains("@h = global i32 0"), "{printed}");
}

#[test]
fn rejects_non_first_class_global_type() {
    for source in [
        "@gv = global metadata undef\n",
        "@gv = global void\n",
        "@gv = global label\n",
    ] {
        assert!(
            rejects_or_fails_verification(source),
            "expected rejection for:\n{source}"
        );
    }
}

#[test]
fn validates_immarg_attribute_placement_and_combinations() {
    let cases = [
        "declare void @llvm.immarg.byval(ptr byval(i32) immarg)\n",
        "declare void @llvm.immarg.func() immarg\n",
        "declare immarg i32 @llvm.immarg.retattr(i32)\n",
    ];
    for source in cases {
        assert!(
            rejects_or_fails_verification(source),
            "expected rejection for:\n{source}"
        );
    }
    let valid = "declare void @llvm.test.immarg.range.i32(i32 immarg range(i32 -3, 4))\n";
    let printed = roundtrip(valid);
    assert!(printed.contains("immarg"), "{printed}");
}

#[test]
fn validates_target_extension_type_parameters() {
    for source in [
        "declare void @f(target(\"type\", i32, 0, void) %a)\n",
        "declare void @f(target(\"aarch64.svcount\", i32) %a)\n",
        "declare void @f(target(\"riscv.vector.tuple\", 99) %a)\n",
        "declare void @f(target(\"amdgcn.named.barrier\", i32) %a)\n",
        "declare void @f(target(\"amdgpu.stridemark\", i32) %a)\n",
        "declare void @f(target(\"amdgpu.stridemark\", 16, 32) %a)\n",
    ] {
        assert!(
            rejects_or_fails_verification(source),
            "expected rejection for:\n{source}"
        );
    }
    for source in [
        "declare void @f(target(\"atype\", i32, 0) %a)\n",
        "declare void @f(target(\"aarch64.svcount\") %a)\n",
        "declare void @f(target(\"riscv.vector.tuple\", <vscale x 4 x i32>, 2) %a)\n",
        "declare void @f(target(\"amdgcn.named.barrier\", 3) %a)\n",
    ] {
        roundtrip(source);
    }
}

#[test]
fn rejects_huge_instruction_alignments() {
    for source in [
        "define void @f() {\n  %p = alloca i1, align 8589934592\n  ret void\n}\n",
        "define void @f(ptr %p) {\n  load i1, ptr %p, align 8589934592\n  ret void\n}\n",
        "define void @f(ptr %p) {\n  store i1 false, ptr %p, align 8589934592\n  ret void\n}\n",
    ] {
        assert!(
            rejects_or_fails_verification(source),
            "expected rejection for:\n{source}"
        );
    }
    roundtrip("define void @f() {\n  %p = alloca i1, align 4294967296\n  ret void\n}\n");
}

#[test]
fn validates_type_attribute_syntax_and_byval_sizes() {
    for source in [
        "define void @f(ptr byval) {\n  ret void\n}\n",
        "define void @f(ptr byref) {\n  ret void\n}\n",
        "define void @f(ptr inalloca) {\n  ret void\n}\n",
        "define void @f() byref {\n  ret void\n}\n",
        "declare void @f(ptr byval(void))\n",
        "declare void @f(ptr byval(void ()))\n",
    ] {
        assert!(
            rejects_or_fails_verification(source),
            "expected rejection for:\n{source}"
        );
    }
    roundtrip("declare void @f(ptr byval(i32), ptr byref([4 x i8]), ptr inalloca(i32))\n");
}

#[test]
fn validates_safestack_and_builtin_positions() {
    for source in [
        "declare void @f(i32 safestack %x)\n",
        "declare safestack void @f()\n",
        "define void @f() #0 {\n  ret void\n}\nattributes #0 = { builtin }\n",
    ] {
        assert!(
            rejects_or_fails_verification(source),
            "expected rejection for:\n{source}"
        );
    }
    roundtrip("declare void @f() safestack\n");
    roundtrip(
        "declare void @f() nobuiltin\nattributes #0 = { builtin }\ndefine void @g() {\n  call void @f() #0\n  ret void\n}\n",
    );
}

/// LLParser::parseTargetDefinitions: `target` and `source_filename` lead
/// the module, the last data layout is the one parsed, and the errors are
/// C++'s, at its locations.
#[test]
fn target_definitions_lead_the_module() {
    let cases = [
        (
            "define void @f() {\n  ret void\n}\ntarget datalayout = \"e\"\n",
            "expected top-level entity",
            "target datalayout",
        ),
        (
            "@g = global i32 0\nsource_filename = \"x\"\n",
            "expected top-level entity",
            "source_filename",
        ),
        ("target foo = \"x\"\n", "unknown target property", "foo"),
        (
            "target triple \"x\"\n",
            "expected '=' after target triple",
            "\"x\"",
        ),
        (
            "target datalayout \"x\"\n",
            "expected '=' after target datalayout",
            "\"x\"",
        ),
        (
            "source_filename \"x\"\n",
            "expected '=' after source_filename",
            "\"x\"",
        ),
        ("global i32 0\n", "expected top-level entity", "global"),
    ];
    for (source, message, at) in &cases {
        let error = parse_module(source).expect_err(message);
        assert_eq!(error.message, *message, "{source}");
        let span = error.span.expect("a located error");
        assert_eq!(
            span.start as usize,
            source.find(at).expect("location text"),
            "{source}"
        );
    }
    // Only the last data layout is parsed: an invalid one before it is
    // never read, and an invalid last one fails at its string.
    let module = parse_module(
        "target datalayout = \"A99999999\"\ntarget datalayout = \"e\"\n@g = global i32 0\n",
    )
    .expect("the last layout counts");
    assert_eq!(module.data_layout(), Some("e"));
    let source =
        "target datalayout = \"e\"\ntarget datalayout = \"A99999999\"\n@g = global i32 0\n";
    let error = parse_module(source).expect_err("an invalid last layout");
    assert_eq!(error.message, "address space must be a 24-bit integer");
    assert_eq!(
        error.span.expect("a located error").start as usize,
        source.rfind('"').expect("quote") - 10
    );
    roundtrip(
        "source_filename = \"a\"\ntarget triple = \"x86_64-unknown-linux-gnu\"\n\
target datalayout = \"e-m:e-i64:64\"\nsource_filename = \"b\"\n@g = global i32 0\n",
    );
}

/// ConstantFoldCastInstruction folds a cast of poison, undef or a null
/// value before looking at the opcode; the outputs are C++ llvm-as and
/// llvm-dis's.
#[test]
fn casts_of_null_undef_and_poison_fold_like_llvm() {
    for (constant, folded) in [
        ("i64 bitcast (<2 x i32> zeroinitializer to i64)", "i64 0"),
        (
            "<2 x i32> bitcast (i64 0 to <2 x i32>)",
            "<2 x i32> zeroinitializer",
        ),
        ("i64 bitcast (<2 x float> zeroinitializer to i64)", "i64 0"),
        (
            "i128 bitcast (<4 x float> zeroinitializer to i128)",
            "i128 0",
        ),
        (
            "<2 x float> bitcast (i64 0 to <2 x float>)",
            "<2 x float> zeroinitializer",
        ),
        ("i64 bitcast (<2 x i32> <i32 0, i32 0> to i64)", "i64 0"),
        (
            "<2 x ptr> inttoptr (<2 x i64> zeroinitializer to <2 x ptr>)",
            "<2 x ptr> splat (ptr null)",
        ),
        (
            "<2 x i64> ptrtoint (<2 x ptr> zeroinitializer to <2 x i64>)",
            "<2 x i64> zeroinitializer",
        ),
        ("i32 ptrtoint (ptr addrspace(1) null to i32)", "i32 0"),
        ("i8 trunc (i32 0 to i8)", "i8 0"),
        ("i64 bitcast (<2 x i32> undef to i64)", "i64 undef"),
        (
            "<2 x i32> bitcast (i64 undef to <2 x i32>)",
            "<2 x i32> undef",
        ),
        ("i32 ptrtoint (ptr poison to i32)", "i32 poison"),
        ("ptr inttoptr (i64 undef to ptr)", "ptr undef"),
        ("i8 trunc (i32 undef to i8)", "i8 undef"),
        (
            "ptr addrspacecast (ptr addrspace(1) undef to ptr)",
            "ptr undef",
        ),
        // addrspacecast keeps a null value.
        (
            "ptr addrspacecast (ptr addrspace(1) null to ptr)",
            "ptr addrspacecast (ptr addrspace(1) null to ptr)",
        ),
        // Not all zero: one lane is poison.
        (
            "i64 bitcast (<2 x i32> <i32 0, i32 poison> to i64)",
            "i64 bitcast (<2 x i32> <i32 0, i32 poison> to i64)",
        ),
    ] {
        let printed = roundtrip(&format!("@g = global {constant}\n"));
        assert!(
            printed.contains(&format!("@g = global {folded}\n")),
            "{constant}:\n{printed}"
        );
    }
}

#[test]
fn enforces_immarg_range_at_call_sites() {
    // immarg is for intrinsics only (verifyFunctionAttrs).
    let source = r#"declare void @llvm.x.f(i32 immarg range(i32 -3, 4))
define void @g() {
  call void @llvm.x.f(i32 -4)
  ret void
}
"#;
    assert!(
        rejects_or_fails_verification(source),
        "expected out-of-range immarg rejection"
    );
    roundtrip(
        r#"declare void @llvm.x.f(i32 immarg range(i32 -3, 4))
define void @g() {
  call void @llvm.x.f(i32 -3)
  call void @llvm.x.f(i32 3)
  ret void
}
"#,
    );
}

#[test]
fn enforces_immarg_operands_are_immediate() {
    for (source, expected) in [
        (
            "declare void @llvm.x.f(i32 immarg)\ndefine void @g(i32 %x) {\n  call void @llvm.x.f(i32 %x)\n  ret void\n}\n",
            "immarg operand has non-immediate parameter",
        ),
        (
            "declare void @llvm.x.f(i32)\ndefine void @g() {\n  call void @llvm.x.f(i32 immarg 0)\n  ret void\n}\n",
            "immarg may not apply only to call sites",
        ),
        (
            "declare void @llvm.x.f(i32 immarg)\ndefine void @g() {\n  call void @llvm.x.f(i32 immarg range(i32 0, 4) 0)\n  ret void\n}\n",
            "range for immarg cannot be specified at call-site",
        ),
    ] {
        let module = parse_module(source).expect("parse immarg call");
        let errors = verify_module(&module).expect_err("immarg call must be rejected");
        assert!(
            errors
                .iter()
                .any(|error| format!("{error}").contains(expected)),
            "{source}: {errors:?}"
        );
    }
    roundtrip(
        "declare void @llvm.x.f(i32 immarg)\ndefine void @g() {\n  call void @llvm.x.f(i32 0)\n  ret void\n}\n",
    );
    roundtrip(
        "declare void @f(i32 range(i32 0, 4))\ndefine void @g(i32 %x) {\n  call void @f(i32 %x)\n  call void @f(i32 %x)\n  ret void\n}\n",
    );
}

#[test]
fn validates_mustprogress_and_call_align_positions() {
    for source in [
        "define void @f(i8 mustprogress %a) {\n  ret void\n}\n",
        "define mustprogress void @f(i8 %a) {\n  ret void\n}\n",
        "declare void @f()\ndefine void @g() {\n  call void @f() align 8\n  ret void\n}\n",
    ] {
        assert!(
            rejects_or_fails_verification(source),
            "expected rejection for:\n{source}"
        );
    }
    roundtrip("define void @f() mustprogress {\n  ret void\n}\n");
    roundtrip("declare void @f()\ndefine void @g() {\n  call void @f()\n  ret void\n}\n");
}

#[test]
fn rejects_trailing_commas_and_reordered_alloca_options() {
    for source in [
        "define void @f() {\n  %p = alloca i32, addrspace(1),\n  ret void\n}\n",
        "define void @f() {\n  %p = alloca i32, addrspace(1), align 4\n  ret void\n}\n",
    ] {
        assert!(
            rejects_or_fails_verification(source),
            "expected rejection for:\n{source}"
        );
    }
    roundtrip("define void @f() {\n  %p = alloca i32, align 4, addrspace(1)\n  ret void\n}\n");
    // The location's scope is no scope: the Verifier's CheckDI rejects it,
    // so llvm-as would strip the debug info, but the attachment parses.
    let source = "define void @f() {\n  %p = alloca i32, i32 4, align 4, addrspace(1), !dbg !0\n  ret void\n}\n!0 = !DILocation(line: 1, scope: !1)\n!1 = !{}\n";
    let module = parse_module(source).expect("parse");
    assert!(
        print_module(&module).contains("%p = alloca i32, i32 4, align 4, addrspace(1), !dbg !0"),
        "{}",
        print_module(&module)
    );
    let errors = verify_module(&module).expect_err("no scope");
    assert_eq!(errors.len(), 1);
    assert_eq!(errors[0].message, "location requires a valid scope");
}

#[test]
fn rejects_oversized_half_and_bfloat_hex_literals() {
    for source in [
        "define half @f() {\n  ret half 0xH5F2F00\n}\n",
        "define bfloat @f() {\n  ret bfloat 0xR5F2F00\n}\n",
    ] {
        assert!(
            rejects_or_fails_verification(source),
            "expected rejection for:\n{source}"
        );
    }
    roundtrip("define half @f() {\n  ret half 0xH3C00\n}\n");
    roundtrip("define bfloat @f() {\n  ret bfloat 0xR3F80\n}\n");
}

#[test]
fn rejects_duplicate_function_declarations_and_definitions() {
    for source in [
        "declare i32 @atoi(ptr) nounwind readonly\ndeclare i32 @atoi(ptr)\n",
        "declare void @f()\ndefine void @f() {\n  ret void\n}\n",
        "define void @f() {\n  ret void\n}\ndefine void @f() {\n  ret void\n}\n",
    ] {
        assert!(
            rejects_or_fails_verification(source),
            "expected rejection for:\n{source}"
        );
    }
    roundtrip(
        "define void @g() {\n  call void @f()\n  ret void\n}\ndefine void @f() {\n  ret void\n}\n",
    );
}

#[test]
fn rejects_recursive_identified_structs_and_unsized_initializers() {
    for source in [
        "%myTy = type { %myTy }\n",
        "%rt1 = type { i32, { i8, %rt2, i8 }, i32 }\n%rt2 = type { i64, { i6, %rt3 } }\n%rt3 = type { %rt1 }\n",
        "%t = type opaque\n@x = global %t undef\n",
    ] {
        assert!(
            rejects_or_fails_verification(source),
            "expected rejection for:\n{source}"
        );
    }
    roundtrip("%node = type { ptr, i32 }\n");
    roundtrip("%t = type opaque\n@x = external global %t\n");
}

#[test]
fn validates_ptrauth_constant_operand_types() {
    for source in [
        "@auth = global ptr ptrauth (i32 42, i32 0)\n",
        "@var = global i32 0\n@auth = global ptr ptrauth (ptr @var, i32 ptrtoint (ptr @var to i32))\n",
        "@var = global i32 0\n@auth = global ptr ptrauth (ptr @var, i32 2, i64 65535, i8 0)\n",
        "@var = global i32 0\n@auth = global ptr ptrauth (ptr @var, i32 2, ptr null, i64 ptrtoint (ptr @var to i64))\n",
        "@var = global i32 0\n@auth = global ptr ptrauth (ptr @var, i32 0, i64 65535, ptr null, i64 0)\n",
    ] {
        assert!(
            rejects_or_fails_verification(source),
            "expected rejection for:\n{source}"
        );
    }
    roundtrip(
        "@var = global i32 0\n@auth = global ptr ptrauth (ptr @var, i32 0, i64 0, ptr null, ptr null)\n",
    );
    roundtrip("@var = global i32 0\n@auth = global ptr ptrauth (ptr @var, i32 0)\n");
}

#[test]
fn validates_debug_expression_and_subrange_numeric_limits() {
    for source in [
        "!0 = !DIExpression(18446744073709551616)\n",
        "!0 = !DISubrange(count: 9223372036854775808)\n",
        "!0 = !DISubrange(count: 30, lowerBound: 9223372036854775808)\n",
        "!0 = !DISubrange(count: 30, lowerBound: -9223372036854775809)\n",
        "!named = !{!0}\n!0 = !DIExpression(0, 1, 9, 7, 2)\n",
    ] {
        assert!(
            rejects_or_fails_verification(source),
            "expected rejection for:\n{source}"
        );
    }
    roundtrip("!0 = !DIExpression(16, 18446744073709551615)\n");
    roundtrip("!0 = !DIExpression(16, 0)\n");
    roundtrip("!0 = !DIExpression(4096, 0, 32)\n");
    roundtrip("!0 = !DIExpression(159)\n");
    roundtrip("!0 = !DISubrange(count: 9223372036854775807, lowerBound: -9223372036854775808)\n");
}

/// The verifier checks a shared scope list once but reports its errors for
/// every instruction that has it, as C++ does.
#[test]
fn shared_invalid_scope_list_is_reported_for_each_user() {
    let source = r#"declare void @llvm.experimental.noalias.scope.decl(metadata)
define void @f(ptr %p) {
entry:
  call void @llvm.experimental.noalias.scope.decl(metadata !0)
  %a = load i64, ptr %p, !alias.scope !0
  %b = load i64, ptr %p, !noalias !0
  ret void
}
!0 = !{!"scope"}
"#;
    let module = parse_module(source).expect("parse shared invalid scope list");
    let errors = verify_module(&module).expect_err("invalid scope list must fail");
    let count = errors
        .iter()
        .filter(|error| {
            error
                .to_string()
                .contains("scope list must consist of MDNodes")
        })
        .count();
    assert_eq!(count, 3, "{errors:?}");
}

/// C++ stops a scope's checks at its first failure, a list's at its first
/// operand that is not a node, and a declaration's list at a wrong scope
/// count. It checks the declarations after the function's instructions.
#[test]
fn alias_scope_checks_stop_where_cpp_stops() {
    let messages = |source: &str| -> Vec<String> {
        let module = parse_module(source).expect("parses");
        verify_module(&module)
            .expect_err("invalid scopes fail")
            .iter()
            .map(|error| error.to_string())
            .collect()
    };
    // Each scope is wrong in its first and third operand and in its
    // domain's third operand: one error per scope, for every user.
    let errors = messages(
        r#"define void @f(ptr %p) {
  store i8 0, ptr %p, !alias.scope !0
  store i8 1, ptr %p, !noalias !0
  ret void
}
!0 = !{!1, !2}
!1 = !{i32 5, !3, i32 6}
!2 = !{i32 7, !3, i32 8}
!3 = !{!3, i1 false, i32 9}
"#,
    );
    assert_eq!(errors.len(), 4, "{errors:?}");
    assert!(
        errors
            .iter()
            .all(|error| error.contains("first scope operand must be self-referential or string")),
        "{errors:?}"
    );
    let errors = messages(
        r#"declare void @llvm.experimental.noalias.scope.decl(metadata)
define void @f(ptr %p) {
  call void @llvm.experimental.noalias.scope.decl(metadata !0)
  store i8 0, ptr %p, !alias.scope !4
  ret void
}
!0 = !{!1, !2}
!1 = !{i32 5, !3}
!2 = !{!2, !3}
!3 = !{!3}
!4 = !{!"x", !5, !1}
!5 = !{!5}
"#,
    );
    assert_eq!(errors.len(), 2, "{errors:?}");
    assert!(
        errors[0].contains("scope list must consist of MDNodes"),
        "{errors:?}"
    );
    assert!(
        errors[1].contains("!id.scope.list must point to a list with a single scope"),
        "{errors:?}"
    );
}

#[test]
fn rejects_invalid_alias_scope_metadata() {
    let cases = [
        r#"define void @f(ptr %p) {
entry:
  %v = load i64, ptr %p, !alias.scope !0
  ret void
}
!0 = !{!"scope"}
"#,
        r#"define void @f(ptr %p) {
entry:
  %v = load i64, ptr %p, !noalias !0
  ret void
}
!0 = !{!1}
!1 = distinct !{!1}
"#,
        r#"define void @f(ptr %p) {
entry:
  %v = load i64, ptr %p, !alias.scope !0
  ret void
}
!0 = !{!1}
!1 = distinct !{!1, !"domain"}
"#,
        r#"define void @f(ptr %p) {
entry:
  %v = load i64, ptr %p, !alias.scope !0
  ret void
}
!0 = !{!1}
!1 = distinct !{!1, !2, !"scope"}
!2 = distinct !{!2, i32 0}
"#,
        r#"declare void @llvm.experimental.noalias.scope.decl(metadata)

define void @f() {
entry:
  call void @llvm.experimental.noalias.scope.decl(metadata !0)
  ret void
}
!0 = !{!1, !2}
!1 = distinct !{!1, !3, !"s1"}
!2 = distinct !{!2, !3, !"s2"}
!3 = distinct !{!3, !"domain"}
"#,
        r#"define void @f(ptr %p) {
entry:
  %v = load i64, ptr %p, !alias.scope !0
  ret void
}
!0 = !{!1}
!1 = distinct !GenericDINode(tag: DW_TAG_namespace, header: !1, operands: {!2})
!2 = !{!"domain"}
"#,
    ];
    for source in cases {
        assert!(
            rejects_or_fails_verification(source),
            "expected rejection for:\n{source}"
        );
    }
}

#[test]
fn accepts_valid_alias_scope_metadata() {
    roundtrip(
        r#"declare void @llvm.experimental.noalias.scope.decl(metadata)

define void @f(ptr %p) {
entry:
  call void @llvm.experimental.noalias.scope.decl(metadata !0)
  %v = load i64, ptr %p, !alias.scope !0, !noalias !1
  ret void
}
!0 = !{!2}
!1 = !{!3}
!2 = distinct !{!2, !4, !"f: %p"}
!3 = distinct !{!3, !5, !"f: %v"}
!4 = distinct !{!4, !"f"}
!5 = distinct !{!5, !"f"}
"#,
    );
}

#[test]
fn ignores_unreachable_debug_expression() {
    let module =
        parse_module("!0 = !DIExpression(0, 1, 9, 7, 2)\n").expect("parse unused expression");
    verify_module(&module).expect("unreachable expression is not verified");
    assert!(!print_module(&module).contains("DIExpression"));
}

#[test]
fn validates_debug_record_fields_and_intrinsic_mixing() {
    for source in [
        "define void @f() {\n  #dbg_value(i32 0, i32 0, !DIExpression(), !0)\n  ret void\n}\n!0 = !{}\n",
        "define void @f() {\n  #dbg_value(i32 0, !0, !DIExpression(), i32 0)\n  ret void\n}\n!0 = !{}\n",
        "define void @f() {\n  #dbg_value(i32 0, !0, !DIExpression(), !1)\n  call void @llvm.dbg.value(metadata i32 0, metadata !0, metadata !DIExpression()), !dbg !1\n  ret void\n}\ndeclare void @llvm.dbg.value(metadata, metadata, metadata)\n!0 = !{}\n!1 = !{}\n",
        "define void @f() {\n  call void @llvm.dbg.value(metadata i32 0, metadata !0, metadata !DIExpression()), !dbg !1\n  #dbg_value(i32 0, !0, !DIExpression(), !1)\n  ret void\n}\ndeclare void @llvm.dbg.value(metadata, metadata, metadata)\n!0 = !{}\n!1 = !{}\n",
    ] {
        assert!(
            rejects_or_fails_verification(source),
            "expected rejection for:\n{source}"
        );
    }
    roundtrip(
        "define void @f() {\n  #dbg_value(i32 0, !0, !DIExpression(), !1)\n  ret void\n}\n!0 = !{}\n!1 = !DILocation(line: 1, scope: !0)\n",
    );
}

#[test]
fn validates_forward_global_and_function_types() {
    for source in [
        "@a = alias void (), ptr addrspace(1) @f\n\ndefine void @f() {\n  ret void\n}\n",
        "@a = alias i32, ptr addrspace(1) @g\n@g = global i32 0\n",
    ] {
        assert!(
            rejects_or_fails_verification(source),
            "expected rejection for:\n{source}"
        );
    }
    roundtrip("@a = alias void (), ptr @f\n\ndefine void @f() {\n  ret void\n}\n");
}

#[test]
fn validates_thinlto_summary_entries() {
    for source in [
        "^0 = ()\n",
        "^0 = gv: )(\n",
        "^0 = gv: (name: \"missing\")\n",
        "^1 = gv: (name: \"foo\"\n",
        "^0 = module: (path: \"x\", hash: (0, 0, 0, 0, 0))\n^1 = typeidCompatibleVTable: (name: \"_ZTS1A\", summary: ((offset: 16, ^0)))\n",
    ] {
        assert!(
            rejects_or_fails_verification(source),
            "expected rejection for:\n{source}"
        );
    }
    for source in [
        "^0 = flags: 2\n",
        "^0 = blockcount: 1234\n",
        // Only the bitcode writer needs the summary of a definition.
        "define void @foo() {\n  ret void\n}\n^1 = gv: (name: \"foo\")\n",
        "^0 = module: (path: \"x\", hash: (0, 0, 0, 0, 0))\n",
        "declare void @foo()\n^0 = gv: (name: \"foo\")\n^1 = typeidCompatibleVTable: (name: \"_ZTS1A\", summary: ((offset: 16, ^0)))\n",
        "define void @foo() {\n  ret void\n}\n^0 = gv: (name: \"foo\", summaries: (function: (module: ^1, insts: 1)))\n^1 = module: (path: \"x\", hash: (0, 0, 0, 0, 0))\n",
    ] {
        parse_module(source)
            .unwrap_or_else(|error| panic!("parse failed: {error}\n--- source ---\n{source}"));
    }
}

#[test]
fn validates_known_intrinsic_signatures() {
    for source in [
        "define void @test() {\n  call i8 @llvm.umax(i8 0, i16 1)\n  ret void\n}\n",
        "define void @test(float %a) {\n  call float @llvm.ceil.f32(float %a, float %a)\n  ret void\n}\n",
        "declare float @llvm.vector.reduce.fadd.f32.f64.v2f64(double, <2 x double>)\n",
        "declare double @llvm.vector.reduce.fadd.f64.f32.v2f64(float, <2 x double>)\n",
        "declare <2 x double> @llvm.vector.reduce.fadd.v2f64.f64.v2f64(double, <2 x double>)\n",
        "declare double @llvm.vector.reduce.fadd.f64.v2f64.v2f64(<2 x double>, <2 x double>)\n",
        "declare { <vscale x 2 x i32>, <vscale x 2 x i32>, <vscale x 2 x i32> } @llvm.vector.deinterleave3.nxv6i32(<vscale x 8 x i8>)\n",
    ] {
        assert!(
            rejects_or_fails_verification(source),
            "expected rejection for:\n{source}"
        );
    }
    let source = "declare i8 @llvm.umax.i8(i8, i8)\ndeclare float @llvm.ceil.f32(float)\ndeclare float @llvm.vector.reduce.fadd.f32.v2f32(float, <2 x float>)\ndeclare { <vscale x 2 x i32>, <vscale x 2 x i32>, <vscale x 2 x i32> } @llvm.vector.deinterleave3.nxv6i32(<vscale x 6 x i32>)\n";
    let module = parse_module(source).expect("parse valid intrinsics");
    verify_module(&module).expect("verify valid intrinsics");
}

#[test]
fn validates_debug_attachment_locations() {
    let source = "define void @f() {\n  %p = alloca i32, !dbg !0\n  ret void\n}\n!0 = !{}\n";
    assert!(
        rejects_or_fails_verification(source),
        "expected rejection for:\n{source}"
    );
    // LLParser rejects a record whose location is not a DILocation.
    let source = "define void @f() {\n  #dbg_value(i32 0, !0, !DIExpression(), !1)\n  ret void\n}\n!0 = !{}\n!1 = !{}\n";
    let error = parse_module(source).expect_err("invalid debug location");
    assert_eq!(error.message, "invalid debug location");
}

#[test]
fn rejects_implicit_unknown_intrinsics_but_allows_declarations() {
    let implicit = r#"
define void @f() {
  call i8 @llvm.foobar(i8 0, i16 1)
  ret void
}
"#;
    let error = parse_module(implicit).expect_err("implicit unknown intrinsic");
    assert!(
        error
            .to_string()
            .contains("unknown intrinsic 'llvm.foobar'"),
        "{error}"
    );

    let declared = r#"
declare i8 @llvm.foobar(i8, i16)
define void @f() {
  %r = call i8 @llvm.foobar(i8 0, i16 1)
  ret void
}
"#;
    parse_module(declared).expect("explicitly declared llvm name");
}

#[test]
fn upgrades_legacy_dbg_value_offset_argument() {
    let source = r#"
define void @f() {
  call void @llvm.dbg.value(metadata i32 0, i64 0, metadata !0, metadata !DIExpression()), !dbg !1
  ret void
}
declare void @llvm.dbg.value(metadata, i64, metadata, metadata)
!0 = !DILocalVariable(name: "x", scope: !2)
!1 = !DILocation(line: 1, scope: !2)
!2 = !{}
"#;
    let module = parse_module(source).expect("legacy dbg.value offset");
    let printed = print_module(&module);
    assert!(
        printed.contains("#dbg_value(i32 0, !0, !DIExpression()"),
        "{printed}"
    );
    assert!(!printed.contains("@llvm.dbg.value"), "{printed}");
}

#[test]
fn accepts_metadata_string_debug_field_values() {
    let source = r#"
!named = !{!0}
!0 = !DITemplateValueParameter(tag: DW_TAG_GNU_template_template_param, name: "param", value: !"template")
"#;
    let module = parse_module(source).expect("metadata string debug field");
    let printed = print_module(&module);
    assert!(printed.contains(r#"value: !"template""#), "{printed}");
}

#[test]
fn allows_callbr_to_amdgcn_kill() {
    let source = r#"
define void @f(i1 %c) {
  callbr void @llvm.amdgcn.kill(i1 %c) to label %cont [label %kill]
kill:
  unreachable
cont:
  ret void
}
"#;
    let module = parse_module(source).expect("callbr amdgcn.kill");
    verify_module(&module).expect("callbr amdgcn.kill verifies");
}

#[test]
fn allows_ctlz_without_is_zero_poison_flag() {
    let source = r#"
declare i32 @llvm.ctlz.i32.p0(i32, i1 immarg)
define i32 @f(i32 %a) {
  %r = call i32 @llvm.ctlz.i32.p0(i32 %a)
  ret i32 %r
}
"#;
    let module = parse_module(source).expect("legacy ctlz call");
    verify_module(&module).expect("legacy ctlz verifies");
}

#[test]
fn short_form_call_type_comes_from_its_arguments() {
    // LLParser::resolveFunctionType builds a short-form call's type from the
    // written arguments, never from the callee's declaration: with opaque
    // pointers a call may pass other types than the callee declares.
    let call = "define void @f(i64 %x) {\n  call void @g(i64 %x)\n  ret void\n}\n";
    let declaration = "declare void @g(ptr)\n";
    for source in [
        format!("{declaration}{call}"),
        format!("{call}{declaration}"),
    ] {
        let module = parse_module(&source).expect("parses");
        verify_module(&module).expect("the call's own type is consistent");
        let printed = print_module(&module);
        assert!(printed.contains("  call void @g(i64 %x)\n"), "{printed}");
        let reparsed = parse_module(&printed).expect("reparses");
        assert_eq!(print_module(&reparsed), printed);
    }
    // Nor is a short-form call variadic because its callee is.
    let module = parse_module(
        "declare void @g(i32, ...)\ndefine void @f() {\n  call void @g(i32 0)\n  ret void\n}\n",
    )
    .expect("parses");
    verify_module(&module).expect("verifies");
    assert!(print_module(&module).contains("  call void @g(i32 0)\n"));
}

#[test]
fn one_argument_ctlz_calls_upgrade_only_with_a_legacy_declaration() {
    // UpgradeIntrinsicFunction recognises the legacy form by the declaration;
    // a call that omits the flag of a current declaration stays as written
    // and fails verification, as in C++.
    let legacy = "declare i32 @llvm.ctlz.i32(i32)\n";
    let modern = "declare i32 @llvm.ctlz.i32(i32, i1)\n";
    for call in ["call i32 (i32) @llvm.ctlz.i32", "call i32 @llvm.ctlz.i32"] {
        let body = format!("define i32 @f(i32 %x) {{\n  %r = {call}(i32 %x)\n  ret i32 %r\n}}\n");
        for source in [format!("{legacy}{body}"), format!("{body}{legacy}")] {
            let module = parse_module(&source).expect("parses");
            verify_module(&module).expect("the legacy call is upgraded");
            let printed = print_module(&module);
            assert!(
                printed.contains("%r = call i32 @llvm.ctlz.i32(i32 %x, i1 false)"),
                "{printed}"
            );
            assert!(printed.contains("declare i32 @llvm.ctlz.i32(i32, i1 immarg)"));
        }
        for source in [format!("{modern}{body}"), format!("{body}{modern}")] {
            let module = parse_module(&source).expect("parses");
            let errors = verify_module(&module).expect_err("the flag is missing");
            assert!(
                errors.iter().any(|error| error
                    .to_string()
                    .contains("Intrinsic called with incompatible signature")),
                "{source}: {errors:?}"
            );
        }
    }
}

#[test]
fn legacy_ctlz_calls_the_upgrade_cannot_keep_are_rejected() {
    // divergence D-0016: C++ fails an assertion when the upgraded call's
    // argument or return type differs from the written one. Keeping the
    // written return type would give the call a function type that its
    // result slot does not match, and the bitcode reader would number every
    // later operand differently.
    let legacy = "declare i32 @llvm.ctlz.i32(i32)\n";
    let cases = [
        (
            format!("{legacy}define i32 @f(i32 %x) {{\n  call void @llvm.ctlz.i32(i32 %x)\n  ret i32 %x\n}}\n"),
            "call to @llvm.ctlz.i32 returns 'void' where its upgrade returns 'i32'",
        ),
        (
            format!("define i32 @f(i32 %x) {{\n  call void @llvm.ctlz.i32(i32 %x)\n  ret i32 %x\n}}\n{legacy}"),
            "call to @llvm.ctlz.i32 returns 'void' where its upgrade returns 'i32'",
        ),
        (
            format!("{legacy}define i64 @f(i32 %x) {{\n  %r = call i64 @llvm.ctlz.i32(i32 %x)\n  ret i64 %r\n}}\n"),
            "call to @llvm.ctlz.i32 returns 'i64' where its upgrade returns 'i32'",
        ),
        (
            format!("{legacy}define i32 @f(i64 %x) {{\n  %r = call i32 @llvm.ctlz.i32(i64 %x)\n  ret i32 %r\n}}\n"),
            "call to @llvm.ctlz.i32 passes 'i64' where its upgrade takes 'i32'",
        ),
        (
            "declare i32 @llvm.cttz.i32.p0(i32, i1)\ndefine i32 @f(i32 %x) {\n  call void @llvm.cttz.i32.p0(i32 %x)\n  ret i32 %x\n}\n".to_string(),
            "call to @llvm.cttz.i32.p0 returns 'void' where its upgrade returns 'i32'",
        ),
    ];
    for (source, expected) in cases {
        let error = parse_module(&source).expect_err("the upgrade cannot keep the call");
        assert!(error.to_string().contains(expected), "{source}: {error}");
    }
}

/// The call's function type, its return type and its result slot agree in
/// IR built in memory, or the bitcode writer would encode one and number
/// values by the other.
#[test]
fn verifier_checks_a_call_result_against_its_function_type() {
    let source = "declare i32 @g(i32)\ndefine i32 @f(i32 %x) {\n  %r = call i32 @g(i32 %x)\n  ret i32 %x\n}\n";
    let rewrite = |change: &dyn Fn(&mut Module, TypeId, TypeId) -> (TypeId, TypeId)| {
        let mut module = parse_module(source).expect("parses");
        verify_module(&module).expect("verifies as written");
        let i32_ty = module.types.intern(Type::Int(32));
        let void_ty = module.types.intern(Type::Void);
        let (fn_ty, ret_ty) = change(&mut module, i32_ty, void_ty);
        for function in module.functions.values_mut() {
            for instruction in function.insts.values_mut() {
                if let InstKind::Call { data, .. } = &mut instruction.kind {
                    data.fn_ty = fn_ty;
                    data.ret_ty = ret_ty;
                }
            }
        }
        verify_module(&module).expect_err("the call disagrees with itself")
    };
    let errors = rewrite(&|module, i32_ty, void_ty| {
        (module.types.function(void_ty, vec![i32_ty], false), i32_ty)
    });
    assert!(
        errors
            .iter()
            .any(|error| error.message == "call return type does not match its function type"),
        "{errors:?}"
    );
    let errors = rewrite(&|module, i32_ty, void_ty| {
        (module.types.function(void_ty, vec![i32_ty], false), void_ty)
    });
    assert!(
        errors
            .iter()
            .any(|error| error.message == "call result does not match its return type"),
        "{errors:?}"
    );
}

#[test]
fn upgrades_legacy_ctlz_declaration_and_call() {
    let source = r#"
declare i32 @llvm.ctlz.i32(i32)
define i32 @f(i32 %a) {
  %r = call i32 @llvm.ctlz.i32(i32 %a)
  ret i32 %r
}
"#;
    let module = parse_module(source).expect("legacy ctlz declaration");
    verify_module(&module).expect("legacy ctlz declaration verifies");
    let printed = print_module(&module);
    assert!(printed.contains("declare i32 @llvm.ctlz.i32(i32, i1 immarg)"));
    assert!(printed.contains("call i32 @llvm.ctlz.i32(i32 %a, i1 false)"));
}

#[test]
fn prints_zero_virtual_index_for_virtual_subprograms() {
    let source = r#"
!0 = distinct !DISubprogram(type: !1, virtuality: DW_VIRTUALITY_pure_virtual)
!1 = !DISubroutineType(types: null)
!2 = distinct !DISubprogram(type: !1, virtuality: DW_VIRTUALITY_none)
!named = !{!0, !1, !2}
"#;
    let module = parse_module(source).expect("virtual subprograms");
    let printed = print_module(&module);
    let pure = printed
        .lines()
        .find(|line| line.starts_with("!0 ="))
        .expect("pure virtual subprogram");
    assert!(pure.contains("virtualIndex: 0"));
    let none = printed
        .lines()
        .find(|line| line.starts_with("!2 ="))
        .expect("non-virtual subprogram");
    assert!(!none.contains("virtualIndex"));
}

#[test]
fn upgrades_legacy_lifetime_intrinsics() {
    let source = r#"
declare void @llvm.lifetime.start.p0(i64, ptr)
declare void @llvm.lifetime.end.p0(i64, ptr)
define void @f(ptr %p) {
  %a = alloca i8
  %b = bitcast ptr %a to ptr
  call void @llvm.lifetime.start.p0(i64 1, ptr %b)
  call void @llvm.lifetime.end(i64 1, ptr %p)
  %c = alloca i8, addrspace(3)
  call void @llvm.lifetime.start(i64 1, ptr addrspace(3) %c)
  ret void
}
"#;
    let module = parse_module(source).expect("legacy lifetime intrinsics");
    verify_module(&module).expect("legacy lifetime intrinsics verify");
    let printed = print_module(&module);
    assert!(printed.contains("call void @llvm.lifetime.start.p0(ptr %a)"));
    assert!(!printed.contains("call void @llvm.lifetime.end"));
    assert!(printed.contains("call void @llvm.lifetime.start.p3(ptr addrspace(3) %c)"));
    assert!(printed.contains("declare void @llvm.lifetime.start.p0(ptr captures(none))"));
    assert!(printed.contains("declare void @llvm.lifetime.end.p0(ptr captures(none))"));
    assert!(
        printed.contains("declare void @llvm.lifetime.start.p3(ptr addrspace(3) captures(none))")
    );
}

#[test]
fn rejects_register_intrinsic_signature_mismatch() {
    let source = r#"
declare i64 @llvm.read_register(metadata)
define i32 @f() {
  %r = call i32 @llvm.read_register(metadata !0)
  ret i32 %r
}
!0 = !{!"rax"}
"#;
    let module = parse_module(source).expect("register intrinsic");
    let errors = verify_module(&module).expect_err("signature mismatch");
    assert!(
        errors
            .iter()
            .any(|error| error.to_string().contains("incompatible signature")),
        "{errors:?}"
    );
}

#[test]
fn roundtrips_fastmath_flags_on_fp_casts() {
    let source = r#"
define void @f(float %x, i32 %i) {
  %a = fpext nnan float %x to double
  %b = fptrunc contract float %x to half
  %c = uitofp nsz nneg i32 %i to float
  %d = sitofp ninf nnan i32 %i to float
  ret void
}
"#;
    let printed = roundtrip(source);
    for expected in [
        "fpext nnan float",
        "fptrunc contract float",
        "uitofp nsz nneg i32",
        "sitofp nnan ninf i32",
    ] {
        assert!(printed.contains(expected), "missing {expected}: {printed}");
    }
}

#[test]
fn roundtrips_ptrtoaddr_instruction_and_constant() {
    let source = r#"
@i = global i32 0
@g = global i64 ptrtoaddr (ptr @i to i64)
define i64 @f(ptr %p) {
  %a = ptrtoaddr ptr %p to i64
  ret i64 %a
}
"#;
    let printed = roundtrip(source);
    assert!(printed.contains("ptrtoaddr (ptr @i to i64)"), "{printed}");
    assert!(
        printed.contains("%a = ptrtoaddr ptr %p to i64"),
        "{printed}"
    );
}

#[test]
fn roundtrips_riscv_vls_calling_convention() {
    let source = r#"
declare riscv_vls_cc(64) void @g()
define riscv_vls_cc(32) void @f() {
  call riscv_vls_cc(64) void @g()
  ret void
}
"#;
    let printed = roundtrip(source);
    assert!(
        printed.contains("define riscv_vls_cc(32) void @f()"),
        "{printed}"
    );
    assert!(
        printed.contains("declare riscv_vls_cc(64) void @g()"),
        "{printed}"
    );
    assert!(
        printed.contains("call riscv_vls_cc(64) void @g()"),
        "{printed}"
    );
}

#[test]
fn folds_integer_constant_expressions() {
    let source = r#"
@C = global i32 trunc (i64 42 to i32)
@F = global ptr inttoptr (i32 add (i32 5, i32 -5) to ptr)
@G = global ptr inttoptr (i32 sub (i32 5, i32 5) to ptr)
@H = global ptr inttoptr (i8 5 to ptr)
@I = global <2 x i32> bitcast (<4 x i16> <i16 -1, i16 -1, i16 -1, i16 -1> to <2 x i32>)
"#;
    let printed = roundtrip(source);
    assert!(printed.contains("@C = global i32 42"), "{printed}");
    assert!(printed.contains("@F = global ptr null"), "{printed}");
    assert!(printed.contains("@G = global ptr null"), "{printed}");
    assert!(
        printed.contains("@H = global ptr inttoptr (i8 5 to ptr)"),
        "{printed}"
    );
    assert!(
        printed.contains("@I = global <2 x i32> splat (i32 -1)"),
        "{printed}"
    );
}

#[test]
fn prints_a_shared_aggregate_after_computing_its_form() {
    let source = "@g = global { { [1 x i32] }, [1 x i32] } { { [1 x i32] } { [1 x i32] [i32 1] }, [1 x i32] [i32 1] }\n";
    let printed = roundtrip(source);
    assert!(
        printed.contains(
            "@g = global { { [1 x i32] }, [1 x i32] } { { [1 x i32] } { [1 x i32] [i32 1] }, [1 x i32] [i32 1] }"
        ),
        "{printed}"
    );
}

#[test]
fn canonicalizes_constant_gep_indices() {
    let source = r#"
@z = global <2 x ptr> getelementptr ([3 x { i32, i32 }], <2 x ptr> zeroinitializer, <2 x i32> <i32 1, i32 2>, <2 x i32> <i32 2, i32 3>, <2 x i32> <i32 1, i32 1>)
@scalar_index = global <2 x ptr> getelementptr (i16, <2 x ptr> zeroinitializer, i32 3)
@g = external global i8
@struct_index = global <2 x ptr> getelementptr ({ i8 }, <2 x ptr> <ptr @g, ptr @g>, <2 x i64> <i64 1, i64 1>, <2 x i32> <i32 0, i32 0>)
"#;
    let printed = roundtrip(source);
    assert!(
        printed.contains("getelementptr ([3 x { i32, i32 }], <2 x ptr> splat (ptr null), <2 x i32> <i32 1, i32 2>, <2 x i32> <i32 2, i32 3>, i32 1)"),
        "{printed}"
    );
    assert!(
        printed
            .contains("getelementptr (i16, <2 x ptr> splat (ptr null), <2 x i32> splat (i32 3))"),
        "{printed}"
    );
    assert!(
        printed.contains(
            "getelementptr ({ i8 }, <2 x ptr> <ptr @g, ptr @g>, <2 x i64> splat (i64 1), i32 0)"
        ),
        "{printed}"
    );
}

#[test]
fn uselistorder_reorders_predecessors() {
    let source = r#"
define i32 @f(i32 %a, i32 %b, i32 %c, i32 %d) {
entry:
  br label %first

0:
  %eh = mul i32 %e, %1
  %sum = add i32 %eh, %ef
  br label %preexit

preexit:
  %product = phi i32 [ %ef, %first ], [ %sum, %0 ]
  %backto0 = icmp slt i32 %product, -9
  br i1 %backto0, label %0, label %exit

exit:
  ret i32 %product

first:
  %e = add i32 %a, 7
  %f = add i32 %b, 7
  %g = add i32 %c, 8
  %1 = add i32 %d, 8
  %ef = mul i32 %e, %f
  %g1 = mul i32 %g, %1
  %goto0 = icmp slt i32 %g1, -9
  br i1 %goto0, label %0, label %preexit

  uselistorder i32 7, { 1, 0 }
  uselistorder i32 %1, { 1, 0 }
  uselistorder i32 %e, { 1, 0 }
  uselistorder label %0, { 1, 0 }
  uselistorder label %preexit, { 1, 0 }
}
"#;
    let module = parse_module(source).expect("parse use-list orders");
    // `i32 7` is ConstantData, which has no use list: C++ ignores its
    // directive, so only the other four are kept.
    assert_eq!(module.use_list_orders.len(), 4);
    let printed = print_module(&module);
    assert!(printed.contains("; preds = %preexit, %first"), "{printed}");
    assert!(printed.contains("; preds = %0, %first"), "{printed}");
}

#[test]
fn implicit_declarations_follow_sorted_request_order() {
    let source = r#"
define i32 @test(i8 %x, i8 %y) {
  %cmp = icmp sgt i8 %x, -1
  call void @llvm.assume(i1 %cmp)
  %max1 = call i8 @llvm.umax(i8 %x, i8 %y)
  %x.ext = zext i8 %x to i16
  %y.ext = zext i8 %y to i16
  %max2 = call i16 @llvm.umax(i16 %x.ext, i16 %y.ext)
  %x.ext2 = zext i8 %x to i32
  %y.ext2 = zext i8 %y to i32
  %max3 = call i32 @llvm.umax.i32(i32 %x.ext2, i32 %y.ext2)
  ret i32 %max3
}
"#;
    let printed = print_module(&parse_module(source).expect("parse implicit declarations"));
    let position = |needle: &str| {
        printed
            .find(needle)
            .unwrap_or_else(|| panic!("missing {needle} in\n{printed}"))
    };
    let assume = position("declare void @llvm.assume");
    let i16 = position("declare i16 @llvm.umax.i16");
    let i8 = position("declare i8 @llvm.umax.i8");
    let i32 = position("declare i32 @llvm.umax.i32");
    assert!(assume < i16 && i16 < i8 && i8 < i32, "{printed}");
}

#[test]
fn identical_debug_nodes_share_identity() {
    let source = r#"
!named = !{!0, !1}
!0 = !DIBasicType()
!1 = !DIBasicType()
"#;
    let printed = print_module(&parse_module(source).expect("parse duplicate debug nodes"));
    assert!(printed.contains("!named = !{!0, !0}"), "{printed}");
    assert_eq!(printed.matches("!DIBasicType()").count(), 1, "{printed}");
}

#[test]
fn forward_references_take_their_definition_order() {
    let source = r#"
define void @first() {
  call void @later()
  ret void
}
define void @later() {
  ret void
}
declare void @tail()
"#;
    let printed = print_module(&parse_module(source).expect("parse forward reference"));
    let position = |needle: &str| {
        printed
            .find(needle)
            .unwrap_or_else(|| panic!("missing {needle} in\n{printed}"))
    };
    assert!(
        position("define void @first") < position("define void @later")
            && position("define void @later") < position("declare void @tail"),
        "{printed}"
    );
}

#[test]
fn upgraded_intrinsic_declarations_follow_functions() {
    let source = r#"
declare i32 @llvm.ctlz.i32(i32)
define i32 @f(i32 %x) {
  %r = call i32 @llvm.ctlz.i32(i32 %x, i1 false)
  ret i32 %r
}
"#;
    let printed = print_module(&parse_module(source).expect("parse legacy ctlz"));
    assert!(
        printed.contains("declare i32 @llvm.ctlz.i32(i32, i1 immarg)"),
        "{printed}"
    );
    let function = printed.find("define i32 @f").expect("function");
    let declaration = printed
        .find("declare i32 @llvm.ctlz.i32")
        .expect("declaration");
    assert!(function < declaration, "{printed}");
}

#[test]
fn self_referential_debug_composite_is_distinct() {
    let printed = roundtrip(
        r#"
!0 = !DICompositeType(tag: DW_TAG_structure_type, name: "Base", vtableHolder: !0)
!named = !{!0}
"#,
    );
    assert!(
        printed.contains("distinct !DICompositeType"),
        "self-referential composite must be distinct:\n{printed}"
    );
}

#[test]
fn odr_member_uniquing_ignores_file_and_line() {
    let printed = roundtrip(
        r#"
!0 = !DICompositeType(tag: DW_TAG_structure_type, name: "S", identifier: "S")
!1 = !DIFile(filename: "a.h", directory: "")
!2 = !DIFile(filename: "b.h", directory: "")
!3 = !DIDerivedType(tag: DW_TAG_member, name: "field", scope: !0, file: !1, line: 1, baseType: !5)
!4 = !DIDerivedType(tag: DW_TAG_member, name: "field", scope: !0, file: !2, line: 2, baseType: !5)
!5 = !DIBasicType(name: "int", size: 32)
!named = !{!3, !4}
"#,
    );
    assert_eq!(printed.matches("DW_TAG_member").count(), 1, "{printed}");
    assert!(
        printed.contains("!named = !{!0, !0}"),
        "both members should share one identity:\n{printed}"
    );
}

#[test]
fn prints_cobol_language_name() {
    let printed = roundtrip(
        r#"
!0 = !DICompositeType(tag: DW_TAG_structure_type, runtimeLang: DW_LANG_Cobol85)
!named = !{!0}
"#,
    );
    assert!(
        printed.contains("runtimeLang: DW_LANG_Cobol85"),
        "{printed}"
    );
}

#[test]
fn prints_fixed_point_and_subrange_types() {
    let printed = roundtrip(
        r#"
!0 = !DIFixedPointType(name: "fp__decimal", size: 32, align: 32, encoding: DW_ATE_signed_fixed, kind: Decimal, factor: -4)
!1 = !DIFixedPointType(name: "fp__rational", size: 32, align: 32, encoding: DW_ATE_unsigned_fixed, kind: Rational, numerator: 1234, denominator: 5678)
!2 = !DISubrangeType(name: "sr__int_range", size: 32, align: 32, baseType: !3, lowerBound: i64 -7, upperBound: i64 23)
!3 = !DIBasicType(name: "int", size: 32, encoding: DW_ATE_signed)
!named = !{!0, !1, !2, !3}
"#,
    );
    assert!(
        printed.contains(
            r#"!DIFixedPointType(name: "fp__decimal", size: 32, align: 32, encoding: DW_ATE_signed_fixed, kind: Decimal, factor: -4)"#
        ),
        "{printed}"
    );
    assert!(
        printed.contains(
            r#"!DIFixedPointType(name: "fp__rational", size: 32, align: 32, encoding: DW_ATE_unsigned_fixed, kind: Rational, numerator: 1234, denominator: 5678)"#
        ),
        "{printed}"
    );
    assert!(
        printed.contains(
            r#"!DISubrangeType(name: "sr__int_range", size: 32, align: 32, baseType: !3, lowerBound: i64 -7, upperBound: i64 23)"#
        ),
        "{printed}"
    );
}

#[test]
fn prints_generic_subrange_constant_bounds() {
    let printed = roundtrip(
        r#"
!0 = !DIGenericSubrange(lowerBound: -20, upperBound: 0, stride: 4)
!named = !{!0}
"#,
    );
    assert!(
        printed.contains("!DIGenericSubrange(lowerBound: -20, upperBound: 0, stride: 4)"),
        "{printed}"
    );
}

/// LLParser's `MDStringField` reads an empty string as no string, so the two
/// types are one node, as in C++.
#[test]
fn empty_debug_name_is_the_missing_name() {
    let printed = roundtrip(
        r#"
!named = !{!0, !1}
!0 = !DIBasicType()
!1 = !DIBasicType(name: "")
"#,
    );
    assert!(printed.contains("!named = !{!0, !0}"), "{printed}");
    assert_eq!(printed.matches("!DIBasicType(").count(), 1, "{printed}");
    assert!(printed.contains("!0 = !DIBasicType()"), "{printed}");
}

#[test]
fn inrange_getelementptr_constant_keeps_zero_indices() {
    let printed = roundtrip(
        r#"
@nestedarray = global [2 x [4 x ptr]] zeroinitializer
@a = alias ptr, getelementptr inbounds inrange(0, 4) ([4 x ptr], ptr @nestedarray, i32 0, i32 0)
"#,
    );
    assert!(
        printed.contains(
            "@a = alias ptr, getelementptr inbounds inrange(0, 4) ([4 x ptr], ptr @nestedarray, i32 0, i32 0)"
        ),
        "{printed}"
    );
}

#[test]
fn upgrades_opaque_pointer_mem_intrinsics() {
    let printed = roundtrip(
        r#"
define void @test(ptr %p) {
  call void @llvm.memset.p0.i64(ptr %p, i8 55, i64 100, i32 4, i1 false)
  ret void
}
declare void @llvm.memset.p0.i64(ptr nocapture writeonly, i8, i64, i32, i1)
"#,
    );
    assert!(
        printed.contains("call void @llvm.memset.p0.i64(ptr align 4 %p, i8 55, i64 100, i1 false)"),
        "{printed}"
    );
    assert!(!printed.contains("i32 4"), "{printed}");
}

#[test]
fn accepts_undef_call_callee() {
    let printed = roundtrip(
        r#"
define void @f() {
  call void undef()
  ret void
}
"#,
    );
    assert!(printed.contains("call void undef()"), "{printed}");
}

#[test]
fn keeps_debug_info_with_local_globals_in_compile_unit() {
    let printed = roundtrip(
        r#"
!llvm.dbg.cu = !{!0}
!llvm.module.flags = !{!5}
!0 = distinct !DICompileUnit(language: DW_LANG_C, file: !1, globals: !2)
!1 = !DIFile(filename: "a.c", directory: "/")
!2 = !{!3}
!3 = !DIGlobalVariableExpression(var: !4, expr: !DIExpression())
!4 = distinct !DIGlobalVariable(name: "a", scope: !0, file: !1, line: 1, type: !6, isLocal: true, isDefinition: true)
!5 = !{i32 2, !"Debug Info Version", i32 3}
!6 = !DIBasicType(name: "i32", size: 32, encoding: DW_ATE_signed)
"#,
    );
    assert!(printed.contains("!llvm.dbg.cu = !{!0}"), "{printed}");
    assert!(printed.contains("isLocal: true"), "{printed}");
}

#[test]
fn upgrades_legacy_nvvm_intrinsics() {
    let printed = roundtrip(
        r#"
declare i32 @llvm.nvvm.atomic.add.gen.i.cta.i32.p0(ptr, i32)
declare i32 @llvm.nvvm.ldg.global.i.i32.p0(ptr, i32)
declare void @llvm.nvvm.barrier0()

define i32 @f(ptr %p, i32 %v) {
  %a = call i32 @llvm.nvvm.atomic.add.gen.i.cta.i32.p0(ptr %p, i32 %v)
  %l = call i32 @llvm.nvvm.ldg.global.i.i32.p0(ptr %p, i32 4)
  call void @llvm.nvvm.barrier0()
  %s = add i32 %a, %l
  ret i32 %s
}
"#,
    );
    assert!(printed.contains("atomicrmw add ptr %p, i32 %v syncscope(\"block\")"));
    assert!(printed.contains("load i32, ptr addrspace(1)"));
    assert!(printed.contains("!invariant.load"));
    assert!(printed.contains("call void @llvm.nvvm.barrier.cta.sync.aligned.all(i32 0)"));
}

#[test]
fn upgrades_legacy_aarch64_sve_load_intrinsics() {
    let printed = roundtrip(
        r#"
define <vscale x 32 x i8> @f(<vscale x 16 x i1> %pg, ptr %p) {
  %r = call <vscale x 32 x i8> @llvm.aarch64.sve.ld2.nxv32i8(<vscale x 16 x i1> %pg, ptr %p)
  ret <vscale x 32 x i8> %r
}
"#,
    );
    assert!(printed.contains("@llvm.aarch64.sve.ld2.sret.nxv16i8.p0"));
    assert!(printed.contains("@llvm.vector.insert.nxv32i8.nxv16i8"));
    assert!(printed.contains("extractvalue"));
}

#[test]
fn upgrades_objectsize_calls_with_all_arguments() {
    let source = r#"
declare i64 @llvm.objectsize.i64.p0(ptr, i1, i1)
define i1 @f(ptr %p) {
  %r = call i64 @llvm.objectsize.i64.p0(ptr %p, i1 false)
  %c = icmp eq i64 %r, 0
  ret i1 %c
}
"#;
    let module = parse_module(source).expect("legacy objectsize");
    let printed = print_module(&module);
    assert!(
        printed
            .contains("declare i64 @llvm.objectsize.i64.p0(ptr, i1 immarg, i1 immarg, i1 immarg)"),
        "{printed}"
    );
    assert!(
        printed.contains("call i64 @llvm.objectsize.i64.p0(ptr %p, i1 false, i1 false, i1 false)"),
        "{printed}"
    );
}

#[test]
fn objectsize_keeps_pointer_address_spaces_distinct() {
    let source = r#"
declare i64 @llvm.objectsize.i64.p0(ptr, i1)
declare i64 @llvm.objectsize.i64.p1(ptr addrspace(1), i1)
define void @f(ptr %p, ptr addrspace(1) %q) {
  %a = call i64 @llvm.objectsize.i64.p0(ptr %p, i1 false)
  %b = call i64 @llvm.objectsize.i64.p1(ptr addrspace(1) %q, i1 false)
  ret void
}
"#;
    let module = parse_module(source).expect("objectsize address spaces");
    verify_module(&module).expect("objectsize address spaces verify");
    let printed = print_module(&module);
    assert!(
        printed.contains("call i64 @llvm.objectsize.i64.p0(ptr %p, i1 false, i1 false, i1 false)"),
        "{printed}"
    );
    assert!(
        printed.contains(
            "call i64 @llvm.objectsize.i64.p1(ptr addrspace(1) %q, i1 false, i1 false, i1 false)"
        ),
        "{printed}"
    );
}

#[test]
fn zero_gep_index_through_bitcast_folds() {
    let source = r#"
@x = global i8 0
@y = global ptr getelementptr (i8, ptr @x, i64 bitcast (i64 0 to i64))
"#;
    let module = parse_module(source).expect("parse zero gep through bitcast");
    let printed = print_module(&module);
    assert!(printed.contains("@y = global ptr @x"), "{printed}");
}

#[test]
fn removes_lifetime_call_through_nonzero_gep() {
    let source = r#"
declare void @llvm.lifetime.start(i64, ptr)
define void @f() {
  %a = alloca i8
  %p = getelementptr i8, ptr %a, i64 1
  call void @llvm.lifetime.start(i64 1, ptr %p)
  ret void
}
"#;
    let module = parse_module(source).expect("lifetime through nonzero gep");
    let printed = print_module(&module);
    assert!(
        !printed.contains("call void @llvm.lifetime.start"),
        "{printed}"
    );
    assert!(
        printed.contains("declare void @llvm.lifetime.start.p0(ptr"),
        "{printed}"
    );
}

#[test]
fn removes_lifetime_call_through_dynamic_gep() {
    let source = r#"
declare void @llvm.lifetime.start(i64, ptr)
define void @f(i64 %i) {
  %a = alloca i8
  %p = getelementptr i8, ptr %a, i64 %i
  call void @llvm.lifetime.start(i64 1, ptr %p)
  ret void
}
"#;
    let module = parse_module(source).expect("lifetime through dynamic gep");
    let printed = print_module(&module);
    assert!(
        !printed.contains("call void @llvm.lifetime.start"),
        "{printed}"
    );
}

#[test]
fn quoted_align_attribute_survives_align_extraction() {
    let source = r#"
define void @f() "align 8" align 16 {
  ret void
}
"#;
    let printed = roundtrip(source);
    assert!(
        printed.contains("define void @f() #0 align 16"),
        "{printed}"
    );
    assert!(
        printed.contains(r#"attributes #0 = { "align 8" }"#),
        "{printed}"
    );
}

#[test]
fn scalable_zero_vector_extract_keeps_unknown_lanes() {
    let source = r#"
@in_range = global i128 extractelement (<vscale x 2 x i128> zeroinitializer, i32 1)
@unknown = global i128 extractelement (<vscale x 2 x i128> zeroinitializer, i32 2)
"#;
    let printed = roundtrip(source);
    assert!(printed.contains("@in_range = global i128 0"), "{printed}");
    assert!(
        printed.contains(
            "@unknown = global i128 extractelement (<vscale x 2 x i128> zeroinitializer, i32 2)"
        ),
        "{printed}"
    );
}

#[test]
fn b1_constants_use_integer_spelling() {
    let source = r#"
@t = global b1 1
@f = global b1 0
@v = global <2 x b1> <b1 1, b1 0>
"#;
    let printed = roundtrip(source);
    assert!(printed.contains("@t = global b1 -1"), "{printed}");
    assert!(printed.contains("@f = global b1 0"), "{printed}");
    assert!(!printed.contains("b1 true"), "{printed}");
    assert!(!printed.contains("b1 false"), "{printed}");
}

#[test]
fn uselistorder_counts_are_per_function() {
    let source = r#"
define i32 @f(i32 %x) {
entry:
  %a = add i32 %x, %x
  ret i32 %a
  uselistorder i32 %x, { 1, 0 }
}
define i32 @g(i32 %y) {
entry:
  ret i32 %y
}
"#;
    let module = parse_module(source).expect("uselistorder per function");
    let order = module
        .use_list_orders
        .iter()
        .find(|order| order.function.is_some())
        .expect("local uselistorder");
    assert_eq!(order.indices, vec![0, 1]);
    parse_module(&print_module(&module)).expect("reparse uselistorder per function");
}

#[test]
fn cyclic_lifetime_pointer_in_unreachable_block_terminates() {
    let source = r#"
declare void @llvm.lifetime.end(i64, ptr)
define void @f() {
entry:
  ret void
dead:
  %p = getelementptr i8, ptr %p, i64 0
  call void @llvm.lifetime.end(i64 1, ptr %p)
  unreachable
}
"#;
    let module = parse_module(source).expect("cyclic lifetime pointer");
    let printed = print_module(&module);
    assert!(
        !printed.contains("call void @llvm.lifetime.end"),
        "{printed}"
    );
    parse_module(&printed).expect("reparse cyclic lifetime pointer");
}

#[test]
fn remangles_mismangled_lifetime_declaration_from_pointer_type() {
    let source = r#"
declare void @llvm.lifetime.start.p0(ptr addrspace(3))
define void @f() {
  %p = alloca i8, addrspace(3)
  call void @llvm.lifetime.start.p0(ptr addrspace(3) %p)
  ret void
}
"#;
    let module = parse_module(source).expect("mismangled lifetime declaration");
    let printed = print_module(&module);
    assert!(
        printed.contains("declare void @llvm.lifetime.start.p3(ptr addrspace(3)"),
        "{printed}"
    );
    assert!(
        printed.contains("call void @llvm.lifetime.start.p3(ptr addrspace(3) %p)"),
        "{printed}"
    );
    parse_module(&printed).expect("reparse mismangled lifetime declaration");
}

#[test]
fn removing_lifetime_marker_keeps_debug_record() {
    let source = r#"
declare void @llvm.lifetime.end.p0(i64, ptr)
define void @f(ptr %p) {
entry:
  #dbg_value(ptr %p, !0, !DIExpression(), !1)
  call void @llvm.lifetime.end.p0(i64 1, ptr %p)
  ret void
}
!0 = !DILocalVariable(name: "p", scope: !2)
!1 = !DILocation(line: 1, scope: !2)
!2 = !{}
"#;
    let module = parse_module(source).expect("lifetime marker with debug record");
    let printed = print_module(&module);
    assert!(printed.contains("#dbg_value(ptr %p"), "{printed}");
    assert!(
        !printed.contains("call void @llvm.lifetime.end"),
        "{printed}"
    );
    let id = module.ordered_functions()[0];
    let function = &module.functions[id];
    let block = function.blocks.iter().next().expect("entry block").0;
    let ret = *function.blocks[block].insts.last().expect("terminator");
    assert_eq!(function.inst_metadata.debug_records(ret).len(), 1);
}

#[test]
fn drops_debug_record_with_non_variable_metadata() {
    let source = r#"
define void @f(ptr %p) {
entry:
  #dbg_value(ptr %p, !0, !DIExpression(), !1)
  ret void
}
!0 = !{}
!1 = !DILocation(line: 1, scope: !0)
"#;
    let module = parse_module(source).expect("invalid debug record variable");
    let printed = print_module(&module);
    assert!(!printed.contains("#dbg_value"), "{printed}");

    let legacy = r#"
define void @f() {
  call void @llvm.dbg.value(metadata i32 0, i64 0, metadata !0, metadata !DIExpression()), !dbg !1
  ret void
}
declare void @llvm.dbg.value(metadata, i64, metadata, metadata)
!0 = !{}
!1 = !{}
"#;
    // The call's `!dbg` is no location: LLParser rejects it.
    let error = parse_module(legacy).expect_err("invalid !dbg");
    assert_eq!(error.message, "invalid !dbg metadata");
}

#[test]
fn folds_null_vector_extract_to_null() {
    let source = r#"
@p = global ptr extractelement (<2 x ptr> zeroinitializer, i32 0)
"#;
    let module = parse_module(source).expect("null vector extractelement");
    let printed = print_module(&module);
    assert!(printed.contains("@p = global ptr null"), "{printed}");
}

#[test]
fn folds_null_vector_insert_and_shuffle() {
    let source = r#"
@g = global i32 1
@x = global <2 x ptr> insertelement (<2 x ptr> zeroinitializer, ptr @g, i32 0)
@y = global <2 x ptr> shufflevector (<2 x ptr> zeroinitializer, <2 x ptr> zeroinitializer, <2 x i32> zeroinitializer)
"#;
    let module = parse_module(source).expect("null vector insert and shuffle");
    verify_module(&module).expect("null vector insert and shuffle verify");
    let printed = print_module(&module);
    assert!(
        printed.contains("@x = global <2 x ptr> <ptr @g, ptr null>"),
        "{printed}"
    );
    assert!(
        printed.contains("@y = global <2 x ptr> splat (ptr null)"),
        "{printed}"
    );
    parse_module(&printed).expect("reparse null vector insert and shuffle");
}

#[test]
fn keeps_branch_weights_with_expected_provenance() {
    let source = r#"
define void @f(i1 %c) {
entry:
  br i1 %c, label %a, label %b, !prof !0
a:
  ret void
b:
  ret void
}
!0 = !{!"branch_weights", !"expected", i32 1, i32 2}
"#;
    let mut module = parse_module(source).expect("branch weights with expected");
    module.drop_invalid_branch_weights();
    let printed = print_module(&module);
    assert!(printed.contains("!prof !0"), "{printed}");
    assert!(printed.contains("!\"expected\""), "{printed}");
}

/// parseAlloc starts from address space 0, whatever the data layout says,
/// and the printer names any other one.
#[test]
fn an_alloca_without_an_address_space_is_in_address_space_zero() {
    let printed = roundtrip(
        "target datalayout = \"A5\"\ndefine void @f() {\n  %p = alloca i32\n  \
         %q = alloca i32, addrspace(5)\n  ret void\n}\n",
    );
    assert!(printed.contains("%p = alloca i32, align 4\n"), "{printed}");
    assert!(
        printed.contains("%q = alloca i32, align 4, addrspace(5)\n"),
        "{printed}"
    );
}

/// LLParser merges attribute groups over the attributes written directly,
/// before or after them.
#[test]
fn an_attribute_groups_allockind_overrides_a_direct_one() {
    let source = |attrs: &str, group: &str| {
        format!("declare ptr @a(i64) {attrs}\nattributes #0 = {{ allockind(\"{group}\") }}\n")
    };
    for attrs in ["#0 allockind(\"free\")", "allockind(\"free\") #0"] {
        let module = parse_module(&source(attrs, "alloc")).expect("parse");
        verify_module(&module).expect("the group's alloc counts");
    }
    let module = parse_module(&source("allockind(\"alloc\") #0", "free")).expect("parse");
    let errors = verify_module(&module).expect_err("the group's free counts");
    assert!(
        errors[0]
            .message
            .starts_with("'allockind(\"free\")' requires a void or integer return type"),
        "{errors:?}"
    );
}

/// The errors and positions of LLParser's switch, extractvalue, insertvalue,
/// alloca and redefinition checks.
#[test]
fn parse_errors_point_where_llparser_points() {
    let body = |text: &str| {
        format!("define void @f(i32 %x, ptr %p, {{ i32, i32 }} %a) {{\n  {text}\n  ret void\n}}\n")
    };
    for (text, message, at) in [
        (
            "switch i32 %x, label %b [ i32 1, label %b i32 1, label %b ]",
            "duplicate case value in switch",
            "i32 1, label %b ]",
        ),
        (
            "switch i32 %x, label %b [ i32 undef, label %b ]",
            "case value is not a constant integer",
            "i32 undef",
        ),
        (
            "switch ptr %p, label %b [ ptr null, label %b ]",
            "switch condition must have integer type",
            "ptr %p, label",
        ),
        (
            "%r = extractvalue i32 %x, 0",
            "extractvalue operand must be aggregate type",
            "i32 %x, 0",
        ),
        (
            "%r = extractvalue { i32, i32 } %a, 5",
            "invalid indices for extractvalue",
            "{ i32, i32 } %a, 5",
        ),
        (
            "%r = insertvalue { i32, i32 } %a, i64 0, 1",
            "insertvalue operand and field disagree in type: 'i64' instead of 'i32'",
            "i64 0, 1",
        ),
        ("%r = alloca foo", "expected type", "foo"),
        (
            "%r = alloca void",
            "void type only allowed for function results",
            "void\n  ret",
        ),
        (
            "%r = alloca i32, float 4.0",
            "element count must have integer type",
            "float 4.0",
        ),
        (
            "%r = add i32 1, 2\n  %r = add i32 3, 4",
            "multiple definition of local value named 'r'",
            "%r = add i32 3",
        ),
    ] {
        let source = body(text);
        let error = parse_module(&source).expect_err(message);
        assert_eq!(error.message, message, "{source}");
        let start = error.span.expect("a located error").start as usize;
        assert!(
            source[start..].starts_with(at),
            "{message}: {}",
            &source[start..]
        );
    }
    let source = "@a = global i32 0\n@a = global i32 0\n@b = global i32 0\n";
    let error = parse_module(source).expect_err("redefinition");
    assert_eq!(error.message, "redefinition of global '@a'");
    assert_eq!(error.span.expect("a located error").start, 18);
}

#[test]
fn a_variable_and_a_function_cannot_share_a_name() {
    for (source, expected) in [
        (
            "@f = global i32 0\ndeclare void @f()\n",
            "redefinition of function '@f'",
        ),
        (
            "@f = global i32 0\ndefine void @f() {\n  ret void\n}\n",
            "redefinition of function '@f'",
        ),
        (
            "declare void @f()\n@f = global i32 0\n",
            "redefinition of global '@f'",
        ),
        (
            "declare void @f()\n@f = alias i32, ptr @g\n@g = global i32 0\n",
            "redefinition of global '@f'",
        ),
    ] {
        let error = parse_module(source).expect_err(source);
        assert_eq!(error.message, expected);
    }
    // A call before the variable is a forward reference to it.
    let source = "define void @g() {\n  call void @f()\n  ret void\n}\n@f = global i32 0\n";
    parse_module(source).expect("a call of a variable");
}

/// A value of an instruction is printed after a message as the whole
/// instruction, and one instruction's failures do not each print it.
#[test]
fn verifier_dumps_print_an_instruction_argument_in_full_and_are_bounded() {
    let module = parse_module(
        "declare ptr @llvm.returnaddress.p0(i32)\ndefine ptr @f(i32 %x) {\n  \
         %n = add i32 %x, 1\n  %y = call ptr @llvm.returnaddress.p0(i32 %n)\n  ret ptr %y\n}\n",
    )
    .expect("parse");
    let errors = verify_module(&module).expect_err("an immarg that is no immediate");
    assert_eq!(
        errors[0].notes,
        [
            "  %n = add i32 %x, 1",
            "  %y = call ptr @llvm.returnaddress.p0(i32 %n)"
        ]
    );
    let count = 200;
    let source = format!(
        "define void @f() {{\n  call void (...) @g({})\n  ret void\n}}\ndeclare void @g(...)\n",
        vec!["i32 align 8 1"; count].join(", ")
    );
    let module = parse_module(&source).expect("parse");
    let errors = verify_module(&module).expect_err("align on an integer");
    let dumped: usize = errors
        .iter()
        .flat_map(|error| &error.notes)
        .map(String::len)
        .sum();
    assert!(dumped < 9 * source.len(), "{dumped} bytes of notes");
}

#[test]
fn wmma_upgrades_only_the_intrinsics_autoupgrade_names() {
    // An iu4 call with today's six operands is not a legacy form: its implicit
    // declaration keeps the call's parameters, so the immarg operands are
    // constants (UpgradeIntrinsicFunction upgrades no other wmma).
    let source = "define <8 x i32> @f(i32 %b) {\n  %r = call <8 x i32> @llvm.amdgcn.wmma.i32.16x16x16.iu4.v8i32.i32(i1 0, i32 %b, i1 0, i32 %b, <8 x i32> zeroinitializer, i1 0)\n  ret <8 x i32> %r\n}\n";
    let module = parse_module(source).expect("iu4 wmma");
    verify_module(&module).expect("iu4 wmma verifies");
    let printed = print_module(&module);
    assert!(
        printed.contains("declare <8 x i32> @llvm.amdgcn.wmma.i32.16x16x16.iu4.v8i32.i32(i1 immarg, i32, i1 immarg, i32, <8 x i32>, i1 immarg)"),
        "{printed}"
    );
    // The legacy forms gain the clamp operand or lose the A and B modifiers.
    let source = "define <8 x i32> @a(<2 x i32> %x, <8 x i32> %c) {\n  %r = call <8 x i32> @llvm.amdgcn.wmma.i32.16x16x64.iu8.v8i32.v2i32(i1 false, <2 x i32> %x, i1 false, <2 x i32> %x, <8 x i32> %c, i1 false, i1 false)\n  ret <8 x i32> %r\n}\ndefine <8 x float> @b(<2 x float> %x, <8 x float> %c) {\n  %r = call <8 x float> @llvm.amdgcn.wmma.f32.16x16x4.f32.v8f32.v2f32(i1 false, <2 x float> %x, i1 false, <2 x float> %x, i16 0, <8 x float> %c, i1 false, i1 false)\n  ret <8 x float> %r\n}\n";
    let module = parse_module(source).expect("legacy wmma forms");
    verify_module(&module).expect("legacy wmma forms verify");
    let printed = print_module(&module);
    assert!(
        printed.contains("(i1 false, <2 x i32> %x, i1 false, <2 x i32> %x, <8 x i32> %c, i1 false, i1 false, i1 false)"),
        "{printed}"
    );
    assert!(
        printed.contains("@llvm.amdgcn.wmma.f32.16x16x4.f32.v8f32.v2f32(<2 x float> %x, <2 x float> %x, i16 0, <8 x float> %c, i1 false, i1 false)"),
        "{printed}"
    );
}

#[test]
fn argument_list_errors_match_llparser() {
    for (source, expected) in [
        (
            "define void @f(i32 #0) { ret void }\nattributes #0 = { noundef }\n",
            "expected ')' at end of argument list",
        ),
        (
            "declare void @g(i32)\ndefine void @f() {\n  call void @g(i32 1 i32 2)\n  ret void\n}\n",
            "expected ',' in argument list",
        ),
        (
            "declare void @g(i32, ...)\ndefine void @f(...) {\n  musttail call void (i32, ...) @g(i32 1, ... i32 2)\n  ret void\n}\n",
            "expected ')' at end of argument list",
        ),
    ] {
        let error = parse_module(source).expect_err("bad argument list");
        let text = format!("{error}");
        assert!(text.contains(expected), "{source}: {text}");
    }
}

#[test]
fn legacy_wmma_keeps_named_result() {
    let source = r#"
declare <16 x float> @llvm.amdgcn.wmma.f32.16x16x4.f32(<16 x float>, <16 x float>, i16, <16 x float>, i1, i1)
define <16 x float> @f(<16 x float> %a, <16 x float> %b, <16 x float> %c) {
  %r = call <16 x float> @llvm.amdgcn.wmma.f32.16x16x4.f32(<16 x float> %a, <16 x float> %b, i16 0, <16 x float> %c, i1 false, i1 false)
  ret <16 x float> %r
}
"#;
    let module = parse_module(source).expect("legacy wmma");
    let printed = print_module(&module);
    assert!(printed.contains("%r = call <16 x float>"), "{printed}");
    assert!(printed.contains("ret <16 x float> %r"), "{printed}");
}

#[test]
fn legacy_wmma_iu_keeps_distinct_named_results() {
    let source = r#"
declare <16 x i32> @llvm.amdgcn.wmma.i32.16x16x16.iu8(<16 x i32>, i1, <16 x i32>, <16 x i32>, <16 x i32>, <16 x i32>, i1)
define <16 x i32> @f(<16 x i32> %a, <16 x i32> %b, <16 x i32> %c) {
  %first = call <16 x i32> @llvm.amdgcn.wmma.i32.16x16x16.iu8(<16 x i32> %a, i1 false, <16 x i32> %b, <16 x i32> %c, <16 x i32> %a, <16 x i32> %b, i1 false)
  %second = call <16 x i32> @llvm.amdgcn.wmma.i32.16x16x16.iu8(<16 x i32> %first, i1 false, <16 x i32> %b, <16 x i32> %c, <16 x i32> %a, <16 x i32> %b, i1 false)
  %sum = add <16 x i32> %first, %second
  ret <16 x i32> %sum
}
"#;
    let module = parse_module(source).expect("legacy wmma iu");
    let printed = print_module(&module);
    assert!(printed.contains("%first = call <16 x i32>"), "{printed}");
    assert!(printed.contains("%second = call <16 x i32>"), "{printed}");
    parse_module(&printed).expect("reparse upgraded wmma iu");
}

#[test]
fn renumbers_locals_inserted_before_call_results() {
    let source = r#"
declare <2 x float> @llvm.aarch64.neon.bfdot.v2f32.v8i8(<2 x float>, <8 x i8>, <8 x i8>)
define <2 x float> @f(<2 x float> %acc, <8 x i8> %a, <8 x i8> %b) {
  %1 = call <2 x float> @llvm.aarch64.neon.bfdot.v2f32.v8i8(<2 x float> %acc, <8 x i8> %a, <8 x i8> %b)
  ret <2 x float> %1
}
"#;
    let mut module = parse_module(source).expect("bf16 parse");
    upgrade_bf16_intrinsics(&mut module);
    let printed = print_module(&module);
    assert!(
        printed.contains("%1 = bitcast <8 x i8> %a to <4 x bfloat>"),
        "{printed}"
    );
    assert!(
        printed.contains("%3 = call <2 x float> @llvm.aarch64.neon.bfdot.v2f32.v4bf16"),
        "{printed}"
    );
    parse_module(&printed).expect("reparse upgraded bf16");
}

#[test]
fn legacy_vector_splice_upgrades_bare_and_keeps_named_results() {
    let source = r#"
declare <4 x i32> @llvm.vector.splice(<4 x i32>, <4 x i32>, i32)
define <4 x i32> @f(<4 x i32> %a, <4 x i32> %b) {
entry:
  %first = call <4 x i32> @llvm.vector.splice(<4 x i32> %a, <4 x i32> %b, i32 1)
  %second = call <4 x i32> @llvm.vector.splice(<4 x i32> %first, <4 x i32> %b, i32 -1)
  %sum = add <4 x i32> %first, %second
  ret <4 x i32> %sum
}
"#;
    let module = parse_module(source).expect("bare vector splice");
    let printed = print_module(&module);
    assert!(
        printed.contains("%first = call <4 x i32> @llvm.vector.splice.left.v4i32"),
        "{printed}"
    );
    assert!(
        printed.contains("%second = call <4 x i32> @llvm.vector.splice.right.v4i32"),
        "{printed}"
    );
    parse_module(&printed).expect("reparse upgraded vector splice");
}

#[test]
fn parameterless_vector_splice_declaration_is_dropped() {
    let module =
        parse_module("declare void @llvm.vector.splice()\n").expect("parameterless vector splice");
    let printed = print_module(&module);
    assert!(!printed.contains("llvm.vector.splice"), "{printed}");
}

#[test]
fn accepts_specialized_alias_metadata() {
    roundtrip(
        r#"define void @f(ptr %p) {
entry:
  %v = load i64, ptr %p, !noalias !DIExpression()
  ret void
}
"#,
    );
    roundtrip(
        r#"define void @f(ptr %p) {
entry:
  %v = load i64, ptr %p, !alias.scope !0
  ret void
}
!0 = !{!1}
!1 = !GenericDINode(tag: DW_TAG_namespace, header: "scope", operands: {!2})
!2 = !GenericDINode(tag: DW_TAG_namespace, header: "domain")
"#,
    );
}

#[test]
fn validates_debug_global_definition_type() {
    let typed = r#"@g = global i32 0, !dbg !0
!llvm.module.flags = !{!1}
!0 = !DIGlobalVariableExpression(var: !2, expr: !DIExpression())
!2 = !DIGlobalVariable(name: "g", scope: null, type: !3, isDefinition: true)
!3 = !DIBasicType(name: "i32", size: 32, encoding: DW_ATE_signed)
!1 = !{i32 2, !"Debug Info Version", i32 3}
"#;
    let module = parse_module(typed).expect("parse typed scope-less global");
    verify_module(&module).expect("verify typed scope-less global");
    let printed = print_module(&module);
    assert!(printed.contains("!dbg !"), "{printed}");
    assert!(printed.contains("DIGlobalVariable"), "{printed}");

    let typeless = r#"@g = global i32 0, !dbg !0
!llvm.module.flags = !{!1}
!0 = !DIGlobalVariableExpression(var: !2, expr: !DIExpression())
!2 = !DIGlobalVariable(name: "g", scope: null, isDefinition: true)
!1 = !{i32 2, !"Debug Info Version", i32 3}
"#;
    let module = parse_module(typeless).expect("parse typeless global");
    verify_module(&module).expect("verify typeless global after debug cleanup");
    let printed = print_module(&module);
    assert!(!printed.contains("!dbg"), "{printed}");
    assert!(!printed.contains("DIGlobalVariable"), "{printed}");
}

#[test]
fn invoke_and_callbr_keep_call_site_attribute_groups() {
    let source = r#"declare void @callee() #0
declare i32 @__gxx_personality_v0(...)

define void @f() personality ptr @__gxx_personality_v0 {
entry:
  invoke void @callee() #0 to label %normal unwind label %cleanup

normal:
  callbr void asm sideeffect "jmp ${0:l}", "!i"() #0 to label %done [label %other]

other:
  br label %done

done:
  ret void

cleanup:
  %lp = landingpad { ptr, i32 } cleanup
  resume { ptr, i32 } %lp
}
attributes #0 = { cold }
"#;
    let printed = roundtrip(source);
    assert!(printed.contains("invoke void @callee() #0"), "{printed}");
    assert!(
        printed.contains("callbr void asm sideeffect \"jmp ${0:l}\", \"!i\"() #0"),
        "{printed}"
    );
    assert!(printed.contains("attributes #0 = { cold }"), "{printed}");
}

#[test]
fn parser_rejects_mistyped_explicit_operands() {
    for source in [
        "define i32 @f(i32 %x) {\nentry:\n  ret i64 %x\n}\n",
        "define i32 @f(i32 %x) {\nentry:\n  %r = add i64 %x, 1\n  ret i32 %r\n}\n",
    ] {
        let error = parse_module(source).expect_err("mistyped operand must fail");
        assert!(
            error.message.contains("defined with type"),
            "unexpected error: {error}"
        );
    }
}

#[test]
fn parser_rejects_non_power_of_two_alignments() {
    for source in [
        "@g = global i32 0, align 3\n",
        "define void @f() align 3 {\nentry:\n  ret void\n}\n",
        "declare void @f(ptr align 3)\n",
    ] {
        let error = parse_module(source).expect_err("invalid alignment must fail");
        assert!(
            error.message.contains("power of two"),
            "unexpected error: {error}"
        );
    }
}

#[test]
fn verifier_rejects_select_phi_and_switch_inconsistencies() {
    let select =
        "define i32 @f(i1 %c) {\nentry:\n  %r = select i1 %c, i32 1, i64 2\n  ret i32 0\n}\n";
    let error = parse_module(select)
        .and_then(|module| verify_module(&module).map_err(|errors| errors[0].clone()))
        .expect_err("select values with different types must fail");
    assert!(error.message.contains("select"), "{error:?}");

    let phi = "define i32 @f(i1 %c) {\nentry:\n  br i1 %c, label %a, label %b\na:\n  br label %join\nb:\n  br label %join\njoin:\n  %x = phi i32 [ 1, %a ], [ 2, %entry ]\n  ret i32 %x\n}\n";
    let error = parse_module(phi)
        .and_then(|module| verify_module(&module).map_err(|errors| errors[0].clone()))
        .expect_err("phi entries that do not match predecessors must fail");
    assert!(error.message.contains("predecessor"), "{error:?}");

    let switch = "define void @f(i32 %x) {\nentry:\n  switch i32 %x, label %d [ i32 1, label %a i32 1, label %b ]\na:\n  ret void\nb:\n  ret void\nd:\n  ret void\n}\n";
    let error = parse_module(switch)
        .and_then(|module| verify_module(&module).map_err(|errors| errors[0].clone()))
        .expect_err("duplicate switch cases must fail");
    assert!(error.message.contains("duplicate case"), "{error:?}");
}

#[test]
fn verifier_rejects_misplaced_phi_and_eh_pads() {
    let phi = "define i32 @f(i32 %a) {\nentry:\n  %x = add i32 %a, 1\n  %p = phi i32 [ 0, %entry ]\n  ret i32 %p\n}\n";
    let error = parse_module(phi)
        .and_then(|module| verify_module(&module).map_err(|errors| errors[0].clone()))
        .expect_err("phi after a non-phi must fail");
    assert!(error.message.contains("PHI nodes not grouped"), "{error:?}");

    let landingpad = "declare i32 @__gxx_personality_v0(...)\ndefine void @f() personality ptr @__gxx_personality_v0 {\nentry:\n  %lp = landingpad { ptr, i32 } cleanup\n  ret void\n}\n";
    let error = parse_module(landingpad)
        .and_then(|module| verify_module(&module).map_err(|errors| errors[0].clone()))
        .expect_err("landingpad in the entry block must fail");
    assert!(error.message.contains("EH pad"), "{error:?}");
}

#[test]
fn parser_rejects_invalid_global_declarations() {
    for (source, needle) in [
        ("@x = external global i32 0\n", "expected top-level entity"),
        ("@x = global i32\n", "expected value token"),
        (
            "@x = thread_local(localexec) thread_local(generaldynamic) global i32 0\n",
            "expected 'global' or 'constant'",
        ),
    ] {
        let error = parse_module(source).expect_err("invalid global must fail");
        assert!(error.message.contains(needle), "unexpected error: {error}");
    }
    for source in [
        "@x = external global i32\n",
        "@x = extern_weak global i32\n",
    ] {
        parse_module(source).expect("valid declaration");
    }
}

#[test]
fn verifier_rejects_phi_edge_multiset_mismatches() {
    let missing = "define i32 @f(i1 %c) {\nentry:\n  br i1 %c, label %a, label %b\na:\n  br label %join\nb:\n  br label %join\njoin:\n  %p = phi i32 [ 1, %a ], [ 1, %a ]\n  ret i32 %p\n}\n";
    let error = parse_module(missing)
        .and_then(|module| verify_module(&module).map_err(|errors| errors[0].clone()))
        .expect_err("phi with a missing predecessor edge must fail");
    assert!(error.message.contains("predecessors"), "{error:?}");

    let conflict = "define i32 @f(i1 %c) {\nentry:\n  br label %a\na:\n  br i1 %c, label %join, label %join\njoin:\n  %p = phi i32 [ 1, %a ], [ 2, %a ]\n  ret i32 %p\n}\n";
    let error = parse_module(conflict)
        .and_then(|module| verify_module(&module).map_err(|errors| errors[0].clone()))
        .expect_err("parallel phi edges with different values must fail");
    assert!(
        error.message.contains("different incoming values"),
        "{error:?}"
    );

    let valid = "define i32 @f(i1 %c) {\nentry:\n  br label %a\na:\n  br i1 %c, label %join, label %join\njoin:\n  %p = phi i32 [ 1, %a ], [ 1, %a ]\n  ret i32 %p\n}\n";
    roundtrip(valid);

    let float_zero = "define float @f(i1 %c) {\nentry:\n  br label %a\na:\n  br i1 %c, label %join, label %join\njoin:\n  %p = phi float [ zeroinitializer, %a ], [ 0.0, %a ]\n  ret float %p\n}\n";
    roundtrip(float_zero);
}

#[test]
fn verifier_rejects_duplicate_zero_switch_cases() {
    let source = "define void @f(i32 %x) {\nentry:\n  switch i32 %x, label %d [ i32 0, label %a i32 zeroinitializer, label %b ]\na:\n  ret void\nb:\n  ret void\nd:\n  ret void\n}\n";
    let error = parse_module(source)
        .and_then(|module| verify_module(&module).map_err(|errors| errors[0].clone()))
        .expect_err("numeric zero and zeroinitializer are the same switch case");
    assert!(error.message.contains("duplicate case"), "{error:?}");
}

#[test]
fn parser_rejects_mistyped_uses_of_forward_callees() {
    let source = "define void @caller() {\nentry:\n  br label %def\ncall:\n  call void %fp(i32 %fp)\n  ret void\ndef:\n  %fp = load ptr, ptr null\n  br label %call\n}\n";
    let error = parse_module(source).expect_err("forward callee type must not be inferred");
    // The argument is read first.
    assert_eq!(
        error.message,
        "'%fp' defined with type 'i32' but expected 'ptr'"
    );
}

#[test]
fn parser_bounds_huge_type_diagnostics() {
    let mut source = String::from("%t0 = type { i8, i8 }\n");
    for index in 1..=32 {
        source.push_str(&format!(
            "%t{index} = type [1 x {{ %t{}, %t{} }}]\n",
            index - 1,
            index - 1
        ));
    }
    source.push_str(
        "declare void @f(%t32)\ndefine void @g(i32 %x) {\nentry:\n  call void @f(%t32 %x)\n  ret void\n}\n",
    );
    let error = parse_module(&source).expect_err("mistyped aggregate argument must fail");
    assert!(error.message.contains("defined with type 'i32'"), "{error}");
    assert!(
        error.message.len() < 1 << 17,
        "diagnostic length {}",
        error.message.len()
    );
}

#[test]
fn nested_nonfoldable_insertelement_stays_a_constant_expression() {
    let source = r#"
@g = extern_weak global i32
define <2 x i8> @f() {
  ret <2 x i8> insertelement (<2 x i8> insertelement (<2 x i8> poison, i8 42, i32 ptrtoint (ptr @g to i32)), i8 7, i32 0)
}
"#;
    let printed = roundtrip(source);
    assert!(
        printed.contains(
            "insertelement (<2 x i8> insertelement (<2 x i8> poison, i8 42, i32 ptrtoint (ptr @g to i32)), i8 7, i32 0)"
        ),
        "{printed}"
    );
}

#[test]
fn verifier_accepts_equivalent_byte_string_phi_edges() {
    let source = "define void @f(i1 %c) {\nentry:\n  br i1 %c, label %join, label %join\njoin:\n  %p = phi [2 x i8] [ c\"AB\", %entry ], [ [i8 65, i8 66], %entry ]\n  ret void\n}\n";
    roundtrip(source);

    let conflict = "define void @f(i1 %c) {\nentry:\n  br i1 %c, label %join, label %join\njoin:\n  %p = phi [2 x i8] [ c\"AB\", %entry ], [ [i8 65, i8 67], %entry ]\n  ret void\n}\n";
    let error = parse_module(conflict)
        .and_then(|module| verify_module(&module).map_err(|errors| errors[0].clone()))
        .expect_err("differing byte-array values must conflict");
    assert!(
        error.message.contains("different incoming values"),
        "{error:?}"
    );
}

#[test]
fn obsolete_debug_info_keeps_loop_hints_without_locations() {
    let source = r#"
define void @f() !dbg !4 {
entry:
  br label %loop, !llvm.loop !5

loop:
  br i1 true, label %loop, label %exit, !llvm.loop !5

exit:
  ret void
}

!llvm.dbg.cu = !{!0}
!llvm.module.flags = !{!2, !3}
!0 = distinct !DICompileUnit(language: DW_LANG_C, file: !1, producer: "clang", isOptimized: false, runtimeVersion: 0, emissionKind: FullDebug)
!1 = !DIFile(filename: "a.c", directory: "/")
!2 = !{i32 7, !"Dwarf Version", i32 5}
!3 = !{i32 2, !"Debug Info Version", i32 2}
!4 = distinct !DISubprogram(name: "f", scope: !1, file: !1, line: 1, type: !8, spFlags: DISPFlagDefinition, unit: !0)
!5 = distinct !{!5, !6, !7}
!6 = !DILocation(line: 1, column: 1, scope: !4)
!7 = !{!"llvm.loop.unroll.disable"}
!8 = !DISubroutineType(types: !9)
!9 = !{null}
"#;
    let printed = roundtrip(source);
    assert!(printed.contains("llvm.loop.unroll.disable"), "{printed}");
    assert!(!printed.contains("DILocation"), "{printed}");
}

#[test]
fn obsolete_debug_info_drops_location_only_loop_metadata() {
    let source = r#"
define void @f() !dbg !4 {
entry:
  br label %loop, !llvm.loop !5

loop:
  br i1 true, label %loop, label %exit, !llvm.loop !5

exit:
  ret void
}

!llvm.dbg.cu = !{!0}
!llvm.module.flags = !{!2, !3}
!0 = distinct !DICompileUnit(language: DW_LANG_C, file: !1, producer: "clang", isOptimized: false, runtimeVersion: 0, emissionKind: FullDebug)
!1 = !DIFile(filename: "a.c", directory: "/")
!2 = !{i32 7, !"Dwarf Version", i32 5}
!3 = !{i32 2, !"Debug Info Version", i32 2}
!4 = distinct !DISubprogram(name: "f", scope: !1, file: !1, line: 1, type: !8, spFlags: DISPFlagDefinition, unit: !0)
!5 = distinct !{!5, !6}
!6 = !DILocation(line: 1, column: 1, scope: !4)
!8 = !DISubroutineType(types: !9)
!9 = !{null}
"#;
    let printed = roundtrip(source);
    assert!(!printed.contains("llvm.loop"), "{printed}");
    assert!(!printed.contains("DILocation"), "{printed}");
}

#[test]
fn cyclic_inline_scope_is_rejected_as_debug_info() {
    let source = r#"
define void @caller() !dbg !4 {
entry:
  %x = add i32 0, 0, !dbg !5
  ret void
}

!llvm.dbg.cu = !{!0}
!llvm.module.flags = !{!2, !3}
!0 = distinct !DICompileUnit(language: DW_LANG_C, file: !1, producer: "clang", isOptimized: false, runtimeVersion: 0, emissionKind: FullDebug)
!1 = !DIFile(filename: "a.c", directory: "/")
!2 = !{i32 7, !"Dwarf Version", i32 5}
!3 = !{i32 2, !"Debug Info Version", i32 3}
!4 = distinct !DISubprogram(name: "caller", scope: !1, file: !1, line: 1, type: !11, spFlags: DISPFlagDefinition, unit: !0)
!5 = !DILocation(line: 1, column: 1, scope: !10, inlinedAt: !6)
!6 = !DILocation(line: 2, column: 1, scope: !7)
!7 = !DILexicalBlock(scope: !8, file: !1, line: 1)
!8 = !DILexicalBlock(scope: !7, file: !1, line: 1)
!10 = distinct !DISubprogram(name: "callee", scope: !1, file: !1, line: 1, type: !11, spFlags: DISPFlagDefinition, unit: !0)
!11 = !DISubroutineType(types: !12)
!12 = !{null}
"#;
    let printed = roundtrip(source);
    assert!(!printed.contains("DILocation"), "{printed}");
    assert!(!printed.contains("DICompileUnit"), "{printed}");
}

/// Lines from the first `define` or `declare` on: what both printers share.
fn body_of(printed: &str) -> String {
    let start = printed
        .find("define ")
        .or_else(|| printed.find("declare "))
        .expect("a function");
    printed[start..].to_owned()
}

#[test]
fn debug_nodes_passed_to_intrinsics_print_by_number() {
    // MetadataNodeVisitor numbers every MDNode operand of an intrinsic call,
    // debug nodes included, before the call's attachments. Only generic
    // nodes were roots, so the location below printed inline. The expected
    // text is the C++ oracle's (`llvm-as | llvm-dis`).
    let source = r#"
define void @f() {
  call void @llvm.foo(metadata !0)
  ret void
}

declare void @llvm.foo(metadata)

!0 = !DILocation(line: 1, scope: !1)
!1 = distinct !DISubprogram(name: "f", scope: !2, file: !2, type: !4, spFlags: DISPFlagDefinition, unit: !3)
!2 = !DIFile(filename: "a.c", directory: "/")
!3 = distinct !DICompileUnit(language: DW_LANG_C99, file: !2, emissionKind: FullDebug)
!4 = !DISubroutineType(types: !{})
"#;
    let expected = r#"define void @f() {
  call void @llvm.foo(metadata !0)
  ret void
}

; Unknown intrinsic
declare void @llvm.foo(metadata)

!0 = !DILocation(line: 1, scope: !1)
!1 = distinct !DISubprogram(name: "f", scope: !2, file: !2, type: !3, spFlags: DISPFlagDefinition, unit: !5)
!2 = !DIFile(filename: "a.c", directory: "/")
!3 = !DISubroutineType(types: !4)
!4 = !{}
!5 = distinct !DICompileUnit(language: DW_LANG_C99, file: !2, isOptimized: false, runtimeVersion: 0, emissionKind: FullDebug)
"#;
    assert_eq!(body_of(&roundtrip(source)), expected);
}

#[test]
fn a_254th_custom_sync_scope_is_rejected() {
    // divergence D-0007: LLVMContextImpl::getOrInsertSyncScopeID keeps scope
    // IDs below 255 in a `uint8_t`, after `singlethread` and the system
    // scope, and fails an assertion at a 254th custom scope. Without
    // assertions the IDs wrap, and two of 256 fences lose their scope.
    let fences = |count: usize| {
        let mut source = String::from("define void @f() {\n");
        for index in 0..count {
            source.push_str(&format!("  fence syncscope(\"s{index}\") seq_cst\n"));
        }
        source.push_str("  ret void\n}\n");
        source
    };
    let printed = roundtrip(&fences(253));
    assert!(
        printed.contains("fence syncscope(\"s252\") seq_cst"),
        "{printed}"
    );
    let error = parse_module(&fences(254)).expect_err("a 254th scope");
    assert!(
        error
            .to_string()
            .contains("too many custom synchronization scopes"),
        "{error}"
    );
}

#[test]
fn inline_asm_constraints_are_checked_where_llparser_checks_them() {
    // InlineAsm::verify, once the call's function type is known; C++
    // reports the failure at `asm`. The messages are the oracle's.
    let call = |ret: &str, constraints: &str, args: &str| {
        format!(
            "define void @f() {{\n  call {ret} asm \"\", \"{constraints}\"({args})\n  ret void\n}}\n"
        )
    };
    let cases = [
        ("void", "~{x0},~x{21}", "", "failed to parse constraints"),
        ("void", "r,", "i32 0", "failed to parse constraints"),
        (
            "void",
            "r,=r",
            "i32 0",
            "output constraint occurs after input, clobber or label constraint",
        ),
        (
            "void",
            "~{x0},r",
            "i32 0",
            "input constraint occurs after clobber constraint",
        ),
        ("i32", "", "", "inline asm without outputs must return void"),
        (
            "{ i32 }",
            "=r",
            "",
            "inline asm with one output cannot return struct",
        ),
        (
            "{ i32 }",
            "=r,=r",
            "",
            "number of output constraints does not match number of return struct elements",
        ),
        (
            "void",
            "r",
            "",
            "number of input constraints does not match number of parameters",
        ),
        (
            "void",
            "=*m",
            "",
            "number of input constraints does not match number of parameters",
        ),
        ("void (...)", "", "", "inline asm cannot be variadic"),
        // divergence D-0008: C++ fails an assertion on `@` without a digit
        // from 1 to 9, and reads past the constraint when `^` or `@N` asks
        // for more letters than are left.
        ("void", "@", "i32 0", "failed to parse constraints"),
        ("void", "@0r", "i32 0", "failed to parse constraints"),
        ("void", "^R", "i32 0", "failed to parse constraints"),
        (
            "void",
            "@3ab,r",
            "i32 0, i32 1",
            "failed to parse constraints",
        ),
    ];
    for (ret, constraints, args, message) in cases {
        let source = call(ret, constraints, args);
        let error = parse_module(&source).expect_err(constraints);
        let rendered = error.render("test.ll", &source);
        assert!(
            rendered.starts_with(&format!(
                "test.ll:2:{}: error: parse error: {message}\n",
                9 + ret.len()
            )),
            "{constraints}: {rendered}"
        );
    }
    for (ret, constraints, args) in [
        ("void", "=*m,r", "ptr elementtype(i32) null, i32 0"),
        ("i32", "=&r,0,^Rg,@2ab,~{memory}", "i32 0, i32 1, i32 2"),
        ("{ i32, i32 }", "=r,=r,{ax}|{bx}", "i32 0"),
        ("void", "", ""),
    ] {
        roundtrip(&call(ret, constraints, args));
    }
}

#[test]
fn inline_asm_calls_are_verified_as_verifyinlineasmcall_does() {
    // Verifier::verifyInlineAsmCall and the `unwind` check of
    // visitCallBrInst, which stop at the first failure of a call.
    let cases = [
        (
            "call void asm \"\", \"=*rm,r\"(i32 %x, i32 %x)",
            "Operand for indirect constraint must have pointer type",
        ),
        (
            "call void asm \"\", \"=*rm,r\"(ptr %p, i32 %x)",
            "Operand for indirect constraint must have elementtype attribute",
        ),
        (
            "call void asm \"\", \"=*rm,r\"(ptr elementtype(i32) %p, ptr elementtype(i32) %p)",
            "Elementtype attribute can only be applied for indirect constraints",
        ),
        (
            "call void asm \"\", \"!i\"()",
            "Label constraints can only be used with callbr",
        ),
        (
            "callbr void asm \"\", \"!i\"()\n  to label %a [label %a, label %a]\na:",
            "Number of label constraints does not match number of callbr dests",
        ),
        (
            "callbr void asm unwind \"\", \"!i\"()\n  to label %a [label %a]\na:",
            "Unwinding from Callbr is not allowed",
        ),
    ];
    for (inst, message) in cases {
        let source = format!("define void @f(ptr %p, i32 %x) {{\n  {inst}\n  ret void\n}}\n");
        let module = parse_module(&source).expect(inst);
        let errors = verify_module(&module).expect_err(inst);
        let messages: Vec<String> = errors.iter().map(|error| error.message.clone()).collect();
        assert_eq!(messages, [message], "{inst}");
    }
    roundtrip(
        "define void @f(ptr %p, i32 %x) {\n  callbr void asm \"\", \"=*rm,r,!i,!i\"(ptr elementtype(i32) %p, i32 %x)\n  to label %a [label %a, label %a]\na:\n  ret void\n}\n",
    );
}

#[test]
fn unknown_intrinsics_are_reported_by_smallest_name() {
    // LLParser walks ForwardRefVals, a std::map by name: of several
    // undeclared unknown intrinsics it reports the smallest name, wherever
    // the calls are and whatever order a hash map holds them in.
    let source = "define void @f() {\n  call void @llvm.zzz.unknown()\n  \
                  call void @llvm.aaa.unknown()\n  call void @llvm.mmm.unknown()\n  ret void\n}\n";
    let error = parse_module(source).expect_err("unknown intrinsics");
    let rendered = error.render("test.ll", source);
    assert!(
        rendered.contains("unknown intrinsic 'llvm.aaa.unknown'"),
        "{rendered}"
    );
    assert!(rendered.starts_with("test.ll:3:13"), "{rendered}");
}

#[test]
fn a_bare_integer_is_not_a_block_label() {
    // LLParser reads `label 0` as an integer constant of label type, on the
    // same line or the next; `%0` is the numbered block.
    for (source, at) in [
        (
            "define void @f() {\nentry:\n  br label 0\n0:\n  ret void\n}\n",
            "test.ll:3:12",
        ),
        (
            "define void @f() {\nentry:\n  br label\n0\n0:\n  ret void\n}\n",
            "test.ll:4:1",
        ),
    ] {
        let error = parse_module(source).expect_err("bare integer label");
        let rendered = error.render("test.ll", source);
        assert!(rendered.starts_with(at), "{rendered}");
        assert!(
            rendered.contains("integer/byte constant must have integer/byte type"),
            "{rendered}"
        );
    }
    roundtrip("define void @f() {\nentry:\n  br label\n  %0\n0:\n  ret void\n}\n");
}

#[test]
fn invoke_and_callbr_destinations_may_wrap() {
    // A line break is space to LLParser: destinations may start a line,
    // and a bad argument is still reported once they are read.
    let invoke = |arg: &str| {
        format!(
            "declare void @g(i32)\ndeclare i32 @p(...)\n\
             define void @f() personality ptr @p {{\n  invoke void (i32) @g({arg}) to\n  \
             label %n unwind\n  label %e\nn:\n  ret void\ne:\n  \
             %l = landingpad {{ ptr, i32 }} cleanup\n  ret void\n}}\n"
        )
    };
    roundtrip(&invoke("i32 0"));
    let source = invoke("i64 0");
    let error = parse_module(&source).expect_err("mismatched argument");
    let rendered = error.render("test.ll", &source);
    assert!(
        rendered.starts_with("test.ll:4:24")
            && rendered.contains("argument is not of expected type 'i32'"),
        "{rendered}"
    );
    roundtrip(
        "define void @f(i32 %x) {\nentry:\n  callbr void asm \"\", \"r,!i\"(i32 %x)\n  \
         to label %a [\n  label %b\n  ]\na:\n  ret void\nb:\n  ret void\n}\n",
    );
}

#[test]
fn bit_count_upgrades_follow_the_fixed_parameters_and_integer_types() {
    // UpgradeIntrinsicFunction counts fixed parameters: a variadic
    // one-parameter declaration is upgraded, and its call gains `i1 false`.
    let printed = roundtrip(
        "declare i32 @llvm.cttz.i32(i32, ...)\n\
         define i32 @f(i32 %x) {\n  %r = call i32 @llvm.cttz.i32(i32 %x)\n  ret i32 %r\n}\n",
    );
    assert!(
        printed.contains("call i32 @llvm.cttz.i32(i32 %x, i1 false)")
            && printed.contains("declare i32 @llvm.cttz.i32(i32, i1 immarg)"),
        "{printed}"
    );
    // remangleIntrinsicFunction needs an integer overload: a misnamed float
    // declaration is not remangled, so its one-argument call stays wrong.
    let source = "declare float @llvm.cttz.f32.old(float, i1)\n\
                  define float @f(float %x) {\n  %r = call float @llvm.cttz.f32.old(float %x)\n  \
                  ret float %r\n}\n";
    let module = parse_module(source).expect("parse");
    let errors = verify_module(&module).expect_err("float bit count");
    assert!(
        errors.iter().any(|error| error
            .to_string()
            .contains("Intrinsic called with incompatible signature")),
        "{errors:?}"
    );
}

fn printed_body(printed: &str) -> String {
    printed
        .lines()
        .filter(|line| {
            !line.is_empty() && !line.starts_with(';') && !line.starts_with("source_filename")
        })
        .map(|line| format!("{line}\n"))
        .collect()
}

const BIT_COUNT_ATTRS: &str = "attributes #0 = { nocallback nofree nosync nounwind speculatable \
                               willreturn memory(none) }\n";

#[test]
fn bit_count_remangling_derives_the_name_from_the_overload_type() {
    // remangleIntrinsicFunction renames a valid `T (T, i1)` declaration to
    // the name Intrinsic::getName derives from T, whatever suffix it was
    // written with, and UpgradeIntrinsicCall gives its one-argument calls
    // `i1 false`. Expected output from the oracle at upstream 0170ef86aae8.
    let call = "define i32 @f(i32 %x) {\n  %r = call i32 @llvm.ctlz.i64(i32 %x)\n  ret i32 %r\n}\n";
    let declaration = "declare i32 @llvm.ctlz.i64(i32, i1)\n";
    let expected = format!(
        "define i32 @f(i32 %x) {{\n  %r = call i32 @llvm.ctlz.i32(i32 %x, i1 false)\n  \
         ret i32 %r\n}}\ndeclare i32 @llvm.ctlz.i32(i32, i1 immarg) #0\n{BIT_COUNT_ATTRS}"
    );
    for source in [
        format!("{declaration}{call}"),
        format!("{call}{declaration}"),
    ] {
        assert_eq!(printed_body(&roundtrip(&source)), expected, "{source}");
    }
    // A call that passes the flag keeps it; only the name changes.
    let printed = roundtrip(
        "declare i32 @llvm.ctlz.i64(i32, i1)\n\
         define i32 @f(i32 %x) {\n  %r = call i32 @llvm.ctlz.i64(i32 %x, i1 true)\n  ret i32 %r\n}\n",
    );
    assert!(
        printed.contains("%r = call i32 @llvm.ctlz.i32(i32 %x, i1 true)")
            && !printed.contains("llvm.ctlz.i64"),
        "{printed}"
    );
    // Unused declarations, a vector overload and the bare name.
    let printed = roundtrip(
        "declare <2 x i8> @llvm.cttz.v4i8(<2 x i8>, i1)\n\
         declare i16 @llvm.ctlz(i16, i1)\n\
         declare i32 @llvm.ctlz.i8(i32)\n",
    );
    assert_eq!(
        printed_body(&printed),
        format!(
            "declare <2 x i8> @llvm.cttz.v2i8(<2 x i8>, i1 immarg) #0\n\
             declare i16 @llvm.ctlz.i16(i16, i1 immarg) #0\n\
             declare i32 @llvm.ctlz.i32(i32, i1 immarg) #0\n{BIT_COUNT_ATTRS}"
        )
    );
    // Two declarations whose suffixes are swapped trade names.
    let printed = roundtrip(
        "declare i16 @llvm.cttz.i8(i16, i1)\ndeclare i8 @llvm.cttz.i16(i8, i1)\n\
         define i8 @f(i8 %x, i16 %y) {\n  %r = call i8 @llvm.cttz.i16(i8 %x)\n  \
         %s = call i16 @llvm.cttz.i8(i16 %y)\n  ret i8 %r\n}\n",
    );
    assert_eq!(
        printed_body(&printed),
        format!(
            "define i8 @f(i8 %x, i16 %y) {{\n  %r = call i8 @llvm.cttz.i8(i8 %x, i1 false)\n  \
             %s = call i16 @llvm.cttz.i16(i16 %y, i1 false)\n  ret i8 %r\n}}\n\
             declare i16 @llvm.cttz.i16(i16, i1 immarg) #0\n\
             declare i8 @llvm.cttz.i8(i8, i1 immarg) #0\n{BIT_COUNT_ATTRS}"
        )
    );
}

#[test]
fn bit_count_remangling_keeps_an_existing_canonical_declaration() {
    // remangleIntrinsicFunction reuses a declaration that already has the
    // derived name and type, in its place, and erases the misnamed one.
    let body = "define i32 @f(i32 %x) {\n  %r = call i32 @llvm.ctlz.i64(i32 %x)\n  \
                %s = call i32 @llvm.ctlz.i32(i32 %x, i1 true)\n  ret i32 %r\n}\n";
    let calls = "define i32 @f(i32 %x) {\n  %r = call i32 @llvm.ctlz.i32(i32 %x, i1 false)\n  \
                 %s = call i32 @llvm.ctlz.i32(i32 %x, i1 true)\n  ret i32 %r\n}\n";
    let canonical = "declare i32 @llvm.ctlz.i32(i32, i1 immarg) #0\n";
    let cases = [
        (
            "declare i32 @llvm.ctlz.i64(i32, i1)\ndeclare i32 @llvm.ctlz.i32(i32, i1)\n\
             declare void @g()\n",
            format!("{canonical}declare void @g()\n"),
        ),
        (
            "declare void @g()\ndeclare i32 @llvm.ctlz.i32(i32, i1)\n\
             declare i32 @llvm.ctlz.i64(i32, i1)\ndeclare void @h()\n",
            format!("declare void @g()\n{canonical}declare void @h()\n"),
        ),
        (
            "declare i32 @llvm.ctlz.i32(i32, i1)\ndeclare i32 @llvm.ctlz.i64(i32, i1)\n",
            canonical.to_string(),
        ),
    ];
    for (declarations, expected) in cases {
        let printed = roundtrip(&format!("{declarations}{body}"));
        assert_eq!(
            printed_body(&printed),
            format!("{expected}{calls}{BIT_COUNT_ATTRS}"),
            "{declarations}"
        );
    }
}

#[test]
fn remangled_bit_count_declaration_keeps_its_other_references() {
    // divergence D-0017: C++ rewrites only the calls of a declaration it
    // upgrades, then erases it with the global's reference still in place.
    // Rust points every reference at the remangled declaration, and the
    // verifier rejects the global's use of an intrinsic as C++ does.
    let module = parse_module(
        "@p = global ptr @llvm.ctlz.i64\ndeclare i32 @llvm.ctlz.i64(i32, i1)\n\
         define i32 @f(i32 %x) {\n  %r = call i32 @llvm.ctlz.i64(i32 %x)\n  ret i32 %r\n}\n",
    )
    .expect("parse");
    let errors = verify_module(&module).expect_err("a global refers to an intrinsic");
    assert!(
        errors
            .iter()
            .any(|error| error.message == "Invalid user of intrinsic instruction!"),
        "{errors:?}"
    );
    let printed = print_module(&module);
    assert!(
        printed.contains("@p = global ptr @llvm.ctlz.i32\n")
            && printed.contains("%r = call i32 @llvm.ctlz.i32(i32 %x, i1 false)")
            && !printed.contains("llvm.ctlz.i64"),
        "{printed}"
    );
}

#[test]
fn one_parameter_bit_count_upgrades_take_the_intrinsic_attributes() {
    // UpgradeIntrinsicFunction replaces a one-parameter declaration with
    // getOrInsertDeclaration's, which has only the intrinsic's attributes:
    // a `range` written for the old, wider return type is dropped, not
    // checked against the new one. Expected output from the oracle at
    // upstream 0170ef86aae8.
    let declaration = format!("declare i32 @llvm.cttz.i32(i32, i1 immarg) #0\n{BIT_COUNT_ATTRS}");
    for source in [
        "declare range(i64 0, 64) i64 @llvm.cttz.i32(i32, ...)\n",
        "declare range(i64 0, 64) i64 @llvm.cttz.i32(i32)\n",
    ] {
        assert_eq!(printed_body(&roundtrip(source)), declaration, "{source}");
    }
    let call = "define i32 @f(i32 %x) {\n  %r = call i32 @llvm.cttz.i32(i32 %x)\n  ret i32 %r\n}\n";
    let printed = roundtrip(&format!(
        "declare range(i64 0, 64) i64 @llvm.cttz.i32(i32, ...)\n{call}"
    ));
    assert_eq!(
        printed_body(&printed),
        format!(
            "define i32 @f(i32 %x) {{\n  %r = call i32 @llvm.cttz.i32(i32 %x, i1 false)\n  \
             ret i32 %r\n}}\n{declaration}"
        )
    );
    // Nor do its other return, parameter or function attributes.
    let printed = roundtrip(
        "declare noundef range(i32 0, 5) i32 @llvm.ctlz.i32(i32 noundef) #1\n\
         define i32 @f(i32 %x) {\n  %r = call i32 @llvm.ctlz.i32(i32 %x)\n  ret i32 %r\n}\n\
         attributes #1 = { cold \"foo\"=\"bar\" }\n",
    );
    assert_eq!(
        printed_body(&printed),
        format!(
            "define i32 @f(i32 %x) {{\n  %r = call i32 @llvm.ctlz.i32(i32 %x, i1 false)\n  \
             ret i32 %r\n}}\ndeclare i32 @llvm.ctlz.i32(i32, i1 immarg) #0\n{BIT_COUNT_ATTRS}"
        )
    );
}

#[test]
fn valid_bit_count_declarations_take_exactly_the_intrinsic_attributes() {
    // UpgradeIntrinsicFunction replaces the attributes of a declaration whose
    // signature is valid with the intrinsic's own, so a `noundef` beside the
    // flag's `immarg` is dropped instead of rejected, also on a canonical
    // declaration that a remangled one is merged into. Expected output from
    // the oracle at upstream 0170ef86aae8.
    let expected = format!("declare i32 @llvm.ctlz.i32(i32, i1 immarg) #0\n{BIT_COUNT_ATTRS}");
    for source in [
        "declare i32 @llvm.ctlz.i32(i32, i1 noundef)\n",
        "declare i32 @llvm.ctlz.i32.p0(i32, i1)\ndeclare i32 @llvm.ctlz.i32(i32, i1 noundef)\n",
        "declare i32 @llvm.ctlz.i32(i32, i1 noundef)\ndeclare i32 @llvm.ctlz.i32.p0(i32, i1)\n",
        "declare noundef i32 @llvm.ctlz.i32(i32 noundef, i1) cold\n",
        "declare i32 @llvm.ctlz.i32(i32, i1) #1\nattributes #1 = { cold \"foo\"=\"bar\" }\n",
    ] {
        assert_eq!(printed_body(&roundtrip(source)), expected, "{source}");
    }
}

#[test]
fn global_named_like_a_bit_count_may_be_referenced_before_its_definition() {
    // A reference that comes before the definition leaves an unresolved
    // function placeholder with that name and no type; the bit-count upgrade
    // must skip it instead of reading its type. Expected output from the
    // oracle at upstream 0170ef86aae8.
    for source in [
        "@q = global ptr @llvm.ctlz.i32\n@llvm.ctlz.i32 = global i32 7\n",
        "@q = global ptr @llvm.cttz\n@llvm.cttz = global i32 7\n",
    ] {
        assert_eq!(printed_body(&roundtrip(source)), source);
    }
}

#[test]
fn bit_count_remangling_renames_a_symbol_that_holds_the_wanted_name() {
    // remangleIntrinsicFunction looks the wanted name up among all global
    // values and reuses only a function of the same type. Any other occupant
    // is renamed `<name>.renamed`, made unique, and keeps its uses; a new
    // declaration takes the name. Expected output from the oracle at
    // upstream 0170ef86aae8.
    let cases = [
        (
            "@llvm.ctlz.i32 = global i32 7\n@q = global ptr @llvm.ctlz.i32\n\
             declare i32 @llvm.ctlz.i64(i32, i1)\ndeclare i32 @llvm.ctlz.i32.p0(i32, i1)\n\
             define i32 @f(i32 %x) {\n  %r = call i32 @llvm.ctlz.i64(i32 %x, i1 true)\n  \
             %s = call i32 @llvm.ctlz.i32.p0(i32 %x, i1 false)\n  ret i32 %s\n}\n",
            "@llvm.ctlz.i32.renamed = global i32 7\n@q = global ptr @llvm.ctlz.i32.renamed\n\
             define i32 @f(i32 %x) {\n  %r = call i32 @llvm.ctlz.i32(i32 %x, i1 true)\n  \
             %s = call i32 @llvm.ctlz.i32(i32 %x, i1 false)\n  ret i32 %s\n}\n",
        ),
        (
            "@llvm.ctlz.i32 = global i32 7\n@llvm.ctlz.i32.renamed = global i32 8\n\
             declare i32 @llvm.ctlz.i64(i32, i1)\n\
             define i32 @f(i32 %x) {\n  %r = call i32 @llvm.ctlz.i64(i32 %x, i1 true)\n  \
             %v = load i32, ptr @llvm.ctlz.i32\n  ret i32 %r\n}\n",
            "@llvm.ctlz.i32.renamed.1 = global i32 7\n@llvm.ctlz.i32.renamed = global i32 8\n\
             define i32 @f(i32 %x) {\n  %r = call i32 @llvm.ctlz.i32(i32 %x, i1 true)\n  \
             %v = load i32, ptr @llvm.ctlz.i32.renamed.1, align 4\n  ret i32 %r\n}\n",
        ),
        (
            "@g = global i32 7\n@llvm.ctlz.i32 = alias i32, ptr @g\n\
             declare i32 @llvm.ctlz.i64(i32, i1)\n@p = global ptr @llvm.ctlz.i32\n",
            "@g = global i32 7\n@p = global ptr @llvm.ctlz.i32.renamed\n\
             @llvm.ctlz.i32.renamed = alias i32, ptr @g\n",
        ),
    ];
    for (source, expected) in cases {
        assert_eq!(
            printed_body(&roundtrip(source)),
            format!("{expected}declare i32 @llvm.ctlz.i32(i32, i1 immarg) #0\n{BIT_COUNT_ATTRS}"),
            "{source}"
        );
    }
}

#[test]
fn many_bit_count_spellings_merge_into_one_declaration() {
    // Every spelling is remangled to llvm.ctlz.i32 and merged into the first
    // declaration given that name; each call ends at the survivor. Expected
    // output from the oracle at upstream 0170ef86aae8.
    let mut source = String::new();
    let mut expected = String::new();
    for k in 0..4 {
        source.push_str(&format!("declare i32 @llvm.ctlz.old{k}(i32, i1)\n"));
    }
    for k in 0..4 {
        source.push_str(&format!(
            "define i32 @f{k}(i32 %x) {{\n  %r = call i32 @llvm.ctlz.old{k}(i32 %x, i1 false)\n  \
             ret i32 %r\n}}\n"
        ));
        expected.push_str(&format!(
            "define i32 @f{k}(i32 %x) {{\n  %r = call i32 @llvm.ctlz.i32(i32 %x, i1 false)\n  \
             ret i32 %r\n}}\n"
        ));
    }
    assert_eq!(
        printed_body(&roundtrip(&source)),
        format!("{expected}declare i32 @llvm.ctlz.i32(i32, i1 immarg) #0\n{BIT_COUNT_ATTRS}")
    );
}

#[test]
fn uselistorder_counts_a_call_as_a_use_of_its_callee() {
    // LLParser counts the callee operand of a call, invoke or callbr as a use
    // of the function or of the local pointer it names, so a directive over
    // two calls is valid. The oracle at upstream 0170ef86aae8 accepts each.
    for source in [
        "declare i32 @g(i32, i1)\ndefine i32 @f(i32 %x) {\n  %r = call i32 @g(i32 %x, i1 true)\n  \
         %s = call i32 @g(i32 %r, i1 false)\n  ret i32 %s\n}\nuselistorder ptr @g, { 1, 0 }\n",
        "define i32 @f(i32 %x) {\n  %r = call i32 (i32, i1) @g(i32 %x, i1 true)\n  \
         %s = call i32 (i32, i1) @g(i32 %r, i1 false)\n  ret i32 %s\n}\n\
         declare i32 @g(i32, i1)\nuselistorder ptr @g, { 1, 0 }\n",
        "define void @f(ptr %p) {\n  call void %p()\n  call void %p()\n  ret void\n  \
         uselistorder ptr %p, { 1, 0 }\n}\n",
    ] {
        let module = parse_module(source)
            .unwrap_or_else(|error| panic!("parse failed: {}", error.render("test.ll", source)));
        assert_eq!(module.use_list_orders.len(), 1, "{source}");
    }
}

#[test]
fn a_later_call_does_not_invalidate_an_earlier_uselistorder() {
    // LLParser applies the directive to the two initializers it sees; the
    // call below the directive is added afterwards and must not make the
    // two-index permutation look too short. The later use is newest, so it
    // takes rank zero and the two earlier uses shift up.
    let source = "declare void @g()\n@a = global ptr @g\n@b = global ptr @g\n\
                  uselistorder ptr @g, { 1, 0 }\n\
                  define void @f() {\n  call void @g()\n  ret void\n}\n";
    let module = parse_module(source).expect("parse later call");
    assert_eq!(module.use_list_orders.len(), 1);
    let order = &module.use_list_orders[0];
    assert!(matches!(order.target, UseListTarget::Function(_)));
    assert_eq!(order.indices, vec![1, 2, 0]);
}

#[test]
fn replacing_an_attribute_group_releases_its_type_spellings() {
    let mut source = String::from("%a = type { i8, i8 }\n");
    for k in 1..=32 {
        source.push_str(&format!("attributes #0 = {{ preallocated([{k} x %a]) }}\n"));
    }
    source.push_str("attributes #0 = { nounwind }\n");
    let module = parse_module(&source).expect("parse replaced attribute groups");
    assert!(module.attribute_type("[32 x %a]").is_none());
    assert!(module.attribute_type("i8").is_none());
}

#[test]
fn alignment_normalization_keeps_group_type_handles() {
    let source = "attributes #0 = { preallocated([4 x i8]) }\n";
    let module = parse_module(source).expect("parse group type attribute");
    assert!(module.attribute_type("[4 x i8]").is_some());
}

#[test]
fn a_quoted_local_that_looks_like_a_slot_stays_quoted() {
    let printed = roundtrip(
        "define i32 @f(i32 %x) {\nentry:\n  %\"\\01+0\" = add i32 %x, 1\n  \
         %0 = add i32 %\"\\01+0\", 1\n  ret i32 %0\n}\n",
    );
    assert!(printed.contains("%\"\\01+0\""), "{printed}");
    assert!(!printed.contains("%+0"), "{printed}");
}

#[test]
fn global_attribute_group_combines_after_the_largest_group_id() {
    // Group ids go up to u32::MAX. A global with inline attributes and
    // `#4294967295` needs a new combined group; C++ accepts the module and
    // prints `#0 = { "a"="b" "k"="v" }`.
    let printed = roundtrip(
        "@g = global i32 0 \"k\"=\"v\" #4294967295\nattributes #4294967295 = { \"a\"=\"b\" }\n",
    );
    assert!(printed.contains("@g = global i32 0 #0\n"), "{printed}");
    assert!(
        printed.contains("attributes #0 = { \"a\"=\"b\" \"k\"=\"v\" }"),
        "{printed}"
    );
}

#[test]
fn uselistorder_checks_like_llparser() {
    // LLParser checks the index list before the value's uses, rejects a
    // global reference that is not a pointer, and ignores directives on
    // ConstantData, which has no use list. Messages and columns are C++'s.
    let module = |directive: &str| {
        format!(
            "@g = global i32 0\ndefine void @f() {{\n  store i32 1, ptr @g\n  store i32 2, ptr @g\n  store i32 3, ptr @g\n  br label %bb\nbb:\n  ret void\n}}\n{directive}\n"
        )
    };
    for (directive, expected) in [
        (
            "uselistorder i32 @g, {1,0,2}",
            "10:18: error: parse error: global variable reference must have pointer type",
        ),
        (
            "uselistorder ptr @g, {}",
            "10:23: error: parse error: expected non-empty list of uselistorder indexes",
        ),
        (
            "uselistorder ptr @g, {0}",
            "10:22: error: parse error: expected >= 2 uselistorder indexes",
        ),
        (
            "uselistorder ptr @g, {0,0,1}",
            "10:22: error: parse error: expected distinct uselistorder indexes in range [0, size)",
        ),
        (
            "uselistorder ptr @g, {0,1}",
            "10:22: error: parse error: expected uselistorder indexes to change the order",
        ),
        (
            "uselistorder ptr @g, {1,0}",
            "10:1: error: parse error: wrong number of indexes, expected 3",
        ),
    ] {
        let source = module(directive);
        let error = parse_module(&source).expect_err(directive);
        let rendered = error.render("test.ll", &source);
        assert!(rendered.contains(expected), "{directive}: {rendered}");
    }
    for directive in ["uselistorder i32 99, {1,0}", "uselistorder i32 1, {1,0,2}"] {
        let module = parse_module(&module(directive)).expect(directive);
        assert!(module.use_list_orders.is_empty(), "{directive}");
    }
}

/// Asserts that `source` is rejected with C++ llvm-as's message at its
/// line and column, given as `line:col: message`.
fn assert_rejected_like_llparser(source: &str, expected: &str) {
    let error = parse_module(source).expect_err(source);
    let rendered = error.render("test.ll", source);
    let (at, message) = expected
        .split_once(": ")
        .expect("expected is `line:col: message`");
    let want = format!("test.ll:{at}: error: parse error: {message}\n");
    assert!(
        rendered.starts_with(&want),
        "{source}\nwant: {want}got:  {rendered}"
    );
}

#[test]
fn aggregate_constant_element_types_are_checked_like_llparser() {
    // LLParser parses each element with its written type, then checks the
    // elements against the first (arrays, vectors) or the struct fields,
    // and the built constant against the written type. Messages and
    // columns are C++ llvm-as's; the array and vector ones lack the
    // closing quote there too.
    for (source, expected) in [
        (
            "@g = global [2 x i32] [i32 1, i64 2]\n",
            "1:24: array element #1 is not of type 'i32",
        ),
        (
            "@g = global { i32, i8 } { i32 1, i32 2 }\n",
            "1:25: element 1 of struct initializer doesn't match struct element type",
        ),
        (
            "@g = global <2 x i32> <i32 1, i64 2>\n",
            "1:24: vector element #1 is not of type 'i32",
        ),
        (
            "@g = global <{ i32, i8 }> <{ i32 1, i32 2 }>\n",
            "1:27: element 1 of struct initializer doesn't match struct element type",
        ),
        (
            "@g = global { i32, i8 } <{ i32 1, i8 2 }>\n",
            "1:25: packed'ness of initializer and type don't match",
        ),
        (
            "@g = global <{ i32, i8 }> { i32 1, i8 2 }\n",
            "1:27: packed'ness of initializer and type don't match",
        ),
        (
            "@g = global { i32, i8 } { i32 1 }\n",
            "1:25: initializer with struct type has wrong # elements",
        ),
        (
            "@g = global { i32 } { i32 1, i32 2 }\n",
            "1:21: initializer with struct type has wrong # elements",
        ),
        (
            "@g = global i32 { i32 1 }\n",
            "1:17: constant expression type mismatch",
        ),
        (
            "@g = global [2 x i32] [i32 1]\n",
            "1:23: constant expression type mismatch: got type '[1 x i32]' but expected '[2 x i32]'",
        ),
        (
            "@g = global [2 x i32] [i64 1, i64 2]\n",
            "1:23: constant expression type mismatch: got type '[2 x i64]' but expected '[2 x i32]'",
        ),
        (
            "@g = global <2 x i32> [i32 1, i32 2]\n",
            "1:23: constant expression type mismatch: got type '[2 x i32]' but expected '<2 x i32>'",
        ),
        (
            "@g = global [2 x i32] <i32 1, i32 2>\n",
            "1:23: constant expression type mismatch: got type '<2 x i32>' but expected '[2 x i32]'",
        ),
        (
            "@g = global <vscale x 2 x i32> <i32 1, i32 2>\n",
            "1:32: constant expression type mismatch: got type '<2 x i32>' but expected '<vscale x 2 x i32>'",
        ),
        (
            "@g = global [2 x i32] []\n",
            "1:23: invalid empty array initializer",
        ),
        (
            "@g = global <2 x i32> <>\n",
            "1:23: constant vector must not be empty",
        ),
        (
            "@g = global <1 x i32> <[1 x i32] [i32 1]>\n",
            "1:24: vector elements must have integer, byte, pointer or floating point type",
        ),
        // Nested aggregates: the inner one is checked against its own
        // written type when it closes.
        (
            "@g = global [2 x [1 x i32]] [[1 x i32] [i32 1], [1 x i64] [i64 2]]\n",
            "1:30: array element #1 is not of type '[1 x i32]",
        ),
        (
            "@g = global [2 x [1 x i32]] [[1 x i32] [i32 1], [1 x i32] [i64 2]]\n",
            "1:59: constant expression type mismatch: got type '[1 x i64]' but expected '[1 x i32]'",
        ),
        (
            "@g = global [1 x { i32, i8 }] [{ i32, i32 } { i32 1, i32 2 }]\n",
            "1:31: constant expression type mismatch: got type '[1 x { i32, i32 }]' but expected '[1 x { i32, i8 }]'",
        ),
        (
            "@g = global [2 x <{ i8, i32 }>] [<{ i8, i32 }> <{ i8 1, i32 2 }>, <{ i8, i32 }> <{ i8 1, i8 2 }>]\n",
            "1:81: element 1 of struct initializer doesn't match struct element type",
        ),
        (
            "@g = global { [2 x i32] } { [2 x i32] [i32 1, i8 2] }\n",
            "1:40: array element #1 is not of type 'i32",
        ),
        (
            "@g = global [2 x ptr] [ptr null, i32 0]\n",
            "1:24: array element #1 is not of type 'ptr",
        ),
        // getTypeString spells a named struct at the top with its body.
        (
            "%T = type { i32, i8 }\n@g = global [2 x %T] [%T { i32 1, i8 2 }, { i32, i8 } zeroinitializer]\n",
            "2:23: array element #1 is not of type '%T = type { i32, i8 }",
        ),
        // `c"..."` is `[N x i8]` (`[N x b8]` for bytes).
        (
            "@g = global [2 x i8] c\"abc\"\n",
            "1:22: constant expression type mismatch: got type '[3 x i8]' but expected '[2 x i8]'",
        ),
        (
            "@g = global [1 x b16] c\"a\"\n",
            "1:23: constant expression type mismatch: got type '[1 x b8]' but expected '[1 x b16]'",
        ),
        // The same constants as instruction operands and in metadata.
        (
            "define void @f(ptr %p) {\n  store [2 x i32] [i32 1, i8 2], ptr %p\n  ret void\n}\n",
            "2:20: array element #1 is not of type 'i32",
        ),
        (
            "define { i32, i8 } @f() {\n  ret { i32, i8 } { i32 1, i16 2 }\n}\n",
            "2:19: element 1 of struct initializer doesn't match struct element type",
        ),
        (
            "define <2 x i32> @f() {\n  %x = add <2 x i32> <i32 1, i64 2>, zeroinitializer\n  ret <2 x i32> %x\n}\n",
            "2:23: vector element #1 is not of type 'i32",
        ),
        (
            "!named = !{!0}\n!0 = !{[2 x i32] [i32 1, i64 2]}\n",
            "2:19: array element #1 is not of type 'i32",
        ),
    ] {
        assert_rejected_like_llparser(source, expected);
    }
    for source in [
        "@g = global [0 x i32] []\n",
        "@g = global {} {}\n",
        "@g = global [1 x [0 x i32]] [[0 x i32] []]\n",
        "@g = global [1 x b8] c\"a\"\n",
        "%T = type { i32, i8 }\n@g = global [2 x %T] [%T { i32 1, i8 2 }, %T zeroinitializer]\n",
        "@g = global [2 x <2 x i32>] [<2 x i32> <i32 1, i32 2>, <2 x i32> splat (i32 3)]\n",
        "@g = global [2 x <{ i8, i32 }>] [<{ i8, i32 }> <{ i8 1, i32 2 }>, <{ i8, i32 }> <{ i8 1, i32 2 }>]\n",
        "@g = global { ptr, i32 } { ptr @h, i32 1 }\n@h = global i32 0\n",
    ] {
        roundtrip(source);
    }
}

#[test]
fn numbered_locals_are_checked_like_llparser() {
    // LLParser::checkValueID: arguments, blocks and instructions share one
    // numbering per function that only goes up (gaps are fine), and an
    // unlabeled block takes a number too. Messages and columns are C++
    // llvm-as's: an argument at its type, a label at the label, an
    // instruction at its name.
    for (source, expected) in [
        (
            "define i32 @f() {\n  %0 = add i32 0, 0\n  %2 = add i32 0, 0\n  ret i32 %0\n}\n",
            "2:3: instruction expected to be numbered '%1' or greater",
        ),
        (
            "define i32 @f() {\n  %1 = add i32 0, 0\n  %0 = add i32 0, 0\n  ret i32 %0\n}\n",
            "3:3: instruction expected to be numbered '%2' or greater",
        ),
        (
            "define void @f() {\n  %5 = alloca i32\n  alloca i32\n  %6 = alloca i32\n  ret void\n}\n",
            "4:3: instruction expected to be numbered '%7' or greater",
        ),
        (
            "define i32 @f(i32 %0) {\n  %0 = add i32 0, 0\n  ret i32 %0\n}\n",
            "2:3: instruction expected to be numbered '%2' or greater",
        ),
        (
            "define void @f() {\n\"\":\n  %0 = alloca i32\n  ret void\n}\n",
            "3:3: instruction expected to be numbered '%1' or greater",
        ),
        (
            "define i32 @f(i32 %1, i32 %0) {\n  ret i32 %0\n}\n",
            "1:23: argument expected to be numbered '%2' or greater",
        ),
        (
            "define i32 @f(i32, i32 %0) {\n  ret i32 %0\n}\n",
            "1:20: argument expected to be numbered '%1' or greater",
        ),
        (
            "declare void @g(i32 %1, i32 %1)\n",
            "1:25: argument expected to be numbered '%2' or greater",
        ),
        (
            "define i32 @f(i32 %0) {\n0:\n  ret i32 %0\n}\n",
            "2:1: label expected to be numbered '1' or greater",
        ),
        (
            "define void @f() {\n  %1 = alloca i32\n  br label %0\n0:\n  ret void\n}\n",
            "4:1: label expected to be numbered '2' or greater",
        ),
        (
            "define void @f() {\n  ret void\n  ret void\n1:\n  ret void\n}\n",
            "4:1: label expected to be numbered '2' or greater",
        ),
        // setInstName's check before the number.
        (
            "define void @f() {\n  %x = store i32 0, ptr null\n  ret void\n}\n",
            "2:3: instructions returning void cannot have a name",
        ),
        (
            "declare void @g()\ndefine void @f() {\n  %0 = call void @g()\n  ret void\n}\n",
            "3:3: instructions returning void cannot have a name",
        ),
    ] {
        assert_rejected_like_llparser(source, expected);
    }
    for source in [
        "define i32 @f(i32 %1, i32) {\n  ret i32 %1\n}\n",
        "define void @f(i32 %x, i32 %0) {\n  ret void\n}\n",
        "define void @f(i32 %3) {\n  %5 = alloca i32\n  %7 = alloca i32\n  ret void\n}\n",
        "define void @f() {\n  %\"0\" = alloca i32\n  ret void\n}\n",
        "define void @f() {\nentry:\n  %0 = alloca i32\n  br label %1\n1:\n  ret void\n}\n",
        "define void @f() {\n  br label %2\n  br label %2\n2:\n  ret void\n}\n",
        "define i32 @f(i32 %0) {\n3:\n  ret i32 %0\n}\n",
        "declare void @g(i32 %4294967295, i32 %0)\n",
    ] {
        roundtrip(source);
    }
}

#[test]
fn attribute_placement_is_checked_like_llparser() {
    // parseFnAttributeValuePairs and parseOptionalParamOrReturnAttrs check
    // each keyword attribute against its Attributes.td properties
    // (FnAttr, ParamAttr, RetAttr). The error waits until the list ends,
    // and a later misplaced attribute replaces an earlier one. Messages and
    // columns are C++ llvm-as's.
    for (source, expected) in [
        (
            "define void @f(i32 noreturn %x) { ret void }\n",
            "1:20: this attribute does not apply to parameters",
        ),
        (
            "define void @f(i32 noreturn nounwind %x) { ret void }\n",
            "1:29: this attribute does not apply to parameters",
        ),
        (
            "declare void @g(i32 noreturn %x, i32 nounwind %y)\n",
            "1:21: this attribute does not apply to parameters",
        ),
        (
            "declare void @g(i32 allocsize(0))\n",
            "1:21: this attribute does not apply to parameters",
        ),
        (
            "declare void @f(ptr memory(target_mem: read))\n",
            "1:21: this attribute does not apply to parameters",
        ),
        (
            "define noreturn void @f() { ret void }\n",
            "1:8: this attribute does not apply to return values",
        ),
        (
            "declare byval(i32) ptr @g()\n",
            "1:9: this attribute does not apply to return values",
        ),
        (
            "declare readnone void @g()\n",
            "1:9: this attribute does not apply to return values",
        ),
        (
            "declare memory(read) void @f()\n",
            "1:9: this attribute does not apply to return values",
        ),
        (
            "declare dead_on_return ptr @g()\n",
            "1:9: this attribute does not apply to return values",
        ),
        (
            "define void @f() nonnull { ret void }\n",
            "1:18: this attribute does not apply to functions",
        ),
        (
            "declare void @f() writable\n",
            "1:19: this attribute does not apply to functions",
        ),
        (
            "declare void @g() \"a\" nonnull \"b\"\n",
            "1:23: this attribute does not apply to functions",
        ),
        (
            "declare void @g() nonnull\n nounwind\n",
            "1:19: this attribute does not apply to functions",
        ),
        (
            "declare void @g() nofpclass(nan)\n",
            "1:19: this attribute does not apply to functions",
        ),
        (
            "attributes #0 = { nonnull nounwind noalias }\n",
            "1:36: this attribute does not apply to functions",
        ),
        (
            "attributes #0 = { byval([4 x i8]) }\n",
            "1:19: this attribute does not apply to functions",
        ),
        // Call sites: return, argument and function attributes.
        (
            "define void @f(ptr %x) {\n  call void @f(ptr noreturn %x)\n  ret void\n}\n",
            "2:20: this attribute does not apply to parameters",
        ),
        (
            "define void @f(ptr %p) {\n  call void @f(ptr nonnull noreturn readnone %p)\n  ret void\n}\n",
            "2:28: this attribute does not apply to parameters",
        ),
        (
            "define void @f(ptr %x) {\n  call noreturn void @f(ptr %x)\n  ret void\n}\n",
            "2:8: this attribute does not apply to return values",
        ),
        (
            "define void @f(ptr %x) {\n  call void @f(ptr %x) nonnull\n  ret void\n}\n",
            "2:24: this attribute does not apply to functions",
        ),
        (
            "define void @f() {\n  call void @f() nonnull [ \"x\"() ]\n  ret void\n}\n",
            "2:18: this attribute does not apply to functions",
        ),
        (
            "define void @f() personality ptr null {\n  invoke noreturn void @f()\n    to label %a unwind label %b\na:\n  ret void\nb:\n  %l = landingpad { ptr, i32 } cleanup\n  ret void\n}\n",
            "2:10: this attribute does not apply to return values",
        ),
        // A parse error later in the list replaces the placement error.
        (
            "declare void @g(i32 noreturn align(3) %x)\n",
            "1:35: alignment is not a power of two",
        ),
        (
            "declare void @g(ptr noreturn nofpclass(bogus) %x)\n",
            "1:40: expected nofpclass test mask",
        ),
    ] {
        assert_rejected_like_llparser(source, expected);
    }
    for source in [
        // Several places, legacy memory keywords, `align` as a function
        // attribute, `nocapture` and string attributes.
        "declare noundef nonnull inreg ptr @g(ptr noundef nonnull inreg align 8 dereferenceable(8) %x) nounwind align 16\n",
        "declare void @g(ptr nofree) nofree\n",
        "declare void @g(ptr preallocated(i32)) preallocated(i32)\n",
        "declare void @g(i32 alignstack(4)) alignstack(4)\n",
        "declare alignstack(4) void @g()\n",
        "define void @f() readnone {\n  ret void\n}\n",
        "attributes #0 = { readnone argmemonly }\n",
        "attributes #0 = { preallocated([4 x i8]) }\n",
        "declare void @g(ptr nocapture)\n",
        "define \"foo\" void @f(ptr \"bar\" %x) \"baz\" {\n  ret void\n}\n",
        "declare range(i32 0, 1) i32 @g(i32 range(i32 0, 1))\n",
    ] {
        if let Err(error) = parse_module(source) {
            panic!("{}", error.render("test.ll", source));
        }
    }
}

/// The `define`, call and `declare` lines of a printed module, without
/// attribute group numbers.
fn body_lines(printed: &str) -> Vec<String> {
    printed
        .lines()
        .filter(|line| {
            line.starts_with("define") || line.starts_with("declare") || line.starts_with("  %")
        })
        .map(|line| match line.find(" #") {
            Some(at) if line.starts_with("declare") => line[..at].to_owned(),
            _ => line.to_owned(),
        })
        .collect()
}

#[test]
fn implicit_bit_counts_are_declared_per_call_like_llparser() {
    // LLParser resolves each call of an undeclared llvm.ctlz/cttz on its
    // own, newest call first: a valid signature declares the overload it
    // names, a one-argument call is upgraded with `i1 false`. The forward
    // reference is then dropped, so declarations follow first need.
    for (source, expected) in [
        (
            "define void @f() {\n  %a = call i32 @llvm.ctlz.i32(i32 1)\n  %b = call i64 @llvm.ctlz.i32(i64 1)\n  ret void\n}\n",
            vec![
                "define void @f() {",
                "  %a = call i32 @llvm.ctlz.i32(i32 1, i1 false)",
                "  %b = call i64 @llvm.ctlz.i64(i64 1, i1 false)",
                "declare i64 @llvm.ctlz.i64(i64, i1 immarg)",
                "declare i32 @llvm.ctlz.i32(i32, i1 immarg)",
            ],
        ),
        (
            "define void @f() {\n  %a = call i32 @llvm.ctlz.i32(i32 1)\n  %b = call i64 @llvm.ctlz.i32(i64 1, i1 true)\n  %c = call i16 @llvm.cttz.i16(i16 1, i1 false)\n  %d = call i32 @llvm.umax.i32(i32 1, i32 2)\n  %e = call i8 @llvm.ctlz.i32(i8 1)\n  ret void\n}\n",
            vec![
                "define void @f() {",
                "  %a = call i32 @llvm.ctlz.i32(i32 1, i1 false)",
                "  %b = call i64 @llvm.ctlz.i64(i64 1, i1 true)",
                "  %c = call i16 @llvm.cttz.i16(i16 1, i1 false)",
                "  %d = call i32 @llvm.umax.i32(i32 1, i32 2)",
                "  %e = call i8 @llvm.ctlz.i8(i8 1, i1 false)",
                "declare i8 @llvm.ctlz.i8(i8, i1 immarg)",
                "declare i64 @llvm.ctlz.i64(i64, i1 immarg)",
                "declare i32 @llvm.ctlz.i32(i32, i1 immarg)",
                "declare i16 @llvm.cttz.i16(i16, i1 immarg)",
                "declare i32 @llvm.umax.i32(i32, i32)",
            ],
        ),
        (
            "define void @f() {\n  %a = call i32 @llvm.ctlz.i32(i32 1, i1 false)\n  %b = call i64 @llvm.ctlz.i32(i64 1, i1 false)\n  %c = call i32 @llvm.ctlz.i32(i32 2, i1 false)\n  ret void\n}\n",
            vec![
                "define void @f() {",
                "  %a = call i32 @llvm.ctlz.i32(i32 1, i1 false)",
                "  %b = call i64 @llvm.ctlz.i64(i64 1, i1 false)",
                "  %c = call i32 @llvm.ctlz.i32(i32 2, i1 false)",
                "declare i32 @llvm.ctlz.i32(i32, i1 immarg)",
                "declare i64 @llvm.ctlz.i64(i64, i1 immarg)",
            ],
        ),
    ] {
        let printed = roundtrip(source);
        assert_eq!(body_lines(&printed), expected, "{printed}");
    }
}

#[test]
fn an_undeclared_intrinsic_may_be_called_by_two_spellings() {
    // The declaration for `@llvm.ctlz` has the other spelling's name.
    let printed = roundtrip(
        "define void @f() {\n  %a = call i32 @llvm.ctlz(i32 1, i1 false)\n  %b = call i64 @llvm.ctlz.i32(i64 1, i1 false)\n  ret void\n}\n",
    );
    assert_eq!(
        body_lines(&printed),
        [
            "define void @f() {",
            "  %a = call i32 @llvm.ctlz.i32(i32 1, i1 false)",
            "  %b = call i64 @llvm.ctlz.i64(i64 1, i1 false)",
            "declare i32 @llvm.ctlz.i32(i32, i1 immarg)",
            "declare i64 @llvm.ctlz.i64(i64, i1 immarg)",
        ],
        "{printed}"
    );
}

#[test]
fn implicit_scalable_intrinsics_are_declared_per_call_like_llparser() {
    // One undeclared short name called with several types: each type gets its
    // own declaration, in the order C++ prints them.
    let printed = roundtrip(
        "define void @f() {\n  %a = call i64 @llvm.vscale()\n  %b = call i8 @llvm.vscale()\n  %c = call i64 @llvm.vscale()\n  %d = call <vscale x 4 x i32> @llvm.stepvector()\n  %e = call <2 x i8> @llvm.stepvector()\n  ret void\n}\n",
    );
    assert_eq!(
        body_lines(&printed),
        [
            "define void @f() {",
            "  %a = call i64 @llvm.vscale.i64()",
            "  %b = call i8 @llvm.vscale.i8()",
            "  %c = call i64 @llvm.vscale.i64()",
            "  %d = call <vscale x 4 x i32> @llvm.stepvector.nxv4i32()",
            "  %e = call <2 x i8> @llvm.stepvector.v2i8()",
            "declare <2 x i8> @llvm.stepvector.v2i8()",
            "declare <vscale x 4 x i32> @llvm.stepvector.nxv4i32()",
            "declare i64 @llvm.vscale.i64()",
            "declare i8 @llvm.vscale.i8()",
        ],
        "{printed}"
    );
}

#[test]
fn implicit_bit_count_errors_match_llparser() {
    // An implicit call whose signature is neither valid nor upgradable gets
    // `Intrinsic::isSignatureValid`'s message at the reference. Using the
    // name as a value instead of a callee is its own error.
    for (source, expected) in [
        (
            "define i32 @f() {\n  %a = call i32 @llvm.ctlz.i32(i32 1, i32 0)\n  ret i32 %a\n}\n",
            "2:17: error: parse error: intrinsic argument 1 type expected i1, but got i32",
        ),
        (
            "define i32 @f() {\n  %a = call i32 @llvm.ctlz.i32(i64 1, i1 false)\n  ret i32 %a\n}\n",
            "2:17: error: parse error: intrinsic argument 0 type (matching overload type 0) expected i32, but got i64",
        ),
        (
            "define i32 @g() {\n  %a = call float @llvm.ctlz.f32(float 1.0, i1 false)\n  ret i32 0\n}\n",
            "2:19: error: parse error: intrinsic return type (overload type 0) expected any integer or integer vector, but got float",
        ),
        (
            "@p = global ptr @llvm.ctlz.i32\n",
            "1:17: error: parse error: intrinsic can only be used as callee",
        ),
        (
            "define void @f() {\n  store ptr @llvm.ctlz.i32, ptr null\n  ret void\n}\n",
            "2:13: error: parse error: intrinsic can only be used as callee",
        ),
        (
            "define void @f() {\n  call i32 @llvm.ctlz.i32(i32 1, i1 0)\n  store ptr @llvm.ctlz.i32, ptr null\n  ret void\n}\n",
            "2:12: error: parse error: intrinsic can only be used as callee",
        ),
    ] {
        let error = parse_module(source).expect_err(source);
        let rendered = error.render("test.ll", source);
        assert!(rendered.contains(expected), "{source}: {rendered}");
    }
}

#[test]
fn verifier_checks_bit_count_signatures() {
    // `Intrinsic::isSignatureValid` for declared ctlz/cttz, in its order.
    for (source, expected) in [
        (
            "declare i32 @llvm.ctlz.i32(i32, i32)\n",
            "intrinsic argument 1 type expected i1, but got i32",
        ),
        (
            "declare float @llvm.ctlz.f32(float, i1)\n",
            "intrinsic return type (overload type 0) expected any integer or integer vector, but got float",
        ),
        (
            "declare i32 @llvm.cttz.i32(i32, i1, ...)\n",
            "intrinsic was defined with variable arguments!",
        ),
        (
            "declare i32 @llvm.cttz.i64(i32, i1, i1)\n",
            "intrinsic has incorrect number of args. Expected 2, but got 3",
        ),
        (
            "declare i32 @llvm.ctlz.i32(i64, i1)\n",
            "intrinsic argument 0 type (matching overload type 0) expected i32, but got i64",
        ),
    ] {
        let module = parse_module(source).expect(source);
        let errors = verify_module(&module).expect_err(source);
        assert!(
            errors.iter().any(|error| error.message == expected),
            "{source}: {errors:?}"
        );
    }
    let module = parse_module("declare i32 @llvm.ctlz.i32(i32, i1)\n").expect("valid ctlz");
    verify_module(&module).expect("valid ctlz verifies");
}

#[test]
fn verifier_rejects_intrinsics_used_as_values() {
    // `Function::hasAddressTaken` in the C++ verifier: an intrinsic may only
    // be the callee of a call with its own type.
    for source in [
        "@p = global ptr @llvm.ctpop.i32\ndeclare i32 @llvm.ctpop.i32(i32)\n",
        "@p = global [1 x ptr] [ptr @llvm.ctpop.i32]\ndeclare i32 @llvm.ctpop.i32(i32)\n",
        "declare i32 @llvm.ctpop.i32(i32)\ndefine void @f(ptr %q) {\n  store ptr @llvm.ctpop.i32, ptr %q\n  ret void\n}\n",
        "declare i32 @llvm.ctpop.i32(i32)\ndeclare void @g(ptr)\ndefine void @f() {\n  call void @g(ptr @llvm.ctpop.i32)\n  ret void\n}\n",
    ] {
        let module = parse_module(source).expect(source);
        let errors = verify_module(&module).expect_err(source);
        assert!(
            errors
                .iter()
                .any(|error| error.message == "Invalid user of intrinsic instruction!"),
            "{source}: {errors:?}"
        );
    }
    roundtrip(
        "declare i32 @llvm.ctpop.i32(i32)\ndefine i32 @f() {\n  %a = call i32 @llvm.ctpop.i32(i32 1)\n  ret i32 %a\n}\n",
    );
}

#[test]
fn uselistorder_label_counts_terminator_uses() {
    // LLParser counts each terminator operand that names the block. A
    // blockaddress is still a placeholder at the directive and a phi keeps
    // its blocks outside the operand list, so neither counts.
    for (body, expected) in [
        (
            "a:\n  br i1 %c, label %b, label %b\nb:\n  ret ptr null\n  uselistorder label %b, { 1, 0, 2 }",
            "error: parse error: wrong number of indexes, expected 2",
        ),
        (
            // The second directive creates its block after the uses of the
            // first one's block were counted.
            "a:\n  br i1 %c, label %b, label %b\nb:\n  ret ptr null\n  uselistorder label %b, { 1, 0 }\n  uselistorder label %z, { 1, 0 }",
            "error: parse error: value has no uses",
        ),
        (
            "a:\n  br label %b\nb:\n  ret ptr null\n  uselistorder label %b, { 1, 0 }",
            "error: parse error: value only has one use",
        ),
        (
            "a:\n  ret ptr null\nb:\n  ret ptr null\n  uselistorder label %b, { 1, 0 }",
            "error: parse error: value has no uses",
        ),
        (
            "a:\n  br i1 %c, label %b, label %e\nb:\n  ret ptr null\ne:\n  ret ptr blockaddress(@f, %b)\n  uselistorder label %b, { 1, 0 }",
            "error: parse error: value only has one use",
        ),
        (
            "a:\n  br i1 %c, label %b, label %e\nb:\n  ret ptr null\ne:\n  indirectbr ptr blockaddress(@f, %b), [label %b, label %b]\n  uselistorder label %b, { 1, 0, 2, 3 }",
            "error: parse error: wrong number of indexes, expected 3",
        ),
    ] {
        let source = format!("define ptr @f(i1 %c) {{\n{body}\n}}\n");
        let error = parse_module(&source).expect_err(body);
        let rendered = error.render("test.ll", &source);
        assert!(rendered.contains(expected), "{body}: {rendered}");
    }
    let module = parse_module(
        "define void @f(i32 %c) {\na:\n  switch i32 %c, label %b [ i32 0, label %b\n                            i32 1, label %d ]\nd:\n  br label %b\nb:\n  ret void\n  uselistorder label %b, { 1, 0, 2 }\n}\n",
    )
    .expect("three uses of %b");
    assert_eq!(module.use_list_orders.len(), 1);
    // Block numbers restart in each function, and so do the counts.
    let error = parse_module(
        "define void @f(i1 %c) {\na:\n  br i1 %c, label %b, label %b\nb:\n  ret void\n  uselistorder label %b, { 1, 0 }\n}\ndefine void @g() {\na:\n  br label %b\nb:\n  ret void\n  uselistorder label %b, { 1, 0 }\n}\n",
    )
    .expect_err("one use of %b in @g");
    assert!(
        error.to_string().contains("value only has one use"),
        "{error}"
    );
}

/// FoldBitCast: integer, byte and floating-point bits, element-wise vector
/// casts, a scalar cast to a vector as a one-element vector, and splats of
/// floating-point values (ConstantFP vectors in LLVM, unlike integer
/// splats). The expected text is C++ llvm-as and llvm-dis's.
#[test]
fn bitcasts_of_constants_fold_like_fold_bit_cast() {
    for (constant, folded) in [
        ("i64 bitcast (double 1.0 to i64)", "i64 4607182418800017408"),
        (
            "double bitcast (i64 4607182418800017408 to double)",
            "double 1.000000e+00",
        ),
        ("i32 bitcast (float 1.0 to i32)", "i32 1065353216"),
        (
            "float bitcast (i32 1065353216 to float)",
            "float 1.000000e+00",
        ),
        (
            "<2 x i32> bitcast (i64 5 to <2 x i32>)",
            "<2 x i32> bitcast (<1 x i64> splat (i64 5) to <2 x i32>)",
        ),
        (
            "i64 bitcast (<2 x i32> <i32 1, i32 2> to i64)",
            "i64 bitcast (<2 x i32> <i32 1, i32 2> to i64)",
        ),
        (
            "<4 x i16> bitcast (<2 x i32> <i32 1, i32 2> to <4 x i16>)",
            "<4 x i16> bitcast (<2 x i32> <i32 1, i32 2> to <4 x i16>)",
        ),
        ("half bitcast (bfloat 1.0 to half)", "half 1.875000e+00"),
        ("i16 bitcast (half 1.0 to i16)", "i16 15360"),
        ("half bitcast (i16 15360 to half)", "half 1.000000e+00"),
        (
            "<2 x float> bitcast (<2 x i32> <i32 1065353216, i32 0> to <2 x float>)",
            "<2 x float> <float 1.000000e+00, float 0.000000e+00>",
        ),
        (
            "i64 bitcast (double -0.0 to i64)",
            "i64 -9223372036854775808",
        ),
        (
            "i32 bitcast (<2 x i16> <i16 1, i16 2> to i32)",
            "i32 bitcast (<2 x i16> <i16 1, i16 2> to i32)",
        ),
        ("fp128 bitcast (i128 1 to fp128)", "fp128 6.475180e-4966"),
        (
            "i128 bitcast (fp128 0xL00000000000000003FFF000000000000 to i128)",
            "i128 85065399433376081038215121361612832768",
        ),
        (
            "<1 x i64> bitcast (double 1.0 to <1 x i64>)",
            "<1 x i64> splat (i64 4607182418800017408)",
        ),
        (
            "i64 bitcast (<1 x double> <double 1.0> to i64)",
            "i64 4607182418800017408",
        ),
        (
            "<2 x i32> bitcast (<1 x i64> <i64 5> to <2 x i32>)",
            "<2 x i32> bitcast (<1 x i64> splat (i64 5) to <2 x i32>)",
        ),
        (
            "i8 bitcast (<8 x i1> <i1 1, i1 0, i1 0, i1 0, i1 0, i1 0, i1 0, i1 0> to i8)",
            "i8 bitcast (<8 x i1> <i1 true, i1 false, i1 false, i1 false, i1 false, i1 false, i1 false, i1 false> to i8)",
        ),
        (
            "<8 x i1> bitcast (i8 3 to <8 x i1>)",
            "<8 x i1> bitcast (<1 x i8> splat (i8 3) to <8 x i1>)",
        ),
        ("i32 bitcast (i32 -1 to i32)", "i32 -1"),
        (
            "<2 x i32> bitcast (i64 -1 to <2 x i32>)",
            "<2 x i32> splat (i32 -1)",
        ),
        (
            "x86_fp80 bitcast (i80 1 to x86_fp80)",
            "x86_fp80 3.645200e-4951",
        ),
        (
            "i80 bitcast (x86_fp80 0xK3FFF8000000000000000 to i80)",
            "i80 302222231531620438900736",
        ),
        (
            "fp128 bitcast (ppc_fp128 0xM3FF00000000000000000000000000000 to fp128)",
            "fp128 f0x00000000000000003FF0000000000000",
        ),
        (
            "ppc_fp128 bitcast (i128 1 to ppc_fp128)",
            "ppc_fp128 bitcast (i128 1 to ppc_fp128)",
        ),
        (
            "i128 bitcast (ppc_fp128 0xM3FF00000000000000000000000000000 to i128)",
            "i128 bitcast (ppc_fp128 1.000000e+00 to i128)",
        ),
        ("b32 bitcast (i32 7 to b32)", "b32 7"),
        ("i32 bitcast (b32 7 to i32)", "i32 7"),
        ("float bitcast (b32 7 to float)", "float 9.809080e-45"),
        ("b32 bitcast (float 1.0 to b32)", "b32 1065353216"),
        (
            "double bitcast (<1 x i64> <i64 5> to double)",
            "double bitcast (<1 x i64> splat (i64 5) to double)",
        ),
        (
            "<2 x b8> bitcast (i16 7 to <2 x b8>)",
            "<2 x b8> bitcast (<1 x i16> splat (i16 7) to <2 x b8>)",
        ),
        (
            "ppc_fp128 bitcast (fp128 0xL00000000000000003FFF000000000000 to ppc_fp128)",
            "ppc_fp128 f0x3FFF0000000000000000000000000000",
        ),
        ("float bitcast (i32 -1 to float)", "float -nan(0x3FFFFF)"),
        (
            "<2 x float> bitcast (<2 x i32> splat (i32 -1) to <2 x float>)",
            "<2 x float> splat (float -nan(0x3FFFFF))",
        ),
        ("i32 bitcast (float 0xFFFFFFFFE0000000 to i32)", "i32 -1"),
        (
            "<2 x double> bitcast (<4 x i32> <i32 0, i32 1072693248, i32 0, i32 1072693248> to <2 x double>)",
            "<2 x double> bitcast (<4 x i32> <i32 0, i32 1072693248, i32 0, i32 1072693248> to <2 x double>)",
        ),
        (
            "<2 x float> bitcast (<2 x i32> <i32 1065353216, i32 1> to <2 x float>)",
            "<2 x float> <float 1.000000e+00, float 1.401300e-45>",
        ),
        (
            "<2 x i32> bitcast (<2 x float> <float 1.0, float 2.0> to <2 x i32>)",
            "<2 x i32> <i32 1065353216, i32 1073741824>",
        ),
        (
            "<2 x half> bitcast (<2 x bfloat> <bfloat 1.0, bfloat 2.0> to <2 x half>)",
            "<2 x half> <half 1.875000e+00, half 2.000000e+00>",
        ),
        (
            "<4 x i32> bitcast (<4 x float> splat (float 1.0) to <4 x i32>)",
            "<4 x i32> splat (i32 1065353216)",
        ),
        (
            "<2 x i64> bitcast (<4 x float> splat (float 1.0) to <2 x i64>)",
            "<2 x i64> bitcast (<4 x float> splat (float 1.000000e+00) to <2 x i64>)",
        ),
        (
            "i32 bitcast (<1 x float> <float 1.0> to i32)",
            "i32 1065353216",
        ),
        (
            "double bitcast (<1 x i64> <i64 5> to double)",
            "double bitcast (<1 x i64> splat (i64 5) to double)",
        ),
        (
            "<1 x double> bitcast (i64 5 to <1 x double>)",
            "<1 x double> splat (double 2.470330e-323)",
        ),
        (
            "<2 x float> bitcast (double 1.0 to <2 x float>)",
            "<2 x float> bitcast (<1 x double> splat (double 1.000000e+00) to <2 x float>)",
        ),
        (
            "i64 bitcast (<2 x float> splat (float 1.0) to i64)",
            "i64 bitcast (<2 x float> splat (float 1.000000e+00) to i64)",
        ),
        (
            "<2 x i32> bitcast (<2 x float> <float 1.0, float undef> to <2 x i32>)",
            "<2 x i32> <i32 1065353216, i32 undef>",
        ),
        (
            "<2 x i32> bitcast (<2 x float> <float 1.0, float poison> to <2 x i32>)",
            "<2 x i32> <i32 1065353216, i32 poison>",
        ),
        (
            "<2 x i32> bitcast (<2 x float> <float 1.0, float 0.0> to <2 x i32>)",
            "<2 x i32> <i32 1065353216, i32 0>",
        ),
        (
            "<2 x i32> bitcast (<2 x float> <float -0.0, float 0.0> to <2 x i32>)",
            "<2 x i32> <i32 -2147483648, i32 0>",
        ),
        (
            "<2 x i8> bitcast (<2 x b8> <b8 1, b8 2> to <2 x i8>)",
            "<2 x i8> <i8 1, i8 2>",
        ),
        ("i8 bitcast (<1 x b8> <b8 3> to i8)", "i8 3"),
        (
            "<4 x i8> bitcast (i32 -1 to <4 x i8>)",
            "<4 x i8> splat (i8 -1)",
        ),
        (
            "float bitcast (<2 x i16> splat (i16 -1) to float)",
            "float -nan(0x3FFFFF)",
        ),
        (
            "i80 bitcast (x86_fp80 0xK3FFF8000000000000000 to i80)",
            "i80 302222231531620438900736",
        ),
        (
            "x86_fp80 bitcast (i80 302222231531620438900736 to x86_fp80)",
            "x86_fp80 1.000000e+00",
        ),
        (
            "i128 bitcast (fp128 0xL00000000000000003FFF000000000000 to i128)",
            "i128 85065399433376081038215121361612832768",
        ),
        (
            "fp128 bitcast (i128 85065399433376081038215121361612832768 to fp128)",
            "fp128 1.000000e+00",
        ),
        (
            "<2 x i64> bitcast (<2 x double> <double 1.0, double 2.0> to <2 x i64>)",
            "<2 x i64> <i64 4607182418800017408, i64 4611686018427387904>",
        ),
        (
            "<1 x i128> bitcast (fp128 0xL00000000000000003FFF000000000000 to <1 x i128>)",
            "<1 x i128> splat (i128 85065399433376081038215121361612832768)",
        ),
        (
            "<2 x i32> bitcast (<2 x i32> <i32 1, i32 2> to <2 x i32>)",
            "<2 x i32> <i32 1, i32 2>",
        ),
        (
            "fp128 bitcast (ppc_fp128 0xM3FF00000000000000000000000000000 to fp128)",
            "fp128 f0x00000000000000003FF0000000000000",
        ),
        (
            "ppc_fp128 bitcast (fp128 0xL00000000000000003FFF000000000000 to ppc_fp128)",
            "ppc_fp128 f0x3FFF0000000000000000000000000000",
        ),
        (
            "ppc_fp128 bitcast (fp128 0xL0123456789ABCDEF0FEDCBA987654321 to ppc_fp128)",
            "ppc_fp128 f0x0FEDCBA9876543210123456789ABCDEF",
        ),
        (
            "ppc_fp128 bitcast (fp128 0xL00000000000000004000000000000000 to ppc_fp128)",
            "ppc_fp128 f0x40000000000000000000000000000000",
        ),
        (
            "fp128 bitcast (ppc_fp128 0xM3FF0000000000000BC90000000000000 to fp128)",
            "fp128 f0xBC900000000000003FF0000000000000",
        ),
    ] {
        let printed = roundtrip(&format!("@g = global {constant}\n"));
        assert!(
            printed.contains(&format!("@g = global {folded}\n")),
            "{constant}:\n{printed}"
        );
    }
}

/// C++'s Verifier prints the failing instruction after the message, and
/// the argument first when the check names one; `notes` carries those
/// lines, numbered as the whole module prints. A check C++ reports with
/// no value gets no note.
#[test]
fn verifier_errors_carry_the_values_cpp_prints() {
    let module = parse_module(
        "define void @f(ptr %p, i32 %x, i1 %flag) {\n  %1 = add i32 %x, 1\n  %b = bitcast ptr %p to b1\n  %c = call i32 @llvm.ctlz.i32(i32 %1, i1 %flag)\n  ret void\n}\ndeclare i32 @llvm.ctlz.i32(i32, i1 immarg)\n",
    )
    .expect("parse");
    let errors = verify_module(&module).expect_err("invalid module");
    let bitcast = errors
        .iter()
        .find(|error| error.message == "Invalid bitcast")
        .expect("Invalid bitcast");
    assert_eq!(bitcast.notes, ["  %b = bitcast ptr %p to b1"]);
    let immarg = errors
        .iter()
        .find(|error| {
            error
                .message
                .starts_with("immarg operand has non-immediate parameter")
        })
        .expect("immarg");
    assert_eq!(
        immarg.notes,
        [
            "i1 %flag",
            "  %c = call i32 @llvm.ctlz.i32(i32 %1, i1 %flag)"
        ]
    );
    let module = parse_module(
        "declare ptr @h(ptr)\ndefine void @g(ptr %p) {\n  %r = call ptr @h(ptr %p) allockind(\"free\")\n  ret void\n}\n",
    )
    .expect("parse");
    let errors = verify_module(&module).expect_err("allockind");
    assert!(
        errors.iter().all(|error| error.notes.is_empty()),
        "{errors:?}"
    );
}

/// A module whose function has a subprogram; `records` and `metadata` add
/// to its body and its metadata. The messages and the values after them are
/// C++ llvm-as's, but for the node numbers: these follow the printed
/// module, while C++ numbers nodes in the order LLParser created them.
fn debug_module(records: &str, metadata: &str) -> String {
    format!(
        "define void @f(i32 %x) !dbg !4 {{\nentry:\n{records}  ret void, !dbg !6\n}}\n\n\
         !llvm.dbg.cu = !{{!0}}\n!llvm.module.flags = !{{!3}}\n\n\
         !0 = distinct !DICompileUnit(language: DW_LANG_C99, file: !1, emissionKind: FullDebug)\n\
         !1 = !DIFile(filename: \"a.c\", directory: \"/\")\n\
         !3 = !{{i32 2, !\"Debug Info Version\", i32 3}}\n\
         !4 = distinct !DISubprogram(name: \"f\", scope: !1, file: !1, line: 1, type: !7, \
         spFlags: DISPFlagDefinition, unit: !0)\n\
         !6 = !DILocation(line: 2, scope: !4)\n\
         !7 = !DISubroutineType(types: !{{null}})\n{metadata}"
    )
}

#[test]
fn debug_info_checks_print_what_check_di_prints() {
    let source = debug_module(
        "    #dbg_value(i32 %x, !5, !DIExpression(), !6)\n",
        "!5 = !{}\n",
    );
    let module = parse_module_without_debug_info_upgrade(&source).expect("parse");
    let errors = verify_module(&module).expect_err("invalid record variable");
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].is_debug_info());
    assert_eq!(errors[0].message, "invalid #dbg record variable");
    assert_eq!(
        errors[0].notes,
        [
            "#dbg_value(i32 %x, !6, !DIExpression(), !7)",
            "!6 = !{}",
            "label %entry",
            "ptr @f",
        ]
    );

    let source = debug_module(
        "",
        "!8 = !DIBasicType(name: \"int\", line: 3)\n!named = !{!8}\n",
    );
    let module = parse_module_without_debug_info_upgrade(&source).expect("parse");
    let errors = verify_module(&module).expect_err("line without file");
    let messages: Vec<(&str, &[String])> = errors
        .iter()
        .map(|error| (error.message.as_str(), error.notes.as_slice()))
        .collect();
    assert_eq!(
        messages,
        [(
            "line specified with no file",
            &[
                "!3 = !DIBasicType(name: \"int\", line: 3)".to_string(),
                "3".to_string()
            ][..]
        )]
    );
}

#[test]
fn debug_locations_must_be_locations_like_llparser() {
    // LLParser checks every record's location, then every `!dbg`
    // attachment, once the module is parsed.
    let source = debug_module(
        "    #dbg_value(i32 %x, !8, !DIExpression(), !9)\n",
        "!8 = !DILocalVariable(name: \"x\", scope: !4, type: !10)\n!9 = !{}\n!10 = !DIBasicType(name: \"int\")\n",
    );
    let error = parse_module_without_debug_info_upgrade(&source).expect_err("record");
    assert_eq!(error.message, "invalid debug location");
    assert_eq!(
        &source[error.span.unwrap().start as usize..][..9],
        "dbg_value"
    );
    let source =
        debug_module("", "").replace("ret void, !dbg !6", "ret void, !dbg !8") + "!8 = !{}\n";
    let error = parse_module(&source).expect_err("attachment");
    assert_eq!(error.message, "invalid !dbg metadata");
    assert_eq!(&source[error.span.unwrap().start as usize..][..4], "!dbg");
}

#[test]
fn retained_nodes_keep_only_local_types_like_cleanup_retained_nodes() {
    // A type whose scope is not local to the subprogram leaves its
    // retained nodes before the module is verified.
    let source = debug_module("", "").replace(
        "spFlags: DISPFlagDefinition, unit: !0)",
        "spFlags: DISPFlagDefinition, unit: !0, retainedNodes: !{!8})",
    ) + "!8 = !DIBasicType(name: \"int\", size: 32, encoding: DW_ATE_signed)\n";
    let module = parse_module_without_debug_info_upgrade(&source).expect("parse");
    verify_module(&module).expect("a global type is no longer retained");
    assert!(
        print_module(&module).contains("retainedNodes: !"),
        "{}",
        print_module(&module)
    );
    assert!(!print_module(&module).contains("!DIBasicType"));
}

#[test]
fn subrange_bounds_keep_their_sign() {
    let source = debug_module("", "!8 = !DISubrange(count: i32 -5)\n!named = !{!8}\n");
    let module = parse_module_without_debug_info_upgrade(&source).expect("parse");
    assert!(print_module(&module).contains("!DISubrange(count: -5)"));
    let errors = verify_module(&module).expect_err("count below -1");
    assert_eq!(errors[0].message, "invalid subrange count");
}

#[test]
fn inlined_at_cycles_end_the_location_walk() {
    // divergence D-0019: C++'s getInlinedAtScope follows this chain without
    // end. The walk treats it as broken, and verification finishes.
    let source = debug_module("", "").replace("ret void, !dbg !6", "ret void, !dbg !8")
        + "!8 = distinct !DILocation(line: 2, scope: !4, inlinedAt: !9)\n\
           !9 = distinct !DILocation(line: 3, scope: !4, inlinedAt: !8)\n";
    let module = parse_module_without_debug_info_upgrade(&source).expect("parse");
    verify_module(&module).expect("the walk ends");
}

#[test]
fn debug_info_is_upgraded_like_upgrade_debug_info() {
    // Version 3 and valid: verified once, kept.
    let mut module = parse_module_without_debug_info_upgrade(&debug_module("", "")).expect("parse");
    assert!(matches!(
        module.upgrade_debug_info(verify_module),
        DebugInfoUpgrade::Verified
    ));
    assert!(print_module(&module).contains("!DICompileUnit"));

    // Version 3 with a failed debug-info check: stripped.
    let source = debug_module(
        "    #dbg_value(i32 %x, !5, !DIExpression(), !6)\n",
        "!5 = !{}\n",
    );
    let mut module = parse_module_without_debug_info_upgrade(&source).expect("parse");
    let DebugInfoUpgrade::InvalidDebugInfo(errors) = module.upgrade_debug_info(verify_module)
    else {
        panic!("invalid debug info");
    };
    assert_eq!(errors[0].message, "invalid #dbg record variable");
    let printed = print_module(&module);
    assert!(
        !printed.contains("!dbg") && !printed.contains("#dbg_") && !printed.contains("llvm.dbg.cu"),
        "{printed}"
    );
    verify_module(&module).expect("stripped module verifies");

    // Any other check: fatal, nothing stripped.
    let source = debug_module("", "").replace(
        "  ret void, !dbg !6",
        "  call void @g(i32 immarg %x)\n  ret void, !dbg !6",
    ) + "declare void @g(i32)\n";
    let mut module = parse_module_without_debug_info_upgrade(&source).expect("parse");
    assert!(matches!(
        module.upgrade_debug_info(verify_module),
        DebugInfoUpgrade::Broken(_)
    ));
    assert!(print_module(&module).contains("!DICompileUnit"));

    // No version: stripped, and C++ warns that the version (0) is invalid.
    let source = debug_module("", "").replace("!llvm.module.flags = !{!3}\n", "");
    let mut module = parse_module_without_debug_info_upgrade(&source).expect("parse");
    assert!(matches!(
        module.upgrade_debug_info(verify_module),
        DebugInfoUpgrade::InvalidVersion(0)
    ));
    assert!(!print_module(&module).contains("!DICompileUnit"));

    // No debug info at all: nothing to report.
    let mut module = parse_module_without_debug_info_upgrade("define void @g() {\n  ret void\n}\n")
        .expect("parse");
    assert!(matches!(
        module.upgrade_debug_info(verify_module),
        DebugInfoUpgrade::Unchanged
    ));
}

/// DataLayout::parse: every layout here was given to C++ llvm-as, and the
/// expected message is the one it printed (None: accepted).
#[test]
fn data_layouts_are_checked_like_data_layout_parse() {
    for (layout, expected) in [
        ("garbage", Some("unknown specifier 'g'")),
        ("e", None),
        ("E", None),
        ("e-", Some("empty specification is not allowed")),
        ("-e", Some("empty specification is not allowed")),
        ("e--E", Some("empty specification is not allowed")),
        (
            "ex",
            Some("malformed specification, must be just 'e' or 'E'"),
        ),
        ("s", None),
        ("s0", None),
        ("s:8", None),
        ("n", Some("size component cannot be empty")),
        ("n8", None),
        ("n8:16:32:64", None),
        ("n0", Some("size must be a non-zero 24-bit integer")),
        ("n8:", Some("size component cannot be empty")),
        ("n:8", Some("size component cannot be empty")),
        ("n16777216", Some("size must be a non-zero 24-bit integer")),
        ("nx", Some("size must be a non-zero 24-bit integer")),
        (
            "S",
            Some("malformed specification, must be of the form \"S<size>\""),
        ),
        ("S0", Some("stack natural alignment must be non-zero")),
        ("S128", None),
        (
            "S12",
            Some("stack natural alignment must be a power of two times the byte width"),
        ),
        (
            "S7",
            Some("stack natural alignment must be a power of two times the byte width"),
        ),
        (
            "Sx",
            Some("stack natural alignment must be a 16-bit integer"),
        ),
        (
            "F",
            Some("malformed specification, must be of the form \"F<type><abi>\""),
        ),
        ("Fi8", None),
        ("Fn32", None),
        ("Fx8", Some("unknown function pointer alignment type 'x'")),
        ("Fi", Some("ABI alignment component cannot be empty")),
        ("Fi0", Some("ABI alignment must be non-zero")),
        (
            "Fi12",
            Some("ABI alignment must be a power of two times the byte width"),
        ),
        (
            "P",
            Some("malformed specification, must be of the form \"P<address space>\""),
        ),
        ("P1", None),
        ("P16777215", None),
        ("P16777216", Some("address space must be a 24-bit integer")),
        ("Px", Some("address space must be a 24-bit integer")),
        ("A5", None),
        (
            "A",
            Some("malformed specification, must be of the form \"A<address space>\""),
        ),
        ("G1", None),
        (
            "G",
            Some("malformed specification, must be of the form \"G<address space>\""),
        ),
        ("Gq", Some("address space must be a 24-bit integer")),
        (
            "m",
            Some("malformed specification, must be of the form \"m:<mangling>\""),
        ),
        (
            "m:",
            Some("malformed specification, must be of the form \"m:<mangling>\""),
        ),
        ("m:e", None),
        ("m:l", None),
        ("m:o", None),
        ("m:m", None),
        ("m:w", None),
        ("m:x", None),
        ("m:a", None),
        ("m:q", Some("unknown mangling mode")),
        ("m:ee", Some("unknown mangling mode")),
        (
            "me",
            Some("malformed specification, must be of the form \"m:<mangling>\""),
        ),
        (
            "i",
            Some("malformed specification, must be of the form \"i<size>:<abi>[:<pref>]\""),
        ),
        (
            "i8",
            Some("malformed specification, must be of the form \"i<size>:<abi>[:<pref>]\""),
        ),
        ("i8:8", None),
        ("i8:16", Some("i8 must be 8-bit aligned")),
        ("i16:16", None),
        (
            "i16:16:8",
            Some("preferred alignment cannot be less than the ABI alignment"),
        ),
        ("i16:16:32", None),
        (
            "i16:16:32:64",
            Some("malformed specification, must be of the form \"i<size>:<abi>[:<pref>]\""),
        ),
        ("i0:8", Some("size must be a non-zero 24-bit integer")),
        ("i16:0", Some("ABI alignment must be non-zero")),
        (
            "i16:9",
            Some("ABI alignment must be a power of two times the byte width"),
        ),
        (
            "i16:24",
            Some("ABI alignment must be a power of two times the byte width"),
        ),
        ("i16:65536", Some("ABI alignment must be a 16-bit integer")),
        (
            "i16:65528",
            Some("ABI alignment must be a power of two times the byte width"),
        ),
        (
            "i16:8:",
            Some("preferred alignment component cannot be empty"),
        ),
        ("i:8", Some("size component cannot be empty")),
        (
            "i16777216:8",
            Some("size must be a non-zero 24-bit integer"),
        ),
        ("f80:128", None),
        ("v128:128:128", None),
        ("v0:128", Some("size must be a non-zero 24-bit integer")),
        ("a:0:64", None),
        ("a0:0:64", None),
        ("a1:0:64", Some("size must be zero")),
        ("a:8", None),
        (
            "a",
            Some("malformed specification, must be of the form \"a:<abi>[:<pref>]\""),
        ),
        ("a:0", None),
        ("a::8", Some("ABI alignment component cannot be empty")),
        ("a:0:0", Some("preferred alignment must be non-zero")),
        (
            "a:16:8",
            Some("preferred alignment cannot be less than the ABI alignment"),
        ),
        ("p:64:64:64", None),
        ("p:64:64", None),
        (
            "p:64",
            Some(
                "malformed specification, must be of the form \"p[<n>]:<size>:<abi>[:<pref>[:<idx>]]\"",
            ),
        ),
        (
            "p:0:64",
            Some("pointer size must be a non-zero 24-bit integer"),
        ),
        ("p:64:0", Some("ABI alignment must be non-zero")),
        (
            "p:64:64:32",
            Some("preferred alignment cannot be less than the ABI alignment"),
        ),
        ("p:64:64:64:32", None),
        (
            "p:64:64:64:128",
            Some("index size cannot be larger than the pointer size"),
        ),
        (
            "p:64:64:64:64:64",
            Some(
                "malformed specification, must be of the form \"p[<n>]:<size>:<abi>[:<pref>[:<idx>]]\"",
            ),
        ),
        ("p1:32:32", None),
        (
            "p16777216:32:32",
            Some("address space must be a 24-bit integer"),
        ),
        ("p0:64:64", None),
        ("pe1:64:64", None),
        (
            "pe:64:64",
            Some("address space 0 cannot be unstable or have external state"),
        ),
        (
            "pu:64:64",
            Some("address space 0 cannot be unstable or have external state"),
        ),
        (
            "pu0:64:64",
            Some("address space 0 cannot be unstable or have external state"),
        ),
        ("pz1:64:64", None),
        ("po1:64:64", None),
        (
            "pzo1:64:64",
            Some("only one of 'z' or 'o' may be specified"),
        ),
        (
            "pzz1:64:64",
            Some("only one of 'z' or 'o' may be specified"),
        ),
        (
            "pq1:64:64",
            Some("'q' is not a valid pointer specification flag"),
        ),
        ("p1(foo):64:64", None),
        ("p(foo):64:64", None),
        (
            "p1(foo):64:64-p2(foo):64:64",
            Some("address space name `foo` already used"),
        ),
        (
            "p1(P):64:64",
            Some("Cannot use predefined address space names P/G/A in data layout"),
        ),
        (
            "p1(A):64:64",
            Some("Cannot use predefined address space names P/G/A in data layout"),
        ),
        ("p1(ab):64:64", None),
        ("p1():64:64", Some("Expected `( address space name )`")),
        ("p1(foo:64:64", Some("Expected `( address space name )`")),
        ("p1x:64:64", Some("address space must be a 24-bit integer")),
        (
            "p-1:64:64",
            Some(
                "malformed specification, must be of the form \"p[<n>]:<size>:<abi>[:<pref>[:<idx>]]\"",
            ),
        ),
        ("p+1:64:64", Some("address space must be a 24-bit integer")),
        ("p 1:64:64", Some("address space must be a 24-bit integer")),
        (
            "p:64:64:64:0",
            Some("index size must be a non-zero 24-bit integer"),
        ),
        (
            "p:64:64:64:65:32",
            Some(
                "malformed specification, must be of the form \"p[<n>]:<size>:<abi>[:<pref>[:<idx>]]\"",
            ),
        ),
        (
            "ni",
            Some(
                "malformed specification, must be of the form \"ni:<address space>[:<address space>]...\"",
            ),
        ),
        ("ni:", Some("address space component cannot be empty")),
        ("ni:0", Some("address space 0 cannot be non-integral")),
        ("ni:1", None),
        ("ni:1:2", None),
        ("ni:1:", Some("address space component cannot be empty")),
        ("ni:x", Some("address space must be a 24-bit integer")),
        (
            "ni:16777216",
            Some("address space must be a 24-bit integer"),
        ),
        (
            "ni1",
            Some(
                "malformed specification, must be of the form \"ni:<address space>[:<address space>]...\"",
            ),
        ),
        ("ve", None),
        (
            "vex",
            Some("malformed specification, must be of the form \"v<size>:<abi>[:<pref>]\""),
        ),
        (
            "e-m:e-p270:32:32-p271:32:32-p272:64:64-i64:64-i128:128-f80:128-n8:16:32:64-S128",
            None,
        ),
        ("e-m:o-i64:64-i128:128-n32:64-S128-Fn32", None),
        ("E-m:e-p:32:32-Fi8-i64:64-v128:64:128-a:0:32-n32-S64", None),
        (
            "e-p:64:64-p1:64:64-p2:32:32-p3:32:32-p4:64:64-p5:32:32-p6:32:32-p7:160:256:256:32-p8:128:128:128:48-p9:192:256:256:32-i64:64-v16:16-v24:32-v32:32-v48:64-v96:128-v192:256-v256:256-v512:512-v1024:1024-v2048:2048-n32:64-S32-A5-G1-ni:7:8:9",
            None,
        ),
    ] {
        assert_eq!(
            validate_data_layout(layout).err().as_deref(),
            expected,
            "{layout}"
        );
        let source = format!("target datalayout = \"{layout}\"\n");
        match expected {
            None => {
                parse_module(&source).expect("a valid layout parses");
            }
            Some(message) => {
                let error = parse_module(&source).expect_err(message);
                assert_eq!(error.message, message, "{layout}");
            }
        }
    }
    // A non-ASCII specifier is named whole, where C++ prints its first byte.
    assert_eq!(
        // A gap: C++ prints the first byte only, which no String can hold.
        validate_data_layout("\u{e9}").err().as_deref(),
        Some("unknown specifier '\u{e9}'")
    );
    assert_eq!(
        validate_data_layout("F\u{e9}8").err().as_deref(),
        Some("unknown function pointer alignment type '\u{e9}'")
    );
}

/// Equal texts of an expression are parsed once. A bracket in a comment does
/// not end the text: what follows it used to be lost.
#[test]
fn a_comment_does_not_end_an_expression() {
    let source = "\
define void @f(i32 %x) !dbg !5 {
  #dbg_value(i32 %x, !8, !DIExpression(DW_OP_deref /* ) */), !9)
  #dbg_value(i32 %x, !8, !DIExpression(DW_OP_deref /* ) */, DW_OP_stack_value), !9)
  ret void, !dbg !9
}
!llvm.dbg.cu = !{!0}
!llvm.module.flags = !{!3}
!0 = distinct !DICompileUnit(language: DW_LANG_C, file: !1, emissionKind: FullDebug)
!1 = !DIFile(filename: \"a.c\", directory: \"/\")
!3 = !{i32 2, !\"Debug Info Version\", i32 3}
!5 = distinct !DISubprogram(name: \"f\", scope: !1, file: !1, type: !6, unit: !0, spFlags: DISPFlagDefinition)
!6 = !DISubroutineType(types: !{null})
!7 = !DIBasicType(name: \"int\", size: 32, encoding: DW_ATE_signed)
!8 = !DILocalVariable(name: \"x\", scope: !5, type: !7)
!9 = !DILocation(line: 1, scope: !5)
!n = !{!10, !11, !12}
!10 = !{!DIExpression(/* ) */ DW_OP_deref), !DIExpression(/* ) */ DW_OP_plus_uconst, 8)}
!11 = !{!DIExpression(/* ) */), !DIExpression(/* ) */ DW_OP_stack_value)}
!12 = !{!DIExpression(DW_OP_deref ; )
), !DIExpression(DW_OP_deref ; )
, DW_OP_stack_value)}
";
    let printed = print_module(&parse_module(source).expect("parse"));
    for part in [
        ", !DIExpression(DW_OP_deref), !",
        ", !DIExpression(DW_OP_deref, DW_OP_stack_value), !",
        "!{!DIExpression(DW_OP_deref), !DIExpression(DW_OP_plus_uconst, 8)}",
        "!{!DIExpression(), !DIExpression(DW_OP_stack_value)}",
        "!{!DIExpression(DW_OP_deref), !DIExpression(DW_OP_deref, DW_OP_stack_value)}",
    ] {
        assert!(printed.contains(part), "{part}: {printed}");
    }
}

/// Nodes are equal when what they refer to is, whichever way and in whichever
/// order that was written, at any depth. LLVM has only one of them.
#[test]
fn equal_nodes_above_merged_nodes_are_one() {
    let two_ways = "!1 = !{!DIExpression(DW_OP_deref /* a */)}\n!2 = !{!DIExpression(6)}\n";
    let numbered =
        "!1 = !{!3}\n!2 = !{!DIBasicType(name: \"a\")}\n!3 = !DIBasicType(name: \"a\")\n";
    let pointers = "\
!1 = !{!3}
!2 = !{!4}
!3 = !DIDerivedType(tag: DW_TAG_pointer_type, baseType: !5)
!4 = !DIDerivedType(tag: DW_TAG_pointer_type, baseType: !6)
!5 = !DIBasicType(name: \"a\")
!6 = !DIBasicType(name: \"a\")
";
    let mut chain = String::new();
    for (first, end) in [(1, "DW_OP_deref "), (2, "DW_OP_deref")] {
        for link in (first..first + 40).step_by(4) {
            chain += &format!(
                "!{link} = !{{!{0}}}\n!{0} = !GenericDINode(tag: 3, operands: {{!{1}}})\n",
                link + 2,
                link + 4,
            );
        }
        chain += &format!("!{} = !{{!DIExpression({end})}}\n", first + 40);
    }
    for source in [two_ways, numbered, pointers, &chain] {
        let source = format!("!n = !{{!1, !2}}\n{source}");
        let printed = print_module(&parse_module(&source).expect("parse"));
        assert!(printed.contains("!n = !{!0, !0}\n"), "{source}{printed}");
    }

    // A distinct node is another one, and so is each node of two cycles.
    for (source, roots) in [
        (
            "!1 = distinct !{!DIExpression( DW_OP_deref)}\n!2 = distinct !{!DIExpression(6)}\n",
            "!n = !{!0, !1}\n",
        ),
        (
            "!1 = !{!1, !DIExpression( DW_OP_deref)}\n!2 = !{!2, !DIExpression(6)}\n",
            "!n = !{!0, !1}\n",
        ),
    ] {
        let source = format!("!n = !{{!1, !2}}\n{source}");
        let printed = print_module(&parse_module(&source).expect("parse"));
        assert!(printed.contains(roots), "{source}{printed}");
    }
}

/// Attachments are printed by kind, those of the fixed kinds first, and the
/// nodes have the numbers of the order in which they are printed.
#[test]
fn nodes_are_numbered_as_the_attachments_are_printed() {
    let printed = roundtrip(
        r#"
@g = global i32 0, !mine !0, !type !1
define void @f(ptr %p) !other !2 !prof !3 {
  %v = load i32, ptr %p, !mine !4, !range !5, !nonsense !6, !noundef !7
  ret void
}
!0 = !{!"mine of g"}
!1 = !{i64 0, !"type of g"}
!2 = !{!"other of f"}
!3 = !{!"function_entry_count", i64 1}
!4 = !{!"mine of v"}
!5 = !{i32 0, i32 2}
!6 = !{!"nonsense of v"}
!7 = !{}
"#,
    );
    for line in [
        "@g = global i32 0, !type !0, !mine !1",
        "define void @f(ptr %p) !prof !2 !other !3 {",
        "%v = load i32, ptr %p, align 4, !range !4, !noundef !5, !mine !6, !nonsense !7",
        "!0 = !{i64 0, !\"type of g\"}",
        "!4 = !{i32 0, i32 2}",
    ] {
        assert!(printed.contains(line), "no `{line}` in\n{printed}");
    }
}

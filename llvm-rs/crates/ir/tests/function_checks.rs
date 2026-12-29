//! What a function, its attachments and the calls of some intrinsics may
//! have, with what C++ llvm-as prints. It numbers metadata nodes in the order
//! that it made them, so the numbers are left out.

use llvm_rust_ir::{parse_module, verify_module};

fn verify(source: &str) -> String {
    let module = parse_module(source).unwrap_or_else(|error| panic!("{source}: {error}"));
    let mut output = String::new();
    for error in verify_module(&module).err().unwrap_or_default() {
        for line in std::iter::once(&error.message).chain(&error.notes) {
            output.push_str(line);
            output.push('\n');
        }
    }
    let mut parts = output.split('!');
    let mut unnumbered = parts.next().unwrap_or_default().to_string();
    for part in parts {
        unnumbered.push('!');
        let rest = part.trim_start_matches(|digit: char| digit.is_ascii_digit());
        unnumbered.push_str(if rest.len() < part.len() { "_" } else { "" });
        unnumbered.push_str(rest);
    }
    unnumbered
}

#[test]
fn messages_match_cxx() {
    for (source, expected) in REJECTED {
        assert_eq!(verify(source), *expected, "{source}");
    }
}

#[test]
fn valid_functions_verify() {
    for source in ACCEPTED {
        assert_eq!(verify(source), "", "{source}");
    }
}

#[rustfmt::skip]
const REJECTED: &[(&str, &str)] = &[
    (
        "define void @f() !prof !0 {\n  ret void\n}\n!0 = !{!\"function_entry_count\"}\n",
        "!prof annotations should have no less than 2 operands\n!_ = !{!\"function_entry_count\"}\n",
    ),
    (
        "define void @f() !prof !0 {\n  ret void\n}\n!0 = !{null, i64 1}\n",
        "first operand should not be null\n!_ = !{null, i64 1}\n",
    ),
    (
        "define void @f() !prof !0 {\n  ret void\n}\n!0 = !{!\"foo\", i64 1}\n",
        "first operand should be 'function_entry_count'\n!_ = !{!\"foo\", i64 1}\n",
    ),
    (
        "define void @f() !prof !0 {\n  ret void\n}\n!0 = !{!\"function_entry_count\", null}\n",
        "second operand should not be null\n!_ = !{!\"function_entry_count\", null}\n",
    ),
    (
        "define void @f() !prof !0 {\n  ret void\n}\n!0 = !{!\"function_entry_count\", !\"a\"}\n",
        "expected integer argument to function_entry_count\n!_ = !{!\"function_entry_count\", !\"a\"}\n",
    ),
    (
        "define void @f() !prof !0 {\n  ret void\n}\n!0 = !{!\"unknown\"}\n",
        "!prof annotations should have no less than 2 operands\n!_ = !{!\"unknown\"}\n",
    ),
    (
        "define void @f() !prof !0 {\n  ret void\n}\n!0 = !{!\"unknown\", !\"a\", !\"b\"}\n",
        "'unknown' !prof should have a single additional operand\n!_ = !{!\"unknown\", !\"a\", !\"b\"}\n",
    ),
    (
        "define void @f() !prof !0 {\n  ret void\n}\n!0 = !{!\"unknown\", i32 1}\n",
        "'unknown' !prof should have an additional operand of type string\n",
    ),
    (
        "define void @f() !prof !0 {\n  ret void\n}\n!0 = !{!\"unknown\", !\"\"}\n",
        "the 'unknown' !prof operand should not be an empty string\n",
    ),
    (
        "define void @f() !kcfi_type !0 {\n  ret void\n}\n!0 = !{}\n",
        "!kcfi_type must have exactly one operand\n!_ = !{}\n",
    ),
    (
        "define void @f() !kcfi_type !0 {\n  ret void\n}\n!0 = !{null}\n",
        "!kcfi_type operand must not be null\n!_ = !{null}\n",
    ),
    (
        "define void @f() !kcfi_type !0 {\n  ret void\n}\n!0 = !{!\"a\"}\n",
        "expected a constant operand for !kcfi_type\n!_ = !{!\"a\"}\n",
    ),
    (
        "define void @f() !kcfi_type !0 {\n  ret void\n}\n!0 = !{ptr null}\n",
        "expected a constant integer operand for !kcfi_type\n!_ = !{ptr null}\n",
    ),
    (
        "define void @f() !kcfi_type !0 {\n  ret void\n}\n!0 = !{i64 1}\n",
        "expected a 32-bit integer constant operand for !kcfi_type\n!_ = !{i64 1}\n",
    ),
    (
        "define void @f() !reqd_work_group_size !0 {\n  ret void\n}\n!0 = !{i32 1}\n",
        "reqd_work_group_size must have exactly three operands\n!_ = !{i32 1}\n",
    ),
    (
        "define void @f() !reqd_work_group_size !0 {\n  ret void\n}\n!0 = !{i32 1, ptr null, i32 3}\n",
        "reqd_work_group_size operands must be integer constants\n!_ = !{i32 1, ptr null, i32 3}\n",
    ),
    (
        "define void @f() !reqd_work_group_size !0 {\n  ret void\n}\n!0 = !{i128 1, i128 18446744073709551616, i32 3}\n",
        "reqd_work_group_size operands must fit in 64 bits\n!_ = !{i128 1, i128 18446744073709551616, i32 3}\n",
    ),
    (
        "define void @f() !reqd_work_group_size !0 {\n  ret void\n}\n!0 = !{i64 4294967296, i64 4294967296, i32 3}\n",
        "reqd_work_group_size product must fit in 64 bits\n!_ = !{i64 4294967296, i64 4294967296, i32 3}\n",
    ),
    (
        "declare !prof !0 void @f()\n!0 = !{!\"function_entry_count\", i64 1}\n",
        "function declaration may not have a !prof attachment\nptr @f\n",
    ),
    (
        "declare !prof !0 void @f()\n!0 = !{!\"foo\", i64 1}\n",
        "first operand should be 'function_entry_count'\n!_ = !{!\"foo\", i64 1}\nfunction declaration may not have a !prof attachment\nptr @f\n",
    ),
    (
        "declare !kcfi_type !0 void @f()\n!0 = !{i64 1}\n",
        "expected a 32-bit integer constant operand for !kcfi_type\n!_ = !{i64 1}\n",
    ),
    (
        "define void @f() !prof !0 !prof !0 {\n  ret void\n}\n!0 = !{!\"function_entry_count\", i64 1}\n",
        "function must have a single !prof attachment\nptr @f\n!_ = !{!\"function_entry_count\", i64 1}\n",
    ),
    (
        "define void @f() !kcfi_type !0 !kcfi_type !0 {\n  ret void\n}\n!0 = !{i32 1}\n",
        "function must have a single !kcfi_type attachment\nptr @f\n!_ = !{i32 1}\n",
    ),
    (
        "define void @f() !kcfi_type !0 !prof !0 {\n  ret void\n}\n!0 = !{!\"foo\", i64 2}\n",
        "first operand should be 'function_entry_count'\n!_ = !{!\"foo\", i64 2}\n",
    ),
    (
        "declare void @g(metadata)\n",
        "Function takes metadata but isn't an intrinsic\nmetadata %0\nptr @g\n",
    ),
    (
        "declare void @g(i32, i32 %x, token)\n",
        "Function takes token but isn't an intrinsic\ntoken %1\nptr @g\n",
    ),
    (
        "declare void @g(target(\"amdgpu.stridemark\"))\n",
        "Function takes token but isn't an intrinsic\ntarget(\"amdgpu.stridemark\") %0\nptr @g\n",
    ),
    (
        "declare token @g()\n",
        "Function returns a token but isn't an intrinsic\nptr @g\n",
    ),
    (
        "declare token @g(metadata)\n",
        "Function takes metadata but isn't an intrinsic\nmetadata %0\nptr @g\n",
    ),
    (
        "define void @g(ptr %p) {\n  call void %p(metadata !{})\n  ret void\n}\n",
        "Function has metadata parameter but isn't an intrinsic\n  call void %p(metadata !_)\n",
    ),
    (
        "define void @g(ptr %p) {\n  call void %p(token none)\n  ret void\n}\n",
        "Function has token parameter but isn't an intrinsic\n  call void %p(token none)\n",
    ),
    (
        "define void @g(ptr %p) {\n  %x = call token %p()\n  ret void\n}\n",
        "Return type cannot be token for indirect call!\n",
    ),
    (
        "define void @g() {\n  %x = call token @h()\n  ret void\n}\ndeclare void @h()\n",
        "Return type cannot be token for indirect call!\n",
    ),
    (
        "define void @g(ptr %p) personality ptr null {\n  %x = invoke token %p() to label %a unwind label %b\na:\n  ret void\nb:\n  %l = landingpad { ptr, i32 } cleanup\n  ret void\n}\n",
        "Return type cannot be token for indirect call!\n",
    ),
    (
        "define void @f(float %a, double %d) {\n  %x = call float @llvm.experimental.constrained.fadd.f32(float %a, float %a, metadata !\"round.x\", metadata !\"fpexcept.strict\")\n  ret void\n}\n",
        "invalid rounding mode argument\n  %x = call float @llvm.experimental.constrained.fadd.f32(float %a, float %a, metadata !\"round.x\", metadata !\"fpexcept.strict\")\n",
    ),
    (
        "define void @f(float %a, double %d) {\n  %x = call float @llvm.experimental.constrained.fadd.f32(float %a, float %a, metadata !{}, metadata !\"fpexcept.strict\")\n  ret void\n}\n",
        "invalid rounding mode argument\n  %x = call float @llvm.experimental.constrained.fadd.f32(float %a, float %a, metadata !_, metadata !\"fpexcept.strict\")\n",
    ),
    (
        "define void @f(float %a, double %d) {\n  %x = call float @llvm.experimental.constrained.fadd.f32(float %a, float %a, metadata !\"round.x\", metadata !\"x\")\n  ret void\n}\n",
        "invalid exception behavior argument\n  %x = call float @llvm.experimental.constrained.fadd.f32(float %a, float %a, metadata !\"round.x\", metadata !\"x\")\n",
    ),
    (
        "define void @f(float %a, double %d) {\n  %x = call float @llvm.experimental.constrained.ceil.f32(float %a, metadata !\"x\")\n  ret void\n}\n",
        "invalid exception behavior argument\n  %x = call float @llvm.experimental.constrained.ceil.f32(float %a, metadata !\"x\")\n",
    ),
    (
        "define void @f(float %a, double %d) {\n  %x = call i1 @llvm.experimental.constrained.fcmp.f32(float %a, float %a, metadata !\"true\", metadata !\"fpexcept.strict\")\n  ret void\n}\n",
        "invalid predicate for constrained FP comparison intrinsic\n  %x = call i1 @llvm.experimental.constrained.fcmp.f32(float %a, float %a, metadata !\"true\", metadata !\"fpexcept.strict\")\n",
    ),
    (
        "define void @f(float %a, double %d) {\n  %x = call i1 @llvm.experimental.constrained.fcmps.f32(float %a, float %a, metadata !\"oeq\", metadata !\"x\")\n  ret void\n}\n",
        "invalid exception behavior argument\n  %x = call i1 @llvm.experimental.constrained.fcmps.f32(float %a, float %a, metadata !\"oeq\", metadata !\"x\")\n",
    ),
    (
        "define void @f(float %a, double %d) {\n  %x = call double @llvm.experimental.constrained.fptrunc.f64.f32(float %a, metadata !\"round.dynamic\", metadata !\"fpexcept.strict\")\n  ret void\n}\n",
        "Intrinsic first argument's type must be larger than result type\n  %x = call double @llvm.experimental.constrained.fptrunc.f64.f32(float %a, metadata !\"round.dynamic\", metadata !\"fpexcept.strict\")\n",
    ),
    (
        "define void @f(float %a, double %d) {\n  %x = call float @llvm.experimental.constrained.fpext.f32.f64(double %d, metadata !\"fpexcept.strict\")\n  ret void\n}\n",
        "Intrinsic first argument's type must be smaller than result type\n  %x = call float @llvm.experimental.constrained.fpext.f32.f64(double %d, metadata !\"fpexcept.strict\")\n",
    ),
    (
        "define void @f(float %a, double %d) {\n  %x = call float @llvm.fptrunc.round.f32.f64(double %d, metadata !\"round.dynamic\")\n  ret void\n}\n",
        "unsupported rounding mode argument\n  %x = call float @llvm.fptrunc.round.f32.f64(double %d, metadata !\"round.dynamic\")\n",
    ),
    (
        "define void @f(float %a, double %d) {\n  %x = call float @llvm.fptrunc.round.f32.f64(double %d, metadata !\"round.x\")\n  ret void\n}\n",
        "unsupported rounding mode argument\n  %x = call float @llvm.fptrunc.round.f32.f64(double %d, metadata !\"round.x\")\n",
    ),
    (
        "define void @f(float %a, double %d) {\n  %x = call float @llvm.fptrunc.round.f32.f64(double %d, metadata !{!\"a\"})\n  ret void\n}\n",
        "invalid value for llvm.fptrunc.round metadata operand (the operand should be a string)\n!_ = !{!\"a\"}\n",
    ),
];

#[rustfmt::skip]
const ACCEPTED: &[&str] = &[
    "declare void @llvm.foo(metadata, token)\n",
    "declare token @llvm.foo()\n",
    "declare void @g(target(\"amdgpu.stride\"))\n",
    "define void @f() !prof !0 {\n  ret void\n}\n!0 = !{!\"function_entry_count\", i64 1, i64 2}\n",
    "define void @f() !prof !0 {\n  ret void\n}\n!0 = !{!\"unknown\", !\"a\"}\n",
    "define void @f() !kcfi_type !0 {\n  ret void\n}\n!0 = !{i32 1}\n",
    "declare !kcfi_type !0 !kcfi_type !0 void @f()\n!0 = !{i32 1}\n",
    "define void @f() !reqd_work_group_size !0 {\n  ret void\n}\n!0 = !{i64 0, i64 -1, i64 -1}\n",
    "define void @g(ptr %p) {\n  %x = call i32 %p()\n  ret void\n}\n",
    "define void @f(float %a, double %d) {\n  %x = call float @llvm.experimental.constrained.fadd.f32(float %a, float %a, metadata !\"round.dynamic\", metadata !\"fpexcept.ignore\")\n  ret void\n}\n",
    "define void @f(float %a, double %d) {\n  %x = call float @llvm.experimental.constrained.fadd.f32(float %a, float %a, metadata !\"round.tonearest\", metadata !\"fpexcept.ignore\")\n  ret void\n}\n",
    "define void @f(float %a, double %d) {\n  %x = call float @llvm.experimental.constrained.fadd.f32(float %a, float %a, metadata !\"round.tonearestaway\", metadata !\"fpexcept.ignore\")\n  ret void\n}\n",
    "define void @f(float %a, double %d) {\n  %x = call float @llvm.experimental.constrained.fadd.f32(float %a, float %a, metadata !\"round.downward\", metadata !\"fpexcept.ignore\")\n  ret void\n}\n",
    "define void @f(float %a, double %d) {\n  %x = call float @llvm.experimental.constrained.fadd.f32(float %a, float %a, metadata !\"round.upward\", metadata !\"fpexcept.ignore\")\n  ret void\n}\n",
    "define void @f(float %a, double %d) {\n  %x = call float @llvm.experimental.constrained.fadd.f32(float %a, float %a, metadata !\"round.towardzero\", metadata !\"fpexcept.ignore\")\n  ret void\n}\n",
    "define void @f(float %a, double %d) {\n  %x = call i1 @llvm.experimental.constrained.fcmp.f32(float %a, float %a, metadata !\"une\", metadata !\"fpexcept.maytrap\")\n  ret void\n}\n",
    "define void @f(float %a, double %d) {\n  %x = call float @llvm.fptrunc.round.f32.f64(double %d, metadata !\"round.tonearest\")\n  ret void\n}\n",
];

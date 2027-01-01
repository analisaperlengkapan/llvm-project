//! Verifier checks of one instruction kind or call, with the messages of C++
//! llvm-as.

use llvm_rust_ir::{parse_module, verify_module};

fn messages(source: &str) -> Vec<String> {
    let module = parse_module(source).unwrap_or_else(|error| panic!("{source}: {error}"));
    verify_module(&module)
        .err()
        .unwrap_or_default()
        .into_iter()
        .map(|error| error.message)
        .collect()
}

#[test]
fn phi_nodes_cannot_have_token_type() {
    let source = r#"
define void @f() {
entry:
  %a = call target("amdgpu.stridemark") @llvm.ssa.copy(target("amdgpu.stridemark") poison)
  br label %bb

bb:
  %phi = phi target("amdgpu.stridemark") [ %a, %bb ], [ %a, %entry ]
  br label %bb
}
"#;
    assert_eq!(messages(source), ["PHI nodes cannot have token type!"]);
}

#[test]
fn resume_needs_a_personality() {
    let source = r#"
define void @f() {
entry:
  resume { ptr, i32 } undef
}
"#;
    assert_eq!(
        messages(source),
        ["ResumeInst needs to be in a function with a personality."]
    );
}

#[test]
fn non_callable_conventions_reject_calls() {
    let source = r#"
declare amdgpu_cs_chain void @callee()

define amdgpu_cs_chain void @f(ptr %p) {
entry:
  call amdgpu_cs_chain void @callee()
  call amdgpu_cs_chain void %p()
  ret void
}
"#;
    assert_eq!(
        messages(source),
        ["calling convention does not permit calls"; 2]
    );
}

#[test]
fn call_types_must_have_a_representable_alignment() {
    let source = r#"
declare void @bar(<2147483648 x float>)
declare <2147483648 x float> @baz()

define void @f(<2147483648 x float> %vec) {
entry:
  call void @bar(<2147483648 x float> %vec)
  %r = call <2147483648 x float> @baz()
  ret void
}
"#;
    assert_eq!(
        messages(source),
        [
            "Incorrect alignment of argument passed to called function!",
            "Incorrect alignment of return type to called function!",
        ]
    );
}

#[test]
fn musttail_calls_match_their_caller_and_successor() {
    let source = r#"
declare x86_stdcallcc void @cc()
declare void @params(i32)
declare void @intty(i8)
declare void @varargs(ptr, ...)
declare { i32, i32 } @retty(i32)
declare void @byval(ptr)
declare i32 @value()
declare void @abi(ptr byval(i32) align 8)

define void @bad_cc() {
  musttail call x86_stdcallcc void @cc()
  ret void
}

define void @bad_params() {
  musttail call void @params(i32 0)
  ret void
}

define void @bad_types(i32 %a) {
  musttail call void @intty(i8 0)
  ret void
}

define void @bad_varargs(ptr %a) {
  musttail call void (ptr, ...) @varargs(ptr %a)
  ret void
}

define void @bad_retty(i32 %a) {
  %r = musttail call { i32, i32 } @retty(i32 %a)
  ret void
}

define void @bad_abi(ptr byval(i32) align 4 %a) {
  musttail call void @abi(ptr byval(i32) align 8 %a)
  ret void
}

define i32 @bad_ret() {
  %v = musttail call i32 @value()
  %w = add i32 %v, 1
  ret i32 %w
}

define void @inline_asm() {
  musttail call void asm "ret", ""()
  ret void
}
"#;
    assert_eq!(
        messages(source),
        [
            "cannot guarantee tail call due to mismatched calling conv",
            "cannot guarantee tail call due to mismatched parameter counts",
            "cannot guarantee tail call due to mismatched parameter types",
            "cannot guarantee tail call due to mismatched varargs",
            "cannot guarantee tail call due to mismatched return types",
            "cannot guarantee tail call due to mismatched ABI impacting function attributes",
            "musttail call must precede a ret",
            "cannot use musttail call with inline asm",
        ]
    );
}

#[test]
fn swifttailcc_musttail_refuses_an_inreg_parameter() {
    let source = r#"
declare swifttailcc void @simple()

define swifttailcc void @inreg(ptr inreg) {
  musttail call swifttailcc void @simple()
  ret void
}
"#;
    assert_eq!(
        messages(source),
        ["inreg attribute not allowed in swifttailcc musttail caller"]
    );
}

#[test]
fn swifttailcc_musttail_accepts_other_prototypes() {
    let source = r#"
define swifttailcc void @valid_attrs(ptr sret(i64) %ret, ptr byval(i8) %byval, ptr swiftself %self, ptr swiftasync %ctx) {
  musttail call swifttailcc void @valid_attrs(ptr sret(i64) %ret, ptr byval(i8) %byval, ptr swiftself %self, ptr swiftasync %ctx)
  ret void
}

define swifttailcc void @mismatch_parms() {
  musttail call swifttailcc void @valid_attrs(ptr sret(i64) undef, ptr byval(i8) undef, ptr swiftself undef, ptr swiftasync undef)
  ret void
}
"#;
    let module = parse_module(source).unwrap_or_else(|error| panic!("{source}: {error}"));
    assert!(verify_module(&module).is_ok());
}

#[test]
fn tailcc_musttail_refuses_varargs() {
    let source = r#"
declare tailcc void @varargs(...)

define tailcc void @call_varargs(...) {
  musttail call tailcc void(...) @varargs(...)
  ret void
}
"#;
    assert!(
        messages(source)
            .iter()
            .any(|message| message == "cannot guarantee tailcc tail call for varargs function"),
        "{:?}",
        messages(source)
    );
}

#[test]
fn musttail_ignores_an_alignment_without_byval() {
    let source = r#"
declare void @callee(ptr)

define void @caller(ptr %0) {
  musttail call void @callee(ptr noundef nonnull align 8 dereferenceable(28) undef)
  ret void
}
"#;
    let module = parse_module(source).unwrap_or_else(|error| panic!("{source}: {error}"));
    assert!(verify_module(&module).is_ok());
}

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

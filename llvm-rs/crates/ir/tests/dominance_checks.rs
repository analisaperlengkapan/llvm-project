//! `Verifier::visitInstruction` self references and `verifyDominatesUse`.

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
fn non_phi_self_reference_is_rejected() {
    let source = r#"
define void @f() {
  %a = add i32 %a, 0
  ret void
}
"#;
    assert_eq!(
        messages(source),
        ["Only PHI nodes may reference their own value!"]
    );
}

#[test]
fn invoke_result_does_not_dominate_the_unwind_path() {
    let source = r#"
declare i32 @v()

define i32 @f() {
e:
  %r = invoke i32 @v() to label %c unwind label %u
c:
  ret i32 %r
u:
  ret i32 %r
}
"#;
    assert_eq!(
        messages(source),
        ["Instruction does not dominate all uses!"]
    );
}

#[test]
fn a_phi_cannot_use_a_later_phi() {
    let source = r#"
define void @f() {
entry:
  br label %next
next:
  %y = phi i32 [ 0, %entry ]
  %x = phi i32 [ %y, %entry ]
  ret void
}
"#;
    assert_eq!(
        messages(source),
        ["Instruction does not dominate all uses!"]
    );
}

#[test]
fn a_use_before_the_definition_is_rejected() {
    let source = r#"
define i32 @f(i32 %x) {
  %y = add i32 %z, 1
  %z = add i32 %x, 1
  ret i32 %y
}
"#;
    assert_eq!(
        messages(source),
        ["Instruction does not dominate all uses!"]
    );
}

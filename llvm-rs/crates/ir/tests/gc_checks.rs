//! `llvm.gcroot`, `llvm.gcwrite` and `llvm.gcread`: the checks of
//! `Verifier::visitIntrinsicCall`, with the messages of C++ llvm-as.

use llvm_rust_ir::{parse_module, verify_module};

fn parse(source: &str) -> llvm_rust_ir::Module {
    parse_module(source).unwrap_or_else(|error| panic!("{source}: {error}"))
}

fn messages(source: &str) -> Vec<String> {
    let module = parse(source);
    verify_module(&module)
        .err()
        .unwrap_or_default()
        .into_iter()
        .map(|error| error.message)
        .collect()
}

#[test]
fn gcroot_requires_an_alloca() {
    let source = r#"
declare void @llvm.gcroot(ptr, ptr)

define void @f() gc "test" {
  call void @llvm.gcroot(ptr null, ptr null)
  ret void
}
"#;
    assert_eq!(
        messages(source),
        ["llvm.gcroot parameter #1 must be an alloca."]
    );
}

#[test]
fn gcroot_requires_a_constant_root() {
    let source = r#"
declare void @llvm.gcroot(ptr, ptr)

define void @f(ptr %root) gc "test" {
  %slot = alloca ptr
  call void @llvm.gcroot(ptr %slot, ptr %root)
  ret void
}
"#;
    assert_eq!(
        messages(source),
        ["llvm.gcroot parameter #2 must be a constant."]
    );
}

#[test]
fn gcroot_non_pointer_alloca_needs_a_non_null_root() {
    let source = r#"
declare void @llvm.gcroot(ptr, ptr)

define void @f() gc "test" {
  %slot = alloca i32
  call void @llvm.gcroot(ptr %slot, ptr null)
  ret void
}
"#;
    assert_eq!(
        messages(source),
        ["llvm.gcroot parameter #1 must either be a pointer alloca, \
          or argument #2 must be a non-null constant."]
    );
}

#[test]
fn gcroot_accepts_a_cast_alloca_and_a_non_null_root() {
    let source = r#"
declare void @llvm.gcroot(ptr, ptr)

define void @f() gc "test" {
  %slot = alloca ptr
  %cast = bitcast ptr %slot to ptr
  call void @llvm.gcroot(ptr %cast, ptr null)
  %other = alloca i32
  call void @llvm.gcroot(ptr %other, ptr inttoptr (i64 1 to ptr))
  ret void
}
"#;
    assert!(verify_module(&parse(source)).is_ok());
}

#[test]
fn gc_intrinsics_require_a_gc_function() {
    let source = r#"
declare void @llvm.gcroot(ptr, ptr)
declare void @llvm.gcwrite(ptr, ptr, ptr)
declare ptr @llvm.gcread(ptr, ptr)

define void @f(ptr %value) {
  %slot = alloca ptr
  call void @llvm.gcroot(ptr %slot, ptr null)
  call void @llvm.gcwrite(ptr %value, ptr %slot, ptr null)
  %read = call ptr @llvm.gcread(ptr %slot, ptr null)
  ret void
}
"#;
    assert_eq!(
        messages(source),
        [
            "Enclosing function does not use GC.",
            "Enclosing function does not use GC.",
            "Enclosing function does not use GC.",
        ]
    );
}

#[test]
fn gc_intrinsics_accept_a_gc_function() {
    let source = r#"
declare void @llvm.gcwrite(ptr, ptr, ptr)
declare ptr @llvm.gcread(ptr, ptr)

define void @f(ptr %slot, ptr %value) gc "test" {
  call void @llvm.gcwrite(ptr %value, ptr %slot, ptr null)
  %read = call ptr @llvm.gcread(ptr %slot, ptr null)
  ret void
}
"#;
    assert!(verify_module(&parse(source)).is_ok());
}

#[test]
fn gc_relocate_accepts_an_invoke_statepoint_token() {
    let source = r#"
declare void @func()
declare ptr @fake_personality_function()

define i1 @test(ptr addrspace(1) %p) gc "statepoint-example" personality ptr @fake_personality_function {
entry:
  %token = invoke token (i64, i32, ptr, i32, i32, ...) @llvm.experimental.gc.statepoint.p0(i64 0, i32 0, ptr elementtype(void ()) @func, i32 0, i32 0, i32 0, i32 0) ["gc-live"(ptr addrspace(1) %p)] to label %normal unwind label %unwind
normal:
  %pnew = call ptr addrspace(1) @llvm.experimental.gc.relocate.p1(token %token, i32 0, i32 0)
  %cmp = icmp eq ptr addrspace(1) %pnew, null
  ret i1 %cmp
unwind:
  %lpad = landingpad { ptr, i32 }
          cleanup
  resume { ptr, i32 } %lpad
}
"#;
    assert!(verify_module(&parse(source)).is_ok());
}

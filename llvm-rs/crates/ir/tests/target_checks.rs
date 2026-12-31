//! Target-specific verifier rules ported from `VerifierAMDGPU.cpp`.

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
fn amdgpu_allocas_and_globals_use_its_address_spaces() {
    let source = r#"
target triple = "amdgpu7.00-amd-amdhsa"

@g = addrspace(13) global i32 0

define void @f(i32 %n) {
entry:
  %bad = alloca i32
  %static = alloca i32, addrspace(13)
  %dynamic = alloca i32, i32 %n, addrspace(13)
  ret void
}
"#;
    assert_eq!(
        messages(source),
        [
            "alloca on amdgpu must be in addrspace(5) or addrspace(13)",
            "dynamic alloca on amdgpu must be in addrspace(5)",
            "global variable on amdgpu must not be in addrspace(13)",
        ]
    );
}

#[test]
fn amdgpu_rules_need_an_amdgpu_triple() {
    let source = r#"
target triple = "x86_64-unknown-linux-gnu"

@g = addrspace(13) global i32 0

define void @f(i32 %n) {
entry:
  %bad = alloca i32
  %dynamic = alloca i32, i32 %n, addrspace(13)
  ret void
}
"#;
    assert_eq!(messages(source), Vec::<String>::new());
}

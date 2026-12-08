use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn temp_path(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("llvm-rust-{name}-{}", std::process::id()))
}

#[test]
fn unsized_target_extension_alloca_is_rejected() {
    let input = temp_path("spirv-literal.ll");
    let output = temp_path("spirv-literal.bc");
    fs::write(
        &input,
        "define void @f() {\nentry:\n  %p = alloca target(\"spirv.Literal\"), align 8\n  ret void\n}\n",
    )
    .expect("write input");

    let result = Command::new(env!("CARGO_BIN_EXE_llvm-as-rust"))
        .arg(&input)
        .arg("-o")
        .arg(&output)
        .output()
        .expect("run llvm-as-rust");
    assert!(
        !result.status.success(),
        "target extension layout must reject spirv.Literal"
    );

    let _ = fs::remove_file(input);
    let _ = fs::remove_file(output);
}

#[test]
fn atomic_target_extension_operands_are_rejected() {
    let input = temp_path("atomic-image.ll");
    let output = temp_path("atomic-image.bc");
    fs::write(
        &input,
        "define void @f(ptr %p) {\nentry:\n  %v = load target(\"spirv.Image\", void, 1, 0, 0, 0, 0, 0, 0), ptr %p, align 8\n  %a = load atomic target(\"spirv.Image\", void, 1, 0, 0, 0, 0, 0, 0), ptr %p monotonic, align 8\n  ret void\n}\n",
    )
    .expect("write input");
    let result = Command::new(env!("CARGO_BIN_EXE_llvm-as-rust"))
        .arg(&input)
        .arg("-o")
        .arg(&output)
        .output()
        .expect("run llvm-as-rust");
    assert!(!result.status.success());
    assert!(
        String::from_utf8_lossy(&result.stderr).contains("atomic load operand"),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let _ = fs::remove_file(input);
    let _ = fs::remove_file(output);
}

use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn temp_path(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("llvm-rust-{name}-{}", std::process::id()))
}

#[test]
fn llvm19_mode_selects_target_extension_layout_before_parsing() {
    let input = temp_path("spirv-literal.ll");
    let llvm19_output = temp_path("spirv-literal-19.bc");
    let default_output = temp_path("spirv-literal-default.bc");
    fs::write(
        &input,
        "define void @f() {\nentry:\n  %p = alloca target(\"spirv.Literal\"), align 8\n  ret void\n}\n",
    )
    .expect("write input");

    let llvm19 = Command::new(env!("CARGO_BIN_EXE_llvm-as-rust"))
        .arg("--llvm19")
        .arg(&input)
        .arg("-o")
        .arg(&llvm19_output)
        .output()
        .expect("run llvm-as-rust --llvm19");
    assert!(
        llvm19.status.success(),
        "{}",
        String::from_utf8_lossy(&llvm19.stderr)
    );

    let default = Command::new(env!("CARGO_BIN_EXE_llvm-as-rust"))
        .arg(&input)
        .arg("-o")
        .arg(&default_output)
        .output()
        .expect("run llvm-as-rust");
    assert!(
        !default.status.success(),
        "default layout policy must reject spirv.Literal"
    );

    let _ = fs::remove_file(input);
    let _ = fs::remove_file(llvm19_output);
    let _ = fs::remove_file(default_output);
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

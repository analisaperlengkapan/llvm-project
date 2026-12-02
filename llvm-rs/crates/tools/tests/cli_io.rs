#![cfg(unix)]

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

fn temp_path(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "llvm-rust-cli-{}-{:?}-{name}",
        std::process::id(),
        std::thread::current().id()
    ))
}

fn run_with_stdin(program: &str, args: &[&str], input: &[u8]) -> std::process::Output {
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn tool");
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(input)
        .expect("write stdin");
    child.wait_with_output().expect("wait for tool")
}

#[test]
fn assembles_piped_stdin_pathname() {
    let output_path = temp_path("stdin.bc");
    let source = b"define i32 @f() {\nentry:\n  ret i32 7\n}\n";
    let output = run_with_stdin(
        env!("CARGO_BIN_EXE_llvm-as-rust"),
        &["/dev/stdin", "-o", output_path.to_str().unwrap()],
        source,
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let bytes = std::fs::read(&output_path).expect("read bitcode");
    assert!(bytes.starts_with(b"BC\xc0\xde"));
    std::fs::remove_file(output_path).unwrap();
}

#[test]
fn disassembles_piped_bitcode_pathname() {
    let input_path = temp_path("stdin.ll");
    let output_path = temp_path("stdin.out.ll");
    let source = b"define i32 @f() {\nentry:\n  ret i32 7\n}\n";
    std::fs::write(&input_path, source).unwrap();
    let assembled = Command::new(env!("CARGO_BIN_EXE_llvm-as-rust"))
        .arg(&input_path)
        .arg("-o")
        .arg(&output_path)
        .output()
        .expect("assemble");
    assert!(
        assembled.status.success(),
        "{}",
        String::from_utf8_lossy(&assembled.stderr)
    );
    let bitcode = std::fs::read(&output_path).unwrap();
    let output = run_with_stdin(
        env!("CARGO_BIN_EXE_llvm-dis-rust"),
        &["/dev/stdin", "-o", output_path.to_str().unwrap()],
        &bitcode,
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = std::fs::read_to_string(&output_path).unwrap();
    assert!(text.contains("define i32 @f()"), "{text}");
    std::fs::remove_file(input_path).unwrap();
    std::fs::remove_file(output_path).unwrap();
}

#[test]
fn output_dev_stdout_redirected_to_regular_file() {
    let input_path = temp_path("dev-stdout.ll");
    let output_path = temp_path("dev-stdout.bc");
    std::fs::write(&input_path, b"define i32 @f() {\nentry:\n  ret i32 7\n}\n").unwrap();
    let stdout = std::fs::File::create(&output_path).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_llvm-as-rust"))
        .arg(&input_path)
        .arg("-o")
        .arg("/dev/stdout")
        .stdout(Stdio::from(stdout))
        .output()
        .expect("assemble through /dev/stdout");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let bytes = std::fs::read(&output_path).expect("read redirected output");
    assert!(bytes.starts_with(b"BC\xc0\xde"));
    std::fs::remove_file(input_path).unwrap();
    std::fs::remove_file(output_path).unwrap();
}

#[test]
fn large_output_to_pipe_stdout_does_not_seek() {
    let input_path = temp_path("large.ll");
    let mut source = String::new();
    for index in 0..32000 {
        source.push_str(&format!(
            "define i32 @f{index}(i32 %x) {{\nentry:\n  %y = add i32 %x, {index}\n  ret i32 %y\n}}\n"
        ));
    }
    assert!(source.len() >= 2 * 1024 * 1024);
    std::fs::write(&input_path, source).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_llvm-as-rust"))
        .arg(&input_path)
        .arg("-o")
        .arg("/dev/stdout")
        .output()
        .expect("assemble to pipe");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stdout.starts_with(b"BC\xc0\xde"));
    assert!(output.stdout.len() > 256 * 1024);
    std::fs::remove_file(input_path).unwrap();
}

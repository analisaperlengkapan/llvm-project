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
fn assembles_unused_malformed_debug_expression() {
    let input_path = temp_path("unused-expression.ll");
    let bitcode_path = temp_path("unused-expression.bc");
    let output_path = temp_path("unused-expression.out.ll");
    let source = br#"define void @f() !dbg !4 {
entry:
  ret void
}
!llvm.dbg.cu = !{!0}
!llvm.module.flags = !{!3}
!0 = distinct !DICompileUnit(language: DW_LANG_C99, file: !1, retainedTypes: !{!5})
!1 = !DIFile(filename: "a.c", directory: "/")
!3 = !{i32 2, !"Debug Info Version", i32 3}
!4 = distinct !DISubprogram(name: "f", scope: !1, file: !1, type: !6, spFlags: DISPFlagDefinition, unit: !0)
!5 = !DISubprogram(name: "decl", scope: !1, file: !1, type: !6, spFlags: 0)
!6 = !DISubroutineType(types: !7)
!7 = !{}
!8 = !DIExpression(DW_OP_plus_uconst)
"#;
    std::fs::write(&input_path, source).unwrap();
    let assembled = Command::new(env!("CARGO_BIN_EXE_llvm-as-rust"))
        .arg(&input_path)
        .arg("-o")
        .arg(&bitcode_path)
        .output()
        .expect("assemble unused expression");
    assert!(
        assembled.status.success(),
        "{}",
        String::from_utf8_lossy(&assembled.stderr)
    );
    let disassembled = Command::new(env!("CARGO_BIN_EXE_llvm-dis-rust"))
        .arg(&bitcode_path)
        .arg("-o")
        .arg(&output_path)
        .output()
        .expect("disassemble unused expression");
    assert!(
        disassembled.status.success(),
        "{}",
        String::from_utf8_lossy(&disassembled.stderr)
    );
    let text = std::fs::read_to_string(&output_path).unwrap();
    assert!(text.contains("!llvm.dbg.cu"), "{text}");
    assert!(text.contains("define void @f() !dbg !"), "{text}");
    assert!(!text.contains("DW_OP_plus_uconst"), "{text}");
    std::fs::remove_file(input_path).unwrap();
    std::fs::remove_file(bitcode_path).unwrap();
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

#[test]
fn stdin_assembly_records_stdin_as_source_filename() {
    // C++ names a stdin module `<stdin>` and writes that source file name,
    // so a later disassembly from disk does not substitute the .bc path.
    let output_path = temp_path("named-stdin.bc");
    let output = run_with_stdin(
        env!("CARGO_BIN_EXE_llvm-as-rust"),
        &["-", "-o", output_path.to_str().unwrap()],
        b"define internal void @helper() {\n  ret void\n}\n",
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let disassembled = Command::new(env!("CARGO_BIN_EXE_llvm-dis-rust"))
        .arg(&output_path)
        .args(["-o", "-"])
        .output()
        .expect("run llvm-dis-rust");
    let text = String::from_utf8_lossy(&disassembled.stdout);
    assert!(text.contains("source_filename = \"<stdin>\""), "{text}");
    std::fs::remove_file(output_path).unwrap();
}

#[test]
fn disassembles_several_inputs_to_default_names() {
    let mut bitcode = Vec::new();
    for name in ["first", "second"] {
        let input = temp_path(&format!("{name}.ll"));
        std::fs::write(
            &input,
            format!("define void @{name}() {{\n  ret void\n}}\n"),
        )
        .unwrap();
        let status = Command::new(env!("CARGO_BIN_EXE_llvm-as-rust"))
            .arg(&input)
            .status()
            .expect("run llvm-as-rust");
        assert!(status.success());
        std::fs::remove_file(&input).unwrap();
        // No -o: llvm-as writes <input minus .ll>.bc.
        bitcode.push((name, input.with_extension("bc")));
    }
    let rejected = Command::new(env!("CARGO_BIN_EXE_llvm-dis-rust"))
        .args([&bitcode[0].1, &bitcode[1].1])
        .args(["-o", "-"])
        .output()
        .expect("run llvm-dis-rust");
    assert!(!rejected.status.success());
    assert_eq!(
        String::from_utf8_lossy(&rejected.stderr),
        "error: output file name cannot be set for multiple input files\n"
    );
    let status = Command::new(env!("CARGO_BIN_EXE_llvm-dis-rust"))
        .args([&bitcode[0].1, &bitcode[1].1])
        .status()
        .expect("run llvm-dis-rust");
    assert!(status.success());
    for (name, path) in bitcode {
        // No -o: llvm-dis writes <input minus .bc>.ll next to each input.
        let text_path = path.with_extension("ll");
        let text = std::fs::read_to_string(&text_path).expect("read default output");
        assert!(text.contains(&format!("define void @{name}()")), "{text}");
        std::fs::remove_file(text_path).unwrap();
        std::fs::remove_file(path).unwrap();
    }
}

#[test]
fn dump_assembly_starts_with_the_module_id() {
    // llvm-as -d prints the module as AssemblyWriter does, starting with
    // `; ModuleID = '<buffer name>'`.
    let input_path = temp_path("dump-module-id.ll");
    std::fs::write(&input_path, "@g = global i32 1\n").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_llvm-as-rust"))
        .arg("-d")
        .arg(&input_path)
        .args(["-o", "/dev/null"])
        .output()
        .expect("run llvm-as-rust");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    let expected = format!(
        "Here's the assembly:\n; ModuleID = '{}'\nsource_filename = ",
        input_path.display()
    );
    assert!(stderr.starts_with(&expected), "{stderr}");
    let piped = run_with_stdin(
        env!("CARGO_BIN_EXE_llvm-as-rust"),
        &["-d", "-", "-o", "/dev/null"],
        b"@g = global i32 1\n",
    );
    let stderr = String::from_utf8_lossy(&piped.stderr);
    assert!(
        stderr.starts_with("Here's the assembly:\n; ModuleID = '<stdin>'\n"),
        "{stderr}"
    );
    std::fs::remove_file(input_path).unwrap();
}

#[test]
fn a_function_without_a_summary_ends_the_assembler() {
    // reportFatalUsageError in ModuleBitcodeWriterBase::writePerModuleGlobalValueSummary.
    let source = b"define void @f() {\n  ret void\n}\n^0 = gv: (name: \"f\")\n";
    let output = run_with_stdin(
        env!("CARGO_BIN_EXE_llvm-as-rust"),
        &["-", "-o", "-"],
        source,
    );
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "LLVM ERROR: expected function definition f to have an associated value info.\n"
    );
}

#[test]
fn a_fatal_error_leaves_no_output_of_an_earlier_run() {
    let directory = std::env::temp_dir().join(format!("llvm-as-fatal-{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let output_path = directory.join("out.bc");
    std::fs::write(&output_path, b"old").unwrap();
    let path = output_path.to_str().unwrap();
    let source = b"define void @f() {\n  ret void\n}\n^0 = gv: (name: \"f\")\n";
    let output = run_with_stdin(
        env!("CARGO_BIN_EXE_llvm-as-rust"),
        &["-", "-o", path],
        source,
    );
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(std::fs::read_dir(&directory).unwrap().count(), 0);
    std::fs::remove_dir(&directory).unwrap();
}

/// divergence D-0053: an error, and no output of this or an earlier run.
#[test]
fn a_text_without_end_is_not_written() {
    let directory = std::env::temp_dir().join(format!("llvm-dis-large-{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    // Each type has the one before it twice.
    let mut source = format!("%t0 = type target(\"{}\")\n", "a".repeat(40_000));
    for index in 1..60 {
        let last = index - 1;
        source.push_str(&format!(
            "%t{index} = type target(\"t\", %t{last}, %t{last})\n"
        ));
    }
    source.push_str("@g = external global %t59\n");
    let bitcode = directory.join("in.bc");
    let assembled = run_with_stdin(
        env!("CARGO_BIN_EXE_llvm-as-rust"),
        &["-", "-o", bitcode.to_str().unwrap()],
        source.as_bytes(),
    );
    assert!(assembled.status.success());
    let output_path = directory.join("out.ll");
    std::fs::write(&output_path, b"old").unwrap();
    let program = env!("CARGO_BIN_EXE_llvm-dis-rust");
    let output = Command::new(program)
        .args([&bitcode, std::path::Path::new("-o"), &output_path])
        .output()
        .expect("run llvm-dis");
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        format!("{program}: error: the text of the module is too large\n")
    );
    // Standard output is not a file of that name.
    let dash = directory.join("-");
    std::fs::write(&dash, b"old").unwrap();
    let output = Command::new(program)
        .current_dir(&directory)
        .args(["in.bc", "-o", "-"])
        .output()
        .expect("run llvm-dis");
    assert_eq!(output.status.code(), Some(1));
    std::fs::remove_file(&dash).expect("the file is still there");
    std::fs::remove_file(&bitcode).unwrap();
    // Nothing else is left.
    std::fs::remove_dir(&directory).unwrap();
}

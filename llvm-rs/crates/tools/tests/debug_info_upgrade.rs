//! llvm-as runs `UpgradeDebugInfo` after parsing, as LLParser does: the
//! expected texts are C++ llvm-as's.

use std::io::Write;
use std::process::{Command, Output, Stdio};

fn llvm_as(source: &str, args: &[&str]) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_llvm-as-rust"))
        .args(args)
        .arg("-disable-output")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run llvm-as-rust");
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(source.as_bytes())
        .expect("write stdin");
    child.wait_with_output().expect("wait for llvm-as-rust")
}

/// A function with a subprogram and a location; `flags` names the module
/// flags, if any, and `file` is the file node.
fn module(flags: &str, file: &str) -> String {
    format!(
        "define void @f() !dbg !4 {{\nentry:\n  ret void, !dbg !6\n}}\n\n\
         !llvm.dbg.cu = !{{!0}}\n{flags}\n\
         !0 = distinct !DICompileUnit(language: DW_LANG_C99, file: !1, emissionKind: FullDebug)\n\
         !1 = {file}\n\
         !3 = !{{i32 2, !\"Debug Info Version\", i32 3}}\n\
         !4 = distinct !DISubprogram(name: \"f\", scope: !1, file: !1, line: 1, type: !5, \
         spFlags: DISPFlagDefinition, unit: !0)\n\
         !5 = !DISubroutineType(types: !{{null}})\n\
         !6 = !DILocation(line: 2, scope: !4)\n"
    )
}

const BAD_CHECKSUM: &str =
    "!DIFile(filename: \"a.c\", directory: \"/\", checksumkind: CSK_MD5, checksum: \"2222\")";

#[test]
fn invalid_debug_info_is_reported_and_stripped() {
    let output = llvm_as(&module("!llvm.module.flags = !{!3}", BAD_CHECKSUM), &[]);
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "invalid checksum length\n\
         !1 = !DIFile(filename: \"a.c\", directory: \"/\", checksumkind: CSK_MD5, checksum: \"2222\")\n\
         warning: ignoring invalid debug info in <stdin>\n"
    );
}

#[test]
fn debug_info_without_a_version_is_stripped_with_a_warning() {
    let file = "!DIFile(filename: \"a.c\", directory: \"/\")";
    let output = llvm_as(&module("", file), &[]);
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "warning: ignoring debug info with an invalid version (0) in <stdin>\n"
    );
}

#[test]
fn disable_verify_keeps_debug_info_unchecked() {
    let output = llvm_as(
        &module("!llvm.module.flags = !{!3}", BAD_CHECKSUM),
        &["-disable-verify"],
    );
    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn a_broken_module_with_debug_info_aborts() {
    // A check other than a debug-info one fails while `UpgradeDebugInfo`
    // verifies the module: C++ calls `report_fatal_error`, which aborts.
    let source = module(
        "!llvm.module.flags = !{!3}",
        "!DIFile(filename: \"a.c\", directory: \"/\")",
    )
    .replace(
        "define void @f()",
        "declare void @g(i32)\n\ndefine void @f(i32 %x)",
    )
    .replace(
        "  ret void, !dbg !6",
        "  call void @g(i32 immarg %x), !dbg !6\n  ret void, !dbg !6",
    );
    let output = llvm_as(&source, &[]);
    assert!(!output.status.success());
    assert_eq!(output.status.code(), None, "aborts on a signal");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.ends_with("LLVM ERROR: Broken module found, compilation aborted!\n"),
        "{stderr}"
    );
}

#[test]
fn a_legacy_call_without_a_location_is_rejected_by_the_writer() {
    // divergence D-0018: with -disable-verify nothing strips the record the
    // call becomes, and C++'s bitcode writer fails an assertion on it.
    let source = "define void @f(i32 %a) {\n  call void @llvm.dbg.value(metadata i32 %a, \
                  metadata !0, metadata !DIExpression())\n  ret void\n}\n\
                  declare void @llvm.dbg.value(metadata, metadata, metadata)\n\
                  !0 = !{}\n";
    let mut child = Command::new(env!("CARGO_BIN_EXE_llvm-as-rust"))
        .args(["-disable-verify", "-o", "/dev/null"])
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run llvm-as-rust");
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(source.as_bytes())
        .expect("write stdin");
    let output = child.wait_with_output().expect("wait for llvm-as-rust");
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "debug record is missing its location\n"
    );
}

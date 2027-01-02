//! The `!tbaa` and `!tbaa.struct` of bitcode, as C++ llvm-dis prints them.

use llvm_rust_bitcode::{read_bitcode, write_bitcode};
use llvm_rust_ir::{parse_module, print_module};

const TYPES: &str = "!0 = !{!1, !1, i64 0}
!1 = !{!\"int\", !2, i64 0}
!2 = !{!\"root\"}
!3 = !{i64 0, i64 4, !1}
!4 = !{i64 4, i64 4, !0, i64 0, i64 4, !0}
!5 = !{!1, !1, i64 4}
!6 = !{i32 1}
";

/// The stores of a function with these attachments, and the nodes, after a
/// round trip through bitcode.
fn read(attachments: &[&str]) -> String {
    let mut source = String::from("define void @f(ptr %p) {\n");
    for attachment in attachments {
        source += &format!("  store i32 0, ptr %p, align 4, {attachment}\n");
    }
    source += "  ret void\n}\n";
    source += TYPES;
    let mut module = parse_module(&source).expect("parse");
    let module = read_bitcode(&write_bitcode(&mut module).expect("write")).expect("read");
    let printed = print_module(&module);
    let lines = printed
        .lines()
        .filter(|line| line.contains("store") || line.starts_with('!'));
    lines
        .map(|line| format!("{}\n", line.trim_start()))
        .collect()
}

#[test]
fn old_tags_get_a_struct_path() {
    assert_eq!(
        read(&["!tbaa !1", "!tbaa.struct !3"]),
        "store i32 0, ptr %p, align 4, !tbaa !0
store i32 0, ptr %p, align 4, !tbaa.struct !3
!0 = !{!1, !1, i64 0, i64 0}
!1 = !{!\"int\", !2}
!2 = !{!\"root\"}
!3 = !{i64 0, i64 4, !0}
"
    );
}

#[test]
fn a_struct_with_decreasing_offsets_is_dropped() {
    assert_eq!(
        read(&["!tbaa !0", "!tbaa.struct !4"]),
        "store i32 0, ptr %p, align 4, !tbaa !0
store i32 0, ptr %p, align 4
!0 = !{!1, !1, i64 0}
!1 = !{!\"int\", !2, i64 0}
!2 = !{!\"root\"}
"
    );
}

#[test]
fn one_invalid_tag_drops_them_all() {
    assert_eq!(
        read(&["!tbaa !0", "!tbaa !5, !nontemporal !6"]),
        "store i32 0, ptr %p, align 4
store i32 0, ptr %p, align 4, !nontemporal !0
!0 = !{i32 1}
"
    );
}

//! Which metadata nodes are one, against what C++ LLVM prints.

use llvm_rust_ir::{parse_module, print_module};

/// The text without the lines before the metadata.
fn metadata(source: &str) -> String {
    let module = parse_module(source).expect(source);
    let text = print_module(&module);
    let start = text.find('!').unwrap_or(text.len());
    text[start..].to_owned()
}

/// Checks the text of `source` against that of C++ llvm-as and llvm-dis, and
/// that it stays as it is when it is read again.
#[track_caller]
fn check(source: &str, expected: &str) {
    let text = metadata(source);
    assert_eq!(text, expected);
    assert_eq!(metadata(&text), text);
}

#[test]
fn equal_nodes_in_and_above_cycles_are_one() {
    check(
        include_str!("../../../tests/corpus/metadata_equal_in_cycles.ll"),
        r#"!same = !{!0, !1, !0, !1, !2, !2}
!self = !{!3, !4, !5, !6, !4}
!generic = !{!7, !8, !8, !9}
!twice = !{!10, !10, !13, !13}
!apart = !{!14, !15, !16, !17}

!0 = !{!1, !DIExpression(DW_OP_deref)}
!1 = !{!0}
!2 = !{!1, !0}
!3 = distinct !{!3}
!4 = !{!3}
!5 = distinct !{!5}
!6 = !{!5, !4}
!7 = distinct !GenericDINode(tag: DW_TAG_member, operands: {!7})
!8 = !GenericDINode(tag: DW_TAG_member, operands: {!7})
!9 = distinct !GenericDINode(tag: DW_TAG_member, operands: {!8, !8, !9})
!10 = !GenericDINode(tag: DW_TAG_member, operands: {!11})
!11 = !{!12}
!12 = !DISubrange(count: 5)
!13 = !{!10, null, !12}
!14 = !{!15}
!15 = !{!14}
!16 = !{!17}
!17 = !{!16}
"#,
    );
}

#[test]
fn members_of_an_identified_type_are_one_by_name() {
    check(
        include_str!("../../../tests/corpus/debug_equal_members.ll"),
        r#"!llvm.module.flags = !{!0}
!n = !{!1, !3, !3, !5, !6, !8, !9, !10, !12}
!f = !{!13, !13, !16, !18, !19, !20}
!p = !{!21, !21, !22}

!0 = !{i32 2, !"Debug Info Version", i32 3}
!1 = !DICompositeType(tag: DW_TAG_structure_type, name: "S", file: !2, line: 1, identifier: "_ZTS1S")
!2 = !DIFile(filename: "a.h", directory: "")
!3 = !DIDerivedType(tag: DW_TAG_member, name: "m", scope: !1, file: !2, line: 2, baseType: !4, size: 32)
!4 = !DIBasicType(name: "int", size: 32, encoding: DW_ATE_signed)
!5 = !DIDerivedType(tag: DW_TAG_member, scope: !1, file: !2, line: 2, baseType: !4, size: 32)
!6 = !DIDerivedType(tag: DW_TAG_member, scope: !1, file: !7, line: 3, baseType: !4, size: 32)
!7 = !DIFile(filename: "b.h", directory: "")
!8 = !DIDerivedType(tag: DW_TAG_typedef, name: "m", scope: !1, file: !2, line: 2, baseType: !4)
!9 = !DIDerivedType(tag: DW_TAG_typedef, name: "m", scope: !1, file: !7, line: 3, baseType: !4)
!10 = !DIDerivedType(tag: DW_TAG_member, name: "m", scope: !11, file: !2, line: 2, baseType: !4, size: 32)
!11 = !DICompositeType(tag: DW_TAG_structure_type, name: "T", file: !2, line: 1)
!12 = !DIDerivedType(tag: DW_TAG_member, name: "m", scope: !11, file: !7, line: 3, baseType: !4, size: 32)
!13 = !DISubprogram(name: "f", linkageName: "_ZN1S1fEv", scope: !1, file: !2, line: 4, type: !14, flags: DIFlagPrototyped, spFlags: 0)
!14 = !DISubroutineType(types: !15)
!15 = !{null}
!16 = !DISubprogram(name: "f", linkageName: "_ZN1S1fEv", scope: !1, file: !2, line: 4, type: !14, spFlags: 0, templateParams: !17)
!17 = !{}
!18 = !DISubprogram(name: "f", scope: !1, file: !2, line: 4, type: !14, spFlags: 0)
!19 = !DISubprogram(name: "f", scope: !1, file: !7, line: 5, type: !14, spFlags: 0)
!20 = !DISubprogram(name: "f", linkageName: "_ZN1S1fEv", scope: !11, file: !2, line: 4, type: !14, spFlags: 0)
!21 = !DIFixedPointType(name: "x", size: 32, encoding: DW_ATE_signed_fixed, kind: Binary, factor: -4)
!22 = !DIFixedPointType(name: "x", size: 32, encoding: DW_ATE_signed_fixed, kind: Binary, factor: -5)
"#,
    );
}

/// Of two members of one name, the one stays that knew its type first.
#[test]
fn the_member_that_was_complete_first_stays() {
    // A node in a tuple is there before the tuple.
    let in_a_tuple = r#"!0 = !{!DIDerivedType(tag: DW_TAG_member, name: "m", scope: !3, baseType: !5)}
!2 = !DIDerivedType(tag: DW_TAG_member, name: "m", scope: !3, baseType: !6)
!3 = !DICompositeType(tag: DW_TAG_structure_type, identifier: "S")
!5 = !DIBasicType(name: "five")
!6 = !DIBasicType(name: "six")
"#;
    check(
        &format!("!n = !{{!0, !2, !3}}\n{in_a_tuple}"),
        r#"!n = !{!0, !1, !2}

!0 = !{!1}
!1 = !DIDerivedType(tag: DW_TAG_member, name: "m", scope: !2, baseType: !3)
!2 = !DICompositeType(tag: DW_TAG_structure_type, identifier: "S")
!3 = !DIBasicType(name: "five")
"#,
    );
    check(
        &format!("!n = !{{!2, !0, !3}}\n{in_a_tuple}"),
        r#"!n = !{!0, !3, !1}

!0 = !DIDerivedType(tag: DW_TAG_member, name: "m", scope: !1, baseType: !2)
!1 = !DICompositeType(tag: DW_TAG_structure_type, identifier: "S")
!2 = !DIBasicType(name: "five")
!3 = !{!0}
"#,
    );
    // `!3` is first, but `!5` becomes `!1` only after `!4` is there.
    check(
        r#"!n = !{!1, !3, !4, !5}
!3 = !DIDerivedType(tag: DW_TAG_member, name: "m", scope: !5, baseType: !6)
!1 = !DICompositeType(tag: DW_TAG_structure_type, identifier: "S")
!4 = !DIDerivedType(tag: DW_TAG_member, name: "m", scope: !1, baseType: !7)
!5 = !DICompositeType(tag: DW_TAG_structure_type, identifier: "S")
!6 = !DIBasicType(name: "first")
!7 = !DIBasicType(name: "second")
"#,
        r#"!n = !{!0, !1, !1, !0}

!0 = !DICompositeType(tag: DW_TAG_structure_type, identifier: "S")
!1 = !DIDerivedType(tag: DW_TAG_member, name: "m", scope: !0, baseType: !2)
!2 = !DIBasicType(name: "second")
"#,
    );
    // `!11` becomes `!10` at once, although `!12` is not there yet.
    check(
        r#"!n = !{!10, !11}
!10 = !DICompositeType(tag: DW_TAG_structure_type, name: "s", elements: !12, identifier: "S")
!1 = !DIDerivedType(tag: DW_TAG_member, name: "m", scope: !11, baseType: !5, size: 32)
!11 = !DICompositeType(tag: DW_TAG_structure_type, name: "s", elements: !12, identifier: "S")
!4 = !DIDerivedType(tag: DW_TAG_member, name: "m", scope: !10, baseType: !5, size: 64)
!5 = !DIBasicType(name: "int", size: 32)
!12 = !{!1, !4}
"#,
        r#"!n = !{!0, !0}

!0 = !DICompositeType(tag: DW_TAG_structure_type, name: "s", elements: !1, identifier: "S")
!1 = !{!2, !2}
!2 = !DIDerivedType(tag: DW_TAG_member, name: "m", scope: !0, baseType: !3, size: 32)
!3 = !DIBasicType(name: "int", size: 32)
"#,
    );
    // An expression in a type is there before the type.
    check(
        r#"!n = !{!1, !4}
!6 = !DIBasicType(name: "b")
!10 = !DICompositeType(tag: DW_TAG_array_type, baseType: !6, dataLocation: !DIExpression(DW_OP_push_object_address, DW_OP_deref), identifier: "S")
!1 = !DIDerivedType(tag: DW_TAG_member, name: "m", scope: !11, baseType: null)
!11 = !DICompositeType(tag: DW_TAG_array_type, baseType: !6, dataLocation: !DIExpression(DW_OP_push_object_address, DW_OP_deref), identifier: "S")
!4 = !DIDerivedType(tag: DW_TAG_member, name: "m", scope: !10, baseType: null, size: 32)
"#,
        r#"!n = !{!0, !0}

!0 = !DIDerivedType(tag: DW_TAG_member, name: "m", scope: !1, baseType: null)
!1 = !DICompositeType(tag: DW_TAG_array_type, baseType: !2, identifier: "S", dataLocation: !DIExpression(DW_OP_push_object_address, DW_OP_deref))
!2 = !DIBasicType(name: "b")
"#,
    );
}

/// divergence D-0050: C++ prints this, and then crashes.
#[test]
fn the_scope_of_a_member_can_merge_after_the_member() {
    check(
        r#"!n = !{!0, !1, !2, !5}
!0 = !DICompositeType(tag: DW_TAG_structure_type, elements: !3, identifier: "S")
!1 = !DIDerivedType(tag: DW_TAG_member, name: "m", scope: !2, baseType: !6)
!2 = !DICompositeType(tag: DW_TAG_structure_type, elements: !4, identifier: "S")
!3 = !{}
!4 = !{}
!5 = !DIDerivedType(tag: DW_TAG_member, name: "m", scope: !0, baseType: !6, size: 8)
!6 = !DIBasicType(name: "i", size: 32)
"#,
        r#"!n = !{!0, !2, !0, !2}

!0 = !DICompositeType(tag: DW_TAG_structure_type, elements: !1, identifier: "S")
!1 = !{}
!2 = !DIDerivedType(tag: DW_TAG_member, name: "m", scope: !0, baseType: !3)
!3 = !DIBasicType(name: "i", size: 32)
"#,
    );
}

/// Each merge makes two more nodes equal, from one end of the lists to the
/// other, and the lists themselves only at the end.
#[test]
fn merges_can_follow_from_each_other() {
    const COUNT: usize = 300;
    let mut source = String::from("!n = !{!0, !1}\n");
    let list = |first: usize| {
        let nodes: Vec<String> = (1..COUNT).map(|i| format!("!{}", 2 * i + first)).collect();
        nodes.join(", ")
    };
    source += &format!("!0 = !{{{}}}\n!1 = !{{{}}}\n", list(0), list(1));
    for index in 1..COUNT - 1 {
        for node in [2 * index, 2 * index + 1] {
            source += &format!("!{node} = !{{!{}}}\n", node + 2);
        }
    }
    let last = 2 * (COUNT - 1);
    source += &format!(
        "!{last} = !{{!{}}}\n!{} = !{{!{}}}\n",
        last + 2,
        last + 1,
        last + 3
    );
    source += &format!("!{} = !DIExpression(DW_OP_deref)\n", last + 2);
    source += &format!("!{} = !DIExpression( DW_OP_deref)\n", last + 3);
    let text = metadata(&source);
    assert!(text.starts_with("!n = !{!0, !0}\n"), "{text}");
    assert_eq!(text.lines().count(), COUNT + 2, "{text}");
}

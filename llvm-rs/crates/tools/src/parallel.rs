//! Parallel textual-IR parsing.
//!
//! LLVM modules conventionally place a large debug-metadata block after the
//! function bodies. The two parts are parsed at the same time.

use llvm_rust_ir::{
    Module, metadata_suffix_start, parse_metadata_block, parse_module,
    parse_module_without_debug_info_upgrade, parse_prefix,
};
use llvm_rust_support::{Error, Result};

/// Parses a module, with a metadata block at its end on a thread of its own.
///
/// The result is that of the serial parser, which reads the source where the
/// parts cannot be parsed or merged, and where there is one CPU: two threads
/// would take turns there, and the peak of the heap would depend on the order
/// of their allocations, by 1.5% on 10 MB of rustc output.
pub fn parse_module_parallel(source: &str) -> Result<Module> {
    parse_parallel(source, true)
}

/// [`parse_module_parallel`], keeping the module's debug info as written:
/// see [`parse_module_without_debug_info_upgrade`].
pub fn parse_module_parallel_without_debug_info_upgrade(source: &str) -> Result<Module> {
    parse_parallel(source, false)
}

fn parse_parallel(source: &str, drop_invalid_debug_info: bool) -> Result<Module> {
    let cpus = std::thread::available_parallelism().map_or(1, |count| count.get());
    if cpus > 1
        && let Some(split) = metadata_suffix_start(source)
        && pays_off(source, split)
        && let Ok(module) = parse_parts(source, split, drop_invalid_debug_info)
    {
        return Ok(module);
    }
    if drop_invalid_debug_info {
        parse_module(source)
    } else {
        parse_module_without_debug_info_upgrade(source)
    }
}

/// Whether two threads are faster than one for parts that meet at `split`.
///
/// They save the time of the shorter part and need some to merge the block:
/// with 4% of the source before it, they took 16% longer than one thread, with
/// 14% as long, and with 21% they were 8% faster.
fn pays_off(source: &str, split: usize) -> bool {
    split >= source.len() / 6
}

/// The module that the two parts make for `llvm-as`, or `None` where the
/// serial parser reads the source. For the fuzz target, which compares the two.
pub(crate) fn parse_in_parts(source: &str) -> Option<Module> {
    let split = metadata_suffix_start(source)?;
    parse_parts(source, split, false).ok()
}

/// Parses the source before and after `split`, where its metadata block
/// starts, and merges the two.
fn parse_parts(source: &str, split: usize, drop_invalid_debug_info: bool) -> Result<Module> {
    let (prefix, block) = std::thread::scope(|scope| {
        let block = scope.spawn(|| parse_metadata_block(&source[split..]));
        let prefix = parse_prefix(source, split);
        let block = block
            .join()
            .map_err(|_| Error::parse("metadata parser thread panicked"));
        (prefix, block)
    });
    let (mut prefix, block) = (prefix?, block??);
    if !drop_invalid_debug_info {
        prefix.keep_debug_info();
    }
    prefix.merge_metadata_and_finish(block)
}

#[cfg(test)]
mod tests {
    use super::*;
    use llvm_rust_bitcode::write_bitcode;
    use llvm_rust_ir::print_module;

    #[test]
    fn chunked_metadata_matches_serial_parser() {
        let source = r#"define i32 @f(i32 %x) {
entry:
  ret i32 %x
}
define i32 @g(i32 %x) {
entry:
  ret i32 %x
}
!0 = !{i32 7}
!1 = !DILocation(line: 3, column: 1, scope: !2)
!2 = distinct !DISubprogram(name: "f", scope: !3, file: !4, line: 1, type: !5, spFlags: DISPFlagDefinition)
!3 = !DIFile(filename: "a.rs", directory: "/tmp")
!4 = !DIFile(filename: "a.rs", directory: "/tmp")
!5 = !DISubroutineType(types: !6)
!6 = !{null}
!7 = !DILocation(line: 4, column: 2, scope: !2)
!llvm.module.flags = !{!0}
"#;
        assert_eq!(parts(source, true), Some(serial(source, true)));
    }

    /// The bitcode, the text and the entries of a module: see
    /// [`crate::fuzz::has_same_entries`].
    type Output = (Vec<u8>, String, String);

    fn output(mut module: Module) -> Output {
        let entries = format!(
            "{:?}\n{:?}\n{:?}\n{:?}",
            module.metadata.iter().collect::<Vec<_>>(),
            module.metadata_nodes,
            module.types.iter().collect::<Vec<_>>(),
            module.constants.iter().collect::<Vec<_>>()
        );
        let bitcode = write_bitcode(&mut module).expect("bitcode");
        (bitcode, print_module(&module), entries)
    }

    fn serial(source: &str, drop_invalid_debug_info: bool) -> Output {
        let module = if drop_invalid_debug_info {
            parse_module(source)
        } else {
            parse_module_without_debug_info_upgrade(source)
        };
        output(module.expect("serial parse"))
    }

    /// The result without the serial parser to fall back to.
    fn parts(source: &str, drop_invalid_debug_info: bool) -> Option<Output> {
        let split = metadata_suffix_start(source).expect("metadata block");
        let module = parse_parts(source, split, drop_invalid_debug_info);
        module.ok().map(output)
    }

    /// What parts of a module are parsed apart must not show in the result.
    #[test]
    fn the_corpus_parses_alike_in_parts() {
        let corpus = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/corpus");
        let mut files: Vec<_> = std::fs::read_dir(corpus)
            .expect("corpus")
            .map(|entry| entry.expect("entry").path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "ll"))
            .collect();
        files.sort();
        let (mut merged, mut wrong) = (0, Vec::new());
        for path in files {
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            // Only a function before it makes a block of metadata.
            let source = if metadata_suffix_start(&text).is_some() {
                text
            } else {
                format!("declare void @a.function.before.it()\n{text}")
            };
            if metadata_suffix_start(&source).is_none() {
                continue;
            }
            for drop_invalid_debug_info in [true, false] {
                let Some(parts) = parts(&source, drop_invalid_debug_info) else {
                    continue;
                };
                merged += 1;
                if parts != serial(&source, drop_invalid_debug_info) {
                    wrong.push(path.display().to_string());
                }
            }
        }
        assert!(merged > 100, "only {merged} modules could be merged");
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    /// Equal nodes with a node in place are one node for the serial parser.
    #[test]
    fn a_prefix_with_nodes_in_place_is_not_merged() {
        let source = "declare void @g(metadata)\ndefine void @f() {\n  \
             call void @g(metadata !{!DISubrange(count: 4)})\n  ret void\n}\n\
             !n = !{!0}\n!0 = !{!DISubrange(count: 4)}\n";
        assert_eq!(parts(source, true), None);
        let module = parse_module_parallel(source).expect("parses");
        assert_eq!(output(module), serial(source, true));
    }

    /// The serial parser makes the numbered expressions the ones that it read
    /// in a named node, not those that the global refers to first.
    #[test]
    fn a_prefix_with_an_expression_in_a_named_node_is_not_merged() {
        let source = "@g = global i32 1, !foo !0\n\
             !p = !{!DIExpression(DW_OP_deref), !DIExpression()}\ndeclare void @u()\n\
             !a = !{!0}\n!0 = !DIExpression()\n";
        assert_eq!(parts(source, true), None);
        let module = parse_module_parallel(source).expect("parses");
        assert_eq!(output(module), serial(source, true));
    }

    /// An expression that both parts have is one entry. A second one moved the
    /// ids after it, and with them the choice of the node for equal cycles.
    #[test]
    fn expressions_of_both_parts_are_one_entry() {
        let source = include_str!(
            "../../../fuzz/regressions/assemble/expression-in-both-parts-moves-a-cycle.ll"
        );
        assert_eq!(parts(source, true), Some(serial(source, true)));

        let record = "#dbg_value(i32 %x, !0, !DIExpression(), !9)";
        for (before, after) in [("()", "()"), ("()", "( )"), ("(1)", "(1)"), ("(1)", "( 1)")] {
            let record = record.replace("()", before);
            let source = format!(
                "define void @f(i32 %x) {{\n    {record}\n  ret void\n}}\n\
                 !n = !{{!1, !2}}\n!1 = !{{!DIExpression{after}, i32 1}}\n!2 = !{{!1}}\n!0 = !{{}}\n\
                 !9 = !DILocation(line: 1, scope: !0)\n"
            );
            assert_eq!(parts(&source, false), Some(serial(&source, false)));
        }
    }

    /// Other constructs can follow a node on its line. The merge would lose
    /// them, so one parser reads such a source.
    #[test]
    fn only_metadata_is_parsed_apart() {
        for (before, after) in [
            ("declare void @f()", "@h = global i32 0"),
            ("declare void @f()", "; a\r@h = global i32 0"),
            ("declare void @f()", "@h = alias i32, ptr @f"),
            ("declare void @f()", "module asm \"x\""),
            ("declare void @f()", "%t = type { i32 }"),
            ("declare void @f()", "^0 = flags: 8"),
            ("declare void @f()", "declare void @h()"),
            ("declare void @f()", "define void @h() { ret void }"),
            ("declare void @f() #0", "attributes #0 = { nounwind }"),
            (
                "define void @f() comdat($c) { ret void }",
                "$c = comdat any",
            ),
        ] {
            let source = format!("{before}\n!0 = !{{}} {after}\n!n = !{{!0}}\n");
            serial(&source, true);
            assert_eq!(parts(&source, true), None, "{source}");
        }
    }

    /// The word `uselistorder` anywhere makes equal constant expressions one.
    #[test]
    fn uselistorder_in_the_block_counts_for_the_prefix() {
        let store = "  store ptr getelementptr (i8, ptr @g, i64 1), ptr null\n";
        for word in ["uselistorder", "another word"] {
            let source = format!(
                "@g = global i32 0\ndefine void @f() {{\n{store}{store}  ret void\n}}\n\
                 !n = !{{!0}}\n!0 = !{{!\"{word}\"}}\n"
            );
            assert_eq!(parts(&source, true), Some(serial(&source, true)));
        }
    }

    /// The numbers of equal nodes are redirected, those that the functions
    /// use as well.
    #[test]
    fn equal_nodes_of_the_block_are_merged() {
        let source = "define void @f() !a !3 !b !1 {\n  ret void, !c !2\n}\n\
             !n = !{!3, !2, !1, !4}\n!0 = !{i32 1}\n!1 = !{i32 1}\n!2 = !{!0}\n!3 = !{!1}\n\
             !4 = !{!DISubrange(count: 4)}\n!5 = !{!DISubrange(count: 4)}\n!6 = !{!5, !4}\n";
        assert_eq!(parts(source, true), Some(serial(source, true)));
    }

    /// The serial parser keeps the type of a constant that it folds, and sees
    /// that a global value in it is not defined.
    #[test]
    fn folded_constants_leave_what_the_serial_parser_leaves() {
        let function = "define void @f() {\n  ret void\n}\n!n = !{!0}\n";
        let source =
            format!("{function}!0 = !{{i32 trunc (i64 5000000000 to i32), i8 add (i8 1, i8 2)}}\n");
        assert_eq!(parts(&source, true), Some(serial(&source, true)));

        let int = "i64 ptrtoint (ptr @g to i64)";
        let source = format!("{function}!0 = !{{i64 sub ({int}, {int})}}\n");
        assert_eq!(parts(&source, true), None);
        let error = parse_module_parallel(&source).expect_err("not defined");
        assert_eq!(error.message, "use of undefined value '@g'");
    }

    /// One parser rejects a second `!n`, and so must two.
    #[test]
    fn a_named_node_in_both_parts_is_an_error() {
        let source = "!n = !{!0}\ndeclare void @f()\n!n = !{!0}\n!0 = !{}\n";
        assert_eq!(parts(source, true), None);
        let error = parse_module_parallel(source).expect_err("defined twice");
        assert_eq!(error.message, "redefinition of named metadata `!n`");
    }

    #[test]
    fn a_short_prefix_is_not_worth_a_thread() {
        let function = "declare void @f()\n";
        for (nodes, expected) in [(1, true), (500, false)] {
            let block = "!0 = !{}\n".repeat(nodes);
            assert_eq!(
                pays_off(&format!("{function}{block}"), function.len()),
                expected
            );
        }
    }

    /// The block starts at its first metadata line, after the last line that
    /// is neither metadata, a comment nor blank.
    #[test]
    fn metadata_suffix_is_the_last_block() {
        let define = "define void @f() {\n  ret void\n}\n";
        for (tail, block) in [
            ("!0 = !{}\n!1 = !{}\n", Some("!0 = !{}\n!1 = !{}\n")),
            // Without a line end after the last line, in more than one byte.
            (
                "!0 = !{!\"\u{e9}\"}\n; \u{e9}",
                Some("!0 = !{!\"\u{e9}\"}\n; \u{e9}"),
            ),
            // Blank lines and comments belong to the block only once it began.
            (
                "\n; a\n  !0 = !{}\n\n; b\n!1 = !{}\n\n",
                Some("  !0 = !{}\n\n; b\n!1 = !{}\n\n"),
            ),
            (
                "!0 = !{}\r\n\r\n!1 = !{}\r\n",
                Some("!0 = !{}\r\n\r\n!1 = !{}\r\n"),
            ),
            // A definition that is no metadata starts the search again.
            ("!0 = !{}\n@g = global i8 0\n!1 = !{}\n", Some("!1 = !{}\n")),
            ("!0 = !{}\n@g = global i8 0\n", None),
            ("; a\n\n", None),
            ("", None),
        ] {
            let source = format!("{define}{tail}");
            let found = metadata_suffix_start(&source).map(|start| &source[start..]);
            assert_eq!(found, block, "{tail:?}");
        }
        // Metadata alone has nothing to parse beside it.
        assert_eq!(metadata_suffix_start("!0 = !{}\n"), None);
        assert_eq!(metadata_suffix_start(""), None);
    }

    #[test]
    fn chunked_metadata_preserves_forward_redirects() {
        let source = r#"define void @f() {
entry:
  ret void
}

!seed = !{!DIExpression(DW_OP_deref)}
!keep = !{!0}
!0 = !DIExpression(DW_OP_deref)
"#;
        let serial = parse_module(source).expect("serial parse");
        let split = metadata_suffix_start(source).expect("metadata suffix");
        let prefix = parse_prefix(source, split).expect("prefix parse");
        let block = parse_metadata_block(&source[split..]).expect("block parse");
        assert!(!block.redirects.is_empty(), "expected a redirect");
        let merged = prefix
            .merge_metadata_and_finish(block)
            .expect("merge redirects");
        let printed = print_module(&merged);
        assert_eq!(print_module(&serial), printed);
        assert!(
            printed.contains("!keep = !{!DIExpression(DW_OP_deref)}"),
            "{printed}"
        );
        assert_eq!(
            print_module(&parse_module_parallel(source).expect("parallel parse")),
            print_module(&serial)
        );
    }

    #[test]
    fn split_parser_rejects_duplicate_numbered_metadata() {
        let source = r#"!0 = !{i32 1}

define void @f() {
entry:
  ret void
}

!0 = !{i32 2}
!named = !{!0}
"#;
        let error = parse_module_parallel(source).expect_err("duplicate metadata must fail");
        assert_eq!(error.message, "Metadata id is already used");

        let strings = r#"!0 = !"first"

define void @f() {
entry:
  ret void
}

!0 = !"second"
!named = !{!0}
"#;
        let error = parse_module_parallel(strings).expect_err("a string is no definition");
        assert_eq!(error.message, "expected '{' here");
    }
}

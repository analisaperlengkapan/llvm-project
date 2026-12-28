//! Parallel textual-IR parsing.
//!
//! LLVM modules conventionally place a large debug-metadata block after the
//! function bodies. The prefix and the metadata lines are independent, and
//! metadata chunks may reference numbers defined by another chunk.

use llvm_rust_ir::{
    Module, metadata_suffix_start, parse_metadata_chunk, parse_module,
    parse_module_without_debug_info_upgrade, parse_prefix,
};
use llvm_rust_support::{Error, Result};

fn chunk_ranges(suffix: &str, workers: usize) -> Vec<(usize, usize)> {
    let mut starts = vec![0];
    for line in suffix.split_inclusive('\n') {
        let last = *starts.last().expect("start offset");
        starts.push(last + line.len());
    }
    let lines = starts.len() - 1;
    if lines == 0 {
        return Vec::new();
    }
    let workers = workers.min(lines).max(1);
    (0..workers)
        .map(|index| {
            (
                starts[index * lines / workers],
                starts[(index + 1) * lines / workers],
            )
        })
        .filter(|(start, end)| start < end)
        .collect()
}

/// Parses a module, splitting a trailing metadata block across worker threads.
///
/// Any split or merge failure falls back to the serial parser so diagnostics
/// and unsupported inputs keep their existing behavior.
pub fn parse_module_parallel(source: &str) -> Result<Module> {
    parse_parallel(source, true)
}

/// [`parse_module_parallel`], keeping the module's debug info as written:
/// see [`parse_module_without_debug_info_upgrade`].
pub fn parse_module_parallel_without_debug_info_upgrade(source: &str) -> Result<Module> {
    parse_parallel(source, false)
}

fn parse_parallel(source: &str, drop_invalid_debug_info: bool) -> Result<Module> {
    let workers = std::thread::available_parallelism()
        .map(|value| value.get())
        .unwrap_or(1)
        .min(3);
    parse_with_workers(source, drop_invalid_debug_info, workers)
}

fn parse_with_workers(
    source: &str,
    drop_invalid_debug_info: bool,
    workers: usize,
) -> Result<Module> {
    let parse_module = |source: &str| {
        if drop_invalid_debug_info {
            parse_module(source)
        } else {
            parse_module_without_debug_info_upgrade(source)
        }
    };
    let Some(split) = metadata_suffix_start(source) else {
        return parse_module(source);
    };
    let suffix = &source[split..];
    let ranges = chunk_ranges(suffix, workers);
    if ranges.is_empty() {
        return parse_module(source);
    }
    let parse_prefix = || {
        let mut prefix = parse_prefix(&source[..split])?;
        if !drop_invalid_debug_info {
            prefix.keep_debug_info();
        }
        Ok(prefix)
    };
    let result = if workers <= 1 {
        // A second thread cannot run at the same time on one CPU. It would
        // take turns with this one, and the peak of the heap would depend on
        // the order of their allocations: by 1.5% on 10 MB of rustc output.
        parse_prefix().and_then(|prefix| {
            let chunk = parse_metadata_chunk(suffix)?;
            prefix.merge_chunks_and_finish(vec![chunk])
        })
    } else {
        std::thread::scope(|scope| {
            let mut handles = Vec::with_capacity(ranges.len());
            for (start, end) in ranges {
                let chunk = &suffix[start..end];
                handles.push(scope.spawn(move || parse_metadata_chunk(chunk)));
            }
            let prefix = parse_prefix();
            let mut chunks = Vec::with_capacity(handles.len());
            for handle in handles {
                let chunk = handle
                    .join()
                    .map_err(|_| Error::parse("metadata parser thread panicked"))?;
                chunks.push(chunk?);
            }
            prefix?.merge_chunks_and_finish(chunks)
        })
    };
    match result {
        Ok(module) => Ok(module),
        Err(_) => Ok(parse_module(source)?),
    }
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
        let mut serial = parse_module(source).expect("serial parse");
        let text = print_module(&serial);
        let bitcode = write_bitcode(&mut serial).expect("serial bitcode");
        for workers in 1..=3 {
            let mut parallel = parse_with_workers(source, true, workers).expect("parallel parse");
            assert_eq!(print_module(&parallel), text, "{workers} workers");
            assert_eq!(
                write_bitcode(&mut parallel).expect("parallel bitcode"),
                bitcode,
                "{workers} workers"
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
        let prefix = parse_prefix(&source[..split]).expect("prefix parse");
        let chunk = parse_metadata_chunk(&source[split..]).expect("chunk parse");
        assert!(!chunk.2.is_empty(), "expected a chunk redirect");
        let merged = prefix
            .merge_chunks_and_finish(vec![chunk])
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

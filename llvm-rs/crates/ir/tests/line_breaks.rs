//! A line end is white space, as in LLLexer.

use std::path::Path;

use llvm_rust_ir::{parse_module, print_module};

/// `source` with a line break for every space between tokens and none where
/// it had one. A comment ends its line, so it goes.
fn swap_line_breaks(source: &str) -> String {
    let mut result = String::with_capacity(source.len());
    let mut chars = source.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '"' => {
                result.push(ch);
                for ch in chars.by_ref() {
                    result.push(ch);
                    if ch == '"' {
                        break;
                    }
                }
            }
            ';' => while chars.next_if(|ch| *ch != '\n').is_some() {},
            '/' if chars.peek() == Some(&'*') => {
                result.push(ch);
                let mut previous = ' ';
                for ch in chars.by_ref() {
                    result.push(ch);
                    if previous == '*' && ch == '/' {
                        break;
                    }
                    previous = ch;
                }
            }
            '\n' => result.push(' '),
            ' ' | '\t' => result.push('\n'),
            _ => result.push(ch),
        }
    }
    result
}

#[test]
fn line_breaks_are_white_space() {
    let corpus = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus");
    let mut checked = 0;
    for entry in std::fs::read_dir(corpus).expect("corpus") {
        let path = entry.expect("entry").path();
        if path.extension().is_none_or(|extension| extension != "ll") {
            continue;
        }
        let source = std::fs::read_to_string(&path).expect("read");
        let expected = print_module(&parse_module(&source).expect("parse"));
        let swapped = swap_line_breaks(&source);
        let module = parse_module(&swapped)
            .unwrap_or_else(|error| panic!("{}: {error}\n{swapped}", path.display()));
        assert_eq!(print_module(&module), expected, "{}", path.display());
        checked += 1;
    }
    assert!(checked > 100, "{checked} files");
}

/// The label of a block may be a word or a string that could go on with the
/// instruction before it.
#[test]
fn a_label_does_not_continue_an_instruction() {
    let source = "\
declare void @g()
declare i32 @p(...)
define void @f() personality ptr @p {
  invoke void @g() to label %cold unwind label %pad
cold:
  call void @g() br label %\"a b\"
\"a b\":
  ret void
pad:
  %l = landingpad { ptr, i32 } catch ptr null cleanup:
  ret void
}
";
    // `cleanup:` after the clauses is a label, so the block has no terminator.
    let module = parse_module(source).expect("parse");
    let printed = print_module(&module);
    assert!(printed.contains("\ncleanup:"), "{printed}");
    assert!(printed.contains("call void @g()\n  br label"), "{printed}");
}

#[test]
fn errors_after_a_line_break_are_at_the_next_token() {
    for (source, expected, line) in [
        (
            "@a = global i32\n\n@b = global i32 0\n",
            "global variable reference must have pointer type",
            3,
        ),
        (
            "define void @f() {\n  ret void,\n}\n",
            "expected metadata after comma",
            3,
        ),
        (
            "declare void @f()\n#0\n@a\n",
            "expected '=' in global variable",
            4,
        ),
    ] {
        let error = parse_module(source).expect_err(source);
        let start = error.span.expect("a position").start as usize;
        assert_eq!(error.message, expected, "{source}");
        assert_eq!(source[..start].matches('\n').count() + 1, line, "{source}");
    }
}

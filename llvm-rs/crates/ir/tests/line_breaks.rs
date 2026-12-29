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
            ';' => while chars.next_if(|ch| !matches!(ch, '\n' | '\r')).is_some() {},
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

/// `source` with `change` made to each character outside of strings. It is
/// also given whether the character is in a comment, or ends one.
fn change_outside_strings(source: &str, change: fn(char, bool) -> char) -> String {
    let (mut in_string, mut in_comment) = (false, false);
    let change = |ch| {
        let was_in_comment = in_comment;
        match ch {
            '"' if !in_comment => in_string = !in_string,
            ';' if !in_string => in_comment = true,
            '\n' => in_comment = false,
            _ => {}
        }
        if in_string {
            ch
        } else {
            change(ch, was_in_comment)
        }
    };
    source.chars().map(change).collect()
}

/// `source` with a carriage return for every line feed.
fn return_carriages(source: &str) -> String {
    change_outside_strings(source, |ch, _| if ch == '\n' { '\r' } else { ch })
}

/// `source` with a NUL for all white space but the ends of comments.
fn write_nuls(source: &str) -> String {
    change_outside_strings(source, |ch, in_comment| match ch {
        ' ' | '\t' => '\0',
        '\n' if !in_comment => '\0',
        _ => ch,
    })
}

/// Checks that each text of the corpus gives the same module after `change`.
fn check_corpus(change: fn(&str) -> String) {
    let corpus = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus");
    let mut checked = 0;
    for entry in std::fs::read_dir(corpus).expect("corpus") {
        let path = entry.expect("entry").path();
        if path.extension().is_none_or(|extension| extension != "ll") {
            continue;
        }
        let source = std::fs::read_to_string(&path).expect("read");
        let expected = print_module(&parse_module(&source).expect("parse"));
        let changed = change(&source);
        let module = parse_module(&changed)
            .unwrap_or_else(|error| panic!("{}: {error}\n{changed}", path.display()));
        assert_eq!(print_module(&module), expected, "{}", path.display());
        checked += 1;
    }
    assert!(checked > 100, "{checked} files");
}

#[test]
fn line_breaks_are_white_space() {
    check_corpus(swap_line_breaks);
}

#[test]
fn a_carriage_return_ends_a_line() {
    check_corpus(return_carriages);
}

#[test]
fn a_nul_is_white_space() {
    check_corpus(write_nuls);
}

/// A NUL ends a word, a number and an unquoted name, but no comment.
#[test]
fn a_nul_ends_a_token() {
    let source = "~~@a~=~global~i32~1~, align~4~;~@b = global i32 0
define~i32~@f(i32~%x)~{~/*~*/~entry:~%y~=~add~i32~%x,~-1~ret~i32~%y~}
!0~=~!~{~i32~16~}~!n~=~!{!0}~";
    let printed = print_module(&parse_module(&source.replace('~', "\0")).expect(source));
    for part in [
        "@a = global i32 1, align 4\n",
        "%y = add i32 %x, -1\n",
        "!0 = !{i32 16}",
    ] {
        assert!(printed.contains(part), "{part}: {printed}");
    }
    assert!(!printed.contains("@b"), "{printed}");
    parse_module("@a = glo\0bal i32 0").expect_err("two words");
    let error = parse_module("@\"a\0b\" = global i32 0").expect_err("a name with a NUL");
    assert_eq!(error.message, "NUL character is not allowed in names");
}

/// LLLexer ends a line comment at a line feed or a carriage return. What
/// followed the latter used to be lost with the comment.
#[test]
fn a_carriage_return_ends_a_comment() {
    let source = "\
; a\r@a = global i32 0
; b\r\n@b = global i32 1 ; b\r@c = global i32 2 ;\r
define i32 @f() { ; f\r  ret i32 0 ; f\r}
!0 = !{i32 1} ; 0\r!1 = !{i32 2}
!2 = !{i32 1} ; 0\r!3 = !{i32 3} ; 3
!n = !{!0, !1, ; n\r!2, !3}
; no line end";
    let same = source.replace('\r', "\n");
    let print = |source| print_module(&parse_module(source).expect(source));
    let printed = print(source);
    assert_eq!(printed, print(&same));
    for part in ["@a", "@b", "@c", "ret i32 0", "!n = !{!0, !1, !0, !2}"] {
        assert!(printed.contains(part), "{part}: {printed}");
    }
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

/// Equal lines of metadata are parsed once. A line counts only when it holds
/// one whole definition.
#[test]
fn definitions_do_not_end_with_their_line() {
    let print = |source| print_module(&parse_module(source).expect(source));
    for (source, same) in [
        // The tuple starts or ends on another line.
        (
            "!0 = ; c\n!{i32 1}\n!1 = ; c\n!{i32 2}\n!n = !{!0, !1}\n",
            "!0 = !{i32 1}\n!1 = !{i32 2}\n!n = !{!0, !1}\n",
        ),
        (
            "!0 = ; c\r!{i32 1\n}\n!1 = ; c\r!{i32 1\n, i32 2}\n!n = !{!0, !1}\n",
            "!0 = !{i32 1}\n!1 = !{i32 1, i32 2}\n!n = !{!0, !1}\n",
        ),
        (
            "!0 = ! /*\n*/ {i32 1}\n!1 = ! /*\n*/ {i32 2}\n!n = !{!0, !1}\n",
            "!0 = !{i32 1}\n!1 = !{i32 2}\n!n = !{!0, !1}\n",
        ),
        // A comment hides the bracket that seems to end the tuple.
        (
            "!0 = !{i32 1 ; }\n, i32 2}\n!1 = !{i32 1 ; }\n, i32 3}\n!n = !{!0, !1}\n",
            "!0 = !{i32 1, i32 2}\n!1 = !{i32 1, i32 3}\n!n = !{!0, !1}\n",
        ),
        (
            "!0 = !{i32 1 /* } ;\n*/, i32 2}\n!1 = !{i32 1 /* } ;\n*/, i32 3}\n!n = !{!0, !1}\n",
            "!0 = !{i32 1, i32 2}\n!1 = !{i32 1, i32 3}\n!n = !{!0, !1}\n",
        ),
        // More than one on a line, and each kind of line end.
        (
            "!0 = !{i32 1} !1 = !{i32 2}\n!2 = !{i32 1} !3 = !{i32 2}\n!n = !{!0, !1, !2, !3}\n",
            "!0 = !{i32 1}\n!1 = !{i32 2}\n!n = !{!0, !1, !0, !1}\n",
        ),
        (
            "!0 = !{i32 1}\r!1 = !{i32 1}\r\n!2 = !{i32 1}\r\n!3 = !{i32 1} ; d\n!4 = !{i32 1} ; d\r!5 = !{i32 2}\r!n = !{!0, !1, !2, !3, !4, !5}",
            "!0 = !{i32 1}\n!1 = !{i32 2}\n!n = !{!0, !0, !0, !0, !0, !1}\n",
        ),
    ] {
        assert_eq!(print(source), print(same), "{source}");
    }
    // `!2` is in a comment.
    let source = "\
!0 = !{i32 1} /*
 */
!1 = !{i32 1} /*
!2 = !{i32 3} ; */
!n = !{!2}
";
    let error = parse_module(source).expect_err("!2 is not defined");
    assert_eq!(error.message, "use of undefined metadata '!2'");
    let span = error.span.expect("a place");
    assert_eq!(span.start as usize, source.rfind("2}").expect("the number"));
}

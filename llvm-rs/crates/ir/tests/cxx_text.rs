//! What text the parser takes, and what it says about other text, as C++
//! llvm-as does.

use llvm_rust_ir::{parse_module, print_module};

/// Checks the message for each source, and the text that it points at.
fn check_errors(cases: &[(&str, &str, &str)]) {
    for &(source, message, at) in cases {
        let error = parse_module(source).expect_err(source);
        assert_eq!(error.message, message, "{source}");
        let start = error.span.expect("a position").start as usize;
        let found = &source[start..];
        assert!(
            found.starts_with(at) && found.is_empty() == at.is_empty(),
            "{source}: {found}"
        );
    }
}

/// `LLLexer::SkipCComment` takes the byte after a `*` with it.
#[test]
fn an_even_number_of_stars_does_not_end_a_comment() {
    let print = |source| print_module(&parse_module(source).expect(source));
    let kept = print("/* a **/\n@a = global i32 0\n/* */\n@b = global i32 0\n");
    assert!(!kept.contains("@a") && kept.contains("@b"), "{kept}");
    for source in [
        "/**/ @a = global i32 0\n",
        "/* ***/ @a = global i32 0\n",
        "/*** /* **/ */ @a = global i32 0\n",
        "/* *\0*/ @a = global i32 0\n",
    ] {
        assert!(print(source).contains("@a = global i32 0"), "{source}");
    }
    for source in ["/***/ @a = global i32 0\n", "/*", "/* *", "/* **", "/* **/"] {
        check_errors(&[(source, "unterminated comment", "/*")]);
    }
}

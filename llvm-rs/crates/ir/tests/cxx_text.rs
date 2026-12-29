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

/// An error of the lexer, and what the parser says about text that no token
/// starts with, are at that text. They used to be at the end of the source.
#[test]
fn errors_of_the_lexer_are_at_their_token() {
    check_errors(&[
        ("@a = global ptr @ ~\n", "expected value token", "@ ~"),
        ("%t = type { % }\n", "expected type", "% }"),
        ("$ = comdat any\n", "expected top-level entity", "$ "),
        ("$1 = comdat any\n", "expected top-level entity", "$1"),
        ("@a = global i32 0 ?\n", "expected top-level entity", "?"),
        ("@a = global i32 0 /\n", "expected top-level entity", "/"),
        ("@a = `\n", "expected 'global' or 'constant'", "`"),
        ("@a = global i32 #\n", "expected value token", "#"),
        ("@a = global i32 0, align `\n", "expected integer", "`"),
        ("!0 = !{!\"a\", &}\n", "expected metadata operand", "&"),
        (
            "define void @f() {\n  ret void\n`\n}\n",
            "expected instruction opcode",
            "`",
        ),
        (
            "define void @f() {\n  %x = add i32 1, ~\n  ret void\n}\n",
            "expected value token",
            "~",
        ),
        // The parser is at the next token when it finds these.
        ("!0 = !{}\n!0 = !{}\n?", "Metadata id is already used", "?"),
        // Those of the lexer itself come first.
        (
            "define void @f() {\n  call void @\"a\\00b\"()\n  ret void\n}\n",
            "NUL character is not allowed in names",
            "@\"a",
        ),
        (
            "@a = global ptr @\"b\n",
            "end of file in global variable name",
            "@\"b",
        ),
        (
            "$\"a = comdat any\n",
            "end of file in COMDAT variable name",
            "$\"a",
        ),
        ("!0 = !{!\"a}\n", "end of file in string constant", "\"a"),
        (
            "attributes #0 = { \"a\"=\"b }\n",
            "end of file in string constant",
            "\"b",
        ),
        ("@a = global i32 0 /* b\n", "unterminated comment", "/* b"),
        // But not when the parser fails before it gets there.
        ("@a = global foo @\"b\n", "expected type", "foo"),
    ]);
}

/// `LLLexer::LexUIntID`: a name that starts with a digit is a number, and
/// ends with it. One that has more than 32 bits loses the upper ones, which
/// is an error only when something else is wrong.
#[test]
fn numbers_that_name_things() {
    check_errors(&[
        ("%1a = type i32\n", "expected '=' after name", "a ="),
        (
            "@a\\b = global i32 0\n",
            "expected '=' in global variable",
            "\\b",
        ),
        (
            "@a = global ptr @99999999999\n",
            "invalid value number (too large)",
            "@99999999999",
        ),
        (
            "@a = global ptr @99999999999999999999\n",
            "constant bigger than 64 bits detected",
            "@99999999999999999999",
        ),
        (
            "@a = global i99999999 0\n",
            "bitwidth for integer or byte type out of range",
            "i99999999",
        ),
    ]);
    let source = "@4294967296 = global i32 0\n@4294967297 = global i32 1\n";
    let printed = print_module(&parse_module(source).expect(source));
    assert!(
        printed.contains("@0 = global i32 0\n@1 = global i32 1\n"),
        "{printed}"
    );
}

/// The colon of a label is right after its name.
#[test]
fn a_label_has_its_colon_right_after_it() {
    for name in ["a", "\"a\"", "0", "$a", "-1"] {
        parse_module(&format!("define void @f() {{\n{name}:\n  ret void\n}}\n")).expect(name);
        let source = format!("define void @f() {{\n{name} :\n  ret void\n}}\n");
        check_errors(&[(&source, "expected instruction opcode", name)]);
    }
}

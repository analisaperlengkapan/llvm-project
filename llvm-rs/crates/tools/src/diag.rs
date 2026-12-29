//! Diagnostics in the text LLVM's tools print, which lit tests check.
//!
//! `render_source_error` follows `SMDiagnostic::print`
//! (`llvm/lib/Support/SourceMgr.cpp`): an optional program prefix, the
//! location with a one-based byte column, the `error: ` label, the message,
//! then the source line with tabs expanded to 8 columns and a caret line.

use llvm_rust_support::{Error, ErrorKind};

const TAB_STOP: usize = 8;

/// The name `SMDiagnostic` prints for a buffer: `<stdin>` for standard input.
pub fn buffer_name(path: Option<&str>) -> &str {
    match path {
        None | Some("-") => "<stdin>",
        Some(path) => path,
    }
}

/// Renders what `reportFatalUsageError` prints before it ends the program.
pub fn render_fatal_usage(error: &Error) -> String {
    format!("LLVM ERROR: {}\n", error.message)
}

/// Renders a source error as `prog: file:line:col: error: message` followed
/// by the source line and the caret line. `program` is `argv[0]` as given.
/// The result ends with a newline. It holds the bytes of the source line,
/// which need not be UTF-8.
pub fn render_source_error(program: &str, buffer: &str, source: &[u8], error: &Error) -> Vec<u8> {
    if error.kind == ErrorKind::FatalUsage {
        return render_fatal_usage(error).into_bytes();
    }
    let mut out = Vec::new();
    if !program.is_empty() {
        out.extend_from_slice(program.as_bytes());
        out.extend_from_slice(b": ");
    }
    let Some(span) = error.span else {
        out.extend_from_slice(format!("{buffer}: error: {}\n", error.message).as_bytes());
        return out;
    };
    let offset = (span.start as usize).min(source.len());
    let is_line_end = |&byte: &u8| byte == b'\n' || byte == b'\r';
    let line_start = source[..offset]
        .iter()
        .rposition(is_line_end)
        .map_or(0, |index| index + 1);
    let line_end = source[offset..]
        .iter()
        .position(is_line_end)
        .map_or(source.len(), |index| offset + index);
    let line_no = 1 + source[..line_start]
        .iter()
        .filter(|&&byte| byte == b'\n')
        .count();
    // As in SourceMgr, a carriage return ends the line that is shown, but the
    // column and the caret count from the last line feed.
    let column = source[..offset]
        .iter()
        .rev()
        .take_while(|&&byte| byte != b'\n')
        .count();
    let message = &error.message;
    out.extend_from_slice(
        format!("{buffer}:{line_no}:{}: error: {message}\n", column + 1).as_bytes(),
    );
    let line = &source[line_start..line_end];
    push_expanded(&mut out, line);
    if !line.is_ascii() {
        return out;
    }
    // The caret line, laid out like the source line so tabs keep their width.
    let caret_at = column.min(line.len());
    let mut out_col = 0;
    for index in 0..=caret_at {
        let byte = if index == caret_at { b'^' } else { b' ' };
        if index < line.len() && line[index] == b'\t' {
            loop {
                out.push(byte);
                out_col += 1;
                if out_col % TAB_STOP == 0 {
                    break;
                }
            }
        } else {
            out.push(byte);
            out_col += 1;
        }
    }
    out.push(b'\n');
    out
}

/// LLVM's `printSourceLine`: the line with tabs expanded, then a newline. A
/// column is a byte, as in LLVM.
fn push_expanded(out: &mut Vec<u8>, line: &[u8]) {
    let start = out.len();
    for (index, part) in line.split(|&byte| byte == b'\t').enumerate() {
        if index > 0 {
            let column = out.len() - start;
            out.resize(out.len() + TAB_STOP - column % TAB_STOP, b' ');
        }
        out.extend_from_slice(part);
    }
    out.push(b'\n');
}

#[cfg(test)]
mod tests {
    use super::*;
    use llvm_rust_support::{Error, Span};

    fn rendered(program: &str, buffer: &str, source: &str, error: &Error) -> String {
        String::from_utf8(render_source_error(
            program,
            buffer,
            source.as_bytes(),
            error,
        ))
        .expect("UTF-8")
    }

    #[test]
    fn renders_like_smdiagnostic() {
        let source = "@B = external global i32\n\n@B = external global i32\n";
        let error = Error::parse_at("redefinition of global '@B'", Span::point(26));
        assert_eq!(
            rendered("llvm-as", "t.ll", source, &error),
            "llvm-as: t.ll:3:1: error: redefinition of global '@B'\n\
             @B = external global i32\n\
             ^\n"
        );
    }

    #[test]
    fn expands_tabs_in_source_and_caret_lines() {
        let source = "\tret i32 %x\n";
        let error = Error::parse_at("use of undefined value '%x'", Span::point(9));
        assert_eq!(
            rendered("", "<stdin>", source, &error),
            "<stdin>:1:10: error: use of undefined value '%x'\n\
             \x20       ret i32 %x\n\
             \x20               ^\n"
        );
    }

    /// A carriage return ends the line that is shown, but not the one that
    /// the column and the caret count from.
    #[test]
    fn columns_count_from_the_line_feed() {
        let source = "define void @f() {\r  ret void\r}\r\t@g = global i32 x ; c\r\n";
        let error = Error::parse_at("expected value token", Span::point(49));
        assert_eq!(
            rendered("llvm-as", "t.ll", source, &error),
            "llvm-as: t.ll:1:50: error: expected value token\n\
             \x20       @g = global i32 x ; c\n\
             \x20                            ^\n"
        );
        let source = "@a = global i32 0\n; c\r%bad\r@h = global i32 0\n";
        let error = Error::parse_at("expected '=' after name", Span::point(27));
        assert_eq!(
            rendered("llvm-as", "t.ll", source, &error),
            "llvm-as: t.ll:2:10: error: expected '=' after name\n\
             @h = global i32 0\n\
             \x20        ^\n"
        );
    }

    #[test]
    fn caret_past_end_of_line_sits_after_it() {
        let source = "define void @f(";
        let error = Error::parse_at("expected type", Span::point(source.len()));
        assert_eq!(
            rendered("llvm-as", "<stdin>", source, &error),
            "llvm-as: <stdin>:1:16: error: expected type\ndefine void @f(\n               ^\n"
        );
    }
    /// A tab goes to the next column of 8 bytes, not characters. A line that
    /// is not ASCII has no caret line.
    #[test]
    fn tabs_after_other_text_than_ascii_count_bytes() {
        let source = "@g = global i32 1 ; \u{e9}\tz\t\u{e9}\u{e9}\tb\n";
        let error = Error::parse_at("redefinition of global '@g'", Span::point(0));
        assert_eq!(
            rendered("", "t.ll", source, &error),
            "t.ll:1:1: error: redefinition of global '@g'\n\
             @g = global i32 1 ; \u{e9}  z       \u{e9}\u{e9}    b\n"
        );
    }
}

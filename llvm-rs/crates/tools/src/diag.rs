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
/// The result ends with a newline.
pub fn render_source_error(program: &str, buffer: &str, source: &str, error: &Error) -> String {
    if error.kind == ErrorKind::FatalUsage {
        return render_fatal_usage(error);
    }
    let mut out = String::new();
    if !program.is_empty() {
        out.push_str(program);
        out.push_str(": ");
    }
    let Some(span) = error.span else {
        out.push_str(&format!("{buffer}: error: {}\n", error.message));
        return out;
    };
    let offset = (span.start as usize).min(source.len());
    let bytes = source.as_bytes();
    let line_start = bytes[..offset]
        .iter()
        .rposition(|&b| b == b'\n' || b == b'\r')
        .map_or(0, |index| index + 1);
    let line_end = bytes[offset..]
        .iter()
        .position(|&b| b == b'\n' || b == b'\r')
        .map_or(bytes.len(), |index| offset + index);
    let line_no = 1 + bytes[..line_start].iter().filter(|&&b| b == b'\n').count();
    // As in SourceMgr, a carriage return ends the line that is shown, but the
    // column and the caret count from the last line feed.
    let column = bytes[..offset]
        .iter()
        .rev()
        .take_while(|&&b| b != b'\n')
        .count();
    out.push_str(&format!(
        "{buffer}:{line_no}:{}: error: {}\n",
        column + 1,
        error.message
    ));
    let line = &bytes[line_start..line_end];
    push_expanded(&mut out, line);
    if line.iter().any(|&b| b >= 0x80) {
        return out;
    }
    // The caret line, laid out like the source line so tabs keep their width.
    let caret_at = column.min(line.len());
    let mut out_col = 0;
    for index in 0..=caret_at {
        let ch = if index == caret_at { '^' } else { ' ' };
        if index < line.len() && line[index] == b'\t' {
            loop {
                out.push(ch);
                out_col += 1;
                if out_col % TAB_STOP == 0 {
                    break;
                }
            }
        } else {
            out.push(ch);
            out_col += 1;
        }
    }
    out.push('\n');
    out
}

/// LLVM's `printSourceLine`: the line with tabs expanded, then a newline.
fn push_expanded(out: &mut String, line: &[u8]) {
    let text = String::from_utf8_lossy(line);
    let mut out_col = 0;
    for ch in text.chars() {
        if ch == '\t' {
            loop {
                out.push(' ');
                out_col += 1;
                if out_col % TAB_STOP == 0 {
                    break;
                }
            }
        } else {
            out.push(ch);
            out_col += 1;
        }
    }
    out.push('\n');
}

#[cfg(test)]
mod tests {
    use super::*;
    use llvm_rust_support::{Error, Span};

    #[test]
    fn renders_like_smdiagnostic() {
        let source = "@B = external global i32\n\n@B = external global i32\n";
        let error = Error::parse_at("redefinition of global '@B'", Span::point(26));
        assert_eq!(
            render_source_error("llvm-as", "t.ll", source, &error),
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
            render_source_error("", "<stdin>", source, &error),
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
            render_source_error("llvm-as", "t.ll", source, &error),
            "llvm-as: t.ll:1:50: error: expected value token\n\
             \x20       @g = global i32 x ; c\n\
             \x20                            ^\n"
        );
        let source = "@a = global i32 0\n; c\r%bad\r@h = global i32 0\n";
        let error = Error::parse_at("expected '=' after name", Span::point(27));
        assert_eq!(
            render_source_error("llvm-as", "t.ll", source, &error),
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
            render_source_error("llvm-as", "<stdin>", source, &error),
            "llvm-as: <stdin>:1:16: error: expected type\ndefine void @f(\n               ^\n"
        );
    }
}

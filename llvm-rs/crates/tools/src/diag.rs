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

/// Renders a source error as `prog: file:line:col: error: message` followed
/// by the source line and the caret line. `program` is `argv[0]` as given.
/// The result ends with a newline.
pub fn render_source_error(program: &str, buffer: &str, source: &str, error: &Error) -> String {
    if error.kind == ErrorKind::FatalUsage {
        return format!("LLVM ERROR: {}\n", error.message);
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
    let column = offset - line_start;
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

/// LLVM's `printSourceLine`: the line with tabs expanded, then a newline. A
/// column is a byte, as in LLVM.
fn push_expanded(out: &mut String, line: &[u8]) {
    let mut out_col = 0;
    for (index, part) in line.split(|&byte| byte == b'\t').enumerate() {
        if index > 0 {
            let spaces = TAB_STOP - out_col % TAB_STOP;
            out.extend(std::iter::repeat_n(' ', spaces));
            out_col += spaces;
        }
        out.push_str(&String::from_utf8_lossy(part));
        out_col += part.len();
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

    #[test]
    fn caret_past_end_of_line_sits_after_it() {
        let source = "define void @f(";
        let error = Error::parse_at("expected type", Span::point(source.len()));
        assert_eq!(
            render_source_error("llvm-as", "<stdin>", source, &error),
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
            render_source_error("", "t.ll", source, &error),
            "t.ll:1:1: error: redefinition of global '@g'\n\
             @g = global i32 1 ; \u{e9}  z       \u{e9}\u{e9}    b\n"
        );
    }
}

//! LLVM identifier quoting.

use core::fmt;

pub use llvm_rust_support::is_unquoted_name;

/// Writes `name`, adding quotes and escapes when required by LLVM syntax.
///
/// invariant: true
pub fn write_name(f: &mut impl fmt::Write, name: &str) -> fmt::Result {
    if is_unquoted_name(name) {
        return f.write_str(name);
    }
    f.write_char('"')?;
    for byte in name.bytes() {
        match byte {
            b'"' => f.write_str("\\22")?,
            b'\\' => f.write_str("\\\\")?,
            0x20..=0x7e => f.write_char(byte as char)?,
            _ => write!(f, "\\{byte:02X}")?,
        }
    }
    f.write_char('"')
}

/// Returns `name` quoted only when needed.
pub fn quote_name(name: &str) -> String {
    let mut out = String::new();
    write_name(&mut out, name).expect("writing to String cannot fail");
    out
}

/// Decodes the contents of a quoted LLVM name (without the quotes).
pub fn unescape_name(text: &str) -> Option<String> {
    String::from_utf8(unescape_bytes(text)?).ok()
}

/// Decodes LLVM `\XX` and `\\` escapes from a lexed metadata identifier.
pub fn unescape_lexed_name(text: &str) -> String {
    decode_name_bytes(&unescape_lexed_bytes(text.as_bytes()))
}

/// Decodes the escapes of a lexed string as `UnEscapeLexed` does: `\\` and
/// `\XX`. Any other `\` stands for itself.
///
/// ensures: result.len() <= bytes.len()
/// invariant: out.len() + rest.len() <= bytes.len()
pub fn unescape_lexed_bytes(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut rest = bytes;
    while let Some((&first, tail)) = rest.split_first() {
        let (byte, next) = match *tail {
            [b'\\', ref tail @ ..] if first == b'\\' => (b'\\', tail),
            [high, low, ref tail @ ..] if first == b'\\' => {
                match (hex_value(high), hex_value(low)) {
                    (Some(high), Some(low)) => ((high << 4) | low, tail),
                    _ => (first, &rest[1..]),
                }
            }
            _ => (first, tail),
        };
        out.push(byte);
        rest = next;
    }
    out
}

/// Writes a metadata identifier using LLVM's `!name` escaping rules.
pub fn write_metadata_identifier(out: &mut String, name: &str) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let bytes = encode_name_bytes(name);
    let Some((&first, rest)) = bytes.split_first() else {
        out.push_str("<empty name> ");
        return;
    };
    if first.is_ascii_alphabetic() || matches!(first, b'-' | b'$' | b'.' | b'_') {
        out.push(first as char);
    } else {
        out.push('\\');
        out.push(HEX[usize::from(first >> 4)] as char);
        out.push(HEX[usize::from(first & 0xf)] as char);
    }
    for byte in rest {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'$' | b'.' | b'_') {
            out.push(*byte as char);
        } else {
            out.push('\\');
            out.push(HEX[usize::from(byte >> 4)] as char);
            out.push(HEX[usize::from(byte & 0xf)] as char);
        }
    }
}

/// Decodes LLVM `\XX` escapes to their underlying bytes.
pub fn unescape_bytes(text: &str) -> Option<Vec<u8>> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut idx = 0;
    while idx < bytes.len() {
        let byte = bytes[idx];
        if byte != b'\\' {
            out.push(byte);
            idx += 1;
            continue;
        }
        if idx + 1 >= bytes.len() {
            return None;
        }
        if bytes[idx + 1] == b'\\' {
            out.push(b'\\');
            idx += 2;
            continue;
        }
        let high = hex_value(bytes[idx + 1])?;
        if idx + 2 >= bytes.len() {
            return None;
        }
        let low = hex_value(bytes[idx + 2])?;
        out.push((high << 4) | low);
        idx += 3;
    }
    Some(out)
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// Decodes raw LLVM name bytes into a string that preserves every byte.
pub fn decode_name_bytes(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| *byte as char).collect()
}

/// Encodes a string produced by [`decode_name_bytes`] back to raw bytes.
///
/// Characters up to `U+00FF` represent one raw byte; wider characters are
/// UTF-8 encoded so direct callers can pass ordinary Rust strings.
pub fn encode_name_bytes(name: &str) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(name.len());
    let mut buffer = [0u8; 4];
    for ch in name.chars() {
        if ch as u32 <= 0xFF {
            bytes.push(ch as u8);
        } else {
            bytes.extend_from_slice(ch.encode_utf8(&mut buffer).as_bytes());
        }
    }
    bytes
}

/// Writes a byte string as an LLVM string literal, including quotes.
pub fn write_quoted_bytes(out: &mut String, bytes: &[u8]) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    out.push('"');
    for &byte in bytes {
        match byte {
            b'"' => out.push_str("\\22"),
            b'\\' => out.push_str("\\\\"),
            0x20..=0x7e => out.push(byte as char),
            _ => {
                out.push('\\');
                out.push(HEX[(byte >> 4) as usize] as char);
                out.push(HEX[(byte & 0x0f) as usize] as char);
            }
        }
    }
    out.push('"');
}

/// Formats a byte string as an LLVM string literal, including quotes.
pub fn quote_bytes(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() + 2);
    write_quoted_bytes(&mut out, bytes);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simple_names_are_not_quoted() {
        assert!(is_unquoted_name("main"));
        assert!(is_unquoted_name("llvm.memcpy"));
        assert!(is_unquoted_name("42"));
        assert!(!is_unquoted_name(""));
        assert!(!is_unquoted_name("a b"));
        assert!(!is_unquoted_name("1abc"));
    }

    #[test]
    fn quotes_and_escapes() {
        assert_eq!(quote_name("main"), "main");
        assert_eq!(quote_name("a b"), "\"a b\"");
        assert_eq!(quote_name("a\"b"), "\"a\\22b\"");
        assert_eq!(quote_name("a\\b"), "\"a\\\\b\"");
    }

    #[test]
    fn quotes_bytes_with_hex_escapes() {
        assert_eq!(quote_bytes(b"a\"b\\\x00\x1f"), "\"a\\22b\\\\\\00\\1F\"");
    }

    #[test]
    fn name_bytes_round_trip() {
        let bytes = [0x00, 0x41, 0x7f, 0x80, 0xff];
        assert_eq!(encode_name_bytes(&decode_name_bytes(&bytes)), bytes);
        assert_eq!(encode_name_bytes("α"), "α".as_bytes());
    }

    #[test]
    fn metadata_identifiers_decode_and_reencode_escapes() {
        assert_eq!(
            unescape_lexed_name(r"llvm\2Emodule.flags"),
            "llvm.module.flags"
        );
        assert_eq!(unescape_lexed_name(r"a\\b"), r"a\b");
        let mut out = String::new();
        write_metadata_identifier(&mut out, "llvm module.flags");
        assert_eq!(out, r"llvm\20module.flags");
        out.clear();
        write_metadata_identifier(&mut out, "1name");
        assert_eq!(out, r"\31name");
    }

    #[test]
    fn unescapes_quoted_names() {
        assert_eq!(unescape_name("a\\20b").as_deref(), Some("a b"));
        assert_eq!(unescape_name("a\\22b").as_deref(), Some("a\"b"));
        assert_eq!(unescape_name("bad\\2"), None);
        assert_eq!(unescape_name("bad\\zz"), None);
    }
}

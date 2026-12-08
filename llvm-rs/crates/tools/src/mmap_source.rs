//! Owned input files for the command-line tools.
//!
//! Named inputs are read into an owned buffer. Pipes and other non-regular
//! files have no reliable metadata length, and a private mapping of an
//! arbitrary path can still receive `SIGBUS` if another process truncates the
//! file, so the tools do not map caller-supplied paths.

use std::io;
use std::path::Path;

/// An owned copy of an input file's bytes.
pub struct MappedSource {
    bytes: Vec<u8>,
}

impl MappedSource {
    /// Reads `path` completely. This works for regular files and pipes.
    pub fn open(path: &Path) -> io::Result<Self> {
        Ok(Self {
            bytes: std::fs::read(path)?,
        })
    }

    /// Returns the source bytes.
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// Returns the source bytes as UTF-8 text.
    pub fn as_str(&self) -> Result<&str, core::str::Utf8Error> {
        core::str::from_utf8(&self.bytes)
    }

    /// Retained for callers that previously released mapped pages.
    pub fn release(&self, _upto: usize) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn temp_path(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "llvm-rust-source-{}-{:?}-{name}",
            std::process::id(),
            std::thread::current().id()
        ))
    }

    #[test]
    fn reads_non_utf8_binary_input() {
        let path = temp_path("binary");
        let bytes = [0xff, 0x00, 0x80, b'B', b'C'];
        {
            let mut file = std::fs::File::create(&path).unwrap();
            file.write_all(&bytes).unwrap();
        }
        let source = MappedSource::open(&path).unwrap();
        assert_eq!(source.as_bytes(), bytes);
        assert!(source.as_str().is_err());
        source.release(4096);
        assert_eq!(source.as_bytes(), bytes);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn reads_empty_file() {
        let path = temp_path("empty");
        std::fs::File::create(&path).unwrap();
        let source = MappedSource::open(&path).unwrap();
        assert!(source.as_bytes().is_empty());
        assert_eq!(source.as_str().unwrap(), "");
        std::fs::remove_file(path).unwrap();
    }
}

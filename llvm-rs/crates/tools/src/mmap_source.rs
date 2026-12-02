//! Read-only memory-mapped source files with page release.
//!
//! The parser reads text linearly. On the success path, pages behind the lexer
//! are never needed again, so the tool can release them with `madvise` and keep
//! peak RSS proportional to the live module rather than the input size.

use std::fs::File;
use std::io;
use std::path::Path;

#[cfg(all(unix, target_pointer_width = "64"))]
pub use imp::MappedSource;

#[cfg(all(unix, target_pointer_width = "64"))]
mod imp {
    use super::*;
    use core::cell::Cell;
    use core::ffi::c_void;
    use core::slice;
    use std::os::unix::io::AsRawFd;

    const PROT_READ: i32 = 1;
    const MAP_PRIVATE: i32 = 2;
    const MAP_FAILED: *mut c_void = usize::MAX as *mut c_void;
    const MADV_DONTNEED: i32 = 4;
    const PAGE: usize = 4096;

    unsafe extern "C" {
        fn mmap(
            addr: *mut c_void,
            len: usize,
            prot: i32,
            flags: i32,
            fd: i32,
            offset: i64,
        ) -> *mut c_void;
        fn munmap(addr: *mut c_void, len: usize) -> i32;
        fn madvise(addr: *mut c_void, len: usize, advice: i32) -> i32;
    }

    /// A read-only mapping of a source file.
    pub struct MappedSource {
        ptr: *mut u8,
        len: usize,
        released: Cell<usize>,
    }

    impl MappedSource {
        /// Maps `path`, or returns an empty mapping for an empty file.
        pub fn open(path: &Path) -> io::Result<Self> {
            let file = File::open(path)?;
            let len = file.metadata()?.len() as usize;
            if len == 0 {
                return Ok(Self {
                    ptr: core::ptr::null_mut(),
                    len: 0,
                    released: Cell::new(0),
                });
            }
            // SAFETY: the file descriptor is valid for this call, the mapping is
            // read-only and private, and `len` comes from the file metadata.
            let ptr = unsafe {
                mmap(
                    core::ptr::null_mut(),
                    len,
                    PROT_READ,
                    MAP_PRIVATE,
                    file.as_raw_fd(),
                    0,
                )
            };
            if ptr == MAP_FAILED {
                return Err(io::Error::last_os_error());
            }
            Ok(Self {
                ptr: ptr.cast(),
                len,
                released: Cell::new(0),
            })
        }

        /// Returns the mapped bytes.
        pub fn as_bytes(&self) -> &[u8] {
            if self.len == 0 {
                return &[];
            }
            // SAFETY: `ptr` is a live read-only mapping of `len` bytes.
            unsafe { slice::from_raw_parts(self.ptr, self.len) }
        }

        /// Returns the mapped bytes as UTF-8 text.
        pub fn as_str(&self) -> Result<&str, core::str::Utf8Error> {
            core::str::from_utf8(self.as_bytes())
        }

        /// Releases mapped pages below `upto` back to the kernel.
        ///
        /// Later reads re-fault the pages from the file, so this is safe while
        /// the parser still holds spans into the mapping.
        pub fn release(&self, upto: usize) {
            let end = upto.min(self.len) & !(PAGE - 1);
            let start = self.released.get();
            if end <= start {
                return;
            }
            // SAFETY: both ends are page-aligned inside the mapping, and the
            // advice only discards clean file-backed pages.
            unsafe {
                madvise(
                    self.ptr.add(start).cast::<c_void>(),
                    end - start,
                    MADV_DONTNEED,
                );
            }
            self.released.set(end);
        }
    }

    impl Drop for MappedSource {
        fn drop(&mut self) {
            if self.len != 0 {
                // SAFETY: `ptr` and `len` describe the mapping created above.
                unsafe {
                    munmap(self.ptr.cast::<c_void>(), self.len);
                }
            }
        }
    }
}

#[cfg(not(all(unix, target_pointer_width = "64")))]
pub use fallback::MappedSource;

#[cfg(not(all(unix, target_pointer_width = "64")))]
mod fallback {
    use super::*;

    /// Owned source text on platforms without the page-release path.
    pub struct MappedSource {
        text: String,
    }

    impl MappedSource {
        pub fn open(path: &Path) -> io::Result<Self> {
            Ok(Self {
                text: std::fs::read_to_string(path)?,
            })
        }

        pub fn as_bytes(&self) -> &[u8] {
            self.text.as_bytes()
        }

        pub fn as_str(&self) -> Result<&str, core::str::Utf8Error> {
            Ok(&self.text)
        }

        pub fn release(&self, _upto: usize) {}
    }
}

#[cfg(all(test, unix, target_pointer_width = "64"))]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn releases_pages_without_losing_contents() {
        let path = std::env::temp_dir().join(format!(
            "llvm-rust-mmap-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let text = "a".repeat(3 * 4096) + "tail";
        {
            let mut file = File::create(&path).unwrap();
            file.write_all(text.as_bytes()).unwrap();
        }
        let source = MappedSource::open(&path).unwrap();
        assert_eq!(source.as_str().unwrap(), text);
        source.release(2 * 4096);
        assert_eq!(source.as_str().unwrap(), text);
        drop(source);
        std::fs::remove_file(path).unwrap();
    }
}

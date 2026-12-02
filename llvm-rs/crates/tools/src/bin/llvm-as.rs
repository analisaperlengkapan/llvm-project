use std::env;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::exit;

use llvm_rust_bitcode::{WriteOptions, write_bitcode_to_file, write_bitcode_with_options};
use llvm_rust_ir::{ParseOptions, parse_module_with_release, verify_module};
use llvm_rust_support::{Error, Result};
use llvm_rust_tools::mmap_source::MappedSource;

fn main() {
    if let Err(error) = run() {
        eprintln!("{error}");
        exit(1);
    }
}

fn is_regular_file(path: &str) -> bool {
    fs::metadata(path)
        .map(|metadata| metadata.file_type().is_file())
        .unwrap_or(true)
}

fn write_regular_output(path: &Path, write: impl FnOnce(File) -> Result<()>) -> Result<()> {
    let (temporary, file) = create_temporary_sibling(path)?;
    let result = write(file).and_then(|()| {
        fs::rename(&temporary, path)?;
        Ok(())
    });
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

fn create_temporary_sibling(path: &Path) -> Result<(PathBuf, File)> {
    let name = path
        .file_name()
        .ok_or_else(|| Error::io("output path has no file name"))?;
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    for attempt in 0..100 {
        let temporary = parent.join(format!(
            ".{}.tmp.{}.{attempt}",
            name.to_string_lossy(),
            std::process::id()
        ));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
        {
            Ok(file) => return Ok((temporary, file)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error.into()),
        }
    }
    Err(Error::io("could not create a temporary output file"))
}

fn run() -> Result<()> {
    let mut input = None;
    let mut output = None;
    let mut llvm19 = false;
    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-o" => {
                output = Some(
                    args.next()
                        .ok_or_else(|| Error::io("missing argument to -o"))?,
                );
            }
            "--llvm19" => llvm19 = true,
            "-h" | "--help" => {
                println!("usage: llvm-as-rust [--llvm19] [input.ll] [-o output.bc]");
                return Ok(());
            }
            other if other.starts_with('-') => {
                return Err(Error::io(format!("unknown option `{other}`")));
            }
            other => input = Some(other.to_string()),
        }
    }

    let (path, owned_source, mapped) = match input {
        Some(path) => {
            let mapped = MappedSource::open(Path::new(&path))?;
            (path, None, Some(mapped))
        }
        None => {
            let mut source = String::new();
            io::stdin().read_to_string(&mut source)?;
            ("<stdin>".to_string(), Some(source), None)
        }
    };
    let source = match &mapped {
        Some(mapped) => mapped
            .as_str()
            .map_err(|_| Error::io("source is not valid UTF-8"))?,
        None => owned_source.as_deref().expect("stdin source"),
    };

    let mut module = parse_module_with_release(
        source,
        ParseOptions {
            llvm19_compat: llvm19,
        },
        |consumed| {
            if let Some(mapped) = &mapped {
                mapped.release(consumed);
            }
        },
    )
    .map_err(|error| Error::parse(error.render(&path, source)))?;
    // Streaming pays a seek per block-size patch; keep small outputs in memory.
    let stream_output = source.len() >= 2 * 1024 * 1024;
    drop(mapped);
    drop(owned_source);
    if let Err(errors) = verify_module(&module) {
        for error in &errors {
            eprintln!("{}: {}", path, error.message);
        }
        return Err(Error::verify("module failed verification"));
    }
    let options = WriteOptions {
        llvm19_compat: llvm19,
    };
    match output.as_deref() {
        Some(path) if path != "-" && is_regular_file(path) => {
            write_regular_output(Path::new(path), |file| {
                if stream_output {
                    write_bitcode_to_file(&mut module, options, file)
                } else {
                    let bytes = write_bitcode_with_options(&mut module, options)?;
                    let mut file = file;
                    file.write_all(&bytes)?;
                    file.flush()?;
                    Ok(())
                }
            })?;
        }
        Some(path) if path != "-" => {
            let bytes = write_bitcode_with_options(&mut module, options)?;
            let mut file = OpenOptions::new().write(true).open(path)?;
            file.write_all(&bytes)?;
            file.flush()?;
        }
        _ => {
            let bytes = write_bitcode_with_options(&mut module, options)?;
            io::stdout().write_all(&bytes)?;
        }
    }
    io::stdout().flush()?;
    // The process is exiting; let the kernel reclaim the module and output
    // allocations instead of walking hundreds of thousands of arena entries.
    std::process::exit(0);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "llvm-rust-as-{}-{:?}-{name}",
            std::process::id(),
            std::thread::current().id()
        ))
    }

    #[test]
    fn failed_output_write_preserves_existing_file() {
        let path = temp_path("preserve");
        fs::write(&path, b"old bitcode").unwrap();
        let result = write_regular_output(&path, |mut file| {
            file.write_all(b"partial").unwrap();
            Err(Error::io("simulated encoder failure"))
        });
        assert!(result.is_err());
        assert_eq!(fs::read(&path).unwrap(), b"old bitcode");
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn writer_error_preserves_existing_file() {
        let path = temp_path("encoding");
        fs::write(&path, b"old bitcode").unwrap();
        let mut source = String::from("declare ptr @allocate(i64 allocalign)\n");
        for index in 0..2000 {
            source.push_str(&format!(
                "define void @f{index}() {{\nentry:\n  ret void\n}}\n"
            ));
        }
        let mut module = llvm_rust_ir::parse_module(&source).expect("parse module");
        let result = write_regular_output(&path, |file| {
            write_bitcode_to_file(&mut module, WriteOptions::default(), file)
        });
        assert!(result.is_err());
        assert_eq!(fs::read(&path).unwrap(), b"old bitcode");
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn successful_output_replaces_existing_file() {
        let path = temp_path("replace");
        fs::write(&path, b"old").unwrap();
        write_regular_output(&path, |mut file| {
            file.write_all(b"new")?;
            file.flush()?;
            Ok(())
        })
        .unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"new");
        fs::remove_file(path).unwrap();
    }
}

use std::env;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::exit;

use llvm_rust_bitcode::{WriteOptions, write_bitcode_to_file, write_bitcode_with_options};
use llvm_rust_ir::{Module, ParseOptions, parse_module_with_release, verify_module};
use llvm_rust_support::{Error, Result};
use llvm_rust_tools::mmap_source::MappedSource;

fn main() {
    if let Err(error) = run() {
        eprintln!("{error}");
        exit(1);
    }
}

fn is_descriptor_path(path: &Path) -> bool {
    let path = path.to_string_lossy();
    matches!(
        path.as_ref(),
        "/dev/stdout"
            | "/dev/stderr"
            | "/dev/fd/1"
            | "/dev/fd/2"
            | "/proc/self/fd/1"
            | "/proc/self/fd/2"
    ) || path.starts_with("/dev/fd/")
        || path.starts_with("/proc/self/fd/")
}

#[cfg(unix)]
fn has_multiple_links(metadata: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    metadata.nlink() > 1
}

#[cfg(not(unix))]
fn has_multiple_links(_metadata: &fs::Metadata) -> bool {
    false
}

#[cfg(unix)]
fn replacement_permissions(metadata: &fs::Metadata) -> fs::Permissions {
    use std::os::unix::fs::PermissionsExt;
    fs::Permissions::from_mode(metadata.permissions().mode() & 0o777)
}

#[cfg(not(unix))]
fn replacement_permissions(metadata: &fs::Metadata) -> fs::Permissions {
    metadata.permissions()
}

fn ensure_existing_writable(path: &Path) -> Result<()> {
    let file = OpenOptions::new().write(true).open(path)?;
    drop(file);
    Ok(())
}

fn write_through_existing(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    if file.metadata()?.is_file() {
        file.set_len(0)?;
    }
    file.write_all(bytes)?;
    file.flush()?;
    Ok(())
}

fn encode_output(module: &mut Module, options: WriteOptions) -> Result<Vec<u8>> {
    write_bitcode_with_options(module, options)
}

fn write_atomic_output(
    path: &Path,
    temporary: PathBuf,
    file: File,
    module: &mut Module,
    options: WriteOptions,
    stream_output: bool,
    existing: Option<&fs::Metadata>,
) -> Result<()> {
    if let Some(metadata) = existing
        && let Err(error) = fs::set_permissions(&temporary, replacement_permissions(metadata))
    {
        let _ = fs::remove_file(&temporary);
        return Err(error.into());
    }
    let result = if stream_output {
        write_bitcode_to_file(module, options, file)
    } else {
        encode_output(module, options).and_then(|bytes| {
            let mut file = file;
            file.write_all(&bytes)?;
            file.flush()?;
            Ok(())
        })
    }
    .and_then(|()| {
        fs::rename(&temporary, path)?;
        Ok(())
    });
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

fn write_output(
    path: &Path,
    module: &mut Module,
    options: WriteOptions,
    stream_output: bool,
) -> Result<()> {
    let metadata = fs::metadata(path).ok();
    let symlink = fs::symlink_metadata(path)
        .map(|metadata| metadata.file_type().is_symlink())
        .unwrap_or(false);
    let preserve_inode = is_descriptor_path(path)
        || symlink
        || metadata
            .as_ref()
            .is_some_and(|metadata| !metadata.is_file() || has_multiple_links(metadata));
    if preserve_inode {
        let bytes = encode_output(module, options)?;
        return write_through_existing(path, &bytes);
    }
    if metadata.as_ref().is_some_and(fs::Metadata::is_file) {
        // Renaming over a read-only file succeeds when the directory is
        // writable, so check the destination itself before staging.
        ensure_existing_writable(path)?;
    }

    match create_temporary_sibling(path) {
        Ok((temporary, file)) => write_atomic_output(
            path,
            temporary,
            file,
            module,
            options,
            stream_output,
            metadata.as_ref(),
        ),
        Err(staging_error) => {
            if metadata.as_ref().is_some_and(fs::Metadata::is_file) {
                let bytes = encode_output(module, options)?;
                write_through_existing(path, &bytes)
            } else {
                Err(staging_error)
            }
        }
    }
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
        Some(path) if path != "-" => {
            write_output(Path::new(path), &mut module, options, stream_output)?;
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

    fn valid_module() -> Module {
        llvm_rust_ir::parse_module("define void @f() {\nentry:\n  ret void\n}\n")
            .expect("parse module")
    }

    fn invalid_module() -> Module {
        let mut source = String::from("declare void @allocate() captures(none)\n");
        for index in 0..2000 {
            source.push_str(&format!(
                "define void @f{index}() {{\nentry:\n  ret void\n}}\n"
            ));
        }
        llvm_rust_ir::parse_module(&source).expect("parse module")
    }

    fn assert_no_staging_files(directory: &Path) {
        let entries: Vec<_> = fs::read_dir(directory)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(
            entries,
            vec![std::ffi::OsString::from("out.bc")],
            "{entries:?}"
        );
    }

    fn failed_write_preserves_output(stream_output: bool) {
        let directory = temp_path("encoding-dir");
        fs::create_dir(&directory).unwrap();
        let path = directory.join("out.bc");
        fs::write(&path, b"old bitcode").unwrap();
        let result = write_output(
            &path,
            &mut invalid_module(),
            WriteOptions::default(),
            stream_output,
        );
        assert!(result.is_err());
        assert_eq!(fs::read(&path).unwrap(), b"old bitcode");
        assert_no_staging_files(&directory);
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn writer_error_preserves_existing_file() {
        failed_write_preserves_output(false);
    }

    #[test]
    fn streaming_writer_error_preserves_existing_file() {
        failed_write_preserves_output(true);
    }

    #[test]
    fn successful_output_replaces_existing_file() {
        let path = temp_path("replace");
        fs::write(&path, b"old").unwrap();
        write_output(&path, &mut valid_module(), WriteOptions::default(), false).unwrap();
        assert!(fs::read(&path).unwrap().starts_with(b"BC\xc0\xde"));
        fs::remove_file(path).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn symlink_output_updates_target_and_keeps_link() {
        use std::os::unix::fs::symlink;

        let directory = temp_path("symlink-dir");
        fs::create_dir(&directory).unwrap();
        let target = directory.join("target.bc");
        let link = directory.join("current.bc");
        fs::write(&target, b"old").unwrap();
        symlink("target.bc", &link).unwrap();

        write_output(&link, &mut valid_module(), WriteOptions::default(), false)
            .expect("write through symlink");

        assert!(
            fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert!(fs::read(&target).unwrap().starts_with(b"BC\xc0\xde"));
        assert_eq!(fs::read(&link).unwrap(), fs::read(&target).unwrap());
        fs::remove_dir_all(directory).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn hard_link_output_updates_all_names() {
        let directory = temp_path("hardlink-dir");
        fs::create_dir(&directory).unwrap();
        let first = directory.join("first.bc");
        let second = directory.join("second.bc");
        fs::write(&first, b"old").unwrap();
        fs::hard_link(&first, &second).unwrap();

        write_output(&first, &mut valid_module(), WriteOptions::default(), false)
            .expect("write through hard link");

        assert_eq!(fs::read(&first).unwrap(), fs::read(&second).unwrap());
        assert!(fs::read(&second).unwrap().starts_with(b"BC\xc0\xde"));
        fs::remove_dir_all(directory).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn atomic_output_preserves_existing_permissions() {
        use std::os::unix::fs::PermissionsExt;

        let path = temp_path("permissions");
        fs::write(&path, b"old").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();

        write_output(&path, &mut valid_module(), WriteOptions::default(), false).unwrap();

        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o640);
        fs::remove_file(path).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn read_only_output_is_not_replaced() {
        use std::os::unix::fs::PermissionsExt;

        let directory = temp_path("read-only-file");
        fs::create_dir(&directory).unwrap();
        let path = directory.join("out.bc");
        fs::write(&path, b"old bitcode").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o444)).unwrap();
        if OpenOptions::new().write(true).open(&path).is_ok() {
            fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
            fs::remove_dir_all(directory).unwrap();
            return;
        }

        let result = write_output(&path, &mut valid_module(), WriteOptions::default(), false);

        assert!(result.is_err());
        assert_eq!(fs::read(&path).unwrap(), b"old bitcode");
        assert_no_staging_files(&directory);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        fs::remove_dir_all(directory).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn existing_file_in_read_only_directory_is_updated() {
        use std::os::unix::fs::PermissionsExt;

        let directory = temp_path("protected-dir");
        fs::create_dir(&directory).unwrap();
        let path = directory.join("out.bc");
        fs::write(&path, b"old").unwrap();
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o555)).unwrap();

        let result = write_output(&path, &mut valid_module(), WriteOptions::default(), false);

        fs::set_permissions(&directory, fs::Permissions::from_mode(0o755)).unwrap();
        result.expect("fallback write must update the existing file");
        assert!(fs::read(&path).unwrap().starts_with(b"BC\xc0\xde"));
        fs::remove_dir_all(directory).unwrap();
    }
}

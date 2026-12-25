use std::env;
use std::fs::{self, File, OpenOptions};
use std::io::{self, IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::process::exit;

use llvm_rust_bitcode::{write_bitcode, write_bitcode_to_file};
use llvm_rust_ir::{
    DebugInfoUpgrade, Module, parse_module_without_debug_info_upgrade, print_module_chunks,
};
use llvm_rust_support::{Error, Result};
use llvm_rust_tools::cli::{self, Spec};
use llvm_rust_tools::diag;
use llvm_rust_tools::mmap_source::MappedSource;
use llvm_rust_tools::parallel::parse_module_parallel_without_debug_info_upgrade;
use llvm_rust_tools::verify::verify_module_parallel;

const SPECS: &[Spec] = &[
    Spec::value("o"),
    Spec::flag("f"),
    Spec::flag("disable-output"),
    Spec::flag("d"),
    Spec::flag("disable-verify"),
];

const USAGE: &str = "OVERVIEW: llvm .ll -> .bc assembler

USAGE: llvm-as [options] <input .ll file>

OPTIONS:
  -d               - Print assembly as parsed
  --disable-output - Disable output
  --disable-verify - Do not run verifier on input LLVM (dangerous!)
  -f               - Enable binary output on terminals
  -o <filename>    - Override output filename
";

fn main() {
    let argv0 = env::args().next().unwrap_or_else(|| "llvm-as".to_string());
    if let Err(message) = run(&argv0) {
        eprint!("{message}");
        exit(1);
    }
}

/// `std::io::Error` text without Rust's ` (os error N)` suffix, which is what
/// LLVM's `std::error_code::message()` prints.
fn io_message(error: &io::Error) -> String {
    let text = error.to_string();
    match text.find(" (os error ") {
        Some(index) => text[..index].to_string(),
        None => text,
    }
}

/// An output-side failure, printed like `errs() << EC.message()`.
fn output_failure(error: Error) -> String {
    let message = error.message;
    let message = match message.find(" (os error ") {
        Some(index) => message[..index].to_string(),
        None => message,
    };
    format!("{message}\n")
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

fn encode_output(module: &mut Module) -> Result<Vec<u8>> {
    write_bitcode(module)
}

fn write_atomic_output(
    path: &Path,
    temporary: PathBuf,
    file: File,
    module: &mut Module,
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
        write_bitcode_to_file(module, file)
    } else {
        encode_output(module).and_then(|bytes| {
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

fn write_output(path: &Path, module: &mut Module, stream_output: bool) -> Result<()> {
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
        let bytes = encode_output(module)?;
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
            stream_output,
            metadata.as_ref(),
        ),
        Err(staging_error) => {
            if metadata.as_ref().is_some_and(fs::Metadata::is_file) {
                let bytes = encode_output(module)?;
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

fn run(argv0: &str) -> std::result::Result<(), String> {
    let args = cli::parse(argv0, env::args().skip(1), SPECS, Some(1))
        .map_err(|message| format!("{message}\n"))?;
    if args.help {
        print!("{USAGE}");
        return Ok(());
    }
    let input = args.positionals.first().cloned().filter(|path| path != "-");
    let buffer = diag::buffer_name(input.as_deref()).to_string();

    let (owned_source, mapped) = match &input {
        Some(path) => {
            let mapped = MappedSource::open(Path::new(path)).map_err(|error| {
                format!(
                    "{argv0}: {buffer}: error: Could not open input file: {}\n",
                    io_message(&error)
                )
            })?;
            (None, Some(mapped))
        }
        None => {
            let mut source = String::new();
            io::stdin().read_to_string(&mut source).map_err(|error| {
                format!(
                    "{argv0}: {buffer}: error: Could not open input file: {}\n",
                    io_message(&error)
                )
            })?;
            (Some(source), None)
        }
    };
    let source = match &mapped {
        Some(mapped) => mapped
            .as_str()
            .map_err(|_| format!("{argv0}: {buffer}: error: source is not valid UTF-8\n"))?,
        None => owned_source.as_deref().expect("stdin source"),
    };

    // The parallel parser pays a split and metadata-merge cost that only
    // large modules amortize; ordinary modules parse faster on one thread.
    let mut module = if source.len() >= 8 * 1024 * 1024 {
        parse_module_parallel_without_debug_info_upgrade(source)
    } else {
        parse_module_without_debug_info_upgrade(source)
    }
    .map_err(|error| diag::render_source_error(argv0, &buffer, source, &error))?;
    if let Some(mapped) = &mapped {
        mapped.release(source.len());
    }
    // C++ creates the module with the buffer name as its identifier and
    // source file name: the input path, or `<stdin>`. An explicit
    // `source_filename`, even an empty one, wins.
    if module.source_filename.is_none() {
        module.source_filename = Some(buffer.clone());
    }
    // Streaming pays a seek per block-size patch; keep small outputs in memory.
    let stream_output = source.len() >= 32 * 1024 * 1024;
    drop(mapped);
    drop(owned_source);
    module.cache_metadata_liveness();
    // LLParser runs `UpgradeDebugInfo` at the end of the module, unless
    // llvm-as is given `-disable-verify`; llvm-as then verifies the result.
    let verify = !args.flag("disable-verify");
    let mut verified = false;
    if verify {
        match module.upgrade_debug_info(verify_module_parallel) {
            DebugInfoUpgrade::Verified => verified = true,
            DebugInfoUpgrade::Unchanged => {}
            DebugInfoUpgrade::Broken(errors) => {
                let mut message = verifier_messages(&errors);
                message.push_str("LLVM ERROR: Broken module found, compilation aborted!\n");
                eprint!("{message}");
                // `report_fatal_error` aborts.
                std::process::abort();
            }
            DebugInfoUpgrade::InvalidDebugInfo(errors) => {
                let mut message = verifier_messages(&errors);
                message.push_str(&format!(
                    "warning: ignoring invalid debug info in {buffer}\n"
                ));
                eprint!("{message}");
            }
            DebugInfoUpgrade::InvalidVersion(version) => {
                eprintln!(
                    "warning: ignoring debug info with an invalid version ({version}) in {buffer}"
                );
            }
        }
    }
    if verify
        && !verified
        && let Err(errors) = verify_module_parallel(&module)
    {
        return Err(format!(
            "{argv0}: assembly parsed, but does not verify as correct!\n{}",
            verifier_messages(&errors)
        ));
    }
    if args.flag("d") {
        let mut text = String::from("Here's the assembly:\n");
        // AssemblyWriter::printModule: the module identifier, which llvm-as
        // sets to the buffer name, unless empty or spanning lines.
        if !buffer.is_empty() && !buffer.contains('\n') {
            text.push_str(&format!("; ModuleID = '{buffer}'\n"));
        }
        print_module_chunks(&module, &mut |chunk| {
            text.push_str(chunk);
            Ok(())
        })
        .map_err(|error| format!("{}\n", io_message(&error)))?;
        eprint!("{text}");
    }
    if args.flag("disable-output") {
        // As below: exit without dropping the module.
        std::process::exit(0);
    }

    let output = match args.value("o") {
        Some(path) if !path.is_empty() => path.to_string(),
        _ => match &input {
            Some(path) => cli::derive_output_name(path, ".ll", ".bc"),
            None => "-".to_string(),
        },
    };
    if output == "-" {
        if !args.flag("f") && io::stdout().is_terminal() {
            eprint!("{BITCODE_TO_CONSOLE}");
            std::process::exit(0);
        }
        let bytes = write_bitcode(&mut module).map_err(output_failure)?;
        let mut stdout = io::stdout().lock();
        stdout
            .write_all(&bytes)
            .and_then(|()| stdout.flush())
            .map_err(|error| format!("{}\n", io_message(&error)))?;
    } else {
        write_output(Path::new(&output), &mut module, stream_output).map_err(output_failure)?;
    }
    // The process is exiting; let the kernel reclaim the module and output
    // allocations instead of walking hundreds of thousands of arena entries.
    std::process::exit(0);
}

/// Each verifier message and the values printed after it, a line each.
fn verifier_messages(errors: &[Error]) -> String {
    let mut message = String::new();
    for error in errors {
        message.push_str(&error.message);
        message.push('\n');
        for note in &error.notes {
            message.push_str(note);
            message.push('\n');
        }
    }
    message
}

/// `CheckBitcodeOutputToConsole` (llvm/lib/Support/SystemUtils.cpp).
const BITCODE_TO_CONSOLE: &str = "WARNING: You're attempting to print out a bitcode file.
This is inadvisable as it may cause display problems. If
you REALLY want to taste LLVM bitcode first-hand, you
can force output with the `-f' option.

";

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
        let mut source = String::from("declare void @allocate() #0\n");
        for index in 0..2000 {
            source.push_str(&format!(
                "define void @f{index}() {{\nentry:\n  ret void\n}}\n"
            ));
        }
        source.push_str("attributes #0 = { nounwind }\n");
        let mut module = llvm_rust_ir::parse_module(&source).expect("parse module");
        // A group the writer cannot encode; the parser never builds one.
        module.update_attr_groups(|groups| groups[0].1 = "nounwind)".to_string());
        module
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
        let result = write_output(&path, &mut invalid_module(), stream_output);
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
        write_output(&path, &mut valid_module(), false).unwrap();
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

        write_output(&link, &mut valid_module(), false).expect("write through symlink");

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

        write_output(&first, &mut valid_module(), false).expect("write through hard link");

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

        write_output(&path, &mut valid_module(), false).unwrap();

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

        let result = write_output(&path, &mut valid_module(), false);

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

        let result = write_output(&path, &mut valid_module(), false);

        fs::set_permissions(&directory, fs::Permissions::from_mode(0o755)).unwrap();
        result.expect("fallback write must update the existing file");
        assert!(fs::read(&path).unwrap().starts_with(b"BC\xc0\xde"));
        fs::remove_dir_all(directory).unwrap();
    }
}

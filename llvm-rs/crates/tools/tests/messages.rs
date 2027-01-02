//! What `llvm-as-rust` says about the sources in `tests/messages`, against
//! what C++ llvm-as said when `utils/rust-native/rn_messages.py --update` ran.

use std::fmt::Write;
use std::path::PathBuf;
use std::process::Command;

/// The text with the metadata nodes numbered in the order of their names, as
/// `rn_messages.py` writes it.
fn renumber(said: &str) -> String {
    let mut parts = said.split('!');
    let mut renumbered = parts.next().unwrap_or_default().to_owned();
    let mut known = Vec::new();
    for part in parts {
        let rest = part.trim_start_matches(|digit: char| digit.is_ascii_digit());
        let number = &part[..part.len() - rest.len()];
        renumbered.push('!');
        if !number.is_empty() {
            let index = known.iter().position(|name| *name == number);
            let index = index.unwrap_or_else(|| {
                known.push(number);
                known.len() - 1
            });
            let _ = write!(renumbered, "{index}");
        }
        renumbered.push_str(rest);
    }
    renumbered
}

fn check(file: &str) {
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let path = manifest.join("../../tests/messages").join(file);
    let text = std::fs::read_to_string(path).expect("read the cases");
    let tool = env!("CARGO_BIN_EXE_llvm-as-rust");
    let input = std::env::temp_dir().join(format!("messages-{}-{file}.ll", std::process::id()));
    let place = format!("{}:", input.display());
    let mut wrong = String::new();
    let mut count = 0;
    for case in text.split("\n>>> ") {
        let (name, rest) = case.split_once('\n').expect("a name");
        let (source, expected) = rest.split_once("<<<\n").expect("an expected text");
        std::fs::write(&input, source).expect("write the source");
        let output = Command::new(tool)
            .arg(&input)
            .args(["-o", "/dev/null"])
            .output()
            .expect("run llvm-as-rust");
        let said = match output.status.code() {
            Some(0) => "ok".to_owned(),
            Some(1) => String::from_utf8_lossy(&output.stderr)
                .replace(&format!("{tool}: "), "")
                .replace(&place, "")
                .replace(&*input.to_string_lossy(), "case.ll"),
            _ => format!("{}", output.status),
        };
        let said = if said.contains("does not verify") {
            renumber(&said)
        } else {
            said
        };
        count += 1;
        if said.trim_end() != expected.trim_end() {
            let _ = write!(wrong, "{name}\n  C++:\n{expected}\n  Rust:\n{said}\n");
        }
    }
    std::fs::remove_file(&input).expect("remove the source");
    assert!(count > 20, "{file} has {count} cases");
    assert!(wrong.is_empty(), "{wrong}");
}

#[test]
fn types() {
    check("types.txt");
}

#[test]
fn names() {
    check("names.txt");
}

#[test]
fn operands() {
    check("operands.txt");
}

#[test]
fn block_addresses() {
    check("block-addresses.txt");
}

#[test]
fn aliases() {
    check("aliases.txt");
}

#[test]
fn constants() {
    check("constants.txt");
}

#[test]
fn comdats_and_metadata() {
    check("comdats-and-metadata.txt");
}

#[test]
fn instructions() {
    check("instructions.txt");
}

#[test]
fn verifier_calls() {
    check("verifier-calls.txt");
}

#[test]
fn verifier_gc() {
    check("verifier-gc.txt");
}

#[test]
fn verifier_intrinsics() {
    check("verifier-intrinsics.txt");
}

#[test]
fn verifier_tbaa() {
    check("verifier-tbaa.txt");
}

#[test]
fn verifier_metadata() {
    check("verifier-metadata.txt");
}

#[test]
fn verifier_global_metadata() {
    check("verifier-global-metadata.txt");
}

#[test]
fn verifier_module_metadata() {
    check("verifier-module-metadata.txt");
}

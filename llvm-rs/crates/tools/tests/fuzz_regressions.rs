//! Rule R7: every crash the fuzzers find becomes a test. This replays each
//! file in `llvm-rs/fuzz/regressions/<target>/` through the harness of that
//! target (`llvm_rust_tools::fuzz`), with the stable toolchain.

use std::fs;
use std::path::Path;

#[test]
fn fuzz_regressions_stay_fixed() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/regressions");
    let mut replayed = 0;
    for (target, harness) in llvm_rust_tools::fuzz::TARGETS {
        let Ok(entries) = fs::read_dir(root.join(target)) else {
            continue;
        };
        let mut paths: Vec<_> = entries
            .map(|entry| entry.expect("read the regressions directory").path())
            .filter(|path| path.is_file())
            .collect();
        paths.sort();
        for path in paths {
            let data = fs::read(&path).expect("read a regression input");
            // On a panic, this names the input.
            eprintln!("replaying {target}: {}", path.display());
            harness(&data);
            replayed += 1;
        }
    }
    eprintln!("replayed {replayed} fuzz regressions");
}

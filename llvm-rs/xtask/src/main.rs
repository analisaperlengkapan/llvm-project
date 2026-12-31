//! `cargo xtask <command>`: developer commands for the rust-native branch.
//!
//! Every gate in `/AGENTS.md` (rule R2) has a command here, so agents and CI
//! run exactly the same steps. The heavy lifting for lit, benchmarks, the tree
//! audit and the upstream delta lives in `utils/rust-native/*.py` because it
//! drives LLVM's Python-based lit and git.

use std::env;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

const USAGE: &str = "\
usage: cargo xtask <command> [args]

  ci [--rust-only]  fmt --check, clippy -D warnings, tests, determinism; also
                  the Python unit tests, tree audit, documents, policy and
                  progress report unless --rust-only
  oracle [assert|perf]  configure and build the C++ oracle (build/oracle-assert,
                  build/oracle-perf; both by default). RN_ORACLE_LINK_JOBS
                  sets parallel links (default 12; use 2 on a 16 GB machine)
  diff            differential corpus against build/oracle-assert
  lit [args]      unmodified llvm/test with Rust tools swapped in (rn_lit.py;
                  --check [--synced]/--update)
  sweep [args]    every IR file in llvm/test through llvm-as | llvm-dis, against
                  build/oracle-assert (rn_sweep.py; --check [--synced]/--update,
                  --show STATE)
  dist            the tools as they ship, in <target>/dist: the `dist` profile,
                  linked again with the functions a run enters next to each
                  other (rn_layout.py, ADR-0011)
  bench [--revision REV]... [args]  full benchmark against build/oracle-perf
                  (ADR-0011, rn_bench.py): every input of
                  utils/rust-native/bench-inputs, the working tree and each
                  REV built as `dist` builds it, and the C++ tools laid out
                  the same way; --update writes
                  docs/rust-native/status/perf-baseline.{json,md}
  perf-guard <rev> [--report DIR]  rule R2 (ADR-0011): instructions, peak
                  heap and peak RSS of the guard inputs, tools at <rev> vs the
                  working tree, both built as `dist` builds them (rn_perf_guard.py;
                  needs valgrind and build/oracle-assert); DIR gets the JSON
                  and Markdown reports
  scale [--cxx] [args]  every tool linear in its input: each of ~170 shapes at N
                  and 8N (rn_scale.py; --check fails on more than 8x growth, needs
                  valgrind to count what is too fast to time and to tell slow
                  memory from more work;
                  --cxx adds C++ columns from build/oracle-perf)
  determinism     same output twice and with 1 vs N threads
  fuzz [target|all] [--seconds N] [--jobs N] [--keep-going] [--minimize FILE]
                  cargo-fuzz targets in llvm-rs/fuzz (rule R7), seeded from
                  llvm/test and tests/corpus; output in build/fuzz. --keep-going
                  collects every crash instead of stopping at the first. Needs
                  cargo-fuzz and the nightly in fuzz/rust-toolchain.toml
  audit           tree layout and rule R1 (audit_tree.py)
  upstream-delta [args]  upstream commits to port (upstream_delta.py; --write)
  progress [args]  how far the open milestone is, from docs/rust-native/status
                  (rn_progress.py; --check/--update). Every command above that
                  records a status file (--update, --write) updates it, too
  docs --check|--update  the documents against what they describe: generated
                  tables, links, commands and status files (rn_docs.py)
";

/// Tools the oracle must provide for lit, the differential check and the benchmarks.
const PERF_TOOLS: &[&str] = &[
    "llvm-as",
    "llvm-dis",
    "llvm-bcanalyzer",
    "opt",
    "llc",
    "llvm-mc",
];

fn main() -> ExitCode {
    let mut args = env::args_os().skip(1);
    let Some(command) = args.next() else {
        eprint!("{USAGE}");
        return ExitCode::FAILURE;
    };
    let rest: Vec<OsString> = args.collect();
    let result = match command.to_str().unwrap_or("") {
        "ci" => ci(&rest),
        "oracle" => oracle(&rest),
        "diff" => diff(),
        "lit" => lit(&rest),
        "sweep" => sweep(&rest),
        "dist" => dist(),
        "bench" => bench(&rest),
        "perf-guard" => perf_guard(&rest),
        "scale" => scale(&rest),
        "determinism" => determinism(),
        "fuzz" => fuzz(&rest),
        "audit" => python("audit_tree.py", &rest),
        "upstream-delta" => python("upstream_delta.py", &rest),
        "progress" => python("rn_progress.py", &rest),
        "docs" => python("rn_docs.py", &rest),
        "help" | "-h" | "--help" => {
            print!("{USAGE}");
            Ok(())
        }
        other => Err(format!("unknown command `{other}`\n{USAGE}")),
    };
    let result = match result {
        Ok(()) if records_status(&command, &rest) => python("rn_progress.py", &["--update".into()]),
        result => result,
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("xtask: {message}");
            ExitCode::FAILURE
        }
    }
}

type Result<T = ()> = std::result::Result<T, String>;

/// Whether a command writes a file that status/progress.md depends on.
fn records_status(command: &OsStr, args: &[OsString]) -> bool {
    command != "progress" && args.iter().any(|arg| arg == "--update" || arg == "--write")
}

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask lives in llvm-rs/xtask")
        .to_path_buf()
}

fn repo_root() -> PathBuf {
    workspace_root()
        .parent()
        .expect("llvm-rs lives in the repository root")
        .to_path_buf()
}

/// Where cargo puts the build, as an absolute path.
///
/// Cargo reads a relative `CARGO_TARGET_DIR` against the directory it runs
/// in. xtask runs cargo in the workspace and the scripts in the repository
/// root, so it resolves the variable once, against the directory
/// `cargo xtask` ran in, and gives every child the absolute path.
fn target_dir() -> PathBuf {
    let cwd = env::current_dir().unwrap_or_else(|_| repo_root());
    resolve_target_dir(env::var_os("CARGO_TARGET_DIR"), &cwd)
}

fn resolve_target_dir(variable: Option<OsString>, cwd: &Path) -> PathBuf {
    match variable.map(PathBuf::from) {
        Some(dir) if dir.is_relative() => cwd.join(dir),
        Some(dir) => dir,
        None => repo_root().join("build/llvm-rs-target"),
    }
}

fn run(command: &mut Command) -> Result {
    let shown = format!("{command:?}");
    let status = command
        .status()
        .map_err(|error| format!("cannot run {shown}: {error}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("command failed ({status}): {shown}"))
    }
}

fn cargo() -> Command {
    let mut command = Command::new(env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
    command
        .current_dir(workspace_root())
        .env("CARGO_TARGET_DIR", target_dir());
    command
}

fn python(script: &str, args: &[OsString]) -> Result {
    run(Command::new("python3")
        .arg(repo_root().join("utils/rust-native").join(script))
        .args(args)
        .current_dir(repo_root()))
}

fn build_release_tools() -> Result {
    run(cargo().args(["build", "--release", "-p", "llvm-rust-tools"]))
}

fn ci(args: &[OsString]) -> Result {
    let rust_only = args.iter().any(|arg| arg == "--rust-only");
    if args.iter().any(|arg| arg != "--rust-only") {
        return Err(format!("usage: cargo xtask ci [--rust-only]\n{USAGE}"));
    }
    run(cargo().args(["fmt", "--all", "--check"]))?;
    run(cargo().args([
        "clippy",
        "--workspace",
        "--all-targets",
        "--",
        "-D",
        "warnings",
    ]))?;
    run(cargo().args(["test", "--workspace"]))?;
    determinism()?;
    if rust_only {
        println!("xtask ci --rust-only: Rust gates passed");
        return Ok(());
    }
    // Unit tests of the Python gate scripts, then the tree audit itself.
    run(Command::new("python3")
        .args(["-m", "unittest", "discover", "-q", "-p", "test_*.py", "-s"])
        .arg(repo_root().join("utils/rust-native")))?;
    python("audit_tree.py", &[])?;
    python("rn_docs.py", &["--check".into()])?;
    python("rn_policy.py", &["--check".into()])?;
    python("rn_progress.py", &["--check".into()])?;
    python("upstream_delta.py", &["--check".into()])?;
    println!("xtask ci: all gates passed");
    Ok(())
}

/// Pick a CMake new enough for LLVM (3.31+), preferring the isolated venv
/// that `docs/rust-native/TESTING.md` describes.
fn cmake_and_generator() -> Result<(PathBuf, &'static str, Option<PathBuf>)> {
    let venv = repo_root().join("build/tools-venv/bin");
    let cmake = if venv.join("cmake").exists() {
        venv.join("cmake")
    } else {
        PathBuf::from("cmake")
    };
    let version = Command::new(&cmake)
        .arg("--version")
        .output()
        .map_err(|error| format!("cmake not found ({error}); see TESTING.md"))?;
    let text = String::from_utf8_lossy(&version.stdout);
    let numbers: Vec<u32> = text
        .split_whitespace()
        .nth(2)
        .unwrap_or("0")
        .split('.')
        .filter_map(|part| part.parse().ok())
        .collect();
    if numbers.as_slice() < [3, 31].as_slice() {
        return Err(format!(
            "LLVM needs CMake 3.31 or newer, found `{}`. Create an isolated one:\n  \
             python3 -m venv build/tools-venv && build/tools-venv/bin/pip install cmake ninja",
            text.lines().next().unwrap_or("?")
        ));
    }
    let ninja = if venv.join("ninja").exists() {
        Some(venv.join("ninja"))
    } else {
        None
    };
    let generator = if ninja.is_some()
        || Command::new("ninja")
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success())
    {
        "Ninja"
    } else {
        "Unix Makefiles"
    };
    Ok((cmake, generator, ninja))
}

fn oracle(args: &[OsString]) -> Result {
    let only = match args {
        [] => None,
        [kind] if kind == "assert" || kind == "perf" => kind.to_str(),
        _ => return Err(format!("usage: cargo xtask oracle [assert|perf]\n{USAGE}")),
    };
    let link_jobs = env::var("RN_ORACLE_LINK_JOBS").unwrap_or_else(|_| "12".into());
    let (cmake, generator, ninja) = cmake_and_generator()?;
    let root = repo_root();
    let configs: [(&str, &[&str], Option<&[&str]>); 2] = [
        (
            "build/oracle-assert",
            &["-DLLVM_ENABLE_ASSERTIONS=ON"],
            None, // everything: lit needs FileCheck, not, count, opt, ...
        ),
        (
            "build/oracle-perf",
            &["-DLLVM_ENABLE_ASSERTIONS=OFF", "-DLLVM_INCLUDE_TESTS=OFF"],
            Some(PERF_TOOLS),
        ),
    ];
    for (dir, extra, targets) in configs {
        if only.is_some_and(|kind| !dir.ends_with(kind)) {
            continue;
        }
        let build = root.join(dir);
        if !build.join("CMakeCache.txt").exists() {
            let mut configure = Command::new(&cmake);
            configure
                .current_dir(&root)
                .args(["-S", "llvm", "-B", dir, "-G", generator])
                .args([
                    "-DCMAKE_BUILD_TYPE=Release",
                    "-DLLVM_TARGETS_TO_BUILD=X86;AArch64",
                    "-DLLVM_INCLUDE_BENCHMARKS=OFF",
                    "-DLLVM_INCLUDE_EXAMPLES=OFF",
                    "-DLLVM_ENABLE_ZSTD=OFF",
                ])
                .arg(format!("-DLLVM_PARALLEL_LINK_JOBS={link_jobs}"))
                .args(extra);
            if let Some(ninja) = &ninja {
                configure.arg(format!("-DCMAKE_MAKE_PROGRAM={}", ninja.display()));
            }
            run(&mut configure)?;
        }
        let mut build_cmd = Command::new(&cmake);
        build_cmd.current_dir(&root).args(["--build", dir]);
        if let Some(targets) = targets {
            build_cmd.arg("--target").args(targets);
        }
        run(&mut build_cmd)?;
    }
    match only {
        Some(kind) => println!("xtask oracle: build/oracle-{kind} is up to date"),
        None => println!("xtask oracle: build/oracle-assert and build/oracle-perf are up to date"),
    }
    Ok(())
}

fn oracle_bin(kind: &str) -> Result<PathBuf> {
    let bin = repo_root().join(format!("build/oracle-{kind}/bin"));
    if bin.join("llvm-as").exists() {
        Ok(bin)
    } else {
        Err(format!(
            "{} not built; run `cargo xtask oracle` first",
            bin.display()
        ))
    }
}

fn diff() -> Result {
    let bin = oracle_bin("assert")?;
    run(Command::new("bash")
        .arg(workspace_root().join("tests/differential.sh"))
        .env("LLVM_BIN", &bin)
        .env("CARGO_TARGET_DIR", target_dir())
        .current_dir(workspace_root()))
}

fn lit(args: &[OsString]) -> Result {
    oracle_bin("assert")?;
    build_release_tools()?;
    let mut all = vec![
        OsString::from("--rust-bin"),
        target_dir().join("release").into_os_string(),
    ];
    all.extend_from_slice(args);
    python("rn_lit.py", &all)
}

fn sweep(args: &[OsString]) -> Result {
    build_release_tools()?;
    let mut all: Vec<OsString> = vec![
        "--oracle-bin".into(),
        oracle_bin("assert")?.into_os_string(),
        "--rust-bin".into(),
        target_dir().join("release").into_os_string(),
    ];
    all.extend(args.iter().cloned());
    python("rn_sweep.py", &all)
}

/// Where rn_measure.py writes the benchmark inputs (bench-inputs/manifest.json).
fn bench_inputs_dir() -> PathBuf {
    repo_root().join("build/bench-corpus")
}

/// The tools `dist` builds and `rn_layout.py` lays out.
const DIST_TOOLS: [&str; 2] = ["llvm-as-rust", "llvm-dis-rust"];

/// The tools as they ship: `cargo xtask dist`.
fn dist() -> Result {
    let tools = dist_tools(&workspace_root(), &target_dir())?;
    for tool in DIST_TOOLS {
        println!("xtask dist: {}", tools.join(tool).display());
    }
    Ok(())
}

/// Builds the tools of `workspace` with the `dist` profile into `target` and
/// links them twice (ADR-0011): `rn_layout.py` runs the first binaries on the
/// training inputs, and the second link puts the functions they entered next
/// to each other. Returns the directory of the tools.
///
/// The order is made for every build and never stored: a name changes with
/// the code it belongs to, and the linker ignores a name it does not find.
fn dist_tools(workspace: &Path, target: &Path) -> Result<PathBuf> {
    let build = |subcommand: &str| {
        let mut command = cargo();
        command
            .current_dir(workspace)
            .env("CARGO_TARGET_DIR", target)
            .args([subcommand, "--profile", DIST_PROFILE])
            .args(["-p", "llvm-rust-tools"]);
        command
    };
    // Also puts the first link back in place when a second one replaced it.
    run(build("build").args(DIST_TOOLS.iter().flat_map(|tool| ["--bin", tool])))?;
    let (bin, orders) = (target.join(DIST_PROFILE), target.join("layout"));
    let layout = |subcommand: &str| {
        python(
            "rn_layout.py",
            &[
                subcommand.into(),
                "--bin-dir".into(),
                bin.clone().into(),
                "--orders".into(),
                orders.clone().into(),
                "--inputs-dir".into(),
                layout_inputs_dir().into(),
            ],
        )
    };
    layout("order")?;
    for tool in DIST_TOOLS {
        let path = orders.join(format!("{tool}.order"));
        let order = fs::read(&path).map_err(|error| format!("{}: {error}", path.display()))?;
        // Cargo sees the arguments, not the file: a new order needs a new name.
        let mut hasher = DefaultHasher::new();
        order.hash(&mut hasher);
        let named = orders.join(format!("{tool}-{:016x}.order", hasher.finish()));
        fs::write(&named, order).map_err(|error| format!("{}: {error}", named.display()))?;
        let mut option = OsString::from("link-arg=--symbol-ordering-file=");
        option.push(&named);
        // The names in the file are of functions this very code entered, and
        // `check` below counts any that got lost.
        run(build("rustc")
            .args(["--bin", tool, "--", "-C", "link-arg=-Xlinker", "-C"])
            .arg(option)
            .args(["-C", "link-arg=-Xlinker", "-C"])
            .arg("link-arg=--no-warn-symbol-ordering"))?;
    }
    layout("check")?;
    Ok(bin)
}

/// Where rn_layout.py writes the inputs it orders functions by.
fn layout_inputs_dir() -> PathBuf {
    bench_inputs_dir().join("layout")
}

/// The C++ tools of build/oracle-perf, laid out like the Rust tools and by
/// the same linker (rustc's own lld): a comparison gives neither side a
/// layout the other lacks (BENCHMARKING.md, optimisation parity).
fn oracle_layout() -> Result<PathBuf> {
    oracle_bin("perf")?;
    let printed = |args: &[&str]| -> Result<String> {
        let output = Command::new("rustc")
            .current_dir(workspace_root())
            .args(args)
            .output()
            .map_err(|error| format!("rustc: {error}"))?;
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
    };
    let sysroot = printed(&["--print", "sysroot"])?;
    let host = printed(&["--print", "host-tuple"])?;
    let (_, _, ninja) = cmake_and_generator()?;
    let out = repo_root().join("build/oracle-perf-layout");
    python(
        "rn_layout.py",
        &[
            "oracle".into(),
            "--build".into(),
            repo_root().join("build/oracle-perf").into(),
            "--out".into(),
            out.clone().into(),
            "--lld".into(),
            Path::new(&sysroot)
                .join("lib/rustlib")
                .join(host)
                .join("bin/gcc-ld")
                .into(),
            "--ninja".into(),
            ninja.unwrap_or_else(|| "ninja".into()).into(),
            "--inputs-dir".into(),
            layout_inputs_dir().into(),
        ],
    )?;
    Ok(out)
}

/// Full benchmark (ADR-0011): the working tree's tools and those of every
/// `--revision`, all built as `dist` builds them, against build/oracle-perf
/// laid out the same way.
fn bench(args: &[OsString]) -> Result {
    let oracle = oracle_layout()?;
    let mut revisions = Vec::new();
    let mut rest = Vec::new();
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if arg == "--revision" {
            let rev = iter
                .next()
                .ok_or_else(|| format!("--revision needs a revision\n{USAGE}"))?;
            revisions.push(rev.to_string_lossy().into_owned());
        } else {
            rest.push(arg.clone());
        }
    }
    let head_bin = dist_tools(&workspace_root(), &target_dir())?;
    let mut all = vec![
        OsString::from("--oracle-bin"),
        oracle.into_os_string(),
        OsString::from("--oracle-build"),
        repo_root().join("build/oracle-perf").into_os_string(),
        OsString::from("--rust-profile"),
        OsString::from(DIST_PROFILE),
        OsString::from("--inputs-dir"),
        bench_inputs_dir().into_os_string(),
    ];
    for rev in &revisions {
        let (label, bin) = build_revision(rev)?;
        all.push("--rust".into());
        all.push(format!("{label}={}", bin.display()).into());
    }
    all.push("--rust".into());
    all.push(format!("head={}", head_bin.display()).into());
    all.extend(rest);
    python("rn_bench.py", &all)
}

/// Rule R2 scaling probe: a tool that is quadratic in some construct passes
/// the perf guard's fixed corpus, so each construct is measured at N and 8N.
fn scale(args: &[OsString]) -> Result {
    build_release_tools()?;
    let mut all = vec![
        OsString::from("--rust-bin"),
        target_dir().join("release").into_os_string(),
        OsString::from("--out"),
        repo_root().join("build/scale").into_os_string(),
    ];
    for arg in args {
        if arg == "--cxx" {
            all.push("--cxx-bin".into());
            all.push(oracle_bin("perf")?.into_os_string());
        } else {
            all.push(arg.clone());
        }
    }
    python("rn_scale.py", &all)
}

/// The cargo profile every compared build uses (ADR-0011): the
/// release-candidate profile (fat LTO, one codegen unit), so a comparison
/// measures the binary that would ship, not the daily thin-LTO build.
const DIST_PROFILE: &str = "dist";

/// `base` with every `[profile.*]` table replaced by those of `head`, so a
/// revision builds with another revision's profiles.
fn with_profiles_of(base: &str, head: &str) -> String {
    fn split(manifest: &str) -> (String, String) {
        let (mut rest, mut profiles) = (String::new(), String::new());
        let mut in_profile = false;
        for line in manifest.lines() {
            let trimmed = line.trim_start();
            if trimmed.starts_with('[') {
                in_profile = trimmed.starts_with("[profile.") || trimmed.starts_with("[profile]");
            }
            let out = if in_profile { &mut profiles } else { &mut rest };
            out.push_str(line);
            out.push('\n');
        }
        (rest, profiles)
    }
    let (mut rest, _) = split(base);
    let (_, profiles) = split(head);
    while rest.ends_with("\n\n") {
        rest.pop();
    }
    rest.push('\n');
    rest.push_str(&profiles);
    rest
}

/// Builds the tools at `rev` with the working tree's profiles and layout step
/// (ADR-0011: base and head built alike, or a profile change is measured as a
/// code change). Returns a short label for the revision and the directory of its
/// tools, `build/rev-tools/<label>`.
///
/// The target directory starts empty. Cargo takes the crates of two
/// worktrees for the same ones and compares file times only, so a build of
/// another revision that is newer than this one's files would be reused, and
/// the comparison would measure one binary twice.
fn build_revision(rev: &str) -> Result<(String, PathBuf)> {
    let root = repo_root();
    let output = Command::new("git")
        .current_dir(&root)
        .args(["rev-parse", "--short=10", &format!("{rev}^{{commit}}")])
        .output()
        .map_err(|error| format!("git rev-parse: {error}"))?;
    if !output.status.success() {
        return Err(format!("unknown revision {rev}"));
    }
    let label = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let worktree = root.join(format!("build/rev-{label}"));
    if worktree.exists() {
        run(Command::new("git")
            .current_dir(&root)
            .args(["worktree", "remove", "--force"])
            .arg(&worktree))?;
    }
    run(Command::new("git")
        .current_dir(&root)
        .args(["worktree", "add", "--detach", "--quiet"])
        .arg(&worktree)
        .arg(&label))?;
    let base_manifest = worktree.join("llvm-rs/Cargo.toml");
    let head_manifest = fs::read_to_string(workspace_root().join("Cargo.toml"))
        .map_err(|error| format!("Cargo.toml: {error}"))?;
    let base_text = fs::read_to_string(&base_manifest)
        .map_err(|error| format!("{}: {error}", base_manifest.display()))?;
    fs::write(&base_manifest, with_profiles_of(&base_text, &head_manifest))
        .map_err(|error| format!("{}: {error}", base_manifest.display()))?;
    let target = root.join("build/llvm-rs-target-rev");
    if target.exists() {
        fs::remove_dir_all(&target).map_err(|error| format!("{}: {error}", target.display()))?;
    }
    let built = dist_tools(&worktree.join("llvm-rs"), &target);
    run(Command::new("git")
        .current_dir(&root)
        .args(["worktree", "remove", "--force"])
        .arg(&worktree))?;
    let bin = built?;
    // The next revision overwrites the target directory's tools.
    let tools = root.join("build/rev-tools").join(&label);
    fs::create_dir_all(&tools).map_err(|error| format!("{}: {error}", tools.display()))?;
    for file in DIST_TOOLS.into_iter().chain(["layout.json"]) {
        fs::copy(bin.join(file), tools.join(file))
            .map_err(|error| format!("{file} of {label}: {error}"))?;
    }
    Ok((label, tools))
}

/// Rule R2 perf guard (ADR-0011): the tools at `<rev>` against the working
/// tree's.
fn perf_guard(args: &[OsString]) -> Result {
    let (rev, report) = match args {
        [rev] => (rev, None),
        [rev, flag, dir] if flag == "--report" => (rev, Some(PathBuf::from(dir))),
        _ => {
            return Err(format!(
                "usage: cargo xtask perf-guard <base-rev> [--report DIR]\n{USAGE}"
            ));
        }
    };
    let llvm_as = oracle_bin("assert")?.join("llvm-as");
    let head_bin = dist_tools(&workspace_root(), &target_dir())?;
    let (label, base_bin) = build_revision(&rev.to_string_lossy())?;
    let mut all = vec![
        "--base-revision".into(),
        label.into(),
        "--base-bin".into(),
        base_bin.into_os_string(),
        "--head-bin".into(),
        head_bin.into_os_string(),
        "--llvm-as".into(),
        llvm_as.into_os_string(),
        "--inputs-dir".into(),
        bench_inputs_dir().into_os_string(),
    ];
    if let Some(dir) = report {
        let dir = if dir.is_absolute() {
            dir
        } else {
            workspace_root().join(dir)
        };
        // Fresh files: the Markdown report is appended to.
        let _ = fs::remove_file(dir.join("perf-guard.md"));
        all.push("--json".into());
        all.push(dir.join("perf-guard.json").into_os_string());
        all.push("--markdown".into());
        all.push(dir.join("perf-guard.md").into_os_string());
    }
    python("rn_perf_guard.py", &all)
}

/// Rule R2: identical output across repeated runs and across thread counts.
/// The tools size their thread pools with `available_parallelism`, which
/// follows the CPU affinity mask, so `taskset -c 0` forces one thread.
fn determinism() -> Result {
    build_release_tools()?;
    let release = target_dir().join("release");
    let scratch = target_dir().join("determinism");
    fs::create_dir_all(&scratch).map_err(|error| error.to_string())?;
    let corpus = workspace_root().join("tests/corpus");
    let mut inputs: Vec<PathBuf> = fs::read_dir(&corpus)
        .map_err(|error| format!("{}: {error}", corpus.display()))?
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|path| matches!(path.extension().and_then(|e| e.to_str()), Some("ll" | "bc")))
        .collect();
    inputs.sort();
    // llvm-as-rust parses a source of this size on two threads, where metadata
    // follows a function. The comment must not change the result. The second
    // variant takes texts without a function there. It cannot replace the
    // first: a target or the source's name must come before a function.
    let long_comment = format!("; {}\n", "x".repeat(8 * 1024 * 1024));
    let function = "declare void @a.function.before.it()\n";
    let mut checked = 0;
    let mut failures = Vec::new();
    for input in &inputs {
        let source = fs::read(input).map_err(|error| format!("{}: {error}", input.display()))?;
        // The tools write the name of the input to the output.
        let (tool, same_name, variants) = if input.extension().is_some_and(|e| e == "ll") {
            let with_comment = |text: &[u8]| [long_comment.as_bytes(), text].concat();
            let with_function = [function.as_bytes(), &source].concat();
            let variants = vec![
                vec![with_comment(&source), source],
                vec![with_comment(&with_function), with_function],
            ];
            ("llvm-as-rust", scratch.join("in.ll"), variants)
        } else {
            ("llvm-dis-rust", scratch.join("in.bc"), vec![vec![source]])
        };
        let mut accepted = false;
        let mut differs = false;
        for same_output in variants {
            let mut outputs = Vec::new();
            for contents in same_output {
                fs::write(&same_name, contents).map_err(|error| error.to_string())?;
                for pinned in [false, false, true] {
                    let out = scratch.join("out");
                    let mut command = if pinned {
                        let mut c = Command::new("taskset");
                        c.args(["-c", "0"]).arg(release.join(tool));
                        c
                    } else {
                        Command::new(release.join(tool))
                    };
                    let status = command
                        .arg(&same_name)
                        .arg("-o")
                        .arg(&out)
                        .stderr(std::process::Stdio::null())
                        .status()
                        .map_err(|error| error.to_string())?;
                    outputs.push(status.success().then(|| fs::read(&out).unwrap_or_default()));
                }
            }
            // Inputs the tool rejects are skipped; rejection itself must be stable.
            accepted |= outputs.iter().any(Option::is_some);
            differs |= outputs.iter().any(|output| *output != outputs[0]);
        }
        checked += usize::from(accepted);
        if differs {
            failures.push(input.display().to_string());
        }
    }
    if failures.is_empty() {
        println!(
            "xtask determinism: {checked} inputs identical across 2 runs and 1 vs N threads, texts also after a comment of 8 MiB"
        );
        Ok(())
    } else {
        Err(format!(
            "non-deterministic output for {} inputs:\n  {}",
            failures.len(),
            failures.join("\n  ")
        ))
    }
}

/// Seed directories (relative to the repository root) and file extensions
/// per fuzz target. The targets are `llvm_rust_tools::fuzz::TARGETS`.
const FUZZ_SEEDS: &[(&str, &[(&str, &str)])] = &[
    ("assemble", LL_SEEDS),
    ("roundtrip", LL_SEEDS),
    (
        "disassemble",
        &[("llvm/test/Bitcode", "bc"), ("llvm-rs/tests/corpus", "bc")],
    ),
];

const LL_SEEDS: &[(&str, &str)] = &[
    ("llvm/test/Assembler", "ll"),
    ("llvm/test/Bitcode", "ll"),
    ("llvm/test/Verifier", "ll"),
    ("llvm/test/Feature", "ll"),
    ("llvm-rs/tests/corpus", "ll"),
];

/// Largest input, in bytes, for seeds and for libFuzzer's mutations.
const FUZZ_MAX_LEN: u64 = 256 * 1024;

/// Rule R7: runs the cargo-fuzz targets. The corpus in build/fuzz/corpus
/// keeps growing across runs; crashes go to build/fuzz/artifacts/<target>.
fn fuzz(args: &[OsString]) -> Result {
    let mut targets: Vec<&str> = Vec::new();
    let mut seconds = 60u64;
    let mut jobs = 1u64;
    let mut keep_going = false;
    let mut minimize = None;
    let mut args = args.iter().map(|arg| arg.to_string_lossy().into_owned());
    while let Some(arg) = args.next() {
        let mut number = |name: &str| -> Result<u64> {
            args.next()
                .and_then(|value| value.parse().ok())
                .ok_or_else(|| format!("{name} needs a number"))
        };
        match arg.as_str() {
            "--seconds" => seconds = number("--seconds")?,
            "--jobs" => jobs = number("--jobs")?.max(1),
            "--keep-going" => keep_going = true,
            "--minimize" => {
                minimize = Some(PathBuf::from(args.next().ok_or("--minimize needs a file")?))
            }
            "all" => targets.extend(FUZZ_SEEDS.iter().map(|(name, _)| *name)),
            name => match FUZZ_SEEDS.iter().find(|(target, _)| *target == name) {
                Some((target, _)) => targets.push(target),
                None => return Err(format!("unknown fuzz target or option `{name}`\n{USAGE}")),
            },
        }
    }
    if targets.is_empty() {
        targets.extend(FUZZ_SEEDS.iter().map(|(name, _)| *name));
    }
    let toolchain = fuzz_toolchain()?;
    let fuzz_dir = repo_root().join("build/fuzz");
    let cargo_fuzz = || {
        let mut command = Command::new("cargo");
        // `cargo xtask` runs under the core's stable toolchain, and rustup
        // passes that down; the fuzz targets need their pinned nightly.
        command
            .env("RUSTUP_TOOLCHAIN", &toolchain)
            .current_dir(workspace_root())
            .arg("fuzz");
        command
    };
    if cargo_fuzz()
        .arg("--version")
        .stdout(std::process::Stdio::null())
        .status()
        .map_or(true, |status| !status.success())
    {
        return Err(format!(
            "cargo-fuzz is missing; install it with\n  rustup toolchain install {toolchain} --profile minimal\n  cargo install cargo-fuzz --locked"
        ));
    }
    let target_dir = fuzz_dir.join("target");

    if let Some(input) = minimize {
        let [target] = targets[..] else {
            return Err("--minimize needs exactly one target".into());
        };
        // cargo-fuzz runs in llvm-rs/; a path relative to the caller's
        // directory would not resolve there.
        let input =
            fs::canonicalize(&input).map_err(|error| format!("{}: {error}", input.display()))?;
        return run(cargo_fuzz()
            .args(["tmin", "-s", "none", "--target-dir"])
            .arg(&target_dir)
            .arg(target)
            .arg(input));
    }

    let mut crashed = Vec::new();
    for target in targets {
        let corpus = fuzz_dir.join("corpus").join(target);
        let artifacts = fuzz_dir.join("artifacts").join(target);
        let seeded = seed_fuzz_corpus(target, &corpus)?;
        println!("xtask fuzz: {target}: {seeded} seeds, {seconds} s, {jobs} job(s)");
        let mut command = cargo_fuzz();
        command
            .args(["run", "-s", "none", "--target-dir"])
            .arg(&target_dir)
            .arg(target)
            .arg(&corpus);
        // Fixed crashes are seeds too: mutations of them find near misses.
        let regressions = workspace_root().join("fuzz/regressions").join(target);
        if regressions.is_dir() {
            command.arg(regressions);
        }
        command
            .arg("--")
            .arg(format!("-max_total_time={seconds}"))
            .arg(format!("-max_len={FUZZ_MAX_LEN}"))
            // A slow input is a finding too: quadratic behaviour is a
            // denial of service on untrusted input.
            .arg("-timeout=10")
            .arg("-rss_limit_mb=2048")
            .arg("-print_final_stats=1");
        if keep_going {
            // Fork mode restarts after a crash, a timeout or running out of
            // memory and saves each input; the run fails below if any was found.
            command.args([
                format!("-fork={jobs}").as_str(),
                "-ignore_crashes=1",
                "-ignore_timeouts=1",
                "-ignore_ooms=1",
            ]);
        } else if jobs > 1 {
            command.arg(format!("-fork={jobs}"));
        }
        let campaign = run_campaign(&mut command, &artifacts)?;
        if let Err(error) = &campaign.status {
            eprintln!("xtask fuzz: {target} failed: {error}");
        }
        if campaign.findings > 0 {
            eprintln!(
                "xtask fuzz: {target}: {} inputs in {}",
                campaign.findings,
                campaign.dir.display()
            );
            show_findings(&campaign.dir, |input| {
                let mut command = cargo_fuzz();
                command
                    .args(["run", "-s", "none", "--target-dir"])
                    .arg(&target_dir)
                    .arg(target)
                    .arg(input)
                    .args(["--", "-timeout=10", "-rss_limit_mb=2048"]);
                command
            });
        }
        if campaign.counted > campaign.findings as u64 {
            eprintln!(
                "xtask fuzz: {target}: libFuzzer counted {} crash(es), timeout(s) or OOM(s) \
                 but saved {} input(s). Without a sanitizer a stack overflow kills the \
                 process before it can save the input.",
                campaign.counted, campaign.findings
            );
        }
        if campaign.failed() {
            crashed.push(target);
        }
    }
    if crashed.is_empty() {
        println!("xtask fuzz: no crash");
        Ok(())
    } else {
        Err(format!(
            "crashes in {}; inputs in {}/artifacts. Minimize one with \
             `cargo xtask fuzz <target> --minimize <file>`, fix it, and add it to \
             llvm-rs/fuzz/regressions/<target>/",
            crashed.join(", "),
            fuzz_dir.display()
        ))
    }
}

/// The nightly channel pinned in llvm-rs/fuzz/rust-toolchain.toml.
fn fuzz_toolchain() -> Result<String> {
    let path = workspace_root().join("fuzz/rust-toolchain.toml");
    let text = fs::read_to_string(&path).map_err(|error| format!("{}: {error}", path.display()))?;
    text.lines()
        .find_map(|line| {
            let value = line
                .trim()
                .strip_prefix("channel")?
                .trim()
                .strip_prefix('=')?;
            Some(value.trim().trim_matches('"').to_string())
        })
        .ok_or_else(|| format!("{}: no `channel`", path.display()))
}

/// Copies the seed files of `target` into `corpus`, named after their path.
/// Existing files are kept, so the corpus grows across runs.
fn seed_fuzz_corpus(target: &str, corpus: &Path) -> Result<usize> {
    fs::create_dir_all(corpus).map_err(|error| error.to_string())?;
    let (_, sources) = FUZZ_SEEDS
        .iter()
        .find(|(name, _)| *name == target)
        .ok_or_else(|| format!("no seeds for {target}"))?;
    let root = repo_root();
    let mut seeded = 0;
    for (dir, extension) in *sources {
        let mut pending = vec![root.join(dir)];
        while let Some(dir) = pending.pop() {
            let Ok(entries) = fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                let Ok(metadata) = entry.metadata() else {
                    continue;
                };
                if metadata.is_dir() {
                    pending.push(path);
                    continue;
                }
                if path.extension().is_none_or(|e| e != *extension) || metadata.len() > FUZZ_MAX_LEN
                {
                    continue;
                }
                let relative = path.strip_prefix(&root).unwrap_or(&path);
                let name = relative.to_string_lossy().replace('/', "__");
                let destination = corpus.join(name);
                if !destination.exists() {
                    fs::copy(&path, &destination)
                        .map_err(|error| format!("{}: {error}", path.display()))?;
                }
                seeded += 1;
            }
        }
    }
    Ok(seeded)
}

fn count_files(dir: &Path) -> usize {
    fs::read_dir(dir).map_or(0, |entries| entries.flatten().count())
}

/// The outcome of one libFuzzer campaign.
struct Campaign {
    /// Where this campaign, and only this one, wrote its inputs.
    dir: PathBuf,
    findings: usize,
    /// The last `oom/timeout/crash` total libFuzzer printed (fork mode).
    counted: u64,
    status: Result,
}

impl Campaign {
    fn failed(&self) -> bool {
        self.findings > 0 || self.counted > 0 || self.status.is_err()
    }
}

/// Runs `command` (a libFuzzer run) with its own artifact directory under
/// `artifacts`, and counts what it wrote there.
///
/// libFuzzer names an input after its hash, so finding an input again
/// overwrites the earlier file, and in fork mode with `-ignore_*` it exits
/// with the status of its last child. Counting the files of a directory
/// shared with earlier campaigns would miss a repeated crash; a directory
/// per campaign does not. Earlier campaigns' directories stay for triage.
///
/// Some crashes save nothing: without a sanitizer, a stack overflow kills
/// the process before libFuzzer can write the input. Fork mode still
/// counts them, so the campaign also fails when that count is not zero.
fn run_campaign(command: &mut Command, artifacts: &Path) -> Result<Campaign> {
    let dir = new_campaign_dir(artifacts)?;
    command.arg(format!("-artifact_prefix={}/", dir.display()));
    let (status, counted) = run_counting_findings(command);
    let findings = count_files(&dir);
    if findings == 0 {
        // Keep only the directories that hold something.
        let _ = fs::remove_dir(&dir);
    }
    Ok(Campaign {
        dir,
        findings,
        counted,
        status,
    })
}

/// How many findings of a campaign are shown, and how much of each.
const SHOWN_FINDINGS: usize = 5;
const SHOWN_BYTES: usize = 16 * 1024;

/// Prints the inputs in `dir`, and what the command that `run_one` returns for
/// each says about it. Fork mode does not show why a child died, and the log
/// can be read where the uploaded files cannot.
fn show_findings(dir: &Path, run_one: impl Fn(&Path) -> Command) {
    let mut inputs: Vec<PathBuf> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .collect();
    inputs.sort();
    for input in inputs.iter().take(SHOWN_FINDINGS) {
        let name = input.file_name().unwrap_or_default().to_string_lossy();
        match fs::read(input) {
            Ok(bytes) if bytes.len() <= SHOWN_BYTES => {
                eprintln!("xtask fuzz: {name} in base64: {}", base64(&bytes));
            }
            Ok(bytes) => eprintln!("xtask fuzz: {name} has {} bytes", bytes.len()),
            Err(error) => eprintln!("xtask fuzz: {}: {error}", input.display()),
        }
        match run_one(input).stdin(Stdio::null()).output() {
            Ok(output) => {
                let shown = output.stderr.len().min(SHOWN_BYTES);
                for line in String::from_utf8_lossy(&output.stderr[..shown]).lines() {
                    // The mark keeps CI from reading a line as a command.
                    eprintln!("| {line}");
                }
            }
            Err(error) => eprintln!("xtask fuzz: cannot run {name} again: {error}"),
        }
    }
}

fn base64(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for group in bytes.chunks(3) {
        let bits = group
            .iter()
            .chain([0; 2].iter())
            .take(3)
            .fold(0usize, |bits, byte| bits << 8 | usize::from(*byte));
        for digit in 0..4 {
            text.push(if digit <= group.len() {
                char::from(DIGITS[bits >> (18 - 6 * digit) & 63])
            } else {
                '='
            });
        }
    }
    text
}

/// Runs a libFuzzer command, passing its standard error through, and
/// returns its status and the last `oom/timeout/crash` total it printed.
fn run_counting_findings(command: &mut Command) -> (Result, u64) {
    let shown = format!("{command:?}");
    let mut child = match command.stderr(Stdio::piped()).spawn() {
        Ok(child) => child,
        Err(error) => return (Err(format!("cannot run {shown}: {error}")), 0),
    };
    let mut counted = 0;
    if let Some(stderr) = child.stderr.take() {
        for line in BufReader::new(stderr).split(b'\n') {
            let Ok(line) = line else {
                break;
            };
            let text = String::from_utf8_lossy(&line);
            eprintln!("{text}");
            if let Some(total) = finding_total(&text) {
                counted = total;
            }
        }
    }
    let status = match child.wait() {
        Ok(status) if status.success() => Ok(()),
        Ok(status) => Err(format!("command failed ({status}): {shown}")),
        Err(error) => Err(format!("cannot wait for {shown}: {error}")),
    };
    (status, counted)
}

/// The sum of libFuzzer's `oom/timeout/crash: A/B/C` counter in `line`.
fn finding_total(line: &str) -> Option<u64> {
    let counts = line
        .split("oom/timeout/crash: ")
        .nth(1)?
        .split_whitespace()
        .next()?;
    let mut total = 0u64;
    let mut parts = 0;
    for part in counts.split('/') {
        total = total.checked_add(part.parse().ok()?)?;
        parts += 1;
    }
    (parts == 3).then_some(total)
}

/// Creates `artifacts/<UTC time>-<pid>[-n]`, a directory no other campaign
/// uses.
fn new_campaign_dir(artifacts: &Path) -> Result<PathBuf> {
    fs::create_dir_all(artifacts).map_err(|error| format!("{}: {error}", artifacts.display()))?;
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs());
    let base = format!("{seconds}-{}", std::process::id());
    for attempt in 0..1000 {
        let name = if attempt == 0 {
            base.clone()
        } else {
            format!("{base}-{attempt}")
        };
        let dir = artifacts.join(name);
        match fs::create_dir(&dir) {
            Ok(()) => return Ok(dir),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(format!("{}: {error}", dir.display())),
        }
    }
    Err(format!(
        "no free campaign directory in {}",
        artifacts.display()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_that_record_a_status_file_update_the_report() {
        let records = |command: &str, args: &[&str]| {
            let args: Vec<OsString> = args.iter().map(OsString::from).collect();
            records_status(OsStr::new(command), &args)
        };
        assert!(records("lit", &["--update"]));
        assert!(records("sweep", &["--update"]));
        assert!(records("bench", &["--rounds", "31", "--update"]));
        assert!(records("upstream-delta", &["--write"]));
        assert!(!records("lit", &["--check"]));
        assert!(!records("upstream-delta", &[]));
        assert!(!records("progress", &["--update"]));
    }

    #[test]
    fn the_base_builds_with_the_heads_profiles() {
        let base = "[workspace]\nmembers = [\"a\"]\n\n[profile.release]\nlto = \"thin\"\ncodegen-units = 16\n\n[profile.dev]\nopt-level = 0\n";
        let head = "[workspace]\nmembers = [\"a\", \"b\"]\n\n[profile.release]\nlto = \"fat\"\n\n[profile.dist]\ninherits = \"release\"\ncodegen-units = 1\n";
        let merged = with_profiles_of(base, head);
        assert_eq!(
            merged,
            "[workspace]\nmembers = [\"a\"]\n\n[profile.release]\nlto = \"fat\"\n\n[profile.dist]\ninherits = \"release\"\ncodegen-units = 1\n"
        );
        // The working tree's own manifest keeps its non-profile tables.
        assert_eq!(with_profiles_of(head, head), head);
    }

    #[test]
    fn a_relative_target_dir_is_read_against_where_xtask_ran() {
        let cwd = Path::new("/somewhere/else");
        assert_eq!(
            resolve_target_dir(Some("out/target".into()), cwd),
            Path::new("/somewhere/else/out/target")
        );
        assert_eq!(
            resolve_target_dir(Some("/abs/target".into()), cwd),
            Path::new("/abs/target")
        );
        assert_eq!(
            resolve_target_dir(None, cwd),
            repo_root().join("build/llvm-rs-target")
        );
    }

    /// A stand-in for libFuzzer: writes `crash-abc` under the
    /// `-artifact_prefix` it is given, then exits with `status`.
    fn fake_fuzzer(status: u8) -> Command {
        let mut command = Command::new("sh");
        command.args([
            "-c",
            "for arg; do case $arg in -artifact_prefix=*) prefix=${arg#-artifact_prefix=};; esac; done; \
             : > \"${prefix}crash-abc\"; exit \"$0\"",
            &status.to_string(),
        ]);
        command
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = env::temp_dir().join(format!("xtask-fuzz-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn a_crash_found_again_with_a_successful_exit_still_fails_the_campaign() {
        let artifacts = scratch("repeat");
        // An earlier campaign found the same input.
        let earlier = new_campaign_dir(&artifacts).expect("earlier campaign");
        fs::write(earlier.join("crash-abc"), b"").expect("earlier finding");
        // libFuzzer in fork mode with -ignore_crashes exits 0 after it.
        let campaign = run_campaign(&mut fake_fuzzer(0), &artifacts).expect("campaign");
        assert_ne!(campaign.dir, earlier);
        assert_eq!(campaign.findings, 1);
        assert!(campaign.failed());
        assert!(earlier.join("crash-abc").is_file(), "earlier findings stay");
        let _ = fs::remove_dir_all(&artifacts);
    }

    #[test]
    fn base64_pads_the_last_group() {
        for (bytes, text) in [
            (&b""[..], ""),
            (b"f", "Zg=="),
            (b"fo", "Zm8="),
            (b"foo", "Zm9v"),
            (b"\xff\xfe\xfd\x00", "//79AA=="),
        ] {
            assert_eq!(base64(bytes), text);
        }
    }

    #[test]
    fn findings_run_again_one_by_one() {
        let dir = scratch("show");
        fs::create_dir_all(&dir).expect("directory");
        for index in 0..SHOWN_FINDINGS + 2 {
            fs::write(dir.join(format!("crash-{index}")), b"x").expect("finding");
        }
        let shown = std::cell::RefCell::new(Vec::new());
        show_findings(&dir, |input| {
            shown.borrow_mut().push(input.to_path_buf());
            Command::new("true")
        });
        let shown = shown.into_inner();
        assert_eq!(shown.len(), SHOWN_FINDINGS);
        assert_eq!(shown[0], dir.join("crash-0"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_clean_campaign_passes_and_leaves_no_directory() {
        let artifacts = scratch("clean");
        let mut command = Command::new("true");
        let campaign = run_campaign(&mut command, &artifacts).expect("campaign");
        assert_eq!(campaign.findings, 0);
        assert!(!campaign.failed());
        assert!(!campaign.dir.exists());
        let _ = fs::remove_dir_all(&artifacts);
    }

    #[test]
    fn a_counted_crash_that_saved_no_input_fails_the_campaign() {
        let artifacts = scratch("unsaved");
        // Fork mode after a child died of a stack overflow: the counter
        // says 1, no input was written, and the exit status is 0.
        let mut command = Command::new("sh");
        command.args([
            "-c",
            "echo '#100: cov: 5 ft: 5 corp: 3 exec/s: 50 oom/timeout/crash: 0/0/0 time: 1s job: 1' >&2; \
             echo '#900: cov: 5 ft: 6 corp: 3 exec/s: 50 oom/timeout/crash: 0/0/1 time: 2s job: 2' >&2; \
             exit 0",
        ]);
        let campaign = run_campaign(&mut command, &artifacts).expect("campaign");
        assert_eq!(campaign.findings, 0);
        assert_eq!(campaign.counted, 1);
        assert!(campaign.failed());
        let _ = fs::remove_dir_all(&artifacts);
    }

    #[test]
    fn finding_totals_come_from_the_counter_only() {
        assert_eq!(
            finding_total("#2579187: cov: 24405 ft: 90385 oom/timeout/crash: 2/3/1 time: 299s"),
            Some(6)
        );
        assert_eq!(finding_total("#1 INITED cov: 5 ft: 5 corp: 3"), None);
        assert_eq!(finding_total("oom/timeout/crash: 1/2"), None);
        assert_eq!(finding_total("oom/timeout/crash: x/0/0"), None);
    }

    #[test]
    fn a_failing_exit_without_inputs_fails_the_campaign() {
        let artifacts = scratch("exit");
        let mut command = Command::new("false");
        let campaign = run_campaign(&mut command, &artifacts).expect("campaign");
        assert_eq!(campaign.findings, 0);
        assert!(campaign.failed());
        let _ = fs::remove_dir_all(&artifacts);
    }
}

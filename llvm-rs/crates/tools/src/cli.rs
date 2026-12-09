//! Command-line parsing with LLVM `cl::opt` conventions.
//!
//! `llvm/test` drives the tools with LLVM's option syntax, so the binaries
//! accept the same spellings and report errors with the same text
//! (`llvm/lib/Support/CommandLine.cpp`):
//!
//! - `-name` and `--name` are the same option;
//! - a value option takes `-name=value` or `-name value`;
//! - a flag takes `-name`, or `-name=true|false|1|0`;
//! - a later occurrence of an option replaces an earlier one;
//! - `-` alone is a positional argument (stdin), and `--` makes every later
//!   argument positional.
//!
//! An option a tool does not declare is an error, as in LLVM. Library options
//! (`cl::opt` globals in LLVM's libraries) are only accepted once the Rust
//! code implements them, so a test that needs one fails instead of passing
//! by accident.

use std::collections::HashMap;

/// Whether an option is a flag or takes a value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Flag,
    Value,
}

/// One declared option.
#[derive(Clone, Copy, Debug)]
pub struct Spec {
    /// The name without dashes, as in `cl::opt<...> Name("name", ...)`.
    pub name: &'static str,
    pub kind: Kind,
}

impl Spec {
    pub const fn flag(name: &'static str) -> Self {
        Self {
            name,
            kind: Kind::Flag,
        }
    }

    pub const fn value(name: &'static str) -> Self {
        Self {
            name,
            kind: Kind::Value,
        }
    }
}

/// The parsed command line.
#[derive(Debug, Default)]
pub struct Args {
    flags: HashMap<&'static str, bool>,
    values: HashMap<&'static str, String>,
    pub positionals: Vec<String>,
    /// `-h`, `-help` or `--help` was given.
    pub help: bool,
}

impl Args {
    /// The value of a flag, `false` when absent.
    pub fn flag(&self, name: &str) -> bool {
        self.flags.get(name).copied().unwrap_or(false)
    }

    /// The value of a value option, `None` when absent.
    pub fn value(&self, name: &str) -> Option<&str> {
        self.values.get(name).map(String::as_str)
    }
}

/// The file name part of `argv[0]`, which LLVM prints in option errors.
pub fn program_name(argv0: &str) -> &str {
    argv0.rsplit('/').next().unwrap_or(argv0)
}

/// LLVM's `PrintArg`: one dash for one-letter names, two otherwise.
fn print_arg(name: &str) -> String {
    let dashes = if name.chars().count() == 1 { "-" } else { "--" };
    format!("{dashes}{name}")
}

/// Parses `args` (without `argv[0]`). `max_positionals` is `None` for a tool
/// that takes any number of inputs. The error is the complete message LLVM
/// would print, one line per entry, without a trailing newline.
pub fn parse(
    argv0: &str,
    args: impl IntoIterator<Item = String>,
    specs: &[Spec],
    max_positionals: Option<usize>,
) -> Result<Args, String> {
    let program = program_name(argv0);
    let mut parsed = Args::default();
    let mut errors = Vec::new();
    let mut only_positionals = false;
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        if only_positionals || arg == "-" || !arg.starts_with('-') {
            parsed.positionals.push(arg);
            continue;
        }
        if arg == "--" {
            only_positionals = true;
            continue;
        }
        let body = arg.strip_prefix("--").unwrap_or(&arg[1..]);
        let (name, inline) = match body.split_once('=') {
            Some((name, value)) => (name, Some(value)),
            None => (body, None),
        };
        if matches!(name, "h" | "help") {
            parsed.help = true;
            continue;
        }
        let Some(spec) = specs.iter().find(|spec| spec.name == name) else {
            errors.push(format!(
                "{program}: Unknown command line argument '{arg}'.  Try: '{argv0} --help'"
            ));
            continue;
        };
        match spec.kind {
            Kind::Flag => {
                let value = match inline {
                    None | Some("true" | "1") => true,
                    Some("false" | "0") => false,
                    Some(other) => {
                        errors.push(format!(
                            "{program}: for the {} option: '{other}' is invalid value for \
                             boolean argument! Try 0 or 1",
                            print_arg(spec.name)
                        ));
                        continue;
                    }
                };
                parsed.flags.insert(spec.name, value);
            }
            Kind::Value => {
                let value = match inline {
                    Some(value) => value.to_string(),
                    None => match args.next() {
                        Some(value) => value,
                        None => {
                            errors.push(format!(
                                "{program}: for the {} option: requires a value!",
                                print_arg(spec.name)
                            ));
                            continue;
                        }
                    },
                };
                parsed.values.insert(spec.name, value);
            }
        }
    }
    if let Some(max) = max_positionals
        && parsed.positionals.len() > max
    {
        errors.push(format!(
            "{program}: Too many positional arguments specified!\n\
             Can specify at most {max} positional arguments: See: {argv0} --help"
        ));
    }
    if errors.is_empty() {
        Ok(parsed)
    } else {
        Err(errors.join("\n"))
    }
}

/// Replaces a trailing `.ll`/`.bc` style extension, as the tools do when they
/// infer an output name from the input name.
pub fn derive_output_name(input: &str, strip: &str, append: &str) -> String {
    let stem = input.strip_suffix(strip).unwrap_or(input);
    format!("{stem}{append}")
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPECS: &[Spec] = &[
        Spec::value("o"),
        Spec::flag("f"),
        Spec::flag("disable-output"),
        Spec::value("data-layout"),
    ];

    fn run(args: &[&str]) -> Result<Args, String> {
        parse(
            "/bin/llvm-as",
            args.iter().map(|arg| arg.to_string()),
            SPECS,
            Some(1),
        )
    }

    #[test]
    fn accepts_llvm_spellings() {
        let args = run(&[
            "--disable-output",
            "-o",
            "-",
            "-data-layout=e-p:32:32",
            "in.ll",
        ])
        .expect("valid command line");
        assert!(args.flag("disable-output"));
        assert_eq!(args.value("o"), Some("-"));
        assert_eq!(args.value("data-layout"), Some("e-p:32:32"));
        assert_eq!(args.positionals, ["in.ll"]);
        let args = run(&["-disable-output=false", "--o=out.bc", "-"]).expect("valid");
        assert!(!args.flag("disable-output"));
        assert_eq!(args.value("o"), Some("out.bc"));
        assert_eq!(args.positionals, ["-"]);
    }

    #[test]
    fn later_occurrence_wins_and_double_dash_ends_options() {
        let args = run(&["-o", "a", "-o", "b", "--", "-x.ll"]).expect("valid");
        assert_eq!(args.value("o"), Some("b"));
        assert_eq!(args.positionals, ["-x.ll"]);
    }

    #[test]
    fn reports_llvm_error_texts() {
        assert_eq!(
            run(&["-bogus"]).unwrap_err(),
            "llvm-as: Unknown command line argument '-bogus'.  Try: '/bin/llvm-as --help'"
        );
        assert_eq!(
            run(&["-o"]).unwrap_err(),
            "llvm-as: for the -o option: requires a value!"
        );
        assert_eq!(
            run(&["-f=yes"]).unwrap_err(),
            "llvm-as: for the -f option: 'yes' is invalid value for boolean argument! Try 0 or 1"
        );
        assert_eq!(
            run(&["a.ll", "b.ll"]).unwrap_err(),
            "llvm-as: Too many positional arguments specified!\n\
             Can specify at most 1 positional arguments: See: /bin/llvm-as --help"
        );
    }

    #[test]
    fn derives_output_names() {
        assert_eq!(derive_output_name("dir/x.ll", ".ll", ".bc"), "dir/x.bc");
        assert_eq!(derive_output_name("x.txt", ".ll", ".bc"), "x.txt.bc");
    }
}

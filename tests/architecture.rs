use std::collections::BTreeSet;
use std::error::Error;
use std::ffi::OsStr;
use std::fmt;
use std::fs;
use std::mem;
use std::path::{Path, PathBuf};

use cargo_metadata::{DependencyKind, Metadata, MetadataCommand};
use rstest::rstest;
use syn::punctuated::Punctuated;
use syn::visit::{self, Visit};
use syn::{Expr, Ident, Macro, Token, UseGlob, UseName, UsePath, UseRename};

type TestResult<T> = Result<T, Box<dyn Error>>;

/// Crates that reach a socket, a terminal, a process or a tarball on disk: the shell may use them, the pure layers may not.
const IO_CRATES: &[&str] = &[
    "ureq",
    "ureq-proto",
    "reqwest",
    "hyper",
    "curl",
    "isahc",
    "attohttpc",
    "minreq",
    "surf",
    "tokio",
    "async-std",
    "smol",
    "clacky",
    "tar",
    "crossterm",
    "termion",
    "console",
    "dialoguer",
    "indicatif",
    "ratatui",
    "rustyline",
    "anstream",
    "duct",
    "xshell",
    "subprocess",
];

/// A path that starts with these segments is banned in the pure layers, with the rule it breaks.
const BANNED_PATHS: &[(&[&str], &str)] = &[
    (&["std", "fs"], "no disk IO outside files/ and packages/"),
    (&["std", "env"], "no environment access"),
    (&["std", "process"], "no processes"),
    (&["std", "net"], "no network"),
    (&["std", "io", "stdin"], "no terminal input"),
    (&["std", "io", "stdout"], "no terminal output"),
    (&["std", "io", "stderr"], "no terminal output"),
    (&["std", "time", "SystemTime"], "no clock"),
    (&["std", "time", "Instant"], "no clock"),
    (&["std", "thread"], "no threads"),
    (&["ureq"], "no network"),
    (&["crate", "command"], COMMAND_RULE),
];

const COMMAND_RULE: &str = "dependency modules do not import commands";

/// Paths under a banned prefix that are plain values and do no IO: `ExitCode` is what `ExitStatus` turns into.
const VALUES: &[&str] = &["std::process::ExitCode"];

const PRINT_MACROS: &[&str] = &["println", "eprintln", "print", "eprint", "dbg"];
const PRINT_RULE: &str = "no printing";

#[derive(Debug)]
struct RuleViolation {
    path: String,
    rule: &'static str,
}

impl fmt::Display for RuleViolation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "`{}` breaks the rule: {}", self.path, self.rule)
    }
}

/// Collects the banned paths of a syntax tree; `prefix` is the path of the `use` tree being walked.
#[derive(Debug, Default)]
struct PathVisitor {
    prefix: Vec<String>,
    violations: Vec<RuleViolation>,
}

fn starts_with(segments: &[String], banned: &[&str]) -> bool {
    let head = segments.iter().map(String::as_str).take(banned.len());
    head.eq(banned.iter().copied())
}

impl PathVisitor {
    fn record(&mut self, violations: Vec<RuleViolation>) {
        self.violations = mem::take(&mut self.violations).into_iter().chain(violations).collect();
    }

    fn check(&mut self, segments: &[String]) {
        let violations = BANNED_PATHS
            .iter()
            .filter(|(banned, _)| starts_with(segments, banned))
            .map(|(_, rule)| RuleViolation { path: segments.join("::"), rule })
            .filter(|hit| !VALUES.contains(&hit.path.as_str()))
            .collect();
        self.record(violations);
    }

    fn check_leaf(&mut self, ident: &Ident) {
        let leaf = (ident != "self").then(|| ident.to_string());
        let path = self.prefix.iter().cloned().chain(leaf).collect::<Vec<_>>();
        self.check(&path);
    }
}

impl<'ast> Visit<'ast> for PathVisitor {
    fn visit_item(&mut self, i: &'ast syn::Item) {
        visit_non_test_item(self, i);
    }

    fn visit_use_path(&mut self, i: &'ast UsePath) {
        let inner = [self.prefix.as_slice(), &[i.ident.to_string()]].concat();
        let outer = mem::replace(&mut self.prefix, inner);
        visit::visit_use_path(self, i);
        self.prefix = outer;
    }

    fn visit_use_name(&mut self, i: &'ast UseName) {
        self.check_leaf(&i.ident);
    }

    fn visit_use_rename(&mut self, i: &'ast UseRename) {
        self.check_leaf(&i.ident);
    }

    fn visit_use_glob(&mut self, _: &'ast UseGlob) {
        let path = self.prefix.clone();
        self.check(&path);
    }

    fn visit_path(&mut self, i: &'ast syn::Path) {
        let segments = i.segments.iter().map(|s| s.ident.to_string()).collect::<Vec<_>>();
        self.check(&segments);
        visit::visit_path(self, i);
    }

    fn visit_macro(&mut self, i: &'ast Macro) {
        let printed = i
            .path
            .segments
            .last()
            .map(|s| s.ident.to_string())
            .filter(|name| PRINT_MACROS.contains(&name.as_str()))
            .map(|name| RuleViolation { path: format!("{name}!"), rule: PRINT_RULE });
        self.record(printed.into_iter().collect());
        let inner = i
            .parse_body_with(Punctuated::<Expr, Token![,]>::parse_terminated)
            .into_iter()
            .flatten()
            .fold(PathVisitor::default(), |scan, e| scan_expr(scan, &e));
        self.record(inner.violations);
        visit::visit_macro(self, i);
    }
}

fn scan_expr(mut scan: PathVisitor, expr: &Expr) -> PathVisitor {
    scan.visit_expr(expr);
    scan
}

fn scan_file(mut scan: PathVisitor, file: &syn::File) -> PathVisitor {
    scan.visit_file(file);
    scan
}

fn visit_non_test_item(visitor: &mut PathVisitor, i: &syn::Item) {
    if !has_cfg_test(item_attrs(i)) {
        visit::visit_item(visitor, i);
    }
}

fn has_cfg_test(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|attr| {
        attr.path().is_ident("cfg")
            && attr.meta.require_list().is_ok_and(|list| list.tokens.to_string() == "test")
    })
}

fn item_attrs(item: &syn::Item) -> &[syn::Attribute] {
    match item {
        syn::Item::Const(i) => &i.attrs,
        syn::Item::Enum(i) => &i.attrs,
        syn::Item::ExternCrate(i) => &i.attrs,
        syn::Item::Fn(i) => &i.attrs,
        syn::Item::ForeignMod(i) => &i.attrs,
        syn::Item::Impl(i) => &i.attrs,
        syn::Item::Macro(i) => &i.attrs,
        syn::Item::Mod(i) => &i.attrs,
        syn::Item::Static(i) => &i.attrs,
        syn::Item::Struct(i) => &i.attrs,
        syn::Item::Trait(i) => &i.attrs,
        syn::Item::TraitAlias(i) => &i.attrs,
        syn::Item::Type(i) => &i.attrs,
        syn::Item::Union(i) => &i.attrs,
        syn::Item::Use(i) => &i.attrs,
        syn::Item::Verbatim(_) | _ => &[],
    }
}

/// The banned paths and macros in a Rust source.
fn violations(source: &str) -> Result<Vec<RuleViolation>, syn::Error> {
    let file = syn::parse_file(source)?;
    Ok(scan_file(PathVisitor::default(), &file).violations)
}

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn rust_files(dir: &Path) -> TestResult<Vec<PathBuf>> {
    let paths =
        fs::read_dir(dir)?.map(|entry| entry.map(|e| e.path())).collect::<Result<Vec<_>, _>>()?;
    let nested = paths
        .iter()
        .filter(|p| p.is_dir())
        .map(|p| rust_files(p))
        .collect::<TestResult<Vec<_>>>()?
        .concat();
    let own = paths.into_iter().filter(|p| p.extension().is_some_and(|e| e == "rs"));
    Ok(own.chain(nested).collect())
}

/// Whether the first part of `file` under `src` (a folder or a file name without `.rs`) is in `modules`.
fn in_modules(file: &Path, src: &Path, modules: &[&str]) -> bool {
    let first = file
        .strip_prefix(src)
        .ok()
        .and_then(|rel| rel.iter().next())
        .and_then(|part| Path::new(part).file_stem());
    modules.iter().any(|name| first == Some(OsStr::new(name)))
}

fn file_violations(file: &Path, src: &Path) -> TestResult<Vec<String>> {
    // These modules implement commands or expose them to the CLI.
    let command_layer =
        in_modules(file, src, &["cli", "command", "error", "exchange", "lib", "plan"]);
    let source = fs::read_to_string(file)?;
    Ok(violations(&source)?
        .into_iter()
        .filter(|hit| hit.rule != COMMAND_RULE || !command_layer)
        .map(|hit| format!("{}: {hit}", file.display()))
        .collect())
}

/// One line per violation in the sources under `crates/<dir>`, leaving out the parts in `modules`.
fn layer_violations(dir: &str, exempt: &[&str]) -> TestResult<Vec<String>> {
    let src = root().join("crates").join(dir);
    Ok(rust_files(&src)?
        .into_iter()
        .filter(|file| !in_modules(file, &src, exempt))
        .map(|file| file_violations(&file, &src))
        .collect::<TestResult<Vec<_>>>()?
        .concat())
}

fn metadata() -> TestResult<Metadata> {
    Ok(MetadataCommand::new().manifest_path(root().join("Cargo.toml")).no_deps().exec()?)
}

/// The names of the normal (not dev, not build) dependencies of a workspace crate.
fn normal_dependencies(crate_name: &str) -> TestResult<BTreeSet<String>> {
    let metadata = metadata()?;
    let package = metadata
        .workspace_packages()
        .into_iter()
        .find(|p| p.name.as_str() == crate_name)
        .ok_or_else(|| format!("no workspace crate {crate_name}"))?;
    Ok(package
        .dependencies
        .iter()
        .filter(|d| d.kind == DependencyKind::Normal)
        .map(|d| d.name.clone())
        .collect())
}

/// Crates that ask the terminal what it can do: rendering is the shell's job, so no path of the core's graph may reach them.
const TERMINAL_CRATES: &[&str] = &[
    "terminal_size",
    "supports-color",
    "supports-hyperlinks",
    "supports-unicode",
    "owo-colors",
    "is-terminal",
];

/// The `TERMINAL_CRATES` among the crates of `tree`, as `cargo tree --prefix none --format {p}` prints it.
fn terminal_crates(tree: &str) -> BTreeSet<&str> {
    tree.lines()
        .filter_map(|line| line.split_whitespace().next())
        .filter(|name| TERMINAL_CRATES.contains(name))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[rstest]
    #[case("sofi-core")]
    #[case("sofi")]
    fn pure_layers_do_not_depend_on_io_crates(#[case] layer: &str) {
        let io = normal_dependencies(layer)
            .unwrap()
            .into_iter()
            .filter(|d| IO_CRATES.contains(&d.as_str()))
            .collect::<Vec<_>>();

        assert!(io.is_empty(), "{layer} depends on IO crates: {io:?}");
    }

    #[test]
    fn the_core_depends_on_no_other_sofi_crate() {
        let found = normal_dependencies("sofi-core")
            .unwrap()
            .into_iter()
            .filter(|d| ["sofi", "sofi-cli"].contains(&d.as_str()))
            .collect::<Vec<_>>();

        assert!(found.is_empty(), "sofi-core depends on {found:?}");
    }

    #[test]
    fn the_core_reaches_no_terminal_crate() {
        // `cargo tree -p` unifies features over the selected crate only: what the shell enables does not count.
        let output = std::process::Command::new("cargo")
            .args([
                "tree",
                "-p",
                "sofi-core",
                "-e",
                "normal",
                "--target",
                "all",
                "--prefix",
                "none",
            ])
            .args(["--format", "{p}", "--manifest-path"])
            .arg(root().join("Cargo.toml"))
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", String::from_utf8(output.stderr).unwrap());

        let tree = String::from_utf8(output.stdout).unwrap();

        let found = terminal_crates(&tree);
        assert!(found.is_empty(), "sofi-core reaches terminal crates: {found:?}");
    }

    #[test]
    fn a_terminal_crate_in_the_tree_is_found() {
        let tree = "sofi-core v0.1.0 (/w/crates/sofi-core)\nmiette v7.6.0\nterminal_size v0.4.3\nowo-colors v4.2.0\nserde v1.0.0\n";

        assert_eq!(terminal_crates(tree), BTreeSet::from(["terminal_size", "owo-colors"]));
    }

    #[test]
    fn the_library_depends_on_neither_the_cli_core_nor_the_shell() {
        let deps = normal_dependencies("sofi").unwrap();

        assert!(!deps.contains("sofi-core"), "sofi must not depend on sofi-core: {deps:?}");
        assert!(!deps.contains("sofi-cli"), "sofi must not depend on sofi-cli: {deps:?}");
    }

    #[rstest]
    #[case("sofi-core/src", &[])]
    // the backends are modules of `sofi`, so they are scanned with the generator
    #[case("sofi/src", &["files", "packages"])]
    #[case("sofi-types/src", &[])]
    fn pure_sources_do_no_io(#[case] dir: &str, #[case] exempt: &[&str]) {
        let found = layer_violations(dir, exempt).unwrap();

        assert!(found.is_empty(), "{}", found.join("\n"));
    }

    #[rstest]
    #[case("use std::fs;", "std::fs")]
    #[case("use std::fs::{self};", "std::fs")]
    #[case("use std::process::*;", "std::process")]
    #[case("use std::{env, io::{self, stdout as out}};", "std::env")]
    #[case("use std::{env, io::{self, stdout as out}};", "std::io::stdout")]
    #[case("use std::io::{stdin, stderr};", "std::io::stdin")]
    #[case("use std::io::{stdin, stderr};", "std::io::stderr")]
    #[case("use std::time::{Duration, Instant};", "std::time::Instant")]
    #[case("use std::time::SystemTime as Clock;", "std::time::SystemTime")]
    #[case("use std::{net::TcpStream, thread};", "std::net::TcpStream")]
    #[case("use std::{net::TcpStream, thread};", "std::thread")]
    #[case("fn f() { let _ = std::env::var(\"X\"); }", "std::env::var")]
    #[case("fn f() { let _ = ::std::fs::read(\"x\"); }", "std::fs::read")]
    #[case("fn f(_: std::time::SystemTime) {}", "std::time::SystemTime")]
    #[case("fn f() { std::thread::spawn(|| ()); }", "std::thread::spawn")]
    #[case("fn f() { std::process::exit(1); }", "std::process::exit")]
    #[case("fn f() { std::io::stdout(); }", "std::io::stdout")]
    #[case("fn f() { let _ = ureq::get(\"x\"); }", "ureq::get")]
    #[case("use crate::command::generate::Generate;", "crate::command::generate::Generate")]
    #[case("fn f(_: crate::command::Command) {}", "crate::command::Command")]
    #[case("fn f() { println!(\"x\"); }", "println!")]
    #[case("fn f() { eprintln!(\"x\"); }", "eprintln!")]
    #[case("fn f() { print!(\"x\"); }", "print!")]
    #[case("fn f() { eprint!(\"x\"); }", "eprint!")]
    #[case("fn f() { dbg!(1); }", "dbg!")]
    #[case("fn f() { let _ = format!(\"{:?}\", std::fs::read(\"x\")); }", "std::fs::read")]
    fn each_rule_fires(#[case] source: &str, #[case] expected: &str) {
        let found = violations(source).unwrap();

        assert!(
            found.iter().any(|hit| hit.path == expected),
            "{source} did not report {expected}: {found:?}"
        );
    }

    #[test]
    fn allowed_paths_are_not_reported() {
        let source = "use std::io::Write; use std::time::Duration; use std::collections::BTreeMap; \
                  fn f() { let _ = format!(\"{}\", Duration::from_secs(1)); }";

        let found = violations(source).unwrap();

        assert!(found.is_empty(), "{found:?}");
    }

    #[test]
    fn a_violation_names_the_path_and_the_rule_in_one_line() {
        let lines =
            violations("use std::fs;").unwrap().iter().map(ToString::to_string).collect::<Vec<_>>();

        assert_eq!(lines, ["`std::fs` breaks the rule: no disk IO outside files/ and packages/"]);
    }

    #[test]
    fn cfg_test_items_are_ignored_while_cfg_not_test_is_checked() {
        let source = "\
            #[cfg(test)] mod tests { fn bench() { let _ = std::time::Instant::now(); } }\n\
            #[cfg(not(test))] fn prod() { let _ = std::fs::read(\"x\"); }\n";
        let found: Vec<String> = violations(source).unwrap().into_iter().map(|v| v.path).collect();
        assert_eq!(found, ["std::fs::read"]);
    }
}

use std::{
    collections::BTreeSet,
    error::Error,
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
};

use cargo_metadata::{DependencyKind, MetadataCommand};
use rstest::rstest;
use syn::{
    Expr, Ident, Macro, Token, UseGlob, UseName, UsePath, UseRename,
    punctuated::Punctuated,
    visit::{self, Visit},
};

type TestResult<T> = Result<T, Box<dyn Error>>;
type PathRule = (&'static [&'static str], &'static str);

const IO_CRATES: &str = "ureq ureq-proto reqwest hyper curl isahc attohttpc minreq surf tokio async-std smol clacky tar crossterm termion console dialoguer indicatif ratatui rustyline anstream duct xshell subprocess";
const TERMINAL_CRATES: &str =
    "terminal_size supports-color supports-hyperlinks supports-unicode owo-colors is-terminal";
const COMMAND_RULE: &str = "dependency modules do not import commands";
const BANNED_PATHS: &[PathRule] = &[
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
const VALUES: &[&str] = &["std::process::ExitCode"];
const PRIVATE_FS_HELPERS: &[&str] =
    &["write_under", "remove_under", "replace_file", "target_files"];
const PRIVATE_FS_RULE: &str = "sofi-cli must commit files via Report, not sofi::__private FS";

#[derive(Default)]
struct PathVisitor {
    rules: &'static [PathRule],
    check_private_fs: bool,
    prefix: Vec<String>,
    violations: Vec<(String, String)>,
}

impl PathVisitor {
    fn check_leaf(&mut self, ident: &Ident) {
        let leaf = (ident != "self").then(|| ident.to_string());
        let path: Vec<_> = self.prefix.iter().cloned().chain(leaf).collect();
        check_segments(self.rules, self.check_private_fs, &path, &mut self.violations);
    }
}

fn check_segments(
    rules: &[PathRule],
    check_private_fs: bool,
    segments: &[String],
    out: &mut Vec<(String, String)>,
) {
    let path = segments.join("::");
    if VALUES.contains(&path.as_str()) {
        return;
    }
    let matches = |prefix: &[&str]| {
        segments.iter().map(String::as_str).take(prefix.len()).eq(prefix.iter().copied())
    };
    out.extend(
        rules
            .iter()
            .filter(|(p, _)| matches(p))
            .map(|(_, rule)| (path.clone(), format!("`{path}` breaks the rule: {rule}"))),
    );
    let bypassed = check_private_fs
        && segments
            .windows(2)
            .any(|w| w[0] == "__private" && PRIVATE_FS_HELPERS.contains(&w[1].as_str()));
    out.extend(
        bypassed.then(|| (path.clone(), format!("`{path}` breaks the rule: {PRIVATE_FS_RULE}"))),
    );
}

impl<'ast> Visit<'ast> for PathVisitor {
    fn visit_item(&mut self, i: &'ast syn::Item) {
        visit_non_test(self, i);
    }

    fn visit_use_path(&mut self, i: &'ast UsePath) {
        self.prefix.push(i.ident.to_string());
        visit::visit_use_path(self, i);
        drop(self.prefix.pop());
    }

    fn visit_use_name(&mut self, i: &'ast UseName) {
        self.check_leaf(&i.ident);
    }

    fn visit_use_rename(&mut self, i: &'ast UseRename) {
        self.check_leaf(&i.ident);
    }

    fn visit_use_glob(&mut self, _: &'ast UseGlob) {
        check_segments(self.rules, self.check_private_fs, &self.prefix, &mut self.violations);
    }

    fn visit_path(&mut self, i: &'ast syn::Path) {
        let segments: Vec<_> = i.segments.iter().map(|s| s.ident.to_string()).collect();
        check_segments(self.rules, self.check_private_fs, &segments, &mut self.violations);
        visit::visit_path(self, i);
    }

    fn visit_macro(&mut self, i: &'ast Macro) {
        visit_macro_args(self, i);
        visit::visit_macro(self, i);
    }
}

fn visit_non_test(visitor: &mut PathVisitor, i: &syn::Item) {
    let is_test = item_attrs(i).iter().any(|attr| {
        attr.path().is_ident("cfg")
            && attr.meta.require_list().is_ok_and(|list| list.tokens.to_string() == "test")
    });
    if !is_test {
        visit::visit_item(visitor, i);
    }
}

fn visit_macro_args(visitor: &mut PathVisitor, i: &Macro) {
    if let Ok(args) = i.parse_body_with(Punctuated::<Expr, Token![,]>::parse_terminated) {
        args.iter().for_each(|expr| visitor.visit_expr(expr));
    }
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

fn violations(
    source: &str,
    rules: &'static [PathRule],
    check_private_fs: bool,
) -> Result<Vec<(String, String)>, syn::Error> {
    let mut scan = PathVisitor { rules, check_private_fs, ..Default::default() };
    scan.visit_file(&syn::parse_file(source)?);
    Ok(scan.violations)
}

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn rust_files(dir: &Path) -> TestResult<Vec<PathBuf>> {
    let mut stack = vec![dir.to_path_buf()];
    let mut out = Vec::new();
    while let Some(next) = stack.pop() {
        let (dirs, files): (Vec<_>, Vec<_>) = fs::read_dir(&next)?
            .map(|e| Ok(e?.path()))
            .collect::<TestResult<Vec<_>>>()?
            .into_iter()
            .partition(|p| p.is_dir());
        stack.extend(dirs);
        out.extend(files.into_iter().filter(|p| p.extension().is_some_and(|e| e == "rs")));
    }
    Ok(out)
}

fn in_modules(file: &Path, src: &Path, modules: &[&str]) -> bool {
    let first = file
        .strip_prefix(src)
        .ok()
        .and_then(|rel| rel.iter().next())
        .and_then(|part| Path::new(part).file_stem());
    modules.iter().any(|name| first == Some(OsStr::new(name)))
}

fn layer_violations(
    dir: &str,
    exempt: &[&str],
    rules: &'static [PathRule],
    check_private_fs: bool,
) -> TestResult<Vec<String>> {
    let src = root().join("crates").join(dir);
    let mut out = Vec::new();
    for file in rust_files(&src)?.into_iter().filter(|f| !in_modules(f, &src, exempt)) {
        let cmd_layer =
            in_modules(&file, &src, &["cli", "command", "error", "exchange", "lib", "plan"]);
        out.extend(
            violations(&fs::read_to_string(&file)?, rules, check_private_fs)?
                .into_iter()
                .filter(|(_, msg)| !cmd_layer || !msg.ends_with(COMMAND_RULE))
                .map(|(_, msg)| format!("{}: {msg}", file.display())),
        );
    }
    Ok(out)
}

fn dag_violations() -> TestResult<Vec<String>> {
    let metadata =
        MetadataCommand::new().manifest_path(root().join("Cargo.toml")).no_deps().exec()?;
    let packages = metadata.workspace_packages();
    let workspace: BTreeSet<&str> = packages.iter().map(|p| p.name.as_str()).collect();
    let specs: &[(&str, &[&str], &[&str], bool)] = &[
        ("sofi-types", &[], &[], false),
        ("sofi", &["sofi-types"], &["sofi-types"], false),
        ("sofi-core", &["sofi-types"], &["sofi-types"], false),
        ("sofi-cli", &["sofi", "sofi-core"], &["sofi-types", "sofi-core", "sofi"], true),
    ];
    let mut errors = Vec::new();
    for &(name, required, allowed, allow_io) in specs {
        let pkg = packages.iter().find(|p| p.name.as_str() == name).ok_or(name)?;
        let deps: BTreeSet<&str> = pkg
            .dependencies
            .iter()
            .filter(|d| d.kind == DependencyKind::Normal)
            .map(|d| d.name.as_str())
            .collect();
        let internal: BTreeSet<&str> = deps.intersection(&workspace).copied().collect();
        let missing: Vec<_> = required.iter().copied().filter(|d| !internal.contains(d)).collect();
        let extra: Vec<_> = internal.iter().copied().filter(|d| !allowed.contains(d)).collect();
        let io: Vec<_> = (!allow_io)
            .then(|| deps.iter().copied().filter(|d| IO_CRATES.split(' ').any(|c| c == *d)))
            .into_iter()
            .flatten()
            .collect();
        errors.extend(
            (!missing.is_empty() || !extra.is_empty() || !io.is_empty())
                .then(|| format!("{name}: missing={missing:?}, extra={extra:?}, io={io:?}")),
        );
    }
    Ok(errors)
}

fn terminal_crates(tree: &str) -> BTreeSet<&str> {
    tree.lines()
        .filter_map(|line| line.split_whitespace().next())
        .filter(|name| TERMINAL_CRATES.split(' ').any(|c| c == *name))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_dependency_dag() {
        let errors = dag_violations().unwrap();
        assert!(errors.is_empty(), "{}", errors.join("\n"));
    }

    #[test]
    fn the_core_reaches_no_terminal_crate() {
        let output = std::process::Command::new("cargo")
            .args("tree -p sofi-core -e normal --target all --prefix none --format {p} --manifest-path".split(' '))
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
        let tree = "sofi-core v0.1.0 (/w/crates/sofi-core)\nterminal_size v0.4.3\nowo-colors v4.2.0\nserde v1.0.0\n";
        assert_eq!(terminal_crates(tree), BTreeSet::from(["terminal_size", "owo-colors"]));
    }

    #[rstest]
    #[case("sofi-core/src", &[])]
    #[case("sofi/src", &["files", "packages"])]
    #[case("sofi-types/src", &[])]
    fn pure_sources_do_no_io(#[case] dir: &str, #[case] exempt: &[&str]) {
        let found = layer_violations(dir, exempt, BANNED_PATHS, false).unwrap();
        assert!(found.is_empty(), "{}", found.join("\n"));
    }

    #[test]
    fn sofi_cli_does_not_bypass_transactional_committer_via_private_fs() {
        let found = layer_violations("sofi-cli/src", &[], &[], true).unwrap();
        assert!(found.is_empty(), "{}", found.join("\n"));
    }

    #[test]
    fn private_fs_bypass_rule_fires() {
        let paths: Vec<_> =
            violations("use sofi::__private::{link_under, write_under};", &[], true)
                .unwrap()
                .into_iter()
                .map(|(p, _)| p)
                .collect();
        assert_eq!(paths, ["sofi::__private::write_under"]);
    }

    #[test]
    fn glossary_is_present_and_free_of_implementation_noise() {
        let text = fs::read_to_string(root().join("GLOSSARY.md")).unwrap();
        assert!(
            !text.trim().is_empty() && text.contains("## Language") && text.contains("_Avoid_:")
        );
        let leaks: Vec<_> =
            ["BTreeMap", "BTreeSet", "Vec<", "Arc<", "pub struct", "pub enum", "crate::"]
                .into_iter()
                .filter(|s| text.contains(s))
                .collect();
        assert!(leaks.is_empty(), "GLOSSARY.md leaks Rust tokens: {leaks:?}");
    }

    #[rstest]
    #[case("use std::{env, io::{self, stdout as out}};", "std::env")]
    #[case("use std::process::*;", "std::process")]
    #[case("use std::time::SystemTime as Clock;", "std::time::SystemTime")]
    #[case("fn f() { let _ = ::std::fs::read(\"x\"); }", "std::fs::read")]
    #[case("fn f() { let _ = ureq::get(\"x\"); }", "ureq::get")]
    #[case("fn f() { let _ = format!(\"{:?}\", std::fs::read(\"x\")); }", "std::fs::read")]
    #[case("use crate::command::generate::Generate;", "crate::command::generate::Generate")]
    #[case("fn f(_: crate::command::Command) {}", "crate::command::Command")]
    fn each_rule_fires(#[case] source: &str, #[case] expected: &str) {
        let found = violations(source, BANNED_PATHS, false).unwrap();
        assert!(found.iter().any(|(path, _)| path == expected), "{source}: {found:?}");
    }

    #[test]
    fn allowed_paths_are_not_reported() {
        let source = "use std::process::ExitCode; use std::io::Write; use std::time::Duration; \
                      use std::collections::BTreeMap; \
                      fn f(_: ExitCode) { let _ = format!(\"{}\", Duration::from_secs(1)); }";
        let found = violations(source, BANNED_PATHS, false).unwrap();
        assert!(found.is_empty(), "{found:?}");
    }

    #[test]
    fn a_violation_names_the_path_and_the_rule_in_one_line() {
        let hits = violations("use std::fs;", BANNED_PATHS, false).unwrap();
        assert_eq!(
            hits.iter().map(|(_, m)| m.as_str()).collect::<Vec<_>>(),
            ["`std::fs` breaks the rule: no disk IO outside files/ and packages/"]
        );
    }

    #[test]
    fn cfg_test_items_are_ignored_while_cfg_not_test_is_checked() {
        let source = "\
            #[cfg(test)] mod tests { fn bench() { let _ = std::time::Instant::now(); } }\n\
            #[cfg(not(test))] fn prod() { let _ = std::fs::read(\"x\"); }\n";
        let found: Vec<_> =
            violations(source, BANNED_PATHS, false).unwrap().into_iter().map(|(p, _)| p).collect();
        assert_eq!(found, ["std::fs::read"]);
    }
}

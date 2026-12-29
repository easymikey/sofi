use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use sofi_test_common::fixture;
use syn::{Meta, Token, ext::IdentExt, punctuated::Punctuated, visit::Visit};
use toml::{Table, Value};

fn files(path: PathBuf, excluded: &[PathBuf], matches: fn(&Path) -> bool) -> Vec<PathBuf> {
    if !fixture::is_dir(&path).unwrap() {
        return matches(&path).then_some(path).into_iter().collect();
    }
    fixture::entries(path)
        .unwrap()
        .into_iter()
        .filter(|child| !excluded.contains(child))
        .flat_map(|child| files(child, excluded, matches))
        .collect()
}

// Visit actual Rust attributes, not doc examples, strings or tokens emitted by quote!.
#[derive(Default)]
struct LintSuppressions {
    found: bool,
}

fn suppresses_lint(meta: &Meta) -> bool {
    let Some(name) = meta.path().get_ident().map(IdentExt::unraw) else { return false };
    if name != "cfg_attr" {
        return name == "allow" || name == "expect";
    }
    let args = meta
        .require_list()
        .unwrap()
        .parse_args_with(Punctuated::<Meta, Token![,]>::parse_terminated)
        .unwrap();
    // Skip the predicate, but check every nested attribute even on inactive branches.
    args.iter().skip(1).any(suppresses_lint)
}

impl<'ast> Visit<'ast> for LintSuppressions {
    fn visit_attribute(&mut self, i: &'ast syn::Attribute) {
        self.found |= suppresses_lint(&i.meta);
    }
}

fn parse_source(path: &Path) -> syn::File {
    let source = fixture::read_text(path).unwrap();
    syn::parse_file(&source).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

// A quoted module belongs to the consumer, whose crate root we cannot name.
// Visit Rust syntax, not the token streams passed to quote! or parse_quote!.
#[derive(Default)]
struct ImplicitPaths {
    found: bool,
}

// External preludes and consumer fixture imports are not internal module edges.
fn contains_glob(tree: &syn::UseTree) -> bool {
    match tree {
        syn::UseTree::Glob(_) => true,
        syn::UseTree::Path(path) => contains_glob(&path.tree),
        syn::UseTree::Group(group) => group.items.iter().any(contains_glob),
        syn::UseTree::Name(_) | syn::UseTree::Rename(_) => false,
    }
}

impl<'ast> Visit<'ast> for ImplicitPaths {
    fn visit_use_path(&mut self, i: &'ast syn::UsePath) {
        self.found |= i.ident == "crate" && contains_glob(&i.tree);
        syn::visit::visit_use_path(self, i);
    }

    fn visit_ident(&mut self, i: &'ast syn::Ident) {
        self.found |= i == "super";
    }

    fn visit_macro(&mut self, i: &'ast syn::Macro) {
        self.visit_path(&i.path);
        visit_macro_arguments(self, i);
    }
}

fn visit_macro_arguments(visitor: &mut ImplicitPaths, mac: &syn::Macro) {
    if mac.path.segments.last().is_some_and(|s| s.ident == "quote" || s.ident == "parse_quote") {
        return;
    }
    if let Ok(args) = mac.parse_body_with(Punctuated::<syn::Expr, Token![,]>::parse_terminated) {
        args.iter().for_each(|arg| visitor.visit_expr(arg));
    }
}

fn has_implicit_path(file: &syn::File) -> bool {
    let mut paths = ImplicitPaths::default();
    paths.visit_file(file);
    paths.found
}

fn has_suppression(path: &Path) -> bool {
    let file = parse_source(path);
    let mut suppressions = LintSuppressions::default();
    suppressions.visit_file(&file);
    suppressions.found
}

// Any new external dependency of the bottom layer needs review for IO.
const TYPES_DEPENDENCIES: &[&str] =
    &["data-encoding", "http", "nodejs-semver", "serde", "serde_json", "thiserror"];

fn check_workspace(metadata: &serde_json::Value) {
    let workspace: BTreeMap<_, _> = metadata["packages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|pkg| (pkg["name"].as_str().unwrap(), pkg))
        .collect();
    let fixtures_dev_only =
        |dep: &serde_json::Value| dep["name"] != "sofi-test-common" || dep["kind"] == "dev";
    for (name, package) in &workspace {
        let dependencies = package["dependencies"].as_array();
        assert!(
            dependencies.is_some_and(|deps| deps.iter().all(fixtures_dev_only)),
            "{name} uses sofi-test-common outside tests"
        );
    }
    for name in ["sofi-types", "sofi-core", "sofi-macros", "sofi-codegen", "sofi", "sofi-cli"] {
        check_edges(&workspace, name);
    }
}

fn check_edges(workspace: &BTreeMap<&str, &serde_json::Value>, name: &str) {
    for dep in workspace[name]["dependencies"].as_array().unwrap() {
        // Cargo exposes the original package name even for renamed dependencies.
        let target = dep["name"].as_str().unwrap();
        assert!(
            name != "sofi-core" || !matches!(target, "clap" | "clap_complete" | "miette"),
            "CLI dependency {name} -> {target}"
        );
        let local = workspace.contains_key(target)
            || dep.get("path").is_some()
            || target.starts_with("sofi-");
        let allowed_local = match name {
            "sofi-cli" => matches!(target, "sofi" | "sofi-core" | "sofi-test-common"),
            "sofi" => matches!(
                target,
                "sofi-types" | "sofi-core" | "sofi-codegen" | "sofi-macros" | "sofi-test-common"
            ),
            "sofi-core" | "sofi-codegen" | "sofi-macros" => target == "sofi-types",
            _ => false,
        };
        let allowed_external = name != "sofi-types"
            || TYPES_DEPENDENCIES.contains(&target)
            || (dep["kind"] == "dev"
                && matches!(target, "insta" | "proptest" | "rstest" | "trybuild"));
        let allowed = (local && allowed_local) || (!local && allowed_external);
        assert!(allowed, "unexpected dependency {name} -> {target}");
    }
}

fn has_package_prefix(package: &str, prefix: &str) -> bool {
    package
        .strip_prefix(prefix)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('-') || rest.starts_with('_'))
}

fn check_graph(repo: &Path, root_package: &str, forbidden: &[&str], args: &[&str]) {
    let output = fixture::cargo_tree(repo, args).unwrap();
    assert!(output.status.success(), "{}", String::from_utf8(output.stderr).unwrap());
    let graph = String::from_utf8(output.stdout).unwrap();
    let packages: Vec<_> =
        graph.lines().filter_map(|line| Some((line, line.split_whitespace().next()?))).collect();
    let found = packages.iter().any(|(_, package)| *package == root_package);
    let unexpected: Vec<_> = packages
        .iter()
        .filter(|(_, package)| forbidden.iter().any(|prefix| has_package_prefix(package, prefix)))
        .map(|(line, _)| *line)
        .collect();
    assert!(found, "missing package {root_package} in dependency graph:\n{graph}");
    assert!(
        unexpected.is_empty(),
        "unexpected dependencies of {root_package} ({args:?}):\n{}",
        unexpected.join("\n")
    );
}

const FILESYSTEM_METHODS: &[&str] = &[
    "std::path::Path::exists",
    "std::path::Path::try_exists",
    "std::path::Path::is_file",
    "std::path::Path::is_dir",
    "std::path::Path::read_dir",
    "std::path::Path::canonicalize",
    "std::fs::read",
    "std::fs::read_to_string",
    "std::fs::read_dir",
    "std::fs::read_link",
    "std::fs::write",
    "std::fs::remove_file",
    "std::fs::remove_dir",
    "std::fs::remove_dir_all",
    "std::fs::create_dir",
    "std::fs::create_dir_all",
    "std::fs::rename",
    "std::fs::metadata",
    "std::fs::symlink_metadata",
    "std::fs::canonicalize",
    "std::fs::copy",
    "std::fs::hard_link",
    "std::fs::set_permissions",
    "std::fs::OpenOptions::open",
    "std::fs::File::open",
    "std::fs::File::create",
    "std::fs::File::create_new",
];
const SHELL_METHODS: &[&str] = &[
    "std::env::var",
    "std::env::var_os",
    "std::env::current_dir",
    "std::env::temp_dir",
    "std::process::Command::new",
];

const BUILD_HOST_METHODS: &[&str] =
    &["std::io::stdout", "std::env::var_os", "std::env::current_exe", "std::process::Command::new"];
const CLI_METHODS: &[&str] = &[
    "std::io::stdout",
    "std::io::stderr",
    "std::env::args",
    "std::env::args_os",
    "std::env::current_exe",
    "std::thread::scope",
];
const TEST_COMMON_METHODS: &[&str] = &["std::thread::spawn", "std::env::current_exe"];
const TEST_COMMON_TYPES: &[&str] =
    &["std::net::TcpListener", "std::net::TcpStream", "std::time::Instant"];

fn permitted_omission(shell: &str, key: &str, path: &str) -> bool {
    let filesystem = FILESYSTEM_METHODS.contains(&path);
    let shared = filesystem || SHELL_METHODS.contains(&path);
    match (shell, key) {
        ("sofi-test-common", "disallowed-types") => TEST_COMMON_TYPES.contains(&path),
        ("sofi-test-common", "disallowed-methods") => shared || TEST_COMMON_METHODS.contains(&path),
        ("sofi-cli", "disallowed-methods") => shared || CLI_METHODS.contains(&path),
        ("sofi", "disallowed-methods") => filesystem || BUILD_HOST_METHODS.contains(&path),
        _ => false,
    }
}

// Clippy grants the four build-host methods per crate, not per module.
#[derive(Default)]
struct HostAccess {
    found: bool,
}

fn host_name(ident: &syn::Ident) -> bool {
    let name = ident.unraw();
    name == "env" || name == "process" || name == "stdout" || name == "stderr" || name == "stdin"
}

impl<'ast> Visit<'ast> for HostAccess {
    fn visit_path(&mut self, i: &'ast syn::Path) {
        // A bare identifier may name a local binding or the compile-time env! macro.
        self.found |= i.segments.len() > 1 && i.segments.iter().any(|part| host_name(&part.ident));
        syn::visit::visit_path(self, i);
    }

    fn visit_macro(&mut self, i: &'ast syn::Macro) {
        // A writer or environment read may be an argument to writeln! or another macro.
        let arguments = i.parse_body_with(Punctuated::<syn::Expr, Token![,]>::parse_terminated);
        self.found |= arguments.is_ok_and(|args| args.iter().any(host_argument));
    }

    fn visit_use_tree(&mut self, i: &'ast syn::UseTree) {
        self.found |= match i {
            syn::UseTree::Path(path) => host_name(&path.ident),
            syn::UseTree::Name(name) => host_name(&name.ident),
            syn::UseTree::Rename(rename) => host_name(&rename.ident),
            syn::UseTree::Group(_) | syn::UseTree::Glob(_) => false,
        };
        syn::visit::visit_use_tree(self, i);
    }
}

fn host_argument(expression: &syn::Expr) -> bool {
    let mut access = HostAccess::default();
    access.visit_expr(expression);
    access.found
}

fn accesses_host(source: &str) -> bool {
    let mut access = HostAccess::default();
    access.visit_file(&syn::parse_file(source).unwrap());
    access.found
}

const PATH_PROBE_METHODS: &[&str] =
    &["exists", "try_exists", "is_file", "is_dir", "read_dir", "canonicalize"];

// Clippy grants FILESYSTEM_METHODS at crate level; isolate raw std::fs and Path probes to files/.
#[derive(Default)]
struct FilesystemAccess {
    found: bool,
}

fn use_path_accesses_fs(path: &syn::UsePath, prefix: &[String]) -> bool {
    let segment = path.ident.unraw().to_string();
    if (prefix.is_empty() || prefix == ["std"]) && segment == "fs" {
        return true;
    }
    let next: Vec<_> = prefix.iter().cloned().chain(std::iter::once(segment)).collect();
    use_tree_accesses_fs(&path.tree, &next)
}

fn use_tree_accesses_fs(tree: &syn::UseTree, prefix: &[String]) -> bool {
    match tree {
        syn::UseTree::Path(path) => use_path_accesses_fs(path, prefix),
        syn::UseTree::Name(name) => use_leaf_accesses_fs(prefix, &name.ident.unraw().to_string()),
        syn::UseTree::Rename(rename) => {
            use_leaf_accesses_fs(prefix, &rename.ident.unraw().to_string())
        }
        syn::UseTree::Group(group) => {
            group.items.iter().any(|item| use_tree_accesses_fs(item, prefix))
        }
        syn::UseTree::Glob(_) => false,
    }
}

fn use_leaf_accesses_fs(prefix: &[String], ident: &str) -> bool {
    (prefix == ["std"] && ident == "fs")
        || (matches!(prefix.last().map(String::as_str), Some("Path" | "PathBuf"))
            && PATH_PROBE_METHODS.contains(&ident))
}

fn is_path_probe_pair(pair: &[String]) -> bool {
    matches!(pair.first().map(String::as_str), Some("Path" | "PathBuf"))
        && pair.get(1).is_some_and(|method| PATH_PROBE_METHODS.contains(&method.as_str()))
}

impl<'ast> Visit<'ast> for FilesystemAccess {
    fn visit_path(&mut self, i: &'ast syn::Path) {
        let segments: Vec<_> =
            i.segments.iter().map(|part| part.ident.unraw().to_string()).collect();
        let is_std_fs = segments.starts_with(&["std".to_owned(), "fs".to_owned()])
            || (segments.len() > 1 && segments.first().is_some_and(|first| first == "fs"));
        self.found |= is_std_fs || segments.windows(2).any(is_path_probe_pair);
        syn::visit::visit_path(self, i);
    }

    fn visit_expr_method_call(&mut self, i: &'ast syn::ExprMethodCall) {
        let method = i.method.unraw().to_string();
        self.found |= matches!(method.as_str(), "try_exists" | "read_dir");
        syn::visit::visit_expr_method_call(self, i);
    }

    fn visit_macro(&mut self, i: &'ast syn::Macro) {
        let arguments = i.parse_body_with(Punctuated::<syn::Expr, Token![,]>::parse_terminated);
        self.found |= arguments.is_ok_and(|args| args.iter().any(filesystem_argument));
    }

    fn visit_use_tree(&mut self, i: &'ast syn::UseTree) {
        self.found |= use_tree_accesses_fs(i, &[]);
    }
}

fn filesystem_argument(expression: &syn::Expr) -> bool {
    let mut access = FilesystemAccess::default();
    access.visit_expr(expression);
    access.found
}

fn accesses_filesystem(source: &str) -> bool {
    let mut access = FilesystemAccess::default();
    access.visit_file(&syn::parse_file(source).unwrap());
    access.found
}

fn banned_path(value: &Value) -> &str {
    value.as_table().unwrap()["path"].as_str().unwrap()
}

fn banned_paths<'a>(config: &'a Table, key: &str) -> BTreeSet<&'a str> {
    config[key].as_array().unwrap().iter().map(banned_path).collect()
}

fn require_bans<'a>(config: &Table, key: &str, required: impl Iterator<Item = &'a str>) {
    let banned = banned_paths(config, key);
    for path in required {
        assert!(banned.contains(path), "missing core ban in {key}: {path}");
    }
}

fn entry_path(line: &str) -> Option<&str> {
    let rest = line.trim_start().strip_prefix("{ path = \"")?;
    let (path, _) = rest.split_once('"')?;
    Some(path)
}

#[derive(Clone, Copy)]
enum BanSection {
    Methods,
    Types,
}

struct ShellFilter<'a> {
    shell: &'a str,
    methods: BTreeSet<&'a str>,
    types: BTreeSet<&'a str>,
    active: Option<BanSection>,
}

fn section_key(section: BanSection) -> &'static str {
    match section {
        BanSection::Methods => "disallowed-methods",
        BanSection::Types => "disallowed-types",
    }
}

fn keep_entry(filter: &ShellFilter<'_>, section: BanSection, path: &str) -> bool {
    let retained = match section {
        BanSection::Methods => &filter.methods,
        BanSection::Types => &filter.types,
    };
    retained.contains(path) || !permitted_omission(filter.shell, section_key(section), path)
}

fn next_section(current: Option<BanSection>, line: &str) -> Option<BanSection> {
    match line {
        "disallowed-methods = [" => Some(BanSection::Methods),
        "disallowed-types = [" => Some(BanSection::Types),
        "]" => None,
        _ => current,
    }
}

fn keep_line(filter: &mut ShellFilter<'_>, line: &str) -> bool {
    filter.active = next_section(filter.active, line);
    filter
        .active
        .zip(entry_path(line))
        .is_none_or(|(section, path)| keep_entry(filter, section, path))
}

fn check_shell_config(root_text: &str, root_config: &Table, shell: &str, text: &str) {
    let config: Table = toml::from_str(text).unwrap();
    let methods = banned_paths(&config, "disallowed-methods");
    let types = banned_paths(&config, "disallowed-types");
    assert!(methods.is_subset(&banned_paths(root_config, "disallowed-methods")));
    assert!(types.is_subset(&banned_paths(root_config, "disallowed-types")));
    let mut filter = ShellFilter { shell, methods, types, active: None };
    let lines: Vec<_> = root_text.lines().filter(|line| keep_line(&mut filter, line)).collect();
    let suffix = if root_text.ends_with('\n') { "\n" } else { "" };
    let expected = format!("{}{suffix}", lines.join("\n"));
    // Preserve reasons, ordering, thresholds and every other setting byte for byte.
    assert_eq!(text, expected, "{shell}/clippy.toml differs from root");
}

fn check_configs(root_text: &str, root_config: &Table, repo: &Path) {
    let excluded = [".git", "target", ".unlazy/worktrees"].map(|dir| repo.join(dir));
    for path in files(repo.to_owned(), &excluded, |p| {
        p.ends_with("clippy.toml") || p.ends_with(".clippy.toml")
    }) {
        check_config(root_text, root_config, repo, &path);
    }
}

fn check_config(root_text: &str, root_config: &Table, repo: &Path, path: &Path) {
    let relative = path.strip_prefix(repo).unwrap();
    if relative == Path::new("clippy.toml") {
        return;
    }
    let text = fixture::read_text(path).unwrap();
    // Generated-code consumers use Clippy defaults. Their marker files must
    // contain no settings, and no nested override is allowed.
    if relative == Path::new("tests/compile/clippy.toml")
        || relative == Path::new("tests/typed-maud/clippy.toml")
    {
        assert!(toml::from_str::<Table>(&text).unwrap().is_empty(), "{}", relative.display());
        return;
    }
    if relative == Path::new("tests/common/clippy.toml") {
        return check_shell_config(root_text, root_config, "sofi-test-common", &text);
    }
    let shell = ["sofi", "sofi-cli"]
        .into_iter()
        .find(|name| relative == Path::new("crates").join(name).join("clippy.toml"))
        .unwrap_or_else(|| panic!("unexpected Clippy config {}", relative.display()));
    check_shell_config(root_text, root_config, shell, &text);
}

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..")
}

#[cfg(test)]
mod tests {
    use std::{collections::BTreeSet, path::Path};

    use sofi_test_common::fixture;
    use toml::Table;

    use crate::architecture::{
        BUILD_HOST_METHODS, CLI_METHODS, FILESYSTEM_METHODS, SHELL_METHODS, TEST_COMMON_METHODS,
        TEST_COMMON_TYPES, accesses_filesystem, accesses_host, check_configs, check_graph,
        check_workspace, files, has_implicit_path, has_suppression, parse_source, require_bans,
        root,
    };

    fn rust_source(path: &Path) -> bool {
        path.extension().is_some_and(|ext| ext == "rs")
    }

    fn script_file(path: &Path) -> bool {
        path.extension().is_some_and(|ext| ext == "py" || ext == "sh")
    }

    #[test]
    fn no_shell_or_python_scripts_in_workspace() {
        let repo = root();
        let excluded = [".git", "target"].map(|dir| repo.join(dir));
        let violations: BTreeSet<_> = files(repo.clone(), &excluded, script_file)
            .into_iter()
            .map(|path| path.strip_prefix(&repo).unwrap().to_owned())
            .collect();
        assert!(violations.is_empty(), "shell or python scripts in workspace: {violations:#?}");
    }

    #[test]
    fn zero_allow_or_expect_in_workspace_sources() {
        let repo = root();
        let excluded =
            ["tests/snapshots", "tests/typed-maud", "tests/compile"].map(|dir| repo.join(dir));
        let violations: BTreeSet<_> = ["crates", "tests"]
            .into_iter()
            .flat_map(|dir| files(repo.join(dir), &excluded, rust_source))
            .filter(|path| has_suppression(path))
            .map(|path| path.strip_prefix(&repo).unwrap().to_owned())
            .collect();
        assert!(violations.is_empty(), "allow or expect attributes in {violations:#?}");
    }

    #[test]
    fn workspace_paths_are_explicit_and_independent_of_parent_modules() {
        let repo = root();
        let excluded = [repo.join("tests/snapshots")];
        let examples = fixture::entries(repo.join("examples"))
            .unwrap()
            .into_iter()
            .filter(|dir| fixture::is_dir(dir).unwrap())
            .flat_map(|dir| [dir.join("src"), dir.join("build.rs")])
            .filter(|path| fixture::exists(path).unwrap());
        let violations: BTreeSet<_> = [repo.join("crates"), repo.join("tests")]
            .into_iter()
            .chain(examples)
            .flat_map(|dir| files(dir, &excluded, rust_source))
            .filter(|path| has_implicit_path(&parse_source(path)))
            .map(|path| path.strip_prefix(&repo).unwrap().to_owned())
            .collect();
        assert!(violations.is_empty(), "use explicit crate-relative paths in {violations:#?}");
    }

    #[rstest::rstest]
    #[case("use super::job::Job;", true)]
    #[case("use super::{job::Job, JobOutput};", true)]
    #[case("pub(super) struct Job;", true)]
    #[case("pub(in super::super) fn run() {}", true)]
    #[case("fn run() { super::job::run(); }", true)]
    #[case("fn run() { assert_eq!(super::value(), 0); }", true)]
    #[case("use crate::generate::job::Job;", false)]
    #[case("use crate::job::*;", true)]
    #[case("use crate::{job::Job, report::{self, *}};", true)]
    #[case("use {crate::job::*, external::Item};", true)]
    #[case("use crate::job::{self, Output as Result};", false)]
    #[case("use external::prelude::*;", false)]
    #[case("fn emit() { quote! { use crate::job::*; } }", false)]
    #[case("fn emit() { quote! { use super::*; } }", false)]
    #[case("fn emit() { quote::quote!(super::value()); }", false)]
    fn path_check_distinguishes_source_from_generated_tokens(
        #[case] source: &str,
        #[case] expected: bool,
    ) {
        assert_eq!(has_implicit_path(&syn::parse_file(source).unwrap()), expected);
    }

    #[test]
    fn crate_dependency_dag_respects_functional_core() {
        let output = fixture::cargo_metadata(&root()).unwrap();
        assert!(output.status.success(), "{}", String::from_utf8(output.stderr).unwrap());
        let metadata: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        check_workspace(&metadata);
    }

    #[rstest::rstest]
    #[case("sofi-core", &["clap", "miette"], &["-p", "sofi-core", "--all-features"])]
    #[case("sofi-types", &["clap", "miette"], &["-p", "sofi-types", "--all-features"])]
    #[case(
        "sofi-codegen",
        &["oxc", "clap", "miette", "ureq", "tempfile"],
        &["-p", "sofi-codegen", "--all-features"]
    )]
    #[case("sofi", &["oxc", "clap", "miette"], &["-p", "sofi"])]
    #[case("sofi", &["oxc", "clap", "miette"], &["--manifest-path", "examples/cli-build/Cargo.toml"])]
    #[case("sofi", &["graviola", "serde_json", "oxc", "lightningcss"], &["-p", "sofi", "--no-default-features", "--features", "maud-macro,htmx"])]
    #[case("sofi", &["graviola", "serde_json", "oxc", "lightningcss"], &["-p", "sofi", "--no-default-features", "--features", "maud-0-28"])]
    #[case("sofi", &["lightningcss", "cssparser", "url", "ring", "sha2", "aws-lc"], &["-p", "sofi", "--no-default-features", "--features", "maud,axum"])]
    #[case("sofi-cli", &["url", "ring", "sha2", "aws-lc", "webpki-roots", "miette", "prettyplease"], &["-p", "sofi-cli"])]
    fn feature_dependency_graphs_exclude_forbidden_crates(
        #[case] root_package: &str,
        #[case] forbidden: &[&str],
        #[case] args: &[&str],
    ) {
        check_graph(&root(), root_package, forbidden, args);
    }

    #[test]
    fn only_the_build_host_accesses_process_state_in_the_build_library() {
        let crates = root().join("crates");
        let host = crates.join("sofi/src/build_host.rs");
        let violations: Vec<_> = ["sofi", "sofi-codegen", "sofi-core"]
            .into_iter()
            .flat_map(|name| files(crates.join(name).join("src"), &[], rust_source))
            .filter(|path| path != &host)
            .filter(|path| accesses_host(&fixture::read_text(path).unwrap()))
            .collect();
        assert!(violations.is_empty(), "direct build-host access in {violations:?}");
    }

    #[test]
    fn only_files_adapter_calls_raw_std_fs_in_sofi_library() {
        let files_dir = root().join("crates/sofi/src/files");
        let adapters =
            ["bounded.rs", "output.rs", "stage.rs", "watch.rs"].map(|name| files_dir.join(name));
        let violations: Vec<_> = ["sofi", "sofi-codegen", "sofi-core"]
            .into_iter()
            .flat_map(|name| files(root().join("crates").join(name).join("src"), &[], rust_source))
            .filter(|path| !adapters.contains(path))
            .filter(|path| accesses_filesystem(&fixture::read_text(path).unwrap()))
            .collect();
        assert!(
            violations.is_empty(),
            "direct filesystem access outside sofi::files: {violations:?}"
        );
    }

    #[test]
    fn filesystem_check_detects_std_fs_and_path_probes() {
        assert!(accesses_filesystem("use std::fs;"));
        assert!(accesses_filesystem("use std::fs::File;"));
        assert!(accesses_filesystem("use std::{fs::read, io};"));
        assert!(accesses_filesystem("fn f() { let _ = std::fs::read(\"a\"); }"));
        assert!(accesses_filesystem("fn f(p: &Path) -> bool { std::path::Path::exists(p) }"));
        assert!(accesses_filesystem("fn f(p: &Path) -> bool { Path::is_file(p) }"));
        assert!(accesses_filesystem("fn f(p: &Path) { let _ = p.try_exists(); }"));
        assert!(accesses_filesystem("fn f(p: &Path) { let _ = p.read_dir(); }"));
        assert!(!accesses_filesystem("use std::os::unix::fs::MetadataExt as _;"));
        assert!(!accesses_filesystem("fn f(m: &Metadata) -> bool { m.is_file() }"));
        assert!(!accesses_filesystem(
            "fn f(p: &Path) { let _ = crate::files::bounded::read_text_bytes(p); }"
        ));
    }

    #[test]
    fn cli_presentation_does_not_access_process_state() {
        let source = root().join("crates/sofi-cli/src/presentation.rs");
        assert!(!accesses_host(&fixture::read_text(&source).unwrap()));
    }

    #[test]
    fn host_check_detects_qualified_calls_and_aliased_imports() {
        assert!(accesses_host("use std::io::stderr as diagnostics;"));
        assert!(accesses_host("fn get() { std::env::current_exe(); }"));
        assert!(accesses_host("use std::{io::stdout as output};"));
        assert!(accesses_host("use std::process::Command;"));
        assert!(accesses_host(r#"fn emit() { writeln!(std::io::stdout(), ""); }"#));
        assert!(!accesses_host(r#"fn get() { env!("OUT_DIR"); }"#));
    }

    #[test]
    fn root_config_disallows_shell_io_in_functional_core() {
        let config: Table = toml::from_str(include_str!("../clippy.toml")).unwrap();
        let methods = FILESYSTEM_METHODS
            .iter()
            .chain(SHELL_METHODS)
            .chain(BUILD_HOST_METHODS)
            .chain(CLI_METHODS)
            .chain(TEST_COMMON_METHODS);
        let types = TEST_COMMON_TYPES.iter().copied().chain([
            "std::time::SystemTime",
            "std::sync::Mutex",
            "std::cell::RefCell",
        ]);
        require_bans(&config, "disallowed-methods", methods.copied());
        require_bans(&config, "disallowed-types", types);
    }

    #[test]
    fn clippy_configs_match_root_except_os_io_syscalls() {
        let repo = root();
        let root_text = include_str!("../clippy.toml");
        let root_config: Table = toml::from_str(root_text).unwrap();
        check_configs(root_text, &root_config, &repo);
    }

    #[test]
    fn glossary_is_present_and_free_of_implementation_noise() {
        let text = fixture::read_text(root().join("GLOSSARY.md")).unwrap();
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
}

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use sofi_test_common::fixture;
use syn::{Meta, Token, ext::IdentExt, punctuated::Punctuated, visit::Visit};
use toml_edit::DocumentMut;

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
const TYPES_DEPENDENCIES: &[&str] = &[
    "clap",
    "data-encoding",
    "miette",
    "nodejs-semver",
    "percent-encoding",
    "serde",
    "serde_json",
    "thiserror",
    "url",
];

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
    let filesystem = workspace["sofi-fs"]["dependencies"].as_array().unwrap();
    assert!(filesystem.iter().all(|dep| matches!(dep["name"].as_str(), Some("sha2" | "tempfile"))));
    for name in ["sofi-types", "sofi-core", "sofi-macros", "sofi-codegen", "sofi", "sofi-cli"] {
        check_edges(&workspace, name);
    }
}

fn check_edges(workspace: &BTreeMap<&str, &serde_json::Value>, name: &str) {
    for dep in workspace[name]["dependencies"].as_array().unwrap() {
        // Cargo exposes the original package name even for renamed dependencies.
        let target = dep["name"].as_str().unwrap();
        let local = workspace.contains_key(target)
            || dep.get("path").is_some()
            || target.starts_with("sofi-");
        let allowed_local = match name {
            "sofi-cli" => matches!(target, "sofi" | "sofi-core" | "sofi-fs" | "sofi-test-common"),
            "sofi" => matches!(
                target,
                "sofi-types"
                    | "sofi-core"
                    | "sofi-codegen"
                    | "sofi-fs"
                    | "sofi-macros"
                    | "sofi-test-common"
            ),
            "sofi-core" | "sofi-codegen" | "sofi-macros" => target == "sofi-types",
            _ => false,
        };
        let allowed_external = name != "sofi-types"
            || TYPES_DEPENDENCIES.contains(&target)
            || (dep["kind"] == "dev" && matches!(target, "insta" | "rstest" | "trybuild"));
        let allowed = (local && allowed_local) || (!local && allowed_external);
        assert!(allowed, "unexpected dependency {name} -> {target}");
    }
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
        ("sofi-fs", "disallowed-methods") => filesystem,
        ("sofi", "disallowed-methods") => BUILD_HOST_METHODS.contains(&path),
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

fn banned_path(value: &toml_edit::Value) -> &str {
    value.as_inline_table().unwrap()["path"].as_str().unwrap()
}

fn banned_paths<'a>(config: &'a DocumentMut, key: &str) -> BTreeSet<&'a str> {
    config[key].as_array().unwrap().iter().map(banned_path).collect()
}

fn require_bans<'a>(config: &DocumentMut, key: &str, required: impl Iterator<Item = &'a str>) {
    let banned = banned_paths(config, key);
    for path in required {
        assert!(banned.contains(path), "missing core ban in {key}: {path}");
    }
}

fn remove_permitted_omissions(
    expected: &mut DocumentMut,
    config: &DocumentMut,
    shell: &str,
    key: &str,
) {
    let retained = banned_paths(config, key);
    expected[key].as_array_mut().unwrap().retain(|value| {
        let path = banned_path(value);
        retained.contains(path) || !permitted_omission(shell, key, path)
    });
}

fn check_shell_config(root_config: &DocumentMut, shell: &str, text: &str) {
    let config: DocumentMut = text.parse().unwrap();
    let mut expected = root_config.clone();
    for key in ["disallowed-methods", "disallowed-types"] {
        remove_permitted_omissions(&mut expected, &config, shell, key);
    }
    // Preserve reasons, ordering, thresholds and every other setting byte for byte.
    assert_eq!(text, expected.to_string(), "{shell}/clippy.toml differs from root");
}

fn check_configs(root_config: &DocumentMut, repo: &Path) {
    let excluded = [".git", "target", ".unlazy/worktrees"].map(|dir| repo.join(dir));
    for path in files(repo.to_owned(), &excluded, |p| {
        p.ends_with("clippy.toml") || p.ends_with(".clippy.toml")
    }) {
        check_config(root_config, repo, &path);
    }
}

fn check_config(root_config: &DocumentMut, repo: &Path, path: &Path) {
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
        assert!(text.parse::<DocumentMut>().unwrap().is_empty(), "{}", relative.display());
        return;
    }
    if relative == Path::new("tests/common/clippy.toml") {
        return check_shell_config(root_config, "sofi-test-common", &text);
    }
    let shell = ["sofi", "sofi-cli", "sofi-fs"]
        .into_iter()
        .find(|name| relative == Path::new("crates").join(name).join("clippy.toml"))
        .unwrap_or_else(|| panic!("unexpected Clippy config {}", relative.display()));
    check_shell_config(root_config, shell, &text);
}

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn non_command_imports_command(path: &Path) -> Option<String> {
    let text = fixture::read_text(path).unwrap();
    let prod = text.split("#[cfg(test)]").next().unwrap_or("");
    prod.contains("crate::command").then(|| path.display().to_string())
}

#[cfg(test)]
mod tests {
    use std::{collections::BTreeSet, path::Path};

    use sofi_test_common::fixture;
    use toml_edit::DocumentMut;

    use crate::architecture::{
        BUILD_HOST_METHODS, CLI_METHODS, FILESYSTEM_METHODS, SHELL_METHODS, TEST_COMMON_METHODS,
        TEST_COMMON_TYPES, accesses_host, check_configs, check_workspace, files, has_implicit_path,
        has_suppression, non_command_imports_command, parse_source, require_bans, root,
    };

    fn rust_source(path: &Path) -> bool {
        path.extension().is_some_and(|ext| ext == "rs")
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

    #[test]
    fn only_the_build_host_accesses_process_state_in_the_build_library() {
        let crates = root().join("crates");
        let hosts = [crates.join("sofi/src/build_host.rs"), crates.join("sofi/src/cli_build.rs")];
        let violations: Vec<_> = ["sofi", "sofi-codegen", "sofi-fs"]
            .into_iter()
            .flat_map(|name| files(crates.join(name).join("src"), &[], rust_source))
            .filter(|path| {
                !hosts.contains(path) && accesses_host(&fixture::read_text(path).unwrap())
            })
            .collect();
        assert!(violations.is_empty(), "direct build-host access in {violations:?}");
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
        let config: DocumentMut = include_str!("../clippy.toml").parse().unwrap();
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
        let root_config: DocumentMut = include_str!("../clippy.toml").parse().unwrap();
        check_configs(&root_config, &repo);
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

    fn core_dependency_violations(dir: &Path) -> Vec<String> {
        let excluded = [
            "cli.rs",
            "command.rs",
            "command",
            "error.rs",
            "exchange.rs",
            "lib.rs",
            "plan.rs",
            "plan",
        ]
        .map(|name| dir.join(name));
        files(dir.to_owned(), &excluded, rust_source)
            .into_iter()
            .filter_map(|path| non_command_imports_command(&path))
            .collect()
    }

    #[test]
    fn core_dependency_check_detects_nested_imports() {
        let tmp = tempfile::tempdir().unwrap();
        let nested = tmp.path().join("config/nested");
        fixture::create_dir(&nested).unwrap();
        let path = nested.join("plan.rs");
        fixture::write(&path, "use crate::command;").unwrap();
        assert_eq!(core_dependency_violations(tmp.path()), [path.display().to_string()]);
    }

    #[test]
    fn core_dependency_modules_do_not_import_commands() {
        let violations = core_dependency_violations(&root().join("crates/sofi-core/src"));
        assert!(violations.is_empty(), "core modules import crate::command: {violations:?}");
    }
}

#[cfg(test)]
mod diagnostics;

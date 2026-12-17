use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use sofi_testkit::fixture;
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
struct Suppressions(bool);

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

impl<'ast> Visit<'ast> for Suppressions {
    fn visit_attribute(&mut self, i: &'ast syn::Attribute) {
        self.0 |= suppresses_lint(&i.meta);
    }
}

fn has_suppression(path: &Path) -> bool {
    let source = fixture::read_text(path).unwrap();
    let file = syn::parse_file(&source).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let mut suppressions = Suppressions(false);
    suppressions.visit_file(&file);
    suppressions.0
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
    for name in ["sofi-types", "sofi-core", "sofi-macros"] {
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
        let allowed_local = name != "sofi-types" && target == "sofi-types";
        let allowed_external = name != "sofi-types"
            || TYPES_DEPENDENCIES.contains(&target)
            || (dep["kind"] == "dev" && matches!(target, "insta" | "rstest" | "trybuild"));
        let allowed = (local && allowed_local) || (!local && allowed_external);
        assert!(allowed, "unexpected dependency {name} -> {target}");
    }
}

const ALLOWED_SHELL_SYSCALLS: &[&str] = &[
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
    "std::env::var",
    "std::env::var_os",
    "std::env::current_dir",
    "std::env::temp_dir",
    "std::process::Command::new",
];

const CLI_METHODS: &[&str] = &[
    "std::io::stdout",
    "std::io::stderr",
    "std::env::args",
    "std::env::args_os",
    "std::env::current_exe",
    "std::thread::scope",
];
const TESTKIT_METHODS: &[&str] = &["std::thread::spawn", "std::env::current_exe"];
const TESTKIT_TYPES: &[&str] =
    &["std::net::TcpListener", "std::net::TcpStream", "std::time::Instant"];

fn permitted_omission(shell: &str, key: &str, path: &str) -> bool {
    match (shell, key) {
        ("sofi-testkit", "disallowed-types") => TESTKIT_TYPES.contains(&path),
        ("sofi-testkit", "disallowed-methods") => {
            ALLOWED_SHELL_SYSCALLS.contains(&path) || TESTKIT_METHODS.contains(&path)
        }
        ("sofi-cli", "disallowed-methods") => {
            ALLOWED_SHELL_SYSCALLS.contains(&path) || CLI_METHODS.contains(&path)
        }
        ("sofi-io", "disallowed-methods") => {
            ALLOWED_SHELL_SYSCALLS.contains(&path)
                || matches!(path, "std::io::stdout" | "std::env::current_exe")
        }
        _ => false,
    }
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
    let shell = ["sofi-cli", "sofi-io", "sofi-testkit"]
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
    use super::*;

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
    fn crate_dependency_dag_respects_functional_core() {
        let output = fixture::cargo_metadata(&root()).unwrap();
        assert!(output.status.success(), "{}", String::from_utf8(output.stderr).unwrap());
        let metadata: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        check_workspace(&metadata);
    }

    #[test]
    fn root_config_disallows_shell_io_in_functional_core() {
        let config: DocumentMut = include_str!("../clippy.toml").parse().unwrap();
        let methods = ALLOWED_SHELL_SYSCALLS.iter().chain(CLI_METHODS).chain(TESTKIT_METHODS);
        let types = TESTKIT_TYPES.iter().copied().chain([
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

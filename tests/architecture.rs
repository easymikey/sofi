use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use syn::{Meta, Token, ext::IdentExt, punctuated::Punctuated, visit::Visit};
use toml_edit::DocumentMut;

fn files_at(entry: &fs::DirEntry, matches: fn(&Path) -> bool) -> Vec<PathBuf> {
    let path = entry.path();
    if entry.file_type().unwrap().is_dir() {
        return files(&path, matches);
    }
    matches(&path).then_some(path).into_iter().collect()
}

fn files(dir: &Path, matches: fn(&Path) -> bool) -> Vec<PathBuf> {
    if dir.ends_with(".git") || dir.ends_with("target") || dir.ends_with(".unlazy/worktrees") {
        return Vec::new();
    }
    fs::read_dir(dir).unwrap().flat_map(|entry| files_at(&entry.unwrap(), matches)).collect()
}

// Visit actual Rust attributes, not doc examples, strings or tokens emitted by quote!.
struct LintAttributes<'a> {
    file: &'a Path,
    direct: usize,
    conditional: usize,
}

fn check_attribute(attrs: &mut LintAttributes<'_>, meta: &Meta, conditional: bool) {
    let Some(name) = meta.path().get_ident().map(IdentExt::unraw) else { return };
    assert!(name != "allow", "unexpected allow in {}", attrs.file.display());
    if name == "expect" {
        attrs.conditional += usize::from(conditional);
        attrs.direct += usize::from(!conditional);
    }
    if name != "cfg_attr" {
        return;
    }
    let args = meta
        .require_list()
        .unwrap()
        .parse_args_with(Punctuated::<Meta, Token![,]>::parse_terminated)
        .unwrap();
    // The first argument is a cfg predicate; the rest are attributes.
    for attr in args.iter().skip(1) {
        check_attribute(attrs, attr, true);
    }
}

impl<'ast> Visit<'ast> for LintAttributes<'_> {
    fn visit_attribute(&mut self, i: &'ast syn::Attribute) {
        check_attribute(self, &i.meta, false);
    }
}

fn expectations(crates: &Path, path: &Path) -> Option<(PathBuf, (usize, usize))> {
    let source = fs::read_to_string(path).unwrap();
    let file = syn::parse_file(&source).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let relative = path.strip_prefix(crates).unwrap();
    let mut attrs = LintAttributes { file: relative, direct: 0, conditional: 0 };
    attrs.visit_file(&file);
    (attrs.direct != 0 || attrs.conditional != 0)
        .then(|| (relative.to_owned(), (attrs.direct, attrs.conditional)))
}

// Any new external dependency of the bottom layer needs review for IO.
const TYPES_DEPENDENCIES: &[&str] = &[
    "base64",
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

fn permitted_omission(shell: &str, key: &str, path: &str) -> bool {
    match (shell, key) {
        ("sofi-testkit", "disallowed-types") => {
            matches!(path, "std::net::TcpListener" | "std::net::TcpStream" | "std::time::Instant")
        }
        ("sofi-testkit", "disallowed-methods") => path == "std::thread::spawn",
        ("sofi-cli", "disallowed-methods") => {
            ALLOWED_SHELL_SYSCALLS.contains(&path)
                || matches!(
                    path,
                    "std::io::stdout"
                        | "std::io::stderr"
                        | "std::env::args"
                        | "std::env::args_os"
                        | "std::env::current_exe"
                        | "std::thread::scope"
                )
        }
        ("sofi-io", "disallowed-methods") => ALLOWED_SHELL_SYSCALLS.contains(&path),
        _ => false,
    }
}

fn banned_path(value: &toml_edit::Value) -> &str {
    value.as_inline_table().unwrap()["path"].as_str().unwrap()
}

fn remove_permitted_omissions(
    expected: &mut DocumentMut,
    config: &DocumentMut,
    shell: &str,
    key: &str,
) {
    let retained: BTreeSet<_> = config[key].as_array().unwrap().iter().map(banned_path).collect();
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
    for path in files(repo, |p| p.ends_with("clippy.toml") || p.ends_with(".clippy.toml")) {
        check_config(root_config, repo, &path);
    }
}

fn check_config(root_config: &DocumentMut, repo: &Path, path: &Path) {
    let relative = path.strip_prefix(repo).unwrap();
    if relative == Path::new("clippy.toml") {
        return;
    }
    let text = fs::read_to_string(path).unwrap();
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
    let text = fs::read_to_string(path).ok()?;
    let prod = text.split("#[cfg(test)]").next().unwrap_or("");
    prod.contains("crate::command").then(|| path.display().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expect_attributes_are_frozen_to_architectural_boundaries() {
        let crates = root().join("crates");
        let actual: BTreeMap<_, _> =
            files(&crates, |p| p.extension().is_some_and(|ext| ext == "rs"))
                .into_iter()
                .filter_map(|path| expectations(&crates, &path))
                .collect();
        let frozen = [
            ("sofi-core/src/plan.rs", 1),
            ("sofi-core/src/resolve.rs", 3),
            ("sofi-types/src/paths.rs", 1),
            ("sofi-types/src/registry_url.rs", 1),
            ("sofi/src/build.rs", 1),
            ("sofi/src/codegen/json.rs", 3),
            ("sofi/src/codegen/pretty.rs", 2),
            ("sofi/src/files/read.rs", 1),
            ("sofi/src/files/write.rs", 1),
            ("sofi/src/lib.rs", 2),
            ("sofi/src/manifest/cem.rs", 1),
            ("sofi/src/model/from_manifest.rs", 1),
            ("sofi/src/packages.rs", 1),
        ];
        assert_eq!(
            actual,
            frozen.map(|(file, count)| (PathBuf::from(file), (count, 0))).into(),
            "(direct, conditional) expectations"
        );
    }

    #[test]
    fn crate_dependency_dag_respects_functional_core() {
        let output = Command::new(env!("CARGO"))
            .current_dir(root())
            .args(["metadata", "--no-deps", "--format-version", "1"])
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", String::from_utf8(output.stderr).unwrap());
        let metadata: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        check_workspace(&metadata);
    }

    #[test]
    fn clippy_configs_match_root_except_os_io_syscalls() {
        let repo = root();
        let root_config: DocumentMut =
            fs::read_to_string(repo.join("clippy.toml")).unwrap().parse().unwrap();
        check_configs(&root_config, &repo);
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

    #[test]
    fn core_dependency_modules_do_not_import_commands() {
        let dir = root().join("crates/sofi-core/src");
        let exempt = [
            "cli.rs",
            "command.rs",
            "command",
            "error.rs",
            "exchange.rs",
            "lib.rs",
            "plan.rs",
            "plan",
        ];
        let violations: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .filter_map(|entry| Some(entry.ok()?.path()))
            .filter(|path| path.extension().is_some_and(|e| e == "rs"))
            .filter(|path| !path.file_name().is_some_and(|n| exempt.iter().any(|e| n == *e)))
            .filter_map(|path| non_command_imports_command(&path))
            .collect();
        assert!(violations.is_empty(), "core modules import crate::command: {violations:?}");
    }
}

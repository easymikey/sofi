use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

use clap::CommandFactory as _;
use rstest::rstest;

use crate::support::{copy_dir_all, fixture, stderr, stdout};

pub(crate) fn run(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_sofi"))
        .env_clear()
        .env("XDG_CACHE_HOME", dir.join("cache"))
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap()
}

pub(crate) fn success(dir: &Path, args: &[&str]) -> String {
    let output = run(dir, args);
    assert!(output.status.success(), "{args:?}: {}", stderr(&output));
    stdout(&output)
}

#[test]
fn only_seven_flat_commands() {
    let mut cli = sofi_cli::Cli::command();
    cli.build();
    let commands = cli.get_subcommands().map(clap::Command::get_name).collect::<Vec<_>>();
    assert_eq!(commands, ["init", "add", "remove", "update", "fetch", "build", "why"]);
    assert!(cli.get_subcommands().all(|command| !command.has_subcommands()));
    let help = cli.render_long_help().to_string();
    assert!(help.contains("Maud") && !help.contains("try_parse_from"), "{help}");
    cli.debug_assert();
}

#[test]
fn removed_commands_and_options_are_usage_errors() {
    let tmp = tempfile::tempdir().unwrap();
    for line in [
        "new",
        "audit",
        "lint",
        "css",
        "explain",
        "man",
        "completions",
        "sync",
        "pins",
        "outdated",
        "prune",
        "diff",
        "registry",
        "add registry",
        "add registry foo",
        "update pins",
        "update prune",
        "update outdated",
        "update diff",
        "init --backend maud",
        "init --build-rs",
        "add lit --backend html",
        "--format json fetch",
        "build --format json",
    ] {
        let args = line.split_whitespace().collect::<Vec<_>>();
        let output = run(tmp.path(), &args);
        assert_eq!(output.status.code(), Some(2), "{line}");
        assert!(stderr(&output).contains("--help"), "{line}: {}", stderr(&output));
    }
    assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 0);
}

#[test]
fn init_creates_sofi_toml_without_touching_cargo_or_lockfile() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let cargo = root.join("Cargo.toml");
    let cargo_text = "[package]\nname='app'\n";
    let build_text = "fn main() {}";
    fs::write(&cargo, cargo_text).unwrap();
    fs::write(root.join("build.rs"), build_text).unwrap();
    success(root, &["init"]);
    assert_eq!(fs::read_to_string(&cargo).unwrap(), cargo_text);
    assert_eq!(fs::read_to_string(root.join("build.rs")).unwrap(), build_text);
    assert!(root.join("sofi.toml").is_file());
    assert!(!root.join("sofi.lock").exists());
    assert_eq!(run(root, &["init"]).status.code(), Some(2));
    assert_eq!(fs::read_to_string(cargo).unwrap(), cargo_text);
}

#[test]
fn local_init_and_offline_build_check_work_without_a_registry() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    copy_dir_all(&fixture("sync-kit"), &root.join("kit")).unwrap();
    fs::create_dir(root.join("src")).unwrap();
    fs::write(root.join("src/main.rs"), "fn page() { html! { x-button {} } }").unwrap();
    success(root, &["init", "./kit"]);
    assert_eq!(fs::read_to_string(root.join("sofi.lock")).unwrap(), "version = 1\n\n[pins]\n");
    let check = ["build", "--check", "--offline", "--out-dir", "out"];
    assert_eq!(run(root, &check).status.code(), Some(1));
    assert!(!root.join("out").exists());
    success(root, &["build", "--offline", "--out-dir", "out"]);
    success(root, &check);
    let ui = root.join("out/ui.rs");
    assert!(fs::read_to_string(&ui).unwrap().contains("XButton"));
    fs::write(&ui, "edited").unwrap();
    assert_eq!(run(root, &check).status.code(), Some(1));
    assert_eq!(fs::read_to_string(ui).unwrap(), "edited");
}

#[rstest]
#[case::inline("[pins]\n", "sofi update")]
#[case::backend("[dependencies]\nlit={version='3', backend='maud'}", "sofi.toml")]
#[case::secret("registry='https://user:hide-me@registry.example/'", "SOFI")]
#[case::asset("[dependencies]\nkit = { assets = ['//user:hide-me@site'] }", "SOFI0200")]
#[case::glob("[dependencies]\nkit = { only = ['//user:hide-me@site'] }", "SOFI0200")]
#[case::scheme_relative("registry = '//user:hide-me@site'", "SOFI0255")]
#[case::range("[dependencies]\nkit = 'https://user:hide-me@site'", "SOFI0251")]
#[case::name("[dependencies]\n'https://user:hide-me@site' = '^1'", "SOFI0250")]
#[case::base("[dependencies]\n[build]\nurl-prefix = 'https://user:hide-me@site:bad'", "SOFI0240")]
#[case::scope(
    "[registries.corp]\nurl = 'https://site'\nscopes = ['https://user:hide-me@site']",
    "SOFI0216"
)]
#[case::registry_name(
    "[registries.'https://user:hide-me@site']\nurl = 'https://site'\nscopes = ['bad']",
    "SOFI0216"
)]
#[case::scan("[dependencies]\n[build]\nscan = ['//user:hide-me@site']", "SOFI0210")]
#[case::legacy_vendor("[dependencies]\n[vendor]\ndir = 'public'", "SOFI0200")]
#[case::legacy_output("[dependencies]\nkit = { path = 'kit', output = 'src/ui.rs' }", "SOFI0200")]
#[case::bundle(
    "[dependencies]\nkit = {version='^1', bundle='https://user:hide-me@site'}",
    "SOFI0205"
)]
#[case::bad_toml("registry='hide-me' ???", "sofi.toml")]
#[case::local_path("[dependencies]\nkit = { path = 'https://user:hide-me@site' }", "redacted")]
#[case::cargo("[package.metadata.sofi.dependencies]\nlit='^3'\n", "sofi.toml")]
fn invalid_configuration_is_actionable_and_redacted(#[case] config: &str, #[case] message: &str) {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("sofi.toml");
    fs::write(&path, config).unwrap();
    let output = run(tmp.path(), &["--color", "never", "update"]);
    let text = stderr(&output);
    assert_eq!(output.status.code(), Some(2), "{text}");
    assert!(text.contains(message) && text.contains("error[SOFI"), "{text}");
    assert!(
        !text.contains("hide-me") && !text.contains('\x1b') && !text.contains("docs/diagnostics")
    );
    assert_eq!(fs::read_to_string(path).unwrap(), config);
    assert!(!tmp.path().join("sofi.lock").exists());
}

#[test]
fn invalid_registry_argument_does_not_echo_userinfo_or_query() {
    let tmp = tempfile::tempdir().unwrap();
    for url in ["https://user:hide-me@registry.example", "https://registry.example/?key=hide-me"] {
        let output = run(tmp.path(), &["init", "--registry", url]);
        assert_eq!(output.status.code(), Some(2));
        assert!(!stderr(&output).contains("hide-me"));
    }
}

#[rstest]
#[case(&["add", "registry", "https://user:hide-me@example.com"])]
#[case(&["fetch", "--https://user:hide-me@example.com"])]
#[case(&["fetch", "--https://host/p ?token=hide-me"])]
#[case(&["fetch", "--https://host/kit's page #hide-me"])]
#[case(&["new", "app", "https://user:hide-me@example.com"])]
#[case(&["update", "pins", "--format", "//user:hide-me@example.com"])]
#[case(&["update", "https://user:hide-me@example.com/?key=hide-me"])]
#[case(&["remove", "ci:hide-me@example.com"])]
#[case(&["why", "https://host/?key=hide-me"])]
#[case(&["init", "https://user:hide-me@example.com"])]
#[case(&["add", "https://user:hide-me@example.com"])]
#[case(&["fetch", "--config", "https://user:hide-me@example.com/sofi.toml"])]
#[case(&["fetch", "--config", "https://host/p ?token=hide-me"])]
#[case(&["fetch", "--config", "ci:hide-me @example.com"])]
fn argument_errors_do_not_echo_credentials(#[case] args: &[&str]) {
    let tmp = tempfile::tempdir().unwrap();
    fs::write(tmp.path().join("sofi.toml"), "[dependencies]\n").unwrap();
    let output = run(tmp.path(), args);
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(stdout(&output), "");
    let text = stderr(&output);
    assert!(text.contains("error[SOFI") && !text.contains("hide-me"), "{text}");
}

#[test]
fn registry_syntax_errors_keep_their_code_color_and_help() {
    let tmp = tempfile::tempdir().unwrap();
    let output = run(
        tmp.path(),
        &["add", "lit", "--color=always", "--registry", "https://user:hide-me@example.com"],
    );
    let text = stderr(&output);
    assert_eq!(output.status.code(), Some(2));
    assert!(text.contains("error[SOFI0259]") && text.contains("\x1b["), "{text}");
    assert!(text.contains("SOFI_REGISTRY_TOKEN") && text.contains("Usage: sofi add"), "{text}");
    assert!(!text.contains("hide-me") && !text.contains("example.com"));
}

#[rstest]
#[case("build")]
#[case("fetch")]
fn nested_lock_errors_hide_toml(#[case] command: &str) {
    let tmp = tempfile::tempdir().unwrap();
    fs::write(tmp.path().join("sofi.toml"), "[dependencies]\n").unwrap();
    fs::write(
        tmp.path().join("sofi.lock"),
        "version = 1\n[pins]\nkit = {version='hide-me', integrity='x'}\n",
    )
    .unwrap();
    let output = run(tmp.path(), &[command]);
    assert_eq!(output.status.code(), Some(2));
    assert!(!stderr(&output).contains("hide-me"));
}

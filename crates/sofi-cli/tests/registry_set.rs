use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

use sofi_core::{config::Config, npmrc::Registries};

use crate::support::{stderr, stdout};

fn set(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_sofi"))
        .args(["registry", "set"])
        .args(args)
        .current_dir(dir)
        .env_clear()
        .env("HOME", dir)
        .output()
        .unwrap()
}

fn set_ok(dir: &Path, args: &[&str]) {
    let output = set(dir, args);
    assert!(output.status.success(), "{}", stderr(&output));
}

fn assert_route(config: &Config, package: &str, url: &str, strict_ssl: bool) {
    let registry = config.registries().of(&package.parse().unwrap());
    assert_eq!(registry.url.as_str(), url, "{package}");
    assert_eq!(registry.strict_ssl(), strict_ssl, "{package}");
}

#[test]
fn set_adds_one_scope_then_moves_it_without_changing_its_peer() {
    let project = tempfile::tempdir().unwrap();
    let dir = project.path();
    let config = dir.join("sofi.toml");
    let shared = "https://packages.example/shared";
    let moved = "https://packages.example/moved";
    set_ok(dir, &["@acme", shared, "--no-strict-ssl"]);
    set_ok(dir, &["@acme-icons", "https://packages.example/shared/"]);
    let shared_config = fs::read_to_string(&config).unwrap();
    let before_move = Config::read(&config, &shared_config, Registries::default()).unwrap();
    assert_route(&before_move, "@acme/ui", shared, false);
    assert_route(&before_move, "@acme-icons/icons", shared, false);

    set_ok(dir, &["@acme", moved]);
    let text = fs::read_to_string(&config).unwrap();
    let parsed = Config::read(&config, &text, Registries::default()).unwrap();
    assert_route(&parsed, "@acme/ui", moved, true);
    assert_route(&parsed, "@acme-icons/icons", shared, false);
    assert!(!dir.join(".npmrc").exists());
    set_ok(dir, &["@acme", moved]);
    assert_eq!(fs::read_to_string(config).unwrap(), text);
}

#[test]
fn set_moves_legacy_routes_and_keeps_default_endpoint_tls_in_cargo_metadata() {
    let project = tempfile::tempdir().unwrap();
    let dir = project.path();
    let config = dir.join("Cargo.toml");
    let old = "https://packages.example/team";
    let next = "https://packages.example/next";
    let npmrc = "@acme:registry=https://third.example/\n";
    fs::write(dir.join(".npmrc"), npmrc).unwrap();
    let app = "# app manifest\n[package]\nname = 'app'\nversion = '0.1.0'\n";
    let pins = "[package.metadata.sofi.pins]\n'@acme/ui' = { version = '1.0.0', integrity = 'sha256-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=' } # published archive\n";
    fs::write(
        &config,
        format!(
            "{app}
[package.metadata.sofi]
registry = '{old}'

[package.metadata.sofi.registries.team]
url = '{old}/'
scopes = ['@acme', '@acme-icons']
strict-ssl = false

[package.metadata.sofi.dependencies]
'@acme/ui' = {{ version = '^1', registry = '{old}', output = 'src/ui.rs' }} # keep this

{pins}"
        ),
    )
    .unwrap();
    for (scope, icons_url, icons_strict) in [("@acme", old, false), ("@acme-icons", next, true)] {
        set_ok(dir, &[scope, next, "--config", "Cargo.toml"]);
        let text = fs::read_to_string(&config).unwrap();
        let parsed = Config::read(&config, &text, Registries::default()).unwrap();
        assert_route(&parsed, "@acme/ui", next, true);
        assert_route(&parsed, "@acme-icons/icons", icons_url, icons_strict);
        assert_route(&parsed, "lit", old, false);
        assert!(text.contains(app), "{text}");
        assert!(text.contains(pins), "{text}");
        assert!(text.contains("# keep this"), "{text}");
        let manifest: toml_edit::DocumentMut = text.parse().unwrap();
        let entry = &manifest["package"]["metadata"]["sofi"]["dependencies"]["@acme/ui"];
        assert_eq!(entry["version"].as_str(), Some("^1"));
        assert_eq!(entry["output"].as_str(), Some("src/ui.rs"));
    }
    assert_eq!(fs::read_to_string(dir.join(".npmrc")).unwrap(), npmrc);
    assert!(!dir.join("sofi.toml").exists());
}

#[rstest::rstest]
#[case::bad_scope("acme", "https://new.example")]
#[case::bad_url("@acme", "file:///tmp/registry")]
#[case::swapped("https://user:scope-test-secret@packages.example", "@acme")]
#[case::url_for_scope("https://user:scope-test-secret@packages.example", "https://new.example")]
fn set_rejects_bad_input_without_rewriting(#[case] scope: &str, #[case] url: &str) {
    let project = tempfile::tempdir().unwrap();
    let config = project.path().join("sofi.toml");
    let original = "registry = 'https://mirror.example/'\n";
    fs::write(&config, original).unwrap();
    let output = set(project.path(), &[scope, url]);
    assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
    assert!(!stderr(&output).contains("scope-test-secret"));
    assert!(!stdout(&output).contains("scope-test-secret"));
    assert_eq!(fs::read_to_string(config).unwrap(), original);
}

#[rstest::rstest]
#[case::trailing_comma(",")]
#[case::no_trailing_comma("")]
fn set_keeps_multiline_scope_comments_with_their_entries(#[case] comma: &str) {
    let project = tempfile::tempdir().unwrap();
    let config = project.path().join("sofi.toml");
    let source = "[registries.source]\nurl = 'https://old.example/'\n";
    let target = "[registries.target]\nurl = 'https://new.example/'\n";
    let old_scopes = format!("scopes = [\n  '@two', # keep two\n  '@one'{comma} # old one\n]\n");
    let new_scopes = format!("scopes = [\n  '@three'{comma} # keep three\n]\n");
    fs::write(&config, format!("{source}{old_scopes}{target}{new_scopes}")).unwrap();

    set_ok(project.path(), &["@one", "https://new.example"]);
    let edited = fs::read_to_string(config).unwrap();
    assert!(edited.contains(&format!("scopes = [\n  '@two'{comma} # keep two\n]\n")), "{edited}");
    assert!(
        edited.contains(&format!("scopes = [\n  '@three', # keep three\n  \"@one\"{comma}\n]\n")),
        "{edited}"
    );
}

#[test]
fn set_tls_exception_applies_to_the_destination_endpoint_across_aliases() {
    let project = tempfile::tempdir().unwrap();
    let path = project.path().join("sofi.toml");
    let private = "https://packages.example/private";
    let public = "https://packages.example/private-proxy";
    fs::write(
        &path,
        format!(
            "registry = '{public}'
[registries]
first = {{ url = '{private}', scopes = ['@one'] }}
second = {{ url = '{private}/', scopes = ['@two'] }}
"
        ),
    )
    .unwrap();
    set_ok(project.path(), &["@three", private, "--no-strict-ssl"]);
    let text = fs::read_to_string(&path).unwrap();
    let parsed = Config::read(&path, &text, Registries::default()).unwrap();
    for package in ["@one/a", "@two/b", "@three/c"] {
        assert_route(&parsed, package, private, false);
    }
    assert_route(&parsed, "lit", public, true);
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        path::Path,
        process::{Command, Output},
    };

    use rstest::{fixture, rstest};
    use sofi_core::{config::Config, npmrc::Registries};

    use crate::support::{stderr, stdout};

    #[fixture]
    fn project() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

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

    struct LegacyStep<'a> {
        scope: &'a str,
        next: &'a str,
        old: &'a str,
        icons_url: &'a str,
        icons_strict: bool,
        snapshot: &'a str,
    }

    fn verify_legacy_move(dir: &Path, config: &Path, step: &LegacyStep<'_>) {
        set_ok(dir, &[step.scope, step.next, "--config", "Cargo.toml"]);
        let text = fs::read_to_string(config).unwrap();
        let parsed = Config::read(config, &text, Registries::default()).unwrap();
        assert_route(&parsed, "@acme/ui", step.next, true);
        assert_route(&parsed, "@acme-icons/icons", step.icons_url, step.icons_strict);
        assert_route(&parsed, "lit", step.old, false);
        insta::assert_snapshot!(step.snapshot, text);
    }

    #[rstest]
    fn set_adds_one_scope_then_moves_it_without_changing_its_peer(project: tempfile::TempDir) {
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
        insta::assert_snapshot!("set_adds_and_moves_scope", text);
    }

    #[rstest]
    fn set_moves_legacy_routes_and_keeps_default_endpoint_tls_in_cargo_metadata(
        project: tempfile::TempDir,
    ) {
        let dir = project.path();
        let config = dir.join("Cargo.toml");
        let old = "https://packages.example/team";
        let next = "https://packages.example/next";
        let npmrc = "@acme:registry=https://third.example/\n";
        fs::write(dir.join(".npmrc"), npmrc).unwrap();
        fs::write(
            &config,
            format!(
                "# app manifest
[package]
name = 'app'
version = '0.1.0'

[package.metadata.sofi]
registry = '{old}'

[package.metadata.sofi.registries.team]
url = '{old}/'
scopes = ['@acme', '@acme-icons']
strict-ssl = false

[package.metadata.sofi.dependencies]
'@acme/ui' = {{ version = '^1', registry = '{old}', output = 'src/ui.rs' }} # keep this

[package.metadata.sofi.pins]
'@acme/ui' = {{ version = '1.0.0', integrity = 'sha256-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=' }} # published archive
"
            ),
        )
        .unwrap();
        verify_legacy_move(
            dir,
            &config,
            &LegacyStep {
                scope: "@acme",
                next,
                old,
                icons_url: old,
                icons_strict: false,
                snapshot: "legacy_move_first_scope",
            },
        );
        verify_legacy_move(
            dir,
            &config,
            &LegacyStep {
                scope: "@acme-icons",
                next,
                old,
                icons_url: next,
                icons_strict: true,
                snapshot: "legacy_move_second_scope",
            },
        );
        assert_eq!(fs::read_to_string(dir.join(".npmrc")).unwrap(), npmrc);
        assert!(!dir.join("sofi.toml").exists());
    }

    #[rstest]
    #[case::bad_scope("acme", "https://new.example")]
    #[case::bad_url("@acme", "file:///tmp/registry")]
    #[case::swapped("https://user:scope-test-secret@packages.example", "@acme")]
    #[case::url_for_scope("https://user:scope-test-secret@packages.example", "https://new.example")]
    fn set_rejects_bad_input_without_rewriting(
        project: tempfile::TempDir,
        #[case] scope: &str,
        #[case] url: &str,
    ) {
        let config = project.path().join("sofi.toml");
        let original = "registry = 'https://mirror.example/'\n";
        fs::write(&config, original).unwrap();
        let output = set(project.path(), &[scope, url]);
        assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
        assert!(!stderr(&output).contains("scope-test-secret"));
        assert!(!stdout(&output).contains("scope-test-secret"));
        assert_eq!(fs::read_to_string(config).unwrap(), original);
        drop(project);
    }

    #[rstest]
    #[case::trailing_comma(",", "set_multiline_scope_comments_trailing_comma")]
    #[case::no_trailing_comma("", "set_multiline_scope_comments_no_trailing_comma")]
    fn set_keeps_multiline_scope_comments_with_their_entries(
        project: tempfile::TempDir,
        #[case] comma: &str,
        #[case] snapshot: &str,
    ) {
        let config = project.path().join("sofi.toml");
        let source = "[registries.source]\nurl = 'https://old.example/'\n";
        let target = "[registries.target]\nurl = 'https://new.example/'\n";
        let old_scopes =
            format!("scopes = [\n  '@two', # keep two\n  '@one'{comma} # old one\n]\n");
        let new_scopes = format!("scopes = [\n  '@three'{comma} # keep three\n]\n");
        fs::write(&config, format!("{source}{old_scopes}{target}{new_scopes}")).unwrap();

        set_ok(project.path(), &["@one", "https://new.example"]);
        insta::assert_snapshot!(snapshot, fs::read_to_string(config).unwrap());
        drop(project);
    }

    #[rstest]
    fn set_tls_exception_applies_to_the_destination_endpoint_across_aliases(
        project: tempfile::TempDir,
    ) {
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
        assert_route(&parsed, "@one/a", private, false);
        assert_route(&parsed, "@two/b", private, false);
        assert_route(&parsed, "@three/c", private, false);
        assert_route(&parsed, "lit", public, true);
        insta::assert_snapshot!("set_tls_exception_across_aliases", text);
    }
}

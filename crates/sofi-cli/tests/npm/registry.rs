use std::process::Output;

use crate::support::stdout;

/// The `name@version` of each pin `sofi add` says is new.
fn added_pins(output: &Output) -> Vec<String> {
    stdout(output)
        .lines()
        .filter_map(|line| line.strip_prefix("+ "))
        .filter_map(|line| line.split_once(' '))
        .map(|(name, version)| format!("{name}@{version}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use std::{
        io,
        path::Path,
        process::{Command, Output},
    };

    use rstest::rstest;

    use crate::{
        npm::registry::added_pins,
        support::{MiniRegistry, add, cached_dir, stderr, stdout},
    };

    fn sofi(project: &Path, args: &[&str]) -> io::Result<Output> {
        Command::new(env!("CARGO_BIN_EXE_sofi"))
            .current_dir(project)
            .env_clear()
            .env("HOME", project)
            .args(args)
            .arg("--cache")
            .arg(project.join("cache"))
            .output()
    }

    fn registry_default(project: &Path, url: &str) -> io::Result<Output> {
        Command::new(env!("CARGO_BIN_EXE_sofi"))
            .current_dir(project)
            .env_clear()
            .env("HOME", project)
            .args(["registry", "default", url])
            .output()
    }

    #[test]
    fn registry_default_can_bootstrap_anonymous_pins() {
        let project = tempfile::tempdir().unwrap();
        let path = project.path();
        let registry = MiniRegistry::start(None).unwrap();
        let configured = registry_default(path, &registry.url).unwrap();
        assert!(configured.status.success(), "{}", stderr(&configured));

        let added = sofi(path, &["add", "@acme/ui-kit@1.0.0", "--backend", "maud"]).unwrap();
        assert!(added.status.success(), "{}", stderr(&added));
        assert_eq!(added_pins(&added), ["@acme/icons@1.2.0", "@acme/ui-kit@1.0.0", "lit@3.3.1"]);
        assert!(!path.join(".npmrc").exists());
    }

    #[test]
    fn registry_default_changes_only_the_cargo_metadata_value() {
        let project = tempfile::tempdir().unwrap();
        let path = project.path();
        let config = path.join("Cargo.toml");
        let original = r#"[package]
name = "demo"
version = "0.0.0"

[package.metadata.sofi]
# This URL is for the corporate proxy.
registry = "https://old.example/" # Keep this comment.

[package.metadata.sofi.registries.components]
url = "https://components.example/"
scopes = ["@acme"]
strict-ssl = false

[package.metadata.sofi.dependencies]
"@acme/ui" = "1.0.0"

[package.metadata.sofi.pins]
"@acme/ui" = { version = "1.0.0", integrity = "sha256-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=" }
"#;
        std::fs::write(&config, original).unwrap();
        let output = registry_default(path, "https://mirror.example/").unwrap();
        assert!(output.status.success(), "{}", stderr(&output));
        assert_eq!(
            std::fs::read_to_string(config).unwrap(),
            original.replace("https://old.example/", "https://mirror.example"),
        );
        assert!(!path.join("sofi.toml").exists());
    }

    #[test]
    fn registry_default_refuses_to_replace_a_table() {
        let project = tempfile::tempdir().unwrap();
        let path = project.path();
        let config = path.join("sofi.toml");
        let original = "[registry]\nurl = 'https://old.example/'\n";
        std::fs::write(&config, original).unwrap();
        let output = registry_default(path, "https://mirror.example/").unwrap();
        assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
        assert!(stderr(&output).contains("registry is not a string"), "{}", stderr(&output));
        assert_eq!(std::fs::read_to_string(config).unwrap(), original);
    }

    #[rstest]
    #[case::sofi_toml_default("sofi.toml", "", false)]
    #[case::cargo_toml_scope("Cargo.toml", "package.metadata.sofi.", true)]
    fn toml_routes_both_first_pin_and_fetch(
        #[case] filename: &str,
        #[case] prefix: &str,
        #[case] split_scope: bool,
    ) {
        let project = tempfile::tempdir().unwrap();
        let path = project.path();
        let default = MiniRegistry::start(None).unwrap();
        let scope = MiniRegistry::start(Some("scope-token")).unwrap();
        let npmrc = format!(
            "registry=http://127.0.0.1:1\n@acme:registry=http://127.0.0.1:1\n//{}/:_authToken=scope-token\n",
            scope.host()
        );
        let (header, route) = if split_scope {
            std::fs::write(path.join(".npmrc"), &npmrc).unwrap();
            (
                "[package]\nname = \"demo\"\nversion = \"0.0.0\"\n[package.metadata.sofi]\n",
                format!(", registry = {:?}", scope.url),
            )
        } else {
            ("", String::new())
        };
        std::fs::write(
            path.join(filename),
            format!(
                "{header}registry = {:?}\n[{prefix}dependencies]\n\"@acme/ui-kit\" = {{ version = \"~1.0.0\"{route}, output = \"kit.rs\" }}\n",
                default.url,
            ),
        )
        .unwrap();

        let update = sofi(path, &["update"]).unwrap();
        assert!(update.status.success(), "{}", stderr(&update));
        std::fs::remove_dir_all(path.join("cache")).unwrap();
        let fetch = sofi(path, &["fetch"]).unwrap();
        assert!(fetch.status.success(), "{}", stderr(&fetch));
        for pinned in ["@acme/ui-kit 1.0.0", "@acme/icons 1.2.0", "lit 3.3.1"] {
            assert!(stdout(&fetch).contains(pinned), "{}", stdout(&fetch));
        }
        assert_eq!(std::fs::read_to_string(path.join(".npmrc")).ok(), split_scope.then_some(npmrc));
        assert!(default.authorizations().iter().all(Option::is_none));
        let scoped_requests = scope.authorizations();
        assert_eq!(scoped_requests.is_empty(), !split_scope);
        assert!(scoped_requests.iter().all(|token| token.as_deref() == Some("Bearer scope-token")));
    }

    #[test]
    fn named_registries_route_scopes_only_present_in_transitive_dependencies() {
        let project = tempfile::tempdir().unwrap();
        let path = project.path();
        let default = MiniRegistry::start(None).unwrap();
        let private = MiniRegistry::start(Some("scope-token")).unwrap();
        std::fs::create_dir(path.join("local")).unwrap();
        std::fs::write(
            path.join("local/package.json"),
            r#"{"name":"local","version":"1.0.0","dependencies":{"@acme/ui-kit":"~1.0.0"}}"#,
        )
        .unwrap();
        std::fs::write(
            path.join(".npmrc"),
            format!("//{}/:_authToken=scope-token\n", private.host()),
        )
        .unwrap();
        std::fs::write(
            path.join("Cargo.toml"),
            format!(
                r#"[package]
name = "app"
version = "0.0.0"
[package.metadata.sofi]
registry = {:?}
[package.metadata.sofi.registries.corporate]
url = {:?}
scopes = ["@acme"]
[package.metadata.sofi.dependencies]
local = {{ path = "local" }}
"#,
                default.url, private.url,
            ),
        )
        .unwrap();

        let update = sofi(path, &["update"]).unwrap();
        assert!(update.status.success(), "{}", stderr(&update));
        assert_eq!(added_pins(&update), ["@acme/icons@1.2.0", "@acme/ui-kit@1.0.0", "lit@3.3.1"]);
        assert!(default.authorizations().contains(&None));
        assert!(private.authorizations().contains(&Some("Bearer scope-token".to_owned())));
    }

    #[rstest]
    #[case::two_named(
        "[registries.first]\nurl = 'https://first.example.com/'\nscopes = ['@acme']\n\
         [registries.second]\nurl = 'https://second.example.com/'\nscopes = ['@acme']\n"
    )]
    #[case::named_and_inline(
        "[registries.first]\nurl = 'https://first.example.com/'\nscopes = ['@acme']\n\
         [dependencies]\n'@acme/icons' = { version = '^1', registry = 'https://second.example.com/' }\n"
    )]
    #[case::two_inline(
        "[dependencies]\n\
         \"@acme/ui-kit\" = { version = \"~1.0.0\", registry = \"http://127.0.0.1:1\" }\n\
         \"@acme/icons\" = { version = \"^1\", registry = \"http://127.0.0.1:2\" }\n"
    )]
    fn named_registries_cannot_route_one_scope_differently(#[case] config: &str) {
        let project = tempfile::tempdir().unwrap();
        let path = project.path().join("sofi.toml");
        std::fs::write(&path, config).unwrap();
        let output = sofi(project.path(), &["update"]).unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert!(stderr(&output).contains("conflicting registry URLs for @acme"));
        assert_eq!(std::fs::read_to_string(path).unwrap(), config);
    }

    #[test]
    fn a_range_pins_the_highest_matching_version_and_its_transitive_packages() {
        let registry = MiniRegistry::start(None).unwrap();

        let output = registry.add(&["@acme/ui-kit@~1.0.0"], None).unwrap();

        assert_eq!(output.status.code(), Some(0));
        assert_eq!(added_pins(&output), ["@acme/icons@1.2.0", "@acme/ui-kit@1.0.0", "lit@3.3.1"]);
    }

    #[test]
    fn add_fetches_the_supported_release_even_with_a_legacy_version_alias() {
        let registry = MiniRegistry::start(None).unwrap();
        let added = registry.add(&["lit@3.0.0"], None).unwrap();
        assert!(added.status.success(), "{}", stderr(&added));
        assert_eq!(added_pins(&added), ["lit@3.0.0"]);
        assert!(cached_dir(added.project.path(), "lit").unwrap().join("package.json").is_file());
    }

    #[test]
    fn every_pinned_package_comes_with_its_integrity_and_is_downloaded() {
        let registry = MiniRegistry::start(None).unwrap();

        let added = registry.add(&["@acme/ui-kit@^1"], None).unwrap();

        let config = std::fs::read_to_string(added.project.path().join("sofi.toml")).unwrap();
        assert!(config.contains("lit = { version = \"3.3.1\", integrity = \"sha512-"), "{config}");
        assert_eq!(added_pins(&added).get(1).map(String::as_str), Some("@acme/ui-kit@1.1.0"));
        assert!(cached_dir(added.project.path(), "lit").unwrap().is_dir());
    }

    #[test]
    fn two_libraries_that_need_different_lit_majors_conflict_naming_both() {
        let registry = MiniRegistry::start(None).unwrap();

        let output = registry.add(&["@acme/ui-kit@^1", "@acme/legacy"], None).unwrap();

        assert_eq!(output.status.code(), Some(2));
        assert!(stderr(&output).contains(
            "no version of lit satisfies ^2.0.0 asked by @acme/legacy@1.0.0 and ^3.1.0 asked by @acme/ui-kit@1.1.0"
        ));
    }

    #[test]
    fn a_registry_that_wants_a_token_is_named_when_there_is_none_or_it_is_wrong() {
        let registry = MiniRegistry::start(Some("s3cret")).unwrap();

        let without = registry.add(&["lit"], None).unwrap();
        let wrong = registry.add(&["lit"], Some("nope")).unwrap();
        let right = registry.add(&["lit"], Some("s3cret")).unwrap();

        let refusal = format!("{} returned HTTP 401 for lit", registry.host());
        assert_eq!(without.status.code(), Some(2));
        assert!(stderr(&without).contains(&refusal));
        assert!(stderr(&wrong).contains(&refusal));
        assert!(stderr(&wrong).contains("a token was sent"));
        assert!(stderr(&without).contains("no token was sent"));
        assert_eq!(added_pins(&right), ["lit@3.3.1"]);
    }

    #[rstest]
    #[case::unknown_package("registry={url}\n", "nope@^1", "package nope was not found on {host}")]
    #[case::plain_http_registry(
        "registry=http://npm.acme.dev\n",
        "lit",
        "help: use https, or http only for localhost, 127.0.0.1 or [::1]"
    )]
    #[case::unknown_scoped_package(
        "registry={url}\n",
        "@nope/pkg",
        "help: if @nope is private, add the line @nope:registry=<URL> to .npmrc"
    )]
    fn a_registry_that_cannot_serve_says_what_to_do(
        #[case] npmrc: &str,
        #[case] spec: &str,
        #[case] expected: &str,
    ) {
        let registry = MiniRegistry::start(None).unwrap();
        let npmrc = npmrc.replace("{url}", &registry.url);

        let output = add(&npmrc, "", &[], &[spec]).unwrap();

        assert_eq!(output.status.code(), Some(2));
        assert!(stderr(&output).contains(&expected.replace("{host}", registry.host())));
    }

    #[test]
    fn a_scope_goes_to_its_registry_with_the_token_and_the_rest_to_the_public_one() {
        let public = MiniRegistry::start(None).unwrap();
        let token = "s3cret${LITERAL}";
        let private = MiniRegistry::start(Some(token)).unwrap();
        let npmrc = format!(
            "registry={}\n@acme:registry={}\n//{}/:_authToken=${{ACME_TOKEN}}\n",
            public.url,
            private.url,
            private.host()
        );

        let output = add(&npmrc, "", &[("ACME_TOKEN", token)], &["@acme/ui-kit@^1"]).unwrap();

        assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
        assert_eq!(added_pins(&output), ["@acme/icons@1.2.0", "@acme/ui-kit@1.1.0", "lit@3.3.1"]);
        let bearer = Some(format!("Bearer {token}"));
        let (asked_private, asked_public) = (private.authorizations(), public.authorizations());
        assert!(!asked_private.is_empty() && asked_private.iter().all(|seen| *seen == bearer));
        assert!(!asked_public.is_empty() && asked_public.iter().all(Option::is_none));
    }

    #[rstest]
    #[case::value("registry=${TOKEN}", "not a registry URL")]
    #[case::key("@${TOKEN}:registry=invalid", "not a registry URL")]
    #[case::unclosed("//h/:_authToken=${TOKEN", "unclosed variable")]
    #[case::nul("//h/:_authToken=${A\0B}", "is not set")]
    fn malformed_npmrc_reports_no_secret(#[case] text: &str, #[case] message: &str) {
        let output = add(text, "", &[("TOKEN", "s3cret")], &["lit"]).unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert!(stderr(&output).contains(message), "{}", stderr(&output));
        assert!(!stderr(&output).contains("s3cret"));
    }

    #[test]
    fn a_scope_without_a_token_line_says_which_line_to_add() {
        let private = MiniRegistry::start(Some("s3cret")).unwrap();
        let npmrc = format!("@acme:registry={}\n", private.url);

        let output = add(&npmrc, "", &[], &["@acme/ui-kit"]).unwrap();

        assert_eq!(output.status.code(), Some(2));
        assert_eq!(
            stderr(&output),
            format!(
                "looking up @acme/ui-kit from {url}\n  × cannot ask the registry\n  ╰─▶   × {host} returned HTTP 401 for @acme/ui-kit\n        help: no token was sent; for private packages add //{host}/:_authToken=${{NPM_TOKEN}} to .npmrc\n              Run `sofi explain SOFI0315` for details.\n\n",
                url = private.url,
                host = private.host()
            )
        );
    }

    #[test]
    fn a_token_variable_that_is_not_set_is_named() {
        let public = MiniRegistry::start(None).unwrap();
        let npmrc =
            format!("registry={}\n//{}/:_authToken=${{ACME_TOKEN}}\n", public.url, public.host());

        let output = add(&npmrc, "", &[], &["lit"]).unwrap();

        assert_eq!(output.status.code(), Some(2));
        assert!(stderr(&output).contains("ACME_TOKEN"));
        assert!(
            stderr(&output)
                .contains("  help: set ACME_TOKEN, or remove the .npmrc line that uses it")
        );
        assert_eq!(public.authorizations(), Vec::<Option<String>>::new());
    }

    #[test]
    fn the_project_npmrc_wins_over_home_and_home_fills_in_what_it_lacks() {
        let private = MiniRegistry::start(Some("s3cret")).unwrap();
        let project = format!("registry={}\n", private.url);
        let home =
            format!("registry=http://127.0.0.1:1\n//{}/:_authToken=s3cret\n", private.host());

        let output = add(&project, &home, &[], &["lit"]).unwrap();

        assert_eq!(added_pins(&output), ["lit@3.3.1"]);
    }

    #[test]
    fn a_token_is_never_shown_on_stderr() {
        let registry = MiniRegistry::start(Some("s3cret")).unwrap();

        let wrong = registry.add(&["lit"], Some("hunter2")).unwrap();
        let right = registry.add(&["@acme/ui-kit"], Some("s3cret")).unwrap();

        assert!(!stderr(&wrong).contains("hunter2"), "{}", stderr(&wrong));
        assert!(!stderr(&right).contains("s3cret"), "{}", stderr(&right));
    }

    #[test]
    fn env_registry_token_authenticates_cargo_metadata_registry_without_npmrc() {
        let project = tempfile::tempdir().unwrap();
        let path = project.path();
        let registry = MiniRegistry::start(Some("s3cret")).unwrap();
        std::fs::write(
            path.join("Cargo.toml"),
            format!(
                "[package]\nname = \"app\"\nversion = \"0.0.0\"\n\n[package.metadata.sofi]\nregistry = {:?}\n",
                registry.url,
            ),
        )
        .unwrap();

        let added = Command::new(env!("CARGO_BIN_EXE_sofi"))
            .current_dir(path)
            .env_clear()
            .env("HOME", path)
            .env("SOFI_REGISTRY_TOKEN", "s3cret")
            .args(["add", "lit@3.3.1", "--cache"])
            .arg(path.join("cache"))
            .output()
            .unwrap();
        assert!(added.status.success(), "{}", stderr(&added));
        assert_eq!(added_pins(&added), ["lit@3.3.1"]);

        std::fs::remove_dir_all(path.join("cache")).unwrap();
        let fetched = Command::new(env!("CARGO_BIN_EXE_sofi"))
            .current_dir(path)
            .env_clear()
            .env("HOME", path)
            .env("SOFI_REGISTRY_TOKEN", "s3cret")
            .args(["fetch", "--cache"])
            .arg(path.join("cache"))
            .output()
            .unwrap();
        assert!(fetched.status.success(), "{}", stderr(&fetched));
        assert!(stdout(&fetched).contains("lit 3.3.1"), "{}", stdout(&fetched));
        assert!(!path.join(".npmrc").exists());
        assert!(
            registry.authorizations().iter().all(|auth| auth.as_deref() == Some("Bearer s3cret"))
        );
    }
}

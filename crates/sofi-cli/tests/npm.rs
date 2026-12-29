use std::{fs, path::Path, process::Command};

use rstest::rstest;
use sofi_core::pin::Pins;

use crate::{
    cli::{run, success},
    support::{self, KIT, MiniRegistry, cached_dir, stderr, stdout},
};

fn pins(root: &Path) -> Pins {
    let path = root.join("sofi.lock");
    sofi_core::config::read_lockfile(&path, &fs::read_to_string(&path).unwrap()).unwrap()
}

#[test]
fn bare_add_keeps_the_written_range_and_refuses_to_guess_a_replacement() {
    let registry = MiniRegistry::start(None).unwrap();
    let config = format!("registry = {:?}\n\n[dependencies]\nlit = \"^3\"\n", registry.url);
    let added = support::add(&config, &[], &["lit"]).unwrap();
    assert!(added.status.success(), "{}", stderr(&added));
    let root = added.project.path();
    let path = root.join("sofi.toml");
    assert_eq!(fs::read_to_string(&path).unwrap(), config);
    assert_eq!(success(root, &["update", "--dry-run"]), "up to date\n");
    let before = pins(root);
    let invalid = config.replace("^3", "invalid");
    fs::write(&path, &invalid).unwrap();
    let _prior_requests = registry.request_paths();
    let result = run(root, &["add", "lit"]);
    assert_eq!(result.status.code(), Some(2));
    assert!(stderr(&result).contains("SOFI0251"), "{}", stderr(&result));
    assert_eq!(fs::read_to_string(path).unwrap(), invalid);
    assert_eq!(pins(root), before);
    assert_eq!(registry.request_paths(), Vec::<String>::new());
}

#[test]
fn add_reuses_the_wave_and_why_and_preview_only_request_metadata() {
    let registry = MiniRegistry::start(None).unwrap();
    let added = registry.add(&["@acme/ui-kit@1.0.0"], None).unwrap();
    assert!(added.status.success(), "{}", stderr(&added));
    let root = added.project.path();
    let requests = registry.request_paths();
    assert_eq!(requests.len(), 6, "{requests:?}");
    assert_eq!(pins(root).iter().count(), 3);
    assert!(cached_dir(root, KIT).unwrap().join("package.json").is_file());
    fs::remove_dir_all(root.join("cache")).unwrap();
    let before = fs::read(root.join("sofi.lock")).unwrap();
    let config = fs::read(root.join("sofi.toml")).unwrap();
    let why = success(root, &["why", "@acme/icons"]);
    assert_eq!(why, "@acme/ui-kit > @acme/icons\n");
    let output = run(root, &["update", "--dry-run"]);
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert!(stdout(&output).contains("1.0.0 -> 1.1.0 (beyond range)"));
    let paths = registry.request_paths();
    assert!(!paths.is_empty() && paths.iter().all(|path| !path.contains("tarballs")), "{paths:?}");
    assert!(!root.join("cache").exists());
    assert_eq!(fs::read(root.join("sofi.lock")).unwrap(), before);
    assert_eq!(fs::read(root.join("sofi.toml")).unwrap(), config);
    assert_eq!(success(root, &["--quiet", "fetch", "--config", "sofi.toml"]), "");
    assert!(cached_dir(root, KIT).unwrap().join("package.json").is_file());
    assert_eq!(fs::read(root.join("sofi.lock")).unwrap(), before);
    assert_eq!(fs::read(root.join("sofi.toml")).unwrap(), config);
    assert_eq!(registry.request_paths().len(), 6);
    success(root, &["fetch"]);
    assert_eq!(registry.request_paths(), Vec::<String>::new());
}

#[test]
fn selected_updates_compare_cached_manifests_and_preserve_unrelated_pins() {
    let registry = MiniRegistry::start(None).unwrap();
    let added = registry.add(&["@acme/ui-kit@1.0.0", "@acme/icons@1.0.0"], None).unwrap();
    assert!(added.status.success(), "{}", stderr(&added));
    let root = added.project.path();
    let manifest = cached_dir(root, KIT).unwrap().join("dist/custom-elements.json");
    fs::write(manifest, r#"{"schemaVersion":"1.0.0","modules":[]}"#).unwrap();
    let config = root.join("sofi.toml");
    let text = fs::read_to_string(&config).unwrap().replace("\"1.0.0\"", "\"^1\"");
    fs::write(&config, &text).unwrap();
    let before = pins(root);
    let preview = run(root, &["update", "--dry-run"]);
    assert_eq!(preview.status.code(), Some(1), "{}", stderr(&preview));
    assert!(stdout(&preview).contains("1.0.0 -> 1.1.0 (within range)"), "{}", stdout(&preview));
    assert_eq!(pins(root), before);
    success(root, &["update", "@acme/icons"]);
    assert_eq!(pins(root).get(KIT), before.get(KIT));
    let updated = success(root, &["update", KIT]);
    assert!(updated.contains("~ @acme/ui-kit 1.0.0 -> 1.1.0"), "{updated}");
    assert!(updated.contains("element added"), "{updated}");
    assert_eq!(fs::read_to_string(config).unwrap(), text);
    success(root, &["remove", KIT]);
    assert_eq!(pins(root).iter().count(), 1);
    assert!(pins(root).get("@acme/icons").is_some());
    success(root, &["remove", "@acme/icons"]);
    assert!(pins(root).is_empty());
}

#[test]
fn local_and_registry_roots_can_share_a_transitive_package() {
    let registry = MiniRegistry::start(None).unwrap();
    let added = registry.add(&[KIT], None).unwrap();
    assert!(added.status.success(), "{}", stderr(&added));
    let root = added.project.path();
    fs::create_dir(root.join("local")).unwrap();
    fs::write(root.join("local/package.json"), r#"{"name":"local","dependencies":{"lit":"^3"}}"#)
        .unwrap();
    success(root, &["add", "./local"]);
    let why = success(root, &["why", "lit"]);
    assert_eq!(why, "@acme/ui-kit > lit\nlocal > lit\n");
    success(root, &["remove", KIT]);
    assert_eq!(pins(root).iter().count(), 1);
    assert!(pins(root).get("lit").is_some());
}

#[test]
fn scoped_registry_credentials_are_limited_to_their_host() {
    let default = MiniRegistry::start(None).unwrap();
    let private = MiniRegistry::start(Some("scope-token")).unwrap();
    let config = format!(
        "registry={:?}\n[registries.tools]\nurl={:?}\nscopes=['@acme']\n",
        default.url, private.url
    );
    let added =
        support::add(&config, &[("SOFI_REGISTRIES_TOOLS_TOKEN", "scope-token")], &[KIT]).unwrap();
    assert!(added.status.success(), "{}", stderr(&added));
    assert_eq!(default.authorizations(), vec![None, None]);
    assert_eq!(private.authorizations(), vec![Some("Bearer scope-token".to_owned()); 4]);
    let root = added.project.path();
    for path in ["sofi.toml", "sofi.lock"] {
        assert!(!fs::read_to_string(root.join(path)).unwrap().contains("scope-token"));
    }
}

#[test]
fn registry_denials_hide_tokens_and_leave_project_files_alone() {
    let registry = MiniRegistry::start(Some("correct")).unwrap();
    let added = registry.add(&["lit"], Some("hide-me")).unwrap();
    let error = stderr(&added);
    assert_eq!(added.status.code(), Some(2));
    assert!(
        error.contains(registry.host()) && error.contains("401") && error.contains("help:"),
        "{error}"
    );
    assert!(!error.contains("hide-me"));
    assert!(!added.project.path().join("sofi.lock").exists());
    assert_eq!(
        fs::read_to_string(added.project.path().join("sofi.toml")).unwrap(),
        format!("registry = {:?}\n", registry.url)
    );
}

#[test]
fn config_path_controls_the_location_of_the_lock_and_the_scope_route() {
    let registry = MiniRegistry::start(None).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    fs::create_dir(root.join("settings")).unwrap();
    let path = root.join("settings/project.toml");
    fs::write(&path, "registry = 'https://registry.npmjs.org'\n[dependencies]\n").unwrap();
    success(
        root,
        &["add", "@acme/icons", "--config", "settings/project.toml", "--registry", &registry.url],
    );
    let text = fs::read_to_string(path).unwrap();
    assert!(
        text.contains("registry.npmjs.org")
            && text.contains("[registries.acme]")
            && text.contains("@acme"),
        "{text}"
    );
    assert!(text.contains('^'), "{text}");
    assert!(pins(&root.join("settings")).get("@acme/icons").is_some());
    assert!(!root.join("sofi.lock").exists());
    assert!(!root.join("sofi.toml").exists());
}

#[test]
fn hosted_registry_keeps_its_path_and_basic_auth_for_metadata_and_archives() {
    let prefix = "/api/packages/team/npm";
    let base = sofi_test_common::serve_registry(move |base, path, auth| {
        let endpoint = path.strip_prefix(prefix).unwrap_or("/missing");
        support::answer(endpoint, auth == Some("Basic dXNlcjpwYXNz"), &format!("{base}{prefix}"))
    })
    .unwrap();
    let config = format!("[registries.team-ui]\nurl = '{base}{prefix}/'\nscopes = ['@acme']\n");
    let added =
        support::add(&config, &[("SOFI_REGISTRIES_TEAM_UI_AUTH", "user:pass")], &["@acme/icons"])
            .unwrap();
    assert!(added.status.success(), "{}", stderr(&added));
    let root = added.project.path();
    assert!(cached_dir(root, "@acme/icons").unwrap().join("package.json").is_file());
    assert!(!fs::read_to_string(root.join("sofi.toml")).unwrap().contains("pass"));
}

#[test]
fn changed_digest_requires_consent_and_fetch_verifies_the_original_pin() {
    let registry = MiniRegistry::start(None).unwrap();
    let added = registry.add(&["lit@3.3.1"], None).unwrap();
    assert!(added.status.success(), "{}", stderr(&added));
    let root = added.project.path();
    let lock = root.join("sofi.lock");
    let correct = fs::read_to_string(&lock).unwrap();
    let original = correct.replace(
        &support::tarball_integrity("lit/lit-3.3.1.tgz").unwrap(),
        &support::tarball_integrity("lit/lit-2.8.0.tgz").unwrap(),
    );
    fs::write(&lock, &original).unwrap();
    fs::remove_dir_all(root.join("cache")).unwrap();
    let _prior_requests = registry.request_paths();
    let preview = run(root, &["update", "--dry-run"]);
    assert_eq!(preview.status.code(), Some(1));
    assert!(stdout(&preview).contains("tarball changed"));
    let denied = run(root, &["update"]);
    assert_eq!(denied.status.code(), Some(2));
    assert!(
        stderr(&denied).contains("SOFI0323") && stderr(&denied).contains("--accept-tarball-change")
    );
    assert!(registry.request_paths().iter().all(|path| path == "/lit"));
    let fetch = run(root, &["fetch"]);
    assert_eq!(fetch.status.code(), Some(2));
    assert!(stderr(&fetch).contains("SOFI0319"), "{}", stderr(&fetch));
    assert!(!cached_dir(root, "lit").unwrap().exists());
    assert_eq!(fs::read_to_string(&lock).unwrap(), original);
    let report = success(root, &["add", "lit", "--accept-tarball-change"]);
    assert!(report.contains("lit@3.3.1 tarball changed"));
    assert_eq!(fs::read_to_string(lock).unwrap(), correct);
    assert!(cached_dir(root, "lit").unwrap().join("package.json").is_file());
}

#[rstest]
#[case("sofi.toml", "# concurrent edit\n", None)]
#[case("sofi.lock", "[dependencies]\n", Some("# concurrent edit\n"))]
fn an_edit_during_resolution_prevents_publishing_either_file(
    #[case] changed: &str,
    #[case] config: &str,
    #[case] lock: Option<&str>,
) {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    fs::write(root.join("sofi.toml"), "[dependencies]\n").unwrap();
    let target = root.join(changed);
    let base = sofi_test_common::serve_registry(move |base, path, _| {
        fs::write(&target, "# concurrent edit\n").unwrap();
        support::answer(path, true, base)
    })
    .unwrap();
    let output = run(root, &["add", "lit", "--registry", &base]);
    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains("SOFI0102"), "{}", stderr(&output));
    assert_eq!(fs::read_to_string(root.join("sofi.toml")).unwrap(), config);
    assert_eq!(fs::read_to_string(root.join("sofi.lock")).ok().as_deref(), lock);
    assert!(!root.join(".sofi-edit.lock").exists());
}

#[test]
fn why_keeps_local_roots_in_declaration_order_and_ignores_optional_peers() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let registry = MiniRegistry::start(None).unwrap();
    let config = format!(
        "registry = {:?}\n[dependencies]\nz = {{path='z'}}\nlit = '^3'\na = {{path='a'}}\n",
        registry.url
    );
    fs::write(root.join("sofi.toml"), config).unwrap();
    fs::create_dir(root.join("z")).unwrap();
    fs::create_dir(root.join("a")).unwrap();
    fs::write(root.join("z/package.json"), r#"{"peerDependencies":{"lit":"^3","absent":"^1"},"peerDependenciesMeta":{"absent":{"optional":true}}}"#).unwrap();
    fs::write(root.join("a/package.json"), r#"{"dependencies":{"@acme/ui-kit":"^1"}}"#).unwrap();
    assert_eq!(success(root, &["why", "lit"]), "lit\nz > lit\na > @acme/ui-kit > lit\n");
    assert!(registry.request_paths().iter().all(|path| !path.contains("tarballs")));
    assert!(!root.join("sofi.lock").exists());
}

#[test]
fn offline_build_check_does_not_fetch_missing_pins_or_write_outputs() {
    let registry = MiniRegistry::start(None).unwrap();
    let added = registry.add(&["lit"], None).unwrap();
    assert!(added.status.success(), "{}", stderr(&added));
    let root = added.project.path();
    fs::remove_dir_all(root.join("cache")).unwrap();
    let _prior_requests = registry.request_paths();
    let output = run(root, &["build", "--check", "--offline"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains("SOFI0109"), "{}", stderr(&output));
    assert_eq!(registry.request_paths(), Vec::<String>::new());
    assert!(!root.join("sofi-out").exists());
    assert!(!root.join("cache").exists());
}

#[rstest]
#[case("CARGO_NET_OFFLINE", "true")]
#[case("SOFI_OFFLINE", "1")]
fn offline_fetch_only_accepts_a_warm_cache(#[case] key: &str, #[case] value: &str) {
    let registry = MiniRegistry::start(None).unwrap();
    let added = registry.add(&["lit"], None).unwrap();
    assert!(added.status.success(), "{}", stderr(&added));
    let root = added.project.path();
    let _prior_requests = registry.request_paths();
    let mut fetch = Command::new(env!("CARGO_BIN_EXE_sofi"));
    fetch
        .args(["--quiet", "fetch", "--config", "sofi.toml"])
        .current_dir(root)
        .env_clear()
        .env("XDG_CACHE_HOME", root.join("cache"))
        .env(key, value);
    let warm = fetch.output().unwrap();
    assert!(warm.status.success(), "{}", stderr(&warm));
    assert_eq!(stdout(&warm), "");
    fs::remove_dir_all(root.join("cache")).unwrap();
    let cold = fetch.output().unwrap();
    assert_eq!(cold.status.code(), Some(2));
    assert!(stderr(&cold).contains("SOFI0109"), "{}", stderr(&cold));
    assert_eq!(registry.request_paths(), Vec::<String>::new());
    assert!(!root.join("cache").exists());
}

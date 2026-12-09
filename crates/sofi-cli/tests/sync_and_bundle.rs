use std::{
    path::{Path, PathBuf},
    process::{Command, Output},
};

use sofi_core::integrity::Integrity;

use crate::support::{TestResult, stderr, stdout};

fn sofi_in(dir: &Path, args: &[&str]) -> TestResult<Output> {
    Ok(Command::new(env!("CARGO_BIN_EXE_sofi")).args(args).current_dir(dir).output()?)
}

fn write_test_kit(root: &Path, tag_suffix: &str, with_lit_dep: bool) -> TestResult {
    let dist = root.join("dist");
    std::fs::create_dir_all(&dist)?;
    let deps = if with_lit_dep { r#"{"lit":"3.3.1"}"# } else { "{}" };
    std::fs::write(
        root.join("package.json"),
        format!(
            r#"{{
                "name": "@acme/kit",
                "version": "1.0.0",
                "customElements": "dist/custom-elements.json",
                "exports": {{ "./dist/*.js": "./dist/*.js" }},
                "dependencies": {deps}
            }}"#
        ),
    )?;
    std::fs::write(
        dist.join("custom-elements.json"),
        r#"{
            "schemaVersion": "1.0.0",
            "modules": [
                {
                    "path": "dist/button.js",
                    "declarations": [{
                        "name": "XButton",
                        "customElement": true,
                        "tagName": "x-button",
                        "dependencies": ["x-spinner"]
                    }]
                },
                {
                    "path": "dist/spinner.js",
                    "declarations": [{
                        "name": "XSpinner",
                        "customElement": true,
                        "tagName": "x-spinner"
                    }]
                },
                {
                    "path": "dist/card.js",
                    "declarations": [{
                        "name": "XCard",
                        "customElement": true,
                        "tagName": "x-card"
                    }]
                },
                {
                    "path": "dist/unused.js",
                    "declarations": [{
                        "name": "XUnused",
                        "customElement": true,
                        "tagName": "x-unused"
                    }]
                }
            ]
        }"#,
    )?;
    std::fs::write(dist.join("button.js"), button_js(tag_suffix, with_lit_dep))?;
    std::fs::write(
        dist.join("spinner.js"),
        "import './shared.js';\nexport class XSpinner {}\ncustomElements.define('x-spinner', XSpinner);\n",
    )?;
    std::fs::write(
        dist.join("card.js"),
        "export class XCard {}\ncustomElements.define('x-card', XCard);\n",
    )?;
    std::fs::write(dist.join("shared.js"), "export const SHARED_TOKEN = 'shared';\n")?;
    std::fs::write(dist.join("unused.js"), "import './unused_dep.js';\nexport class XUnused {}\n")?;
    std::fs::write(dist.join("unused_dep.js"), "export const NEVER_REACHED = 'nope';\n")?;
    std::fs::write(dist.join("theme.css"), ":root { --x-color: red; }\n")?;
    Ok(())
}

fn button_js(tag_suffix: &str, with_lit_dep: bool) -> String {
    if with_lit_dep {
        format!(
            "import {{ html }} from 'lit';\n\
             import './shared.js';\n\
             export class XButton {{ render() {{ return html('x-button-{tag_suffix}'); }} }}\n\
             customElements.define('x-button', XButton);\n"
        )
    } else {
        format!(
            "import './shared.js';\n\
             export class XButton {{ render() {{ return 'x-button-{tag_suffix}'; }} }}\n\
             customElements.define('x-button', XButton);\n"
        )
    }
}

fn setup_cached_lit(project: &Path) -> TestResult<String> {
    let integrity = crate::support::tarball_integrity("lit/lit-3.3.1.tgz")?.parse::<Integrity>()?;
    let pkg = project.join("cache/npm").join(integrity.cache_path());
    std::fs::create_dir_all(&pkg)?;
    std::fs::write(
        pkg.join("package.json"),
        r#"{"name":"lit","version":"3.3.1","exports":{".":"./index.js"}}"#,
    )?;
    std::fs::write(pkg.join("index.js"), "export function html(s) { return s; }\n")?;
    Ok(integrity.to_string())
}

fn find_bundle_file(vendor_dir: &Path) -> Option<PathBuf> {
    std::fs::read_dir(vendor_dir)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .find(|path| is_bundle_path(path))
}

fn is_bundle_path(path: &Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .and_then(|n| n.strip_prefix("bundle."))
        .and_then(|s| s.strip_suffix(".js"))
        .is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn init_vendor_writes_vendor_config_and_vendor_reads_default_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let kit = dir.join("kit");
        write_test_kit(&kit, "init", false).unwrap();
        let cache = dir.join("cache");

        // Without [vendor] and without <DIR>, `sofi vendor` fails with helpful diagnostic.
        std::fs::write(
            dir.join("sofi.toml"),
            "[dependencies]\n\"@acme/kit\" = { path = \"kit\" }\n[pins]\n",
        )
        .unwrap();
        let missing_dir = sofi_in(dir, &["vendor", "--cache", cache.to_str().unwrap()]).unwrap();
        assert_eq!(missing_dir.status.code(), Some(2));
        assert!(
            stderr(&missing_dir).contains("no vendor directory given"),
            "{}",
            stderr(&missing_dir)
        );
        assert!(stderr(&missing_dir).contains("set [vendor] dir ="), "{}", stderr(&missing_dir));

        // `sofi init --vendor public/vendor` writes `[vendor]` table and `sofi vendor` reads it.
        std::fs::remove_file(dir.join("sofi.toml")).unwrap();
        let init = sofi_in(
            dir,
            &["init", "./kit", "--vendor", "public/vendor", "--cache", cache.to_str().unwrap()],
        )
        .unwrap();
        assert!(init.status.success(), "{}", stderr(&init));
        let config = std::fs::read_to_string(dir.join("sofi.toml")).unwrap();
        assert!(config.contains("[vendor]"), "{config}");
        assert!(config.contains("dir = \"public/vendor\""), "{config}");

        let vendor = sofi_in(dir, &["vendor", "--cache", cache.to_str().unwrap()]).unwrap();
        assert!(vendor.status.success(), "{}", stderr(&vendor));
        assert!(dir.join("public/vendor/@acme/kit@1.0.0/dist/button.js").is_file());
        assert!(dir.join("public/vendor/@acme/kit@1.0.0/dist/unused.js").is_file());
    }

    #[test]
    fn used_prunes_unused_components_and_js_and_handles_zero_matches() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let kit = dir.join("kit");
        write_test_kit(&kit, "used", true).unwrap();
        let lit_integrity = setup_cached_lit(dir).unwrap();
        let cache = dir.join("cache");

        std::fs::write(
            dir.join("sofi.toml"),
            format!(
                "[vendor]\n\
                 dir = \"public/vendor\"\n\
                 \n\
                 [dependencies]\n\
                 \"@acme/kit\" = {{ path = \"kit\", output = \"src/ui.rs\", assets = [\"dist/theme.css\"] }}\n\
                 \n\
                 [pins]\n\
                 lit = {{ version = \"3.3.1\", integrity = \"{lit_integrity}\" }}\n"
            ),
        )
        .unwrap();
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::create_dir_all(dir.join("templates")).unwrap();
        std::fs::write(
            dir.join("src/main.rs"),
            "// XUnused and <x-unused> in comments are ignored\n\
             use ui::XButton;\n\
             fn view() { let _ = html! { x-card { \"hi\" } }; }\n",
        )
        .unwrap();

        let gen_out = sofi_in(dir, &["gen", "--used", "--cache", cache.to_str().unwrap()]).unwrap();
        assert!(gen_out.status.success(), "{}", stderr(&gen_out));
        let ui = std::fs::read_to_string(dir.join("src/ui.rs")).unwrap();
        assert!(ui.contains("pub struct XButton"), "{ui}");
        assert!(ui.contains("pub struct XSpinner"), "transitive dep should remain: {ui}");
        assert!(ui.contains("pub struct XCard"), "{ui}");
        assert!(!ui.contains("XUnused"), "unused component should be pruned: {ui}");

        let vendor_out =
            sofi_in(dir, &["vendor", "--used", "--cache", cache.to_str().unwrap()]).unwrap();
        assert!(vendor_out.status.success(), "{}", stderr(&vendor_out));
        assert!(dir.join("public/vendor/@acme/kit@1.0.0/dist/button.js").is_file());
        assert!(dir.join("public/vendor/@acme/kit@1.0.0/dist/spinner.js").is_file());
        assert!(dir.join("public/vendor/@acme/kit@1.0.0/dist/card.js").is_file());
        assert!(dir.join("public/vendor/@acme/kit@1.0.0/dist/shared.js").is_file());
        assert!(dir.join("public/vendor/@acme/kit@1.0.0/dist/theme.css").is_file());
        assert!(dir.join("public/vendor/lit@3.3.1/index.js").is_file());
        assert!(!dir.join("public/vendor/@acme/kit@1.0.0/dist/unused.js").exists());
        assert!(!dir.join("public/vendor/@acme/kit@1.0.0/dist/unused_dep.js").exists());

        // Zero used components emits a valid empty Rust module without NothingSelected.
        std::fs::write(dir.join("src/main.rs"), "fn empty() {}\n").unwrap();
        let zero_out =
            sofi_in(dir, &["gen", "--used", "--cache", cache.to_str().unwrap()]).unwrap();
        assert!(zero_out.status.success(), "{}", stderr(&zero_out));
        let zero_ui = std::fs::read_to_string(dir.join("src/ui.rs")).unwrap();
        assert!(!zero_ui.contains("pub struct XButton"), "{zero_ui}");
        assert!(zero_ui.contains("pub enum Tag"), "{zero_ui}");
    }

    #[test]
    fn sync_bundle_produces_hashed_minified_bundle_rewrites_import_map_and_checks_drift() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let kit = dir.join("kit");
        write_test_kit(&kit, "v1", true).unwrap();
        let lit_integrity = setup_cached_lit(dir).unwrap();
        let cache = dir.join("cache");

        std::fs::write(
            dir.join("sofi.toml"),
            format!(
                "[vendor]\n\
                 dir = \"public/vendor\"\n\
                 url-prefix = \"/assets/vendor\"\n\
                 \n\
                 [dependencies]\n\
                 \"@acme/kit\" = {{ path = \"kit\", output = \"src/ui.rs\", assets = [\"dist/theme.css\"] }}\n\
                 \n\
                 [pins]\n\
                 lit = {{ version = \"3.3.1\", integrity = \"{lit_integrity}\" }}\n"
            ),
        )
        .unwrap();
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/app.rs"), "use ui::XButton;\n").unwrap();

        let sync =
            sofi_in(dir, &["sync", "--used", "--bundle", "--cache", cache.to_str().unwrap()])
                .unwrap();
        assert!(sync.status.success(), "{}\n{}", stdout(&sync), stderr(&sync));

        let bundle_path = find_bundle_file(&dir.join("public/vendor")).expect("bundle.<hash>.js");
        let bundle_name = bundle_path.file_name().unwrap().to_str().unwrap().to_owned();
        let bundle_js = std::fs::read_to_string(&bundle_path).unwrap();
        assert!(bundle_js.contains("x-button-v1"), "{bundle_js}");
        assert!(bundle_js.contains("x-spinner"), "{bundle_js}");
        assert!(!bundle_js.contains("NEVER_REACHED"), "{bundle_js}");
        assert!(dir.join("public/vendor/@acme/kit@1.0.0/dist/theme.css").is_file());

        let ui = std::fs::read_to_string(dir.join("src/ui.rs")).unwrap();
        let expected_url = format!("/assets/vendor/{bundle_name}");
        assert!(ui.contains(&expected_url), "expected bundle URL in IMPORT_MAP: {ui}");
        assert!(ui.contains("preload_tags"), "{ui}");

        // Clean check exits 0.
        let clean = sofi_in(
            dir,
            &["sync", "--used", "--bundle", "--check", "--cache", cache.to_str().unwrap()],
        )
        .unwrap();
        assert_eq!(clean.status.code(), Some(0), "{}", stderr(&clean));

        // Corrupting generated Rust (preserving sofi header) causes `--check` to exit 1.
        std::fs::write(dir.join("src/ui.rs"), "// Generated by sofi\n// drifted\n").unwrap();
        let drifted = sofi_in(
            dir,
            &["sync", "--used", "--bundle", "--check", "--cache", cache.to_str().unwrap()],
        )
        .unwrap();
        assert_eq!(drifted.status.code(), Some(1), "{}", stderr(&drifted));

        // Deleting the bundle file also causes `--check` to exit 1.
        std::fs::remove_file(&bundle_path).unwrap();
        let missing_bundle = sofi_in(
            dir,
            &["sync", "--used", "--bundle", "--check", "--cache", cache.to_str().unwrap()],
        )
        .unwrap();
        assert_eq!(missing_bundle.status.code(), Some(1), "{}", stderr(&missing_bundle));

        // Re-syncing after JS edits produces a new hashed bundle and removes the stale one.
        write_test_kit(&kit, "v2", true).unwrap();
        let resync =
            sofi_in(dir, &["sync", "--used", "--bundle", "--cache", cache.to_str().unwrap()])
                .unwrap();
        assert!(resync.status.success(), "{}", stderr(&resync));
        let new_bundle = find_bundle_file(&dir.join("public/vendor")).expect("new bundle");
        assert_ne!(new_bundle, bundle_path);
        assert!(!bundle_path.exists(), "stale bundle should be removed");
    }

    #[test]
    fn sync_expands_directory_assets_and_rejects_bad_library_version_and_aborts_on_error() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let kit = dir.join("kit");
        write_test_kit(&kit, "dir-assets", false).unwrap();
        std::fs::create_dir_all(kit.join("dist/icons")).unwrap();
        std::fs::write(kit.join("dist/icons/star.svg"), "<svg/>").unwrap();
        let helper = dir.join("helper");
        std::fs::create_dir_all(helper.join("dist")).unwrap();
        std::fs::write(
            helper.join("package.json"),
            r#"{"name":"@acme/helper","version":"1.0.0","customElements":"dist/cem.json","exports":{"./dist/*.js":"./dist/*.js"}}"#,
        )
        .unwrap();
        std::fs::write(
            helper.join("dist/cem.json"),
            r#"{"schemaVersion":"1.0.0","modules":[{"path":"dist/h.js","declarations":[{"name":"XHelper","customElement":true,"tagName":"x-helper"}]}]}"#,
        )
        .unwrap();
        std::fs::write(helper.join("dist/h.js"), "export const HELPER_LOADED = 1;\n").unwrap();
        let cache = dir.join("cache");

        // Directory assets are expanded when bundling (`sync --bundle`), and vendor-only customElements packages are included.
        std::fs::write(
            dir.join("sofi.toml"),
            "[vendor]\n\
             dir = \"public/vendor\"\n\
             \n\
             [dependencies]\n\
             \"@acme/kit\" = { path = \"kit\", output = \"src/ui.rs\", assets = [\"dist/icons\"] }\n\
             \"@acme/helper\" = { path = \"helper\" }\n",
        )
        .unwrap();
        std::fs::create_dir_all(dir.join("src")).unwrap();
        let sync = sofi_in(dir, &["sync", "--bundle", "--cache", cache.to_str().unwrap()]).unwrap();
        assert!(sync.status.success(), "{}\n{}", stdout(&sync), stderr(&sync));
        assert!(dir.join("public/vendor/@acme/kit@1.0.0/dist/icons/star.svg").is_file());
        let bundle_path = find_bundle_file(&dir.join("public/vendor")).expect("bundle.<hash>.js");
        let bundle_js = std::fs::read_to_string(bundle_path).unwrap();
        assert!(bundle_js.contains("HELPER_LOADED"), "{bundle_js}");

        // Invalid `version` in a library `package.json` (path traversal attempt) is rejected cleanly.
        let fresh = tempfile::tempdir().unwrap();
        let bad = fresh.path();
        let evil = bad.join("evil");
        std::fs::create_dir_all(&evil).unwrap();
        std::fs::write(
            evil.join("package.json"),
            r#"{"name":"evil","version":"../../escaped","customElements":"cem.json"}"#,
        )
        .unwrap();
        std::fs::write(evil.join("cem.json"), r#"{"modules":[]}"#).unwrap();
        std::fs::write(
            bad.join("sofi.toml"),
            "[vendor]\ndir = \"vendor\"\n[dependencies]\nevil = { path = \"evil\", output = \"src/evil.rs\" }\n",
        )
        .unwrap();
        let bad_sync = sofi_in(bad, &["sync", "--bundle"]).unwrap();
        assert_eq!(bad_sync.status.code(), Some(2));
        assert!(stderr(&bad_sync).contains("package.json"), "{}", stderr(&bad_sync));
        assert!(!bad.join("vendor").exists());

        // Missing asset path fails explicitly before writing outputs.
        std::fs::write(
            bad.join("evil/package.json"),
            r#"{"name":"evil","version":"1.0.0","customElements":"cem.json","exports":{"./el.js":"./el.js"}}"#,
        )
        .unwrap();
        std::fs::write(
            bad.join("evil/cem.json"),
            r#"{"modules":[{"path":"el.js","declarations":[{"name":"Evil","customElement":true,"tagName":"e-evil"}]}]}"#,
        )
        .unwrap();
        std::fs::write(bad.join("evil/el.js"), "export class Evil {}\n").unwrap();
        std::fs::write(
            bad.join("sofi.toml"),
            "[vendor]\ndir = \"vendor\"\n[dependencies]\nevil = { path = \"evil\", output = \"src/evil.rs\", assets = [\"dist/no-such-asset\"] }\n",
        )
        .unwrap();
        let no_asset = sofi_in(bad, &["sync", "--bundle"]).unwrap();
        assert_eq!(no_asset.status.code(), Some(2));
        assert!(stderr(&no_asset).contains("lists the asset"), "{}", stderr(&no_asset));
        assert!(!bad.join("vendor").exists());

        // When vendor succeeds (produces bundle effects) but codegen fails (`missing.css`),
        // `sync_report` discards vendor effects so no partial bundle directory is created.
        std::fs::write(
            bad.join("sofi.toml"),
            "[vendor]\ndir = \"vendor\"\n[dependencies]\nevil = { path = \"evil\", output = \"src/evil.rs\", tokens = [\"missing.css\"] }\n",
        )
        .unwrap();
        let failed_sync = sofi_in(bad, &["sync", "--bundle"]).unwrap();
        assert_eq!(failed_sync.status.code(), Some(2));
        assert!(!bad.join("vendor").exists(), "failed gen should leave no vendor directory");
    }
}

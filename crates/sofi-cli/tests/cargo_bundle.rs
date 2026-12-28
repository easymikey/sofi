//! The same library entrypoint a build script calls, with isolated project, cache and outputs.
#[cfg(test)]
mod tests {
    use std::{
        collections::BTreeSet,
        fs,
        path::{Path, PathBuf},
    };

    use rstest::{fixture, rstest};
    use sofi::{
        Cache,
        build::{BuildError, OutputMode, sync_bundle},
    };
    use sofi_test_common::fixture::{read_text, rename, write};

    use crate::sync_and_bundle::{copy_dir_all, find_bundle_file, fixture};

    fn sync_plain(root: &Path, out: &Path) -> Result<BTreeSet<PathBuf>, BuildError> {
        let mut directives = Vec::new();
        sync_bundle(root, out, OutputMode::Plain, Some(&mut directives))?;
        Ok(String::from_utf8(directives)
            .unwrap()
            .lines()
            .filter_map(|line| line.strip_prefix("cargo:rerun-if-changed="))
            .map(PathBuf::from)
            .collect())
    }

    #[fixture]
    fn project() -> tempfile::TempDir {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        copy_dir_all(&fixture("sync-kit"), &root.join("kit")).unwrap();
        fs::create_dir(root.join("src")).unwrap();
        fs::write(
            root.join("Cargo.toml"),
            "[package.metadata.sofi.build]\nmodule='bindings.rs'\n[package.metadata.sofi.dependencies]\n'@acme/kit'={path='kit', output='src/ui.rs', backend='maud', strip-prefix='x-', assets=['dist/theme.css']}\n",
        )
        .unwrap();
        fs::write(root.join("src/fragment.rs"), "fn fragment() { Button::new(); }").unwrap();
        tmp
    }

    #[fixture]
    fn warm(project: tempfile::TempDir) -> (tempfile::TempDir, String) {
        let root = project.path();
        let integrity = crate::sync_and_bundle::setup_cached_lit(root).unwrap();
        rename(root.join("cache"), root.join("sofi")).unwrap();
        fs::write(
            root.join("kit/dist/shared.js"),
            "import { html } from 'lit'; console.log(html('cached'));",
        )
        .unwrap();
        let path = root.join("Cargo.toml");
        let config = fs::read_to_string(&path).unwrap();
        fs::write(
            path,
            format!(
                "{config}\nlit='^3'\n[package.metadata.sofi.pins]\nlit={{version='3.3.1', integrity={integrity:?}}}\n"
            ),
        )
        .unwrap();
        let status = run_sofi_build(root);
        assert!(status.status.success(), "{}", crate::support::stderr(&status));
        (project, integrity)
    }

    fn run_sofi_build(root: &Path) -> std::process::Output {
        std::process::Command::new(env!("CARGO_BIN_EXE_sofi"))
            .args(["build", "--workspace"])
            .arg(root)
            .arg("--out-dir")
            .arg(root.join("out"))
            .env("XDG_CACHE_HOME", root)
            .env("SOFI_OFFLINE", "1")
            .env_remove("HOME")
            .env_remove("LOCALAPPDATA")
            .output()
            .unwrap()
    }

    fn tag_enum_variants(source: &str) -> Vec<&str> {
        let (_, after) = source.split_once("pub enum Tag {").expect("pub enum Tag in ui.rs");
        let (body, _) = after.split_once('}').expect("closing brace for enum Tag");
        body.lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with("///") && !line.starts_with('#'))
            .flat_map(|line| line.split(','))
            .map(str::trim)
            .filter(|variant| !variant.is_empty())
            .collect()
    }

    #[rstest]
    #[case::variant("Tag::XCardPanel2")]
    #[case::builder("CardPanel::new()")]
    fn numbered_variant_survives_usage_selection(project: tempfile::TempDir, #[case] source: &str) {
        let root = project.path();
        fs::write(
            root.join("Cargo.toml"),
            "[package.metadata.sofi.build]\nmodule='bindings.rs'\n\
             [package.metadata.sofi.dependencies]\n\
             '@acme/kit'={path='kit', output='src/ui.rs', backend='maud', strip-prefix='x-', \
             rename=['x-*=ui-*'], except=['x-icon']}\n\
             [package.metadata.sofi.vendor]\ndir='public'\n",
        )
        .unwrap();
        let dist = root.join("kit/dist");
        fs::write(
            dist.join("custom-elements.json"),
            r#"{"modules":[
                {"path":"dist/other.js","declarations":[
                    {"name":"Other","customElement":true,"tagName":"x_card-panel"}]},
                {"path":"dist/panel.js","declarations":[
                    {"name":"Panel","customElement":true,"tagName":"x-card-panel","dependencies":["x-icon"]}]},
                {"path":"dist/icon.js","declarations":[
                    {"name":"Icon","customElement":true,"tagName":"x-icon"}]}
            ]}"#,
        )
        .unwrap();
        ["panel", "icon", "other"]
            .into_iter()
            .try_for_each(|name| {
                fs::write(dist.join(format!("{name}.js")), format!("console.log('load-{name}');"))
            })
            .unwrap();
        let out = root.join("out");
        fs::write(root.join("src/fragment.rs"), source).unwrap();
        drop(sync_plain(root, &out).unwrap());
        let bundle = |dir: &Path| fs::read_to_string(find_bundle_file(dir).unwrap()).unwrap();
        let cargo = bundle(&out.join("sofi-assets"));
        assert!(cargo.contains("load-panel") && cargo.contains("load-icon"), "{cargo}");
        assert!(!cargo.contains("load-other"));
        let result = std::process::Command::new(env!("CARGO_BIN_EXE_sofi"))
            .args(["sync", "--used", "--bundle", "--offline", "--cache", "cache"])
            .current_dir(root)
            .output()
            .unwrap();
        assert!(result.status.success(), "{}", crate::support::stderr(&result));
        let cli = bundle(&root.join("public"));
        assert!(cli.contains("load-panel") && cli.contains("load-icon"), "{cli}");
        assert!(!cli.contains("load-other"));
        let ui = read_text(root.join("src/ui.rs")).unwrap();
        let variants = tag_enum_variants(&ui);
        assert!(variants.contains(&"XCardPanel2"), "{variants:?}\n{ui}");
        drop(project);
    }

    fn repair(root: &Path, out: &Path, path: &Path) {
        let original = fs::read(path).unwrap();
        fs::remove_file(path).unwrap();
        drop(sync_plain(root, out).unwrap());
        assert_eq!(fs::read(path).unwrap(), original);
    }

    #[rstest]
    fn warm_build_invalidates_mutable_inputs_and_repairs_each_missing_output(
        project: tempfile::TempDir,
    ) {
        let root = project.path();
        let out = root.join("out");
        // Cargo metadata takes precedence even if an old standalone config remains.
        fs::write(root.join("sofi.toml"), "invalid").unwrap();
        let overlaps = sync_plain(root, &root.join("src/target")).unwrap_err();
        assert!(overlaps.to_string().contains("overlaps OUT_DIR"));
        let assets = out.join("sofi-assets");
        let watches = sync_plain(root, &out).unwrap();
        let canonical = fs::canonicalize(root).unwrap();
        assert!(
            ["src", "Cargo.toml", "sofi.toml"]
                .iter()
                .all(|path| watches.contains(&canonical.join(path)))
                && watches.contains(&canonical)
        );
        assert!(watches.iter().all(|p| !p.starts_with(&out)));
        let js = find_bundle_file(&assets).unwrap();
        let bytes = fs::read_to_string(&js).unwrap();
        assert!(bytes.contains("x-spinner"));
        assert!(bytes.contains("x-button"));
        assert!(!bytes.contains("x-card"));
        let css = assets.join("@acme/kit@1.0.0/dist/theme.css");
        repair(root, &out, &css);
        repair(root, &out, &out.join("bindings.rs"));
        repair(root, &out, &js);
        fs::write(root.join("kit/dist/theme.css"), ":root { --updated: 1 }").unwrap();
        fs::write(root.join("kit/dist/shared.js"), "console.log('changed-dependency');").unwrap();
        drop(sync_plain(root, &out).unwrap());
        assert_eq!(fs::read_to_string(css).unwrap(), ":root { --updated: 1 }");
        let changed = find_bundle_file(&assets).unwrap();
        assert_ne!(changed, js);
        assert!(!js.exists());
        assert!(fs::read_to_string(changed).unwrap().contains("changed-dependency"));
        fs::remove_file(root.join("src/fragment.rs")).unwrap();
        drop(sync_plain(root, &out).unwrap());
        assert_eq!(fs::read(find_bundle_file(&assets).unwrap()).unwrap(), b"");
    }

    #[rstest]
    #[case::directory(|path: &Path| fs::create_dir(path).unwrap())]
    #[cfg(unix)]
    #[case::dangling_link(|path: &Path| std::os::unix::fs::symlink("absent", path).unwrap())]
    fn an_unreadable_fingerprint_is_not_a_missing_output(
        project: tempfile::TempDir,
        #[case] block: fn(&Path),
    ) {
        let root = project.path();
        let out = root.join("out");
        fs::create_dir(&out).unwrap();
        let fingerprint = out.join("sofi-fingerprint.txt");
        block(&fingerprint);
        let kind = fs::symlink_metadata(&fingerprint).unwrap().file_type();
        let error = sync_plain(root, &out).unwrap_err();
        assert!(error.to_string().contains("sofi-fingerprint.txt"), "{error}");
        assert_eq!(fs::symlink_metadata(&fingerprint).unwrap().file_type(), kind);
        assert!(!out.join("bindings.rs").exists());
        drop(project);
    }

    #[rstest]
    fn cargo_watches_missing_sources_and_rejects_an_incomplete_rescan(project: tempfile::TempDir) {
        let root = project.path();
        let out = root.join("out");
        let cargo = root.join("Cargo.toml");
        let config = read_text(&cargo).unwrap();
        let scan = "[package.metadata.sofi.vendor]\ndir = 'vendor'\nscan = ['pages/**/*.rs', 'extra.rs']\n";
        write(&cargo, [config.as_str(), scan].concat()).unwrap();

        let watches = sync_plain(root, &out).unwrap();
        let canonical = fs::canonicalize(root).unwrap();
        assert!(watches.contains(&canonical));
        let page = canonical.join("pages/card.rs");
        sofi_test_common::fixture::create_dir(canonical.join("pages")).unwrap();
        write(&page, b"Card::new();\xff").unwrap();
        let error = sync_plain(root, &out).unwrap_err();
        assert!(error.to_string().contains(&page.display().to_string()), "{error}");
    }

    #[rstest]
    fn default_build_scan_skips_template_assets(project: tempfile::TempDir) {
        let root = project.path();
        let templates = root.join("templates");
        fs::create_dir(&templates).unwrap();
        fs::write(templates.join("logo.png"), [0xff]).unwrap();
        fs::write(templates.join("font.woff2"), "<x-card>").unwrap();
        let out = root.join("out");
        drop(sync_plain(root, &out).unwrap());
        let bundle = find_bundle_file(&out.join("sofi-assets")).unwrap();
        assert!(!fs::read_to_string(bundle).unwrap().contains("x-card"));
        fs::write(templates.join("page.j2"), "<x-card>").unwrap();
        drop(sync_plain(root, &out).unwrap());
        let updated = find_bundle_file(&out.join("sofi-assets")).unwrap();
        assert!(fs::read_to_string(updated).unwrap().contains("x-card"));
    }

    fn input_key(root: &Path, out: &Path) -> String {
        drop(sync_plain(root, out).unwrap());
        let state: serde_json::Value =
            serde_json::from_slice(&fs::read(out.join("sofi-fingerprint.txt")).unwrap()).unwrap();
        state["inputs"].as_str().unwrap().to_owned()
    }

    #[rstest]
    fn package_membership_and_content_not_metadata_define_the_key(project: tempfile::TempDir) {
        let root = project.path();
        let out = root.join("out");
        let before = input_key(root, &out);
        let extra = root.join("kit/sibling.txt");
        fs::write(&extra, "aaaa").unwrap();
        let added = input_key(root, &out);
        assert_ne!(added, before);
        let mtime = fs::metadata(&extra).unwrap().modified().unwrap();
        fs::write(&extra, "bbbb").unwrap();
        fs::File::options().write(true).open(&extra).unwrap().set_modified(mtime).unwrap();
        assert_ne!(input_key(root, &out), added);
        fs::remove_file(extra).unwrap();
        assert_eq!(input_key(root, &out), before);
    }

    #[rstest]
    fn callers_can_distinguish_config_and_bundle_failures(project: tempfile::TempDir) {
        let root = project.path();
        let out = root.join("out");
        fs::write(root.join("kit/dist/button.js"), "export const = ;").unwrap();
        assert!(matches!(sync_plain(root, &out), Err(BuildError::Bundle(_))));
        fs::write(root.join("Cargo.toml"), "[").unwrap();
        let err = sync_plain(root, &out).unwrap_err();
        assert!(matches!(err, BuildError::ConfigFile(_)));
        assert!(std::error::Error::source(&err).is_some());
    }

    fn replace_dir_with_link(link: &Path, target: &Path) {
        copy_dir_all(link, target).unwrap();
        fs::remove_dir_all(link).unwrap();
        std::os::unix::fs::symlink(target, link).unwrap();
    }

    fn replace_file_with_link(link: &Path, target: &Path) {
        fs::copy(link, target).unwrap();
        fs::remove_file(link).unwrap();
        std::os::unix::fs::symlink(target, link).unwrap();
    }

    #[rstest]
    #[case::algorithm_dir(2, replace_dir_with_link)]
    #[case::digest_dir(1, replace_dir_with_link)]
    #[case::manifest_file(0, replace_file_with_link)]
    fn warm_build_rejects_cache_links(
        warm: (tempfile::TempDir, String),
        #[case] level: usize,
        #[case] replace: fn(&Path, &Path),
    ) {
        let (tmp, integrity) = warm;
        let root = tmp.path();
        let package = Cache::new(root.join("sofi")).package(&integrity.parse().unwrap());
        let manifest = package.path().join("package.json");
        let link = manifest.ancestors().nth(level).unwrap();
        replace(link, &root.join("other"));
        let output = run_sofi_build(root);
        assert!(!output.status.success());
        let stderr = crate::support::stderr(&output);
        assert!(stderr.contains("SOFI0109") && stderr.contains("lit@3.3.1"), "{stderr}");
        drop(tmp);
    }

    #[rstest]
    fn a_warm_fingerprint_does_not_hide_a_missing_pinned_package(
        warm: (tempfile::TempDir, String),
    ) {
        let (tmp, integrity) = warm;
        let root = tmp.path();
        let package = Cache::new(root.join("sofi")).package(&integrity.parse().unwrap());
        fs::remove_dir_all(package.path()).unwrap();
        let output = run_sofi_build(root);
        assert!(!output.status.success());
        let stderr = crate::support::stderr(&output);
        assert!(stderr.contains("SOFI0109"), "{stderr}");
        assert!(stderr.contains("Package lit@3.3.1 not in cache; run 'sofi fetch'"), "{stderr}");
    }

    #[rstest]
    fn editing_traced_file_under_skipped_target_dir_invalidates_warm_bundle_and_updates_watches(
        project: tempfile::TempDir,
    ) {
        let root = project.path();
        let kit = root.join("kit");
        fs::create_dir_all(kit.join("target")).unwrap();
        let widget = kit.join("target/widget.js");
        fs::write(&widget, "export const WIDGET = 'widget-v1';\n").unwrap();
        fs::write(
            kit.join("dist/button.js"),
            "import { WIDGET } from '../target/widget.js';\nglobalThis.widget = WIDGET;\n",
        )
        .unwrap();

        let out = root.join("out");
        let assets = out.join("sofi-assets");
        let canonical_widget = fs::canonicalize(&widget).unwrap();

        let cold_watches = sync_plain(root, &out).unwrap();
        assert!(cold_watches.contains(&canonical_widget));
        let first_bundle = find_bundle_file(&assets).unwrap();
        assert!(fs::read_to_string(&first_bundle).unwrap().contains("widget-v1"));

        let warm_watches = sync_plain(root, &out).unwrap();
        assert!(warm_watches.contains(&canonical_widget));
        assert_eq!(find_bundle_file(&assets).unwrap(), first_bundle);

        fs::write(&widget, "export const WIDGET = 'widget-v2';\n").unwrap();
        let rebuilt_watches = sync_plain(root, &out).unwrap();
        assert!(rebuilt_watches.contains(&canonical_widget));
        let second_bundle = find_bundle_file(&assets).unwrap();
        assert_ne!(second_bundle, first_bundle);
        assert!(!first_bundle.exists());
        let second_code = fs::read_to_string(&second_bundle).unwrap();
        assert!(second_code.contains("widget-v2"), "{second_code}");
        assert!(!second_code.contains("widget-v1"), "{second_code}");
    }
}

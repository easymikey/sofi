//! The same library entrypoint a build script calls, with isolated project, cache and outputs.
#[cfg(test)]
mod tests {
    use std::{fs, path::Path};

    use sofi::{Cache, build::sync_used_bundle_to_out_dir};
    use sofi_test_common::fixture::{read_text, write};

    use crate::{
        support::TestResult,
        sync_and_bundle::{copy_dir_all, find_bundle_file, fixture, setup_cached_lit},
    };

    fn write_project(root: &Path) -> TestResult {
        copy_dir_all(&fixture("sync-kit"), &root.join("kit"))?;
        fs::create_dir(root.join("src"))?;
        fs::write(
            root.join("Cargo.toml"),
            "[package.metadata.sofi.build]\nmodule='bindings.rs'\n[package.metadata.sofi.dependencies]\n'@acme/kit'={path='kit', output='src/ui.rs', backend='maud', strip-prefix='x-', assets=['dist/theme.css']}\n",
        )?;
        fs::write(root.join("src/fragment.rs"), "fn fragment() { Button::new(); }")?;
        Ok(())
    }

    fn repair(root: &Path, out: &Path, path: &Path) {
        let original = fs::read(path).unwrap();
        fs::remove_file(path).unwrap();
        drop(sync_used_bundle_to_out_dir(root, out, None).unwrap());
        assert_eq!(fs::read(path).unwrap(), original);
    }
    #[test]
    fn warm_build_invalidates_mutable_inputs_and_repairs_each_missing_output() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        write_project(root).unwrap();
        let out = root.join("out");
        // Cargo metadata takes precedence even if an old standalone config remains.
        fs::write(root.join("sofi.toml"), "invalid").unwrap();
        let overlaps =
            sync_used_bundle_to_out_dir(root, &root.join("src/target"), None).unwrap_err();
        assert!(overlaps.to_string().contains("overlaps OUT_DIR"));
        let assets = out.join("sofi-assets");
        let watches = sync_used_bundle_to_out_dir(root, &out, None).unwrap();
        let project = fs::canonicalize(root).unwrap();
        assert!(
            ["src", "templates", "Cargo.toml", "sofi.toml"]
                .iter()
                .all(|path| watches.contains(&project.join(path)))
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
        drop(sync_used_bundle_to_out_dir(root, &out, None).unwrap());
        assert_eq!(fs::read_to_string(css).unwrap(), ":root { --updated: 1 }");
        let changed = find_bundle_file(&assets).unwrap();
        assert_ne!(changed, js);
        assert!(!js.exists());
        assert!(fs::read_to_string(changed).unwrap().contains("changed-dependency"));
        fs::remove_file(root.join("src/fragment.rs")).unwrap();
        drop(sync_used_bundle_to_out_dir(root, &out, None).unwrap());
        assert_eq!(fs::read(find_bundle_file(&assets).unwrap()).unwrap(), b"");
    }

    #[rstest::rstest]
    #[case::directory(|path: &Path| fs::create_dir(path).unwrap())]
    #[cfg(unix)]
    #[case::dangling_link(|path: &Path| std::os::unix::fs::symlink("absent", path).unwrap())]
    fn an_unreadable_fingerprint_is_not_a_missing_output(#[case] block: fn(&Path)) {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        write_project(root).unwrap();
        let out = root.join("out");
        fs::create_dir(&out).unwrap();
        let fingerprint = out.join("sofi-fingerprint.txt");
        block(&fingerprint);
        let kind = fs::symlink_metadata(&fingerprint).unwrap().file_type();
        let error = sync_used_bundle_to_out_dir(root, &out, None).unwrap_err();
        assert!(error.to_string().contains("sofi-fingerprint.txt"), "{error}");
        assert_eq!(fs::symlink_metadata(&fingerprint).unwrap().file_type(), kind);
        assert!(!out.join("bindings.rs").exists());
    }

    #[test]
    fn cargo_watches_missing_sources_and_rejects_an_incomplete_rescan() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        write_project(root).unwrap();
        let out = root.join("out");
        let cargo = root.join("Cargo.toml");
        let config = read_text(&cargo).unwrap();
        let scan = "[package.metadata.sofi.vendor]\ndir = 'vendor'\nscan = ['pages/**/*.rs', 'extra.rs']\n";
        write(&cargo, [config.as_str(), scan].concat()).unwrap();

        let watches = sync_used_bundle_to_out_dir(root, &out, None).unwrap();
        let project = fs::canonicalize(root).unwrap();
        assert!(watches.contains(&project.join("pages")));
        assert!(watches.contains(&project.join("extra.rs")));
        let page = project.join("pages/card.rs");
        sofi_test_common::fixture::create_dir(project.join("pages")).unwrap();
        write(&page, b"Card::new();\xff").unwrap();
        let error = sync_used_bundle_to_out_dir(root, &out, None).unwrap_err();
        assert!(error.to_string().contains(&page.display().to_string()), "{error}");
    }

    #[test]
    fn default_build_scan_skips_template_assets() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        write_project(root).unwrap();
        let templates = root.join("templates");
        fs::create_dir(&templates).unwrap();
        fs::write(templates.join("logo.png"), [0xff]).unwrap();
        fs::write(templates.join("font.woff2"), "<x-card>").unwrap();
        let out = root.join("out");
        drop(sync_used_bundle_to_out_dir(root, &out, None).unwrap());
        let bundle = find_bundle_file(&out.join("sofi-assets")).unwrap();
        assert!(!fs::read_to_string(bundle).unwrap().contains("x-card"));
        fs::write(templates.join("page.j2"), "<x-card>").unwrap();
        drop(sync_used_bundle_to_out_dir(root, &out, None).unwrap());
        let updated = find_bundle_file(&out.join("sofi-assets")).unwrap();
        assert!(fs::read_to_string(updated).unwrap().contains("x-card"));
    }

    fn input_key(root: &Path, out: &Path) -> String {
        drop(sync_used_bundle_to_out_dir(root, out, None).unwrap());
        let state: serde_json::Value =
            serde_json::from_slice(&fs::read(out.join("sofi-fingerprint.txt")).unwrap()).unwrap();
        state.get("inputs").unwrap().as_str().unwrap().to_owned()
    }

    #[test]
    fn package_membership_and_content_not_metadata_define_the_key() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        write_project(root).unwrap();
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

    #[test]
    fn callers_can_distinguish_config_and_bundle_failures() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        write_project(root).unwrap();
        let out = root.join("out");
        fs::write(root.join("kit/dist/button.js"), "export const = ;").unwrap();
        assert!(matches!(
            sync_used_bundle_to_out_dir(root, &out, None),
            Err(sofi::build::BuildError::Bundle(_))
        ));
        fs::write(root.join("Cargo.toml"), "[").unwrap();
        let err = sync_used_bundle_to_out_dir(root, &out, None).unwrap_err();
        assert!(matches!(err, sofi::build::BuildError::ConfigFile(_)));
        assert!(std::error::Error::source(&err).is_some());
    }

    fn warm_project(root: &Path) -> (Cache, sofi::PackageDir) {
        write_project(root).unwrap();
        let integrity = setup_cached_lit(root).unwrap();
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
        ).unwrap();
        let cache = Cache::new(root.join("cache"));
        let _watches = sync_used_bundle_to_out_dir(root, &root.join("out"), Some(&cache)).unwrap();
        let package = cache.package(&integrity.parse().unwrap());
        (cache, package)
    }

    #[cfg(unix)]
    #[rstest::rstest]
    #[case::algorithm(2)]
    #[case::digest(1)]
    #[case::manifest(0)]
    fn warm_build_rejects_cache_links(#[case] level: usize) {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let (cache, package) = warm_project(root);
        let manifest = package.path().join("package.json");
        let link = manifest.ancestors().nth(level).unwrap();
        let target = tmp.path().join("other");
        if link.is_dir() {
            copy_dir_all(link, &target).unwrap();
            fs::remove_dir_all(link).unwrap();
        } else {
            fs::copy(link, &target).unwrap();
            fs::remove_file(link).unwrap();
        }
        std::os::unix::fs::symlink(target, link).unwrap();
        assert!(matches!(sync_used_bundle_to_out_dir(root, &root.join("out"), Some(&cache)),
            Err(sofi::build::BuildError::MissingPackage(id)) if id.to_string() == "lit@3.3.1"));
    }

    #[test]
    fn a_warm_fingerprint_does_not_hide_a_missing_pinned_package() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let (cache, package) = warm_project(root);
        fs::remove_dir_all(package.path()).unwrap();
        let error = sync_used_bundle_to_out_dir(root, &root.join("out"), Some(&cache)).unwrap_err();
        assert!(
            matches!(&error, sofi::build::BuildError::MissingPackage(id) if id.to_string() == "lit@3.3.1")
        );
        assert_eq!(format!("{error:?}"), format!("[SOFI0109] {error}"));
        assert_eq!(error.to_string(), "Package lit@3.3.1 not in cache; run 'sofi fetch'");
    }
}

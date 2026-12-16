#[cfg(test)]
mod tests {
    use rstest::rstest;
    use sofi::{Cache, Diagnostic, Member, Pin, Pins, html::Elements};

    fn mode() -> Diagnostic {
        Diagnostic::Unresolved {
            tag: "x-a".parse().unwrap(),
            member: Member::Attribute,
            name: "mode".to_owned(),
            ty: "Secret".to_owned(),
        }
    }

    /// The pin of `dep`, whose cache fixture holds this digest.
    fn dep() -> Pins {
        let pin =
            Pin { version: "1.0.0".parse().unwrap(), integrity: "sha512-BQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==".parse().unwrap() };
        Pins::from_iter(["dep".parse().unwrap()].into_iter().zip([pin]))
    }

    /// The diagnostics of the fixture `boundary/{dir}`.
    fn diagnostics(dir: &str) -> Vec<Diagnostic> {
        Elements::new(format!("fixtures/boundary/{dir}/custom-elements.json"))
            .cache(Cache::new("fixtures/cache"))
            .pins(dep())
            .generate()
            .unwrap()
            .diagnostics()
            .cloned()
            .collect()
    }

    /// `mode` is typed `Secret`, declared only in `boundary/outside/`.
    #[rstest]
    #[case::a_reexport_that_leaves_the_package("inside")]
    #[case::a_module_path_that_leaves_the_package("by-path")]
    #[case::a_package_json_types_that_leaves_the_package("by-package-json")]
    fn types_outside_the_package_are_not_read(#[case] dir: &str) {
        assert_eq!(diagnostics(dir), [mode()]);
    }

    /// `mode` is typed `Mode` from `dep`, which the pins put in the cache.
    #[test]
    fn types_from_a_cached_dependency_are_read() {
        assert_eq!(diagnostics("inside-ok"), []);
    }

    #[rstest]
    #[case::map_only("fixtures/exports/custom-elements.json", false)]
    #[case::type_dependency("fixtures/boundary/inside-ok/custom-elements.json", true)]
    fn bundle_reads_cached_packages_only_for_types(#[case] manifest: &str, #[case] cached: bool) {
        let generated = Elements::new(manifest)
            .loader(sofi::Loader::Bundle)
            .cache(Cache::new("fixtures/cache"))
            .pins(dep())
            .generate()
            .unwrap();
        assert_eq!(generated.diagnostics().next(), None);
        assert_eq!(
            generated.inputs.iter().any(|input| matches!(input, sofi::Input::Cached { .. })),
            cached
        );
    }

    #[cfg(unix)]
    #[rstest]
    #[case::digest(false)]
    #[case::manifest(true)]
    fn cached_links_cannot_substitute_another_pin(#[case] link_manifest: bool) {
        let tmp = tempfile::tempdir().unwrap();
        let cache = Cache::new(tmp.path());
        let pins = dep();
        let package = cache.package(&pins.get("dep").unwrap().integrity);
        let target = package.path().with_file_name("other");
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(target.join("package.json"), r#"{"name":"dep","types":"index.d.ts"}"#)
            .unwrap();
        if link_manifest {
            std::fs::create_dir(package.path()).unwrap();
            std::os::unix::fs::symlink(
                target.join("package.json"),
                package.path().join("package.json"),
            )
            .unwrap();
        } else {
            std::os::unix::fs::symlink(target, package.path()).unwrap();
        }
        let generated = Elements::new("fixtures/boundary/inside-ok/custom-elements.json")
            .cache(cache)
            .pins(pins)
            .generate()
            .unwrap();
        assert!(
            !generated.inputs.contains(&sofi::Input::Absent { path: package.path().to_owned() })
        );
        assert!(
            generated
                .diagnostics()
                .any(|d| matches!(d, Diagnostic::MissingDependency { name, .. } if name == "dep"))
        );
    }

    /// The pins name `dep`, but the cache lacks it: a diagnostic, not a silent
    /// `Unknown`.
    #[test]
    fn a_locked_dependency_missing_from_the_cache_is_reported() {
        // given a library whose lock names a package the cache does not hold
        let empty = tempfile::tempdir().unwrap();
        // when it is generated
        let diagnostics: Vec<Diagnostic> =
            Elements::new("fixtures/boundary/inside-ok/custom-elements.json")
                .cache(Cache::new(empty.path()))
                .pins(dep())
                .generate()
                .unwrap()
                .diagnostics()
                .cloned()
                .collect();
        // then the diagnostic names the package and the fix
        assert!(diagnostics.contains(&Diagnostic::MissingDependency {
            name: "dep".to_owned(),
            version: "1.0.0".to_owned(),
        }));
        assert_eq!(
            diagnostics.iter().map(ToString::to_string).find(|text| text.contains("dep@")),
            Some("dependency dep@1.0.0 is not in the cache; run sofi fetch".to_owned())
        );
    }

    /// `package.json` names `t/index.d.ts`, and `t` links to a directory outside
    /// the package.
    #[test]
    #[cfg(unix)]
    fn a_types_directory_that_links_outside_the_package_is_not_read() {
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(
            outside.path().join("secret.d.ts"),
            "export type Secret = 'leak' | 'out';\n",
        )
        .unwrap();
        let package = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(outside.path(), package.path().join("t")).unwrap();
        std::fs::write(
            package.path().join("package.json"),
            r#"{"name": "linked", "types": "t/index.d.ts"}"#,
        )
        .unwrap();
        std::fs::copy(
            "fixtures/boundary/by-package-json/custom-elements.json",
            package.path().join("custom-elements.json"),
        )
        .unwrap();
        let diagnostics: Vec<Diagnostic> =
            Elements::new(package.path().join("custom-elements.json"))
                .generate()
                .unwrap()
                .diagnostics()
                .cloned()
                .collect();
        assert_eq!(diagnostics, [mode()]);
    }
}

//! Built-in zero-Node ESM dependency tracer and Oxc bundler (`--used` and `--bundle`).

mod error;
pub(in crate::build) mod link;
pub(in crate::build) mod registry;
mod trace;

pub use error::BundleError;
pub use link::{BundledJs, bundle_esm};
pub use registry::PackageRegistry;
pub use trace::reachable_package_files;

#[cfg(test)]
mod tests {
    use std::{
        collections::{BTreeMap, BTreeSet},
        fmt::Write as _,
        path::{Path, PathBuf},
    };

    use oxc_allocator::Allocator;
    use oxc_parser::Parser;
    use oxc_span::SourceType;
    use sha2::{Digest as _, Sha256};
    use sofi_test_common::fixture;
    use sofi_types::package_name::PackageId;

    use crate::build::bundle::{
        error::BundleError,
        link::{BundledJs, bundle_esm, minify_esm},
        registry::{PackageRegistry, browser_resolver, canonicalize_or_keep, preloaded},
        trace::reachable_package_files,
    };

    #[rstest::rstest]
    #[case::conditional_remap("@ui/kit/button", Some("browser.js"))]
    #[case::private_file("@ui/kit/private.js", None)]
    #[case::blocked_exact("@ui/kit/public/blocked", None)]
    #[case::pattern("@ui/kit/public/icon", Some("icon.js"))]
    #[case::root_module_fallback("@ui/kit", Some("module.js"))]
    fn registered_exports_control_browser_access(
        #[case] spec: &str,
        #[case] expected: Option<&str>,
    ) {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        fixture::write(
            root.join("package.json"),
            r#"{
            "name":"@ui/kit", "module":"module.js", "browser":"browser.js",
            "exports": {
                "./button":{"browser":"./browser.js", "default":"./button.js"},
                "./public/blocked":null, "./public/*":"./*.js"
            }
        }"#,
        )
        .unwrap();
        for file in ["module.js", "browser.js", "button.js", "private.js", "blocked.js", "icon.js"]
        {
            fixture::write(root.join(file), "export {};").unwrap();
        }
        let registry = PackageRegistry::new(&[], std::slice::from_ref(&root)).unwrap();
        let result = reachable_package_files(&registry, &[spec.to_owned()]);
        if let Some(file) = expected {
            assert_eq!(result.unwrap()[&root], BTreeSet::from([PathBuf::from(file)]));
        } else {
            assert!(result.unwrap_err().to_string().contains(spec));
        }
    }

    #[rstest::rstest]
    #[case::blocked_condition(
        r#"{"./private":{"browser":null,"default":"./private.js"}}"#,
        "kit/private"
    )]
    #[case::blocked_empty_capture(r#"{"./priv*ate":null,"./*":"./*.js"}"#, "kit/private")]
    #[case::deprecated_folder(r#"{"./folder/":"./"}"#, "kit/folder/private.js")]
    fn browser_fallback_does_not_expose_private_files(#[case] exports: &str, #[case] spec: &str) {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        fixture::write(
            root.join("package.json"),
            format!(r#"{{"name":"kit","exports":{exports}}}"#),
        )
        .unwrap();
        fixture::write(root.join("private.js"), "export {};").unwrap();
        let registry = PackageRegistry::new(&[], &[root]).unwrap();
        let error = reachable_package_files(&registry, &[spec.to_owned()]).unwrap_err();
        assert!(error.to_string().contains(spec), "{error}");
    }

    #[cfg(unix)]
    #[rstest::rstest]
    #[case::legacy_alias(r#"{"name":"kit"}"#)]
    #[case::exported_alias(r#"{"name":"kit","exports":{"./link":"./link.js"}}"#)]
    fn bare_links_cannot_escape_their_registered_root(#[case] manifest: &str) {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("pkg");
        fixture::create_dir(&root).unwrap();
        fixture::write(root.join("package.json"), manifest).unwrap();
        fixture::write(tmp.path().join("outside.js"), "export {};").unwrap();
        fixture::symlink("../outside.js", root.join("link.js")).unwrap();
        let registry = PackageRegistry::new(&[], &[root]).unwrap();
        let err = reachable_package_files(&registry, &["kit/link".to_owned()]).unwrap_err();
        assert!(err.to_string().contains("escapes package directory"), "{err}");
    }

    #[test]
    fn malformed_manifest_is_optional_for_discovery_but_required_for_a_pin() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        let manifest = root.join("package.json");
        fixture::write(&manifest, "{").unwrap();
        PackageRegistry::new(&[], std::slice::from_ref(&root)).unwrap();
        let id = PackageId { name: "kit".parse().unwrap(), version: "1.0.0".parse().unwrap() };
        let err = preloaded(vec![(id, root)], BTreeMap::new(), BTreeMap::new()).unwrap_err();
        assert!(
            matches!(err, BundleError::PackageManifest { path, source } if path == manifest && source.is_eof())
        );
    }

    #[test]
    fn bundles_and_minifies_reachable_esm_and_prunes_unused() {
        let tmp = tempfile::tempdir().unwrap();
        let pkg_a = tmp.path().join("kit");
        let pkg_b = tmp.path().join("lit");
        sofi_fs::create_dir_all(pkg_a.join("dist")).unwrap();
        sofi_fs::create_dir_all(pkg_b.join("sub")).unwrap();

        fixture::write(
            pkg_a.join("package.json"),
            r#"{"name":"@ui/kit","version":"1.0.0","exports":{"./dist/*":"./dist/*"}}"#,
        )
        .unwrap();
        fixture::write(
            pkg_a.join("dist/button.js"),
            "
            import { html } from 'lit';
            import def, * as utils from './shared.js';
            export class UiButton { render() { return html(def + utils.ok); } }
            ",
        )
        .unwrap();
        fixture::write(
            pkg_a.join("dist/shared.js"),
            r#"
            export * from 'lit/sub';
            export default "hi:";
            "#,
        )
        .unwrap();
        fixture::write(
            pkg_a.join("dist/unused.js"),
            r#"export const UNUSED_MARKER = "should_never_appear";"#,
        )
        .unwrap();
        fixture::write(
            pkg_b.join("package.json"),
            r#"{"name":"lit","version":"3.0.0","exports":{".":"./index.js","./sub":"./sub/ok.js"}}"#,
        )
        .unwrap();
        fixture::write(pkg_b.join("index.js"), "export function html(s) { return s; }").unwrap();
        fixture::write(pkg_b.join("sub/ok.js"), r#"export const ok = "ok";"#).unwrap();

        let lit_id = PackageId { name: "lit".parse().unwrap(), version: "3.0.0".parse().unwrap() };
        let registry =
            PackageRegistry::new(&[(lit_id, pkg_b.clone())], std::slice::from_ref(&pkg_a)).unwrap();
        let entries = vec!["@ui/kit/dist/button.js".to_owned()];

        let files = reachable_package_files(&registry, &entries).unwrap();
        assert!(files[&pkg_a].contains(&PathBuf::from("dist/button.js")));
        assert!(files[&pkg_a].contains(&PathBuf::from("dist/shared.js")));
        assert!(!files[&pkg_a].contains(&PathBuf::from("dist/unused.js")));
        assert!(files[&pkg_b].contains(&PathBuf::from("index.js")));
        assert!(files[&pkg_b].contains(&PathBuf::from("sub/ok.js")));

        let bundled = bundle_esm(&registry, &entries).unwrap();
        let full = format!("{:x}", Sha256::digest(&bundled.code));
        assert_eq!(Some(bundled.hash.as_str()), full.get(..12));
        assert!(bundled.code.contains("UiButton"));
        assert!(!bundled.code.contains("UNUSED_MARKER"));

        // Verify minified bundle is valid ES module syntax.
        let alloc = Allocator::default();
        let parsed = Parser::new(&alloc, &bundled.code, SourceType::mjs()).parse();
        assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    }

    #[test]
    fn browser_bundle_defines_only_global_node_env() {
        let tmp = tempfile::tempdir().unwrap();
        fixture::write(
            tmp.path().join("package.json"),
            r#"{"name":"mode-check","main":"index.js"}"#,
        )
        .unwrap();
        fixture::write(tmp.path().join("index.js"), "import './dep.js';").unwrap();
        fixture::write(
            tmp.path().join("dep.js"),
            "
            if (process.env.NODE_ENV !== 'production') globalThis.devOnly();
            globalThis.mode = process['env'].NODE_ENV;
            globalThis.modeOf = process => process.env.NODE_ENV;
            globalThis.other = () => process.env.OTHER;
            globalThis.literal = 'process.env.NODE_ENV';
        ",
        )
        .unwrap();
        let registry = PackageRegistry::new(&[], &[tmp.path().into()]).unwrap();
        let js = bundle_esm(&registry, &["mode-check".into()]).unwrap().code;
        assert!(!js.contains("devOnly"), "{js}");
        assert!(js.contains("production"));
        assert_eq!(js.matches(".env.NODE_ENV").count(), 2, "shadowed read and string");
        assert!(js.contains("process.env.OTHER"));
        assert!(js.contains("process.env.NODE_ENV"));
    }

    #[test]
    fn browser_define_leaves_mutation_targets_alone() {
        let js = minify_esm(
            "process.env.NODE_ENV = next(); observe(process.env.NODE_ENV);
            process.env.NODE_ENV++; delete process.env.NODE_ENV; observe(process.env[key()]);",
        )
        .unwrap();
        assert_eq!(js.matches("process.env.NODE_ENV").count(), 3, "{js}");
        assert!(js.contains("production"), "{js}");
        assert!(js.contains("process.env[key()]"), "{js}");
    }

    #[test]
    fn dynamic_imports_decode_literals_and_leave_expressions_at_runtime() {
        let tmp = tempfile::tempdir().unwrap();
        let pkg = canonicalize_or_keep(tmp.path());
        fixture::write(pkg.join("package.json"), r#"{"name":"ui","version":"1.0.0"}"#).unwrap();
        fixture::write(
            pkg.join("index.js"),
            r"
            export const load = () => import('./\x6cazy.js');
            export const computed = name => import('./' + name + '.js');
        ",
        )
        .unwrap();
        fixture::write(pkg.join("lazy.js"), "export const value = 'LAZY_MARKER';").unwrap();
        let registry = PackageRegistry::new(&[], std::slice::from_ref(&pkg)).unwrap();
        let entries = ["ui/index.js".to_owned()];
        let files = reachable_package_files(&registry, &entries).unwrap();
        assert!(files[&pkg].contains(&PathBuf::from("lazy.js")));
        let bundle = bundle_esm(&registry, &entries).unwrap();
        assert!(bundle.code.contains("LAZY_MARKER"));
        let allocator = Allocator::default();
        let parsed = Parser::new(&allocator, &bundle.code, SourceType::mjs()).parse();
        assert_eq!(parsed.module_record.dynamic_imports.len(), 1);
    }

    #[rstest::rstest]
    #[case::options("import('./data.json', getOptions());", "data.json", "getOptions()")]
    #[case::parenthesized("import(('./lazy.js'), getOptions());", "lazy.js", "getOptions()")]
    #[case::phase("import.defer('./lazy.js');", "lazy.js", "import.defer(")]
    fn traces_dynamic_imports_but_preserves_options_and_phase_at_runtime(
        #[case] source: &str,
        #[case] dependency: &str,
        #[case] retained: &str,
    ) {
        let tmp = tempfile::tempdir().unwrap();
        let pkg = canonicalize_or_keep(tmp.path());
        fixture::write(pkg.join("package.json"), r#"{"name":"ui"}"#).unwrap();
        fixture::write(pkg.join("index.js"), source).unwrap();
        fixture::write(pkg.join(dependency), "{}").unwrap();
        let registry = PackageRegistry::new(&[], std::slice::from_ref(&pkg)).unwrap();
        let entries = ["ui/index.js".to_owned()];
        let files = reachable_package_files(&registry, &entries).unwrap();
        assert!(files[&pkg].contains(Path::new(dependency)));
        let js = bundle_esm(&registry, &entries).unwrap().code;
        let allocator = Allocator::default();
        let parsed = Parser::new(&allocator, &js, SourceType::mjs()).parse();
        assert_eq!(parsed.module_record.dynamic_imports.len(), 1);
        assert!(js.contains(retained), "{js}");
    }

    #[rstest::rstest]
    #[case::entry("index.js")]
    #[case::manifest("package.json")]
    #[case::resolver_probe("sub/package.json")]
    fn oversized_text_in_bundle_reports_path(#[case] input: &str) {
        let tmp = tempfile::tempdir().unwrap();
        let root = canonicalize_or_keep(tmp.path());
        fixture::create_dir(root.join("sub")).unwrap();
        fixture::write(root.join("package.json"), r#"{"name":"ui"}"#).unwrap();
        fixture::write(root.join("index.js"), "import './sub';").unwrap();
        fixture::write(root.join("sub/index.js"), "").unwrap();
        let oversized = root.join(input);
        fixture::sparse(&oversized, 64 * 1024 * 1024 + 1).unwrap();
        let err = PackageRegistry::new(&[], &[root])
            .and_then(|registry| bundle_esm(&registry, &["ui/index.js".into()]))
            .unwrap_err();
        assert!(
            matches!(&err, BundleError::Io { path, source } if path == &oversized && source.kind() == std::io::ErrorKind::FileTooLarge)
        );
        assert!(err.to_string().contains(&oversized.display().to_string()), "{err}");
        assert!(err.to_string().contains("64 MiB"), "{err}");
    }

    fn bundle_json_module(pkg: &Path, source: &str) -> Result<BundledJs, BundleError> {
        fixture::write(pkg.join("package.json"), r#"{"name":"ui"}"#).unwrap();
        fixture::write(
            pkg.join("index.js"),
            "import data from './data.json'; globalThis.data = data;",
        )
        .unwrap();
        fixture::write(pkg.join("data.json"), source).unwrap();
        let registry = PackageRegistry::new(&[], &[pkg.to_owned()]).unwrap();
        bundle_esm(&registry, &["ui/index.js".to_owned()])
    }

    #[rstest::rstest]
    #[case::expression(r#"(1, {"ok": true})"#)]
    #[case::comment("{} // comment")]
    #[case::empty("")]
    #[case::trailing_value("{} []")]
    #[case::trailing_comma("[1,]")]
    #[case::bad_escape(r#"{"key":"\u12x4"}"#)]
    #[case::control("\"a\nb\"")]
    #[case::leading_zero("[01]")]
    #[case::missing_exponent("[1e+]")]
    fn invalid_json_module_reports_dependency_path(#[case] source: &str) {
        let tmp = tempfile::tempdir().unwrap();
        let pkg = canonicalize_or_keep(tmp.path());
        let err = bundle_json_module(&pkg, source).unwrap_err();
        assert!(err.to_string().contains("JSON"), "{err}");
        assert!(err.to_string().contains(&pkg.join("data.json").display().to_string()), "{err}");
    }

    #[test]
    fn json_module_limits_nesting_but_not_brackets_in_strings() {
        let tmp = tempfile::tempdir().unwrap();
        let quoted = r#""\"[{""#;
        let nested = format!("{}{quoted}{}", "[".repeat(127), "]".repeat(127));
        bundle_json_module(tmp.path(), &nested).unwrap();
        let err = bundle_json_module(tmp.path(), &format!("[{nested}]")).unwrap_err();
        assert!(
            err.to_string().contains("data.json") && err.to_string().contains("recursion limit"),
            "{err}"
        );
    }

    #[test]
    fn json_module_leaves_large_exponents_to_json_parse() {
        let tmp = tempfile::tempdir().unwrap();
        let code = bundle_json_module(tmp.path(), "[1e400,-1e400]").unwrap().code;
        assert!(code.contains("JSON.parse(") && code.contains("[1e400,-1e400]"), "{code}");
    }

    #[test]
    fn json_module_preserves_data_through_minification() {
        let tmp = tempfile::tempdir().unwrap();
        let source = "\u{feff}{\"__proto__\": [true, null, 2], \"text\": \"a\u{2028}b\u{2029}c\"}";
        let code = bundle_json_module(tmp.path(), source).unwrap().code;
        assert!(!code.contains(['\u{feff}', '\u{2028}', '\u{2029}']), "{code}");
        let allocator = Allocator::default();
        let parsed = Parser::new(&allocator, &code, SourceType::mjs()).parse();
        assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
        assert!(code.contains("JSON.parse(") && code.contains("__proto__"), "{code}");
        assert!(code.contains(r"\\u2028") && code.contains(r"\\u2029"), "{code}");
    }

    #[test]
    fn reachable_files_belong_to_the_innermost_registered_package() {
        let tmp = tempfile::tempdir().unwrap();
        let outer = canonicalize_or_keep(tmp.path());
        let inner = outer.join("child");
        fixture::create_dir(&inner).unwrap();
        fixture::write(outer.join("package.json"), r#"{"name":"app"}"#).unwrap();
        fixture::write(outer.join("index.js"), "import 'ui/button.js';").unwrap();
        fixture::write(inner.join("package.json"), r#"{"name":"ui"}"#).unwrap();
        fixture::write(inner.join("button.js"), "export const button = 1;").unwrap();
        let registry = PackageRegistry::new(&[], &[outer.clone(), inner.clone()]).unwrap();
        assert_eq!(
            reachable_package_files(&registry, &["app/index.js".to_owned()]).unwrap(),
            BTreeMap::from([
                (outer, BTreeSet::from([PathBuf::from("index.js")])),
                (inner, BTreeSet::from([PathBuf::from("button.js")])),
            ])
        );
    }

    #[test]
    fn wide_graph_shares_one_cyclic_dependency_across_import_kinds() {
        let tmp = tempfile::tempdir().unwrap();
        let pkg = canonicalize_or_keep(tmp.path());
        fixture::write(pkg.join("package.json"), r#"{"name":"ui"}"#).unwrap();
        fixture::write(pkg.join("shared.js"), "import './index.js'; globalThis.sharedMarker();")
            .unwrap();
        let branches = (0..64).map(|id| format!("branch{id}.js"));
        let mut index = String::new();
        branches.clone().for_each(|name| writeln!(index, "import './{name}';").unwrap());
        fixture::write(pkg.join("index.js"), index).unwrap();
        branches
            .clone()
            .zip(
                ["import './shared.js';", "import('./shared.js');", "require('./shared.js');"]
                    .into_iter()
                    .cycle(),
            )
            .for_each(|(name, source)| fixture::write(pkg.join(name), source).unwrap());
        let registry = PackageRegistry::new(&[], std::slice::from_ref(&pkg)).unwrap();
        let entries = ["ui/index.js".to_owned(), "ui/branch0.js".to_owned()];
        let expected =
            branches.map(PathBuf::from).chain(["index.js".into(), "shared.js".into()]).collect();
        assert_eq!(
            reachable_package_files(&registry, &entries).unwrap(),
            BTreeMap::from([(pkg, expected)])
        );
        let code = bundle_esm(&registry, &entries).unwrap().code;
        assert_eq!(code.matches("sharedMarker").count(), 1, "{code}");
    }

    #[test]
    fn missing_entries_are_skipped_only_by_the_public_registry() {
        let entries = ["missing/button.js".to_owned()];
        let public = PackageRegistry::new(&[], &[]).unwrap();
        assert!(reachable_package_files(&public, &entries).unwrap().is_empty());
        assert_eq!(bundle_esm(&public, &entries).unwrap().code, "");

        let locked = preloaded(Vec::new(), BTreeMap::new(), BTreeMap::new()).unwrap();
        let expected =
            "component module `missing/button.js` does not resolve in the locked package set";
        assert_eq!(reachable_package_files(&locked, &entries).unwrap_err().to_string(), expected);
        assert_eq!(bundle_esm(&locked, &entries).unwrap_err().to_string(), expected);
    }

    #[test]
    fn explicit_entries_are_read_only_when_selected_and_can_be_retried() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("browser.js");
        let files = BTreeMap::from([("kit".to_owned(), path.clone())]);
        let registry = preloaded(Vec::new(), BTreeMap::new(), files).unwrap();
        assert_eq!(bundle_esm(&registry, &[]).unwrap().code, "");
        let entries = ["kit".to_owned()];
        let error = bundle_esm(&registry, &entries).unwrap_err();
        assert!(
            matches!(&error, BundleError::Io { path: file, source } if file == &path && source.kind() == std::io::ErrorKind::NotFound)
        );
        assert!(error.to_string().contains("browser.js"), "{error}");
        fixture::write(path, "globalThis.loaded();").unwrap();
        assert!(bundle_esm(&registry, &entries).unwrap().code.contains("loaded"));
    }

    #[test]
    fn invalid_script_is_traceable_but_fails_bundling_with_its_path() {
        let tmp = tempfile::tempdir().unwrap();
        let pkg = canonicalize_or_keep(tmp.path());
        fixture::write(pkg.join("package.json"), r#"{"name":"ui"}"#).unwrap();
        fixture::write(pkg.join("broken.js"), "const x = ;").unwrap();
        let registry = PackageRegistry::new(&[], std::slice::from_ref(&pkg)).unwrap();
        let entries = ["ui/broken.js".to_owned()];
        let files = reachable_package_files(&registry, &entries).unwrap();
        assert!(files[&pkg].contains(Path::new("broken.js")));
        let err = bundle_esm(&registry, &entries).unwrap_err();
        assert!(matches!(&err, BundleError::Parse { path, .. } if path.ends_with("broken.js")));
        assert!(
            err.to_string().contains("failed to parse") && err.to_string().contains("broken.js"),
            "{err}"
        );
    }

    #[rstest::rstest]
    #[case::current(".", true)]
    #[case::parent("..", true)]
    #[case::absolute("/entry.js", true)]
    #[case::internal("#alias", true)]
    #[case::dot_name(".hidden/entry.js", false)]
    #[case::backslash(r"..\entry.js", false)]
    fn local_imports_require_a_registered_owner(#[case] specifier: &str, #[case] local: bool) {
        let registry = PackageRegistry::new(&[], &[]).unwrap();
        let result =
            registry.resolve_from_file(&browser_resolver(), Path::new("entry.js"), specifier);
        if local {
            assert!(result.unwrap_err().to_string().contains("outside registered packages"));
        } else {
            assert_eq!(result.unwrap(), None);
        }
    }

    #[test]
    fn rejects_relative_traversal_and_unresolved_static_specifiers() {
        let tmp = tempfile::tempdir().unwrap();
        let outside = tmp.path().join("outside.js");
        fixture::write(&outside, "export const SECRET = 1;").unwrap();
        let pkg = tmp.path().join("pkg");
        sofi_fs::create_dir_all(&pkg).unwrap();
        fixture::write(
            pkg.join("package.json"),
            r#"{"name":"ui","version":"1.0.0","exports":{"./index.js":"./index.js"}}"#,
        )
        .unwrap();
        fixture::write(pkg.join("index.js"), "import '../outside.js'; export const ok = 1;")
            .unwrap();

        let registry = PackageRegistry::new(&[], std::slice::from_ref(&pkg)).unwrap();
        let escape_err = bundle_esm(&registry, &["ui/index.js".to_owned()]).unwrap_err();
        assert!(matches!(escape_err, BundleError::Resolve(_)));
        assert!(escape_err.to_string().contains("escapes package directory"), "{escape_err}");

        fixture::write(pkg.join("index.js"), "import 'https://cdn.example/x.js';").unwrap();
        let ext_err = bundle_esm(&registry, &["ui/index.js".to_owned()]).unwrap_err();
        assert!(matches!(ext_err, BundleError::Link(_)));
        assert!(
            ext_err.to_string().contains("unresolved or external module specifier"),
            "{ext_err}"
        );
    }

    #[test]
    fn anonymous_default_export_asi_and_cyclic_function_exports_bundle_cleanly() {
        let tmp = tempfile::tempdir().unwrap();
        let pkg = tmp.path().join("pkg");
        sofi_fs::create_dir_all(&pkg).unwrap();
        fixture::write(
            pkg.join("package.json"),
            r#"{"name":"ui","version":"1.0.0","exports":{"./a.js":"./a.js","./b.js":"./b.js"}}"#,
        )
        .unwrap();
        fixture::write(
            pkg.join("a.js"),
            "import { useA } from './b.js';\n\
             export function ping() { return 'pong'; }\n\
             export default class {}\n\
             [useA()].join(',');\n",
        )
        .unwrap();
        fixture::write(
            pkg.join("b.js"),
            "import { ping } from './a.js';\n\
             export function useA() { return ping(); }\n",
        )
        .unwrap();

        let registry = PackageRegistry::new(&[], std::slice::from_ref(&pkg)).unwrap();
        let bundled = bundle_esm(&registry, &["ui/a.js".to_owned()]).unwrap();
        assert!(bundled.code.contains("pong"), "{}", bundled.code);

        let alloc = Allocator::default();
        let parsed = Parser::new(&alloc, &bundled.code, SourceType::mjs()).parse();
        assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    }
}

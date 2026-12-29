//! Built-in zero-Node ESM dependency tracer and Oxc bundler (`--used` and `--bundle`).

#[cfg(feature = "minify-css")]
mod css;
mod error;
pub(in crate::build) mod link;
mod prune;
pub(in crate::build) mod registry;
mod trace;

#[cfg(feature = "minify-css")]
#[doc(hidden)]
pub use css::minify_css;
pub use error::BundleError;
pub use link::{BundledJs, bundle_esm};
pub use registry::PackageRegistry;

/// One build policy covers both Lit literals and published stylesheets.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::build) enum CssMode {
    Preserve,
    Minify,
}

#[cfg(test)]
mod tests {
    use std::{
        collections::{BTreeMap, BTreeSet},
        path::{Path, PathBuf},
    };

    use graviola::hashing::{Hash as _, Sha256};
    use oxc_allocator::Allocator;
    use oxc_parser::Parser;
    use oxc_semantic::SemanticBuilder;
    use oxc_span::SourceType;
    use rstest::{fixture, rstest};
    use sofi_test_common::fixture;
    use sofi_types::package_name::PackageId;
    use tempfile::TempDir;

    use crate::build::bundle::{
        CssMode,
        error::BundleError,
        link::{BundledJs, Delivery, bundle_entries_with_inputs, bundle_esm, minify_esm},
        registry::{
            PackageRegistry, RegisteredPackage, canonicalize_or_keep, preloaded, registry_resolver,
        },
        trace::trace_graph,
    };

    fn module_paths(registry: &PackageRegistry, entries: &[String]) -> BTreeSet<PathBuf> {
        let arena = Allocator::default();
        trace_graph(&arena, registry, entries.iter().map(String::as_str))
            .unwrap()
            .modules
            .into_iter()
            .map(|module| module.path)
            .collect()
    }

    fn write_pkg_file(pkg: &Path, rel: &str, content: &str) {
        let path = pkg.join(rel);
        drop(fixture::create_dir(path.parent().unwrap()));
        fixture::write(path, content).unwrap();
    }

    fn write_pkg_files(pkg: &Path, files: &[(&str, &str)]) {
        let (): () =
            files.iter().map(|&(rel, content)| write_pkg_file(pkg, rel, content)).collect();
    }

    fn setup_pkg(files: &[(&str, &str)]) -> (TempDir, PathBuf, PackageRegistry) {
        let tmp = tempfile::tempdir().unwrap();
        let pkg = canonicalize_or_keep(tmp.path());
        write_pkg_files(&pkg, files);
        let registry = PackageRegistry::new(&[], std::slice::from_ref(&pkg)).unwrap();
        (tmp, pkg, registry)
    }

    fn bundle_pkg(files: &[(&str, &str)], entries: &[&str]) -> String {
        let (_tmp, _pkg, registry) = setup_pkg(files);
        let owned: Vec<String> = entries.iter().map(|&entry| entry.to_owned()).collect();
        bundle_esm(&registry, &owned).unwrap().code
    }

    fn assert_valid_esm(code: &str) {
        let alloc = Allocator::default();
        let parsed = Parser::new(&alloc, code, SourceType::mjs()).parse();
        assert!(parsed.diagnostics.is_empty(), "{:?}\n{code}", parsed.diagnostics);
    }

    #[test]
    fn component_bundle_guards_disabled_controls_and_preserves_array_values() {
        let (_tmp, _pkg, registry) = setup_pkg(&[
            ("package.json", r#"{"name":"kit"}"#),
            ("index.js", "globalThis.register();"),
        ]);
        let (bundle, _) = bundle_entries_with_inputs(
            &registry,
            ["kit"].into_iter(),
            Delivery::Components(CssMode::Preserve),
        )
        .unwrap();
        assert_valid_esm(&bundle.code);
        let expected = [
            "htmx:configRequest",
            "Object.hasOwn",
            "__proto__",
            ":disabled",
            "Array.isArray",
            ".map(String)",
        ];
        assert!(expected.iter().all(|check| bundle.code.contains(check)), "{}", bundle.code);
    }

    fn assert_only_expected_globals(code: &str) {
        let alloc = Allocator::default();
        let parsed = Parser::new(&alloc, code, SourceType::mjs()).parse();
        assert!(parsed.diagnostics.is_empty(), "{:?}\n{code}", parsed.diagnostics);
        let semantic = SemanticBuilder::new().build(&parsed.program).semantic;
        let unresolved = semantic.scoping().root_unresolved_references();
        assert!(unresolved.contains_key("globalThis"), "{code}");
        assert!(
            unresolved
                .keys()
                .all(|k| matches!(k.as_str(), "Object" | "Map" | "Promise" | "globalThis")),
            "{unresolved:?}\n{code}"
        );
    }

    #[fixture]
    fn browser_exports_pkg() -> (TempDir, PathBuf, PackageRegistry) {
        setup_pkg(&[
            (
                "package.json",
                r#"{
                    "name":"@ui/kit", "module":"module.js", "browser":"browser.js",
                    "exports": {
                        "./button":{"browser":"./browser.js", "default":"./button.js"},
                        "./public/blocked":null, "./public/*":"./*.js"
                    }
                }"#,
            ),
            ("module.js", "export {};"),
            ("browser.js", "export {};"),
            ("button.js", "export {};"),
            ("private.js", "export {};"),
            ("blocked.js", "export {};"),
            ("icon.js", "export {};"),
        ])
    }

    #[rstest]
    #[case::conditional_remap("@ui/kit/button", "browser.js")]
    #[case::pattern("@ui/kit/public/icon", "icon.js")]
    #[case::root_module_fallback("@ui/kit", "module.js")]
    fn registered_exports_allow_browser_access(
        browser_exports_pkg: (TempDir, PathBuf, PackageRegistry),
        #[case] spec: &str,
        #[case] expected: &str,
    ) {
        let (tmp, root, registry) = browser_exports_pkg;
        let files = module_paths(&registry, &[spec.to_owned()]);
        assert_eq!(files, BTreeSet::from([root.join(expected)]));
        drop(tmp);
    }

    #[rstest]
    #[case::private_file("@ui/kit/private.js")]
    #[case::blocked_exact("@ui/kit/public/blocked")]
    fn registered_exports_block_private_and_null_targets(
        browser_exports_pkg: (TempDir, PathBuf, PackageRegistry),
        #[case] spec: &str,
    ) {
        let (tmp, _root, registry) = browser_exports_pkg;
        let error = bundle_esm(&registry, &[spec.to_owned()]).unwrap_err();
        assert!(error.to_string().contains(spec), "{error}");
        drop(tmp);
    }

    #[rstest]
    #[case::blocked_manifest("null", "kit/private.js")]
    #[case::blocked_condition(
        r#"{"./private":{"browser":null,"default":"./private.js"}}"#,
        "kit/private"
    )]
    #[case::blocked_empty_capture(r#"{"./priv*ate":null,"./*":"./*.js"}"#, "kit/private")]
    #[case::deprecated_folder(r#"{"./folder/":"./"}"#, "kit/folder/private.js")]
    fn browser_fallback_does_not_expose_private_files(#[case] exports: &str, #[case] spec: &str) {
        let (_tmp, _pkg, registry) = setup_pkg(&[
            ("package.json", &format!(r#"{{"name":"kit","exports":{exports}}}"#)),
            ("private.js", "export {};"),
        ]);
        let error = bundle_esm(&registry, &[spec.to_owned()]).unwrap_err();
        assert!(error.to_string().contains(spec), "{error}");
    }

    #[cfg(unix)]
    #[rstest]
    #[case::legacy_alias(r#"{"name":"kit"}"#)]
    #[case::exported_alias(r#"{"name":"kit","exports":{"./link":"./link.js"}}"#)]
    fn bare_links_cannot_escape_their_registered_root(#[case] manifest: &str) {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("pkg");
        write_pkg_files(
            tmp.path(),
            &[("pkg/package.json", manifest), ("outside.js", "export {};")],
        );
        fixture::symlink("../outside.js", root.join("link.js")).unwrap();
        let registry = PackageRegistry::new(&[], &[root]).unwrap();
        let err = bundle_esm(&registry, &["kit/link".to_owned()]).unwrap_err();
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
        let root = canonicalize_or_keep(tmp.path());
        let pkg_a = root.join("kit");
        let pkg_b = root.join("lit");
        write_pkg_files(
            &pkg_a,
            &[
                (
                    "package.json",
                    r#"{"name":"@ui/kit","version":"1.0.0","exports":{"./dist/*":"./dist/*"}}"#,
                ),
                (
                    "dist/button.js",
                    "import { html } from 'lit';\n\
                     import def, * as utils from './shared.js';\n\
                     export class UiButton { render() { return html(def + utils.ok); } }\n",
                ),
                ("dist/shared.js", "export * from 'lit/sub';\nexport default \"hi:\";\n"),
                ("dist/unused.js", r#"export const UNUSED_MARKER = "should_never_appear";"#),
            ],
        );
        write_pkg_files(
            &pkg_b,
            &[
                (
                    "package.json",
                    r#"{"name":"lit","version":"3.0.0","exports":{".":"./index.js","./sub":"./sub/ok.js"}}"#,
                ),
                ("index.js", "export function html(s) { return s; }"),
                ("sub/ok.js", r#"export const ok = "ok";"#),
            ],
        );

        let lit_id = PackageId { name: "lit".parse().unwrap(), version: "3.0.0".parse().unwrap() };
        let registry =
            PackageRegistry::new(&[(lit_id, pkg_b.clone())], std::slice::from_ref(&pkg_a)).unwrap();
        let entries = vec!["@ui/kit/dist/button.js".to_owned()];

        let files = module_paths(&registry, &entries);
        assert_eq!(
            files,
            BTreeSet::from([
                pkg_a.join("dist/button.js"),
                pkg_a.join("dist/shared.js"),
                pkg_b.join("index.js"),
                pkg_b.join("sub/ok.js"),
            ])
        );

        let bundled = bundle_esm(&registry, &entries).unwrap();
        let full = data_encoding::HEXLOWER.encode(Sha256::hash(bundled.code.as_bytes()).as_ref());
        assert_eq!(Some(bundled.hash.as_str()), full.get(..12));
        assert_valid_esm(&bundled.code);
        insta::assert_snapshot!("bundle_multi_package_pruned", bundled.code);
    }

    #[test]
    fn browser_bundle_defines_only_global_node_env() {
        let js = bundle_pkg(
            &[
                ("package.json", r#"{"name":"mode-check","main":"index.js"}"#),
                ("index.js", "import './dep.js';"),
                (
                    "dep.js",
                    "if (process.env.NODE_ENV !== 'production') globalThis.devOnly();\n\
                     globalThis.mode = process['env'].NODE_ENV;\n\
                     globalThis.modeOf = process => process.env.NODE_ENV;\n\
                     globalThis.other = () => process.env.OTHER;\n\
                     globalThis.literal = 'process.env.NODE_ENV';\n",
                ),
            ],
            &["mode-check"],
        );
        assert_valid_esm(&js);
        insta::assert_snapshot!("bundle_browser_define_node_env", js);
    }

    #[test]
    fn browser_define_leaves_mutation_targets_alone() {
        let js = minify_esm(
            "process.env.NODE_ENV = next(); observe(process.env.NODE_ENV);\n\
             process.env.NODE_ENV++; delete process.env.NODE_ENV; observe(process.env[key()]);",
        )
        .unwrap();
        assert_valid_esm(&js);
        insta::assert_snapshot!("bundle_browser_define_mutations", js);
    }

    #[test]
    fn dynamic_imports_decode_literals_and_leave_expressions_at_runtime() {
        let (_tmp, pkg, registry) = setup_pkg(&[
            ("package.json", r#"{"name":"ui","version":"1.0.0"}"#),
            (
                "index.js",
                r"
                export const load = () => import('./\x6cazy.js');
                export const computed = name => import('./' + name + '.js');
            ",
            ),
            ("lazy.js", "export const value = 'LAZY_MARKER';"),
        ]);
        let entries = ["ui/index.js".to_owned()];
        let files = module_paths(&registry, &entries);
        assert!(files.contains(&pkg.join("lazy.js")));
        let bundle = bundle_esm(&registry, &entries).unwrap();
        assert!(bundle.code.contains("LAZY_MARKER"));
        let allocator = Allocator::default();
        let parsed = Parser::new(&allocator, &bundle.code, SourceType::mjs()).parse();
        assert_eq!(parsed.module_record.dynamic_imports.len(), 1);
    }

    #[rstest]
    #[case::options("import('./data.json', getOptions());", "data.json", "getOptions()")]
    #[case::parenthesized("import(('./lazy.js'), getOptions());", "lazy.js", "getOptions()")]
    #[case::phase("import.defer('./lazy.js');", "lazy.js", "import.defer(")]
    fn traces_dynamic_imports_but_preserves_options_and_phase_at_runtime(
        #[case] source: &str,
        #[case] dependency: &str,
        #[case] retained: &str,
    ) {
        let (_tmp, pkg, registry) = setup_pkg(&[
            ("package.json", r#"{"name":"ui"}"#),
            ("index.js", source),
            (dependency, "{}"),
        ]);
        let entries = ["ui/index.js".to_owned()];
        let files = module_paths(&registry, &entries);
        assert!(files.contains(&pkg.join(dependency)));
        let js = bundle_esm(&registry, &entries).unwrap().code;
        let allocator = Allocator::default();
        let parsed = Parser::new(&allocator, &js, SourceType::mjs()).parse();
        assert_eq!(parsed.module_record.dynamic_imports.len(), 1);
        assert!(js.contains(retained), "{js}");
    }

    #[rstest]
    #[case::entry("index.js")]
    #[case::manifest("package.json")]
    #[case::resolver_probe("sub/package.json")]
    fn oversized_text_in_bundle_reports_path(#[case] input: &str) {
        let tmp = tempfile::tempdir().unwrap();
        let root = canonicalize_or_keep(tmp.path());
        write_pkg_files(
            &root,
            &[
                ("package.json", r#"{"name":"ui"}"#),
                ("index.js", "import './sub';"),
                ("sub/index.js", ""),
            ],
        );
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
        write_pkg_files(
            pkg,
            &[
                ("package.json", r#"{"name":"ui"}"#),
                ("index.js", "import data from './data.json'; globalThis.data = data;"),
                ("data.json", source),
            ],
        );
        let registry = PackageRegistry::new(&[], &[pkg.to_owned()]).unwrap();
        bundle_esm(&registry, &["ui/index.js".to_owned()])
    }

    #[rstest]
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

    #[rstest]
    #[case::quoted_brackets(r#""\"[{""#)]
    #[case::escaped_slash(r#""\\""#)]
    fn json_module_limits_nesting_but_not_brackets_in_strings(#[case] inner: &str) {
        let tmp = tempfile::tempdir().unwrap();
        let nested = format!("{}{inner}{}", "[".repeat(127), "]".repeat(127));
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
        assert_valid_esm(&code);
        insta::assert_snapshot!("bundle_json_large_exponents", code);
    }

    #[test]
    fn json_module_preserves_data_through_minification() {
        let tmp = tempfile::tempdir().unwrap();
        let source = "\u{feff}{\"__proto__\": [true, null, 2], \"text\": \"a\u{2028}b\u{2029}c\"}";
        let code = bundle_json_module(tmp.path(), source).unwrap().code;
        assert!(!code.contains(['\u{feff}', '\u{2028}', '\u{2029}']), "{code}");
        assert_valid_esm(&code);
        insta::assert_snapshot!("bundle_json_preserves_data", code);
    }

    #[test]
    fn traces_nested_package_entries() {
        let tmp = tempfile::tempdir().unwrap();
        let outer = canonicalize_or_keep(tmp.path());
        let inner = outer.join("child");
        write_pkg_files(
            &outer,
            &[
                ("package.json", r#"{"name":"app"}"#),
                ("index.js", "import 'ui/button.js';"),
                ("child/package.json", r#"{"name":"ui"}"#),
                ("child/button.js", "export const button = 1;"),
            ],
        );
        let registry = PackageRegistry::new(&[], &[outer.clone(), inner.clone()]).unwrap();
        assert_eq!(
            module_paths(&registry, &["app/index.js".to_owned()]),
            BTreeSet::from([outer.join("index.js"), inner.join("button.js")])
        );
    }

    #[test]
    fn wide_graph_shares_one_cyclic_dependency_across_import_kinds() {
        let tmp = tempfile::tempdir().unwrap();
        let pkg = canonicalize_or_keep(tmp.path());
        let branches = (0..64).map(|id| format!("branch{id}.js"));
        let index = branches
            .clone()
            .map(|name| format!("import './{name}';"))
            .collect::<Vec<_>>()
            .join("\n");
        write_pkg_files(
            &pkg,
            &[
                ("package.json", r#"{"name":"ui"}"#),
                ("shared.js", "import './index.js'; globalThis.sharedMarker();"),
                ("index.js", &index),
            ],
        );
        let (): () = branches
            .clone()
            .zip(
                ["import './shared.js';", "import('./shared.js');", "require('./shared.js');"]
                    .into_iter()
                    .cycle(),
            )
            .map(|(name, source)| fixture::write(pkg.join(name), source).unwrap())
            .collect();
        let registry = PackageRegistry::new(&[], std::slice::from_ref(&pkg)).unwrap();
        let entries = ["ui/index.js".to_owned(), "ui/branch0.js".to_owned()];
        let expected = branches
            .chain(["index.js".into(), "shared.js".into()])
            .map(|name| pkg.join(name))
            .collect();
        assert_eq!(module_paths(&registry, &entries), expected);
        let code = bundle_esm(&registry, &entries).unwrap().code;
        assert_eq!(code.matches("sharedMarker").count(), 1, "{code}");
    }

    #[test]
    fn missing_entries_are_skipped_only_by_the_public_registry() {
        let entries = ["missing/button.js".to_owned()];
        let public = PackageRegistry::new(&[], &[]).unwrap();
        assert_eq!(bundle_esm(&public, &entries).unwrap().code, "");

        let locked = preloaded(Vec::new(), BTreeMap::new(), BTreeMap::new()).unwrap();
        let expected =
            "component module `missing/button.js` does not resolve in the locked package set";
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
        let (_tmp, pkg, registry) =
            setup_pkg(&[("package.json", r#"{"name":"ui"}"#), ("broken.js", "const x = ;")]);
        let entries = ["ui/broken.js".to_owned()];
        let files = module_paths(&registry, &entries);
        assert!(files.contains(&pkg.join("broken.js")));
        let err = bundle_esm(&registry, &entries).unwrap_err();
        assert!(matches!(&err, BundleError::Parse { path, .. } if path.ends_with("broken.js")));
        assert!(
            err.to_string().contains("failed to parse") && err.to_string().contains("broken.js"),
            "{err}"
        );
    }

    #[rstest]
    fn local_imports_require_a_registered_owner(
        #[values(".", "..", "/entry.js", "#alias")] specifier: &str,
    ) {
        let registry = PackageRegistry::new(&[], &[]).unwrap();
        let err = registry
            .resolve_from_file(&registry_resolver(&registry), Path::new("entry.js"), specifier)
            .unwrap_err();
        assert!(err.to_string().contains("outside registered packages"), "{err}");
    }

    #[rstest]
    fn non_local_specifiers_without_owner_return_none(
        #[values(".hidden/entry.js", r"..\entry.js")] specifier: &str,
    ) {
        let registry = PackageRegistry::new(&[], &[]).unwrap();
        let resolved = registry
            .resolve_from_file(&registry_resolver(&registry), Path::new("entry.js"), specifier)
            .unwrap();
        assert_eq!(resolved, None);
    }

    #[test]
    fn rejects_relative_traversal_and_unresolved_static_specifiers() {
        let tmp = tempfile::tempdir().unwrap();
        let pkg = tmp.path().join("pkg");
        write_pkg_files(
            tmp.path(),
            &[
                ("outside.js", "export const SECRET = 1;"),
                (
                    "pkg/package.json",
                    r#"{"name":"ui","version":"1.0.0","exports":{"./index.js":"./index.js"}}"#,
                ),
                ("pkg/index.js", "import '../outside.js'; export const ok = 1;"),
            ],
        );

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
        let code = bundle_pkg(
            &[
                (
                    "package.json",
                    r#"{"name":"ui","version":"1.0.0","exports":{"./a.js":"./a.js","./b.js":"./b.js"}}"#,
                ),
                (
                    "a.js",
                    "import { useA } from './b.js';\n\
                     export function ping() { return 'pong'; }\n\
                     export default class {}\n\
                     [useA()].join(',');\n",
                ),
                (
                    "b.js",
                    "import { ping } from './a.js';\n\
                     export function useA() { return ping(); }\n",
                ),
            ],
            &["ui/a.js"],
        );
        assert_valid_esm(&code);
        insta::assert_snapshot!("bundle_anon_default_asi_cycle", code);
    }

    #[test]
    fn live_bindings_preserve_mutated_exports_default_and_indirect_calls() {
        let code = bundle_pkg(
            &[
                ("package.json", r#"{"name":"ui"}"#),
                (
                    "counter.js",
                    "export let count = 1;\n\
                     export function inc() { count += 1; }\n\
                     export function receiver() { return this; }\n\
                     export default 'def-val';\n",
                ),
                (
                    "index.js",
                    "import def, { count, inc, receiver } from './counter.js';\n\
                     globalThis.first = [def, count];\n\
                     inc();\n\
                     globalThis.second = [count, receiver()];\n",
                ),
            ],
            &["ui/index.js"],
        );
        assert_only_expected_globals(&code);
        insta::assert_snapshot!("bundle_live_bindings_mutations_and_indirect_calls", code);
    }

    #[test]
    fn live_bindings_support_export_before_import_shorthand_writes_and_shadowing() {
        let code = bundle_pkg(
            &[
                ("package.json", r#"{"name":"ui"}"#),
                ("a.js", "export let x = 10; export function bump() { x = 20; }\n"),
                ("reexport.js", "export { x };\nimport { x } from './a.js';\n"),
                (
                    "index.js",
                    "import { x, bump } from './a.js';\n\
                     import { x as reX } from './reexport.js';\n\
                     function shadowed(x) { return x + 1; }\n\
                     globalThis.out = [{ x }, reX, shadowed(5)];\n\
                     bump();\n\
                     globalThis.failAssign = () => { x = 99; };\n\
                     globalThis.failDestructure = obj => { ({ x } = obj); };\n",
                ),
            ],
            &["ui/index.js"],
        );
        assert_only_expected_globals(&code);
        insta::assert_snapshot!("bundle_live_bindings_reexport_shorthand_and_shadowing", code);
    }

    #[test]
    fn dynamic_import_uses_deferred_microtask_helper_and_tree_shakes_when_unused() {
        let (_tmp, _pkg, registry) = setup_pkg(&[
            ("package.json", r#"{"name":"ui"}"#),
            ("lazy.js", "export const value = 'LAZY_DEFERRED';"),
            (
                "index.js",
                "const Promise = { resolve() { throw new Error('shadowed'); } };\n\
                 export const load = () => import('./lazy.js');\n",
            ),
            ("static.js", "export const ok = 1;"),
        ]);

        let dynamic_code = bundle_esm(&registry, &["ui/index.js".to_owned()]).unwrap().code;
        let alloc = Allocator::default();
        let parsed = Parser::new(&alloc, &dynamic_code, SourceType::mjs()).parse();
        assert!(parsed.diagnostics.is_empty(), "{:?}\n{dynamic_code}", parsed.diagnostics);
        assert!(parsed.module_record.dynamic_imports.is_empty(), "{dynamic_code}");
        insta::assert_snapshot!("bundle_dynamic_import_deferred", dynamic_code);

        let static_code = bundle_esm(&registry, &["ui/static.js".to_owned()]).unwrap().code;
        insta::assert_snapshot!("bundle_dynamic_import_tree_shaken", static_code);
    }

    #[test]
    fn deep_module_chain_traces_bundles_and_unwinds_errors_without_stack_overflow() {
        let tmp = tempfile::tempdir().unwrap();
        let pkg = canonicalize_or_keep(tmp.path());
        fixture::write(pkg.join("package.json"), r#"{"name":"deep"}"#).unwrap();
        let depth = 2500_usize;
        write_deep_chain(&pkg, depth);
        let leaf = pkg.join(format!("m{}.js", depth - 1));
        fixture::write(&leaf, "export const v = 'DEEP_CHAIN_LEAF';\n").unwrap();

        let registry = PackageRegistry::new(&[], std::slice::from_ref(&pkg)).unwrap();
        let entries = ["deep/m0.js".to_owned()];
        let files = module_paths(&registry, &entries);
        assert_eq!(files.len(), depth);
        let code = bundle_esm(&registry, &entries).unwrap().code;
        assert!(code.contains("DEEP_CHAIN_LEAF"));
        assert_valid_esm(&code);

        fixture::write(leaf, "import './missing.js';\n").unwrap();
        let err = bundle_esm(&registry, &entries).unwrap_err();
        assert!(matches!(err, BundleError::Resolve(_)), "{err}");
        assert!(err.to_string().contains("missing.js"), "{err}");
    }

    fn write_deep_chain(pkg: &Path, depth: usize) {
        let (): () = (0..depth - 1).map(|idx| write_chain_hop(pkg, idx)).collect();
    }

    fn write_chain_hop(pkg: &Path, idx: usize) {
        let next = idx + 1;
        fixture::write(
            pkg.join(format!("m{idx}.js")),
            format!("export {{ v }} from './m{next}.js';\n"),
        )
        .unwrap();
    }

    #[test]
    fn prunes_unused_exports_inside_reached_module_and_keeps_side_effects() {
        let code = bundle_pkg(
            &[
                ("package.json", r#"{"name":"ui"}"#),
                (
                    "util.js",
                    "globalThis.__ran = 1;\n\
                     export function used() { return 'USED_OK'; }\n\
                     export function unusedHeavyMarker() { return 'UNUSED_HEAVY_MARKER'; }\n\
                     export class UnusedClassMarker {}\n\
                     export const UNUSED_CONST = 'UNUSED_CONST_MARKER';\n\
                     export default { marker: 'UNUSED_DEFAULT_MARKER' };\n",
                ),
                (
                    "anon.js",
                    "const keep = 1;\n\
                     export function ok() { return keep; }\n\
                     export default function() { return 'UNUSED_ANON_FN_MARKER'; }\n",
                ),
                (
                    "index.js",
                    "import { used } from './util.js';\n\
                     import { ok } from './anon.js';\n\
                     export const out = used() + ':' + ok();\n",
                ),
            ],
            &["ui/index.js"],
        );
        assert_valid_esm(&code);
        insta::assert_snapshot!("bundle_prunes_unused_exports_keeps_side_effects", code);
    }

    #[rstest]
    #[case::pkg_side_effects_false(
        "bundle_barrel_pkg_side_effects_false",
        r#"{"name":"ui","sideEffects":false}"#,
        "globalThis.SIDE_EFFECT_MARKER = 1;\nexport function unused() { return 'UNUSED_PKG_PURE'; }\n"
    )]
    #[case::ast_pure_without_manifest_flag(
        "bundle_barrel_ast_pure",
        r#"{"name":"ui"}"#,
        "class Base {}\n\
         export class PureUnused extends Base {}\n\
         export function pureUnusedFn() { return 'AST_PURE_UNUSED'; }\n\
         export const PURE_CONST = 'AST_PURE_CONST';\n\
         export default class {}\n"
    )]
    #[case::ast_impure_custom_elements_define(
        "bundle_barrel_ast_impure_custom_elements",
        r#"{"name":"ui"}"#,
        "customElements.define('x-side', class extends HTMLElement {});\n\
         export function unusedExport() { return 'IMPURE_UNUSED_EXPORT'; }\n"
    )]
    fn barrel_compacts_unused_modules_with_side_effects_false_or_pure_ast(
        #[case] snap: &str,
        #[case] manifest: &str,
        #[case] unused_src: &str,
    ) {
        let (_tmp, pkg, registry) = setup_pkg(&[
            ("package.json", manifest),
            ("used.js", "export function used() { return 'BARREL_USED'; }\n"),
            ("unused.js", unused_src),
            ("barrel.js", "export { used } from './used.js';\nexport * from './unused.js';\n"),
            ("index.js", "import { used } from './barrel.js';\nexport const result = used();\n"),
        ]);
        let entries = ["ui/index.js".to_owned()];
        // The graph includes reexports before tree shaking.
        let files = module_paths(&registry, &entries);
        assert!(files.contains(&pkg.join("unused.js")));

        let code = bundle_esm(&registry, &entries).unwrap().code;
        assert_valid_esm(&code);
        insta::assert_snapshot!(snap, code);
    }

    #[test]
    fn star_and_reexport_barrels_and_dead_export_pure_imports_are_pruned() {
        let code = bundle_pkg(
            &[
                ("package.json", r#"{"name":"ui"}"#),
                ("a.js", "export const fromA = 'FROM_A';\n"),
                ("b.js", "export const fromB = 'FROM_B_UNUSED';\n"),
                ("c.js", "export const fromC = 'FROM_C_UNUSED';\n"),
                (
                    "dead_consumer.js",
                    "import { fromC } from './c.js';\n\
                     export function alive() { return 'ALIVE_OK'; }\n\
                     export function dead() { return fromC; }\n",
                ),
                (
                    "reexport.js",
                    "import { fromA } from './a.js';\n\
                     import { fromB } from './b.js';\n\
                     export { fromA, fromB };\n\
                     export * from './b.js';\n",
                ),
                (
                    "index.js",
                    "import { fromA } from './reexport.js';\n\
                     import { alive } from './dead_consumer.js';\n\
                     export const value = fromA + ':' + alive();\n",
                ),
            ],
            &["ui/index.js"],
        );
        assert_valid_esm(&code);
        insta::assert_snapshot!("bundle_star_reexport_barrel_pruned", code);
    }

    #[test]
    fn cascade_tree_shaking_prunes_transitive_pure_dependencies() {
        let code = bundle_pkg(
            &[
                ("package.json", r#"{"name":"ui"}"#),
                ("d.js", "export const fromD = 'FROM_D_CASCADE';\n"),
                (
                    "c.js",
                    "import { fromD } from './d.js';\n\
                     export function fromC() { return fromD + '_C'; }\n",
                ),
                (
                    "consumer.js",
                    "import { fromC } from './c.js';\n\
                     export function alive() { return 'LIVE_BRANCH'; }\n\
                     export function dead() { return fromC(); }\n",
                ),
                (
                    "index.js",
                    "import { alive } from './consumer.js';\n\
                     globalThis.out = alive();\n",
                ),
            ],
            &["ui/index.js"],
        );
        assert_valid_esm(&code);
        insta::assert_snapshot!("bundle_cascade_tree_shaking", code);
    }

    #[test]
    fn side_effects_globs_and_node_modules_boundary_respect_package_root() {
        let (_tmp, pkg, registry) = setup_pkg(&[
            ("package.json", r#"{"name":"ui","sideEffects":["*.css","./src/init.js"]}"#),
            ("styles.css", "body {}"),
            ("sub/theme.css", "a {}"),
            ("sub/init.js", "export const sub = 1;"),
            ("node_modules/nested/pure.js", "export const n = 1;"),
            ("src/pure.js", "export const used = 'GLOB_USED';"),
            (
                "src/dead_pure.js",
                "globalThis.DEAD_PURE = 1;\nexport const unused = 'DEAD_PURE_MARKER';\n",
            ),
            (
                "src/init.js",
                "globalThis.INIT_KEPT = 1;\nexport const initMarker = 'UNUSED_INIT_MARKER';\n",
            ),
            (
                "barrel.js",
                "export { used } from './src/pure.js';\n\
                 export { unused } from './src/dead_pure.js';\n\
                 export { initMarker } from './src/init.js';\n",
            ),
            ("index.js", "import { used } from './barrel.js';\nexport const out = used();\n"),
        ]);

        assert!(!registry.is_package_side_effect_free(&pkg.join("styles.css")));
        assert!(!registry.is_package_side_effect_free(&pkg.join("sub/theme.css")));
        assert!(!registry.is_package_side_effect_free(&pkg.join("src/init.js")));
        assert!(registry.is_package_side_effect_free(&pkg.join("sub/init.js")));
        assert!(registry.is_package_side_effect_free(&pkg.join("src/pure.js")));
        assert!(!registry.is_package_side_effect_free(&pkg.join("node_modules/nested/pure.js")));

        let code = bundle_esm(&registry, &["ui/index.js".to_owned()]).unwrap().code;
        assert_valid_esm(&code);
        insta::assert_snapshot!("bundle_side_effects_globs", code);
    }

    #[rstest]
    #[case::missing(r#"{"name":"ui"}"#, false)]
    #[case::enabled(r#"{"name":"ui","sideEffects":true}"#, false)]
    #[case::empty(r#"{"name":"ui","sideEffects":[]}"#, true)]
    #[case::invalid_list(r#"{"name":"ui","sideEffects":["*.css",false]}"#, false)]
    #[case::invalid_shape(r#"{"name":"ui","sideEffects":{"glob":"*.css"}}"#, false)]
    #[case::anchored(r#"{"name":"ui","sideEffects":["./init.js"]}"#, true)]
    #[case::basename(r#"{"name":"ui","sideEffects":["init.js"]}"#, false)]
    fn honors_side_effects_for_nested_modules(#[case] json: &str, #[case] free: bool) {
        let (_tmp, pkg, registry) = setup_pkg(&[("package.json", json)]);
        assert!(registry.by_name.contains_key("ui"));
        assert_eq!(registry.is_package_side_effect_free(&pkg.join("sub/init.js")), free);
    }

    #[test]
    fn selection_and_bundling_share_the_registered_manifest() {
        let (_tmp, root, registry) = setup_pkg(&[
            (
                "package.json",
                r#"{
                "name":"kit", "customElements":"dist/elements.json", "sideEffects":false,
                "exports":{
                    "./widget":{"default":"./dist/first.js","browser":"./dist/second.js"},
                    "./alias":"./dist/first.js"
                }
            }"#,
            ),
            (
                "dist/elements.json",
                r#"{"modules":[{"path":"first.js","declarations":[
                {"name":"Widget","customElement":true,"tagName":"x-widget"}
            ]}]}"#,
            ),
            ("dist/first.js", "export {};"),
        ]);
        write_pkg_file(&root, "package.json", r#"{"name":"new","sideEffects":true,"exports":{}}"#);
        let entries = crate::maud::Elements::new(root.join("dist/elements.json"))
            .package_registry(&registry)
            .selected_module_specifiers()
            .unwrap();
        assert_eq!(entries, ["kit/widget"]);
        let files = module_paths(&registry, &entries);
        assert_eq!(files, BTreeSet::from([root.join("dist/first.js")]));
        assert!(registry.is_package_side_effect_free(&root.join("dist/first.js")));
    }

    #[test]
    fn resolved_package_uses_one_snapshot_for_side_effects_and_exports() {
        let tmp = tempfile::tempdir().unwrap();
        let pkg = canonicalize_or_keep(tmp.path());
        write_pkg_files(
            &pkg,
            &[
                ("package.json", r#"{"name":"pin","sideEffects":true,"exports":{}}"#),
                ("first.js", "export {};"),
            ],
        );
        let bytes = br#"{"name":"pin","sideEffects":false,"exports":{"./widget":{"default":"./first.js","browser":"./second.js"}}}"#.to_vec();
        let manifest = serde_json::from_slice(&bytes).unwrap();
        let registered = RegisteredPackage::resolved(&pkg, manifest, bytes);
        let pin_name: sofi_types::package_name::PackageName = "pin".parse().unwrap();
        let registry =
            preloaded(Vec::new(), BTreeMap::from([(pin_name, registered)]), BTreeMap::new())
                .unwrap();
        assert!(registry.is_package_side_effect_free(&pkg.join("any.js")));
        let files = module_paths(&registry, &["pin/widget".into()]);
        assert_eq!(files, BTreeSet::from([pkg.join("first.js")]));
    }
}

//! The import map a browser needs to load the library's modules and the
//! packages they import, without a bundler.

use std::{collections::BTreeMap, path::PathBuf};

use serde_json::Value;

use sofi_types::{
    codegen::Error,
    exports::{BROWSER, PackagePath, browser_entry, export_target},
    import_base::ImportBase,
    package_json::{PackageJson, shipped_browser_plan},
    package_name::PackageName,
    pin::{Pin, Pins},
    range::Version,
};

/// An import map: bare specifier (or prefix ending in `/`) to URL.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Entries(BTreeMap<String, String>);

/// An import map combining borrowed dependency entries with the library's own entries.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ImportMap<'a> {
    dependencies: Option<&'a Entries>,
    library: BTreeMap<String, String>,
}

impl ImportMap<'_> {
    /// The map as the JSON an `importmap` script holds, safe inside HTML.
    pub(crate) fn json(&self) -> String {
        serde_json::json!({ "imports": self.entries() }).to_string().replace('<', "\\u003c")
    }

    /// Resolves `specifier` using import map rules (exact match first,
    /// then longest trailing-`/` prefix match).
    pub(in crate::plan) fn resolve_url(&self, specifier: &str) -> Option<String> {
        self.lookup(specifier).cloned().or_else(|| resolve_longest_prefix(self, specifier))
    }

    fn lookup(&self, key: &str) -> Option<&String> {
        self.library.get(key).or_else(|| self.dependencies?.0.get(key))
    }

    /// Maps only `module_specifiers` to `bundle_url`: the bundle already
    /// holds every dependency, so the browser resolves just the entries.
    pub(in crate::plan) fn bundle<'a>(
        bundle_url: &str,
        module_specifiers: impl Iterator<Item = &'a str>,
    ) -> Self {
        let library = module_specifiers
            .filter(|spec| !spec.is_empty())
            .map(|spec| (spec.to_owned(), bundle_url.to_owned()))
            .collect();
        Self { dependencies: None, library }
    }

    // Library entries come last: both collect and max_by_key keep the last tie.
    fn mappings(&self) -> impl Iterator<Item = (&str, &str)> {
        self.dependencies
            .into_iter()
            .flat_map(|deps| deps.0.iter())
            .chain(self.library.iter())
            .map(|(specifier, url)| (specifier.as_str(), url.as_str()))
    }

    fn entries(&self) -> BTreeMap<&str, &str> {
        self.mappings().collect()
    }

    fn scan_prefixes(&self, specifier: &str) -> Option<String> {
        self.mappings()
            .filter(|(key, _)| key.ends_with('/'))
            .filter_map(|(key, base)| Some((key.len(), base, specifier.strip_prefix(key)?)))
            .max_by_key(|(len, ..)| *len)
            .map(|(_, base, rest)| format!("{base}{rest}"))
    }
}

fn resolve_longest_prefix(map: &ImportMap<'_>, specifier: &str) -> Option<String> {
    // A single scan is cheap for tiny maps. Otherwise try the longest
    // candidates first, excluding the exact key already checked. Cap the
    // probes so slash-heavy paths cannot trigger quadratic comparisons.
    const MAX_PROBES: usize = 8;
    if map.library.len() <= 4 && map.dependencies.is_none_or(|deps| deps.0.len() <= 4) {
        return map.scan_prefixes(specifier);
    }
    let shorter = specifier.strip_suffix('/').unwrap_or(specifier);
    let mut slashes = shorter.rmatch_indices('/');
    slashes
        .by_ref()
        .take(MAX_PROBES)
        .find_map(|(slash, _)| {
            let (key, rest) = specifier.split_at_checked(slash.checked_add(1)?)?;
            map.lookup(key).map(|base| format!("{base}{rest}"))
        })
        .or_else(|| slashes.next().and_then(|_| map.scan_prefixes(specifier)))
}

/// The import map of a library's non-dev dependencies, and the base the map
/// of the library itself uses.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct DependencyImports {
    pub(crate) base: ImportBase,
    pub(crate) dependencies: Entries,
    /// The files the map was built from: the cached package.json files, so a
    /// build script reruns when one changes.
    pub(crate) read_files: Vec<PathBuf>,
}

impl DependencyImports {
    /// The entries of every package of `pins` that `read` finds the
    /// package.json of, with its path (self-hosted); the prefix entry covers
    /// subpaths such as `lit/decorators.js`.
    pub(crate) fn from_pins(
        pins: &Pins,
        read: impl Fn(&PackageName, &Pin) -> Result<Option<CachedPackage>, Error>,
        base: ImportBase,
    ) -> Result<Self, Error> {
        let (read_files, entries): (Vec<_>, Vec<_>) = pins
            .iter()
            .map(|(name, pin)| Ok(package_entries(&base, read(name, pin)?, name, &pin.version)))
            .collect::<Result<_, Error>>()?;
        Ok(Self {
            base,
            dependencies: Entries(entries.into_iter().flatten().collect()),
            read_files: read_files.into_iter().flatten().collect(),
        })
    }

    /// The dependencies and the library itself: its name at its entry and
    /// each of `specifiers` that names one of its exports at the built file
    /// `exports` maps it to.
    pub(crate) fn with_library<'a>(
        &self,
        package_json: &Value,
        specifiers: impl Iterator<Item = &'a str>,
    ) -> ImportMap<'_> {
        let named = package_json
            .get("name")
            .and_then(Value::as_str)
            .and_then(|raw| raw.parse::<PackageName>().ok());
        let version = package_json
            .get("version")
            .and_then(Value::as_str)
            .and_then(|raw| Version::parse(raw).ok());
        let base = &self.base;
        let library = named
            .zip(version)
            .map(|pair| library_entries(base, pair, package_json, specifiers))
            .unwrap_or_default();
        ImportMap { dependencies: Some(&self.dependencies), library }
    }
}

/// A package of the cache as the caller read it: where its package.json is,
/// the document, and the files the package ships, as paths inside it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CachedPackage {
    pub(crate) package_json: PathBuf,
    pub(crate) json: Value,
    pub(crate) files: Vec<PathBuf>,
}

/// The path of the package.json of `name` at `version` when it was cached,
/// and the package's entries: its bare name, concrete browser exports, and
/// its `name/` prefix. A package with nothing a browser loads gets none,
/// as `sofi vendor` copies none of it.
fn package_entries(
    base: &ImportBase,
    package: Option<CachedPackage>,
    name: &PackageName,
    version: &Version,
) -> (Option<PathBuf>, Vec<(String, String)>) {
    let package_url = base.package(name.as_str(), &version.to_string());
    let prefix = (format!("{name}/"), format!("{package_url}/"));
    let Some(package) = package else { return (None, vec![prefix]) };
    let browser = browser_fields(package.json);
    let plan = shipped_browser_plan(&browser, &package.files, &[]);
    if plan.shipped_files.is_empty() && plan.entry.is_none() {
        return (Some(package.package_json), Vec::new());
    }
    let subpaths = plan
        .subpath_exports
        .into_iter()
        .map(|(subpath, target)| (format!("{name}/{subpath}"), format!("{package_url}/{target}")));
    let entries = plan
        .entry
        .map(|entry| (name.to_string(), format!("{package_url}/{entry}")))
        .into_iter()
        .chain(subpaths)
        .chain([prefix])
        .collect();
    (Some(package.package_json), entries)
}

fn json_string(value: Value) -> Option<String> {
    if let Value::String(text) = value { Some(text) } else { None }
}

fn browser_fields(value: Value) -> PackageJson {
    match value {
        Value::Object(mut obj) => {
            let module = obj.remove("module").and_then(json_string);
            let main = obj.remove("main").and_then(json_string);
            let exports = obj.remove("exports");
            PackageJson { exports, module, main, ..PackageJson::default() }
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Array(_) => {
            PackageJson::default()
        }
    }
}

/// The entries of the library `name` at `version`: each of `specifiers`
/// that names one of its exports, then its name at its entry.
fn library_entries<'a>(
    base: &ImportBase,
    (name, version): (PackageName, Version),
    package_json: &Value,
    specifiers: impl Iterator<Item = &'a str>,
) -> BTreeMap<String, String> {
    let (name, version) = (name.as_str(), version.to_string());
    let package = base.package(name, &version);
    let url = |target: PackagePath| format!("{package}/{target}");
    let export = |subpath: &str| {
        safe_url_target(subpath.strip_prefix('/')?)?;
        safe_url_target(&export_file(subpath, package_json)?).map(url)
    };
    let entry =
        safe_url_target(&browser_entry(package_json)).map(|target| (name.to_owned(), url(target)));
    specifiers
        .filter_map(|s| {
            let subpath = s.strip_prefix(name).filter(|rest| rest.starts_with('/'))?;
            export(subpath).map(|target| (s.to_owned(), target))
        })
        .chain(entry)
        .collect()
}

fn safe_url_target(raw: &str) -> Option<PackagePath> {
    raw.parse::<PackagePath>().ok().filter(PackagePath::is_url_verbatim)
}

/// The built file `subpath` of the library (not its bare name) maps to.
fn export_file(subpath: &str, package_json: &Value) -> Option<String> {
    let subpath = format!(".{subpath}");
    match package_json.get("exports") {
        Some(exports) => export_target(exports, &subpath, BROWSER),
        None => Some(subpath),
    }
}

#[cfg(test)]
mod tests {
    use rstest::rstest;
    use serde_json::{Value, json};
    use std::{
        collections::BTreeMap,
        path::{Path, PathBuf},
    };

    use crate::plan::import_map::{
        CachedPackage, DependencyImports, Entries, ImportMap, package_entries,
    };
    use sofi_types::{
        import_base::{ImportBase, ImportBaseProblem},
        package_name::PackageName,
        pin::{Pin, Pins},
    };

    /// The package.json and the other files of each package of a cache.
    fn packages() -> Vec<(&'static str, Value, &'static [&'static str])> {
        vec![
            (
                "lit",
                json!({ "exports": { ".": { "types": "./i.d.ts", "default": "./index.js" } } }),
                &["index.js", "i.d.ts"][..],
            ),
            ("@lit/shim", json!({ "main": "./shim.js" }), &["shim.js"]),
            (
                "@types/tiny",
                json!({
                    "types": "./index.d.ts",
                    "exports": { ".": { "types": "./index.d.ts" }, "./package.json": "./package.json" },
                }),
                &["index.d.ts"],
            ),
            ("@material/web", json!({ "name": "@material/web" }), &["button/filled-button.js"]),
            ("gone", json!({ "main": "./gone.js" }), &["other.js"]),
        ]
    }

    fn cached_package((name, json, files): (&str, Value, &[&str])) -> CachedPackage {
        CachedPackage {
            package_json: Path::new("/cache").join(name).join("package.json"),
            json,
            files: files.iter().chain(&["package.json"]).map(PathBuf::from).collect(),
        }
    }

    fn imports_from_cache(pins: &Pins) -> DependencyImports {
        let cache: BTreeMap<_, _> =
            packages().into_iter().map(|package| (package.0, cached_package(package))).collect();
        DependencyImports::from_pins(
            pins,
            |name, _| Ok(cache.get(name.as_str()).cloned()),
            ImportBase::default(),
        )
        .unwrap()
    }

    #[rstest]
    #[case::library_exact("kit", Some("/lib"))]
    #[case::dependency_exact_beats_library_prefix("kit/main", Some("/main"))]
    #[case::library_wins_prefix_tie("kit/item", Some("/lib/item"))]
    #[case::longer_dependency_prefix("kit/sub/item", Some("/nested/item"))]
    #[case::longer_library_prefix("kit/sub/ui/item", Some("/ui/item"))]
    #[case::unmapped_sibling("kit-x/item", None)]
    fn resolves_across_both_maps(#[case] specifier: &str, #[case] expected: Option<&str>) {
        let dependencies = Entries(BTreeMap::from([
            ("kit".into(), "/dep".into()),
            ("kit/".into(), "/dep/".into()),
            ("kit/main".into(), "/main".into()),
            ("kit/sub/".into(), "/nested/".into()),
        ]));
        let map = ImportMap {
            dependencies: Some(&dependencies),
            library: BTreeMap::from([
                ("kit".into(), "/lib".into()),
                ("kit/".into(), "/lib/".into()),
                ("kit/sub/ui/".into(), "/ui/".into()),
            ]),
        };
        assert_eq!(map.resolve_url(specifier).as_deref(), expected);
    }

    #[rstest]
    #[case::tiny(0)]
    #[case::many_exports(1024)]
    fn resolution_matches_a_full_scan(#[case] extra: usize) {
        let dependencies = Entries(
            (0..extra)
                .map(|n| (format!("kit/export{n}"), format!("/export{n}")))
                .chain([
                    ("kit/".into(), "/dep/".into()),
                    ("kit//雪/".into(), "/snow/".into()),
                    ("kit//雪/main".into(), "/main".into()),
                ])
                .collect(),
        );
        let map = ImportMap {
            dependencies: Some(&dependencies),
            library: BTreeMap::from([
                ("kit/".into(), "/lib/".into()),
                ("kit///".into(), "/three/".into()),
                ("/".into(), "/root/".into()),
            ]),
        };
        let deep = "/".repeat(16_384);
        for specifier in [
            "",
            "kit",
            "kit/",
            "kit//",
            "kit////",
            "kit//雪/",
            "kit//雪/main",
            "kit//雪/🌨?path=a/b#雪",
            "/x",
            "missing/path",
            &format!("kit{deep}end"),
            &format!("kit/sub{deep}"),
            &format!("missing{deep}"),
        ] {
            let expected = map
                .mappings()
                .filter(|(key, _)| *key == specifier || key.ends_with('/'))
                .filter_map(|(key, base)| Some((key.len(), base, specifier.strip_prefix(key)?)))
                .max_by_key(|(len, ..)| *len)
                .map(|(_, base, rest)| format!("{base}{rest}"));
            assert_eq!(map.resolve_url(specifier), expected, "{specifier}");
        }
    }

    /// The pins of the packages at the `versions` given as `name@version`.
    fn pins(versions: &[(&str, &str)]) -> Pins {
        versions.iter().map(|(name, version)| pin(name, version)).collect()
    }

    fn pin(name: &str, version: &str) -> (PackageName, Pin) {
        let pin =
            Pin { version: version.parse().unwrap(), integrity: "sha512-AQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==".parse().unwrap() };
        (name.parse().unwrap(), pin)
    }

    fn fixture_pins() -> Pins {
        pins(&[("lit", "3.3.1"), ("@lit/shim", "1.0.0"), ("missing", "2.0.0")])
    }

    fn library() -> Value {
        json!({
            "name": "@ui/kit",
            "version": "0.0.0",
            "exports": {
                ".": { "import": "./dist/index.js" },
                "./*.js": { "import": "./dist/src/*.js" },
            },
        })
    }

    fn map(imports: &DependencyImports, specifiers: &[&str]) -> BTreeMap<String, String> {
        imports
            .with_library(&library(), specifiers.iter().copied())
            .entries()
            .into_iter()
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .collect()
    }

    fn pairs(map: &BTreeMap<String, String>) -> Vec<(&str, &str)> {
        map.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect()
    }

    #[test]
    fn a_self_hosted_map_points_each_package_at_its_entry_file() {
        let imports = imports_from_cache(&fixture_pins());
        assert_eq!(
            pairs(&map(&imports, &[])),
            [
                ("@lit/shim", "/vendor/@lit/shim@1.0.0/shim.js"),
                ("@lit/shim/", "/vendor/@lit/shim@1.0.0/"),
                ("@ui/kit", "/vendor/@ui/kit@0.0.0/dist/index.js"),
                ("lit", "/vendor/lit@3.3.1/index.js"),
                ("lit/", "/vendor/lit@3.3.1/"),
                ("missing/", "/vendor/missing@2.0.0/"),
            ]
        );
    }

    #[test]
    fn a_dependency_maps_exact_browser_exports_to_served_files() {
        let name = "@floating-ui/utils";
        let pins = pins(&[(name, "0.2.12")]);
        let json = json!({
            "exports": {
                ".": "./dist/index.mjs",
                "./dom": {
                    "types": "./dist/dom.d.ts",
                    "require": "./dist/dom.cjs",
                    "import": { "default": "./dist/dom.mjs" }
                },
                "./platform/client": { "browser": "./dist/client.js" },
                "./dist/client.js": "./dist/client.js",
                "./missing": "./dist/missing.js",
                "./declaration": "./dist/dom.d.ts",
                "./wild/*": "./dist/client.js",
                "./folder/": "./dist/client.js",
                "./outside": "./%2e%2e/client.js",
                "./directory": "./dist/client.js/",
                "./fragment": "./dist/client#.js"
            }
        });
        let files = [
            "dist/index.mjs",
            "dist/dom.mjs",
            "dist/dom.cjs",
            "dist/dom.d.ts",
            "dist/client.js",
            "%2e%2e/client.js",
            "dist/client#.js",
        ];
        let read =
            |_: &PackageName, _: &Pin| Ok(Some(cached_package((name, json.clone(), &files))));

        let imports = DependencyImports::from_pins(&pins, read, ImportBase::default()).unwrap();

        assert_eq!(
            pairs(&imports.dependencies.0),
            [
                ("@floating-ui/utils", "/vendor/@floating-ui/utils@0.2.12/dist/index.mjs"),
                ("@floating-ui/utils/", "/vendor/@floating-ui/utils@0.2.12/"),
                ("@floating-ui/utils/dom", "/vendor/@floating-ui/utils@0.2.12/dist/dom.mjs"),
                (
                    "@floating-ui/utils/platform/client",
                    "/vendor/@floating-ui/utils@0.2.12/dist/client.js"
                ),
            ]
        );
    }

    #[test]
    fn wildcard_exports_map_shipped_files_through_the_most_specific_export() {
        let json = json!({"exports": {
            ".": "./entry",
            "./*": {"import": "./dist/*.js"},
            "./alias/*": "./dist/*.js",
            "./pair/*": "./paired/*/index-*.js",
            "./hidden": null,
            "./alt": "./missing.js"
        }});
        let package = cached_package((
            "kit",
            json,
            &[
                "entry",
                "dist/button.js",
                "dist/hidden.js",
                "dist/alt.js",
                "paired/card/index-card.js",
            ],
        ));
        let (_, entries) = package_entries(
            &ImportBase::default(),
            Some(package),
            &"kit".parse().unwrap(),
            &"1.0.0".parse().unwrap(),
        );
        let mapped: BTreeMap<_, _> = entries.into_iter().collect();
        assert_eq!(mapped.get("kit").map(String::as_str), Some("/vendor/kit@1.0.0/entry"));
        assert_eq!(mapped.get("kit/button"), mapped.get("kit/alias/button"));
        assert_eq!(
            mapped.get("kit/button").map(String::as_str),
            Some("/vendor/kit@1.0.0/dist/button.js")
        );
        assert_eq!(
            mapped.get("kit/pair/card").map(String::as_str),
            Some("/vendor/kit@1.0.0/paired/card/index-card.js")
        );
        assert!(!mapped.contains_key("kit/hidden"));
        assert!(!mapped.contains_key("kit/alt"));
    }

    #[test]
    fn a_package_without_javascript_gets_no_entry() {
        let pins = pins(&[("@types/tiny", "1.0.0"), ("@lit/shim", "1.0.0")]);
        let imports = imports_from_cache(&pins);
        assert_eq!(
            pairs(&imports.dependencies.0),
            [
                ("@lit/shim", "/vendor/@lit/shim@1.0.0/shim.js"),
                ("@lit/shim/", "/vendor/@lit/shim@1.0.0/")
            ]
        );
    }

    #[test]
    fn a_package_without_an_entry_point_gets_its_prefix_only() {
        let pins = pins(&[("@material/web", "2.5.0")]);
        let imports = imports_from_cache(&pins);
        assert_eq!(
            pairs(&imports.dependencies.0),
            [("@material/web/", "/vendor/@material/web@2.5.0/")]
        );
    }

    #[test]
    fn an_entry_that_is_not_a_file_of_the_package_is_not_listed() {
        let pins = pins(&[("gone", "1.0.0")]);
        let imports = imports_from_cache(&pins);
        assert_eq!(pairs(&imports.dependencies.0), [("gone/", "/vendor/gone@1.0.0/")]);
    }

    #[test]
    fn a_library_module_points_at_the_file_its_exports_name() {
        let imports = DependencyImports::default();
        assert_eq!(
            pairs(&map(&imports, &["@ui/kit/button.js", "other/x.js"])),
            [
                ("@ui/kit", "/vendor/@ui/kit@0.0.0/dist/index.js"),
                ("@ui/kit/button.js", "/vendor/@ui/kit@0.0.0/dist/src/button.js"),
            ]
        );
    }

    #[test]
    fn the_map_names_the_package_json_files_it_read() {
        let imports = imports_from_cache(&fixture_pins());
        assert_eq!(
            imports.read_files,
            [Path::new("/cache/@lit/shim/package.json"), Path::new("/cache/lit/package.json")]
        );
    }

    #[test]
    fn a_sibling_package_with_a_longer_name_is_not_a_library_module() {
        let imports = DependencyImports::default();
        let library = json!({ "name": "@acme/ui", "version": "1.0.0", "main": "index.js" });
        let specifiers = ["@acme/ui-icons/icon.js", "@acme/ui/button.js"];
        let mapped = imports.with_library(&library, specifiers.into_iter());
        assert_eq!(
            mapped.entries().into_iter().collect::<Vec<_>>(),
            [
                ("@acme/ui", "/vendor/@acme/ui@1.0.0/index.js"),
                ("@acme/ui/button.js", "/vendor/@acme/ui@1.0.0/button.js"),
            ]
        );
    }

    #[test]
    fn non_ordinary_files_in_docs_test_or_dotfiles_are_not_emitted_in_import_map() {
        let pins = pins(&[("kit", "1.0.0"), ("docs-only", "1.0.0")]);
        let kit = cached_package((
            "kit",
            json!({
                "exports": {
                    ".": "./docs/index.js",
                    "./button": "./dist/button.js",
                    "./manual": "./docs/demo.js",
                    "./spec": "./test/helper.js",
                    "./secret": "./.notes.json"
                }
            }),
            &["dist/button.js", "docs/index.js", "docs/demo.js", "test/helper.js", ".notes.json"],
        ));
        let docs_only = cached_package((
            "docs-only",
            json!({ "exports": { ".": "./docs/index.js" } }),
            &["index.d.ts", "docs/index.js", "test/a.js", ".hidden.js"],
        ));
        let cached_packages = BTreeMap::from([("kit", kit), ("docs-only", docs_only)]);
        let read_non_ordinary =
            |name: &PackageName, _: &Pin| Ok(cached_packages.get(name.as_str()).cloned());
        let imports =
            DependencyImports::from_pins(&pins, read_non_ordinary, ImportBase::default()).unwrap();
        assert_eq!(
            pairs(&imports.dependencies.0),
            [("kit/", "/vendor/kit@1.0.0/"), ("kit/button", "/vendor/kit@1.0.0/dist/button.js")]
        );
    }

    #[test]
    fn library_entries_reject_unsafe_url_paths_and_versions() {
        let imports = DependencyImports::default();
        let bad_targets = json!({
            "name": "@acme/ui",
            "version": "1.0.0",
            "main": "../outside.js",
            "exports": {
                "./ok": "./dist/ok.js",
                "./frag": "./dist/a#b.js",
                "./query": "./dist/a?x=1",
                "./pct": "./%2e%2e/x.js",
                "./nm": "./node_modules/x.js"
            }
        });
        let specifiers = [
            "@acme/ui/ok",
            "@acme/ui/frag",
            "@acme/ui/query",
            "@acme/ui/pct",
            "@acme/ui/nm",
            "@acme/ui/../escape.js",
            "@acme/ui/bad#hash.js",
        ];
        assert_eq!(
            imports.with_library(&bad_targets, specifiers.into_iter()).entries(),
            BTreeMap::from([("@acme/ui/ok", "/vendor/@acme/ui@1.0.0/dist/ok.js")])
        );

        let bad_version = json!({
            "name": "ui",
            "version": "1/../../escaped",
            "main": "index.js"
        });
        assert!(imports.with_library(&bad_version, ["ui/a.js"].into_iter()).entries().is_empty());
    }

    #[rstest]
    #[case::path("/vendor", Ok("/vendor"))]
    #[case::trailing_slash("/vendor/", Ok("/vendor"))]
    #[case::trailing_slashes("/a/b//", Ok("/a/b"))]
    #[case::https("https://cdn.example.com/lib", Ok("https://cdn.example.com/lib"))]
    #[case::http_with_port("http://localhost:3000/", Ok("http://localhost:3000"))]
    #[case::host_only("https://cdn.example.com", Ok("https://cdn.example.com"))]
    #[case::empty("", Err(ImportBaseProblem::Empty))]
    #[case::relative("vendor", Err(ImportBaseProblem::Neither("vendor".to_owned())))]
    #[case::dot_relative("./x", Err(ImportBaseProblem::Neither("./x".to_owned())))]
    #[case::protocol_relative("//cdn/x", Err(ImportBaseProblem::Neither("//cdn/x".to_owned())))]
    #[case::other_scheme("ftp://x", Err(ImportBaseProblem::Neither("ftp://x".to_owned())))]
    #[case::no_host("https://", Err(ImportBaseProblem::Neither("https://".to_owned())))]
    #[case::invalid_port("https://cdn.example:invalid/vendor", Err(ImportBaseProblem::Neither("https://cdn.example:invalid/vendor".to_owned())))]
    #[case::invalid_host("https://[broken/vendor", Err(ImportBaseProblem::Neither("https://[broken/vendor".to_owned())))]
    #[case::backslash("/\\cdn", Err(ImportBaseProblem::Character('\\')))]
    #[case::root("/", Err(ImportBaseProblem::Root))]
    #[case::space("/a b", Err(ImportBaseProblem::Character(' ')))]
    #[case::query("/a?x", Err(ImportBaseProblem::Character('?')))]
    fn an_import_base_is_a_root_path_or_an_http_url(
        #[case] text: &str,
        #[case] expected: Result<&str, ImportBaseProblem>,
    ) {
        let parsed = text.parse::<ImportBase>().map(|base| base.to_string());
        assert_eq!(parsed, expected.map(str::to_owned));
    }

    #[test]
    fn the_json_keeps_markup_out_of_the_script() {
        let base = "/</script>".parse().unwrap();
        let imports = DependencyImports { base, ..DependencyImports::default() };
        assert_eq!(
            imports.with_library(&library(), [].into_iter()).json(),
            r#"{"imports":{"@ui/kit":"/\u003c/script>/@ui/kit@0.0.0/dist/index.js"}}"#
        );
    }
}

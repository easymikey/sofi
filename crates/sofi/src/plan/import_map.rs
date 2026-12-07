//! The import map a browser needs to load the library's modules and the
//! packages they import, without a bundler.

use std::{collections::BTreeMap, fmt, path::PathBuf, str::FromStr};

use serde_json::Value;

use sofi_types::{
    exports::{BROWSER, ShippedTarget, browser_entry, export_target},
    package_json::{PackageJson, shipped_browser_plan},
    package_name::PackageName,
    pin::{Pin, Pins},
    range::Version,
};

use crate::Error;

/// Where the packages of the import map are served from: each package at
/// `{base}/{name}@{version}/`, where `sofi vendor` puts it.
///
/// A base is a path from the site root (`/vendor`) or an absolute http(s) URL
/// (`https://cdn.example.com/lib`); trailing slashes are dropped, so
/// `/vendor/` and `/vendor` are one base.
///
/// # Examples
///
/// ```
/// use sofi::{ImportBase, ImportBaseProblem};
///
/// # fn main() -> Result<(), ImportBaseProblem> {
/// assert_eq!("/vendor/".parse::<ImportBase>()?, ImportBase::default());
/// assert!("vendor".parse::<ImportBase>().is_err());
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportBase(String);

/// What is wrong with an import base.
///
/// # Examples
///
/// ```
/// use sofi::{ImportBase, ImportBaseProblem};
///
/// assert_eq!("".parse::<ImportBase>(), Err(ImportBaseProblem::Empty));
/// ```
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ImportBaseProblem {
    /// The base is empty.
    #[error("the import base is empty")]
    Empty,
    /// The base is neither a path from the root nor an absolute http(s) URL.
    #[error("{0:?} is neither a path from the root (/vendor) nor an absolute http(s) URL")]
    Neither(String),
    /// The base is the root itself, so a package would sit beside the pages.
    #[error("the import base is the root itself, give a directory such as /vendor")]
    Root,
    /// The base has a character that cannot be in the prefix of a URL.
    #[error("the import base has {0:?}, which a URL prefix cannot have")]
    Character(char),
}

impl FromStr for ImportBase {
    type Err = ImportBaseProblem;

    fn from_str(text: &str) -> Result<Self, ImportBaseProblem> {
        let kept = text.trim_end_matches('/');
        let url = text
            .strip_prefix("https://")
            .or_else(|| text.strip_prefix("http://"))
            .is_some_and(|rest| !rest.starts_with('/'))
            && url::Url::parse(text).is_ok();
        let path = text.starts_with('/') && !text.starts_with("//");
        match text.chars().find(|c| c.is_whitespace() || c.is_control() || "?#\\".contains(*c)) {
            _ if text.is_empty() => Err(ImportBaseProblem::Empty),
            Some(c) => Err(ImportBaseProblem::Character(c)),
            None if path && kept.is_empty() => Err(ImportBaseProblem::Root),
            None if path || url => Ok(Self(kept.to_owned())),
            None => Err(ImportBaseProblem::Neither(text.to_owned())),
        }
    }
}

impl fmt::Display for ImportBase {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Default for ImportBase {
    fn default() -> Self {
        Self("/vendor".to_owned())
    }
}

impl ImportBase {
    /// The URL of the package directory.
    fn package(&self, name: &str, version: &str) -> String {
        format!("{}/{name}@{version}", self.0)
    }
}

/// An import map: bare specifier (or prefix ending in `/`) to URL.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ImportMap(BTreeMap<String, String>);

/// An import map combining borrowed dependency entries with the library's own entries.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct LibraryImportMap<'a> {
    dependencies: Option<&'a ImportMap>,
    library: BTreeMap<String, String>,
}

impl LibraryImportMap<'_> {
    /// The map as the JSON an `importmap` script holds, safe inside HTML.
    pub(crate) fn json(&self) -> String {
        serde_json::json!({ "imports": self.entries() }).to_string().replace('<', "\\u003c")
    }

    fn entries(&self) -> BTreeMap<&str, &str> {
        self.dependencies
            .into_iter()
            .flat_map(|deps| deps.0.iter())
            .chain(self.library.iter())
            .map(|(specifier, url)| (specifier.as_str(), url.as_str()))
            .collect()
    }
}

/// The import map of a library's non-dev dependencies, and the base the map
/// of the library itself uses.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Imports {
    pub(crate) base: ImportBase,
    pub(crate) dependencies: ImportMap,
    /// The files the map was built from: the cached package.json files, so a
    /// build script reruns when one changes.
    pub(crate) read_files: Vec<PathBuf>,
}

impl Imports {
    /// The entries of every package of `pins` that `read` finds the
    /// package.json of, with its path (self-hosted); the prefix entry covers
    /// subpaths such as `lit/decorators.js`.
    pub(crate) fn of_pins(
        pins: &Pins,
        read: impl Fn(&PackageName, &Pin) -> Result<Option<CachedPackage>, Error>,
        base: ImportBase,
    ) -> Result<Self, Error> {
        let (read_files, entries): (Vec<_>, Vec<_>) = pins
            .iter()
            .map(|(name, pin)| Ok(package_entries(&base, read(name, pin)?, name, &pin.version)))
            .collect::<Result<Vec<_>, Error>>()?
            .into_iter()
            .unzip();
        Ok(Self {
            base,
            dependencies: ImportMap(entries.into_iter().flatten().collect()),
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
    ) -> LibraryImportMap<'_> {
        let named = package_json
            .get("name")
            .and_then(Value::as_str)
            .and_then(|raw| raw.parse::<PackageName>().ok());
        let version = package_json
            .get("version")
            .and_then(Value::as_str)
            .and_then(|raw| Version::parse(raw).ok());
        let library = named
            .zip(version)
            .map(|pair| own_library_entries(&self.base, pair, package_json, specifiers))
            .unwrap_or_default();
        LibraryImportMap { dependencies: Some(&self.dependencies), library }
    }
}

fn own_library_entries<'a>(
    base: &ImportBase,
    (name, version): (PackageName, Version),
    package_json: &Value,
    specifiers: impl Iterator<Item = &'a str>,
) -> BTreeMap<String, String> {
    library_entries(base, (name.as_str(), &version.to_string()), package_json, specifiers)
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
    let browser = browser_package_json(package.json);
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

fn browser_package_json(value: Value) -> PackageJson {
    match value {
        Value::Object(mut obj) => {
            let module = obj.get("module").and_then(Value::as_str).map(str::to_owned);
            let main = obj.get("main").and_then(Value::as_str).map(str::to_owned);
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
    (name, version): (&str, &str),
    package_json: &Value,
    specifiers: impl Iterator<Item = &'a str>,
) -> BTreeMap<String, String> {
    let package = base.package(name, version);
    let url = |target: ShippedTarget| format!("{package}/{target}");
    let export = |subpath: &str| {
        safe_url_target(subpath.strip_prefix('/')?)?;
        safe_url_target(&export_file(subpath, package_json)?).map(url)
    };
    let entry =
        safe_url_target(&browser_entry(package_json)).map(|target| (name.to_owned(), url(target)));
    specifiers
        .filter_map(|s| {
            let subpath = s.strip_prefix(name).filter(|rest| rest.starts_with('/'))?;
            Some((s.to_owned(), export(subpath)?))
        })
        .chain(entry)
        .collect()
}

fn safe_url_target(raw: &str) -> Option<ShippedTarget> {
    raw.parse::<ShippedTarget>().ok().filter(ShippedTarget::is_url_verbatim)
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
    use serde_json::json;
    use std::path::Path;

    use super::*;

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

    #[expect(clippy::unnecessary_wraps, reason = "the reader of `of_pins` can fail")]
    fn read(name: &PackageName, _: &Pin) -> Result<Option<CachedPackage>, Error> {
        Ok(packages()
            .into_iter()
            .find(|(package_name, ..)| *package_name == name.as_str())
            .map(cached_package))
    }

    #[expect(clippy::unnecessary_wraps, reason = "the reader of `of_pins` can fail")]
    fn nothing(_: &PackageName, _: &Pin) -> Result<Option<CachedPackage>, Error> {
        Ok(None)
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

    fn map(imports: &Imports, specifiers: &[&str]) -> BTreeMap<String, String> {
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
        let imports = Imports::of_pins(&fixture_pins(), read, ImportBase::default()).unwrap();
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

        let imports = Imports::of_pins(&pins, read, ImportBase::default()).unwrap();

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
        let imports = Imports::of_pins(&pins, read, ImportBase::default()).unwrap();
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
        let imports = Imports::of_pins(&pins, read, ImportBase::default()).unwrap();
        assert_eq!(
            pairs(&imports.dependencies.0),
            [("@material/web/", "/vendor/@material/web@2.5.0/")]
        );
    }

    #[test]
    fn an_entry_that_is_not_a_file_of_the_package_is_not_listed() {
        let pins = pins(&[("gone", "1.0.0")]);
        let imports = Imports::of_pins(&pins, read, ImportBase::default()).unwrap();
        assert_eq!(pairs(&imports.dependencies.0), [("gone/", "/vendor/gone@1.0.0/")]);
    }

    #[test]
    fn a_library_module_points_at_the_file_its_exports_name() {
        let imports = Imports::of_pins(&Pins::default(), nothing, ImportBase::default()).unwrap();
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
        let imports = Imports::of_pins(&fixture_pins(), read, ImportBase::default()).unwrap();
        assert_eq!(
            imports.read_files,
            [Path::new("/cache/@lit/shim/package.json"), Path::new("/cache/lit/package.json")]
        );
    }

    #[test]
    fn a_sibling_package_with_a_longer_name_is_not_a_library_module() {
        let imports = Imports::of_pins(&Pins::default(), nothing, ImportBase::default()).unwrap();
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
        let imports = Imports::of_pins(&pins, read_non_ordinary, ImportBase::default()).unwrap();
        assert_eq!(
            pairs(&imports.dependencies.0),
            [("kit/", "/vendor/kit@1.0.0/"), ("kit/button", "/vendor/kit@1.0.0/dist/button.js")]
        );
    }

    #[test]
    fn library_entries_reject_unsafe_url_paths_and_versions() {
        let imports = Imports::of_pins(&Pins::default(), nothing, ImportBase::default()).unwrap();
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
        let imports = Imports::of_pins(&Pins::default(), nothing, base).unwrap();
        assert_eq!(
            imports.with_library(&library(), [].into_iter()).json(),
            r#"{"imports":{"@ui/kit":"/\u003c/script>/@ui/kit@0.0.0/dist/index.js"}}"#
        );
    }
}

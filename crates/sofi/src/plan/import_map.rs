//! The import map a browser needs to load the library's modules and the
//! packages they import, without a bundler.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    path::PathBuf,
    str::FromStr,
};

use serde_json::Value;

use sofi_types::{
    exports::{BROWSER, browser_entry, browser_export_keys, export_target},
    package_json::{is_browser_entry, is_runtime_file, lacks_runtime_files},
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

impl ImportMap {
    /// The map as the JSON an `importmap` script holds, safe inside HTML.
    pub(crate) fn json(&self) -> String {
        serde_json::json!({ "imports": self.0 }).to_string().replace('<', "\\u003c")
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
    ) -> ImportMap {
        let named = package_json.get("name").and_then(Value::as_str);
        let version = package_json.get("version").and_then(Value::as_str);
        let own = named
            .zip(version)
            .map(|package| library_entries(&self.base, package, package_json, specifiers))
            .unwrap_or_default();
        ImportMap(self.dependencies.0.clone().into_iter().chain(own).collect())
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
    let entry = browser_entry(&package.json);
    let has_entry =
        safe_url_path(&entry) && package.files.iter().any(|file| is_browser_entry(file, &entry));
    let entries = if !has_entry && lacks_runtime_files(package.files.iter().map(PathBuf::as_path)) {
        Vec::new()
    } else {
        has_entry
            .then(|| (name.to_string(), format!("{package_url}/{entry}")))
            .into_iter()
            .chain(dependency_exports(name, &package_url, &package))
            .chain([prefix])
            .collect()
    };
    (Some(package.package_json), entries)
}

/// Concrete subpaths, including wildcard exports, that resolve to shipped browser files.
fn dependency_exports(
    name: &PackageName,
    package_url: &str,
    package: &CachedPackage,
) -> Vec<(String, String)> {
    let Some(exports) = package.json.get("exports") else { return Vec::new() };
    let files: BTreeSet<_> = package
        .files
        .iter()
        .filter(|file| is_runtime_file(file))
        .filter_map(|file| file.to_str().map(|text| text.replace(std::path::MAIN_SEPARATOR, "/")))
        .filter(|file| safe_url_path(file))
        .collect();
    browser_export_keys(exports, &files)
        .into_iter()
        .filter_map(|key| {
            let subpath = key.strip_prefix("./").filter(|subpath| safe_url_path(subpath))?;
            let target = export_target(exports, &key, BROWSER)?;
            let file = target.strip_prefix("./")?;
            (file != subpath && files.contains(file))
                .then(|| (format!("{name}/{subpath}"), format!("{package_url}/{file}")))
        })
        .collect()
}

fn safe_url_path(path: &str) -> bool {
    path.split('/').all(|segment| !segment.is_empty() && segment != "." && segment != "..")
        && !path.contains(['\\', '?', '#', '%', '*'])
        && !path.contains(char::is_control)
}

/// The entries of the library `name` at `version`: each of `specifiers`
/// that names one of its exports, then its name at its entry.
fn library_entries<'a>(
    base: &ImportBase,
    (name, version): (&str, &str),
    package_json: &Value,
    specifiers: impl Iterator<Item = &'a str>,
) -> Vec<(String, String)> {
    let package = base.package(name, version);
    let url = |file: &str| format!("{package}/{}", file.trim_start_matches("./"));
    let file = |subpath: &str| url(&export_file(subpath, package_json));
    specifiers
        .filter_map(|s| {
            let subpath = s.strip_prefix(name).filter(|rest| rest.starts_with('/'))?;
            Some((s.to_owned(), file(subpath)))
        })
        .chain([(name.to_owned(), url(&browser_entry(package_json)))])
        .collect()
}

/// The built file `subpath` of the library (not its bare name) maps to.
fn export_file(subpath: &str, package_json: &Value) -> String {
    let subpath = format!(".{subpath}");
    let exports = package_json.get("exports");
    exports.and_then(|exports| export_target(exports, &subpath, BROWSER)).unwrap_or(subpath)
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
        imports.with_library(&library(), specifiers.iter().copied()).0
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
        assert_eq!(
            pairs(&imports.with_library(&library, specifiers.into_iter()).0),
            [
                ("@acme/ui", "/vendor/@acme/ui@1.0.0/index.js"),
                ("@acme/ui/button.js", "/vendor/@acme/ui@1.0.0/button.js"),
            ]
        );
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

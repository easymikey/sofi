//! The import map a browser needs to load the library's modules and the
//! packages they import, without a bundler.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use serde_json::Value;

use sofi_types::{
    package_json,
    package_name::PackageName,
    pin::{Pin, Pins},
    range::Version,
};

use crate::{
    Error,
    packages::exports::{BROWSER, export_target},
};

/// Where the packages of the import map are served from.
///
/// # Examples
///
/// ```
/// use sofi::ImportBase;
///
/// assert_eq!(ImportBase::default(), ImportBase("/vendor".to_owned()));
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportBase(
    /// Self-hosted: each package at `{base}/{name}@{version}/`, where
    /// `sofi vendor` puts it.
    pub String,
);

impl Default for ImportBase {
    fn default() -> Self {
        Self("/vendor".to_owned())
    }
}

impl ImportBase {
    /// The URL of the package directory.
    fn package(&self, name: &str, version: &str) -> String {
        format!("{}/{name}@{version}", self.0.trim_end_matches('/'))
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
        read: impl Fn(&PackageName, &Pin) -> Result<Option<Installed>, Error>,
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
pub(crate) struct Installed {
    pub(crate) package_json: PathBuf,
    pub(crate) json: Value,
    pub(crate) files: Vec<PathBuf>,
}

/// The path of the package.json of `name` at `version` when it was `found`,
/// and the package's entries: its bare name at its entry when that file is
/// there, and its `name/` prefix. A package with nothing a browser loads gets
/// none, as `sofi vendor` copies none of it.
fn package_entries(
    base: &ImportBase,
    found: Option<Installed>,
    name: &PackageName,
    version: &Version,
) -> (Option<PathBuf>, Vec<(String, String)>) {
    let package = base.package(name.as_str(), &version.to_string());
    let shipped = found.as_ref().map(|found| found.files.as_slice());
    let entries = match shipped {
        Some(files) if package_json::type_only(files.iter().map(PathBuf::as_path)) => Vec::new(),
        _ => found
            .as_ref()
            .map(|found| entry(&found.json))
            .filter(|target| listed_in(shipped, target))
            .map(|target| (name.to_string(), format!("{package}/{target}")))
            .into_iter()
            .chain([(format!("{name}/"), format!("{package}/"))])
            .collect(),
    };
    (found.map(|found| found.package_json), entries)
}

/// Whether `target` is one of the `shipped` files; a package that was not read
/// has none listed, and its entry is trusted.
fn listed_in(shipped: Option<&[PathBuf]>, target: &str) -> bool {
    shipped.is_none_or(|files| files.iter().any(|file| file == Path::new(target)))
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
        .chain([(name.to_owned(), url(&entry(package_json)))])
        .collect()
}

/// The built file `subpath` of the library (not its bare name) maps to.
fn export_file(subpath: &str, package_json: &Value) -> String {
    let subpath = format!(".{subpath}");
    let exports = package_json.get("exports");
    exports.and_then(|exports| export_target(exports, &subpath, BROWSER)).unwrap_or(subpath)
}

/// The file of the package that its bare name loads in a browser: `exports`
/// for `.`, else `module`, `main`, `index.js`.
fn entry(package_json: &Value) -> String {
    package_json
        .get("exports")
        .and_then(|exports| export_target(exports, ".", BROWSER))
        .or_else(|| {
            ["module", "main"]
                .iter()
                .find_map(|field| package_json.get(*field)?.as_str())
                .filter(|file| !file.is_empty())
                .map(str::to_owned)
        })
        .map(|file| file.trim_start_matches("./").to_owned())
        .unwrap_or_else(|| "index.js".to_owned())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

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

    fn installed((name, json, files): (&str, Value, &[&str])) -> Installed {
        Installed {
            package_json: Path::new("/cache").join(name).join("package.json"),
            json,
            files: files.iter().chain(&["package.json"]).map(PathBuf::from).collect(),
        }
    }

    #[expect(clippy::unnecessary_wraps, reason = "the reader of `of_pins` can fail")]
    fn read(name: &PackageName, _: &Pin) -> Result<Option<Installed>, Error> {
        Ok(packages().into_iter().find(|(known, ..)| *known == name.as_str()).map(installed))
    }

    #[expect(clippy::unnecessary_wraps, reason = "the reader of `of_pins` can fail")]
    fn nothing(_: &PackageName, _: &Pin) -> Result<Option<Installed>, Error> {
        Ok(None)
    }

    /// The pins of the packages at the `versions` given as `name@version`.
    fn pins(versions: &[(&str, &str)]) -> Pins {
        versions.iter().map(|(name, version)| pin(name, version)).collect()
    }

    fn pin(name: &str, version: &str) -> (PackageName, Pin) {
        let pin =
            Pin { version: version.parse().unwrap(), integrity: "sha512-AQ==".parse().unwrap() };
        (name.parse().unwrap(), pin)
    }

    fn lock() -> Pins {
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
        let imports = Imports::of_pins(&lock(), read, ImportBase::default()).unwrap();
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
    fn a_package_without_javascript_gets_no_entry() {
        let lock = pins(&[("@types/tiny", "1.0.0"), ("@lit/shim", "1.0.0")]);
        let imports = Imports::of_pins(&lock, read, ImportBase::default()).unwrap();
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
        let lock = pins(&[("@material/web", "2.5.0")]);
        let imports = Imports::of_pins(&lock, read, ImportBase::default()).unwrap();
        assert_eq!(
            pairs(&imports.dependencies.0),
            [("@material/web/", "/vendor/@material/web@2.5.0/")]
        );
    }

    #[test]
    fn an_entry_that_is_not_a_file_of_the_package_is_not_listed() {
        let lock = pins(&[("gone", "1.0.0")]);
        let imports = Imports::of_pins(&lock, read, ImportBase::default()).unwrap();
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
        let imports = Imports::of_pins(&lock(), read, ImportBase::default()).unwrap();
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

    #[test]
    fn the_json_keeps_markup_out_of_the_script() {
        let base = ImportBase("/</script>".to_owned());
        let imports = Imports::of_pins(&Pins::default(), nothing, base).unwrap();
        assert_eq!(
            imports.with_library(&library(), [].into_iter()).json(),
            r#"{"imports":{"@ui/kit":"/\u003c/script>/@ui/kit@0.0.0/dist/index.js"}}"#
        );
    }
}

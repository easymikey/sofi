//! The import map a browser needs to load the library's modules and the
//! packages they import, without a bundler.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use serde_json::Value;

use crate::packages::{
    Lock,
    exports::{BROWSER, export_target, type_only},
};

/// Where the packages of the import map are served from.
///
/// # Examples
///
/// ```
/// use sofi_codegen::ImportBase;
///
/// assert_eq!(
///     ImportBase::default(),
///     ImportBase::Vendor("/vendor".to_owned())
/// );
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImportBase {
    /// Self-hosted: each package at `{base}/{name}@{version}/`, where
    /// `sofi vendor` puts it.
    Vendor(String),
}

impl Default for ImportBase {
    fn default() -> Self {
        Self::Vendor("/vendor".to_owned())
    }
}

impl ImportBase {
    /// The URL of the package directory.
    fn package(&self, name: &str, version: &str) -> String {
        let Self::Vendor(base) = self;
        format!("{}/{name}@{version}", base.trim_end_matches('/'))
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
    /// The files the map was built from: the lock and the cached package.json
    /// files, so a build script reruns when one changes.
    pub(crate) read_files: Vec<PathBuf>,
}

impl Imports {
    /// The entries of every package `lock` names and `read` finds the
    /// package.json of, with its path (self-hosted); the prefix entry covers
    /// subpaths such as `lit/decorators.js`.
    pub(crate) fn of_lock(
        lock: &Lock<'_>,
        read: impl Fn(&str, &str) -> Option<(PathBuf, Value)>,
        base: ImportBase,
    ) -> Self {
        let (read_files, entries): (Vec<_>, Vec<_>) = lock
            .packages()
            .into_iter()
            .map(|(name, version)| package_entries(&base, read(name, version), name, version))
            .unzip();
        Self {
            base,
            dependencies: ImportMap(entries.into_iter().flatten().collect()),
            read_files: read_files.into_iter().flatten().collect(),
        }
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

/// The path of the package.json of `name` at `version` when it was `found`,
/// and the package's entries: its bare name at its entry when found, and its
/// `name/` prefix.
fn package_entries(
    base: &ImportBase,
    found: Option<(PathBuf, Value)>,
    name: &str,
    version: &str,
) -> (Option<PathBuf>, Vec<(String, String)>) {
    let package = base.package(name, version);
    let (path, json) = found.unzip();
    let skipped = path
        .as_deref()
        .and_then(Path::parent)
        .zip(json.as_ref())
        .is_some_and(|(dir, json)| type_only(dir, json));
    let entries = if skipped {
        Vec::new()
    } else {
        json.map(|json| (name.to_owned(), format!("{package}/{}", entry(&json))))
            .into_iter()
            .chain([(format!("{name}/"), format!("{package}/"))])
            .collect()
    };
    (path, entries)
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
            let subpath =
                s.strip_prefix(name).filter(|rest| rest.is_empty() || rest.starts_with('/'))?;
            Some((s.to_owned(), file(subpath)))
        })
        .chain([(name.to_owned(), url(&entry(package_json)))])
        .collect()
}

/// The built file `subpath` of the library (empty for its bare name) maps to.
fn export_file(subpath: &str, package_json: &Value) -> String {
    if subpath.is_empty() {
        return entry(package_json);
    }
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
        .map_or_else(|| "index.js".to_owned(), |file| file.trim_start_matches("./").to_owned())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn read(name: &str, _version: &str) -> Option<(PathBuf, Value)> {
        [
            (
                "lit",
                json!({ "exports": { ".": { "types": "./i.d.ts", "default": "./index.js" } } }),
            ),
            ("@lit/shim", json!({ "main": "./shim.js" })),
            (
                "@types/tiny",
                json!({ "types": "./index.d.ts", "exports": { ".": { "types": "./index.d.ts" } } }),
            ),
        ]
        .into_iter()
        .find(|(known, _)| *known == name)
        .map(|(known, package)| (PathBuf::from(known).join("package.json"), package))
    }

    /// `value` as a package-lock.json.
    fn file(value: Value) -> Lock<'static> {
        Lock::File { path: PathBuf::from("package-lock.json"), value }
    }

    fn lock() -> Value {
        json!({ "packages": {
            "": { "name": "ui" },
            "node_modules/lit": { "version": "3.3.1" },
            "node_modules/@lit/shim": { "version": "1.0.0" },
            "node_modules/lit/node_modules/nested": { "version": "9.0.0" },
            "node_modules/tsc": { "version": "5.0.0", "dev": true },
            "node_modules/missing": { "version": "2.0.0" },
        } })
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
        let imports = Imports::of_lock(&file(lock()), read, ImportBase::default());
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
        let lock = file(json!({ "packages": {
            "": { "name": "ui" },
            "node_modules/@types/tiny": { "version": "1.0.0" },
            "node_modules/@lit/shim": { "version": "1.0.0" },
        } }));
        let imports = Imports::of_lock(&lock, read, ImportBase::default());
        assert_eq!(
            pairs(&imports.dependencies.0),
            [
                ("@lit/shim", "/vendor/@lit/shim@1.0.0/shim.js"),
                ("@lit/shim/", "/vendor/@lit/shim@1.0.0/")
            ]
        );
    }

    #[test]
    fn a_library_module_points_at_the_file_its_exports_name() {
        let imports = Imports::of_lock(&file(json!({})), read, ImportBase::default());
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
        let imports = Imports::of_lock(&file(lock()), read, ImportBase::default());
        assert_eq!(
            imports.read_files,
            [PathBuf::from("lit/package.json"), PathBuf::from("@lit/shim/package.json")]
        );
    }

    #[test]
    fn a_sibling_package_with_a_longer_name_is_not_a_library_module() {
        let imports = Imports::of_lock(&file(json!({})), read, ImportBase::default());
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
        let imports =
            Imports::of_lock(&file(json!({})), read, ImportBase::Vendor("/</script>".to_owned()));
        assert_eq!(
            imports.with_library(&library(), [].into_iter()).json(),
            r#"{"imports":{"@ui/kit":"/\u003c/script>/@ui/kit@0.0.0/dist/index.js"}}"#
        );
    }
}

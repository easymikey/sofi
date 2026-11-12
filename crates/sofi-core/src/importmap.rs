//! The import map a browser needs to load the library's modules and the
//! packages they import, without a bundler.

use std::collections::BTreeMap;

use serde_json::Value;

use crate::resolution::export_target;

/// The conditions a browser matches in `exports`, in order.
const BROWSER: &[&str] = &["browser", "import", "default"];

/// Where the packages of the import map are served from.
///
/// # Examples
///
/// ```
/// use sofi_core::ImportBase;
///
/// assert_eq!(
///     ImportBase::default(),
///     ImportBase::Vendor("/vendor".to_owned())
/// );
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImportBase {
    /// Self-hosted: each package at `{base}/{name}@{version}/`, where
    /// `sofi assets` puts it.
    Vendor(String),
    /// A CDN in the style of esm.sh: each package at `{base}/{name}@{version}`.
    Cdn(String),
}

impl Default for ImportBase {
    fn default() -> Self {
        Self::Vendor("/vendor".to_owned())
    }
}

impl ImportBase {
    /// The URL of the package directory (self-hosted) or entry (CDN).
    fn package(&self, name: &str, version: &str) -> String {
        let (Self::Vendor(base) | Self::Cdn(base)) = self;
        format!("{}/{name}@{version}", base.trim_end_matches('/'))
    }
}

/// An import map: bare specifier (or prefix ending in `/`) to URL.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ImportMap(BTreeMap<String, String>);

impl ImportMap {
    /// The map as the JSON an `importmap` script holds, safe inside HTML.
    pub(crate) fn json(&self) -> String {
        serde_json::json!({ "imports": self.0 })
            .to_string()
            .replace('<', "\\u003c")
    }
}

/// The import map of a library's non-dev dependencies, and the base the map
/// of the library itself uses.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Imports {
    pub(crate) base: ImportBase,
    pub(crate) dependencies: ImportMap,
}

impl Imports {
    /// The entries of every package `lock` names and `read` finds the
    /// package.json of (self-hosted); the prefix entry covers subpaths such as
    /// `lit/decorators.js`.
    // shortcut: only top-level `node_modules/<name>` entries count, never a
    // nested one; upgrade when a library needs two versions of one package.
    pub(crate) fn of_lock(
        lock: &Value,
        read: impl Fn(&str, &str) -> Option<Value>,
        base: ImportBase,
    ) -> Self {
        let dependencies = lock
            .get("packages")
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
            .filter(|(_, entry)| entry.get("dev") != Some(&Value::Bool(true)))
            .filter_map(|(key, entry)| {
                let name = key
                    .strip_prefix("node_modules/")
                    .filter(|name| !name.contains("node_modules/"))?;
                Some((name, entry.get("version")?.as_str()?))
            })
            .flat_map(|(name, version)| {
                let package = base.package(name, version);
                let entry_url = match &base {
                    ImportBase::Cdn(_) => Some(package.clone()),
                    ImportBase::Vendor(_) => read(name, version)
                        .map(|json| format!("{package}/{}", entry(&json))),
                };
                entry_url
                    .map(|file| (name.to_owned(), file))
                    .into_iter()
                    .chain([(format!("{name}/"), format!("{package}/"))])
            })
            .collect();
        Self {
            base,
            dependencies: ImportMap(dependencies),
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
        let Some((name, version)) = named.zip(version) else {
            return self.dependencies.clone();
        };
        let package = self.base.package(name, version);
        let url = |file: &str| format!("{package}/{}", file.trim_start_matches("./"));
        let exports = package_json.get("exports");
        let own = specifiers
            .filter_map(|specifier| {
                let file = match specifier.strip_prefix(name)? {
                    "" => entry(package_json),
                    subpath => {
                        let subpath = format!(".{subpath}");
                        exports
                            .and_then(|exports| {
                                export_target(exports, &subpath, BROWSER)
                            })
                            .unwrap_or(subpath)
                    }
                };
                Some((specifier.to_owned(), url(&file)))
            })
            .chain([(name.to_owned(), url(&entry(package_json)))]);
        ImportMap(
            self.dependencies
                .0
                .iter()
                .map(|(key, value)| (key.clone(), value.clone()))
                .chain(own)
                .collect(),
        )
    }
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
        .map_or_else(
            || "index.js".to_owned(),
            |file| file.trim_start_matches("./").to_owned(),
        )
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn read(name: &str, _version: &str) -> Option<Value> {
        match name {
            "lit" => Some(
                json!({ "exports": { ".": { "types": "./i.d.ts", "default": "./index.js" } } }),
            ),
            "@lit/shim" => Some(json!({ "main": "./shim.js" })),
            _ => None,
        }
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
        imports
            .with_library(&library(), specifiers.iter().copied())
            .0
    }

    fn pairs(map: &BTreeMap<String, String>) -> Vec<(&str, &str)> {
        map.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect()
    }

    #[test]
    fn a_self_hosted_map_points_each_package_at_its_entry_file() {
        let imports = Imports::of_lock(&lock(), read, ImportBase::default());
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
    fn a_cdn_map_needs_no_cached_package() {
        let imports = Imports::of_lock(
            &lock(),
            |_, _| None,
            ImportBase::Cdn("https://esm.sh/".to_owned()),
        );
        assert_eq!(
            imports.dependencies.0.get("lit").map(String::as_str),
            Some("https://esm.sh/lit@3.3.1")
        );
        assert_eq!(
            imports.dependencies.0.get("lit/").map(String::as_str),
            Some("https://esm.sh/lit@3.3.1/")
        );
    }

    #[test]
    fn a_library_module_points_at_the_file_its_exports_name() {
        let imports = Imports::of_lock(&json!({}), read, ImportBase::default());
        assert_eq!(
            pairs(&map(&imports, &["@ui/kit/button.js", "other/x.js"])),
            [
                ("@ui/kit", "/vendor/@ui/kit@0.0.0/dist/index.js"),
                (
                    "@ui/kit/button.js",
                    "/vendor/@ui/kit@0.0.0/dist/src/button.js"
                ),
            ]
        );
    }

    #[test]
    fn the_json_keeps_markup_out_of_the_script() {
        let imports = Imports::of_lock(
            &json!({}),
            read,
            ImportBase::Vendor("/</script>".to_owned()),
        );
        assert_eq!(
            imports.with_library(&library(), [].into_iter()).json(),
            r#"{"imports":{"@ui/kit":"/\u003c/script>/@ui/kit@0.0.0/dist/index.js"}}"#
        );
    }
}

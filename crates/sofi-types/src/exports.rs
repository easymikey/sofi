//! Resolves `package.json` `exports` against consumer conditions.

use alloc::{borrow::Cow, collections::BTreeSet};
use std::path::{Component, Path, PathBuf};

use serde_json::Value;

/// Rejects text that is not a safe relative package path.
///
/// # Examples
///
/// ```
/// use sofi_types::exports::{InvalidPackagePath, PackagePath};
/// assert!("../x".parse::<PackagePath>().is_err());
/// ```
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0:?} is not a valid package path")]
pub struct InvalidPackagePath(String);

/// Holds a validated relative package path without a leading `./`.
///
/// # Examples
///
/// ```
/// # use std::path::Path;
/// # use sofi_types::exports::{InvalidPackagePath, PackagePath};
/// # fn main() -> Result<(), InvalidPackagePath> {
/// let target: PackagePath = "./dist/index.js".parse()?;
/// assert_eq!(target.as_str(), "dist/index.js");
/// assert_eq!(target.join_under(Path::new("/pkg")), Path::new("/pkg/dist/index.js"));
/// # Ok(())
/// # }
/// ```
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(try_from = "String", into = "String")]
pub struct PackagePath(Box<str>);

impl_str_newtype!(
    PackagePath,
    err = InvalidPackagePath,
    parse = parse_package_path,
    doc = "Returns the canonical package-relative path without a leading `./`."
);

impl PackagePath {
    /// Returns `true` when this path can be placed verbatim in an import-map URL.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_types::exports::{InvalidPackagePath, PackagePath};
    /// # fn main() -> Result<(), InvalidPackagePath> {
    /// let target: PackagePath = "dist/index.js".parse()?;
    /// assert!(target.is_url_verbatim());
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn is_url_verbatim(&self) -> bool {
        safe_url_path(&self.0)
    }

    /// Joins this validated relative path under a package `root` directory.
    ///
    /// # Examples
    ///
    /// ```
    /// # use std::path::Path;
    /// # use sofi_types::exports::{InvalidPackagePath, PackagePath};
    /// # fn main() -> Result<(), InvalidPackagePath> {
    /// let target: PackagePath = "dist/index.js".parse()?;
    /// assert_eq!(target.join_under(Path::new("/pkg")), Path::new("/pkg/dist/index.js"));
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn join_under(&self, root: &Path) -> PathBuf {
        root.join(&*self.0)
    }
}

fn parse_package_path(text: &str) -> Result<PackagePath, InvalidPackagePath> {
    normalize_package_path(text)
        .map(|rel| PackagePath(rel.into()))
        .ok_or_else(|| InvalidPackagePath(text.to_owned()))
}

impl From<PackagePath> for String {
    fn from(target: PackagePath) -> Self {
        target.0.into()
    }
}

fn normalize_package_path(text: &str) -> Option<&str> {
    let rel = text.strip_prefix("./").unwrap_or(text);
    (has_safe_relative_segments(rel)
        && Path::new(rel).components().all(|part| matches!(part, Component::Normal(_))))
    .then_some(rel)
}

fn has_safe_relative_segments(rest: &str) -> bool {
    !rest.is_empty()
        && !rest.contains('\\')
        && rest.split('/').all(|segment| !segment.is_empty() && is_inner_segment(segment))
}

/// Resolves `subpath` (`.` or `./sub`) in `exports` against `conditions`.
///
/// # Examples
///
/// ```
/// use sofi_types::exports::{BROWSER, export_target};
/// let exports = serde_json::json!({ ".": { "browser": "./dist/index.js" } });
/// assert_eq!(export_target(&exports, ".", BROWSER).as_deref(), Some("./dist/index.js"));
/// ```
#[must_use]
pub fn export_target(exports: &Value, subpath: &str, conditions: &[&str]) -> Option<String> {
    let map = exports.as_object().filter(|map| map.keys().any(|key| key.starts_with('.')));
    map.map(|map| {
        // An exact key decides alone: Node does not try patterns after it.
        map.get(subpath)
            .map(|found| resolve_conditions(found, None, conditions))
            .unwrap_or_else(|| pattern_target(map, subpath, conditions))
    })
    .unwrap_or_else(|| {
        (subpath == ".")
            .then_some(exports)
            .and_then(|whole| resolve_conditions(whole, None, conditions))
    })
    .and_then(ExportTarget::path)
}

/// Lists the conditions a browser matches in `exports`.
pub const BROWSER: &[&str] = &["browser", "import", "default"];

/// Finds the first concrete `exports` subpath resolving back to `file`.
///
/// # Examples
///
/// ```
/// use sofi_types::exports::{BROWSER, reverse_export};
/// let exports = serde_json::json!({ "./button": "./dist/button.js" });
/// assert_eq!(reverse_export(&exports, "./dist/button.js", BROWSER).as_deref(), Some("./button"));
/// ```
#[must_use]
pub fn reverse_export(exports: &Value, file: &str, conditions: &[&str]) -> Option<String> {
    exports
        .as_object()?
        .iter()
        .filter(|(key, _)| key.as_str() == "." || key.starts_with("./"))
        .find_map(|(key, target)| {
            let target = resolve_conditions(target, None, conditions)?.path()?;
            let candidate = subpath_of(key, &target, file)?;
            (!candidate.contains('*')
                && export_target(exports, &candidate, conditions).as_deref() == Some(file))
            .then_some(candidate)
        })
}

fn subpath_of(key: &str, target: &str, file: &str) -> Option<String> {
    let Some((prefix, _)) = target.split_once('*') else {
        return (target == file).then(|| key.to_owned());
    };
    // Each star in a target repeats the same bytes from the subpath.
    let stars = target.matches('*').count();
    let captured_len = file.len().checked_sub(target.len() - stars)? / stars;
    let capture = file.strip_prefix(prefix)?.get(..captured_len)?;
    (target.replace('*', capture) == file).then(|| key.replacen('*', capture, 1))
}

#[must_use]
pub(crate) fn browser_export_keys(exports: &Value, files: &BTreeSet<String>) -> BTreeSet<String> {
    let entries =
        exports.as_object().into_iter().flatten().filter(|(key, _)| key.starts_with("./"));
    let exact = entries.clone().filter(|(key, _)| !key.contains('*')).map(|(key, _)| key.clone());
    let patterns = entries.filter(|(key, _)| key.contains('*')).filter_map(|(key, value)| {
        let target = resolve_conditions(value, None, BROWSER)?.path()?;
        (target != *key && target.contains('*')).then_some((key, target))
    });
    exact
        .chain(patterns.flat_map(|(key, target)| {
            files.iter().filter_map(move |file| subpath_of(key, target.strip_prefix("./")?, file))
        }))
        .collect()
}

fn pattern_target(
    map: &serde_json::Map<String, Value>,
    subpath: &str,
    conditions: &[&str],
) -> Option<ExportTarget> {
    map.iter()
        .filter_map(|(key, target)| {
            let (prefix, suffix) = key.split_once('*')?;
            let captured = subpath.strip_prefix(prefix)?.strip_suffix(suffix)?;
            (!suffix.contains('*')).then_some(((prefix.len(), key.len()), captured, target))
        })
        .max_by_key(|(rank, ..)| *rank)
        .and_then(|(_, captured, target)| resolve_conditions(target, Some(captured), conditions))
}

enum ExportTarget {
    Path(String),
    Null,
}

impl ExportTarget {
    fn path(self) -> Option<String> {
        match self {
            Self::Path(path) => Some(path),
            Self::Null => None,
        }
    }
}

fn resolve_conditions(
    target: &Value,
    captured: Option<&str>,
    conditions: &[&str],
) -> Option<ExportTarget> {
    match target {
        Value::String(path) => {
            let path =
                captured.map(|inner| path.replace('*', inner)).unwrap_or_else(|| path.clone());
            is_package_target(&path).then_some(ExportTarget::Path(path))
        }
        Value::Array(targets) if targets.is_empty() => Some(ExportTarget::Null),
        Value::Array(targets) => targets.iter().find_map(|item| {
            resolve_conditions(item, captured, conditions)
                .filter(|found| matches!(found, ExportTarget::Path(_)))
        }),
        Value::Object(object) => object
            .iter()
            .filter(|(name, _)| conditions.contains(&name.as_str()))
            .find_map(|(_, found)| resolve_conditions(found, captured, conditions)),
        Value::Null => Some(ExportTarget::Null),
        Value::Bool(_) | Value::Number(_) => None,
    }
}

/// Returns `true` when `path` starts with `./` and stays inside the package after percent-decoding.
///
/// # Examples
///
/// ```
/// use sofi_types::exports::is_package_target;
/// assert!(is_package_target("./dist/index.js"));
/// assert!(!is_package_target("./%2e%2e/secret"));
/// ```
#[must_use]
pub fn is_package_target(path: &str) -> bool {
    path.strip_prefix("./").is_some_and(|rest| rest.split(['/', '\\']).all(is_inner_segment))
}

fn is_inner_segment(segment: &str) -> bool {
    let decoded = percent_decode_bytes(segment);
    !decoded.iter().any(|b| matches!(b, b'/' | b'\\'))
        && !matches!(decoded.as_ref(), b"." | b"..")
        && !decoded.eq_ignore_ascii_case(b"node_modules")
}

fn percent_decode_bytes(segment: &str) -> Cow<'_, [u8]> {
    if !segment.contains('%') {
        return Cow::Borrowed(segment.as_bytes());
    }
    Cow::Owned(
        core::iter::from_fn({
            let mut rest = segment;
            move || next_decoded_byte(&mut rest)
        })
        .collect(),
    )
}

fn next_decoded_byte(rest: &mut &str) -> Option<u8> {
    let (&first, tail) = rest.as_bytes().split_first()?;
    if first == b'%'
        && let Some(hex) = rest.get(1..3)
        && let Ok(decoded) = u8::from_str_radix(hex, 16)
    {
        *rest = rest.get(3..).unwrap_or_default();
        return Some(decoded);
    }
    *rest = core::str::from_utf8(tail).unwrap_or_default();
    Some(first)
}

/// Returns `true` when a package-relative path can be used verbatim in an import-map URL.
///
/// # Examples
///
/// ```
/// use sofi_types::exports::safe_url_path;
/// assert!(safe_url_path("dist/index.js"));
/// assert!(!safe_url_path("dist/a%20b.js"));
/// ```
#[must_use]
pub fn safe_url_path(path: &str) -> bool {
    path.split('/').all(|segment| !segment.is_empty() && segment != "." && segment != "..")
        && !path.contains(['\\', '?', '#', '%', '*'])
        && !path.contains(char::is_control)
}

/// Resolves the package's bare-specifier browser entry (`exports["."]` -> `module` -> `main` -> `"index.js"`).
///
/// # Examples
///
/// ```
/// use sofi_types::exports::browser_entry;
/// let manifest = serde_json::json!({ "module": "./dist/index.js" });
/// assert_eq!(browser_entry(&manifest), "dist/index.js");
/// ```
#[must_use]
pub fn browser_entry(package_json: &Value) -> String {
    let exported =
        package_json.get("exports").and_then(|exports| export_target(exports, ".", BROWSER));
    let fallback = || {
        ["module", "main"]
            .into_iter()
            .filter_map(|field| package_json.get(field)?.as_str())
            .find(|file| !file.is_empty())
    };
    exported.as_deref().or_else(fallback).unwrap_or("index.js").trim_start_matches("./").to_owned()
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use rstest::rstest;

    use crate::exports::{BROWSER, PackagePath, browser_entry, export_target, reverse_export};

    #[test]
    fn falls_back_past_empty_module_to_main() {
        let manifest = serde_json::json!({"module": "", "main": "./main.js"});

        assert_eq!(browser_entry(&manifest), "main.js");
    }

    #[rstest]
    #[case::shadowed_null("./dist/button.js", "./public/button")]
    #[case::shadowed_wildcard("./dist/ui/card.js", "./public/ui/card")]
    #[case::unshadowed_wildcard("./dist/index.js", "./index")]
    fn skips_shadowed_exports_for_public_alias(#[case] file: &str, #[case] key: &str) {
        let exports = serde_json::json!({
            "./*": "./dist/*.js", "./button": null,
            "./ui/*": "./other/*.js", "./public/*": "./dist/*.js"
        });

        assert_eq!(reverse_export(&exports, file, BROWSER).as_deref(), Some(key));
        assert_eq!(export_target(&exports, key, BROWSER).as_deref(), Some(file));
    }

    #[rstest]
    #[case::utf8("./menu-%C3%A9.js", Some("./menu-%C3%A9.js"))]
    #[case::malformed("./%zz%2", Some("./%zz%2"))]
    #[case::single_pass("./%252F", Some("./%252F"))]
    #[case::hidden_separator("./%C3%A9%2fother", None)]
    #[case::invalid_utf8_before_separator("./%FF%5Cother", None)]
    fn decodes_export_targets_once_for_validation(
        #[case] target: &str,
        #[case] expected: Option<&str>,
    ) {
        let exports = serde_json::json!(target);

        assert_eq!(export_target(&exports, ".", BROWSER).as_deref(), expected);
    }

    #[rstest]
    #[case::leading_dot_slash("./dist/index.js", "dist/index.js", true)]
    #[case::nested("dist/index.js", "dist/index.js", true)]
    #[case::top_level("index.js", "index.js", true)]
    #[case::percent_encoded("./a%20b/c.js", "a%20b/c.js", false)]
    fn normalizes_and_roundtrips_package_paths(
        #[case] raw: &str,
        #[case] canonical: &str,
        #[case] url_verbatim: bool,
    ) {
        let target: PackagePath = raw.parse().unwrap();
        let json = serde_json::to_string(&target).unwrap();

        assert_eq!(target.as_str(), canonical);
        assert_eq!(target.to_string(), canonical);
        assert_eq!(target.as_ref(), canonical);
        assert_eq!(&*target, canonical);
        assert_eq!(target.is_url_verbatim(), url_verbatim);
        assert_eq!(target.join_under(Path::new("/pkg")), Path::new("/pkg").join(canonical));
        assert_eq!(PackagePath::try_from(raw).unwrap(), target);
        assert_eq!(PackagePath::try_from(raw.to_owned()).unwrap(), target);
        assert_eq!(json, serde_json::to_string(canonical).unwrap());
        assert_eq!(serde_json::from_str::<PackagePath>(&json).unwrap(), target);
    }

    #[rstest]
    #[case::empty("")]
    #[case::dot(".")]
    #[case::dot_slash("./")]
    #[case::dot_slash_dot("./.")]
    #[case::redundant_dot("././a.js")]
    #[case::double_slash(".//a")]
    #[case::inner_double_slash("a//b")]
    #[case::trailing_slash("a/")]
    #[case::parent("../x")]
    #[case::dot_parent("./..")]
    #[case::inner_parent("a/../b")]
    #[case::encoded_slash("./a/%2f..")]
    #[case::encoded_backslash("./a%5cb")]
    #[case::backslash("a\\b")]
    #[case::dot_backslash("./a\\b")]
    #[case::dot_node_modules("./node_modules/a")]
    #[case::node_modules("node_modules/a")]
    #[case::encoded_node_modules("./%6eode_modules/a")]
    #[case::absolute("/etc/passwd")]
    fn rejects_invalid_package_paths(#[case] text: &str) {
        let quoted = serde_json::to_string(text).unwrap();

        assert!(text.parse::<PackagePath>().is_err(), "expected {text:?} to fail FromStr");
        assert!(
            serde_json::from_str::<PackagePath>(&quoted).is_err(),
            "expected {text:?} to fail serde"
        );
    }
}

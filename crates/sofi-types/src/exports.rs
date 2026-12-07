//! Resolve package.json exports against the conditions of a package consumer.
#![deny(clippy::std_instead_of_core, clippy::std_instead_of_alloc, clippy::alloc_instead_of_core)]

use alloc::collections::BTreeSet;
use core::{borrow::Borrow, fmt, ops::Deref, str::FromStr};
use std::path::{Component, Path, PathBuf};

/// The text is not a valid `exports` subpath (`"."` or `"./..."`).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0:?} is not a package subpath")]
pub struct InvalidPackageSubpath(String);

/// A validated `exports` subpath (`"."` or `"./<non-empty safe segments>"`),
/// parsed once.
///
/// # Examples
///
/// ```
/// # use sofi_types::exports::{InvalidPackageSubpath, PackageSubpath};
/// # fn main() -> Result<(), InvalidPackageSubpath> {
/// let sub: PackageSubpath = "./button".parse()?;
/// assert_eq!(sub.as_str(), "./button");
/// assert!("../x".parse::<PackageSubpath>().is_err());
/// # Ok(())
/// # }
/// ```
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(try_from = "String")]
pub struct PackageSubpath(Box<str>);

impl PackageSubpath {
    /// The subpath as written.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for PackageSubpath {
    type Error = InvalidPackageSubpath;

    fn try_from(text: String) -> Result<Self, InvalidPackageSubpath> {
        parse_subpath(text)
    }
}

impl TryFrom<&str> for PackageSubpath {
    type Error = InvalidPackageSubpath;

    fn try_from(text: &str) -> Result<Self, InvalidPackageSubpath> {
        is_valid_subpath(text)
            .then(|| Self(text.into()))
            .ok_or_else(|| InvalidPackageSubpath(text.to_owned()))
    }
}

fn parse_subpath(text: String) -> Result<PackageSubpath, InvalidPackageSubpath> {
    if is_valid_subpath(&text) {
        Ok(PackageSubpath(text.into_boxed_str()))
    } else {
        Err(InvalidPackageSubpath(text))
    }
}

impl FromStr for PackageSubpath {
    type Err = InvalidPackageSubpath;

    fn from_str(text: &str) -> Result<Self, InvalidPackageSubpath> {
        Self::try_from(text)
    }
}

impl fmt::Display for PackageSubpath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl AsRef<str> for PackageSubpath {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl Borrow<str> for PackageSubpath {
    fn borrow(&self) -> &str {
        &self.0
    }
}

impl Deref for PackageSubpath {
    type Target = str;

    fn deref(&self) -> &str {
        &self.0
    }
}

/// The text is not a safe relative package target.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0:?} is not a shipped package target")]
pub struct InvalidShippedTarget(String);

/// A validated relative package path without a leading `./` (e.g.
/// `"dist/index.js"`), guaranteed to stay inside a package directory.
///
/// # Examples
///
/// ```
/// # use std::path::Path;
/// # use sofi_types::exports::{InvalidShippedTarget, ShippedTarget};
/// # fn main() -> Result<(), InvalidShippedTarget> {
/// let target: ShippedTarget = "./dist/index.js".parse()?;
/// assert_eq!(target.as_str(), "dist/index.js");
/// assert!(target.is_url_verbatim());
/// assert_eq!(target.join_under(Path::new("/pkg")), Path::new("/pkg/dist/index.js"));
/// # Ok(())
/// # }
/// ```
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(try_from = "String", into = "String")]
pub struct ShippedTarget(Box<str>);

impl ShippedTarget {
    /// The canonical package-relative path without a leading `./`.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Whether this target can be placed verbatim in an import-map URL.
    #[must_use]
    pub fn is_url_verbatim(&self) -> bool {
        safe_url_path(&self.0)
    }

    /// Joins this validated relative target under a package `root` directory.
    #[must_use]
    pub fn join_under(&self, root: &Path) -> PathBuf {
        root.join(&*self.0)
    }
}

impl TryFrom<String> for ShippedTarget {
    type Error = InvalidShippedTarget;

    fn try_from(text: String) -> Result<Self, InvalidShippedTarget> {
        normalize_shipped_target(&text)
            .map(|rel| Self(rel.into()))
            .ok_or(InvalidShippedTarget(text))
    }
}

impl TryFrom<&str> for ShippedTarget {
    type Error = InvalidShippedTarget;

    fn try_from(text: &str) -> Result<Self, InvalidShippedTarget> {
        normalize_shipped_target(text)
            .map(|rel| Self(rel.into()))
            .ok_or_else(|| InvalidShippedTarget(text.to_owned()))
    }
}

impl FromStr for ShippedTarget {
    type Err = InvalidShippedTarget;

    fn from_str(text: &str) -> Result<Self, InvalidShippedTarget> {
        Self::try_from(text)
    }
}

impl From<ShippedTarget> for String {
    fn from(target: ShippedTarget) -> Self {
        target.0.into()
    }
}

impl fmt::Display for ShippedTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl AsRef<str> for ShippedTarget {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl Borrow<str> for ShippedTarget {
    fn borrow(&self) -> &str {
        &self.0
    }
}

impl Deref for ShippedTarget {
    type Target = str;

    fn deref(&self) -> &str {
        &self.0
    }
}

fn is_valid_subpath(text: &str) -> bool {
    text == "." || text.strip_prefix("./").is_some_and(has_safe_relative_segments)
}

fn normalize_shipped_target(text: &str) -> Option<&str> {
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

/// The path `exports` gives `subpath` (`.` or `./sub`); an object of
/// conditions gives its first key that is one of `conditions`.
#[must_use]
pub fn export_target(
    exports: &serde_json::Value,
    subpath: &str,
    conditions: &[&str],
) -> Option<String> {
    let map = exports.as_object().filter(|map| map.keys().any(|key| key.starts_with('.')));
    map.map(|map| {
        // An exact key decides alone: Node does not try patterns after it.
        map.get(subpath)
            .map(|found| condition_target(found, None, conditions))
            .unwrap_or_else(|| pattern_target(map, subpath, conditions))
    })
    .unwrap_or_else(|| {
        (subpath == ".")
            .then_some(exports)
            .and_then(|whole| condition_target(whole, None, conditions))
    })
    .and_then(ExportTarget::path)
}

/// The conditions a browser matches in `exports`.
pub const BROWSER: &[&str] = &["browser", "import", "default"];

/// The subpath (`./sub`) under which `exports` exposes the package file
/// `file` (`./dir/file.js`): the first concrete candidate that resolves
/// back to `file` under [`export_target`], after exact and pattern precedence.
#[must_use]
pub fn reverse_export(
    exports: &serde_json::Value,
    file: &str,
    conditions: &[&str],
) -> Option<String> {
    exports
        .as_object()?
        .iter()
        .filter(|(key, _)| key.as_str() == "." || key.starts_with("./"))
        .find_map(|(key, target)| {
            let target = condition_target(target, None, conditions)?.path()?;
            let candidate = subpath_of(key, &target, file)?;
            (!candidate.contains('*')
                && export_target(exports, &candidate, conditions).as_deref() == Some(file))
            .then_some(candidate)
        })
}

/// The `exports` key `key` with its `*` filled when its `target` matches
/// `file`.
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

/// Exact browser subpaths and wildcard subpaths inferred from shipped files.
#[must_use]
pub fn browser_export_keys(
    exports: &serde_json::Value,
    files: &BTreeSet<String>,
) -> BTreeSet<String> {
    let entries =
        exports.as_object().into_iter().flatten().filter(|(key, _)| key.starts_with("./"));
    let exact = entries.clone().filter(|(key, _)| !key.contains('*')).map(|(key, _)| key.clone());
    let patterns = entries.filter(|(key, _)| key.contains('*')).filter_map(|(key, value)| {
        let target = condition_target(value, None, BROWSER)?.path()?;
        (target != *key && target.contains('*')).then_some((key, target))
    });
    exact
        .chain(patterns.flat_map(|(key, target)| {
            files.iter().filter_map(move |file| subpath_of(key, target.strip_prefix("./")?, file))
        }))
        .collect()
}

/// The target of the `exports` key with one `*` that matches `subpath` with
/// the longest prefix, then the longest key.
fn pattern_target(
    map: &serde_json::Map<String, serde_json::Value>,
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
        .and_then(|(_, captured, target)| condition_target(target, Some(captured), conditions))
}

/// What a target of `exports` gives, when it gives anything.
enum ExportTarget {
    Path(String),
    /// `null`: nothing is exported and no sibling is tried.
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

/// What `target` gives: nothing (`None`: the next sibling is tried), `null` or
/// a path. A string is a path when it is inside the package; an array gives
/// its first path and an empty one `null`; an object gives its first key that
/// is one of `conditions`. `captured` replaces each `*` of a pattern's target.
fn condition_target(
    target: &serde_json::Value,
    captured: Option<&str>,
    conditions: &[&str],
) -> Option<ExportTarget> {
    use serde_json::Value;
    match target {
        Value::String(path) => {
            let path =
                captured.map(|inner| path.replace('*', inner)).unwrap_or_else(|| path.clone());
            is_package_target(&path).then_some(ExportTarget::Path(path))
        }
        Value::Array(targets) if targets.is_empty() => Some(ExportTarget::Null),
        Value::Array(targets) => targets.iter().find_map(|item| {
            condition_target(item, captured, conditions)
                .filter(|found| matches!(found, ExportTarget::Path(_)))
        }),
        Value::Object(object) => object
            .iter()
            .filter(|(name, _)| conditions.contains(&name.as_str()))
            .find_map(|(_, found)| condition_target(found, captured, conditions)),
        Value::Null => Some(ExportTarget::Null),
        Value::Bool(_) | Value::Number(_) => None,
    }
}

/// Whether `path` starts with `./` and has no segment after it that decodes
/// to `.`, `..` or `node_modules`, or that hides a separator as `%2F` or
/// `%5C`, so it stays inside the package, as in Node's resolver.
#[must_use]
pub fn is_package_target(path: &str) -> bool {
    path.strip_prefix("./").is_some_and(|rest| rest.split(['/', '\\']).all(is_inner_segment))
}

/// Whether the path `segment`, once percent-decoded, is not `.`, `..` or
/// `node_modules` (any case) and holds no `/` or `\`.
fn is_inner_segment(segment: &str) -> bool {
    let decoded = percent_decoded(segment).to_ascii_lowercase();
    !decoded.contains(['/', '\\']) && !matches!(decoded.as_str(), "." | ".." | "node_modules")
}

/// `text` with each `%XX` replaced by the byte it names, once; a malformed
/// escape stays as written.
fn percent_decoded(text: &str) -> String {
    text.split('%')
        .enumerate()
        .map(|(at, part)| match (at, escape(part)) {
            (0, _) => part.to_owned(),
            (_, Some((byte, rest))) => format!("{}{rest}", char::from(byte)),
            (_, None) => format!("%{part}"),
        })
        .collect()
}

/// The byte the two hex digits that start `part` name, and what follows them.
fn escape(part: &str) -> Option<(u8, &str)> {
    let (hex, rest) = part.split_at_checked(2)?;
    let all_hex = hex.bytes().all(|b| b.is_ascii_hexdigit());
    all_hex.then(|| u8::from_str_radix(hex, 16).ok()).flatten().map(|byte| (byte, rest))
}

/// Whether a package-relative path can be used verbatim in an import-map URL.
#[must_use]
pub fn safe_url_path(path: &str) -> bool {
    path.split('/').all(|segment| !segment.is_empty() && segment != "." && segment != "..")
        && !path.contains(['\\', '?', '#', '%', '*'])
        && !path.contains(char::is_control)
}

/// The file of the package that its bare name loads in a browser: `exports`
/// for `.`, else `module`, `main`, `index.js`.
#[must_use]
pub fn browser_entry(package_json: &serde_json::Value) -> String {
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
    use super::*;

    #[test]
    fn empty_module_does_not_hide_main() {
        let manifest = serde_json::json!({"module": "", "main": "./main.js"});
        assert_eq!(browser_entry(&manifest), "main.js");
    }

    #[rstest::rstest]
    #[case("./dist/button.js", "./public/button")]
    #[case("./dist/ui/card.js", "./public/ui/card")]
    #[case("./dist/index.js", "./index")]
    fn reverse_skips_shadowed_candidates_and_continues_to_a_public_alias(
        #[case] file: &str,
        #[case] key: &str,
    ) {
        let exports = serde_json::json!({
            "./*": "./dist/*.js", "./button": null,
            "./ui/*": "./other/*.js", "./public/*": "./dist/*.js"
        });
        assert_eq!(reverse_export(&exports, file, BROWSER).as_deref(), Some(key));
        assert_eq!(export_target(&exports, key, BROWSER).as_deref(), Some(file));
    }

    #[rstest::rstest]
    fn valid_package_subpaths_roundtrip(
        #[values(".", "./index.js", "./dist/button.js", "./*", "./a%20b/c.js")] text: &str,
    ) {
        let sub: PackageSubpath = text.parse().unwrap();
        assert_eq!(sub.to_string(), text);
        assert_eq!(sub.as_str(), text);
        assert_eq!(sub.as_ref(), text);
        assert_eq!(&*sub, text);
        assert_eq!(PackageSubpath::try_from(text).unwrap(), sub);
        assert_eq!(PackageSubpath::try_from(text.to_owned()).unwrap(), sub);
        assert_eq!(sub.to_string().parse::<PackageSubpath>().unwrap(), sub);
        let json = serde_json::to_string(&sub).unwrap();
        assert_eq!(serde_json::from_str::<PackageSubpath>(&json).unwrap(), sub);
    }

    #[rstest::rstest]
    fn invalid_package_subpaths_are_rejected_by_from_str_and_serde(
        #[values(
            "",
            "index.js",
            "./",
            ".//a",
            "./a/",
            "../x",
            "./..",
            "./.",
            "./a/../b",
            "./a/%2f..",
            "./a/%2F..",
            "./a%5cb",
            "./a\\b",
            "./node_modules/a",
            "./%6eode_modules/a",
            "./Node%5Fmodules/a",
            "/etc/passwd"
        )]
        text: &str,
    ) {
        assert!(text.parse::<PackageSubpath>().is_err(), "expected {text:?} to fail FromStr");
        let quoted = serde_json::to_string(text).unwrap();
        assert!(
            serde_json::from_str::<PackageSubpath>(&quoted).is_err(),
            "expected {text:?} to fail serde"
        );
    }

    #[rstest::rstest]
    #[case("./dist/index.js", "dist/index.js", true)]
    #[case("dist/index.js", "dist/index.js", true)]
    #[case("index.js", "index.js", true)]
    #[case("./a%20b/c.js", "a%20b/c.js", false)]
    fn valid_shipped_targets_normalize_and_roundtrip(
        #[case] raw: &str,
        #[case] canonical: &str,
        #[case] url_verbatim: bool,
    ) {
        let target: ShippedTarget = raw.parse().unwrap();
        assert_eq!(target.as_str(), canonical);
        assert_eq!(target.to_string(), canonical);
        assert_eq!(target.as_ref(), canonical);
        assert_eq!(&*target, canonical);
        assert_eq!(target.is_url_verbatim(), url_verbatim);
        assert_eq!(target.join_under(Path::new("/pkg")), Path::new("/pkg").join(canonical));
        assert_eq!(ShippedTarget::try_from(raw).unwrap(), target);
        assert_eq!(ShippedTarget::try_from(raw.to_owned()).unwrap(), target);
        assert_eq!(target.to_string().parse::<ShippedTarget>().unwrap(), target);
        let json = serde_json::to_string(&target).unwrap();
        assert_eq!(json, serde_json::to_string(canonical).unwrap());
        assert_eq!(serde_json::from_str::<ShippedTarget>(&json).unwrap(), target);
    }

    #[rstest::rstest]
    fn invalid_shipped_targets_are_rejected_by_from_str_and_serde(
        #[values(
            "",
            ".",
            "./",
            "./.",
            "././a.js",
            ".//a",
            "a//b",
            "a/",
            "../x",
            "./..",
            "a/../b",
            "./a/%2f..",
            "./a%5cb",
            "a\\b",
            "./a\\b",
            "./node_modules/a",
            "node_modules/a",
            "./%6eode_modules/a",
            "/etc/passwd"
        )]
        text: &str,
    ) {
        assert!(text.parse::<ShippedTarget>().is_err(), "expected {text:?} to fail FromStr");
        let quoted = serde_json::to_string(text).unwrap();
        assert!(
            serde_json::from_str::<ShippedTarget>(&quoted).is_err(),
            "expected {text:?} to fail serde"
        );
    }
}

//! Resolves `package.json` `exports` against consumer conditions.

use alloc::borrow::Cow;
use core::{fmt, iter, marker::PhantomData};
use std::path::{Component, Path, PathBuf};

use serde::{
    Deserialize, Deserializer,
    de::{DeserializeSeed, MapAccess, SeqAccess, Visitor},
};

const MAX_EXPORT_DEPTH: usize = 64;

/// Preserves declaration order in a `package.json` export target.
/// Deserialization and resolution allow up to 64 nested objects and arrays.
///
/// # Examples
///
/// ```
/// # use sofi_types::exports::{BROWSER, ExportNode, export_target};
/// # fn main() -> serde_json::Result<()> {
/// let exports: ExportNode = serde_json::from_str(
///     r#"{"default":"./first.js","browser":"./second.js"}"#,
/// )?;
/// assert_eq!(export_target(&exports, ".", BROWSER).as_deref(), Some("./first.js"));
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExportNode {
    /// A target path, possibly containing a wildcard.
    String(Box<str>),
    /// Fallback targets in preference order.
    Array(Box<[ExportNode]>),
    /// Subpaths or conditions in declaration order.
    Object(Box<[(Box<str>, ExportNode)]>),
    /// An explicit block prevents trying sibling conditions.
    Null,
    /// Unsupported scalars leave sibling conditions eligible.
    Other,
}

impl<'de> Deserialize<'de> for ExportNode {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(ExportVisitor { remaining: MAX_EXPORT_DEPTH })
    }
}

#[derive(Clone, Copy)]
struct ExportVisitor {
    remaining: usize,
}

impl ExportVisitor {
    fn child<E: serde::de::Error>(self) -> Result<Self, E> {
        let remaining = self
            .remaining
            .checked_sub(1)
            .ok_or_else(|| E::custom("package exports exceed the maximum nesting depth"))?;
        Ok(Self { remaining })
    }
}

impl<'de> DeserializeSeed<'de> for ExportVisitor {
    type Value = ExportNode;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        deserializer.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for ExportVisitor {
    type Value = ExportNode;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a package export target")
    }

    fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<ExportNode, M::Error> {
        let child = self.child()?;
        iter::from_fn(|| map.next_entry_seed(PhantomData, child).transpose())
            .collect::<Result<_, _>>()
            .map(ExportNode::Object)
    }

    fn visit_seq<S: SeqAccess<'de>>(self, mut seq: S) -> Result<ExportNode, S::Error> {
        let child = self.child()?;
        iter::from_fn(|| seq.next_element_seed(child).transpose())
            .collect::<Result<_, _>>()
            .map(ExportNode::Array)
    }

    fn visit_str<E>(self, v: &str) -> Result<ExportNode, E> {
        Ok(ExportNode::String(v.into()))
    }

    fn visit_string<E>(self, v: String) -> Result<ExportNode, E> {
        Ok(ExportNode::String(v.into()))
    }

    fn visit_unit<E>(self) -> Result<ExportNode, E> {
        Ok(ExportNode::Null)
    }

    fn visit_bool<E>(self, _: bool) -> Result<ExportNode, E> {
        Ok(ExportNode::Other)
    }

    fn visit_i64<E>(self, _: i64) -> Result<ExportNode, E> {
        Ok(ExportNode::Other)
    }

    fn visit_u64<E>(self, _: u64) -> Result<ExportNode, E> {
        Ok(ExportNode::Other)
    }

    fn visit_f64<E>(self, _: f64) -> Result<ExportNode, E> {
        Ok(ExportNode::Other)
    }
}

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
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Deserialize)]
#[serde(try_from = "String")]
pub struct PackagePath(Box<str>);

impl_str_newtype!(
    PackagePath,
    err = InvalidPackagePath,
    parse = parse_package_path,
    doc = "Returns the canonical package-relative path without a leading `./`."
);

impl PackagePath {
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
/// # fn main() -> serde_json::Result<()> {
/// let exports = serde_json::from_str(r#"{ ".": { "browser": "./dist/index.js" } }"#)?;
/// assert_eq!(export_target(&exports, ".", BROWSER).as_deref(), Some("./dist/index.js"));
/// # Ok(())
/// # }
/// ```
#[must_use]
pub fn export_target(exports: &ExportNode, subpath: &str, conditions: &[&str]) -> Option<String> {
    let target = if let ExportNode::Object(entries) = exports
        && entries.iter().any(|(key, _)| key.starts_with('.'))
    {
        // An exact key decides alone: Node does not try patterns after it.
        match entries.iter().find(|(key, _)| key.as_ref() == subpath) {
            Some((_, found)) => resolve_conditions(found, None, conditions, 1),
            None => pattern_target(entries, subpath, conditions),
        }
    } else if subpath == "." {
        resolve_conditions(exports, None, conditions, 0)
    } else {
        None
    };
    target.and_then(ExportTarget::path)
}

/// Lists the conditions a browser matches in `exports`.
pub const BROWSER: &[&str] = &["browser", "import", "default"];

/// Finds the first concrete `exports` subpath resolving back to `file`.
///
/// # Examples
///
/// ```
/// use sofi_types::exports::{BROWSER, reverse_export};
/// # fn main() -> serde_json::Result<()> {
/// let exports = serde_json::from_str(r#"{ "./button": "./dist/button.js" }"#)?;
/// assert_eq!(reverse_export(&exports, "./dist/button.js", BROWSER).as_deref(), Some("./button"));
/// # Ok(())
/// # }
/// ```
#[must_use]
pub fn reverse_export(exports: &ExportNode, file: &str, conditions: &[&str]) -> Option<String> {
    let ExportNode::Object(entries) = exports else { return None };
    entries.iter().filter(|(key, _)| key.as_ref() == "." || key.starts_with("./")).find_map(
        |(key, target)| {
            let target = resolve_conditions(target, None, conditions, 1)?.path()?;
            let candidate = subpath_of(key, &target, file)?;
            (!candidate.contains('*')
                && export_target(exports, &candidate, conditions).as_deref() == Some(file))
            .then_some(candidate)
        },
    )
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

fn pattern_target(
    map: &[(Box<str>, ExportNode)],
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
        .and_then(|(_, captured, target)| resolve_conditions(target, Some(captured), conditions, 1))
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
    target: &ExportNode,
    captured: Option<&str>,
    conditions: &[&str],
    depth: usize,
) -> Option<ExportTarget> {
    match target {
        ExportNode::String(path) => {
            let path =
                captured.map(|inner| path.replace('*', inner)).unwrap_or_else(|| path.to_string());
            is_package_target(&path).then_some(ExportTarget::Path(path))
        }
        ExportNode::Array(_) | ExportNode::Object(_) if depth >= MAX_EXPORT_DEPTH => None,
        ExportNode::Array(targets) if targets.is_empty() => Some(ExportTarget::Null),
        ExportNode::Array(targets) => targets.iter().find_map(|item| {
            resolve_conditions(item, captured, conditions, depth + 1)
                .filter(|found| matches!(found, ExportTarget::Path(_)))
        }),
        ExportNode::Object(object) => object
            .iter()
            .filter(|(name, _)| conditions.contains(&name.as_ref()))
            .find_map(|(_, found)| resolve_conditions(found, captured, conditions, depth + 1)),
        ExportNode::Null => Some(ExportTarget::Null),
        ExportNode::Other => None,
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
    let mut rest = segment.as_bytes();
    if !rest.contains(&b'%') {
        return Cow::Borrowed(rest);
    }
    Cow::Owned(iter::from_fn(|| next_decoded_byte(&mut rest)).collect())
}

fn next_decoded_byte(rest: &mut &[u8]) -> Option<u8> {
    let &first = rest.split_off_first()?;
    if first == b'%'
        && let Some((digits, tail)) = rest.split_first_chunk::<2>()
        && let Ok(hex) = core::str::from_utf8(digits)
        && let Ok(decoded) = u8::from_str_radix(hex, 16)
    {
        *rest = tail;
        return Some(decoded);
    }
    Some(first)
}

/// Returns `true` when a package-relative path can be used verbatim in a browser URL.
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

#[cfg(test)]
mod tests {
    use std::path::Path;

    use rstest::rstest;

    use crate::exports::{BROWSER, ExportNode, PackagePath, export_target, reverse_export};

    #[rstest]
    #[case::arrays("[", "]")]
    #[case::conditions(r#"{"default":"#, "}")]
    fn bounds_nested_export_targets(#[case] open: &str, #[case] close: &str) {
        let nested =
            |depth| format!(r#"{}"./index.js"{}"#, open.repeat(depth), close.repeat(depth));
        let exports: ExportNode = serde_json::from_str(&nested(64)).unwrap();
        assert_eq!(export_target(&exports, ".", BROWSER).as_deref(), Some("./index.js"));

        for depth in [65, 100] {
            assert!(serde_json::from_str::<ExportNode>(&nested(depth)).unwrap_err().is_data());
        }
    }

    #[test]
    fn subpath_resolution_counts_the_root_even_for_hand_built_exports() {
        let leaf = ExportNode::String("./index.js".into());
        let target = (0..64).fold(leaf, |node, _| ExportNode::Array(Box::new([node])));
        let exports = ExportNode::Object(Box::new([(".".into(), target)]));

        assert_eq!(export_target(&exports, ".", BROWSER), None);
        assert_eq!(reverse_export(&exports, "./index.js", BROWSER), None);
    }

    #[rstest]
    #[case::shadowed_null("./dist/button.js", "./public/button")]
    #[case::shadowed_wildcard("./dist/ui/card.js", "./public/ui/card")]
    #[case::unshadowed_wildcard("./dist/index.js", "./index")]
    fn skips_shadowed_exports_for_public_alias(#[case] file: &str, #[case] key: &str) {
        let exports = serde_json::from_str(
            r#"{
            "./*": "./dist/*.js", "./button": null,
            "./ui/*": "./other/*.js", "./public/*": "./dist/*.js"
        }"#,
        )
        .unwrap();

        assert_eq!(reverse_export(&exports, file, BROWSER).as_deref(), Some(key));
        assert_eq!(export_target(&exports, key, BROWSER).as_deref(), Some(file));
    }

    #[rstest]
    #[case::utf8("./menu-%C3%A9.js", Some("./menu-%C3%A9.js"))]
    #[case::literal_utf8_and_escape("./é%20menu.js", Some("./é%20menu.js"))]
    #[case::malformed("./%zz%2", Some("./%zz%2"))]
    #[case::single_pass("./%252F", Some("./%252F"))]
    #[case::hidden_separator("./%C3%A9%2fother", None)]
    #[case::literal_utf8_before_separator("./é%2f", None)]
    #[case::invalid_utf8_before_separator("./%FF%5Cother", None)]
    fn decodes_export_targets_once_for_validation(
        #[case] target: &str,
        #[case] expected: Option<&str>,
    ) {
        let exports = ExportNode::String(target.into());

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
        let json = serde_json::to_string(raw).unwrap();

        assert_eq!(target.as_str(), canonical);
        assert_eq!(target.to_string(), canonical);
        assert_eq!(crate::exports::safe_url_path(target.as_str()), url_verbatim);
        assert_eq!(target.join_under(Path::new("/pkg")), Path::new("/pkg").join(canonical));
        assert_eq!(PackagePath::try_from(raw.to_owned()).unwrap(), target);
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
    #[case::encoded_backslash_after_unicode("./aé%5cb")]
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

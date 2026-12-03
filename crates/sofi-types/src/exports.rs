//! Resolve package.json exports against the conditions of a package consumer.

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
/// `file` (`./dir/file.js`): the first key whose target, picked as
/// [`export_target`] picks it, is `file` or a pattern matching it.
#[must_use]
pub fn reverse_export(
    exports: &serde_json::Value,
    file: &str,
    conditions: &[&str],
) -> Option<String> {
    exports.as_object()?.iter().find_map(|(key, target)| {
        match condition_target(target, None, conditions)? {
            ExportTarget::Path(target) => subpath_of(key, &target, file),
            ExportTarget::Null => None,
        }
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
    files: &std::collections::BTreeSet<String>,
) -> std::collections::BTreeSet<String> {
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

/// The file of the package that its bare name loads in a browser: `exports`
/// for `.`, else `module`, `main`, `index.js`.
#[must_use]
pub fn browser_entry(package_json: &serde_json::Value) -> String {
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

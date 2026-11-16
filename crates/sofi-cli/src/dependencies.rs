//! What `sofi vendor` and the generation jobs share: a library's package.json
//! and its lock.

pub(crate) mod package_json;

/// A string field of package.json.
pub(crate) fn package_field(package_json: &str, key: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(package_json).ok()?;
    value.get(key)?.as_str().map(str::to_owned)
}

//! Dependency handling the commands share: the config file, `.npmrc`, the
//! registry and the resolution of a tree.

pub(crate) mod config_file;
pub(crate) mod fetch;
pub(crate) mod npmrc;
pub(crate) mod program;
pub(crate) mod registry;
pub(crate) mod resolve;
pub(crate) mod types;

/// A string field of package.json.
pub(crate) fn package_field(package_json: Option<&str>, keys: &[&str]) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(package_json?).ok()?;
    keys.iter().find_map(|key| value.get(key)?.as_str().map(str::to_owned))
}

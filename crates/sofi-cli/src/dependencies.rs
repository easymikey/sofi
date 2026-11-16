//! Dependency handling the commands share: the config file, `.npmrc`, the
//! registry and the resolution of a tree.

pub(crate) mod add;
pub(crate) mod config_file;
pub(crate) mod fetch;
pub(crate) mod init;
pub(crate) mod npmrc;
pub(crate) mod package_json;
pub(crate) mod program;
pub(crate) mod project;
pub(crate) mod registry;
pub(crate) mod remove;
pub(crate) mod update;

// The types and the resolver live in the pure crate; the old paths stay for
// every call site.
pub(crate) use sofi_core::{package as types, resolve};

/// A string field of package.json.
pub(crate) fn package_field(package_json: Option<&str>, keys: &[&str]) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(package_json?).ok()?;
    keys.iter().find_map(|key| value.get(key)?.as_str().map(str::to_owned))
}

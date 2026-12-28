mod add;
mod audit;
mod init;
mod manifest;
mod outdated;
mod pins;
mod prune;
mod registry;
mod registry_dependency;
mod remove;
mod script;
mod update;
mod why;

use std::path::Path;

use crate::support::TestResult;

/// The string at the JSON `pointer` into `sofi.toml` of `dir`.
pub(crate) fn value(dir: &Path, pointer: &str) -> TestResult<Option<String>> {
    let table: serde_json::Value =
        toml_edit::de::from_str(&std::fs::read_to_string(dir.join("sofi.toml"))?)?;
    Ok(table.pointer(pointer).and_then(serde_json::Value::as_str).map(str::to_owned))
}

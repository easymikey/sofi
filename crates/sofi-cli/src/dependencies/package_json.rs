//! The package.json of a library: its name, its `customElements` field and
//! what it depends on.
use std::path::{Path, PathBuf};

use super::{
    package_field,
    program::{Failure, IoCause},
};
use crate::error::Error as JobError;

/// The path and the text of the package.json of the library `library`.
pub(crate) fn read(library: &Path) -> Result<(PathBuf, String), JobError> {
    let path = library.join("package.json");
    std::fs::read_to_string(&path)
        .map(|text| (path.clone(), text))
        .map_err(|error| JobError::File(Failure::Read { path, cause: IoCause(error.kind()) }))
}

/// The `name` of the library in the directory `library`, which must have one
/// and a `customElements` field.
pub(crate) fn library_name_at(library: &Path) -> Result<String, JobError> {
    let (path, text) = read(library)?;
    library_name(&path, &text)
}

/// The `name` in the `text` of a library's package.json at `package_json`,
/// which must have one and a `customElements` field.
pub(crate) fn library_name(package_json: &Path, text: &str) -> Result<String, JobError> {
    let path = package_json.to_path_buf();
    package_field(Some(text), &["customElements"])
        .ok_or_else(|| JobError::NoCustomElements { path: path.clone() })?;
    package_field(Some(text), &["name"]).ok_or(JobError::NoName { path })
}

/// The (name, range) of the packages the package.json `text` at `package_json`
/// needs at run time: its `dependencies` and `peerDependencies`; text that is
/// not JSON is an error, not no dependencies.
pub(crate) fn library_dependencies(
    package_json: &Path,
    text: &str,
) -> Result<Vec<(String, String)>, JobError> {
    let package: serde_json::Value =
        serde_json::from_str(text).map_err(|error: serde_json::Error| JobError::NotJson {
            path: package_json.to_path_buf(),
            line: error.line(),
            column: error.column(),
        })?;
    Ok(["dependencies", "peerDependencies"]
        .iter()
        .filter_map(|field| package.get(field)?.as_object())
        .flatten()
        .filter_map(|(name, range)| Some((name.clone(), range.as_str()?.to_owned())))
        .collect())
}

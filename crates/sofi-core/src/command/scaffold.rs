//! Guarded edits for the Cargo half of `init --build-rs`. Keep an existing dependency source.
use std::path::PathBuf;

use sofi_types::codegen::Backend;
use toml_edit::{Array, DocumentMut, InlineTable, Item, Table, Value};

use crate::{
    command::init::Error,
    config::{ConfigEntries, Dependency},
};

type ManifestEdit = (PathBuf, String);

pub(in crate::command) fn library_backend(entry: &Dependency, fallback: Backend) -> Backend {
    match entry {
        Dependency::WithOutput(library) => library.settings.backend,
        Dependency::WithoutOutput(_, options) => options.backend.unwrap_or(fallback),
    }
}

pub(in crate::command) fn build_features(
    entries: &ConfigEntries,
) -> impl Iterator<Item = &'static str> {
    let fallback = entries.build.backend.unwrap_or_default();
    let backends: alloc::collections::BTreeSet<&'static str> = core::iter::once(fallback)
        .chain(entries.dependencies.values().map(|entry| library_backend(entry, fallback)))
        .filter(|&backend| backend != Backend::Html)
        .map(Backend::name)
        .collect();
    core::iter::once("build").chain(backends)
}

fn ensure_build_dependency(
    text: &str,
    required_features: impl IntoIterator<Item = &'static str>,
    sofi_version: &str,
) -> Result<String, Error> {
    let mut doc: DocumentMut = text.parse().map_err(|source| Error::Manifest(Box::new(source)))?;
    let dependencies = doc
        .entry("build-dependencies")
        .or_insert_with(|| Item::Table(Table::new()))
        .as_table_like_mut()
        .ok_or(Error::BuildDependencies)?;
    let dep = dependencies.entry("sofi").or_insert_with(|| {
        let table = InlineTable::from_iter([
            ("version", Value::from(format!("={sofi_version}"))),
            ("default-features", Value::from(false)),
        ]);
        Item::Value(Value::InlineTable(table))
    });
    if let Some(version) = dep.as_str() {
        let table = InlineTable::from_iter([("version", Value::from(version))]);
        *dep = Item::Value(Value::InlineTable(table));
    }
    let dep = dep.as_table_like_mut().ok_or(Error::Dependency)?;
    if dep.get("package").and_then(Item::as_str).is_some_and(|p| p != "sofi") {
        return Err(Error::Alias);
    }
    let features = dep
        .entry("features")
        .or_insert_with(|| toml_edit::value(Array::new()))
        .as_array_mut()
        .ok_or(Error::Features)?;
    for required in required_features {
        ensure_feature(features, required);
    }
    Ok(doc.to_string())
}

fn ensure_feature(features: &mut Array, required: &str) {
    if !features.iter().any(|f| f.as_str() == Some(required)) {
        features.push(required);
    }
}

/// The selected config can itself be the Cargo manifest. Return only one edit per file.
pub(in crate::command) fn edits(
    config: ManifestEdit,
    manifest: Option<ManifestEdit>,
    required_features: impl IntoIterator<Item = &'static str>,
    sofi_version: &str,
) -> Result<(ManifestEdit, Option<ManifestEdit>), Error> {
    let Some((path, original)) = manifest else {
        return Ok((config, None));
    };
    if path == config.0 {
        return Ok((
            (path, ensure_build_dependency(&config.1, required_features, sofi_version)?),
            None,
        ));
    }
    let edited = ensure_build_dependency(&original, required_features, sofi_version)?;
    Ok((config, (edited != original).then_some((path, edited))))
}

#[cfg(test)]
mod tests {
    use crate::diagnostics::Diagnostic as _;

    use crate::command::scaffold::edits;

    #[rstest::rstest]
    #[case::toml("token = 'private' ???", "SOFI0913")]
    #[case::table("build-dependencies = 1", "SOFI0914")]
    #[case::dependency("build-dependencies.sofi = 1", "SOFI0915")]
    #[case::alias("build-dependencies.sofi.package = 'other'", "SOFI0916")]
    #[case::features("build-dependencies.sofi.features = 'build'", "SOFI0917")]
    fn scaffold_failures_are_distinct_and_hide_raw_toml(#[case] text: &str, #[case] code: &str) {
        let error = edits(
            ("sofi.toml".into(), String::new()),
            Some(("Cargo.toml".into(), text.into())),
            ["build", "maud"],
            "7.8.9",
        )
        .unwrap_err();
        assert!(!error.to_string().contains("private"));
        assert_eq!(error.code().unwrap(), code);
    }
}

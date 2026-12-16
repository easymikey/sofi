//! Guarded edits for the Cargo half of `init --build-rs`. Keep an existing dependency source.
use super::init::Error;
use std::path::PathBuf;
use toml_edit::{Array, DocumentMut, InlineTable, Item, Table, Value};

type Edit = (PathBuf, String);

fn build_dependency(text: &str) -> Result<String, Error> {
    let mut doc: DocumentMut = text.parse().map_err(|source| Error::Manifest(Box::new(source)))?;
    let deps = doc
        .entry("build-dependencies")
        .or_insert_with(|| Item::Table(Table::new()))
        .as_table_like_mut()
        .ok_or(Error::BuildDependencies)?;
    let dep = deps.entry("sofi").or_insert_with(|| toml_edit::value(env!("CARGO_PKG_VERSION")));
    if let Some(version) = dep.as_str() {
        let mut table = InlineTable::new();
        table.insert("version", Value::from(version));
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
    if !features.iter().any(|f| f.as_str() == Some("build")) {
        features.push("build");
    }
    Ok(doc.to_string())
}

/// The selected config can itself be the Cargo manifest. Return only one edit per file.
pub(super) fn edits(config: Edit, manifest: Option<Edit>) -> Result<(Edit, Option<Edit>), Error> {
    let Some((path, original)) = manifest else {
        return Ok((config, None));
    };
    if path == config.0 {
        return Ok(((path, build_dependency(&config.1)?), None));
    }
    let edited = build_dependency(&original)?;
    Ok((config, (edited != original).then_some((path, edited))))
}

#[cfg(test)]
mod tests {
    use super::*;
    use miette::Diagnostic as _;

    #[rstest::rstest]
    #[case::toml("token = 'private' ???", "SOFI0913")]
    #[case::table("build-dependencies = 1", "SOFI0914")]
    #[case::dependency("build-dependencies.sofi = 1", "SOFI0915")]
    #[case::alias("build-dependencies.sofi.package = 'other'", "SOFI0916")]
    #[case::features("build-dependencies.sofi.features = 'build'", "SOFI0917")]
    fn scaffold_failures_are_distinct_and_hide_raw_toml(#[case] text: &str, #[case] code: &str) {
        let error =
            edits(("sofi.toml".into(), String::new()), Some(("Cargo.toml".into(), text.into())))
                .unwrap_err();
        assert!(!error.to_string().contains("private"));
        assert_eq!(error.code().unwrap().to_string(), code);
    }
}

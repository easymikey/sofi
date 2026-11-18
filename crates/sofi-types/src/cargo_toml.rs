//! The way to the config in a `Cargo.toml`: its `[package.metadata.sofi]` table.

/// A `Cargo.toml` read for its `[package.metadata.sofi]` table alone, as a
/// `T`; the rest of the file is the business of cargo.
///
/// # Examples
///
/// ```
/// use serde::de::IgnoredAny;
/// use sofi_types::cargo_toml::CargoToml;
///
/// # fn main() -> Result<(), serde_json::Error> {
/// let with = r#"{"package": {"metadata": {"sofi": {}}}}"#;
/// let without = r#"{"package": {"name": "app"}}"#;
/// assert!(serde_json::from_str::<CargoToml<IgnoredAny>>(with)?.into_table().is_some());
/// assert!(serde_json::from_str::<CargoToml<IgnoredAny>>(without)?.into_table().is_none());
/// # Ok(())
/// # }
/// ```
#[derive(Debug, serde::Deserialize)]
pub struct CargoToml<T> {
    package: Option<Package<T>>,
}

#[derive(Debug, serde::Deserialize)]
struct Package<T> {
    metadata: Option<Metadata<T>>,
}

#[derive(Debug, serde::Deserialize)]
struct Metadata<T> {
    sofi: Option<T>,
}

impl<T> CargoToml<T> {
    /// The `[package.metadata.sofi]` table; none when the file has no such
    /// table.
    #[must_use]
    pub fn into_table(self) -> Option<T> {
        self.package?.metadata?.sofi
    }
}

//! Sofi configuration in `[package.metadata.sofi]`.

use crate::record::Record;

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
    package: Option<Record<Package<T>>>,
}

#[derive(Debug, serde::Deserialize)]
struct Package<T> {
    metadata: Option<Record<Metadata<T>>>,
}

#[derive(Debug, serde::Deserialize)]
struct Metadata<T> {
    sofi: Option<Record<T>>,
}

impl<T> CargoToml<T> {
    /// Extracts the `[package.metadata.sofi]` table if present.
    ///
    /// # Examples
    ///
    /// ```
    /// # use serde::de::IgnoredAny;
    /// # use sofi_types::cargo_toml::CargoToml;
    /// # fn main() -> Result<(), serde_json::Error> {
    /// let doc: CargoToml<IgnoredAny> = serde_json::from_str(r#"{"package":{"metadata":{"sofi":{}}}}"#)?;
    /// assert!(doc.into_table().is_some());
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn into_table(self) -> Option<T> {
        let Record(package) = self.package?;
        let Record(metadata) = package.metadata?;
        metadata.sofi.map(|Record(config)| config)
    }
}

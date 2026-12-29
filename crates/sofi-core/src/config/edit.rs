//! Read and edit TOML documents for standalone project settings.

#[cfg(feature = "cli")]
mod registry;

use alloc::collections::BTreeMap;
use core::fmt::Write as _;
use std::path::{Path, PathBuf};

use serde::Deserialize as _;
use sofi_types::package_name::PackageName;
#[cfg(feature = "cli")]
use sofi_types::registry_url::RegistryUrl;
use toml::{Table, Value, de::DeTable};

use crate::config::{DEPENDENCIES, Error, PINS, Source};

const VERSION: &str = "version";
const PATH: &str = "path";
const REGISTRY: &str = "registry";

/// Edits standalone project settings.
///
/// # Examples
/// ```
/// use sofi_core::config::{ConfigDocument, Source};
/// let doc = ConfigDocument::parse("sofi.toml".as_ref(), "[dependencies]\n")?;
/// let doc = doc.with_dependency(&"kit".parse()?, &Source::Path("kit".into()))?;
/// assert!(doc.text().contains("path = \"kit\""));
/// # Ok::<(), sofi_core::config::Error>(())
/// ```
#[derive(Debug, Clone)]
pub struct ConfigDocument {
    doc: Table,
    dependency_order: Vec<String>,
    /// The config file, to name in the problems of its entries.
    path: PathBuf,
}

fn dependency_order(root: &DeTable<'_>) -> Vec<String> {
    let Some(entries) = root.get(DEPENDENCIES).and_then(|value| value.get_ref().as_table()) else {
        return Vec::new();
    };
    // The parser exposes source spans even when the map sorts keys alphabetically.
    let mut keys: Vec<_> = entries.keys().collect();
    keys.sort_unstable_by_key(|key| key.span().start);
    keys.into_iter().map(|key| key.get_ref().as_ref().to_owned()).collect()
}

impl ConfigDocument {
    /// Parses a standalone configuration, accepting an empty document for new projects.
    ///
    /// # Errors
    ///
    /// Rejects invalid TOML, a reserved path, or inline pins.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::path::Path;
    ///
    /// use sofi_core::config::ConfigDocument;
    ///
    /// # fn main() -> Result<(), sofi_core::config::Error> {
    /// let doc = ConfigDocument::parse(Path::new("sofi.toml"), "[dependencies]\n")?;
    /// assert_eq!(doc.text(), "[dependencies]\n");
    /// # Ok(())
    /// # }
    /// ```
    pub fn parse(path: &Path, text: &str) -> Result<Self, Error> {
        crate::config::check_path(path)?;
        let invalid = |source| Error::Toml { path: path.to_owned(), source: Box::new(source) };
        let parsed = DeTable::parse(text).map_err(invalid)?;
        let dependency_order = dependency_order(parsed.get_ref());
        let doc = Table::deserialize(toml::Deserializer::from(parsed)).map_err(invalid)?;
        crate::config::reject_inline_pins(path, doc.contains_key(PINS))?;
        Ok(Self { doc, dependency_order, path: path.to_owned() })
    }

    /// Checks for a written version so a bare `add` can leave it intact for validation.
    ///
    /// # Examples
    /// ```
    /// use sofi_core::config::ConfigDocument;
    /// let doc = ConfigDocument::parse("sofi.toml".as_ref(), "[dependencies]\nlit = '^3'")?;
    /// assert!(doc.has_version(&"lit".parse()?));
    /// # Ok::<(), sofi_core::config::Error>(())
    /// ```
    #[cfg(feature = "cli")]
    #[must_use]
    pub fn has_version(&self, name: &PackageName) -> bool {
        self.doc
            .get(DEPENDENCIES)
            .and_then(Value::as_table)
            .and_then(|deps| deps.get(name.as_str()))
            .is_some_and(|entry| entry.is_str() || entry.get(VERSION).is_some())
    }

    /// Appends a dependency or replaces its source in place, keeping its other settings.
    ///
    /// # Errors
    /// Rejects a malformed dependencies table.
    ///
    /// # Examples
    /// ```
    /// use sofi_core::config::{ConfigDocument, Source};
    /// let doc = ConfigDocument::parse("sofi.toml".as_ref(), "")?;
    /// let doc = doc.with_dependency(&"lit".parse()?, &Source::Registry("^3".parse()?))?;
    /// assert!(doc.text().contains("lit = \"^3\""));
    /// # Ok::<(), sofi_core::config::Error>(())
    /// ```
    pub fn with_dependency(mut self, name: &PackageName, source: &Source) -> Result<Self, Error> {
        set_dependency(&mut self, name.as_str(), source)?;
        Ok(self)
    }

    /// Routes a scope to a named registry or sets the default registry.
    ///
    /// # Errors
    /// Rejects invalid scopes, non-table registry settings, or a destination
    /// registry whose `scopes` is not an array.
    ///
    /// # Examples
    /// ```
    /// use sofi_core::config::ConfigDocument;
    /// let doc = ConfigDocument::parse("sofi.toml".as_ref(), "")?;
    /// let routed = doc.with_registry(Some("@ui"), &sofi_core::registry_url::RegistryUrl::npmjs())?;
    /// assert!(routed.text().contains("registries"));
    /// # Ok::<(), sofi_core::config::Error>(())
    /// ```
    #[cfg(feature = "cli")]
    pub fn with_registry(mut self, scope: Option<&str>, url: &RegistryUrl) -> Result<Self, Error> {
        match scope {
            Some(scope) => registry::set_scope(&mut self.doc, &self.path, scope, url)?,
            None => registry::write_registry_url(&mut self.doc, url)?,
        }
        Ok(self)
    }

    /// Removes `name` without reordering the remaining dependencies.
    ///
    /// # Errors
    ///
    /// `[dependencies]` is missing or not a table.
    ///
    /// # Examples
    /// ```
    /// use sofi_core::config::ConfigDocument;
    /// let doc = ConfigDocument::parse("sofi.toml".as_ref(), "[dependencies]\nlit = '^3'")?;
    /// assert!(!doc.without_dependency(&"lit".parse()?)?.text().contains("lit"));
    /// # Ok::<(), sofi_core::config::Error>(())
    /// ```
    pub fn without_dependency(mut self, name: &PackageName) -> Result<Self, Error> {
        let entries = self
            .doc
            .get_mut(DEPENDENCIES)
            .and_then(Value::as_table_mut)
            .ok_or_else(|| Error::DependenciesNotATable { path: self.path.clone() })?;
        drop(entries.remove(name.as_str()));
        self.dependency_order.retain(|key| key != name.as_str());
        Ok(self)
    }

    /// Renders the settings with dependencies in declaration order.
    ///
    /// # Examples
    /// ```
    /// let text = "[dependencies]\nlit = \"^3\"\n";
    /// let doc = sofi_core::config::ConfigDocument::parse("sofi.toml".as_ref(), text)?;
    /// assert_eq!(doc.text(), text);
    /// # Ok::<(), sofi_core::config::Error>(())
    /// ```
    #[must_use]
    pub fn text(&self) -> String {
        format_settings(&self.doc, &self.dependency_order)
    }
}

fn format_settings(doc: &Table, order: &[String]) -> String {
    let Some(entries) = doc.get(DEPENDENCIES).and_then(Value::as_table) else {
        return doc.to_string();
    };
    let (settings, registries): (Table, Table) = doc
        .iter()
        .filter(|(key, _)| *key != DEPENDENCIES)
        .map(|(key, value)| (key.clone(), value.clone()))
        .partition(|(key, value)| key != "registries" || !value.is_table());
    let mut text = settings.to_string();
    if !text.is_empty() {
        let _blank = writeln!(text);
    }
    // Inline tables keep package options beside their ranges, in cascade order.
    let _header = writeln!(text, "[dependencies]");
    let mut remaining: BTreeMap<_, _> = entries.iter().collect();
    for (name, value) in order.iter().filter_map(|name| remaining.remove_entry(name)) {
        write_dependency(&mut text, name, value);
    }
    for (name, value) in remaining {
        write_dependency(&mut text, name, value);
    }
    if !registries.is_empty() {
        let _written = write!(text, "\n{registries}");
    }
    text
}

fn write_dependency(text: &mut String, name: &str, value: &Value) {
    let bare = !name.is_empty()
        && name.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'));
    if bare {
        let _written = writeln!(text, "{name} = {value}");
    } else {
        let _written = writeln!(text, "{} = {value}", Value::String(name.to_owned()));
    }
}

fn child_table<'a>(parent: &'a mut Table, key: &str) -> Option<&'a mut Table> {
    parent.entry(key).or_insert_with(|| Value::Table(Table::new())).as_table_mut()
}

fn set_dependency(document: &mut ConfigDocument, name: &str, source: &Source) -> Result<(), Error> {
    let invalid = || Error::DependenciesNotATable { path: document.path.clone() };
    let entries = child_table(&mut document.doc, DEPENDENCIES).ok_or_else(invalid)?;
    let existing = entries.get(name);
    if existing.is_none() {
        let order = core::mem::take(&mut document.dependency_order);
        document.dependency_order = order.into_iter().chain([name.to_owned()]).collect();
    }
    let bare = existing.is_none_or(Value::is_str);
    if bare && let Source::Registry(range) = source {
        drop(entries.insert(name.to_owned(), Value::String(range.as_str().to_owned())));
        return Ok(());
    }
    if bare {
        drop(entries.insert(name.to_owned(), Value::Table(Table::new())));
    }
    let entry = entries.get_mut(name).and_then(Value::as_table_mut).ok_or_else(invalid)?;
    match source {
        Source::Registry(range) => {
            drop(entry.remove(PATH));
            drop(entry.insert(VERSION.to_owned(), Value::String(range.as_str().to_owned())));
        }
        Source::Path(dir) => {
            drop(entry.remove(VERSION));
            drop(entry.remove(REGISTRY));
            drop(entry.insert(PATH.to_owned(), Value::String(dir.clone())));
        }
    }
    Ok(())
}

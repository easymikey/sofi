//! Read and edit TOML documents while preserving comments and layout.

#[cfg(feature = "cli")]
mod scope;

use std::path::{Path, PathBuf};

use serde::de::IntoDeserializer as _;

use sofi_types::{
    codegen::Backend,
    package_name::PackageName,
    pin::{Pin, Pins},
    validated::{self, NonEmptyVec, Validated},
};
#[cfg(feature = "cli")]
use sofi_types::{range::Range, registry_url::RegistryUrl};
use toml_edit::{DocumentMut, InlineTable, Item, Table, TableLike, Value, value};

use crate::config::{ConfigLocation, DEPENDENCIES, Error, PINS, Problem, Source, default_output};
#[cfg(feature = "cli")]
use crate::{
    config::{Config, ConfigEntries, checked_registry, validation},
    registries::Registries,
};

const VENDOR: &str = "vendor";
const VERSION: &str = "version";
const PATH: &str = "path";
const REGISTRY: &str = "registry";
const OUTPUT: &str = "output";
const BACKEND: &str = "backend";
const INTEGRITY: &str = "integrity";

/// What an entry to write does with its source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceEdit {
    /// The entry's source stays as it is.
    Keep,
    /// The entry takes this source, and no other.
    Set(Source),
}

/// What an entry to write is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DependencyKind {
    /// Code is generated: the `backend` and `output` when given; a new entry
    /// gets the default output.
    Library {
        /// The backend to write, when given.
        backend: Option<Backend>,
        /// The output to write, when given.
        output: Option<PathBuf>,
    },
    /// A script to vendor: written as a bare range, without `output`.
    Script,
    /// A library whose code the build script generates: written without `output`.
    BuildScript,
}

/// One `[dependencies]` entry to write: its source and what it is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DependencyEdit {
    /// The dependency key.
    pub name: PackageName,
    /// What the entry does with its source.
    pub source: SourceEdit,
    /// What the entry is for.
    pub kind: DependencyKind,
}

/// The config file as written, comments and layout kept, for the commands
/// that edit it; it reads the same keys as [`crate::config::ConfigEntries`].
#[derive(Debug, Clone)]
pub struct ConfigDocument {
    doc: DocumentMut,
    pins: Pins,
    /// The config file, to name in the problems of its entries.
    path: PathBuf,
    location: ConfigLocation,
}

/// The selected Sofi table and the path to report if an edit fails.
struct SettingsTable<'a> {
    table: &'a mut dyn TableLike,
    path: &'a Path,
}

#[cfg(feature = "cli")]
use crate::registries::TlsVerification;

/// A named registry to add or replace in a config document.
#[cfg(feature = "cli")]
pub(crate) struct NamedRegistryEdit<'a> {
    pub(crate) name: &'a str,
    pub(crate) url: &'a RegistryUrl,
    pub(crate) scopes: &'a [String],
    pub(crate) tls: TlsVerification,
}

impl ConfigDocument {
    /// The config file `path` with `text`; an empty text is an empty file. A
    /// pin that does not parse is an error, so no edit drops it silently.
    ///
    /// # Errors
    ///
    /// The text is invalid TOML, a Cargo metadata path component is not a table,
    /// or the pins are invalid.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::path::Path;
    ///
    /// use sofi_core::config::ConfigDocument;
    ///
    /// # fn main() -> Result<(), sofi_core::config::Error> {
    /// let doc = ConfigDocument::parse(Path::new("sofi.toml"), "# c\n[dependencies]\n")?;
    /// assert_eq!(doc.text(), "# c\n[dependencies]\n");
    /// # Ok(())
    /// # }
    /// ```
    pub fn parse(path: &Path, text: &str) -> Result<Self, Error> {
        let doc: DocumentMut = text.parse().map_err(|source| Error::TomlEdit {
            path: path.to_path_buf(),
            source: Box::new(source),
        })?;
        let location = ConfigLocation::from_path(path);
        validate_settings_path(doc.as_table(), location.settings_path(), path)?;
        let pins = parse_pins(&doc, location, path)?;
        Ok(Self { doc, pins, path: path.to_path_buf(), location })
    }

    #[cfg(feature = "cli")]
    pub(crate) fn entries_for_resolution(
        &self,
        original: Option<&str>,
    ) -> Result<(PathBuf, ConfigEntries), Vec<Problem>> {
        validation::read_document(&self.path, self.location, &self.doc, original)
    }

    #[cfg(feature = "cli")]
    pub(crate) fn empty_config(&self, registries: Registries) -> Config {
        Config::empty(self.path.parent().map(Path::to_owned).unwrap_or_default(), registries)
    }

    #[cfg(feature = "cli")]
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    #[cfg(feature = "cli")]
    pub(crate) fn into_edit(self) -> (PathBuf, String) {
        (self.path, self.doc.to_string())
    }

    #[cfg(feature = "cli")]
    pub(crate) fn has_settings(&self) -> bool {
        self.settings().is_some_and(table_has_settings)
    }

    fn dependency(&self, name: &str) -> Option<&Item> {
        self.settings()?.get(DEPENDENCIES)?.as_table_like()?.get(name)
    }

    #[cfg(feature = "cli")]
    pub(crate) fn contains_dependency(&self, name: &str) -> bool {
        self.dependency(name).is_some()
    }

    /// A broken source is allowed here: add is about to replace it.
    #[cfg(feature = "cli")]
    pub(crate) fn dependency_range(&self, name: &PackageName) -> Option<Range> {
        match parse_source(self.dependency(name.as_str())?).ok()? {
            Source::Registry(range) => Some(range),
            Source::Path(_) => None,
        }
    }

    #[cfg(feature = "cli")]
    pub(crate) fn stored_pins(&self) -> &Pins {
        &self.pins
    }

    /// The `[dependencies]` entries, by name, each with its source, chosen as
    /// `sofi gen` chooses it; every entry without exactly one is a problem. A
    /// `path` or `version` of the wrong type is a problem here, a TOML type
    /// error in `sofi gen`.
    ///
    /// # Errors
    ///
    /// The problems of the entries that have no single source.
    pub fn dependencies(&self) -> Result<Vec<(String, Source)>, Vec<Problem>> {
        validated::collect(
            self.entries(DEPENDENCIES).map(|(name, item)| named_source(&self.path, name, item)),
        )
        .map_err(NonEmptyVec::into_vec)
    }

    /// The names of the `[dependencies]` entries, whatever is wrong with them.
    #[must_use]
    pub fn names(&self) -> Vec<String> {
        self.entries(DEPENDENCIES).map(|(name, _)| name.to_owned()).collect()
    }

    /// The `[pins]` entries.
    #[must_use]
    pub fn pins(&self) -> Pins {
        self.pins.clone()
    }

    /// The `output` of the entry `name`.
    #[must_use]
    pub fn output_of(&self, name: &str) -> Option<String> {
        Some(self.dependency(name)?.as_table_like()?.get(OUTPUT)?.as_str()?.to_owned())
    }

    #[cfg(feature = "cli")]
    pub(crate) fn dependency_registry(
        &self,
        name: &PackageName,
    ) -> Result<Option<RegistryUrl>, Error> {
        let entry = self.dependency(name.as_str());
        let url = entry.map(|entry| string_field(entry, REGISTRY)).transpose()?.flatten();
        url.map(|url| checked_registry(name, url)).transpose()
    }

    /// The doc with the entry `edit` describes, created when missing.
    ///
    /// # Errors
    ///
    /// `[dependencies]` is not a table, or the output is not UTF-8.
    pub fn with_dependency(self, edit: &DependencyEdit) -> Result<Self, Error> {
        self.edit_settings(|settings| set_dependency(settings, edit))
    }

    #[cfg(feature = "cli")]
    pub(crate) fn with_build_backend(self, backend: Backend) -> Result<Self, Error> {
        self.edit_settings(|s| set_build_backend(s, backend))
    }

    /// The doc with `[vendor] dir = "<dir>"` set, created when missing.
    ///
    /// # Errors
    ///
    /// `[vendor]` is not a table, or `dir` is not UTF-8.
    pub fn with_vendor_dir(self, dir: &Path) -> Result<Self, Error> {
        self.edit_settings(|settings| set_vendor_dir(settings, dir))
    }

    /// Set one npm scope while preserving endpoint policies and other routes.
    #[cfg(feature = "cli")]
    pub(crate) fn with_scope_registry(
        self,
        scope: &str,
        url: &RegistryUrl,
        tls: TlsVerification,
    ) -> Result<Self, Error> {
        self.edit_settings(|settings| scope::set_scope(settings, scope, url, tls))
    }

    /// The doc with the named registry updated, leaving other tables in place.
    #[cfg(feature = "cli")]
    pub(crate) fn with_named_registry(self, edit: &NamedRegistryEdit<'_>) -> Result<Self, Error> {
        self.edit_settings(|settings| set_named_registry(settings, edit))
    }

    /// The doc with the default registry updated, keeping its comments.
    #[cfg(feature = "cli")]
    pub(crate) fn with_default_registry(self, url: &RegistryUrl) -> Result<Self, Error> {
        self.edit_settings(|settings| write_registry_url(settings.table, url))
    }

    /// The doc without the entry `name`.
    ///
    /// # Errors
    ///
    /// `[dependencies]` is missing or not a table.
    pub fn without_dependency(self, name: &str) -> Result<Self, Error> {
        self.edit_settings(|settings| remove_dependency(settings, name))
    }

    /// The document with the new pins at their original position.
    /// An unchanged pin set preserves the original text, including comments.
    #[must_use]
    pub fn with_pins(self, pins: &Pins) -> Self {
        replace_pins(self, pins)
    }

    /// The text of the doc, with the comments and layout it was read with.
    #[must_use]
    pub fn text(&self) -> String {
        self.doc.to_string()
    }

    /// The table the config keys are in: the document, or the metadata table
    /// of a `Cargo.toml`.
    fn settings(&self) -> Option<&dyn TableLike> {
        self.location
            .settings_path()
            .iter()
            .try_fold(self.doc.as_item(), |item, &key| item.get(key))?
            .as_table_like()
    }

    /// Edit the selected settings and return the document only after a successful change.
    fn edit_settings(
        mut self,
        edit: impl FnOnce(SettingsTable<'_>) -> Result<(), Error>,
    ) -> Result<Self, Error> {
        self.apply_to_settings(edit)?;
        Ok(self)
    }

    fn apply_to_settings<R>(&mut self, edit: impl FnOnce(SettingsTable<'_>) -> R) -> R {
        let keys = self.location.settings_path();
        let path = &self.path;
        edit_table_at(self.doc.as_table_mut(), keys, |table| edit(SettingsTable { table, path }))
    }

    /// The `(key, item)` pairs of the table `key`, none when it is missing.
    fn entries(&self, key: &'static str) -> impl Iterator<Item = (&str, &Item)> {
        self.settings()
            .and_then(|root| root.get(key))
            .and_then(Item::as_table_like)
            .into_iter()
            .flat_map(TableLike::iter)
    }
}

// `TableLike::insert` converts a Table to a value for inline parents.
// `entry().or_insert()` instead leaves an invalid non-value inside them.
fn child_table<'a>(
    parent: &'a mut dyn TableLike,
    key: &str,
    initial: Table,
) -> Option<&'a mut dyn TableLike> {
    if !parent.contains_key(key) {
        drop(parent.insert(key, Item::Table(initial)));
    }
    parent.get_mut(key)?.as_table_like_mut()
}

/// Get or create the registry tables under the selected Sofi settings.
#[cfg(feature = "cli")]
fn registry_tables<'a>(
    settings: &'a mut dyn TableLike,
    path: &Path,
) -> Result<&'a mut dyn TableLike, Error> {
    let mut implicit = Table::new(); // mut: implicit parents omit empty headers.
    implicit.set_implicit(true);
    child_table(settings, "registries", implicit)
        .ok_or_else(|| Error::MetadataNotATable { path: path.to_owned(), key: "registries" })
}

#[cfg(feature = "cli")]
fn write_registry_url(table: &mut dyn TableLike, url: &RegistryUrl) -> Result<(), Error> {
    let Some(item) = table.get_mut(REGISTRY) else {
        drop(table.insert(REGISTRY, value(url.as_str())));
        return Ok(());
    };
    let old = item
        .as_value_mut()
        .filter(|value| value.is_str())
        .ok_or(Error::NotAString { key: REGISTRY })?;
    let mut replacement = Value::from(url.as_str()); // mut: reuse the old value's formatting.
    *replacement.decor_mut() = old.decor().clone();
    *old = replacement;
    Ok(())
}

#[cfg(feature = "cli")]
fn registry_table<'a>(
    entries: &'a mut dyn TableLike,
    name: &str,
    path: &Path,
) -> Result<&'a mut dyn TableLike, Error> {
    child_table(entries, name, Table::new())
        .ok_or_else(|| Error::MetadataNotATable { path: path.to_owned(), key: "registries" })
}

/// Writes the new settings into a registry's table.
#[cfg(feature = "cli")]
fn set_named_registry(
    SettingsTable { table: settings, path }: SettingsTable<'_>,
    edit: &NamedRegistryEdit<'_>,
) -> Result<(), Error> {
    let table = registry_table(registry_tables(settings, path)?, edit.name, path)?;
    let scopes = edit.scopes.iter().map(String::as_str).collect::<toml_edit::Array>();
    drop(table.insert("url", value(edit.url.as_str())));
    drop(table.insert("scopes", value(scopes)));
    match edit.tls {
        TlsVerification::Required => drop(table.remove("strict-ssl")),
        TlsVerification::Relaxed => drop(table.insert("strict-ssl", value(false))),
    }
    Ok(())
}

fn remove_dependency(
    SettingsTable { table, path }: SettingsTable<'_>,
    name: &str,
) -> Result<(), Error> {
    let entries = table
        .get_mut(DEPENDENCIES)
        .and_then(Item::as_table_like_mut)
        .ok_or_else(|| Error::DependenciesNotATable { path: path.to_owned() })?;
    drop(entries.remove(name));
    Ok(())
}

#[cfg(feature = "cli")]
fn set_build_backend(
    SettingsTable { table, path }: SettingsTable<'_>,
    backend: Backend,
) -> Result<(), Error> {
    let build = child_table(table, "build", Table::new())
        .ok_or_else(|| Error::MetadataNotATable { path: path.to_owned(), key: "build" })?;
    set(build, "backend", backend.name());
    Ok(())
}

fn set_vendor_dir(
    SettingsTable { table: settings, path }: SettingsTable<'_>,
    dir: &Path,
) -> Result<(), Error> {
    let text = dir.to_str().ok_or_else(|| Error::VendorDirNotUtf8 { path: dir.to_owned() })?;
    let vendor_table = child_table(settings, VENDOR, Table::new())
        .ok_or_else(|| Error::VendorNotATable { path: path.to_owned() })?;
    set(vendor_table, "dir", text);
    Ok(())
}

/// Writes `edit` into the selected `[dependencies]` table.
fn set_dependency(
    SettingsTable { table: settings, path }: SettingsTable<'_>,
    edit: &DependencyEdit,
) -> Result<(), Error> {
    let entries = child_table(settings, DEPENDENCIES, Table::new())
        .ok_or_else(|| Error::DependenciesNotATable { path: path.to_owned() })?;
    let state = entries
        .get(edit.name.as_str())
        .map(ExistingEntry::from_item)
        .unwrap_or(ExistingEntry::Missing);
    if let Some(range) = bare_range(edit, &state) {
        drop(entries.insert(edit.name.as_str(), value(range)));
        return Ok(());
    }
    let origin = match state {
        ExistingEntry::Table => TableOrigin::Existing,
        ExistingEntry::Missing | ExistingEntry::Bare(_) => TableOrigin::NewlyCreated,
    };
    if let ExistingEntry::Bare(range) = state {
        let table: InlineTable = [(VERSION, range)].into_iter().collect();
        drop(entries.insert(edit.name.as_str(), Item::Value(Value::InlineTable(table))));
    }
    let entry = entries
        .entry(edit.name.as_str())
        .or_insert(Item::Value(Value::InlineTable(InlineTable::new())))
        .as_table_like_mut()
        .ok_or_else(|| Error::DependenciesNotATable { path: path.to_path_buf() })?;
    apply_dependency_edit(entry, edit, origin)
}

#[derive(Clone, Copy)]
enum TableOrigin {
    NewlyCreated,
    Existing,
}

/// What a `[dependencies]` entry is before an edit.
enum ExistingEntry {
    /// No entry of that key.
    Missing,
    /// A bare range.
    Bare(String),
    /// A table.
    Table,
}

impl ExistingEntry {
    /// The entry an existing `item` is.
    fn from_item(item: &Item) -> Self {
        item.as_str().map(|range| Self::Bare(range.to_owned())).unwrap_or(Self::Table)
    }
}

/// The bare range `edit` writes when it is a script whose entry is missing or
/// already bare.
fn bare_range(edit: &DependencyEdit, state: &ExistingEntry) -> Option<String> {
    match (&edit.kind, &edit.source, state) {
        (
            DependencyKind::Script,
            SourceEdit::Set(Source::Registry(range)),
            ExistingEntry::Missing | ExistingEntry::Bare(_),
        ) => Some(range.to_string()),
        (
            DependencyKind::Script,
            SourceEdit::Set(_) | SourceEdit::Keep,
            ExistingEntry::Bare(range),
        ) => Some(range.clone()),
        (DependencyKind::Library { .. } | DependencyKind::BuildScript, ..)
        | (DependencyKind::Script, _, ExistingEntry::Missing | ExistingEntry::Table) => None,
    }
}

/// The key `name` and the source of the `[dependencies]` entry `item` of the
/// config file `config`: a bare range, or the `path` and `version` of a table.
fn named_source(config: &Path, name: &str, item: &Item) -> Validated<(String, Source), Problem> {
    parse_source(item).map(|source| (name.to_owned(), source)).map_err(|problem| {
        NonEmptyVec::from(Problem::Entry {
            path: config.to_path_buf(),
            name: name.to_owned(),
            cause: problem,
        })
    })
}

/// The source of the entry `item`.
fn parse_source(item: &Item) -> Result<Source, Error> {
    let path = string_field(item, PATH)?.map(str::to_owned);
    let version = match item.as_str() {
        Some(range) => Some(range),
        None => string_field(item, VERSION)?,
    };
    Source::read(path, version)
}

/// The string under `key` in the table `item`; none when the key is missing.
fn string_field<'a>(item: &'a Item, key: &'static str) -> Result<Option<&'a str>, Error> {
    item.as_table_like()
        .and_then(|table| table.get(key))
        .map(|value| value.as_str().ok_or(Error::NotAString { key }))
        .transpose()
}

/// Write changed pins at their original position, or beside `[dependencies]`.
fn replace_pins(mut doc: ConfigDocument, pins: &Pins) -> ConfigDocument {
    if same_recorded_pins(&doc.pins, pins) {
        return doc;
    }
    doc.apply_to_settings(|settings| {
        let mut table: Table =
            pins.iter().map(|(name, pin)| (name.as_str(), pin_item(pin))).collect();
        copy_nonempty_pin_decor(settings.table, &mut table);
        let position = [PINS, DEPENDENCIES]
            .into_iter()
            .find_map(|key| settings.table.get(key)?.as_table()?.position());
        drop(settings.table.insert(PINS, Item::Table(placed(table, position))));
    });
    ConfigDocument { pins: pins.clone(), ..doc }
}

fn copy_nonempty_pin_decor(settings: &dyn TableLike, table: &mut Table) {
    let has_prefix = |existing: &Table| {
        existing
            .decor()
            .prefix()
            .and_then(toml_edit::RawString::as_str)
            .is_some_and(|prefix| !prefix.is_empty())
    };
    if let Some(existing) = settings.get(PINS).and_then(Item::as_table).filter(|t| has_prefix(t)) {
        *table.decor_mut() = existing.decor().clone();
    }
}

/// Semver equality ignores build metadata, which the pin records verbatim.
fn same_recorded_pins(current: &Pins, requested: &Pins) -> bool {
    current == requested
        && current
            .iter()
            .zip(requested.iter())
            .all(|((_, old), (_, new))| old.version.build() == new.version.build())
}

fn parse_pins(doc: &DocumentMut, location: ConfigLocation, path: &Path) -> Result<Pins, Error> {
    let settings = location
        .settings_path()
        .iter()
        .try_fold(doc.as_item(), |item, &key| item.get(key))
        .and_then(Item::as_table_like);
    let Some(pins_item) = settings.and_then(|table| table.get(PINS)) else {
        return Ok(Pins::default());
    };
    // Decode just the pins so remove can still repair a malformed dependency.
    let value = pins_item.clone().into_value().map_err(|_| Error::Toml {
        path: path.to_owned(),
        source: Box::new(serde::de::Error::custom("pins must be a table")),
    })?;
    serde::Deserialize::deserialize(value.into_deserializer()).map_err(|source| Error::Toml {
        path: path.to_owned(),
        source: Box::new(missing_pin_field(pins_item, &source).unwrap_or(source)),
    })
}

// The editor loses spans, and Serde's missing-field message omits the package name.
fn missing_pin_field(pins: &Item, source: &toml_edit::de::Error) -> Option<toml_edit::de::Error> {
    let field = [VERSION, INTEGRITY].into_iter().find(|field| {
        let missing: toml_edit::de::Error = serde::de::Error::missing_field(field);
        source.message() == missing.message()
    })?;
    let (name, _) = pins.as_table_like()?.iter().find(|(_, pin)| pin.get(field).is_none())?;
    Some(serde::de::Error::custom(format!("pin {name} is missing string field `{field}`")))
}

/// Serde also accepts positional arrays for structs. An editable Cargo metadata path
/// may contain only tables, including inline tables.
fn validate_settings_path(
    table: &dyn TableLike,
    keys: &[&'static str],
    path: &Path,
) -> Result<(), Error> {
    let Some((&key, rest)) = keys.split_first() else { return Ok(()) };
    let Some(item) = table.get(key) else { return Ok(()) };
    let child = item
        .as_table_like()
        .ok_or_else(|| Error::MetadataNotATable { path: path.to_owned(), key })?;
    validate_settings_path(child, rest, path)
}

/// Edit the validated table path in place, creating any missing tables.
fn edit_table_at<R>(
    table: &mut dyn TableLike,
    path: &[&str],
    edit: impl FnOnce(&mut dyn TableLike) -> R,
) -> R {
    let Some((&key, rest)) = path.split_first() else { return edit(table) };
    if let Some(child) = table.get_mut(key).and_then(Item::as_table_like_mut) {
        return edit_table_at(child, rest, edit);
    }
    let mut child = Table::new();
    let result = edit_table_at(&mut child, rest, edit);
    drop(table.insert(key, Item::Table(child)));
    result
}

/// `table` at the document `position` of the table it replaces, so it stays
/// where it was in the file.
fn placed(mut table: Table, position: Option<isize>) -> Table {
    table.set_position(position);
    table
}

/// `pin` as an inline table.
fn pin_item(pin: &Pin) -> Item {
    let fields = [(VERSION, pin.version.to_string()), (INTEGRITY, pin.integrity.to_string())];
    Item::Value(Value::InlineTable(fields.into_iter().collect()))
}

/// Writes `edit` into its `entry`.
fn apply_dependency_edit(
    entry: &mut dyn TableLike,
    edit: &DependencyEdit,
    origin: TableOrigin,
) -> Result<(), Error> {
    // An entry has one source: the new one replaces the other key.
    match &edit.source {
        SourceEdit::Set(Source::Registry(range)) => {
            drop(entry.remove(PATH));
            set(entry, VERSION, range.as_str());
        }
        SourceEdit::Set(Source::Path(path)) => {
            drop(entry.remove(VERSION));
            drop(entry.remove(REGISTRY));
            set(entry, PATH, path);
        }
        SourceEdit::Keep => {}
    }
    let (backend, output) = match &edit.kind {
        DependencyKind::Library { backend, output } => (backend, output),
        DependencyKind::BuildScript => {
            drop(entry.get("bundle").is_none().then(|| entry.remove("loader")));
            [
                OUTPUT,
                BACKEND,
                "types",
                "layout",
                "only",
                "except",
                "rename",
                "strip-prefix",
                "used",
                "import-base",
            ]
            .into_iter()
            .fold((), |(), key| drop(entry.remove(key)));
            return Ok(());
        }
        DependencyKind::Script => return Ok(()),
    };
    if let Some(backend) = backend {
        set(entry, BACKEND, backend.name());
    }
    let needs_default_output = match origin {
        TableOrigin::NewlyCreated => true,
        TableOrigin::Existing => backend.is_some() && !entry.contains_key(OUTPUT),
    };
    output
        .clone()
        .or_else(|| needs_default_output.then(|| default_output(&edit.name)))
        .map(|path| {
            let text = path.to_str().ok_or_else(|| Error::OutputNotUtf8 { path: path.clone() })?;
            set(entry, OUTPUT, text);
            Ok(())
        })
        .unwrap_or(Ok(()))
}

#[cfg(feature = "cli")]
fn table_has_settings(table: &dyn TableLike) -> bool {
    [DEPENDENCIES, "build", PINS, VENDOR].into_iter().any(|key| table.contains_key(key))
}

fn set(table: &mut dyn TableLike, key: &str, text: &str) {
    drop(table.insert(key, value(text)));
}

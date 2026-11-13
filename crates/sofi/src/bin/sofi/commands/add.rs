//! `sofi add`: a registry dependency and the pins of its tree, or a path
//! dependency, written to `sofi.toml` without touching the rest of the file.

use std::{
    collections::BTreeMap,
    ffi::{OsStr, OsString},
    io::Write,
    path::{Path, PathBuf},
};

use toml_edit::{DocumentMut, InlineTable, Item, Table, TableLike, Value, value};

use super::{fetch, generate::job::BackendChoice, update};
use crate::dependencies::{
    config_file::{self, Pin},
    npmrc::{self, Npmrc},
    resolve::{self, Ask, Requester, Resolution},
};

/// Resolves a package with its tree, then writes its entry and the pins of the
/// tree to the config file and fetches them; a library directory is written as
/// a path dependency.
#[derive(Debug, clap::Args)]
pub(crate) struct Add {
    /// `name` or `name@range` (`@scope/name@range` for a scoped package); no
    /// range keeps the entry's range, else writes `^` and the version picked.
    /// A library directory (starting with `.`, `/` or `~`, or an existing
    /// one beside the config file), adds a path dependency.
    #[arg(value_parser = parse_spec)]
    pub(crate) spec: Spec,
    /// What the generated code plugs into; default: the entry's, else `html`.
    #[arg(long, value_enum)]
    pub(crate) backend: Option<BackendChoice>,
    /// A `.rs` file, or a directory; default: the entry's, else
    /// `src/<package name>.rs`.
    #[arg(long, value_name = "PATH")]
    pub(crate) output: Option<PathBuf>,
    /// Appends `@scope:registry=URL` to the `.npmrc` next to the config file,
    /// for a scoped package; a token is never written.
    #[arg(long, value_name = "URL")]
    pub(crate) registry: Option<String>,
    /// The config file to write; created when missing.
    #[arg(long, value_name = "PATH", default_value = "sofi.toml")]
    pub(crate) config: PathBuf,
    /// Pins the new integrity of a pinned version whose tarball the registry
    /// changed, instead of stopping.
    #[arg(long)]
    pub(crate) accept_tarball_change: bool,
    /// The cache to fill; for tests.
    #[arg(long, hide = true)]
    pub(crate) cache: Option<PathBuf>,
}

/// What `sofi add` is asked to add.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Spec {
    /// A registry package and the range asked, if any.
    Registry(String, Option<String>),
    /// A library directory.
    Path(PathBuf),
}

/// How an entry says where its library is.
#[derive(Debug, Clone, Copy)]
enum Source<'a> {
    /// A registry range, when it changes.
    Version(Option<&'a str>),
    /// A library directory.
    Path(&'a Path),
}

/// What `sofi add` writes: the entry `name` from `source`, the pins of the
/// whole tree, and a note to print after the pin lines.
struct Addition<'a> {
    name: &'a str,
    source: Source<'a>,
    pins: &'a BTreeMap<String, Pin>,
    note: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum Error {
    #[error(transparent)]
    Resolve(#[from] resolve::Error),
    #[error(transparent)]
    Npmrc(#[from] npmrc::Error),
    #[error(transparent)]
    Fetch(#[from] fetch::Error),
    #[error("{path}: {message}")]
    Config { path: String, message: String },
    #[error(transparent)]
    Library(#[from] config_file::Problem),
    #[error("{} is not valid UTF-8", .0.display())]
    NotUtf8(PathBuf),
    #[error("--registry is for a registry package, not a path")]
    RegistryWithPath,
    #[error("--registry needs a scoped package like @scope/name, not {0}")]
    NoScope(String),
    #[error("`{0}` of the config file is not a table")]
    NotATable(&'static str),
    #[error("{0} is not in the resolved tree")]
    Unresolved(String),
    #[error("{name} is not in [dependencies]; it has: {known}")]
    UnknownDependency { name: String, known: String },
    #[error("{0} is not in [dependencies] or [pins]")]
    UnknownPackage(String),
    #[error(
        "registry changed the tarball of {0}; check it, then rerun with --accept-tarball-change"
    )]
    TarballChanged(String),
}

impl Error {
    /// The line to add to `.npmrc` that fixes the error, if one would.
    pub(crate) fn help(&self) -> Option<String> {
        match self {
            Self::Resolve(error) => error.help(),
            Self::Npmrc(_)
            | Self::Fetch(_)
            | Self::Config { .. }
            | Self::Library(_)
            | Self::NotUtf8(_)
            | Self::RegistryWithPath
            | Self::NoScope(_)
            | Self::NotATable(_)
            | Self::Unresolved(_)
            | Self::UnknownDependency { .. }
            | Self::UnknownPackage(_)
            | Self::TarballChanged(_) => None,
        }
    }
}

/// A path when it starts like one, else `name@range` split at the last `@` that
/// is not a scope's; the range is optional.
pub(crate) fn parse_spec(text: &str) -> Result<Spec, String> {
    if text.starts_with(['.', '/', '~']) {
        return Ok(Spec::Path(text.into()));
    }
    let (name, range) = text
        .rsplit_once('@')
        .filter(|(name, _)| !name.is_empty())
        .map_or((text, None), |(name, range)| (name, Some(range)));
    if name.is_empty() {
        Err(format!("{text}: no package name"))
    } else {
        Ok(Spec::Registry(name.to_owned(), range.map(str::to_owned)))
    }
}

pub(crate) fn config_error(path: &Path, message: &impl ToString) -> Error {
    Error::Config { path: path.display().to_string(), message: message.to_string() }
}

/// Appends `@scope:registry=url` to the `.npmrc` in `dir`, unless it has the
/// line; `name` must be scoped.
fn route_scope(dir: &Path, name: &str, url: &str) -> Result<(), Error> {
    let scope = name
        .split_once('/')
        .map(|(scope, _)| scope)
        .filter(|scope| scope.starts_with('@'))
        .ok_or_else(|| Error::NoScope(name.to_owned()))?;
    let path = dir.join(".npmrc");
    let text = npmrc::read(&path)?;
    let line = format!("{scope}:registry={url}");
    if text.lines().any(|existing| existing.trim() == line) {
        return Ok(());
    }
    let separator = if text.is_empty() || text.ends_with('\n') { "" } else { "\n" };
    write_file(&path, &format!("{text}{separator}{line}\n"))
}

/// Writes `text` to `path` through a temporary file beside it and a rename,
/// so an interrupted write leaves the old file whole; its permissions stay.
pub(crate) fn write_file(path: &Path, text: &str) -> Result<(), Error> {
    // A symlinked file keeps its link: the file it points at is replaced.
    let target = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    let temporary =
        PathBuf::from([target.as_os_str(), OsStr::new(".tmp")].into_iter().collect::<OsString>());
    let permissions = std::fs::metadata(&target).ok().map(|old| old.permissions());
    std::fs::File::create(&temporary)
        .and_then(|file| {
            // Set before the text goes in, so a token in `.npmrc` is never readable by others.
            permissions.map_or(Ok(()), |permissions| file.set_permissions(permissions))?;
            (&file).write_all(text.as_bytes())?;
            file.sync_all()
        })
        .and_then(|()| std::fs::rename(&temporary, &target))
        .map_err(|error| {
            drop(std::fs::remove_file(&temporary));
            config_error(path, &error)
        })
}

/// A root ask of `range` for the package `name`.
pub(crate) fn root(name: &str, range: &str, by: Requester) -> (String, Ask) {
    (name.to_owned(), Ask { range: range.to_owned(), by })
}

/// The roots of the resolution: the range of every `[dependencies]` entry
/// that has a `version`, and for every entry with a `path` (the library
/// directories are relative to `dir`) what its package.json depends on.
pub(crate) fn roots(doc: &DocumentMut, dir: &Path) -> Result<Vec<(String, Ask)>, Error> {
    doc.get("dependencies")
        .and_then(Item::as_table_like)
        .into_iter()
        .flat_map(TableLike::iter)
        .filter_map(|(name, item)| {
            let entry = item.as_table_like()?;
            let text = |key: &str| entry.get(key)?.as_str();
            Some(match (text("version"), text("path")) {
                (Some(range), _) => Ok(vec![root(name, range, Requester::Root)]),
                (None, Some(path)) => library_roots(&dir.join(path), path),
                (None, None) => Ok(Vec::new()),
            })
        })
        .collect::<Result<Vec<_>, _>>()
        .map(|roots| roots.concat())
}

/// What the library in `library` depends on, asked by the library; `path` is
/// the directory as the config file writes it.
fn library_roots(library: &Path, path: &str) -> Result<Vec<(String, Ask)>, Error> {
    let file = library.join("package.json");
    let text = std::fs::read_to_string(&file).map_err(|error| config_error(&file, &error))?;
    let name = crate::dependencies::package_field(Some(&text), &["name"]).unwrap_or_default();
    let version = crate::dependencies::package_field(Some(&text), &["version"]);
    let label = format!(
        "{name}{} (path {path})",
        version.map(|version| format!("@{version}")).unwrap_or_default()
    );
    Ok(config_file::library_dependencies(&text)
        .iter()
        .map(|(package, range)| root(package, range, Requester::Library(label.clone())))
        .collect())
}

/// The `[pins]` entries that have a version and an integrity.
pub(crate) fn pins_in(doc: &DocumentMut) -> BTreeMap<String, Pin> {
    doc.get("pins")
        .and_then(Item::as_table_like)
        .into_iter()
        .flat_map(TableLike::iter)
        .filter_map(|(name, item)| {
            let entry = item.as_table_like()?;
            let text = |key: &str| Some(entry.get(key)?.as_str()?.to_owned());
            Some((
                name.to_owned(),
                Pin { version: text("version")?, integrity: text("integrity")? },
            ))
        })
        .collect()
}

/// The version of each `[pins]` entry.
pub(crate) fn old_pins(doc: &DocumentMut) -> BTreeMap<String, String> {
    pins_in(doc).into_iter().map(|(name, pin)| (name, pin.version)).collect()
}

/// The names of the `[dependencies]` entries.
pub(crate) fn dependency_names(doc: &DocumentMut) -> Vec<String> {
    doc.get("dependencies")
        .and_then(Item::as_table_like)
        .into_iter()
        .flat_map(TableLike::iter)
        .map(|(name, _)| name.to_owned())
        .collect()
}

pub(crate) fn pins_of(resolution: &Resolution) -> BTreeMap<String, Pin> {
    resolution
        .pins
        .iter()
        .filter_map(|(name, version)| {
            Some((
                name.clone(),
                Pin {
                    version: version.to_string(),
                    integrity: resolution.sources.get(name)?.integrity.clone(),
                },
            ))
        })
        .collect()
}

fn set(table: &mut dyn TableLike, key: &str, text: &str) {
    drop(table.insert(key, value(text)));
}

/// `doc` with the entry `name`: `source`, `backend` and `output` when flagged;
/// a new entry also gets the default `output`.
fn with_dependency(
    mut doc: DocumentMut,
    name: &str,
    args: &Add,
    source: Source<'_>,
) -> Result<DocumentMut, Error> {
    let deps = doc
        .entry("dependencies")
        .or_insert(toml_edit::table())
        .as_table_like_mut()
        .ok_or(Error::NotATable("dependencies"))?;
    let fresh = !deps.contains_key(name);
    if fresh {
        drop(deps.insert(name, Item::Value(Value::InlineTable(InlineTable::new()))));
    }
    let entry = deps
        .get_mut(name)
        .and_then(Item::as_table_like_mut)
        .ok_or(Error::NotATable("dependencies"))?;
    match source {
        Source::Version(Some(version)) => set(entry, "version", version),
        Source::Version(None) => {}
        Source::Path(path) => {
            // An entry has one source.
            drop(entry.remove("version"));
            set(entry, "path", path.to_str().ok_or_else(|| Error::NotUtf8(path.to_path_buf()))?);
        }
    }
    if let Some(backend) = args.backend {
        set(entry, "backend", backend.name());
    }
    let output = args
        .output
        .as_ref()
        .map(|output| {
            output.to_str().map(str::to_owned).ok_or_else(|| Error::NotUtf8(output.clone()))
        })
        .transpose()?
        .or_else(|| fresh.then(|| default_output(name)));
    if let Some(output) = output {
        set(entry, "output", &output);
    }
    Ok(doc)
}

/// `doc` with its `[pins]` replaced by `pins`.
pub(crate) fn with_pins(mut doc: DocumentMut, pins: &BTreeMap<String, Pin>) -> DocumentMut {
    if pins.is_empty() && doc.get("pins").is_none() {
        return doc;
    }
    let table: Table = pins
        .iter()
        .map(|(name, pin)| {
            (
                name.as_str(),
                Item::Value(Value::InlineTable(
                    [("version", pin.version.as_str()), ("integrity", pin.integrity.as_str())]
                        .into_iter()
                        .collect(),
                )),
            )
        })
        .collect();
    drop(doc.insert("pins", Item::Table(table)));
    doc
}

/// One line per pin of `new` that `old` lacks (`+ name version`) or holds at
/// another version (`~ name old -> new`).
pub(crate) fn changes(old: &BTreeMap<String, String>, new: &BTreeMap<String, Pin>) -> Vec<String> {
    new.iter()
        .filter_map(|(name, pin)| match old.get(name) {
            None => Some(format!("+ {name} {}", pin.version)),
            Some(was) if *was != pin.version => Some(format!("~ {name} {was} -> {}", pin.version)),
            Some(_) => None,
        })
        .collect()
}

/// The pins of `new` that `old` holds at the same version with another
/// integrity: an error naming the first, unless `accept`, then a line each.
pub(crate) fn tarball_changes(
    old: &BTreeMap<String, Pin>,
    new: &BTreeMap<String, Pin>,
    accept: bool,
) -> Result<Vec<String>, Error> {
    let changed: Vec<String> = new
        .iter()
        .filter(|(name, pin)| {
            old.get(*name)
                .is_some_and(|was| was.version == pin.version && was.integrity != pin.integrity)
        })
        .map(|(name, pin)| format!("{name}@{}", pin.version))
        .collect();
    match (changed.first(), accept) {
        (Some(package), false) => Err(Error::TarballChanged(package.clone())),
        (None | Some(_), _) => Ok(changed
            .iter()
            .map(|package| format!("! {package} tarball changed; its new integrity is pinned"))
            .collect()),
    }
}

/// The directory the paths of the config file are relative to.
pub(crate) fn config_dir(config: &Path) -> &Path {
    config.parent().filter(|dir| !dir.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."))
}

pub(crate) fn read_doc(config: &Path) -> Result<DocumentMut, Error> {
    npmrc::read(config)?.parse().map_err(|error: toml_edit::TomlError| config_error(config, &error))
}

/// The `.npmrc` of the project in `dir` over the one in the home directory.
pub(crate) fn load_npmrc(dir: &Path) -> Result<Npmrc, npmrc::Error> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    Npmrc::load(dir, home.as_deref(), &|variable| std::env::var(variable).ok())
}

/// `src/<package name>.rs`, the output of a new entry.
pub(crate) fn default_output(name: &str) -> String {
    format!("src/{}.rs", super::generate::rust_name(name.rsplit('/').next().unwrap_or(name)))
}

/// Resolves `asked` with the `stored` pins held, but for a package asked
/// with a range; stops on a pin whose tarball changed unless accepted; fetches
/// the tree, and returns it with its pins.
fn resolve_and_fetch(
    args: &Add,
    asked: &[(String, Ask)],
    stored: &BTreeMap<String, Pin>,
    out: &mut impl Write,
) -> Result<(Resolution, BTreeMap<String, Pin>), Error> {
    let npmrc = load_npmrc(config_dir(&args.config))?;
    let held: BTreeMap<String, String> = stored
        .iter()
        .filter(|(name, _)| !matches!(&args.spec, Spec::Registry(spec, Some(_)) if spec == *name))
        .map(|(name, pin)| (name.clone(), pin.version.clone()))
        .collect();
    // A package that cannot agree with the held pins may move them, as in `cargo add`.
    let resolution = update::resolve_held(asked, &held, &npmrc).or_else(|_| {
        resolve::resolve(asked, &|package| npmrc.packument(package)).map_err(Error::from)
    })?;
    let pins = pins_of(&resolution);
    let accepted = tarball_changes(stored, &pins, args.accept_tarball_change)?;
    let root = fetch::cache_dir(args.cache.as_ref())?;
    fetch::fetch_pins(&pins, &root, &npmrc, out)?;
    // A closed stream only loses the notes, not the run.
    drop(accepted.iter().try_for_each(|line| writeln!(out, "{line}")));
    Ok((resolution, pins))
}

/// Writes the entry and pins of `addition` to the config file, then prints a
/// line per pin that is new or changed and its note.
fn write_config(
    args: &Add,
    doc: DocumentMut,
    addition: Addition<'_>,
    out: &mut impl Write,
) -> Result<(), Error> {
    let Addition { name, source, pins, note } = addition;
    let said = changes(&old_pins(&doc), pins);
    let written = with_pins(with_dependency(doc, name, args, source)?, pins);
    write_file(&args.config, &written.to_string())?;
    // A closed stream only loses the notes, not the run.
    drop(said.into_iter().chain(note).try_for_each(|line| writeln!(out, "{line}")));
    Ok(())
}

/// Runs `sofi add`: resolves the tree of the package with the registry
/// dependencies the config file has, fetches it, writes the entry and the pins,
/// and prints a line per pin that is new or changed. A library directory is
/// written as a path dependency, its name from its package.json.
pub(crate) fn add(args: &Add, out: &mut impl Write) -> Result<(), Error> {
    match &args.spec {
        // A bare name of a directory beside the config file is a path, as in
        // `cargo add`.
        Spec::Registry(name, None) if config_dir(&args.config).join(name).is_dir() => {
            add_path(args, Path::new(name), out)
        }
        Spec::Registry(name, range) => add_registry(args, name, range.as_ref(), out),
        Spec::Path(path) => add_path(args, path, out),
    }
}

fn add_registry(
    args: &Add,
    name: &String,
    range: Option<&String>,
    out: &mut impl Write,
) -> Result<(), Error> {
    args.registry
        .as_deref()
        .map(|url| route_scope(config_dir(&args.config), name, url))
        .transpose()?;
    let doc = read_doc(&args.config)?;
    let all = roots(&doc, config_dir(&args.config))?;
    let is_entry = |(root, ask): &(String, Ask)| root == name && ask.by == Requester::Root;
    let existing = all.iter().find(|ask| is_entry(ask)).map(|(_, ask)| ask.range.clone());
    let asked: Vec<(String, Ask)> = all
        .into_iter()
        .filter(|ask| !is_entry(ask))
        .chain([root(
            name,
            range.or(existing.as_ref()).map_or("*", String::as_str),
            Requester::Root,
        )])
        .collect();
    let (resolution, pins) = resolve_and_fetch(args, &asked, &pins_in(&doc), out)?;
    let picked = resolution.pins.get(name).ok_or_else(|| Error::Unresolved(name.clone()))?;
    let version = range.cloned().or_else(|| existing.is_none().then(|| format!("^{picked}")));
    let source = Source::Version(version.as_deref());
    write_config(args, doc, Addition { name, source, pins: &pins, note: None }, out)
}

/// A path dependency: every root is resolved again, the registry entries'
/// and what the path libraries depend on (the new one included), so the pins
/// stay right.
fn add_path(args: &Add, path: &Path, out: &mut impl Write) -> Result<(), Error> {
    if args.registry.is_some() {
        return Err(Error::RegistryWithPath);
    }
    let library = config_dir(&args.config).join(path);
    let name = config_file::library_name(&library)?;
    let doc = read_doc(&args.config)?;
    let path_text = path.to_str().ok_or_else(|| Error::NotUtf8(path.to_path_buf()))?;
    let asked: Vec<(String, Ask)> = roots(&doc, config_dir(&args.config))?
        .into_iter()
        .filter(|(root, ask)| *root != name || ask.by != Requester::Root)
        .chain(library_roots(&library, path_text)?)
        .collect();
    let (_, pins) = resolve_and_fetch(args, &asked, &pins_in(&doc), out)?;
    let note = format!("+ {name} (path {})", path.display());
    let addition =
        Addition { name: &name, source: Source::Path(path), pins: &pins, note: Some(note) };
    write_config(args, doc, addition, out)
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn a_new_entry_and_the_pins_are_written_as_inline_tables() -> TestResult {
        let args = Add {
            spec: Spec::Registry("@acme/ui-kit".into(), None),
            backend: Some(BackendChoice::Maud),
            output: None,
            registry: None,
            config: "sofi.toml".into(),
            accept_tarball_change: false,
            cache: None,
        };
        let doc: DocumentMut =
            "# c\n[dependencies]\nlocal = { path = \"../l\", output = \"src/l.rs\" }\n".parse()?;
        let pins = BTreeMap::from([(
            "lit".to_owned(),
            Pin { version: "3.3.1".into(), integrity: "sha512-x".into() },
        )]);
        let written = with_pins(
            with_dependency(doc, "@acme/ui-kit", &args, Source::Version(Some("^1.1.0")))?,
            &pins,
        );
        assert_eq!(
            written.to_string(),
            "# c\n[dependencies]\nlocal = { path = \"../l\", output = \"src/l.rs\" }\n\"@acme/ui-kit\" = { version = \"^1.1.0\", backend = \"maud\", output = \"src/ui_kit.rs\" }\n\n[pins]\nlit = { version = \"3.3.1\", integrity = \"sha512-x\" }\n"
        );
        Ok(())
    }

    /// The registry spec `parse_spec` should give for `name` and `range`.
    fn registry(name: &str, range: Option<&str>) -> Spec {
        Spec::Registry(name.into(), range.map(Into::into))
    }

    #[test]
    fn a_spec_splits_at_the_last_at_sign_but_not_a_scope() {
        assert_eq!(parse_spec("lit@^3"), Ok(registry("lit", Some("^3"))));
        assert_eq!(parse_spec("@acme/ui-kit@~1.0.0"), Ok(registry("@acme/ui-kit", Some("~1.0.0"))));
        assert_eq!(parse_spec("@acme/icons"), Ok(registry("@acme/icons", None)));
        assert_eq!(parse_spec("lit"), Ok(registry("lit", None)));
        assert_eq!(parse_spec("../ui"), Ok(Spec::Path("../ui".into())));
        assert_eq!(parse_spec("").ok(), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_rewrite_replaces_the_file_whole_and_keeps_its_permissions() -> TestResult {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir()?;
        let path = dir.path().join(".npmrc");
        std::fs::write(&path, "//h/:_authToken=secret\n")?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
        write_file(&path, "registry=https://h/\n")?;
        assert_eq!(std::fs::read_to_string(&path)?, "registry=https://h/\n");
        assert_eq!(std::fs::metadata(&path)?.permissions().mode() & 0o777, 0o600);
        assert_eq!(std::fs::read_dir(dir.path())?.count(), 1);
        Ok(())
    }
}

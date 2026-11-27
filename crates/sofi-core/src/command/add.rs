//! `sofi add`: a registry package and the pins of its tree, or a library
//! folder, into `sofi.toml`, without touching the rest of the file.

use std::path::{Path, PathBuf};

use crate::{
    codegen::Backend,
    command::{Command, Libraries, prune::pin_change_json},
    config::{self, Config, Edit, Problem, SofiTomlMut, Source, SourceEdit},
    error,
    fetch::{Fresh, Kind, Package, Packages, Tarball, Unpacked},
    file::{self, File, Paths},
    npmrc::Registries,
    package_json::{NotPackageJson, PackageJson},
    package_name::{PackageId, PackageName},
    pin::{PinDiff, Pins},
    plan::{
        Plan, Project, Resolvable,
        answer::{Fetched, Read, Resolved},
    },
    range::{ParseError, Range},
    registry_url::RegistryUrl,
    report::{Format, IntoReport, Report},
    resolve::{self, Preferences, Requester, Requirement, Requirements},
};

/// What `sofi add` is asked to add.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Spec {
    /// A registry package and the range asked, if any.
    Registry(PackageName, Option<Range>),
    /// A library directory, as given.
    Path(String),
}

impl Spec {
    /// The package.json a spec may name, beside the config file in `config_dir`:
    /// a folder, or a bare name probed as one.
    pub(crate) fn package_json(&self, config_dir: &Path) -> Option<PathBuf> {
        let folder = match self {
            Self::Path(dir) => dir.as_str(),
            Self::Registry(name, None) => name.as_str(),
            Self::Registry(_, Some(_)) => return None,
        };
        Some(config_dir.join(folder).join("package.json"))
    }
}

/// A path when it starts like one, else `name@range` split at the last `@` that
/// is not a scope's; the range is optional. A text without a range that is no
/// package name, such as `libs/kit`, is a path too.
pub(crate) fn parse_spec(text: &str) -> Result<Spec, ParseError> {
    if text.starts_with(['.', '/', '~']) {
        return Ok(Spec::Path(text.into()));
    }
    let (name, range) = text
        .rsplit_once('@')
        .filter(|(name, _)| !name.is_empty())
        .map(|(name, range)| (name, Some(range)))
        .unwrap_or((text, None));
    match (name.parse::<PackageName>(), range) {
        // A scope or an empty text can only mean a package.
        (Err(_), None) if !text.is_empty() && !text.starts_with('@') => Ok(Spec::Path(text.into())),
        (name, range) => Ok(Spec::Registry(name?, range.map(str::parse::<Range>).transpose()?)),
    }
}

/// Adds a library from an npm registry or a folder.
#[derive(Debug, Clone, clap::Args)]
pub struct Add {
    /// `name` or `name@range` (`@scope/name@range` for a scoped package), or a library folder (starting with `.`, `/` or `~`, or an existing one beside the config file). No range keeps the entry's range, else `^` and the version picked is written
    #[arg(value_parser = parse_spec)]
    pub spec: Spec,
    /// What the generated code plugs into [default: the entry's, else html]
    #[arg(long, value_enum)]
    pub backend: Option<Backend>,
    /// Where the generated code is written.
    #[arg(
        long,
        value_name = "PATH",
        value_hint = clap::ValueHint::AnyPath,
        help = "A `.rs` file, or a directory [default: the entry's, else src/<package name>.rs]"
    )]
    pub output: Option<PathBuf>,
    /// Registry of a scoped package, for example `https://npm.acme.dev/`; appends `@scope:registry=URL` to the .npmrc next to the config file, never a token
    #[arg(long, value_name = "URL", value_parser = |url: &str| RegistryUrl::try_from(url))]
    pub registry: Option<RegistryUrl>,
    /// The config file to write; created when missing
    #[arg(long, value_name = "PATH", default_value = "sofi.toml")]
    pub config: PathBuf,
    /// How changed pins are printed: `text`, or `json` for one object per line
    #[arg(long, value_enum, default_value_t = Format::Text)]
    pub format: Format,
    /// Pin the new integrity of a version whose tarball the registry changed, instead of stopping
    #[arg(long)]
    pub accept_tarball_change: bool,
    /// The cache to fill; for tests.
    #[arg(long, hide = true)]
    pub cache: Option<PathBuf>,
    /// What the command that runs this one says and writes once it is done.
    #[arg(skip)]
    pub(crate) after: After,
}

/// What a command that runs `sofi add` says and writes after it, by what was added.
#[derive(Debug, Clone, Default)]
pub(crate) struct After {
    /// Lines for an added library.
    pub(crate) library: Vec<String>,
    /// Lines for an added script, which has no code to generate.
    pub(crate) script: Vec<String>,
    /// A file for an added library: its path and whole content.
    pub(crate) file: Option<(PathBuf, Vec<u8>)>,
    /// Where the code of an added library is generated.
    pub(crate) code: Code,
}

/// Where the code of an added library is generated.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) enum Code {
    /// By `sofi gen`, into the `output` of the entry.
    #[default]
    Committed,
    /// By the build script of the project: the entry has no `output`.
    Built,
}

impl After {
    /// The lines and the file for what `kind` says was added.
    fn of(self, kind: &config::Kind) -> (Vec<String>, Option<(PathBuf, Vec<u8>)>) {
        match kind {
            config::Kind::Library { .. } | config::Kind::Built => (self.library, self.file),
            config::Kind::Script => (self.script, None),
        }
    }
}

impl Command for Add {
    fn plan(self, project: Project<'_>) -> Plan<'_, Report> {
        project
            .ready(self) //                       pure:   the flags
            .read() //                            effect: sofi.toml, and the folder's package.json when the spec may be one
            .try_map(Entered::of) //              pure:   what is added, and the config without it
            .read() //                            effect: the package.json of every other path library
            .try_map(Entered::rooted) //          pure:   every requirement the search starts from
            .resolve() //                         effect: packuments of the tree
            .try_map(Pinned::of) //               pure:   the search -> the pins and the entry
            .fetch() //                           effect: tarballs into the cache
            .try_map(Added::of) //                pure:   what the cache says -> the config text
            .read() //                            effect: .npmrc, when --registry adds a line
            .try_map(Added::written) //           pure:   Read<Added> -> AddReport
            .report() //                          pure:   AddReport -> Report
    }

    fn format(&self) -> Format {
        self.format
    }
}

/// Why the library cannot be added.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, miette::Diagnostic)]
pub enum Error {
    /// `--registry` with a folder.
    #[error("--registry routes a registry package, not the path {dir}")]
    #[diagnostic(help("drop --registry to add a library folder"))]
    RegistryWithPath {
        /// The folder.
        dir: String,
    },
    /// `--registry` with a package that has no scope to registry.
    #[error("--registry routes a scope, and {name} has none")]
    #[diagnostic(help("give a scoped name such as @scope/name"))]
    NoScope {
        /// The package.
        name: PackageName,
    },
    /// The library's package.json is not JSON.
    #[error("{} is not JSON at line {line} column {column}", path.display())]
    NotJson {
        /// The package.json.
        path: PathBuf,
        /// The line where the JSON breaks.
        line: usize,
        /// The column where the JSON breaks.
        column: usize,
    },
    /// The package.json `name` is no npm package name.
    #[error("{} has a name that is no package name", path.display())]
    BadName {
        /// The package.json.
        path: PathBuf,
        /// What is wrong with the name.
        #[source]
        source: ParseError,
    },
    /// The package.json has no `name`.
    #[error("{} has no name field", path.display())]
    NoName {
        /// The package.json.
        path: PathBuf,
    },
    /// The package.json has no `customElements` field.
    #[error("{} has no customElements field inside the package", path.display())]
    NoCustomElements {
        /// The package.json.
        path: PathBuf,
    },
    /// A script given `--backend` or `--output`.
    #[error("{name} has no customElements so there is no Rust to generate")]
    #[diagnostic(help("drop --backend and --output to vendor it"))]
    ScriptWithCode {
        /// The package.
        name: PackageName,
    },
    /// A script whose entry keeps the `output` of the library it was.
    #[error("{name} has no customElements so there is no Rust to generate")]
    #[diagnostic(help(
        "remove `output` from its entry in the config file to vendor it, or add the old version that has customElements"
    ))]
    ScriptWithOutput {
        /// The package.
        name: PackageName,
    },
    /// The search picked no version of the package asked for.
    #[error("the search picked no version of {name}")]
    Unpicked {
        /// The package.
        name: PackageName,
    },
}

/// The config file as one problem, for an error that is not of an entry.
pub(super) fn whole_file(error: config::Error) -> error::Error {
    error::Error::Config { problems: vec![Problem::File(error)] }
}

/// The files `add` wants first: the config file, then the folder that the
/// spec may name; a bare name is probed as a folder beside the config file.
impl Paths for Add {
    fn paths(&self) -> Vec<PathBuf> {
        let dir = self.config.parent().unwrap_or_else(|| Path::new(""));
        [self.config.clone()].into_iter().chain(self.spec.package_json(dir)).collect()
    }

    fn config(&self) -> Option<&Path> {
        Some(&self.config)
    }

    fn npmrc(&self) -> Option<PathBuf> {
        Some(self.config.parent().map(Path::to_path_buf).unwrap_or_default())
    }
}

/// Where the scope of the added package goes.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Scope {
    /// Where `.npmrc` sends it already.
    AsRouted,
    /// To the registry of `--registry`, by a new line in `.npmrc`.
    To { scope: String, registry: RegistryUrl },
}

impl Scope {
    /// `config` with the scope sent to its registry, when `--registry` said so.
    fn applied(&self, config: Config) -> Config {
        match self {
            Self::AsRouted => config,
            Self::To { scope, registry } => config.scoped(scope, registry.clone()),
        }
    }

    /// What `--registry` says of the scope of `name`.
    fn new(name: &PackageName, registry: Option<RegistryUrl>) -> Result<Self, Error> {
        match (registry, name.scope()) {
            (None, _) => Ok(Self::AsRouted),
            (Some(registry), Some(scope)) => Ok(Self::To { scope: scope.to_owned(), registry }),
            (Some(_), None) => Err(Error::NoScope { name: name.clone() }),
        }
    }
}

/// What is added.
#[derive(Debug)]
enum Entry {
    /// A registry package; its source when the flags and the file decide it,
    /// else `^` and the version picked.
    Package { name: PackageName, source: Option<SourceEdit> },
    /// A library folder named by its package.json.
    Library { name: PackageName, dir: String },
}

impl Entry {
    /// The key of the `[dependencies]` entry.
    fn key(&self) -> PackageName {
        match self {
            Self::Package { name, .. } | Self::Library { name, .. } => name.clone(),
        }
    }
}

/// What the spec turned into, before the config file is looked at again.
struct Target {
    entry: Entry,
    scope: Scope,
    /// What the search starts from for it: the requirement of a package, the dependencies of a library.
    roots: Requirements,
    /// The package whose stored pin the search must not keep.
    moving: Option<PackageName>,
}

/// The target of `spec`; `library` is the package.json read beside the
/// config file, when the spec may be a folder.
fn target(
    spec: Spec,
    registry: Option<RegistryUrl>,
    library: Option<&File>,
    doc: &SofiTomlMut,
) -> Result<Target, error::Error> {
    match (spec, registry, library) {
        (Spec::Path(dir), None, file) => folder(dir, file),
        (Spec::Path(dir), Some(_), _) => Err(Error::RegistryWithPath { dir }.into()),
        (Spec::Registry(name, None), None, Some(file @ File::Found { .. })) => {
            folder(name.to_string(), Some(file))
        }
        (Spec::Registry(name, None), Some(_), Some(File::Found { .. })) => {
            Err(Error::RegistryWithPath { dir: name.to_string() }.into())
        }
        (Spec::Registry(name, range), registry, _) => package(name, range, registry, doc),
    }
}

/// The library folder `dir`, named by its package.json.
fn folder(dir: String, file: Option<&File>) -> Result<Target, error::Error> {
    let missing = || File::Missing { path: Path::new(&dir).join("package.json") };
    let (path, text) = file.cloned().unwrap_or_else(missing).found()?;
    let value = json(&path, &text)?;
    let name = library_name(&path, &value)?
        .parse::<PackageName>()
        .map_err(|source| Error::BadName { path: path.clone(), source })?;
    let roots = roots_of(&dir, &value)?;
    Ok(Target { entry: Entry::Library { name, dir }, scope: Scope::AsRouted, roots, moving: None })
}

/// The registry package `name` in `range`, or the range its entry has.
fn package(
    name: PackageName,
    range: Option<Range>,
    registry: Option<RegistryUrl>,
    doc: &SofiTomlMut,
) -> Result<Target, error::Error> {
    let scope = Scope::new(&name, registry)?;
    // An entry that has no valid source is the one being repaired.
    let existing = doc.dependencies().ok().and_then(|entries| {
        entries.into_iter().find_map(|(entry, source)| match source {
            Source::Registry(found) if entry == name.as_str() => Some(found),
            Source::Registry(_) | Source::Path(_) => None,
        })
    });
    let wanted = match range.clone().or_else(|| existing.clone()) {
        Some(wanted) => wanted,
        None => any_range(&name)?,
    };
    let source = match (&range, &existing) {
        (Some(given), _) => Some(SourceEdit::Set(Source::Registry(given.clone()))),
        (None, Some(_)) => Some(SourceEdit::Keep),
        (None, None) => None,
    };
    let moving = range.map(|_| name.clone());
    let roots = vec![(name.clone(), Requirement { range: wanted, by: Requester::Project })];
    Ok(Target { entry: Entry::Package { name, source }, scope, roots, moving })
}

/// The range that allows any version, asked of the root for `name`.
pub(super) fn any_range(name: &PackageName) -> Result<Range, resolve::Error> {
    "*".parse::<Range>().map_err(|source| resolve::Error::Dependency {
        by: Requester::Project,
        dependency: name.to_string(),
        source,
    })
}

/// The package.json `text` of `path` as JSON.
pub(super) fn json(path: &Path, text: &str) -> Result<serde_json::Value, Error> {
    serde_json::from_str(text).map_err(|error| Error::NotJson {
        path: path.to_owned(),
        line: error.line(),
        column: error.column(),
    })
}

/// The package.json `text` of `path` as a library's.
pub(super) fn package_json(path: &Path, text: &str) -> Result<PackageJson, Error> {
    text.parse().map_err(|NotPackageJson { source }| Error::NotJson {
        path: path.to_owned(),
        line: source.line(),
        column: source.column(),
    })
}

/// The `name` of a library, which must have `customElements` too.
pub(super) fn library_name(path: &Path, package: &serde_json::Value) -> Result<String, Error> {
    let field = |key| package.get(key).and_then(serde_json::Value::as_str);
    field("customElements").ok_or_else(|| Error::NoCustomElements { path: path.to_owned() })?;
    field("name").map(str::to_owned).ok_or_else(|| Error::NoName { path: path.to_owned() })
}

// shortcut: `folder` still reads a `Value`; drop `library_name` when it reads a `PackageJson`.
/// The `name` of a typed library, which must have `customElements` too.
pub(super) fn typed_name<'a>(
    path: &Path,
    package: &'a PackageJson,
) -> Result<&'a PackageName, Error> {
    package
        .custom_elements
        .as_ref()
        .ok_or_else(|| Error::NoCustomElements { path: path.to_owned() })?;
    package.name.as_ref().ok_or_else(|| Error::NoName { path: path.to_owned() })
}

/// What the library in `dir` depends on at run time, asked by the library.
fn roots_of(dir: &str, package: &serde_json::Value) -> Result<Requirements, resolve::Error> {
    let by = Requester::Library { path: PathBuf::from(dir) };
    ["dependencies", "peerDependencies"]
        .iter()
        .filter_map(|field| package.get(field)?.as_object())
        .flatten()
        .filter_map(|(name, range)| Some((name.as_str(), range.as_str()?)))
        .map(|(name, range)| {
            let wrong = |source| resolve::Error::Dependency {
                by: by.clone(),
                dependency: name.to_owned(),
                source,
            };
            let requirement =
                Requirement { range: range.parse::<Range>().map_err(wrong)?, by: by.clone() };
            Ok((name.parse::<PackageName>().map_err(wrong)?, requirement))
        })
        .collect()
}

/// The requirements of the library in `dir`, whose package.json is `file`.
pub(super) fn library_roots(dir: &str, file: File) -> Result<Requirements, error::Error> {
    let (path, text) = file.found()?;
    Ok(roots_of(dir, &json(&path, &text)?)?)
}

/// The config of `doc`; one with no `[dependencies]` table has no entries.
pub(super) fn config_of(
    path: &Path,
    doc: &SofiTomlMut,
    registries: Registries,
) -> Result<Config, error::Error> {
    Config::read(path, &doc.text(), registries.clone()).or_else(|problems| {
        match problems.as_slice() {
            [Problem::File(config::Error::NoDependencies { .. })] => Ok(Config::empty(
                path.parent().map(Path::to_path_buf).unwrap_or_default(),
                registries,
            )),
            _ => Err(error::Error::Config { problems }),
        }
    })
}

/// What is added to which config file, and what the search starts from.
#[derive(Debug)]
#[must_use = "a value does nothing until the plan goes on from it"]
struct Entered {
    path: PathBuf,
    doc: SofiTomlMut,
    /// The entries that stay: the config file without the one added.
    config: Config,
    entry: Entry,
    scope: Scope,
    roots: Requirements,
    /// The other path libraries, whose dependencies the search needs too.
    libraries: Libraries,
    moving: Option<PackageName>,
    backend: Option<Backend>,
    output: Option<PathBuf>,
    tarball: Tarball,
    after: After,
}

impl Entered {
    /// The config file and the folder read: what the spec is.
    fn of(read: Read<Add>) -> Result<Self, error::Error> {
        let (add, files, registries) = read.into_registered();
        let Add { spec, backend, output, registry, config, accept_tarball_change, after, .. } = add;
        let (file, rest) =
            files.split_first().ok_or_else(|| file::Error::Missing { path: config.clone() })?;
        let (path, bytes) = file.clone().or_empty();
        let text =
            String::from_utf8(bytes).map_err(|_| file::Error::NotText { path: path.clone() })?;
        let doc = SofiTomlMut::parse(&path, &text).map_err(whole_file)?;
        let Target { entry, scope, roots, moving } = target(spec, registry, rest.first(), &doc)?;
        // The entry that is added is replaced whatever is wrong with it.
        let key = entry.key();
        let kept = doc
            .names()
            .iter()
            .any(|name| name == key.as_str())
            .then(|| doc.clone().without_dependency(key.as_str()))
            .transpose()
            .map_err(whole_file)?
            .unwrap_or_else(|| doc.clone());
        let libraries = Libraries::of(&kept)?;
        let applied = scope.applied(config_of(&path, &kept, registries)?);
        Ok(Self {
            config: applied,
            path,
            doc,
            entry,
            scope,
            roots,
            libraries,
            moving,
            backend,
            output,
            tarball: Tarball::from(accept_tarball_change),
            after,
        })
    }

    /// The other libraries' package.json read: their dependencies join the requirements.
    fn rooted(read: Read<Self>) -> Result<Self, error::Error> {
        let (entered, files) = read.into_parts();
        Ok(Self { libraries: entered.libraries.rooted(files)?, ..entered })
    }
}

impl Paths for Entered {
    fn paths(&self) -> Vec<PathBuf> {
        self.libraries.paths(self.config.dir())
    }
}

impl Resolvable for Entered {
    fn requirements(&self) -> Requirements {
        self.libraries.requirements(&self.config, &self.roots)
    }

    fn kept_preferences(&self) -> Preferences {
        let pins = self.config.pins().iter();
        pins.filter(|(name, _)| Some(*name) != self.moving.as_ref())
            .map(|(name, version)| (name.clone(), version.clone()))
            .collect()
    }

    fn registries(&self) -> &Registries {
        self.config.registries()
    }
}

/// The new pins and the entry to write, with what is to be said of them.
#[derive(Debug)]
#[must_use = "a value does nothing until the plan goes on from it"]
struct Pinned {
    entered: Entered,
    pins: Pins,
    source: SourceEdit,
    packages: Vec<Package>,
    changes: Vec<PinDiff>,
    path_note: Option<String>,
}

impl Pinned {
    /// The search done: every pin of the tree, and the entry that holds the package.
    fn of(resolved: Resolved<Entered>) -> Result<Self, error::Error> {
        let (entered, resolution) = resolved.into_parts();
        let pins = Pins::from(&resolution);
        let stored = entered.doc.pins();
        let changes: Vec<PinDiff> = stored
            .diff(&pins)
            .map(|change| entered.tarball.allow(change))
            .collect::<Result<_, _>>()?;
        let (source, path_note) = entry_source(&entered.entry, &resolution)?;
        let packages = packages(&pins, entered.config.registries());
        Ok(Self { entered, pins, source, packages, changes, path_note })
    }
}

/// How the entry is written, and what to say of a library folder.
fn entry_source(
    entry: &Entry,
    resolution: &resolve::Resolution,
) -> Result<(SourceEdit, Option<String>), error::Error> {
    match entry {
        Entry::Package { source: Some(source), .. } => Ok((source.clone(), None)),
        Entry::Package { name, source: None } => Ok((caret(name, resolution)?, None)),
        Entry::Library { name, dir } => {
            Ok((SourceEdit::Set(Source::Path(dir.clone())), Some(format!("+ {name} (path {dir})"))))
        }
    }
}

/// `^` and the version picked for `name`.
fn caret(name: &PackageName, resolution: &resolve::Resolution) -> Result<SourceEdit, error::Error> {
    let picked = resolution.get(name).ok_or_else(|| Error::Unpicked { name: name.clone() })?;
    let range = format!("^{}", picked.version).as_str().parse::<Range>().map_err(|source| {
        resolve::Error::Dependency { by: Requester::Project, dependency: name.to_string(), source }
    })?;
    Ok(SourceEdit::Set(Source::Registry(range)))
}

impl Packages for Pinned {
    fn packages(&self) -> Vec<Package> {
        self.packages.clone()
    }

    fn tarball(&self) -> Tarball {
        self.entered.tarball
    }
}

/// The config text to write, and what `.npmrc` needs.
#[derive(Debug)]
#[must_use = "a value does nothing until the plan goes on from it"]
struct Added {
    scope: Scope,
    npmrc: PathBuf,
    report: AddReport,
}

impl Added {
    /// The packages are in the cache: what the added one is decides how its entry is written.
    fn of(fetched: Fetched<Pinned>) -> Result<Self, error::Error> {
        let progress = fetched_lines(&fetched, &fetched.value().pins);
        let (kind, package) = kind_of(&fetched.value().entered.entry, fetched.unpacked());
        let Pinned { entered, pins, source, changes, path_note, .. } = fetched.into_value();
        let Entered { path, doc, config, entry, scope, backend, output, after, .. } = entered;
        let name = entry.key();
        let requested = match after.code {
            Code::Committed => config::Kind::Library { backend, output },
            Code::Built => config::Kind::Built,
        };
        let kind =
            entry_kind(kind, package.as_ref(), doc.output_of(name.as_str()).is_some(), requested)?;
        let script = matches!(kind, config::Kind::Script).then(|| format!("{name} has no customElements: pinned for vendoring, no Rust generated; run `sofi vendor <dir>` to copy it"));
        let (hints, file) = after.of(&kind);
        let text = doc
            .with_dependency(&Edit { name, source, kind })
            .map_err(whole_file)?
            .with_pins(&pins)
            .text();
        Ok(Self {
            scope,
            npmrc: config.dir().join(".npmrc"),
            report: AddReport {
                config: (path, (text.into_bytes(), None)),
                npmrc: None,
                side_file: file.map(|(side_path, bytes)| (side_path, (bytes, None))),
                progress,
                changes,
                notes: path_note.into_iter().chain(script).chain(hints).collect(),
            },
        })
    }

    /// The config, and `.npmrc` with the scope's line at its end, unless it has the line.
    fn written(read: Read<Self>) -> Result<AddReport, error::Error> {
        let (added, files) = read.into_parts();
        let npmrc = files
            .into_iter()
            .next()
            .zip(scope_line(added.scope))
            .map(|(file, line)| appended(file, &line))
            .transpose()?
            .flatten();
        Ok(AddReport { npmrc, ..added.report })
    }
}

/// The files and messages to report after adding a package.
#[derive(Debug)]
struct AddReport {
    config: Written,
    npmrc: Option<Written>,
    side_file: Option<Written>,
    progress: Vec<String>,
    changes: Vec<PinDiff>,
    notes: Vec<String>,
}

impl IntoReport for AddReport {
    fn report(self, format: Format) -> Report {
        let Self { config, npmrc, side_file, progress, changes, notes } = self;
        let (lines, stderr) = match format {
            Format::Text => (
                progress
                    .into_iter()
                    .chain(
                        changes
                            .iter()
                            .filter(|change| !change.is_removed())
                            .map(ToString::to_string),
                    )
                    .chain(notes)
                    .collect(),
                Vec::new(),
            ),
            Format::Json => (
                changes.iter().map(pin_change_json).collect(),
                progress.into_iter().chain(notes).collect(),
            ),
        };
        Report {
            files: core::iter::once(config).chain(npmrc).chain(side_file).collect(),
            lines,
            stderr,
            ..Report::default()
        }
    }
}

/// The packages to put into the cache: each pin, from the registry `registries` give it.
pub(super) fn packages(pins: &Pins, registries: &Registries) -> Vec<Package> {
    pins.iter()
        .map(|pin| Package {
            id: PackageId::from(pin),
            registry: registries.of(pin.0),
            integrity: pin.1.integrity.clone(),
        })
        .collect()
}

/// A line for each package downloaded, at the version `pins` has, then the
/// summary of the install: how many were fetched or cached.
pub(super) fn fetched_lines<T>(fetched: &Fetched<T>, pins: &Pins) -> Vec<String> {
    let total = fetched.unpacked().len();
    let downloaded: Vec<&PackageName> = fetched
        .unpacked()
        .iter()
        .filter(|(_, it)| it.fresh == Fresh::Downloaded)
        .map(|(name, _)| name)
        .collect();
    let summary = (total > 0).then(|| {
        let cached = total.saturating_sub(downloaded.len());
        format!("[pins]: {} fetched, {cached} already cached", downloaded.len())
    });
    let lines = downloaded
        .iter()
        .filter_map(|name| Some(format!("fetched {name} {}", pins.get(*name)?.version)));
    lines.chain(summary).collect()
}

/// What the cache made of the added package; a folder is not installed, and
/// is a library by what it is.
fn kind_of(entry: &Entry, unpacked: &[(PackageName, Unpacked)]) -> (Kind, Option<PackageName>) {
    match entry {
        Entry::Package { name, .. } => {
            let found = unpacked.iter().find_map(|(it, what)| (it == name).then_some(what.kind));
            (found.unwrap_or(Kind::Library), Some(name.clone()))
        }
        Entry::Library { .. } => (Kind::Library, None),
    }
}

/// The `.npmrc` line that sends the scope to its registry.
fn scope_line(scope: Scope) -> Option<String> {
    match scope {
        Scope::AsRouted => None,
        Scope::To { scope, registry } => Some(format!("{scope}:registry={}", registry.as_str())),
    }
}

/// How the entry is written once the package is known to be a library or a
/// script, which `--backend` and `--output` (`requested`) cannot ask code of.
fn entry_kind(
    found: Kind,
    package: Option<&PackageName>,
    has_output: bool,
    requested: config::Kind,
) -> Result<config::Kind, Error> {
    match (found, package, has_output, &requested) {
        (Kind::Library, ..) => Ok(requested),
        (Kind::Script, Some(name), true, _) => Err(Error::ScriptWithOutput { name: name.clone() }),
        (Kind::Script, Some(_), false, config::Kind::Library { backend: None, output: None })
        | (Kind::Script, None, ..) => Ok(config::Kind::Script),
        (Kind::Script, Some(name), false, _) => Err(Error::ScriptWithCode { name: name.clone() }),
    }
}

/// `.npmrc` is read only when `--registry` adds a line to it.
impl Paths for Added {
    fn paths(&self) -> Vec<PathBuf> {
        match self.scope {
            Scope::AsRouted => Vec::new(),
            Scope::To { .. } => vec![self.npmrc.clone()],
        }
    }
}

/// A file to write: its path, its whole content, and its mode.
type Written = (PathBuf, (Vec<u8>, Option<u32>));

/// `file` with `line` at its end, unless it has the line already.
fn appended(file: File, line: &str) -> Result<Option<Written>, file::Error> {
    let (path, bytes) = file.or_empty();
    let text = String::from_utf8(bytes).map_err(|_| file::Error::NotText { path: path.clone() })?;
    let separator = if text.is_empty() || text.ends_with('\n') { "" } else { "\n" };
    let present = text.lines().any(|existing| existing.trim() == line);
    Ok((!present).then(|| (path, (format!("{text}{separator}{line}\n").into_bytes(), None))))
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::*;
    use crate::{
        cli::{failed, reported, requested, run, sofi_toml_only},
        event::Verbosity,
        exchange::{Registry, Request, Responses},
        range::Version,
        secret::Text,
    };

    type Fallible = Result<(), Box<dyn core::error::Error>>;

    use core::str::from_utf8;

    fn shown(report: &Report) -> String {
        let files = report
            .files
            .iter()
            .map(|(p, (b, m))| format!("{p:?} {m:?}\n{}", from_utf8(b).unwrap_or_default()))
            .collect::<Vec<_>>()
            .join("\n");
        format!("{}\n---\n{files}\n---\n{:?}", report.lines.join("\n"), report.status)
    }

    const LIT: &str = r#"{"versions":{"3.0.0":{"dist":{"tarball":"https://r/lit.tgz","integrity":"sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=="}}}}"#;

    fn add(spec: &str, output: Option<&str>) -> Result<Add, ParseError> {
        Ok(Add {
            spec: parse_spec(spec)?,
            backend: None,
            output: output.map(PathBuf::from),
            registry: None,
            config: "sofi.toml".into(),
            format: Format::Text,
            accept_tarball_change: false,
            cache: None,
            after: After::default(),
        })
    }

    /// The answers of an empty project whose registry has `lit` 3.0.0, which
    /// the cache unpacked as `kind`.
    fn responses(kind: Kind) -> Result<Responses, Box<dyn core::error::Error>> {
        let registry =
            Registry { url: RegistryUrl::npmjs(), tokens: crate::npmrc::Tokens::default() };
        let name = "lit".parse::<PackageName>()?;
        let package = Package {
            id: PackageId { name: name.clone(), version: Version::parse("3.0.0")? },
            registry: registry.clone(),
            integrity: "sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==".parse()?,
        };
        let unpacked = Unpacked { fresh: Fresh::Downloaded, kind };
        Ok(Responses {
            read: sofi_toml_only([(
                "sofi.toml".into(),
                Ok(File::Missing { path: "sofi.toml".into() }),
            )]),
            npmrc: [("".into(), Ok(Text::new(String::new())))].into_iter().collect(),
            packument: [((name, registry), Ok(LIT.to_owned()))].into_iter().collect(),
            fetch: [((package, Tarball::Refuse), Ok(unpacked))].into_iter().collect(),
            ..Responses::default()
        })
    }

    #[test]
    fn a_plan_asks_for_the_config_file_first() -> Fallible {
        let round = run(add("lit@^3", None)?, &Responses::default(), Verbosity::Normal);
        assert_eq!(requested(round), Some((Request::Read("sofi.toml".into()), 0)));
        Ok(())
    }

    #[rstest]
    #[case::a_package_into_a_missing_file_is_pinned_and_written(
        Kind::Library,
        "a_package_into_a_missing_file_is_pinned_and_written"
    )]
    #[case::a_script_is_written_as_a_bare_range(
        Kind::Script,
        "a_script_is_written_as_a_bare_range"
    )]
    fn an_added_package_is_pinned_and_written(#[case] kind: Kind, #[case] name: &str) -> Fallible {
        let round = run(add("lit@^3", None)?, &responses(kind)?, Verbosity::Normal);

        let report = reported(round).ok_or("not done")?;

        insta::assert_snapshot!(name, shown(&report));
        Ok(())
    }

    #[test]
    fn json_output_separates_pin_changes_from_progress() {
        let command = Add { format: Format::Json, ..add("lit@^3", None).unwrap() };
        let round = run(command, &responses(Kind::Script).unwrap(), Verbosity::Normal);
        let report = reported(round).unwrap();

        assert_eq!(report.lines, [r#"{"kind":"added","name":"lit","version":"3.0.0"}"#]);
        assert_eq!(
            report.stderr,
            [
                "fetched lit 3.0.0",
                "[pins]: 1 fetched, 0 already cached",
                "lit has no customElements: pinned for vendoring, no Rust generated; run `sofi vendor <dir>` to copy it",
            ]
        );
    }

    #[test]
    fn a_script_takes_no_code_flag() -> Fallible {
        let round =
            run(add("lit@^3", Some("src/lit.rs"))?, &responses(Kind::Script)?, Verbosity::Normal);

        let error = failed(round).ok_or("did not fail")?;

        let head: &dyn core::error::Error = &error;
        let chain = core::iter::successors(Some(head), |e| e.source());
        assert_eq!(
            chain.map(ToString::to_string).collect::<Vec<_>>(),
            ["cannot add the library", "lit has no customElements so there is no Rust to generate"]
        );
        Ok(())
    }

    #[test]
    fn a_registry_flag_needs_a_scope() -> Fallible {
        let url = RegistryUrl::try_from("https://npm.acme.dev")?;
        let unscoped = Scope::new(&"lit".parse::<PackageName>()?, Some(url));
        assert_eq!(unscoped, Err(Error::NoScope { name: "lit".parse::<PackageName>()? }));
        assert_eq!(
            unscoped.err().map(|error| error.to_string()).as_deref(),
            Some("--registry routes a scope, and lit has none")
        );
        Ok(())
    }
}

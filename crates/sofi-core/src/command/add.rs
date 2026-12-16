//! `sofi add`: a registry package and the pins of its tree, or a library
//! folder, into `sofi.toml`, without touching the rest of the file.

use std::path::{Path, PathBuf};

use crate::{
    codegen::Backend,
    command::{Command, LibraryRequirements, PathLibraries, prune::pin_change_json},
    config::{
        self, Config, ConfigDocument, DependencyEdit, DependencyKind, Problem, Source, SourceEdit,
    },
    error,
    fetch::{FetchOutcome, FetchStatus, Package, PackageKind, Packages, TarballChangePolicy},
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
    report::{Expected, FileChanges, Format, IntoReport, Report, WritePolicy},
    resolve::{self, PreferredVersions, Requester, Requirement, Requirements},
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
        let directory = match self {
            Self::Path(dir) => dir.as_str(),
            Self::Registry(name, None) => name.as_str(),
            Self::Registry(_, Some(_)) => return None,
        };
        Some(config_dir.join(directory).join("package.json"))
    }
}

/// A path when it starts like one, else `name@range` split at the last `@` that
/// is not a scope's; the range is optional. A text without a range that is no
/// package name, such as `libs/kit`, is a path too.
pub(crate) fn parse_spec(text: &str) -> Result<Spec, ParseError> {
    if text.starts_with(['.', '/', '~']) || (!text.starts_with('@') && text.contains(['/', '\\'])) {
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
        short,
        long,
        value_name = "PATH",
        value_hint = clap::ValueHint::AnyPath,
        help = "A `.rs` file, or a directory [default: the entry's, else src/<package name>.rs]"
    )]
    pub output: Option<PathBuf>,
    /// Registry of a scoped package, for example `https://npm.acme.dev/`; appends `@scope:registry=URL` to the .npmrc next to the config file, never a token
    #[arg(long, value_name = "URL", value_parser = crate::cli::RegistryValueParser)]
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
    /// Optional `[vendor]` directory to write into `sofi.toml` (set by `sofi init --vendor`).
    #[arg(skip)]
    pub(crate) vendor: Option<PathBuf>,
    /// What the command that runs this one says and writes once it is done.
    #[arg(skip)]
    pub(crate) instructions: InitInstructions,
}

/// What a command that runs `sofi add` says and writes after it, by what was added.
#[derive(Debug, Clone, Default)]
pub(crate) struct InitInstructions {
    /// Lines for an added library.
    pub(crate) library: Vec<String>,
    /// Lines for an added script, which has no code to generate.
    pub(crate) script: Vec<String>,
    /// A file for an added library: its path and whole content.
    pub(crate) build_script: Option<(PathBuf, Vec<u8>)>,
    /// Cargo manifest for the guarded scaffold edit.
    pub(crate) cargo: Option<(PathBuf, String)>,
    /// Where the code of an added library is generated.
    pub(crate) generation: GenerationMode,
}

/// Where the code of an added library is generated.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) enum GenerationMode {
    /// By `sofi gen`, into the `output` of the entry.
    #[default]
    CommittedModule,
    /// By the build script of the project: the entry has no `output`.
    BuildScript,
}

impl InitInstructions {
    /// The lines and the file for what `kind` says was added.
    fn for_kind(self, kind: &DependencyKind) -> (Vec<String>, Option<(PathBuf, Vec<u8>)>) {
        use DependencyKind::{BuildScript, Library, Script};
        match kind {
            Library { .. } | BuildScript => (self.library, self.build_script),
            Script => (self.script, None),
        }
    }
}

impl Command for Add {
    fn plan(self, project: Project<'_>) -> Plan<'_, Report> {
        project
            .ready(self) //                                      pure:   the flags
            .read() //                                           effect: sofi.toml, and the folder's package.json when the spec may be one
            .try_map(AddInputs::from_config) //                  pure:   what is added, and the config without it
            .read() //                                           effect: the package.json of every other path library
            .try_map(AddInputs::with_library_requirements) //    pure:   every requirement the search starts from
            .resolve() //                                        effect: packuments of the tree
            .try_map(ResolvedAddition::from_resolution) //       pure:   the search -> the pins and the entry
            .fetch() //                                          effect: tarballs into the cache
            .try_map(PendingRegistryEdit::from_packages) //      pure:   what the cache says -> the config text
            .read() //                                           effect: .npmrc, when --registry adds a line
            .try_map(PendingRegistryEdit::with_registry_edit) // pure:   Read<PendingRegistryEdit> -> AddReport
            .report() //                                         pure:   AddReport -> Report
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
pub(super) fn config_file_error(error: config::Error) -> error::Error {
    error::Error::Config { problems: vec![Problem::File(error)] }
}

/// The files `add` wants first: the config file, and any folder `package.json`
/// the spec may name; a bare name is probed as a folder beside the config file.
impl Paths for Add {
    fn paths(&self) -> Vec<PathBuf> {
        let dir = self.config.parent().unwrap_or_else(|| Path::new(""));
        self.spec.package_json(dir).into_iter().collect()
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
enum RegistryRoute {
    /// Where `.npmrc` sends it already.
    Keep,
    /// To the registry of `--registry`, by a new line in `.npmrc`.
    Set { scope: String, registry: RegistryUrl },
}

impl RegistryRoute {
    /// `config` with the scope sent to its registry, when `--registry` said so.
    fn apply_to(&self, config: Config) -> Result<Config, config::Error> {
        match self {
            Self::Keep => Ok(config),
            Self::Set { scope, registry } => config
                .check_scope_route(scope, registry)
                .map(|()| config.scoped(scope, registry.clone())),
        }
    }

    /// What `--registry` says of the scope of `name`.
    fn new(name: &PackageName, registry: Option<RegistryUrl>) -> Result<Self, Error> {
        match (registry, name.scope()) {
            (None, _) => Ok(Self::Keep),
            (Some(registry), Some(scope)) => Ok(Self::Set { scope: scope.to_owned(), registry }),
            (Some(_), None) => Err(Error::NoScope { name: name.clone() }),
        }
    }
}

/// What is added.
#[derive(Debug)]
enum NewDependency {
    /// A registry package; its source when the flags and the file decide it,
    /// else `^` and the version picked.
    Registry { name: PackageName, source: Option<SourceEdit> },
    /// A library folder named by its package.json.
    Path { name: PackageName, dir: String },
}

impl NewDependency {
    /// The key of the `[dependencies]` entry.
    fn key(&self) -> PackageName {
        match self {
            Self::Registry { name, .. } | Self::Path { name, .. } => name.clone(),
        }
    }
}

/// What the spec turned into, before the config file is looked at again.
struct AddTarget {
    entry: NewDependency,
    route: RegistryRoute,
    /// What the search starts from for it: the requirement of a package, the dependencies of a library.
    roots: Requirements,
    /// The package whose stored pin the search must not keep.
    package_to_update: Option<PackageName>,
}

/// The target of `spec`; `library` is the package.json read beside the
/// config file, when the spec may be a folder.
fn target(
    spec: Spec,
    registry: Option<RegistryUrl>,
    library: Option<&File>,
    doc: &ConfigDocument,
) -> Result<AddTarget, error::Error> {
    match (spec, registry, library) {
        (Spec::Path(dir), None, file) => path_target(dir, file),
        (Spec::Path(dir), Some(_), _) => Err(Error::RegistryWithPath { dir }.into()),
        (Spec::Registry(name, None), None, Some(file @ File::Found { .. })) => {
            path_target(name.to_string(), Some(file))
        }
        (Spec::Registry(name, None), Some(_), Some(File::Found { .. })) => {
            Err(Error::RegistryWithPath { dir: name.to_string() }.into())
        }
        (Spec::Registry(name, range), registry, _) => registry_target(name, range, registry, doc),
    }
}

/// The library folder `dir`, named by its package.json.
fn path_target(dir: String, file: Option<&File>) -> Result<AddTarget, error::Error> {
    let missing = || File::Missing { path: Path::new(&dir).join("package.json") };
    let (path, text) = file.cloned().unwrap_or_else(missing).into_text()?;
    let package = package_json(&path, &text)?;
    let name = manifest_library_name(&path, &package)?.clone();
    let roots = roots_of(&dir, &package)?;
    Ok(AddTarget {
        entry: NewDependency::Path { name, dir },
        route: RegistryRoute::Keep,
        roots,
        package_to_update: None,
    })
}

/// The registry package `name` in `range`, or the range its entry has.
fn registry_target(
    name: PackageName,
    range: Option<Range>,
    registry: Option<RegistryUrl>,
    doc: &ConfigDocument,
) -> Result<AddTarget, error::Error> {
    let route = RegistryRoute::new(&name, registry)?;
    // An entry that has no valid source is the one being repaired.
    let configured_range = doc.dependencies().ok().and_then(|entries| {
        entries.into_iter().find_map(|(entry, source)| match source {
            Source::Registry(existing_range) if entry == name.as_str() => Some(existing_range),
            Source::Registry(_) | Source::Path(_) => None,
        })
    });
    let requested_range = match range.clone().or_else(|| configured_range.clone()) {
        Some(requested_range) => requested_range,
        None => any_range(&name)?,
    };
    let source = match (&range, &configured_range) {
        (Some(given), _) => Some(SourceEdit::Set(Source::Registry(given.clone()))),
        (None, Some(_)) => Some(SourceEdit::Keep),
        (None, None) => None,
    };
    let package_to_update = range.map(|_| name.clone());
    let roots =
        vec![(name.clone(), Requirement { range: requested_range, by: Requester::Project })];
    Ok(AddTarget {
        entry: NewDependency::Registry { name, source },
        route,
        roots,
        package_to_update,
    })
}

/// The range that allows any version, asked of the root for `name`.
pub(super) fn any_range(name: &PackageName) -> Result<Range, resolve::Error> {
    "*".parse::<Range>().map_err(|source| resolve::Error::Dependency {
        by: Requester::Project,
        dependency: name.to_string(),
        source,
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

/// The `name` of a typed library, which must have `customElements` too.
pub(super) fn manifest_library_name<'a>(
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
fn roots_of(dir: &str, package: &PackageJson) -> Result<Requirements, resolve::Error> {
    let by = Requester::Library { path: PathBuf::from(dir) };
    package
        .required_dependencies()
        .into_iter()
        .map(|(name, range)| {
            let range = range.clone().map_err(|source| resolve::Error::Dependency {
                by: by.clone(),
                dependency: name.to_string(),
                source,
            })?;
            Ok((name.clone(), Requirement { range, by: by.clone() }))
        })
        .collect()
}

/// The requirements of the library in `dir`, whose package.json is `file`.
pub(super) fn library_roots(dir: &str, file: File) -> Result<Requirements, error::Error> {
    let (path, text) = file.into_text()?;
    let package = package_json(&path, &text)?;
    Ok(roots_of(dir, &package)?)
}

/// The config of `doc`; one with no `[dependencies]` table has no entries.
pub(super) fn config_of(
    path: &Path,
    doc: &ConfigDocument,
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
struct AddInputs<L = LibraryRequirements> {
    path: PathBuf,
    doc: ConfigDocument,
    /// The entries that stay: the config file without the one added.
    config: Config,
    entry: NewDependency,
    route: RegistryRoute,
    roots: Requirements,
    /// The other path libraries, whose dependencies the search needs too.
    libraries: L,
    package_to_update: Option<PackageName>,
    backend: Option<Backend>,
    output: Option<PathBuf>,
    tarball_change_policy: TarballChangePolicy,
    vendor: Option<PathBuf>,
    instructions: InitInstructions,
}

impl AddInputs<PathLibraries> {
    /// The config file and the folder read: what the spec is.
    fn from_config(read: Read<Add>) -> Result<Self, error::Error> {
        let (add, config_file, files, registries) = read.into_config_parts();
        let Add {
            spec,
            backend,
            output,
            registry,
            config,
            accept_tarball_change,
            vendor,
            instructions,
            ..
        } = add;
        let file = config_file.ok_or_else(|| file::Error::Missing { path: config.clone() })?;
        let (path, bytes) = file.into_bytes_or_empty();
        let text =
            String::from_utf8(bytes).map_err(|_| file::Error::NotText { path: path.clone() })?;
        let doc = ConfigDocument::parse(&path, &text).map_err(config_file_error)?;
        let AddTarget { entry, route, roots, package_to_update } =
            target(spec, registry, files.first(), &doc)?;
        // The entry that is added is replaced whatever is wrong with it.
        let key = entry.key();
        let removed = doc
            .names()
            .iter()
            .any(|name| name == key.as_str())
            .then(|| doc.clone().without_dependency(key.as_str()))
            .transpose()
            .map_err(config_file_error)?;
        let remaining_doc = removed.as_ref().unwrap_or(&doc);
        let libraries = PathLibraries::from_config(remaining_doc)?;
        let remaining = config_of(&path, remaining_doc, registries)?;
        let retained = match &entry {
            NewDependency::Registry { .. } => doc.registry_of(&key).map_err(config_file_error)?,
            NewDependency::Path { .. } => None,
        };
        let routed_config = match retained {
            Some(url) => remaining.with_toml_route(&key, url),
            None => Ok(remaining),
        }
        .and_then(|routed| route.apply_to(routed))
        .map_err(config_file_error)?;
        Ok(Self {
            config: routed_config,
            path,
            doc,
            entry,
            route,
            roots,
            libraries,
            package_to_update,
            backend,
            output,
            tarball_change_policy: TarballChangePolicy::from(accept_tarball_change),
            vendor,
            instructions,
        })
    }

    /// The other libraries' package.json read: their dependencies join the requirements.
    fn with_library_requirements(read: Read<Self>) -> Result<AddInputs, error::Error> {
        let (inputs, files) = read.into_parts();
        Ok(AddInputs {
            libraries: inputs.libraries.with_package_files(files)?,
            path: inputs.path,
            doc: inputs.doc,
            config: inputs.config,
            entry: inputs.entry,
            route: inputs.route,
            roots: inputs.roots,
            package_to_update: inputs.package_to_update,
            backend: inputs.backend,
            output: inputs.output,
            tarball_change_policy: inputs.tarball_change_policy,
            vendor: inputs.vendor,
            instructions: inputs.instructions,
        })
    }
}

impl Paths for AddInputs<PathLibraries> {
    fn paths(&self) -> Vec<PathBuf> {
        self.libraries.paths(self.config.dir())
    }
}

impl Resolvable for AddInputs<LibraryRequirements> {
    fn requirements(&self) -> Requirements {
        self.libraries.requirements(&self.config, &self.roots)
    }

    fn preferred_versions(&self) -> PreferredVersions {
        let preferred_versions = self.config.preferred_versions().iter();
        preferred_versions
            .filter(|(name, _)| Some(*name) != self.package_to_update.as_ref())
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
struct ResolvedAddition {
    inputs: AddInputs,
    pins: Pins,
    source: SourceEdit,
    packages: Vec<Package>,
    changes: Vec<PinDiff>,
    path_dependency_line: Option<String>,
}

impl ResolvedAddition {
    /// The search done: every pin of the tree, and the entry that holds the package.
    fn from_resolution(resolved: Resolved<AddInputs>) -> Result<Self, error::Error> {
        let (inputs, resolution) = resolved.into_parts();
        let pins = Pins::from(&resolution);
        let stored = inputs.doc.pins();
        let changes: Vec<PinDiff> = stored
            .diff(&pins)
            .map(|change| inputs.tarball_change_policy.allow(change))
            .collect::<Result<_, _>>()?;
        let (source, path_dependency_line) = entry_source(&inputs.entry, &resolution)?;
        let packages = packages(&pins, inputs.config.registries());
        Ok(Self { inputs, pins, source, packages, changes, path_dependency_line })
    }
}

/// How the entry is written, and what to say of a library folder.
fn entry_source(
    entry: &NewDependency,
    resolution: &resolve::Resolution,
) -> Result<(SourceEdit, Option<String>), error::Error> {
    match entry {
        NewDependency::Registry { source: Some(source), .. } => Ok((source.clone(), None)),
        NewDependency::Registry { name, source: None } => Ok((caret(name, resolution)?, None)),
        NewDependency::Path { name, dir } => {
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

impl Packages for ResolvedAddition {
    fn packages(&self) -> Vec<Package> {
        self.packages.clone()
    }

    fn tarball_change_policy(&self) -> TarballChangePolicy {
        self.inputs.tarball_change_policy
    }
}

/// The config text to write, and what `.npmrc` needs.
#[derive(Debug)]
#[must_use = "a value does nothing until the plan goes on from it"]
struct PendingRegistryEdit {
    route: RegistryRoute,
    npmrc: PathBuf,
    report: AddReport,
}

fn requested_generation(
    mode: GenerationMode,
    has_output: bool,
    library: DependencyKind,
) -> DependencyKind {
    match (mode, has_output) {
        (GenerationMode::BuildScript, false) => DependencyKind::BuildScript,
        (GenerationMode::CommittedModule, _) | (GenerationMode::BuildScript, true) => library,
    }
}

impl PendingRegistryEdit {
    /// The packages are in the cache: what the added one is decides how its entry is written.
    fn from_packages(fetched: Fetched<ResolvedAddition>) -> Result<Self, error::Error> {
        let progress = fetch_progress(&fetched, &fetched.value().pins);
        let (kind, package) = package_kind(&fetched.value().inputs.entry, fetched.outcomes());
        let ResolvedAddition { inputs, pins, source, changes, path_dependency_line, .. } =
            fetched.into_value();
        let AddInputs {
            path,
            doc,
            config,
            entry,
            route,
            backend,
            output,
            vendor,
            instructions,
            ..
        } = inputs;
        let name = entry.key();
        let requested = requested_generation(
            instructions.generation,
            doc.output_of(name.as_str()).is_some(),
            DependencyKind::Library { backend, output },
        );
        let kind =
            entry_kind(kind, package.as_ref(), doc.output_of(name.as_str()).is_some(), requested)?;
        let script = matches!(kind, DependencyKind::Script).then(|| format!("{name} has no customElements: pinned for vendoring, no Rust generated; run `sofi vendor <dir>` to copy it"));
        let mut instructions = instructions;
        let cargo = instructions.cargo.take();
        let build_backend =
            matches!(kind, DependencyKind::BuildScript).then_some(backend).flatten();
        let (hints, build_script) = instructions.for_kind(&kind);
        let doc = doc
            .with_dependency(&DependencyEdit { name, source, kind })
            .map_err(config_file_error)?
            .with_pins(&pins);
        let doc = match vendor {
            Some(dir) => doc.with_vendor_dir(&dir).map_err(config_file_error)?,
            None => doc,
        };
        let doc = match build_backend {
            Some(b) => doc.with_build_backend(b).map_err(config_file_error)?,
            None => doc,
        };
        let (config_edit, cargo) = super::scaffold::edits((path, doc.text()), cargo)?;
        Ok(Self {
            route,
            npmrc: config.dir().join(".npmrc"),
            report: AddReport {
                config: config_edit,
                cargo,
                npmrc: None,
                build_script: build_script.map(|(script_path, bytes)| (script_path, (bytes, None))),
                progress,
                changes,
                notes: path_dependency_line.into_iter().chain(script).chain(hints).collect(),
            },
        })
    }

    /// The config, and `.npmrc` with the scope's line at its end, unless it has the line.
    fn with_registry_edit(read: Read<Self>) -> Result<AddReport, error::Error> {
        let (edit, files) = read.into_parts();
        let npmrc = files
            .into_iter()
            .next()
            .zip(registry_route_line(edit.route))
            .map(|(file, line)| append_route_if_missing(file, &line))
            .transpose()?
            .flatten();
        Ok(AddReport { npmrc, ..edit.report })
    }
}

/// The files and messages to report after adding a package.
#[derive(Debug)]
struct AddReport {
    config: (PathBuf, String),
    cargo: Option<(PathBuf, String)>,
    npmrc: Option<FileWrite>,
    build_script: Option<FileWrite>,
    progress: Vec<String>,
    changes: Vec<PinDiff>,
    notes: Vec<String>,
}

fn add_manifest_edit(edits: FileChanges, (path, text): (PathBuf, String)) -> FileChanges {
    edits.with_project_edit(path, text.into_bytes(), Expected::OriginalRead)
}

fn with_optional_guarded_write(
    effects: FileChanges,
    file: Option<FileWrite>,
    expected: Expected,
) -> FileChanges {
    let Some((path, (bytes, _))) = file else {
        return effects;
    };
    effects.with_write(path, bytes, WritePolicy::guarded_project(expected, 1))
}

impl IntoReport for AddReport {
    fn report(self, format: Format) -> Report {
        let Self { config: (path, text), cargo, npmrc, build_script, progress, changes, notes } =
            self;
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
        let effects =
            FileChanges::new().with_project_edit(path, text.into_bytes(), Expected::OriginalRead);
        let effects = cargo.into_iter().fold(effects, add_manifest_edit);
        let effects = with_optional_guarded_write(effects, npmrc, Expected::OriginalRead);
        let effects = with_optional_guarded_write(effects, build_script, Expected::Missing);
        Report { effects, lines, stderr, ..Report::default() }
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
pub(super) fn fetch_progress<T>(fetched: &Fetched<T>, pins: &Pins) -> Vec<String> {
    let total = fetched.outcomes().len();
    let downloaded: Vec<&PackageName> = fetched
        .outcomes()
        .iter()
        .filter(|(_, package)| package.status == FetchStatus::Downloaded)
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
fn package_kind(
    entry: &NewDependency,
    outcomes: &[(PackageName, FetchOutcome)],
) -> (PackageKind, Option<PackageName>) {
    match entry {
        NewDependency::Registry { name, .. } => {
            let found = outcomes
                .iter()
                .find_map(|(package, contents)| (package == name).then_some(contents.kind));
            (found.unwrap_or(PackageKind::Library), Some(name.clone()))
        }
        NewDependency::Path { .. } => (PackageKind::Library, None),
    }
}

/// The `.npmrc` line that sends the scope to its registry.
fn registry_route_line(route: RegistryRoute) -> Option<String> {
    match route {
        RegistryRoute::Keep => None,
        RegistryRoute::Set { scope, registry } => {
            Some(format!("{scope}:registry={}", registry.as_str()))
        }
    }
}

/// How the entry is written once the package is known to be a library or a
/// script, which `--backend` and `--output` (`requested`) cannot ask code of.
fn entry_kind(
    found: PackageKind,
    package: Option<&PackageName>,
    has_output: bool,
    requested: DependencyKind,
) -> Result<DependencyKind, Error> {
    match (found, package, has_output, &requested) {
        (PackageKind::Library, ..) => Ok(requested),
        (PackageKind::Script, Some(name), true, _) => {
            Err(Error::ScriptWithOutput { name: name.clone() })
        }
        (
            PackageKind::Script,
            Some(_),
            false,
            DependencyKind::Library { backend: None, output: None },
        )
        | (PackageKind::Script, None, ..) => Ok(DependencyKind::Script),
        (PackageKind::Script, Some(name), false, _) => {
            Err(Error::ScriptWithCode { name: name.clone() })
        }
    }
}

/// `.npmrc` is read only when `--registry` adds a line to it.
impl Paths for PendingRegistryEdit {
    fn paths(&self) -> Vec<PathBuf> {
        match self.route {
            RegistryRoute::Keep => Vec::new(),
            RegistryRoute::Set { .. } => vec![self.npmrc.clone()],
        }
    }
}

/// A file to write: its path, its whole content, and its mode.
type FileWrite = (PathBuf, (Vec<u8>, Option<u32>));

/// `file` with `line` at its end, unless it has the line already.
fn append_route_if_missing(file: File, line: &str) -> Result<Option<FileWrite>, file::Error> {
    let (path, bytes) = file.into_bytes_or_empty();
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
        cli::{pending_requests, round_error, round_report, run, sofi_toml_only},
        event::Verbosity,
        exchange::{Registry, Request, Requests, Responses},
        range::Version,
        secret::Text,
    };

    type Fallible = Result<(), Box<dyn core::error::Error>>;

    use core::str::from_utf8;

    fn report_snapshot(report: &Report) -> String {
        use crate::report::FileOp;
        let files = report
            .effects
            .ops()
            .iter()
            .filter_map(|(path, op)| match op {
                FileOp::Write { bytes, policy } => Some(format!(
                    "{path:?} {:?}\n{}",
                    policy.mode(),
                    from_utf8(bytes).unwrap_or_default()
                )),
                FileOp::Copy { .. } | FileOp::Remove { .. } => None,
            })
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
            vendor: None,
            instructions: InitInstructions::default(),
        })
    }

    /// The answers of an empty project whose registry has `lit` 3.0.0, which
    /// the cache unpacked as `kind`.
    fn responses(kind: PackageKind) -> Result<Responses, Box<dyn core::error::Error>> {
        let registry = Registry::new(RegistryUrl::npmjs(), crate::npmrc::Tokens::default());
        let name = "lit".parse::<PackageName>()?;
        let package = Package {
            id: PackageId { name: name.clone(), version: Version::parse("3.0.0")? },
            registry: registry.clone(),
            integrity: "sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==".parse()?,
        };
        let outcome = FetchOutcome { status: FetchStatus::Downloaded, kind };
        Ok(Responses {
            read: sofi_toml_only([(
                "sofi.toml".into(),
                Ok(File::Missing { path: "sofi.toml".into() }),
            )]),
            npmrc: [("".into(), Ok(Text::new(String::new())))].into_iter().collect(),
            packument: [((name, registry), Ok(LIT.to_owned()))].into_iter().collect(),
            fetch: [((package, TarballChangePolicy::Refuse), Ok(outcome))].into_iter().collect(),
            ..Responses::default()
        })
    }

    #[rstest]
    #[case::home("~/ui-kit")]
    #[case::workspace("packages/@acme/ui-kit")]
    #[case::at_in_folder("packages/ui@next")]
    fn local_spec_keeps_the_whole_path(#[case] path: &str) -> Fallible {
        assert_eq!(parse_spec(path)?, Spec::Path(path.to_owned()));
        Ok(())
    }

    #[test]
    fn a_scoped_package_can_still_request_a_range() -> Fallible {
        assert_eq!(
            parse_spec("@acme/ui@^3")?,
            Spec::Registry("@acme/ui".parse()?, Some("^3".parse()?))
        );
        Ok(())
    }

    #[test]
    fn a_plan_asks_for_the_config_file_first() -> Fallible {
        let round = run(add("lit@^3", None)?, &Responses::default(), Verbosity::Normal);
        assert_eq!(
            pending_requests(round),
            Some((
                Requests::from([
                    Request::Read("Cargo.toml".into()),
                    Request::Read("sofi.toml".into()),
                    Request::Npmrc("".into()),
                ]),
                0
            ))
        );
        Ok(())
    }

    #[rstest]
    #[case::a_package_into_a_missing_file_is_pinned_and_written(
        PackageKind::Library,
        "a_package_into_a_missing_file_is_pinned_and_written"
    )]
    #[case::a_script_is_written_as_a_bare_range(
        PackageKind::Script,
        "a_script_is_written_as_a_bare_range"
    )]
    fn an_added_package_is_pinned_and_written(
        #[case] kind: PackageKind,
        #[case] name: &str,
    ) -> Fallible {
        let round = run(add("lit@^3", None)?, &responses(kind)?, Verbosity::Normal);

        let report = round_report(round).ok_or("not done")?;

        insta::assert_snapshot!(name, report_snapshot(&report));
        Ok(())
    }

    #[test]
    fn json_output_separates_pin_changes_from_progress() {
        let command = Add { format: Format::Json, ..add("lit@^3", None).unwrap() };
        let round = run(command, &responses(PackageKind::Script).unwrap(), Verbosity::Normal);
        let report = round_report(round).unwrap();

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
        let round = run(
            add("lit@^3", Some("src/lit.rs"))?,
            &responses(PackageKind::Script)?,
            Verbosity::Normal,
        );

        let error = round_error(round).ok_or("did not fail")?;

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
        let unscoped = RegistryRoute::new(&"lit".parse::<PackageName>()?, Some(url));
        assert_eq!(unscoped, Err(Error::NoScope { name: "lit".parse::<PackageName>()? }));
        assert_eq!(
            unscoped.err().map(|error| error.to_string()).as_deref(),
            Some("--registry routes a scope, and lit has none")
        );
        Ok(())
    }
}

//! `sofi add`: targeted configuration edits for registry packages and local libraries.

use std::path::{Path, PathBuf};

use sofi_types::{
    codegen::Backend,
    package_json::{NotPackageJson, PackageJson},
    package_name::PackageName,
    pin::{PinDiff, Pins},
    range::{ParseError, Range},
    registry_url::RegistryUrl,
};

use crate::{
    command::{
        Command, Lockfile, PathLibraries, ProjectRoots, ResolutionPolicy, download_progress,
        init::{BuildScriptAction, build_script_hints, import_map_instruction},
        prune::pin_change_json,
        resolve_project,
        scaffold::{build_features, edits},
    },
    config::{self, Config, ConfigDocument, DependencyEdit, DependencyKind, Source, SourceEdit},
    error,
    fetch::{FetchOutcome, Package, PackageKind, Packages, TarballChangePolicy, pinned_packages},
    file::{self, File, Paths},
    plan::{
        Plan, Project,
        answer::{Fetched, Read, Resolved},
    },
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
    pub(in crate::command) fn package_json(&self, config_dir: &Path) -> Option<PathBuf> {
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
fn parse_spec(text: &str) -> Result<Spec, ParseError> {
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

impl core::str::FromStr for Spec {
    type Err = ParseError;
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        parse_spec(text)
    }
}

/// Adds a library from an npm registry or a folder.
#[derive(Debug, Clone)]
pub struct Add {
    /// `name` or `name@range` (`@scope/name@range` for a scoped package), or a library folder (starting with `.`, `/` or `~`, or an existing one beside the config file). No range keeps the entry's range, else `^` and the version picked is written
    pub spec: Spec,
    /// What the generated code plugs into [default: the entry's, else html]
    pub backend: Option<Backend>,
    /// Where the generated code is written.
    pub output: Option<PathBuf>,
    /// Registry of a scoped package, for example `https://npm.acme.dev/`; appends `@scope:registry=URL` to the .npmrc next to the config file, never a token
    pub registry: Option<RegistryUrl>,
    /// The config file to write; created when missing
    pub config: PathBuf,
    /// How changed pins are printed: `text`, or `json` for one object per line
    pub format: Format,
    /// Pin the new integrity of a version whose tarball the registry changed, instead of stopping
    pub accept_tarball_change: bool,
    /// The cache to fill; for tests.
    pub cache: Option<PathBuf>,
    /// Optional `[vendor]` directory to write into `sofi.toml` (set by `sofi init --vendor`).
    pub(in crate::command) vendor: Option<PathBuf>,
    /// What the command that runs this one says and writes once it is done.
    pub(in crate::command) instructions: InitInstructions,
}

/// Only `init --build-rs` can edit a Cargo manifest or create a build script.
#[derive(Debug, Clone, Default)]
pub(in crate::command) enum InitInstructions {
    #[default]
    Add,
    CommittedModule {
        generate: Option<PathBuf>,
        next: &'static str,
    },
    BuildScript {
        version: &'static str,
        build_rs: BuildScriptAction,
        cargo: Option<(PathBuf, String)>,
    },
}

impl Add {
    /// Creates a library addition with the standard project settings.
    ///
    /// # Examples
    /// ```
    /// # use sofi_core::{cli::Add, range::ParseError};
    /// # fn main() -> Result<(), ParseError> {
    /// let add = Add::new("@acme/ui@^1".parse()?);
    /// assert_eq!(add.config, std::path::Path::new("sofi.toml"));
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn new(spec: Spec) -> Self {
        Self {
            spec,
            backend: None,
            output: None,
            registry: None,
            config: "sofi.toml".into(),
            format: Format::Text,
            accept_tarball_change: false,
            cache: None,
            vendor: None,
            instructions: InitInstructions::Add,
        }
    }
}

impl Command for Add {
    fn plan(self, project: Project<'_>) -> Plan<'_, Report> {
        resolve_project(project, self, Addition::from_config)
            .try_map(ResolvedAddition::try_from) // pure:   the search -> the pins and the entry
            .fetch() //                                    effect: tarballs into the cache
            .try_map(pending_route) //                     pure:   what the cache says -> the config text
            .read() //                                     effect: .npmrc, when --registry adds a line
            .try_map(PendingRoute::apply_route) //         pure:   Read<PendingRoute> -> AdditionReport
            .report() //                                   pure:   AdditionReport -> Report
    }

    fn format(&self) -> Format {
        self.format
    }
}

/// Why the library cannot be added.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    /// `--registry` with a folder.
    #[error("--registry routes a registry package, not the path {dir}")]
    RegistryWithPath {
        /// The folder.
        dir: String,
    },
    /// `--registry` with a package that has no scope to registry.
    #[error("--registry routes a scope, and {name} has none")]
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
    ScriptWithCode {
        /// The package.
        name: PackageName,
    },
    /// A script whose entry keeps the `output` of the library it was.
    #[error("{name} has no customElements so there is no Rust to generate")]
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

impl crate::diagnostics::Diagnostic for Error {
    fn details(&self) -> crate::diagnostics::Details<'_> {
        use crate::diagnostics::Details;
        match self {
            Self::RegistryWithPath { .. } => Details::registered("SOFI0900"),
            Self::NoScope { .. } => Details::registered("SOFI0901"),
            Self::NotJson { .. } => Details::coded("SOFI0526"),
            Self::NoName { .. } => Details::coded("SOFI0902"),
            Self::NoCustomElements { .. } => Details::coded("SOFI0528"),
            Self::ScriptWithCode { .. } => Details::registered("SOFI0903"),
            Self::ScriptWithOutput { .. } => Details::registered("SOFI0904"),
            Self::Unpicked { .. } => Details::coded("SOFI0905"),
        }
    }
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
    /// Only a registry package may change a scope route.
    Registry { name: PackageName, range: RegistryRange, route: RegistryRoute },
    /// A library folder named by its package.json.
    Path { name: PackageName, dir: String },
}

/// A registry request cannot replace its own source with a path.
#[derive(Debug)]
enum RegistryRange {
    Keep,
    Explicit(Range),
    CaretFromResolution,
}

impl NewDependency {
    /// The key of the `[dependencies]` entry.
    fn name(&self) -> &PackageName {
        match self {
            Self::Registry { name, .. } | Self::Path { name, .. } => name,
        }
    }

    fn route(&self, doc: &ConfigDocument, config: Config) -> Result<Config, config::Error> {
        let (name, route) = match self {
            Self::Registry { name, route, .. } => (name, route),
            Self::Path { .. } => return Ok(config),
        };
        let routed = match doc.dependency_registry(name)? {
            Some(url) => config.with_toml_route(name, url)?,
            None => config,
        };
        route.apply_to(routed)
    }
}

/// What the spec turned into, before the config file is looked at again.
#[derive(Debug)]
struct AddTarget {
    entry: NewDependency,
    /// What the search starts from for it: the requirement of a package, the dependencies of a library.
    roots: Requirements,
}

/// The target of `spec`; `library` is the package.json read beside the
/// config file, when the spec may be a folder.
fn select_target(
    spec: Spec,
    registry: Option<RegistryUrl>,
    library: Option<File>,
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
fn path_target(dir: String, file: Option<File>) -> Result<AddTarget, error::Error> {
    let missing = || File::Missing { path: Path::new(&dir).join("package.json") };
    let (path, text) = file.unwrap_or_else(missing).into_text()?;
    let package = package_json(&path, &text)?;
    let name = manifest_library_name(&path, &package)?.clone();
    let roots = package_requirements(&dir, &package)?;
    Ok(AddTarget { entry: NewDependency::Path { name, dir }, roots })
}

/// The registry package `name` in `range`, or the range its entry has.
fn registry_target(
    name: PackageName,
    range: Option<Range>,
    registry: Option<RegistryUrl>,
    doc: &ConfigDocument,
) -> Result<AddTarget, error::Error> {
    let route = RegistryRoute::new(&name, registry)?;
    let (requested_range, range) = match range {
        Some(given) => (given.clone(), RegistryRange::Explicit(given)),
        None => match doc.dependency_range(&name) {
            Some(configured) => (configured, RegistryRange::Keep),
            None => (any_range(&name)?, RegistryRange::CaretFromResolution),
        },
    };
    let roots =
        vec![(name.clone(), Requirement { range: requested_range, by: Requester::Project })];
    Ok(AddTarget { entry: NewDependency::Registry { name, range, route }, roots })
}

/// The range that allows any version, asked of the root for `name`.
fn any_range(name: &PackageName) -> Result<Range, resolve::Error> {
    "*".parse::<Range>().map_err(|source| resolve::Error::Dependency {
        by: Requester::Project,
        dependency: name.to_string(),
        source,
    })
}

/// The package.json `text` of `path` as a library's.
pub(in crate::command) fn package_json(path: &Path, text: &str) -> Result<PackageJson, Error> {
    text.parse().map_err(|NotPackageJson { source }| Error::NotJson {
        path: path.to_owned(),
        line: source.line(),
        column: source.column(),
    })
}

/// The `name` of a typed library, which must have `customElements` too.
pub(in crate::command) fn manifest_library_name<'a>(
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
fn package_requirements(dir: &str, package: &PackageJson) -> Result<Requirements, resolve::Error> {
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
pub(in crate::command) fn library_roots(
    dir: &str,
    file: File,
) -> Result<Requirements, error::Error> {
    let (path, text) = file.into_text()?;
    let package = package_json(&path, &text)?;
    Ok(package_requirements(dir, &package)?)
}

/// Keep the implicit choice separate until the package is known to be a library.
#[derive(Debug)]
enum BackendChoice {
    Explicit(Backend),
    NewConfig,
    Inherit,
}

impl BackendChoice {
    fn for_package(self, kind: PackageKind) -> Option<Backend> {
        match self {
            Self::Explicit(backend) => Some(backend),
            Self::NewConfig => (kind == PackageKind::Library).then_some(Backend::Maud),
            Self::Inherit => None,
        }
    }
}

/// What is added to which config file, and what the search starts from.
#[derive(Debug)]
#[must_use = "a value does nothing until the plan goes on from it"]
struct Addition {
    doc: ConfigDocument,
    lockfile: Option<Lockfile>,
    target: AddTarget,
    backend: BackendChoice,
    output: Option<PathBuf>,
    tarball_change_policy: TarballChangePolicy,
    vendor: Option<PathBuf>,
    instructions: InitInstructions,
}

impl Addition {
    /// The config file and the folder read: what the spec is.
    fn from_config(read: Read<Add>) -> Result<ProjectRoots<Self, PathLibraries>, error::Error> {
        let (add, config_file, external_lock, files, registries) =
            read.into_config_and_lock_parts();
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
        let file = config_file.ok_or(file::Error::Missing { path: config })?;
        let missing = matches!(file, File::Missing { .. });
        let (path, text) = file.into_text_or_empty()?;
        let doc = ConfigDocument::parse(&path, &text)?;
        let lockfile = Lockfile::read(external_lock)?;
        let initializing =
            !matches!(instructions, InitInstructions::Add) && (missing || !doc.has_settings());
        let backend = match backend {
            Some(backend) => BackendChoice::Explicit(backend),
            None if initializing => BackendChoice::NewConfig,
            None => BackendChoice::Inherit,
        };
        let target = select_target(spec, registry, files.into_iter().next(), &doc)?;
        // The entry that is added is replaced whatever is wrong with it.
        let key = target.entry.name();
        let (libraries, remaining) = PathLibraries::for_resolution(
            &doc,
            registries,
            Some(key.as_str()),
            lockfile.as_ref().map(|lock| &lock.pins),
        )?;
        let routed_config = target.entry.route(&doc, remaining)?;
        let inputs = Self {
            doc,
            lockfile,
            target,
            backend,
            output,
            tarball_change_policy: TarballChangePolicy::from(accept_tarball_change),
            vendor,
            instructions,
        };
        Ok(ProjectRoots::new(routed_config, libraries, inputs))
    }
}

impl ResolutionPolicy for Addition {
    fn additional_requirements(&self) -> &[(PackageName, Requirement)] {
        &self.target.roots
    }

    fn preferred_versions(&self, config: &Config) -> PreferredVersions {
        // Only an explicit range releases the existing pin.
        let update = match &self.target.entry {
            NewDependency::Registry { name, range: RegistryRange::Explicit(_), .. } => Some(name),
            NewDependency::Registry {
                range: RegistryRange::Keep | RegistryRange::CaretFromResolution,
                ..
            }
            | NewDependency::Path { .. } => None,
        };
        config
            .preferred_versions()
            .iter()
            .filter(|(name, _)| Some(*name) != update)
            .map(|(name, version)| (name.clone(), version.clone()))
            .collect()
    }
}

/// The new pins and the entry to write, with what is to be said of them.
#[derive(Debug)]
#[must_use = "a value does nothing until the plan goes on from it"]
struct ResolvedAddition {
    inputs: Addition,
    npmrc: PathBuf,
    pins: Pins,
    source: SourceEdit,
    packages: Vec<Package>,
    changes: Vec<PinDiff>,
}

impl TryFrom<Resolved<ProjectRoots<Addition>>> for ResolvedAddition {
    type Error = error::Error;

    /// The search done: every pin of the tree, and the entry that holds the package.
    fn try_from(resolved: Resolved<ProjectRoots<Addition>>) -> Result<Self, Self::Error> {
        let (ProjectRoots { config, policy: inputs, .. }, resolution) = resolved.into_parts();
        let pins = Pins::from(&resolution);
        let stored_pins = inputs
            .lockfile
            .as_ref()
            .map(|lock| &lock.pins)
            .unwrap_or_else(|| inputs.doc.stored_pins());
        let changes = inputs.tarball_change_policy.checked_changes(stored_pins, &pins)?;
        let source = entry_source(&inputs.target.entry, &resolution)?;
        let packages = pinned_packages(&pins, config.registries());
        Ok(Self { inputs, npmrc: config.dir().join(".npmrc"), pins, source, packages, changes })
    }
}

/// Resolve an unspecified range before fetching the release.
fn entry_source(
    entry: &NewDependency,
    resolution: &resolve::Resolution,
) -> Result<SourceEdit, error::Error> {
    match entry {
        NewDependency::Registry { range: RegistryRange::Keep, .. } => Ok(SourceEdit::Keep),
        NewDependency::Registry { range: RegistryRange::Explicit(range), .. } => {
            Ok(SourceEdit::Set(Source::Registry(range.clone())))
        }
        NewDependency::Registry { name, range: RegistryRange::CaretFromResolution, .. } => {
            caret_source(name, resolution)
        }
        NewDependency::Path { dir, .. } => Ok(SourceEdit::Set(Source::Path(dir.clone()))),
    }
}

/// `^` and the version picked for `name`.
fn caret_source(
    name: &PackageName,
    resolution: &resolve::Resolution,
) -> Result<SourceEdit, error::Error> {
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
struct PendingRoute {
    route: RegistryRoute,
    npmrc: PathBuf,
    report: AdditionReport,
}

fn committed_backend(doc: &ConfigDocument, name: &PackageName) -> Result<Backend, error::Error> {
    let entries = doc.entries_for_resolution(None)?.1;
    match entries.dependencies.get(name) {
        Some(config::Dependency::WithOutput(library)) => Ok(library.settings.backend),
        Some(config::Dependency::WithoutOutput(..)) | None => Ok(Backend::default()),
    }
}

/// The packages are in the cache: what the added one is decides how its entry is written.
fn pending_route(fetched: Fetched<ResolvedAddition>) -> Result<PendingRoute, error::Error> {
    let progress = download_progress(&fetched, &fetched.value().pins);
    let kind = package_kind(&fetched.value().inputs.target.entry, fetched.outcomes());
    let ResolvedAddition { inputs, npmrc, pins, source, changes, .. } = fetched.into_value();
    let Addition { doc, lockfile, target, backend, output, vendor, instructions, .. } = inputs;
    let (name, route, path_dependency_line) = match target.entry {
        NewDependency::Registry { name, route, .. } => (name, route, None),
        NewDependency::Path { name, dir } => {
            let line = format!("+ {name} (path {dir})");
            (name, RegistryRoute::Keep, Some(line))
        }
    };
    let backend = backend.for_package(kind);
    let output_target = match doc.output_of(name.as_str()) {
        Some(_) => OutputTarget::Configured,
        None => OutputTarget::Absent,
    };
    let requested = if matches!(instructions, InitInstructions::BuildScript { .. })
        && output_target == OutputTarget::Absent
    {
        DependencyKind::BuildScript
    } else {
        DependencyKind::Library { backend, output }
    };
    let kind = entry_kind(kind, &name, output_target, requested)?;
    let script = matches!(kind, DependencyKind::Script).then(|| format!("{name} has no customElements: pinned for vendoring, no Rust generated; run `sofi vendor <dir>` to copy it"));
    let build_backend = matches!(kind, DependencyKind::BuildScript).then_some(backend).flatten();
    let edit = DependencyEdit { name, source, kind };
    let doc = doc.with_dependency(&edit)?;
    let (doc, lockfile) = match lockfile {
        Some(lock) => (doc, lock.edit(&pins)?),
        None => (doc.with_pins(&pins), None),
    };
    let doc = match vendor {
        Some(dir) => doc.with_vendor_dir(&dir)?,
        None => doc,
    };
    let doc = match build_backend {
        Some(b) => doc.with_build_backend(b)?,
        None => doc,
    };
    let (config_edit, cargo, hints, build_script) = match instructions {
        InitInstructions::Add => (doc.into_edit(), None, Vec::new(), None),
        InitInstructions::CommittedModule { generate, next } => {
            let selected = committed_backend(&doc, &edit.name)?;
            let library = !matches!(edit.kind, DependencyKind::Script);
            let hints = generate
                .filter(|_| library)
                .map(|fallback| doc.output_of(&edit.name).map(PathBuf::from).unwrap_or(fallback))
                .map(|path| format!("Run `sofi gen` to write {}.", path.display()))
                .into_iter()
                .chain(library.then(|| import_map_instruction(selected)))
                .chain([next.to_owned()])
                .collect();
            (doc.into_edit(), None, hints, None)
        }
        InitInstructions::BuildScript { version, build_rs, cargo } => {
            let suggestion = cargo.is_none().then_some(version);
            let entries = doc.entries_for_resolution(None)?.1;
            let (config, cargo) = edits(doc.into_edit(), cargo, build_features(&entries), version)?;
            let (hints, build_script) =
                build_script_hints(build_rs, &edit.name, &entries, suggestion);
            (config, cargo, hints, build_script)
        }
    };
    Ok(PendingRoute {
        route,
        npmrc,
        report: AdditionReport {
            config: config_edit,
            lockfile,
            cargo,
            npmrc: None,
            build_script,
            progress,
            changes,
            notes: path_dependency_line.into_iter().chain(script).chain(hints).collect(),
        },
    })
}

impl PendingRoute {
    /// The config, and `.npmrc` with the scope's line at its end, unless it has the line.
    fn apply_route(read: Read<Self>) -> Result<AdditionReport, error::Error> {
        let (edit, files) = read.into_parts();
        let npmrc = files
            .into_iter()
            .next()
            .zip(registry_route_line(edit.route))
            .map(|(file, line)| append_route_if_missing(file, &line))
            .transpose()?
            .flatten();
        Ok(AdditionReport { npmrc, ..edit.report })
    }
}

/// The files and messages to report after adding a package.
#[derive(Debug)]
struct AdditionReport {
    config: (PathBuf, String),
    lockfile: Option<(PathBuf, String)>,
    cargo: Option<(PathBuf, String)>,
    npmrc: Option<ProjectWrite>,
    build_script: Option<ProjectWrite>,
    progress: Vec<String>,
    changes: Vec<PinDiff>,
    notes: Vec<String>,
}

fn edit_manifest(edits: FileChanges, (path, text): (PathBuf, String)) -> FileChanges {
    edits.with_project_edit(path, text.into_bytes(), Expected::OriginalRead)
}

fn with_optional_guarded_write(
    changes: FileChanges,
    file: Option<ProjectWrite>,
    expected: Expected,
) -> FileChanges {
    let Some((path, bytes)) = file else {
        return changes;
    };
    changes.with_write(path, bytes, WritePolicy::guarded_project(expected, 1))
}

impl IntoReport for AdditionReport {
    fn report(self, format: Format) -> Report {
        let Self {
            config: (path, text),
            lockfile,
            cargo,
            npmrc,
            build_script,
            progress,
            changes: pin_changes,
            notes,
        } = self;
        let (lines, stderr) = match format {
            Format::Text => (
                progress
                    .into_iter()
                    .chain(
                        pin_changes
                            .iter()
                            .filter(|change| !change.is_removed())
                            .map(ToString::to_string),
                    )
                    .chain(notes)
                    .collect(),
                Vec::new(),
            ),
            Format::Json => (
                pin_changes.iter().map(pin_change_json).collect(),
                progress.into_iter().chain(notes).collect(),
            ),
        };
        let changes =
            FileChanges::new().with_project_edit(path, text.into_bytes(), Expected::OriginalRead);
        let changes = lockfile.into_iter().fold(changes, edit_manifest);
        let changes = cargo.into_iter().fold(changes, edit_manifest);
        let changes = with_optional_guarded_write(changes, npmrc, Expected::OriginalRead);
        let changes = with_optional_guarded_write(changes, build_script, Expected::Missing);
        Report { changes, lines, stderr, ..Report::default() }
    }
}

/// What the cache made of the added package; a folder is not installed, and
/// is a library by what it is.
fn package_kind(entry: &NewDependency, outcomes: &[(PackageName, FetchOutcome)]) -> PackageKind {
    match entry {
        NewDependency::Registry { name, .. } => {
            let found = outcomes
                .iter()
                .find_map(|(package, contents)| (package == name).then_some(contents.kind));
            found.unwrap_or(PackageKind::Library)
        }
        NewDependency::Path { .. } => PackageKind::Library,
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum OutputTarget {
    Configured,
    Absent,
}

/// How the entry is written once the package is known to be a library or a
/// script, which `--backend` and `--output` (`requested`) cannot ask code of.
fn entry_kind(
    found: PackageKind,
    name: &PackageName,
    output_target: OutputTarget,
    requested: DependencyKind,
) -> Result<DependencyKind, Error> {
    match (found, output_target, requested) {
        (PackageKind::Library, OutputTarget::Configured | OutputTarget::Absent, kind) => Ok(kind),
        (
            PackageKind::Script,
            OutputTarget::Configured,
            DependencyKind::Library { .. } | DependencyKind::BuildScript | DependencyKind::Script,
        ) => Err(Error::ScriptWithOutput { name: name.clone() }),
        (
            PackageKind::Script,
            OutputTarget::Absent,
            DependencyKind::Library { backend: None, output: None },
        ) => Ok(DependencyKind::Script),
        (
            PackageKind::Script,
            OutputTarget::Absent,
            DependencyKind::Library { .. } | DependencyKind::BuildScript | DependencyKind::Script,
        ) => Err(Error::ScriptWithCode { name: name.clone() }),
    }
}

/// `.npmrc` is read only when `--registry` adds a line to it.
impl Paths for PendingRoute {
    fn paths(&self) -> Vec<PathBuf> {
        match self.route {
            RegistryRoute::Keep => Vec::new(),
            RegistryRoute::Set { .. } => vec![self.npmrc.clone()],
        }
    }
}

/// Replacement contents of a guarded project file.
type ProjectWrite = (PathBuf, Vec<u8>);

/// `file` with `line` at its end, unless it has the line already.
fn append_route_if_missing(file: File, line: &str) -> Result<Option<ProjectWrite>, file::Error> {
    let (path, text) = file.into_text_or_empty()?;
    let separator = if text.is_empty() || text.ends_with('\n') { "" } else { "\n" };
    let present = text.lines().any(|existing| existing.trim() == line);
    Ok((!present).then(|| (path, format!("{text}{separator}{line}\n").into_bytes())))
}

#[cfg(test)]
mod tests {
    use core::str::from_utf8;
    use std::path::{Path, PathBuf};

    use rstest::rstest;
    use sofi_types::{
        package_name::{PackageId, PackageName},
        range::{ParseError, Version},
        registry_url::RegistryUrl,
    };

    use crate::{
        TestResult,
        cli::{pending_requests, round_error, round_report, run, sofi_toml_only},
        command::add::{Add, Error, RegistryRoute, Spec},
        event::Verbosity,
        exchange::{Request, Requests, Responses},
        fetch::{FetchOutcome, FetchStatus, Package, PackageKind, TarballChangePolicy},
        file::File,
        npmrc::{Registry, Tokens},
        report::{FileOp, Format, Report},
        secret::Text,
    };

    fn report_snapshot(report: &Report) -> String {
        let files = report
            .changes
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
        Ok(Add { output: output.map(PathBuf::from), ..Add::new(spec.parse()?) })
    }

    /// The answers of an empty project whose registry has `lit` 3.0.0, which
    /// the cache unpacked as `kind`.
    fn responses(kind: PackageKind) -> TestResult<Responses> {
        let registry = Registry::new(RegistryUrl::npmjs(), Tokens::default());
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
            packument: [((name, registry), Ok(LIT.into()))].into_iter().collect(),
            fetch: [((package, TarballChangePolicy::Refuse), Ok(outcome))].into_iter().collect(),
            ..Responses::default()
        })
    }

    #[rstest]
    #[case::home("~/ui-kit")]
    #[case::workspace("packages/@acme/ui-kit")]
    #[case::at_in_folder("packages/ui@next")]
    fn local_spec_keeps_the_whole_path(#[case] path: &str) -> TestResult {
        assert_eq!(path.parse::<Spec>()?, Spec::Path(path.to_owned()));
        Ok(())
    }

    #[test]
    fn a_scoped_package_can_still_request_a_range() -> TestResult {
        assert_eq!(
            "@acme/ui@^3".parse::<Spec>()?,
            Spec::Registry("@acme/ui".parse()?, Some("^3".parse()?))
        );
        Ok(())
    }

    #[test]
    fn a_plan_asks_for_the_config_file_first() -> TestResult {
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
    ) -> TestResult {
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
    fn a_script_cannot_silently_replace_a_library_with_stored_output() {
        let config = "[dependencies]\nlit = { version = '^3', output = 'lit.rs' }\n";
        let path = PathBuf::from("sofi.toml");
        let file =
            File::Found { path: path.clone(), bytes: config.as_bytes().to_vec(), mode: None };
        let answers = Responses {
            read: sofi_toml_only([(path, Ok(file))]),
            ..responses(PackageKind::Script).unwrap()
        };
        let round = run(add("lit@^3", None).unwrap(), &answers, Verbosity::Normal);
        let error = round_error(round).unwrap();
        let cause = crate::diagnostics::Diagnostic::diagnostic_source(&error).unwrap();
        assert_eq!(cause.code(), Some("SOFI0904"));
    }

    #[test]
    fn a_script_takes_no_code_flag() -> TestResult {
        let round = run(
            add("lit@^3", Some("src/lit.rs"))?,
            &responses(PackageKind::Script)?,
            Verbosity::Normal,
        );

        let error = round_error(round).ok_or("did not fail")?;

        let diagnostic =
            crate::diagnostics::Diagnostic::diagnostic_source(&error).ok_or("missing cause")?;
        assert_eq!(diagnostic.code().ok_or("missing code")?, "SOFI0903");
        assert_eq!(
            diagnostic.help().ok_or("missing help")?.to_string(),
            "drop --backend and --output to vendor it"
        );
        let head: &dyn core::error::Error = &error;
        let chain = core::iter::successors(Some(head), |e| e.source());
        assert_eq!(
            chain.map(ToString::to_string).collect::<Vec<_>>(),
            ["cannot add the library", "lit has no customElements so there is no Rust to generate"]
        );
        Ok(())
    }

    #[test]
    fn a_registry_flag_needs_a_scope() -> TestResult {
        let url = RegistryUrl::try_from("https://npm.acme.dev")?;
        let unscoped = RegistryRoute::new(&"lit".parse::<PackageName>()?, Some(url));
        assert_eq!(unscoped, Err(Error::NoScope { name: "lit".parse::<PackageName>()? }));
        assert_eq!(
            unscoped.err().map(|error| error.to_string()).as_deref(),
            Some("--registry routes a scope, and lit has none")
        );
        Ok(())
    }

    #[test]
    fn cargo_toml_without_inline_pins_writes_pins_to_sofi_lock() -> TestResult {
        let cargo = "[package]\nname = \"app\"\n\n[package.metadata.sofi.dependencies]\n";
        let answers = Responses {
            read: [
                ("sofi.toml".into(), Ok(File::Missing { path: "sofi.toml".into() })),
                (
                    "Cargo.toml".into(),
                    Ok(File::Found {
                        path: "Cargo.toml".into(),
                        bytes: cargo.as_bytes().to_vec(),
                        mode: None,
                    }),
                ),
                ("sofi.lock".into(), Ok(File::Missing { path: "sofi.lock".into() })),
            ]
            .into(),
            ..responses(PackageKind::Library)?
        };
        let report =
            round_report(run(add("lit@^3", Some("src/lit.rs"))?, &answers, Verbosity::Normal))
                .ok_or("not done")?;
        let written_cargo =
            from_utf8(report.changes.written_bytes(Path::new("Cargo.toml")).ok_or("no cargo")?)?;
        assert!(written_cargo.contains("lit = "));
        assert!(!written_cargo.contains("pins"));
        let written_lock =
            from_utf8(report.changes.written_bytes(Path::new("sofi.lock")).ok_or("no lockfile")?)?;
        assert!(written_lock.contains("[pins]\nlit = "));
        Ok(())
    }
}

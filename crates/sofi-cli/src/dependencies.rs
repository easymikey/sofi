//! Dependency commands read their inputs once and share the same metadata and pin policy.

use std::{
    collections::BTreeSet,
    io::Write,
    path::{Path, PathBuf},
    process::ExitCode,
};

use sofi_core::{
    config::{self, ConfigDocument, ConfigEntries, Source},
    fetch::TarballChangePolicy,
    package_json::PackageJson,
    package_name::PackageName,
    pin::Pins,
    range::Range,
    registry_url::RegistryUrl,
    resolve::{self, Roots},
};

use crate::{
    cli::{self, Command},
    error::Error,
    presentation::Output,
    shell::{
        commit::{self, Input},
        registry::{self, RegistryClient},
    },
};

mod changes;

struct Project {
    config: Input,
    lock: Input,
    pins: Pins,
    // A local add needs the package name before it can edit the document.
    added: Option<PackageJson>,
}

impl Project {
    fn read(path: PathBuf) -> Result<Self, Error> {
        path.file_name().ok_or(Error::Invalid("--config must name a settings file"))?;
        let lock = Input::read(path.with_file_name("sofi.lock"))?;
        let config = Input::read(path)?;
        let pins = lock
            .text
            .as_deref()
            .map(|text| config::read_lockfile(&lock.path, text))
            .transpose()?
            .unwrap_or_default();
        Ok(Self { config, lock, pins, added: None })
    }

    fn settings(&self) -> Result<ConfigEntries, Error> {
        Ok(config::read_validated(&self.config.path, self.config.required()?)?.1)
    }

    fn document(&self) -> Result<ConfigDocument, Error> {
        Ok(ConfigDocument::parse(
            &self.config.path,
            self.config.text.as_deref().unwrap_or("[dependencies]\n"),
        )?)
    }

    fn roots(&self, settings: &ConfigEntries) -> Result<Roots, Error> {
        let mut roots = Roots::default();
        settings
            .ordered_dependencies()
            .try_for_each(|(name, dep)| add_root(&mut roots, self, name, dep.source()))?;
        Ok(roots)
    }

    fn publish(self, document: Option<ConfigDocument>, pins: Option<&Pins>) -> Result<(), Error> {
        let edits = [
            self.config.edit(document.map(|doc| doc.text())),
            self.lock.edit(pins.map(config::format_lockfile)),
        ];
        commit::publish(&edits)
    }
}

fn add_root(
    roots: &mut Roots,
    project: &Project,
    name: &PackageName,
    source: &Source,
) -> Result<(), Error> {
    let dir = match source {
        Source::Path(dir) => dir,
        Source::Registry(range) => {
            roots.registry(name.clone(), range.clone());
            return Ok(());
        }
    };
    if let Some(package) = &project.added
        && package.name.as_ref() == Some(name)
    {
        return Ok(roots.local(name.clone(), dir, package)?);
    }
    let path = project.config.path.with_file_name(dir).join("package.json");
    let package = read_package(&path)?;
    if package.name.as_ref().is_some_and(|declared| name != declared) {
        return Err(Error::PackageName(path));
    }
    roots.local(name.clone(), dir, &package)?;
    Ok(())
}

fn read_package(path: &Path) -> Result<PackageJson, Error> {
    parse_package(Input::read(path.to_owned())?)
}

fn parse_package(file: Input) -> Result<PackageJson, Error> {
    serde_json::from_str(file.required()?)
        .map_err(|source| Error::Package { path: file.path, source })
}

pub(crate) fn fetch(config: PathBuf, verbose: bool) -> Result<usize, Error> {
    let project = Project::read(config)?;
    let settings = project.settings()?;
    project.lock.required()?;
    registry::populate(&RegistryClient::new(&settings, verbose), &project.pins)
}

pub(crate) fn run(
    command: Command,
    output: Output,
    stdout: &mut impl Write,
) -> Result<ExitCode, Error> {
    let change = match command {
        Command::Init { spec, source } => init(spec, source)?,
        Command::Add { spec, source, accept_tarball_change } => {
            let mut project = Project::read(source.settings.config)?;
            let addition = add(&mut project, &spec, source.registry.as_ref())?;
            Change {
                project,
                action: Action::Add(Box::new(addition)),
                accept: accept_tarball_change,
            }
        }
        Command::Remove { name, settings } => {
            let project = Project::read(settings.config)?;
            let name = name.parse::<PackageName>()?;
            Change { project, action: Action::Remove(name), accept: false }
        }
        Command::Update { names, dry_run, accept_tarball_change, settings } => {
            let project = Project::read(settings.config)?;
            let selected = names.iter().map(|name| name.parse()).collect::<Result<_, _>>()?;
            Change {
                project,
                action: Action::Update { selected, dry_run },
                accept: accept_tarball_change,
            }
        }
        Command::Fetch { settings } => {
            let count = fetch(settings.config, output.verbose)?;
            output.status(stdout, format_args!("downloaded {count} packages"))?;
            return Ok(ExitCode::SUCCESS);
        }
        Command::Why { package, settings } => {
            return why(&Project::read(settings.config)?, package.parse()?, output, stdout);
        }
        Command::Build(args) => return crate::build::run(&args, output, stdout),
    };
    apply(change, output, stdout)
}

fn why(
    project: &Project,
    name: PackageName,
    output: Output,
    stdout: &mut impl Write,
) -> Result<ExitCode, Error> {
    let settings = project.settings()?;
    let roots = project.roots(&settings)?;
    let mut client = RegistryClient::new(&settings, output.verbose);
    let requirements = roots.requirements();
    let preferred = project.pins.versions();
    let resolution = registry::resolve(&mut client, |memo| {
        resolve::resolve_wave(&requirements, &preferred, memo)
    })?;
    let paths = resolve::why(&roots, &name, &resolution);
    if paths.is_empty() {
        return Err(Error::Unknown(name));
    }
    for path in paths {
        writeln!(stdout, "{}", path.join(" > "))?;
    }
    Ok(ExitCode::SUCCESS)
}

fn init(spec: Option<String>, source: cli::Source) -> Result<Change, Error> {
    let mut project = Project::read(source.settings.config)?;
    if project.config.text.is_some() {
        return Err(Error::Invalid("configuration already exists; use `sofi add`"));
    }
    let action = match spec {
        Some(text) => Action::Add(Box::new(add(&mut project, &text, source.registry.as_ref())?)),
        None => Action::Init(source.registry),
    };
    Ok(Change { project, action, accept: false })
}

struct Addition {
    document: ConfigDocument,
    range: RangeChoice,
}

enum RangeChoice {
    Retain,
    Infer(PackageName),
    Explicit(PackageName),
}

fn select_range(
    choice: RangeChoice,
    preferred: &mut resolve::PreferredVersions,
) -> Option<PackageName> {
    match choice {
        RangeChoice::Retain => None,
        RangeChoice::Infer(name) => Some(name),
        RangeChoice::Explicit(name) => {
            drop(preferred.remove(&name));
            None
        }
    }
}

fn add(
    project: &mut Project,
    spec: &str,
    registry: Option<&RegistryUrl>,
) -> Result<Addition, Error> {
    if crate::sensitive(spec) || spec.contains("://") {
        return Err(Error::Invalid(
            "expected a local directory or a package name; pass the registry with --registry",
        ));
    }
    let mut document = project.document()?;
    let local =
        spec.starts_with(['.', '/', '~']) || !spec.starts_with('@') && spec.contains(['/', '\\']);
    let explicit = spec.rsplit_once('@').filter(|(name, _)| !name.is_empty());
    if (local || explicit.is_none())
        && let Some((name, package)) = local_package(project, spec, local, registry)?
    {
        document = document.with_dependency(&name, &Source::Path(spec.to_owned()))?;
        project.added = Some(package);
        return Ok(Addition { document, range: RangeChoice::Retain });
    }
    let name = explicit.map(|(base, _)| base).unwrap_or(spec).parse::<PackageName>()?;
    if let Some(url) = registry {
        document = document.with_registry(name.scope(), url)?;
    }
    let (version, range) = match explicit {
        Some((_, text)) => (text.parse::<Range>()?, RangeChoice::Explicit(name.clone())),
        None if document.has_version(&name) => {
            return Ok(Addition { document, range: RangeChoice::Retain });
        }
        None => ("*".parse()?, RangeChoice::Infer(name.clone())),
    };
    document = document.with_dependency(&name, &Source::Registry(version))?;
    Ok(Addition { document, range })
}

fn local_package(
    project: &Project,
    spec: &str,
    required: bool,
    registry: Option<&RegistryUrl>,
) -> Result<Option<(PackageName, PackageJson)>, Error> {
    let path = project.config.path.with_file_name(spec).join("package.json");
    let file = Input::read(path.clone())?;
    if !required && file.text.is_none() {
        return Ok(None);
    }
    if registry.is_some() {
        return Err(Error::Invalid("--registry requires an npm package, not a local directory"));
    }
    let package = parse_package(file)?;
    let name = package.name.clone().ok_or(Error::PackageName(path))?;
    Ok(Some((name, package)))
}

enum Action {
    Init(Option<RegistryUrl>),
    Add(Box<Addition>),
    Remove(PackageName),
    Update { selected: BTreeSet<PackageName>, dry_run: bool },
}

struct Change {
    project: Project,
    action: Action,
    accept: bool,
}

fn apply(change: Change, output: Output, stdout: &mut impl Write) -> Result<ExitCode, Error> {
    let Change { project, action, accept } = change;
    let populate = !matches!(action, Action::Remove(_));
    let mut preferred = project.pins.versions();
    let mut infer = None;
    let mut update = None;
    let mut document = match action {
        Action::Init(registry) => {
            let doc = initialize(&project, registry.as_ref())?;
            project.publish(Some(doc), None)?;
            output.status(stdout, "initialized Sofi configuration")?;
            return Ok(ExitCode::SUCCESS);
        }
        Action::Add(addition) => {
            infer = select_range(addition.range, &mut preferred);
            Some(addition.document)
        }
        Action::Remove(name) => Some(remove(&project, &name)?),
        Action::Update { selected, dry_run } => {
            update = Some((selected, dry_run));
            None
        }
    };
    let settings = match &document {
        Some(doc) => config::read_validated(&project.config.path, &doc.text())?.1,
        None => project.settings()?,
    };
    let roots = project.roots(&settings)?;
    let mut client = RegistryClient::new(&settings, output.verbose);
    if let Some((selected, _)) = &update {
        validate_selection(selected, &settings, &preferred)?;
        release_selected(&mut client, &roots, selected, &mut preferred)?;
    }
    let requirements = roots.requirements();
    let resolution = registry::resolve(&mut client, |memo| {
        resolve::resolve_wave(&requirements, &preferred, memo)
    })?;
    let pins = Pins::from(&resolution);
    if let Some((selected, true)) = &update {
        return changes::preview(
            stdout,
            (&project.pins, &pins),
            &client.metadata,
            &roots.selected(selected),
        );
    }
    let changes = TarballChangePolicy::from(accept).checked_changes(&project.pins, &pins)?;
    if let Some(name) = infer {
        let pin = pins.get(&name).ok_or_else(|| Error::Unknown(name.clone()))?;
        let range = format!("^{}", pin.version).parse()?;
        let doc = document.ok_or(Error::Invalid("expected a dependency edit"))?;
        document = Some(doc.with_dependency(&name, &Source::Registry(range))?);
    }
    if populate {
        registry::populate(&client, &pins)?;
    }
    project.publish(document, Some(&pins))?;
    if !output.quiet {
        changes::report(
            stdout,
            &changes,
            &settings,
            client.cache.as_ref().filter(|_| update.is_some()),
        )?;
    }
    Ok(ExitCode::SUCCESS)
}

fn initialize(project: &Project, registry: Option<&RegistryUrl>) -> Result<ConfigDocument, Error> {
    let doc = project.document()?;
    match registry {
        None => Ok(doc),
        Some(url) => Ok(doc.with_registry(None, url)?),
    }
}

fn remove(project: &Project, name: &PackageName) -> Result<ConfigDocument, Error> {
    if !project.settings()?.dependencies.contains_key(name) {
        return Err(Error::Unknown(name.clone()));
    }
    Ok(project.document()?.without_dependency(name)?)
}

fn validate_selection(
    selected: &BTreeSet<PackageName>,
    settings: &ConfigEntries,
    preferred: &resolve::PreferredVersions,
) -> Result<(), Error> {
    let unknown = selected
        .iter()
        .find(|name| !settings.dependencies.contains_key(*name) && !preferred.contains_key(*name));
    match unknown {
        Some(name) => Err(Error::Unknown(name.clone())),
        None => Ok(()),
    }
}

fn release_selected(
    client: &mut RegistryClient,
    roots: &Roots,
    selected: &BTreeSet<PackageName>,
    preferred: &mut resolve::PreferredVersions,
) -> Result<(), Error> {
    if selected.is_empty() {
        preferred.clear();
    } else {
        let names = roots.selected(selected);
        let tree =
            registry::resolve(client, |memo| resolve::tree_of_wave(&names, preferred, memo))?;
        preferred.retain(|name, _| !tree.contains(name));
    }
    Ok(())
}

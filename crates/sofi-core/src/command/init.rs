//! `sofi init`: questions about what to add and how to use it, then `sofi add`.

use std::path::{Component, Path, PathBuf};

use crate::{
    ask::{Menu, Prompt},
    command::{
        Command,
        add::{self, Add, After, Spec, parse_spec},
    },
    config::{Backend, Config, default_output},
    error,
    fetch::RegistryError,
    file::{self, File, Paths},
    npmrc::Registries,
    package::{PackageName, Range, RegistryUrl},
    plan::{
        Plan, Project, Resolvable, Unsearched,
        answer::{Read, Resolved},
        stage::{self, Settled, Stage},
    },
    report::Report,
    resolve::{self, Preferences, Requester, Requirement, Requirements},
};

/// Asks what to add and how to use it, then adds it.
#[derive(Debug, Clone, clap::Args)]
pub struct Init {
    /// `name`, `name@range` or a library folder; asked when missing
    #[arg(value_parser = parse_spec)]
    pub spec: Option<Spec>,
    /// What the generated code plugs into [default: html]
    #[arg(long, value_enum)]
    pub backend: Option<Backend>,
    /// Where the generated code is written.
    #[arg(
        long,
        value_name = "PATH",
        conflicts_with = "build_rs",
        help = "A `.rs` file, or a directory [default: src/<package name>.rs]"
    )]
    pub output: Option<String>,
    /// Registry of a scoped package, for example `https://npm.acme.dev/`; appends `@scope:registry=URL` to the .npmrc next to the config file
    #[arg(long, value_name = "URL", value_parser = |url: &str| RegistryUrl::try_from(url))]
    pub registry: Option<RegistryUrl>,
    /// Let build.rs regenerate the code
    #[arg(long, conflicts_with = "commit")]
    pub build_rs: bool,
    /// Commit the generated file.
    #[arg(long, help = "Commit the generated file [default]")]
    pub commit: bool,
    /// The config file to write; created when missing
    #[arg(long, value_name = "PATH", default_value = "sofi.toml")]
    pub config: PathBuf,
    /// The cache to fill; for tests.
    #[arg(long, hide = true)]
    pub cache: Option<PathBuf>,
}

/// Why `sofi init` cannot go on.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, miette::Diagnostic)]
pub enum Error {
    /// `--build-rs` with a package of a registry: build.rs names its manifest by path.
    #[error("build.rs can only generate from a library folder")]
    #[diagnostic(help("run sofi init {name} --commit"))]
    BuildRsRegistry {
        /// The package.
        name: PackageName,
    },
}

/// How the project uses the generated code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Use {
    /// `build.rs` regenerates it.
    BuildRs,
    /// The generated file is committed.
    Commit,
}

impl Use {
    /// "How does the project use it?"; the committed file is the default.
    fn menu() -> Prompt<Self> {
        Prompt::Choose(Menu::new(
            "How does the project use it?",
            (Self::Commit, "Commit the generated file"),
            [(Self::BuildRs, "build.rs regenerates it")],
        ))
    }
}

/// Where the library comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Origin {
    Registry,
    Folder,
}

/// What `sofi init` says last: the command that follows.
const VENDOR: &str =
    "Run `sofi vendor <dir>` to copy the scripts it names where the server serves them.";

impl Init {
    /// The use the flags ask for.
    const fn usage(&self) -> Option<Use> {
        match (self.build_rs, self.commit) {
            (true, _) => Some(Use::BuildRs),
            (false, true) => Some(Use::Commit),
            (false, false) => None,
        }
    }

    /// The directory of the config file.
    fn dir(&self) -> &Path {
        self.config.parent().unwrap_or_else(|| Path::new(""))
    }

    fn origin(&self) -> Prompt<Origin> {
        let menu = Menu::new(
            "What do you want to add?",
            (Origin::Registry, "A package from a registry"),
            [(Origin::Folder, "A library in a folder")],
        );
        Prompt::Choose(menu).unless(self.spec.as_ref().map(|spec| match spec {
            Spec::Registry(..) => Origin::Registry,
            Spec::Path(_) => Origin::Folder,
        }))
    }
}

impl Command for Init {
    fn plan(self, project: Project<'_>) -> Plan<'_, Report> {
        project
            .ready(self) //                                   pure:   the flags
            .ask(Init::origin) //                             effect: "What do you want to add?"
            .map(|(init, origin)| Asking { init, origin }) // pure
            .ask(Asking::spec) //                             effect: "Package name" or "Path to the library"
            .map(|(asking, spec)| Named { init: asking.init, spec }) // pure
            .and_then(whence) //                              branch: every way ends at the report
    }
}

/// A package that was typed is asked of its registry; what the flags named is added as it is.
fn whence(named: Named, plan: Plan<'_, (), stage::Loaded>) -> Plan<'_, Report> {
    let Named { init, spec } = named;
    match (spec, init.spec.is_none()) {
        (Spec::Registry(name, range), true) => probed(plan.map(|()| Wanted { init, name, range })),
        (spec @ (Spec::Registry(..) | Spec::Path(_)), _) => {
            added(plan.map(|()| Chosen::given(init, spec)))
        }
    }
}

/// Where the library comes from, and the flags.
#[derive(Debug)]
struct Asking {
    init: Init,
    origin: Origin,
}

impl Asking {
    fn spec(&self) -> Prompt<Spec> {
        let asked = match self.origin {
            Origin::Registry => Prompt::Text {
                title: "Package name".to_owned(),
                default: None,
                parse: package_spec,
            },
            Origin::Folder => Prompt::Text {
                title: "Path to the library".to_owned(),
                default: None,
                parse: folder_spec,
            },
        };
        asked.unless(self.init.spec.clone())
    }
}

fn package_spec(text: &str) -> Result<Spec, String> {
    parse_spec(text).map_err(|error| error.to_string())
}

fn folder_spec(text: &str) -> Result<Spec, String> {
    (!text.is_empty())
        .then(|| Spec::Path(text.to_owned()))
        .ok_or_else(|| "give the folder of the library".to_owned())
}

/// What to add is named.
#[derive(Debug)]
struct Named {
    init: Init,
    spec: Spec,
}

/// A package of a registry that was typed, and is not yet known to the registry.
#[derive(Debug)]
struct Wanted {
    init: Init,
    name: PackageName,
    range: Option<Range>,
}

/// The search that asks the registry whether it knows the package.
#[derive(Debug)]
struct Probe {
    init: Init,
    name: PackageName,
    range: Option<Range>,
    config: Config,
    roots: Requirements,
}

/// The `.npmrc` of the project folder is what the probe reads.
impl Paths for Wanted {
    fn paths(&self) -> Vec<PathBuf> {
        Vec::new()
    }

    fn npmrc(&self) -> Option<PathBuf> {
        Some(self.init.dir().to_path_buf())
    }
}

impl Probe {
    /// The `.npmrc` read: `--registry` sends the scope of the package to its
    /// registry, as `sofi add` does.
    fn of(read: Read<Wanted>) -> Result<Self, resolve::Error> {
        let (Wanted { init, name, range }, _, registries) = read.into_registered();
        let wanted = range.clone().map(Ok).unwrap_or_else(|| add::any_range(&name))?;
        let roots = vec![(name.clone(), Requirement { range: wanted, by: Requester::Project })];
        let config = Config::empty(init.dir().to_path_buf(), registries);
        let config = match (init.registry.clone(), name.scope()) {
            (Some(registry), Some(scope)) => config.scoped(scope, registry),
            (None, _) | (Some(_), None) => config,
        };
        Ok(Self { init, name, range, config, roots })
    }
}

impl Resolvable for Probe {
    fn kept_preferences(&self) -> Preferences {
        self.config.pins().clone()
    }

    fn requirements(&self) -> Requirements {
        self.roots.clone()
    }

    fn registries(&self) -> &Registries {
        self.config.registries()
    }
}

/// What the registry said of the package; a scope no `.npmrc` line routes
/// that it does not know is asked for its own registry.
#[derive(Debug)]
struct Probed {
    probe: Probe,
    unrouted: Option<String>,
}

impl Probed {
    fn of(found: Result<Resolved<Probe>, (Probe, Unsearched)>) -> Self {
        match found {
            Ok(resolved) => Self { probe: resolved.into_parts().0, unrouted: None },
            Err((probe, why)) => Self { unrouted: unrouted(&why), probe },
        }
    }

    fn registry(&self) -> Prompt<Option<RegistryUrl>> {
        match (&self.probe.init.registry, &self.unrouted) {
            (Some(registry), _) => Prompt::Given(Some(registry.clone())),
            (None, None) => Prompt::Given(None),
            (None, Some(scope)) => Prompt::Text {
                title: format!("Registry URL for {scope}"),
                default: None,
                parse: registry_url,
            },
        }
    }

    fn chosen(self, registry: Option<RegistryUrl>) -> Chosen {
        let Probe { init, name, range, .. } = self.probe;
        Chosen { init, spec: Spec::Registry(name, range), registry }
    }
}

/// The scope that a miss of the registry says no `.npmrc` line routes.
fn unrouted(why: &Unsearched) -> Option<String> {
    match why {
        Unsearched::Registry(RegistryError::NotFoundUnrouted { name, .. }) => {
            name.scope().map(str::to_owned)
        }
        Unsearched::Search(_)
        | Unsearched::Registry(
            RegistryError::NotFound { .. }
            | RegistryError::NoAnswer { .. }
            | RegistryError::Unauthorized { .. }
            | RegistryError::Mismatch,
        ) => None,
    }
}

fn registry_url(text: &str) -> Result<Option<RegistryUrl>, String> {
    RegistryUrl::try_from(text).map(Some).map_err(|error| error.to_string())
}

/// The package that probed: its search is over, whatever the registry said,
/// and `sofi add` says what is wrong with it.
fn probed(plan: Plan<'_, Wanted, stage::Loaded>) -> Plan<'_, Report> {
    let chosen = plan
        .read() //                                  effect: .npmrc
        .try_map(Probe::of) //                      pure:   the search from the package, --registry joining the routes
        .try_resolve() //                           effect: packuments, the miss survived
        .map(Probed::of) //                         pure:   what the registry said
        .ask(Probed::registry) //                   effect: "Registry URL for @scope", again until it parses
        .map(|(probed, registry)| probed.chosen(registry)); // pure: Probed -> Chosen
    added(chosen)
}

/// What to add is settled: the library and the registry of its scope.
#[derive(Debug)]
struct Chosen {
    init: Init,
    spec: Spec,
    registry: Option<RegistryUrl>,
}

impl Chosen {
    /// `spec` as the flags gave it: only the registry flag says where its scope is.
    fn given(init: Init, spec: Spec) -> Self {
        let registry = init.registry.clone();
        Self { init, spec, registry }
    }
}

/// The package.json of a library folder is read for its name.
impl Paths for Chosen {
    fn paths(&self) -> Vec<PathBuf> {
        match &self.spec {
            Spec::Path(dir) => vec![self.init.dir().join(dir).join("package.json")],
            Spec::Registry(..) => Vec::new(),
        }
    }
}

/// The plan from the library to the report: the questions of how to use it,
/// then `sofi add` with the lines for that use.
fn added<S>(plan: Plan<'_, Chosen, S>) -> Plan<'_, Report>
where
    S: Settled + Stage<Settled = S>,
{
    plan.read() //                                     effect: the folder's package.json
        .try_map(Known::of) //                         pure:   its name
        .ask(Known::backend) //                        effect: "Generate for"
        .map(|(known, backend)| Backed { known, backend }) // pure
        .ask(Backed::usage) //                         effect: "How does the project use it?"
        .and_then(|(backed, usage), plan| match usage {
            Use::Commit => committed(plan.map(|()| backed)),
            Use::BuildRs => built(plan.map(|()| backed)),
        })
}

/// The name of the library to add.
#[derive(Debug)]
struct Known {
    chosen: Chosen,
    name: String,
    /// The library's manifest, as build.rs names it; a package has none.
    manifest: Option<PathBuf>,
}

impl Known {
    fn of(read: Read<Chosen>) -> Result<Self, error::Error> {
        let (chosen, files) = read.into_parts();
        let (name, manifest) = match &chosen.spec {
            Spec::Registry(name, _) => (chosen.init.usage() != Some(Use::BuildRs))
                .then(|| (name.to_string(), None))
                .ok_or_else(|| Error::BuildRsRegistry { name: name.clone() })?,
            Spec::Path(dir) => library(dir, files.into_iter().next())?,
        };
        Ok(Self { chosen, name, manifest })
    }

    fn backend(&self) -> Prompt<Backend> {
        let menu = Menu::new(
            "Generate for",
            (Backend::Html, "html"),
            [(Backend::Maud, "maud"), (Backend::Leptos, "leptos"), (Backend::Dioxus, "dioxus")],
        );
        Prompt::Choose(menu).unless(self.chosen.init.backend)
    }
}

/// The name and the manifest of the library in `dir`, from its package.json; a
/// package has no manifest, and build.rs cannot use it.
fn library(dir: &str, file: Option<File>) -> Result<(String, Option<PathBuf>), error::Error> {
    let missing = File::Missing { path: Path::new(dir).join("package.json") };
    let (path, text) = file.unwrap_or(missing).found()?;
    let package = add::package_json(&path, &text)?;
    let name = add::typed_name(&path, &package)?.to_string();
    let manifest =
        package.custom_elements.as_deref().and_then(|field| package_file(Path::new(dir), field));
    Ok((name, manifest))
}

// shortcut: the generator's `package_file` also refuses `%2F` and `node_modules` segments;
// here the run of build.rs refuses them, so share it when the core may name the generator.
/// `field` of a package.json inside `dir`, or none when it leaves the package.
fn package_file(dir: &Path, field: &str) -> Option<PathBuf> {
    let rest = field.strip_prefix("./").unwrap_or(field);
    let inside = Path::new(rest).components().all(|part| matches!(part, Component::Normal(_)));
    inside.then(|| dir.join(rest))
}

/// The library and the backend it generates for.
#[derive(Debug)]
struct Backed {
    known: Known,
    backend: Backend,
}

impl Backed {
    fn usage(&self) -> Prompt<Use> {
        let chosen = &self.known.chosen;
        match chosen.spec {
            Spec::Registry(..) => Prompt::Given(Use::Commit),
            Spec::Path(_) => Use::menu().unless(chosen.init.usage()),
        }
    }

    fn output(&self) -> Prompt<String> {
        let default = default_output(&self.known.name);
        Prompt::Text {
            title: "Where to put the code".to_owned(),
            default: Some(default),
            parse: |text| Ok(text.to_owned()),
        }
        .unless(self.known.chosen.init.output.clone())
    }

    /// `sofi add`, with what `after` says and writes when it is done.
    fn add(self, output: Option<String>, after: After) -> Add {
        let Chosen { init, spec, registry } = self.known.chosen;
        Add {
            spec,
            backend: Some(self.backend),
            output,
            registry,
            config: init.config,
            accept_tarball_change: false,
            cache: init.cache,
            after,
        }
    }

    /// `sofi add` for a committed file: the lines say what runs next.
    fn committed(self, output: String) -> Add {
        let library = vec![
            format!("Run `sofi gen` to write {output}."),
            head(self.backend),
            VENDOR.to_owned(),
        ];
        let after = After { library, script: vec![VENDOR.to_owned()], file: None };
        self.add(Some(output), after)
    }

    /// `sofi add` for build.rs: written when the project has none, else
    /// the lines to add to it; `read` holds the build.rs of the project.
    fn built(read: Read<Self>) -> Result<Add, error::Error> {
        let (backed, files) = read.into_parts();
        let build_rs = files.into_iter().next().ok_or_else(|| backed.build_rs_missing())?;
        let manifest =
            backed.known.manifest.clone().ok_or_else(|| add::Error::NoCustomElements {
                path: backed.known.chosen.paths().into_iter().next().unwrap_or_default(),
            })?;
        let module = backed.backend.name();
        let snippet = format!(
            "fn main() -> Result<(), sofi::Errors> {{\n    sofi::{module}::build({:?})\n}}\n",
            manifest.display().to_string()
        );
        let (steps, file) = match build_rs {
            File::Found { path, .. } => (to_add(&path, &snippet), None),
            File::Missing { path } => written(path, snippet),
        };
        let features = features(backed.backend);
        let cargo = format!(
            "Add to [build-dependencies] in Cargo.toml: sofi = {{ version = \"{}\", default-features = false{features} }}",
            env!("CARGO_PKG_VERSION")
        );
        let include = r#"Put `include!(concat!(env!("OUT_DIR"), "/elements.rs"));` in the module that uses the elements."#;
        let library = steps
            .into_iter()
            .chain([cargo, include.to_owned(), head(backed.backend), VENDOR.to_owned()])
            .collect();
        Ok(backed.add(None, After { library, script: Vec::new(), file }))
    }

    fn build_rs_missing(&self) -> file::Error {
        file::Error::Missing { path: self.known.chosen.init.dir().join("build.rs") }
    }
}

/// build.rs is the one file of the project that is read.
impl Paths for Backed {
    fn paths(&self) -> Vec<PathBuf> {
        vec![self.known.chosen.init.dir().join("build.rs")]
    }
}

/// `path` as the lines of `sofi init` show it.
fn shown(path: &Path) -> String {
    path.display().to_string().trim_start_matches("./").to_owned()
}

/// The features of `sofi` the backend needs in Cargo.toml.
fn features(backend: Backend) -> String {
    match backend {
        Backend::Html => String::new(),
        Backend::Maud | Backend::Dioxus | Backend::Leptos => {
            format!(", features = [\"{}\"]", backend.name())
        }
    }
}

/// The line that says build.rs is written at `path`, and the file.
fn written(path: PathBuf, snippet: String) -> (Vec<String>, Option<(PathBuf, Vec<u8>)>) {
    (vec![format!("wrote {}", shown(&path))], Some((path, snippet.into_bytes())))
}

/// The lines that put `snippet` into the build.rs at `path`.
fn to_add(path: &Path, snippet: &str) -> Vec<String> {
    core::iter::once(format!("Add to {}:", shown(path)))
        .chain(snippet.lines().map(|line| format!("    {line}")))
        .collect()
}

/// The line about the import map of the backend.
fn head(backend: Backend) -> String {
    let call = match backend {
        Backend::Maud => "importmap_markup()",
        Backend::Html | Backend::Dioxus | Backend::Leptos => "importmap()",
    };
    format!("Put `{call}` in the page head, before the module scripts.")
}

/// The library goes into the config as a committed file.
fn committed<S>(plan: Plan<'_, Backed, S>) -> Plan<'_, Report>
where
    S: Settled + Stage<Settled = S>,
{
    plan.ask(Backed::output) //                            effect: "Where to put the code"
        .map(|(backed, output)| backed.committed(output)) // pure:   Backed -> Add
        .then::<Add>() //                                  the plan of `sofi add`, to its report
}

/// The library goes into the config for build.rs, which is written or told.
fn built<S>(plan: Plan<'_, Backed, S>) -> Plan<'_, Report>
where
    S: Settled + Stage<Settled = S>,
{
    plan.read() //                                         effect: build.rs
        .try_map(Backed::built) //                         pure:   Read<Backed> -> Add
        .then::<Add>() //                                  the plan of `sofi add`, to its report
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        app::{failed, reported, requested, run},
        ask::Choice,
        event::Verbosity,
        exchange::{Registry, Request, Responses},
        fetch::{Fresh, Kind, Package, Tarball, Unpacked},
        package::{PackageId, ParseError, Version},
        secret::Text,
    };

    type Fallible = Result<(), Box<dyn core::error::Error>>;

    const LIT: &str = r#"{"versions":{"3.0.0":{"dist":{"tarball":"https://r/lit.tgz","integrity":"sha512-eA=="}}}}"#;

    fn init(spec: Option<&str>) -> Result<Init, ParseError> {
        Ok(Init {
            spec: spec.map(parse_spec).transpose()?,
            backend: None,
            output: None,
            registry: None,
            build_rs: false,
            commit: false,
            config: "sofi.toml".into(),
            cache: None,
        })
    }

    /// The answers of an empty project whose registry has `lit` 3.0.0.
    fn responses() -> Result<Responses, Box<dyn core::error::Error>> {
        let registry = Registry { url: RegistryUrl::npmjs(), token: None };
        let name = "lit".parse::<PackageName>()?;
        let package = Package {
            id: PackageId { name: name.clone(), version: Version::parse("3.0.0")? },
            registry: registry.clone(),
            integrity: "sha512-eA==".parse()?,
        };
        let unpacked = Unpacked { fresh: Fresh::Downloaded, kind: Kind::Library };
        Ok(Responses {
            read: [("sofi.toml".into(), Ok(File::Missing { path: "sofi.toml".into() }))]
                .into_iter()
                .collect(),
            npmrc: [("".into(), Ok(Text::new(String::new())))].into_iter().collect(),
            packument: [((name, registry), Ok(LIT.to_owned()))].into_iter().collect(),
            fetch: [((package, Tarball::Refuse), Ok(unpacked))].into_iter().collect(),
            ..Responses::default()
        })
    }

    #[test]
    fn with_every_flag_given_nothing_is_asked() -> Fallible {
        let flags = Init { commit: true, backend: Some(Backend::Maud), ..init(Some("lit@^3"))? };
        let flags = Init { output: Some("src/ui.rs".into()), ..flags };

        let round = run(flags, &responses()?, Verbosity::Normal);

        let report = reported(round).ok_or("asked or failed")?;
        assert_eq!(
            report.lines.iter().skip(3).map(String::as_str).collect::<Vec<_>>(),
            [
                "Run `sofi gen` to write src/ui.rs.",
                "Put `importmap_markup()` in the page head, before the module scripts.",
                VENDOR
            ]
        );
        Ok(())
    }

    #[test]
    fn a_package_asked_for_a_build_script_is_refused_before_a_question() -> Fallible {
        let flags = Init { build_rs: true, ..init(Some("lit@^3"))? };

        let round = run(flags, &responses()?, Verbosity::Normal);

        let error = failed(round).ok_or("did not fail")?;
        assert_eq!(error.to_string(), "build.rs can only generate from a library folder");
        Ok(())
    }

    #[test]
    fn without_a_spec_the_origin_is_asked_and_a_name_that_does_not_parse_is_asked_again() -> Fallible
    {
        let first = run(init(None)?, &Responses::default(), Verbosity::Normal);
        let menu = requested(first).map(|(request, _)| request);
        assert!(matches!(menu, Some(Request::Choose { asked: 0, .. })), "{menu:?}");

        let answers = Responses {
            choose: [(0, Ok(Choice::At(0)))].into_iter().collect(),
            line: [(1, Ok(String::new()))].into_iter().collect(),
            ..Responses::default()
        };
        let second = run(init(None)?, &answers, Verbosity::Normal);

        let line = requested(second).map(|(request, _)| request);
        let again = Request::Line { title: "Package name".to_owned(), default: None, asked: 2 };
        assert_eq!(line, Some(again));
        Ok(())
    }

    #[test]
    fn a_scope_no_line_routes_that_the_registry_misses_is_asked_for_its_registry() -> Fallible {
        let registry = Registry { url: RegistryUrl::npmjs(), token: None };
        let name = "@acme/ui".parse::<PackageName>()?;
        let miss = RegistryError::NotFound { name: name.clone(), registry: RegistryUrl::npmjs() };
        let answers = Responses {
            choose: [(0, Ok(Choice::At(0)))].into_iter().collect(),
            line: [(1, Ok("@acme/ui".to_owned()))].into_iter().collect(),
            npmrc: [("".into(), Ok(Text::new(String::new())))].into_iter().collect(),
            packument: [((name, registry), Err(miss))].into_iter().collect(),
            ..Responses::default()
        };

        let round = run(init(None)?, &answers, Verbosity::Normal);

        let line = requested(round).map(|(request, _)| request);
        let url =
            Request::Line { title: "Registry URL for @acme".to_owned(), default: None, asked: 2 };
        assert_eq!(line, Some(url));
        Ok(())
    }
}

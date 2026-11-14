//! `sofi add` as a pure core: a registry package and the pins of its tree, or
//! a path library, through the shell's requests; `sofi.toml` and `.npmrc` are
//! written only once everything succeeded.

use std::{collections::BTreeMap, path::PathBuf};

use super::{
    config_file::{self, ConfigDoc, Edit, Kind, Pin, Problem, Source},
    fetch::{self, Installs, Label, Tally},
    npmrc::Routes,
    program::{Cmd, Error, Failure, Msg, Next, Outcome, Package, Program, Write},
    project::{self, Asked, Gathering, Resolving, TarballChange, config_dir},
    resolve::{Packuments, Requester, Resolution, Roots},
    types::{PackageName, RegistryUrl},
};
use crate::commands::generate::job::BackendChoice;

/// What `sofi add` is asked to add.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Spec {
    /// A registry package and the range asked, if any.
    Registry(String, Option<String>),
    /// A library directory.
    Path(PathBuf),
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

/// `src/<package name>.rs`, the output of a new entry.
pub(crate) fn default_output(name: &str) -> String {
    format!(
        "src/{}.rs",
        crate::commands::generate::rust_name(name.rsplit('/').next().unwrap_or(name))
    )
}

/// What `sofi add` added.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Added {
    /// The library folder of a path dependency, as the config file writes it.
    pub(crate) library: Option<PathBuf>,
    /// Whether code is generated for it.
    pub(crate) kind: Kind,
}

/// Who chose the `backend` and `output` of an [`Input`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Given {
    /// The command line: a script dependency cannot take them.
    Flags,
    /// The answers of `sofi init`, which asked before the package was known.
    Prompts,
}

/// A run of `sofi add`: the flags, checked.
#[derive(Debug)]
pub(crate) struct Input {
    pub(crate) spec: Spec,
    pub(crate) backend: Option<BackendChoice>,
    pub(crate) output: Option<String>,
    pub(crate) given: Given,
    /// The registry of the package's scope, to route in `.npmrc`.
    pub(crate) registry: Option<RegistryUrl>,
    pub(crate) config: PathBuf,
    pub(crate) change: TarballChange,
}

/// `sofi add`.
pub(crate) struct Add;

/// Where a run of `sofi add` is.
#[derive(Debug)]
pub(crate) enum Model {
    /// Reading `<dir>/<name>/package.json`: is the bare name a library folder?
    Probing {
        input: Input,
        name: String,
    },
    /// Reading the library's package.json for its name.
    Naming {
        input: Input,
        path: String,
    },
    /// Reading the config file.
    Config {
        input: Input,
        target: Target,
    },
    /// Reading `.npmrc`, to route the scope.
    Npmrc {
        input: Input,
        target: Target,
        doc: ConfigDoc,
    },
    Gathering {
        plan: Plan,
        gathering: Gathering,
    },
    Resolving {
        plan: Plan,
        asked: Asked,
    },
    Installing {
        finish: Finish,
        installs: Installs,
    },
    /// Reading the package.json of the added package, to tell a library from
    /// a script.
    Classifying {
        finish: Finish,
        tally: Tally,
    },
}

/// What is added.
#[derive(Debug)]
pub(crate) enum Target {
    Registry {
        name: PackageName,
        range: Option<String>,
        route: Option<Route>,
    },
    /// A library `name`d by its package.json, in the directory `path`.
    Path {
        name: String,
        path: String,
    },
}

/// A scope and the registry `--registry` sends it to.
#[derive(Debug)]
pub(crate) struct Route {
    scope: String,
    url: RegistryUrl,
}

/// The config file read, what to add to it, and the `.npmrc` to write.
#[derive(Debug)]
pub(crate) struct Plan {
    input: Input,
    target: Target,
    doc: ConfigDoc,
    npmrc: Option<Write>,
}

/// What the run writes and says once the installs are done.
#[derive(Debug)]
pub(crate) struct Finish {
    config: PathBuf,
    doc: ConfigDoc,
    pins: BTreeMap<PackageName, Pin>,
    edit: Edit,
    given: Given,
    npmrc: Option<Write>,
    accepted: Vec<String>,
    report: Vec<String>,
    library: Option<PathBuf>,
    /// The package to read once installed, when it may be a script.
    package: Option<Package>,
}

/// A step of `sofi add`.
type Step = Next<Model, Outcome<Added>, Error>;

/// A text the shell read, or why it could not.
pub(crate) type Read = Result<Option<String>, Failure>;

impl Program for Add {
    type Input = Input;
    type Model = Model;
    type Done = Added;
    type Error = Error;

    fn init(input: Input) -> Step {
        start(input)
    }

    fn update(model: Model, msg: Msg) -> Step {
        answered(model, msg)
    }
}

/// The first request: the library's package.json, or the config file.
fn start(input: Input) -> Step {
    let dir = config_dir(&input.config).to_owned();
    match input.spec.clone() {
        Spec::Path(_) if input.registry.is_some() => Next::Done(Err(Error::RegistryWithPath)),
        Spec::Path(path) => match path.to_str() {
            Some(text) => ask(
                Model::Naming { path: text.to_owned(), input },
                Cmd::Read(dir.join(&path).join("package.json")),
            ),
            None => Next::Done(Err(Error::NotUtf8(path))),
        },
        // A bare name of a directory beside the config file is a path, as in `cargo add`.
        Spec::Registry(name, None) => {
            let cmd = Cmd::Read(dir.join(&name).join("package.json"));
            ask(Model::Probing { input, name }, cmd)
        }
        Spec::Registry(name, range) => registry(input, &name, range),
    }
}

/// The next step of `sofi add` once `msg` answers the request of `model`.
fn answered(model: Model, msg: Msg) -> Step {
    match (model, msg) {
        (Model::Probing { input, name }, Msg::Read(text)) => probed(input, name, text),
        (Model::Naming { input, path }, Msg::Read(text)) => named(input, path, text),
        (Model::Config { input, target }, Msg::Read(text)) => configured(input, target, text),
        (Model::Npmrc { input, target, doc }, Msg::Read(text)) => match text {
            Ok(text) => routed(Plan { npmrc: None, input, target, doc }, &text.unwrap_or_default()),
            Err(failure) => Next::Done(Err(failure.into())),
        },
        (Model::Gathering { plan, gathering }, msg) => {
            gathered(plan, project::gathered(gathering, msg))
        }
        (Model::Resolving { plan, asked }, msg) => resolved(plan, project::resolved(asked, msg)),
        (Model::Installing { finish, installs }, msg) => {
            installing(finish, fetch::installed(installs, msg))
        }
        (Model::Classifying { finish, tally }, Msg::Read(text)) => classified(finish, tally, text),
        (_, _) => Next::Done(Err(Error::Unexpected("sofi add"))),
    }
}

fn ask(model: Model, cmd: Cmd) -> Step {
    Next::Run { model, say: Vec::new(), cmd }
}

/// The registry package `name` with `range`; a `--registry` needs a scope to
/// route.
fn registry(input: Input, name: &str, range: Option<String>) -> Step {
    let target = PackageName::parse(name).map_err(Error::NotAName).and_then(|name| {
        let route = input.registry.clone().map(|url| route_of(&name, url)).transpose()?;
        Ok(Target::Registry { name, range, route })
    });
    match target {
        Ok(target) => configuring(input, target),
        Err(error) => Next::Done(Err(error)),
    }
}

/// The scope of `name` sent to `url`; `name` must have one.
fn route_of(name: &PackageName, url: RegistryUrl) -> Result<Route, Error> {
    name.scope()
        .map(|scope| Route { scope: scope.to_owned(), url })
        .ok_or_else(|| Error::NoScope(name.to_string()))
}

/// The bare `name` probed: a library folder when it has a package.json.
fn probed(input: Input, name: String, text: Read) -> Step {
    match text {
        Ok(Some(_)) if input.registry.is_some() => Next::Done(Err(Error::RegistryWithPath)),
        Ok(Some(text)) => library(input, name, Ok(text)),
        // A file of that name, or a folder that cannot be read, is no library: the registry decides.
        Ok(None) | Err(_) => registry(input, &name, None),
    }
}

/// The library at `path` named by its package.json `text`, which must be there.
fn named(input: Input, path: String, text: Read) -> Step {
    let package_json = config_dir(&input.config).join(&path).join("package.json");
    library(input, path, package_json_text(text, package_json))
}

/// The text read of the package.json at `package_json`, which must be there.
pub(crate) fn package_json_text(text: Read, package_json: PathBuf) -> Result<String, Problem> {
    text.map_err(|failure| Problem::PackageJson { path: failure.path, message: failure.message })
        .and_then(|text| {
            text.ok_or_else(|| Problem::PackageJson {
                path: package_json,
                message: "no such file".to_owned(),
            })
        })
}

/// The library at `path` with the package.json `text`, named by it.
fn library(input: Input, path: String, text: Result<String, Problem>) -> Step {
    let package_json = config_dir(&input.config).join(&path).join("package.json");
    match text.and_then(|text| config_file::library_name(&package_json, &text)) {
        Ok(name) => configuring(input, Target::Path { name, path }),
        Err(problem) => Next::Done(Err(Error::Library(problem))),
    }
}

/// Reads the config file next.
fn configuring(input: Input, target: Target) -> Step {
    let cmd = Cmd::Read(input.config.clone());
    ask(Model::Config { input, target }, cmd)
}

/// The config file read; `.npmrc` next when a scope is to be routed.
fn configured(input: Input, target: Target, text: Read) -> Step {
    let doc = text
        .map_err(Error::from)
        .and_then(|text| ConfigDoc::parse(&input.config, &text.unwrap_or_default()));
    match (doc, &target) {
        (Ok(doc), Target::Registry { route: Some(_), .. }) => {
            let cmd = Cmd::Read(config_dir(&input.config).join(".npmrc"));
            ask(Model::Npmrc { input, target, doc }, cmd)
        }
        (Ok(doc), Target::Registry { route: None, .. } | Target::Path { .. }) => {
            gathering(Plan { input, target, doc, npmrc: None })
        }
        (Err(error), _) => Next::Done(Err(error)),
    }
}

/// Gathers next, with the `.npmrc` whose `text` is read and the
/// `@scope:registry=url` line of the target appended, unless it has the line.
fn routed(plan: Plan, text: &str) -> Step {
    let Target::Registry { route: Some(Route { scope, url }), .. } = &plan.target else {
        return gathering(plan);
    };
    let line = format!("{scope}:registry={}", url.as_str());
    let separator = if text.is_empty() || text.ends_with('\n') { "" } else { "\n" };
    let at = config_dir(&plan.input.config).join(".npmrc");
    let npmrc = (!text.lines().any(|existing| existing.trim() == line))
        .then(|| Write { path: at, text: format!("{text}{separator}{line}\n") });
    gathering(Plan { npmrc, ..plan })
}

/// Gathers the roots of the config file, the new library's included.
fn gathering(plan: Plan) -> Step {
    let extra = match &plan.target {
        Target::Path { path, .. } => Some(path.clone()),
        Target::Registry { .. } => None,
    };
    let next = project::gather(&plan.doc, config_dir(&plan.input.config), extra);
    gathered(plan, next)
}

/// `next` of the gathering, as a step of `sofi add`.
fn gathered(plan: Plan, next: Next<Gathering, (Roots, Routes), Error>) -> Step {
    match next {
        Next::Run { model, say, cmd } => {
            Next::Run { model: Model::Gathering { plan, gathering: model }, say, cmd }
        }
        Next::Done(Ok((roots, routes))) => match asked(&plan, roots) {
            Ok(roots) => resolve(plan, roots, routes),
            Err(error) => Next::Done(Err(error)),
        },
        Next::Done(Err(error)) => Next::Done(Err(error)),
    }
}

/// The roots to resolve: the config file's, with the entry of the package
/// added replaced by its new ask.
fn asked(plan: &Plan, roots: Roots) -> Result<Roots, Error> {
    let (name, wanted) = match &plan.target {
        Target::Registry { name, range, .. } => {
            let range = range.clone().or_else(|| entry_range(&plan.doc, name));
            let range = range.as_deref().unwrap_or("*");
            (name.as_str(), Some(project::root(name.as_str(), range, Requester::Root)?))
        }
        Target::Path { name, .. } => (name.as_str(), None),
    };
    Ok(roots
        .into_iter()
        .filter(|(root, ask)| root.as_str() != name || ask.by != Requester::Root)
        .chain(wanted)
        .collect())
}

/// The range the config file's entry `name` has.
fn entry_range(doc: &ConfigDoc, name: &PackageName) -> Option<String> {
    doc.dependencies().into_iter().find_map(|(entry, source)| match source {
        Source::Range(range) if entry == name.as_str() => Some(range),
        Source::Range(_) | Source::Path(_) | Source::Neither => None,
    })
}

/// Resolves `roots` preferring the stored pins, but for a package asked with
/// a range (audit 10); a routed scope goes to its new registry already.
fn resolve(plan: Plan, roots: Roots, routes: Routes) -> Step {
    let routes = match &plan.target {
        Target::Registry { route: Some(Route { scope, url }), .. } => {
            routes.routed(scope, url.clone())
        }
        Target::Registry { route: None, .. } | Target::Path { .. } => routes,
    };
    let moving = match &plan.target {
        Target::Registry { name, range: Some(_), .. } => Some(name),
        Target::Registry { range: None, .. } | Target::Path { .. } => None,
    };
    let prefer = project::versions(
        &plan.doc.pins().into_iter().filter(|(name, _)| Some(name) != moving).collect(),
    );
    let next =
        project::resolving(Resolving { roots, prefer, routes, known: Packuments::default() });
    resolved(plan, next)
}

/// `next` of the resolution, as a step of `sofi add`.
fn resolved(plan: Plan, next: Next<Asked, (Resolution, Routes), Error>) -> Step {
    match next {
        Next::Run { model, say, cmd } => {
            Next::Run { model: Model::Resolving { plan, asked: model }, say, cmd }
        }
        Next::Done(Ok((resolution, routes))) => match finish(plan, &resolution) {
            Ok((finish, pins)) => installing(finish, fetch::install(routes, &fetch::pinned(&pins))),
            Err(error) => Next::Done(Err(error)),
        },
        Next::Done(Err(error)) => Next::Done(Err(error)),
    }
}

/// What the run writes and says once the pins of `resolution` are installed,
/// and those pins; a pin whose tarball changed stops it unless accepted.
fn finish(
    plan: Plan,
    resolution: &Resolution,
) -> Result<(Finish, BTreeMap<PackageName, Pin>), Error> {
    let Plan { input, target, doc, npmrc } = plan;
    let stored = doc.pins();
    let pins = resolution.pins();
    let accepted = project::tarball_changes(&stored, &pins, input.change)?;
    let library = match &target {
        Target::Path { path, .. } => Some(PathBuf::from(path)),
        Target::Registry { .. } => None,
    };
    let package = match &target {
        Target::Registry { name, .. } => {
            pins.get(name).map(|pin| Package { name: name.clone(), pin: pin.clone() })
        }
        Target::Path { .. } => None,
    };
    let (name, source, note) = entry(target, &doc, resolution)?;
    let report =
        project::changes(&project::versions(&stored), &pins).into_iter().chain(note).collect();
    let kind = Kind::Library { backend: input.backend, output: input.output };
    let finish = Finish {
        config: input.config,
        doc,
        pins: pins.clone(),
        edit: Edit { name, source, kind },
        given: input.given,
        npmrc,
        accepted,
        report,
        library,
        package,
    };
    Ok((finish, pins))
}

/// The name and source of the entry `target` writes, and the note to print:
/// a registry entry keeps its range, else gets `^` and the version picked.
fn entry(
    target: Target,
    doc: &ConfigDoc,
    resolution: &Resolution,
) -> Result<(String, Source, Option<String>), Error> {
    match target {
        Target::Registry { name, range, .. } => {
            let picked =
                resolution.get(&name).ok_or_else(|| Error::Unresolved(name.to_string()))?;
            let existing = entry_range(doc, &name);
            let version =
                range.or_else(|| existing.is_none().then(|| format!("^{}", picked.version)));
            Ok((name.to_string(), version.map_or(Source::Neither, Source::Range), None))
        }
        Target::Path { name, path } => {
            let note = format!("+ {name} (path {path})");
            Ok((name, Source::Path(path), Some(note)))
        }
    }
}

/// `next` of the installs, as a step of `sofi add`; a registry package is
/// read once installed.
fn installing(finish: Finish, next: Next<Installs, Tally, Error>) -> Step {
    match next {
        Next::Run { model, say, cmd } => {
            Next::Run { model: Model::Installing { finish, installs: model }, say, cmd }
        }
        Next::Done(Ok(tally)) => installed(finish, tally),
        Next::Done(Err(error)) => Next::Done(Err(error)),
    }
}

/// The installs are done: a registry package is read to tell a library from a
/// script, a path library is a library.
fn installed(finish: Finish, tally: Tally) -> Step {
    if let Some(package) = finish.package.clone() {
        ask(Model::Classifying { finish, tally }, Cmd::ReadPackageJson(package))
    } else {
        let kind = finish.edit.kind.clone();
        Next::Done(view(finish, tally, kind))
    }
}

/// The package.json `text` of the added package read: a package without
/// `customElements` is a script, which `--backend` and `--output` cannot ask
/// code of.
fn classified(finish: Finish, tally: Tally, text: Read) -> Step {
    let name = finish.edit.name.clone();
    let text = package_json_text(text, PathBuf::from(&name).join("package.json"));
    let asks_code = finish.doc.output_of(&name).is_some();
    let kind = text.map_err(Error::Library).and_then(|text| {
        match (&finish.edit.kind, super::package_field(Some(&text), &["customElements"])) {
            (kind, Some(_)) => Ok(kind.clone()),
            // The entry already asks for code, which the new version cannot give.
            (Kind::Library { .. }, None) if asks_code => Err(Error::ScriptWithOutput(name)),
            (Kind::Library { backend: None, output: None }, None) => Ok(Kind::Script),
            (Kind::Library { .. }, None) if finish.given == Given::Prompts => Ok(Kind::Script),
            (Kind::Library { .. } | Kind::Script, None) => Err(Error::ScriptWithCode(name)),
        }
    });
    Next::Done(kind.and_then(|kind| view(finish, tally, kind)))
}

/// The files, then the install summary, the accepted tarball changes, a line
/// per pin new or moved, and what the entry of `kind` is for.
fn view(finish: Finish, tally: Tally, kind: Kind) -> Result<Outcome<Added>, Error> {
    let Finish { config, doc, pins, edit, npmrc, accepted, report, library, .. } = finish;
    let note = (kind == Kind::Script).then(|| {
        format!(
            "{} has no customElements: pinned for vendoring, no Rust generated; run `sofi vendor <dir>` to copy it",
            edit.name
        )
    });
    let text = doc.with_dependency(&Edit { kind: kind.clone(), ..edit })?.with_pins(&pins).text();
    // `.npmrc` goes last: a failed write of it leaves an entry the next run explains.
    let writes = [Write { path: config, text }].into_iter().chain(npmrc).collect();
    let installs = fetch::view(&Label::Pins, tally).say;
    Ok(Outcome {
        writes,
        say: installs.into_iter().chain(accepted).chain(report).chain(note).collect(),
        done: Added { library, kind },
    })
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::*;
    use crate::dependencies::{
        program::{
            feed,
            fixtures::{Fallible, ICONS, LIT, packument, pin},
        },
        registry::{self, Packument},
    };

    fn lit() -> Fallible<Packument> {
        packument(LIT, "lit", &RegistryUrl::npmjs())
    }

    fn acme() -> Fallible<RegistryUrl> {
        Ok(RegistryUrl::parse("https://npm.acme.dev")?)
    }

    fn package(name: &str, pin: Pin) -> Fallible<Package> {
        Ok(Package { name: PackageName::parse(name)?, pin })
    }

    /// A config file with lit `^3.0.0`, pinned at `version` with `integrity`.
    fn lit_pinned(version: &str, integrity: &Pin) -> String {
        format!(
            "[dependencies]\nlit = {{ version = \"^3.0.0\", output = \"src/lit.rs\" }}\n\n[pins]\nlit = {{ version = \"{version}\", integrity = \"{}\" }}\n",
            integrity.integrity.as_str()
        )
    }

    fn input(spec: &str) -> Fallible<Input> {
        Ok(Input {
            spec: parse_spec(spec)?,
            backend: None,
            output: None,
            given: Given::Flags,
            registry: None,
            config: "sofi.toml".into(),
            change: TarballChange::Refuse,
        })
    }

    fn read(text: &str) -> Msg {
        Msg::Read(Ok(Some(text.to_owned())))
    }

    /// The package.json of a library, and of a script (htmx).
    const LIBRARY: &str = r#"{"name": "lit", "customElements": "cem.json"}"#;
    const SCRIPT: &str = r#"{"name": "lit", "main": "lit.js"}"#;

    const LIBRARY_KIND: Kind = Kind::Library { backend: None, output: None };

    fn missing() -> Msg {
        Msg::Read(Ok(None))
    }

    fn routes() -> Msg {
        Msg::Npmrc(Ok(Routes::default()))
    }

    /// How a run ended: its outcome, or its error's text.
    fn ended(next: Step) -> Fallible<Result<Outcome<Added>, String>> {
        Ok(next.step().err().ok_or("still running")?.map_err(|error| error.to_string()))
    }

    /// The files an outcome writes, by path.
    fn written(outcome: &Outcome<Added>) -> Vec<PathBuf> {
        outcome.writes.iter().map(|write| write.path.clone()).collect()
    }

    #[rstest]
    #[case("lit@^3", Ok(Spec::Registry("lit".into(), Some("^3".into()))))]
    #[case("@acme/ui-kit@~1.0.0", Ok(Spec::Registry("@acme/ui-kit".into(), Some("~1.0.0".into()))))]
    #[case("@acme/icons", Ok(Spec::Registry("@acme/icons".into(), None)))]
    #[case("lit", Ok(Spec::Registry("lit".into(), None)))]
    #[case("../ui", Ok(Spec::Path("../ui".into())))]
    #[case("", Err(": no package name".to_owned()))]
    fn a_spec_splits_at_the_last_at_sign_but_not_a_scope(
        #[case] text: &str,
        #[case] spec: Result<Spec, String>,
    ) {
        assert_eq!(parse_spec(text), spec);
    }

    #[test]
    fn a_bare_name_without_a_package_json_is_a_registry_package() -> Fallible<()> {
        let lit = lit()?;
        let (cmds, next) = feed::<Add>(
            input("lit")?,
            vec![
                missing(),
                missing(),
                routes(),
                Msg::Packument(Ok(lit.clone())),
                Msg::Cached(true),
                read(LIBRARY),
            ],
        );
        assert_eq!(
            cmds,
            [
                Cmd::Read("./lit/package.json".into()),
                Cmd::Read("sofi.toml".into()),
                Cmd::LoadNpmrc(".".into()),
                Cmd::Packument { name: PackageName::parse("lit")?, registry: RegistryUrl::npmjs() },
                Cmd::Cached(package("lit", pin(&lit, "3.3.1")?)?),
                Cmd::ReadPackageJson(package("lit", pin(&lit, "3.3.1")?)?),
            ]
        );
        let outcome = ended(next)?;
        assert_eq!(outcome.as_ref().map(written), Ok(vec![PathBuf::from("sofi.toml")]));
        assert_eq!(
            outcome.as_ref().map(|outcome| &outcome.done),
            Ok(&Added { library: None, kind: LIBRARY_KIND })
        );
        assert_eq!(
            outcome.map(|outcome| outcome.say),
            Ok(vec!["[pins]: 0 fetched, 1 already cached".to_owned(), "+ lit 3.3.1".to_owned()])
        );
        Ok(())
    }

    /// `lit` added as `spec` with `script`'s package.json, which has no `customElements`.
    fn lit_without_elements(input: Input) -> Fallible<Step> {
        let (_, next) = feed::<Add>(
            input,
            vec![missing(), routes(), Msg::Packument(Ok(lit()?)), Msg::Cached(true), read(SCRIPT)],
        );
        Ok(next)
    }

    #[test]
    fn a_package_without_custom_elements_is_pinned_as_a_script() -> Fallible<()> {
        let outcome = ended(lit_without_elements(input("lit@^3")?)?)?;
        assert_eq!(
            outcome.as_ref().map(|outcome| outcome.writes.first().map(|write| write.text.clone())),
            Ok(Some("[dependencies]\nlit = \"^3\"\n\n[pins]\nlit = { version = \"3.3.1\", integrity = \"sha512-RH8URD15aboikXyE9ua468rbg5v1RSecCMC8sS9rqdFk/PIJjD0MwJU5V4Du8b+5gweSXx9xUKufVofNzxP4vg==\" }\n".to_owned()))
        );
        assert_eq!(outcome.as_ref().map(|outcome| outcome.done.kind.clone()), Ok(Kind::Script));
        assert_eq!(
            outcome.map(|outcome| outcome.say.last().cloned()),
            Ok(Some("lit has no customElements: pinned for vendoring, no Rust generated; run `sofi vendor <dir>` to copy it".to_owned()))
        );
        Ok(())
    }

    #[test]
    fn code_flags_on_a_script_are_refused_but_init_answers_are_not() -> Fallible<()> {
        let flagged = Input { output: Some("src/lit.rs".to_owned()), ..input("lit@^3")? };
        let error = lit_without_elements(flagged)?.step().err().ok_or("still running")?.err();
        assert_eq!(
            error.as_ref().map(Error::to_string).as_deref(),
            Some("lit has no customElements, so there is no Rust to generate")
        );
        assert_eq!(
            error.and_then(|error| error.help()).as_deref(),
            Some("drop --backend and --output to vendor it")
        );
        let answered = Input {
            output: Some("src/lit.rs".to_owned()),
            given: Given::Prompts,
            ..input("lit@^3")?
        };
        assert_eq!(
            ended(lit_without_elements(answered)?)?.map(|outcome| outcome.done.kind),
            Ok(Kind::Script)
        );
        Ok(())
    }

    #[test]
    fn a_path_library_is_done_with_its_folder() -> Fallible<()> {
        let kit = r#"{"name": "kit", "version": "1.0.0", "customElements": "cem.json"}"#;
        let (_, next) =
            feed::<Add>(input("../kit")?, vec![read(kit), missing(), read(kit), routes()]);
        assert_eq!(
            ended(next)?.map(|outcome| outcome.done),
            Ok(Added { library: Some("../kit".into()), kind: LIBRARY_KIND })
        );
        Ok(())
    }

    #[test]
    fn a_path_library_is_named_then_resolved_with_what_it_asks() -> Fallible<()> {
        let kit = r#"{"name": "kit", "version": "1.0.0", "customElements": "cem.json", "dependencies": {"lit": "^9.0.0"}}"#;
        let (cmds, next) = feed::<Add>(
            input("../kit")?,
            vec![read(kit), missing(), read(kit), routes(), Msg::Packument(Ok(lit()?))],
        );
        assert_eq!(
            cmds,
            [
                Cmd::Read("./../kit/package.json".into()),
                Cmd::Read("sofi.toml".into()),
                Cmd::Read("./../kit/package.json".into()),
                Cmd::LoadNpmrc(".".into()),
                Cmd::Packument { name: PackageName::parse("lit")?, registry: RegistryUrl::npmjs() },
            ]
        );
        assert_eq!(
            ended(next)?.map(|outcome| outcome.say),
            Err("no version of lit satisfies ^9.0.0 (asked by kit@1.0.0 (path ../kit))".to_owned())
        );
        Ok(())
    }

    #[test]
    fn the_stored_pins_are_kept_when_they_fit() -> Fallible<()> {
        let (lit, icons) = (lit()?, packument(ICONS, "@acme/icons", &RegistryUrl::npmjs())?);
        let config = lit_pinned("3.0.0", &pin(&lit, "3.0.0")?);
        let (_, next) = feed::<Add>(
            input("@acme/icons@^1.0.0")?,
            vec![
                read(&config),
                routes(),
                Msg::Packument(Ok(icons)),
                Msg::Packument(Ok(lit)),
                Msg::Cached(true),
                Msg::Cached(true),
                read(LIBRARY),
            ],
        );
        assert_eq!(
            ended(next)?.map(|outcome| outcome.say),
            Ok(vec![
                "[pins]: 0 fetched, 2 already cached".to_owned(),
                "+ @acme/icons 1.2.0".to_owned()
            ])
        );
        Ok(())
    }

    #[test]
    fn a_pin_whose_tarball_changed_stops_before_any_write() -> Fallible<()> {
        let lit = lit()?;
        let config = lit_pinned("3.3.1", &pin(&lit, "3.0.0")?);
        let (cmds, next) = feed::<Add>(
            input("lit@^3.3.0")?,
            vec![read(&config), routes(), Msg::Packument(Ok(lit))],
        );
        assert_eq!(cmds.len(), 3);
        assert_eq!(
            ended(next)?.map(|outcome| outcome.writes),
            Err("registry changed the tarball of lit@3.3.1; check it, then rerun with --accept-tarball-change".to_owned())
        );
        Ok(())
    }

    #[test]
    fn a_routed_scope_is_asked_at_its_registry_and_npmrc_is_written_last() -> Fallible<()> {
        let icons = packument(ICONS, "@acme/icons", &acme()?)?;
        let (cmds, next) = feed::<Add>(
            Input { registry: Some(acme()?), ..input("@acme/icons@^1.0.0")? },
            vec![
                missing(),
                read("registry=https://registry.npmjs.org/"),
                routes(),
                Msg::Packument(Ok(icons.clone())),
                Msg::Cached(true),
                read(LIBRARY),
            ],
        );
        assert_eq!(
            cmds,
            [
                Cmd::Read("sofi.toml".into()),
                Cmd::Read("./.npmrc".into()),
                Cmd::LoadNpmrc(".".into()),
                Cmd::Packument { name: PackageName::parse("@acme/icons")?, registry: acme()? },
                Cmd::Cached(package("@acme/icons", pin(&icons, "1.2.0")?)?),
                Cmd::ReadPackageJson(package("@acme/icons", pin(&icons, "1.2.0")?)?),
            ]
        );
        let outcome = ended(next)?;
        assert_eq!(
            outcome.as_ref().map(written),
            Ok(vec![PathBuf::from("sofi.toml"), PathBuf::from("./.npmrc")])
        );
        assert_eq!(
            outcome.map(|outcome| outcome.writes.last().map(|write| write.text.clone())),
            Ok(Some(
                "registry=https://registry.npmjs.org/\n@acme:registry=https://npm.acme.dev\n"
                    .to_owned()
            ))
        );
        Ok(())
    }

    #[test]
    fn a_pin_that_does_not_parse_stops_before_any_write() -> Fallible<()> {
        let config = "[dependencies]\nlit = \"^3\"\n\n[pins]\nother = { version = \"1.0.0\", integrity = \"sha1-abc\" }\n";
        let (cmds, next) = feed::<Add>(input("lit@^3")?, vec![read(config), routes()]);
        assert_eq!(cmds.len(), 1);
        let error = ended(next)?.map(|outcome| outcome.writes).err().ok_or("it wrote")?;
        assert!(error.starts_with("sofi.toml: line 5: "), "{error}");
        Ok(())
    }

    #[test]
    fn a_library_that_became_a_script_keeps_its_output_and_says_what_to_do() -> Fallible<()> {
        let lit = lit()?;
        let config = lit_pinned("3.3.1", &pin(&lit, "3.3.1")?);
        let (_, next) = feed::<Add>(
            input("lit@^3.3.0")?,
            vec![read(&config), routes(), Msg::Packument(Ok(lit)), Msg::Cached(true), read(SCRIPT)],
        );
        let error = next.step().err().ok_or("still running")?.err();
        assert_eq!(
            error.as_ref().map(Error::to_string).as_deref(),
            Some("lit has no customElements, so there is no Rust to generate")
        );
        assert!(
            error
                .and_then(|error| error.help())
                .is_some_and(|help| help.contains("remove `output`"))
        );
        Ok(())
    }

    #[test]
    fn an_unknown_package_is_a_registry_not_found() -> Fallible<()> {
        let lit = PackageName::parse("lit")?;
        let not_found = registry::answer(&RegistryUrl::npmjs(), &lit, 404, Ok(Vec::new()));
        let (_, next) =
            feed::<Add>(input("lit@^3")?, vec![missing(), routes(), Msg::Packument(not_found)]);
        assert_eq!(
            ended(next)?.map(|outcome| outcome.say),
            Err("package lit was not found on registry.npmjs.org".to_owned())
        );
        Ok(())
    }
}

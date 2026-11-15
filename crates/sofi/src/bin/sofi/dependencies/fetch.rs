//! `sofi fetch` as a pure core: the packages of `[pins]`, or those a
//! package-lock.json names, into the cache, through the shell's requests.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use super::{
    config_file::{self, Pin, Problem},
    npmrc::Routes,
    program::{Cmd, Error, Failure, Installed, Msg, Next, Outcome, Package, Program},
    project::config_dir,
    registry::{self, Packument},
    types::{Integrity, PackageName, ParseError, TarballUrl, Version},
};

/// What `sofi fetch` installs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Input {
    /// The `[pins]` of the config file.
    Pins { config: PathBuf },
    /// What the package-lock.json nearest above the manifest names.
    Lock { manifest: PathBuf },
}

/// A package to install.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Todo {
    /// A pin: its tarball URL comes from the registry when it is not cached.
    Pinned(Package),
    /// A lock entry, whose tarball URL is known.
    Located(Package, TarballUrl),
}

/// Packages being installed, one at a time.
#[derive(Debug)]
pub(crate) struct Installs {
    routes: Routes,
    todo: Vec<Todo>,
    current: Current,
    tally: Tally,
}

/// The package asked about, and what was asked.
#[derive(Debug)]
enum Current {
    /// Whether it is cached.
    Checking(Package),
    /// Its packument, for the tarball URL.
    Locating(Package),
    /// Its install.
    Downloading(Package),
}

/// What the installs did.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct Tally {
    pub(crate) fetched: usize,
    pub(crate) cached: usize,
    /// The lines of the last install, which no request carried out yet.
    pub(crate) report: Vec<String>,
}

/// Installs `todo` with the registries of `routes`.
pub(crate) fn install(routes: Routes, todo: &[Todo]) -> Next<Installs, Tally, Error> {
    next_install(routes, todo, Tally::default())
}

/// The request for the first of `todo`, carrying the lines of `tally`; done
/// when nothing is left.
fn next_install(routes: Routes, todo: &[Todo], tally: Tally) -> Next<Installs, Tally, Error> {
    match todo.split_first() {
        None => Next::Done(Ok(tally)),
        Some((first, rest)) => {
            let (current, cmd) = first_request(first.clone());
            Next::Run {
                model: Installs {
                    routes,
                    todo: rest.to_vec(),
                    current,
                    tally: Tally { report: Vec::new(), ..tally },
                },
                say: tally.report,
                cmd,
            }
        }
    }
}

/// What is asked first about `todo`.
fn first_request(todo: Todo) -> (Current, Cmd) {
    match todo {
        Todo::Pinned(package) => (Current::Checking(package.clone()), Cmd::Cached(package)),
        Todo::Located(package, tarball) => {
            (Current::Downloading(package.clone()), Cmd::Install { package, tarball })
        }
    }
}

/// The request `cmd` about the `current` package, the rest staying as it is.
fn asking(
    routes: Routes,
    todo: Vec<Todo>,
    tally: Tally,
    (current, cmd): (Current, Cmd),
) -> Next<Installs, Tally, Error> {
    Next::Run { model: Installs { routes, todo, current, tally }, say: Vec::new(), cmd }
}

/// The next step of `model` once `msg` answers its request; says `fetched
/// name@version` for each package downloaded.
pub(crate) fn installed(model: Installs, msg: Msg) -> Next<Installs, Tally, Error> {
    let Installs { routes, todo, current, tally } = model;
    match (current, msg) {
        (Current::Checking(_), Msg::Cached(true))
        | (Current::Downloading(_), Msg::Installed(Ok(Installed::AlreadyCached))) => {
            next_install(routes, &todo, Tally { cached: tally.cached + 1, ..tally })
        }
        (Current::Checking(package), Msg::Cached(false)) => {
            let cmd = Cmd::Packument {
                name: package.name.clone(),
                registry: routes.registry_for(&package.name),
            };
            asking(routes, todo, tally, (Current::Locating(package), cmd))
        }
        (Current::Locating(package), Msg::Packument(answer)) => {
            let tarball = tarball_of(&routes, &package, answer);
            downloading(routes, todo, tally, (package, tarball))
        }
        (Current::Downloading(package), Msg::Installed(Ok(Installed::Downloaded))) => {
            let line = format!("fetched {} {}", package.name, package.pin.version);
            let report = tally.report.into_iter().chain([line]).collect();
            next_install(routes, &todo, Tally { fetched: tally.fetched + 1, report, ..tally })
        }
        (Current::Downloading(package), Msg::Installed(Err(source))) => {
            Next::Done(Err(Error::Download {
                name: package.name,
                version: package.pin.version,
                source: Box::new(source),
            }))
        }
        (_, _) => Next::Done(Err(Error::Internal { step: "an install" })),
    }
}

/// The install of `package` from its `tarball`, once the registry named it.
fn downloading(
    routes: Routes,
    todo: Vec<Todo>,
    tally: Tally,
    (package, tarball): (Package, Result<TarballUrl, Error>),
) -> Next<Installs, Tally, Error> {
    match tarball {
        Ok(tarball) => {
            let cmd = Cmd::Install { package: package.clone(), tarball };
            asking(routes, todo, tally, (Current::Downloading(package), cmd))
        }
        Err(error) => Next::Done(Err(error)),
    }
}

/// The tarball URL of the pinned `package` in the registry's `answer`.
fn tarball_of(
    routes: &Routes,
    package: &Package,
    answer: Result<Packument, registry::Error>,
) -> Result<TarballUrl, Error> {
    let host = routes.registry_for(&package.name).host().to_owned();
    answer
        .map_err(|error| match package.name.scope().filter(|_| !routes.is_routed(&package.name)) {
            Some(scope) => error.unrouted(scope),
            None => error,
        })
        .and_then(|packument| {
            packument
                .releases
                .get(&package.pin.version)
                .map(|release| release.tarball.clone())
                .ok_or(registry::Error::NoRelease {
                    host,
                    name: package.name.clone(),
                    version: package.pin.version.clone(),
                })
        })
        .map_err(|source| Error::Download {
            name: package.name.clone(),
            version: package.pin.version.clone(),
            source: Box::new(source),
        })
}

/// The packages of `pins`.
pub(crate) fn pinned(pins: &BTreeMap<PackageName, Pin>) -> Vec<Todo> {
    pins.iter()
        .map(|(name, pin)| Todo::Pinned(Package { name: name.clone(), pin: pin.clone() }))
        .collect()
}

/// The packages of a lockfileVersion 2 or 3 lock to install: every entry of
/// `packages` but the root and the dev-only ones, each with its tarball URL or
/// why that URL is refused; an entry without a sha512 integrity is an error.
// shortcut: an entry without a package name, `version`, `resolved` or
// `integrity` (a link, a git dependency) is skipped; upgrade when a library
// depends on one.
pub(crate) fn locked(lock: &serde_json::Value) -> Vec<Result<Locked, Error>> {
    lock.get("packages")
        .and_then(serde_json::Value::as_object)
        .into_iter()
        .flatten()
        .filter(|(_, entry)| entry.get("dev") != Some(&serde_json::Value::Bool(true)))
        .filter_map(|(key, entry)| lock_entry(key, entry))
        .collect()
}

/// A package of a lock, with its tarball URL or why that URL is refused.
pub(crate) type Locked = (Package, Result<TarballUrl, ParseError>);

/// The lock entry `entry` under `key`, unless it lacks a part.
fn lock_entry(key: &str, entry: &serde_json::Value) -> Option<Result<Locked, Error>> {
    let text = |field: &str| entry.get(field)?.as_str();
    let name = PackageName::try_from(key.rsplit_once("node_modules/")?.1).ok()?;
    let version = Version::parse(text("version")?).ok()?;
    let tarball = TarballUrl::try_from(text("resolved")?);
    // A weaker digest would weaken the check, so the entry fails instead.
    let integrity = Integrity::try_from(text("integrity")?).map_err(|source| Error::LockEntry {
        name: name.clone(),
        version: version.clone(),
        source,
    });
    Some(integrity.map(|integrity| (Package { name, pin: Pin { version, integrity } }, tarball)))
}

/// The packages of `lock` to install, unless one has a refused tarball URL or
/// integrity.
fn lock_todo(lock: &serde_json::Value) -> Result<Vec<Todo>, Error> {
    locked(lock)
        .into_iter()
        .map(|entry| {
            let (package, tarball) = entry?;
            match tarball {
                Ok(tarball) => Ok(Todo::Located(package, tarball)),
                Err(source) => Err(Error::LockEntry {
                    name: package.name,
                    version: package.pin.version,
                    source,
                }),
            }
        })
        .collect()
}

/// `sofi fetch`.
pub(crate) struct Fetch;

/// Where a run of `sofi fetch` is.
#[derive(Debug)]
pub(crate) enum Model {
    /// Reading the config file.
    Config {
        config: PathBuf,
    },
    /// Checking the name of each path library, as `sofi gen` does.
    Libraries(Libraries),
    FindingLock {
        manifest: PathBuf,
    },
    /// Reading the lock.
    Lock {
        lock: PathBuf,
    },
    /// Loading `.npmrc`.
    Npmrc {
        label: Label,
        todo: Vec<Todo>,
    },
    Installing {
        label: Label,
        installs: Installs,
    },
}

/// The path libraries of a config file left to check, its pins, and the
/// problems found so far.
#[derive(Debug)]
pub(crate) struct Libraries {
    config: PathBuf,
    left: Vec<(String, PathBuf)>,
    pins: BTreeMap<PackageName, Pin>,
    problems: Vec<Problem>,
}

/// What the summary line names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Label {
    Pins,
    Lock(PathBuf),
}

impl Program for Fetch {
    type Input = Input;
    type Model = Model;
    type Done = ();
    type Error = Error;

    fn init(input: Input) -> Next<Model, Outcome<()>, Error> {
        match input {
            Input::Pins { config } => Next::Run {
                model: Model::Config { config: config.clone() },
                say: Vec::new(),
                cmd: Cmd::Read(config),
            },
            Input::Lock { manifest } => Next::Run {
                model: Model::FindingLock { manifest: manifest.clone() },
                say: Vec::new(),
                cmd: Cmd::FindLock(manifest),
            },
        }
    }

    fn update(model: Model, msg: Msg) -> Next<Model, Outcome<()>, Error> {
        answered(model, msg)
    }
}

/// The next step of `sofi fetch` once `msg` answers the request of `model`.
fn answered(model: Model, msg: Msg) -> Next<Model, Outcome<()>, Error> {
    match (model, msg) {
        (Model::Config { config }, Msg::Read(text)) => configured(config, text),
        (Model::Libraries(libraries), Msg::Read(text)) => library_read(libraries, text),
        (Model::FindingLock { manifest }, Msg::Lock(found)) => lock_found(&manifest, found),
        (Model::Lock { lock }, Msg::Read(text)) => lock_read(&lock, text),
        (Model::Npmrc { label, todo }, Msg::Npmrc(routes)) => match routes {
            Ok(routes) => installing(label, install(routes, &todo)),
            Err(error) => Next::Done(Err(error.into())),
        },
        (Model::Installing { label, installs }, msg) => installing(label, installed(installs, msg)),
        (_, _) => Next::Done(Err(Error::Internal { step: "sofi fetch" })),
    }
}

/// The text of the file at `path` that `answer` brings.
fn present(path: &Path, answer: Result<Option<String>, Failure>) -> Result<String, Error> {
    answer?.ok_or_else(|| Error::Missing { path: path.to_owned() })
}

/// The config file read: its path libraries to check, or its problems.
fn configured(
    config: PathBuf,
    text: Result<Option<String>, Failure>,
) -> Next<Model, Outcome<()>, Error> {
    match present(&config, text)
        .and_then(|text| config_file::fetch_entries(&config, &text).map_err(Error::Problems))
    {
        Ok((left, pins)) => next_library(Libraries { config, left, pins, problems: Vec::new() }),
        Err(error) => Next::Done(Err(error)),
    }
}

/// The read of the next library's package.json, else `.npmrc` once every
/// library checked out.
fn next_library(libraries: Libraries) -> Next<Model, Outcome<()>, Error> {
    match libraries.left.first().map(|(_, library)| library.join("package.json")) {
        Some(package_json) => Next::Run {
            model: Model::Libraries(libraries),
            say: Vec::new(),
            cmd: Cmd::Read(package_json),
        },
        None if libraries.problems.is_empty() => {
            loading(Label::Pins, config_dir(&libraries.config).to_owned(), pinned(&libraries.pins))
        }
        None => Next::Done(Err(Error::Problems(libraries.problems))),
    }
}

/// The first library of `libraries` checked against its package.json `text`.
fn library_read(
    libraries: Libraries,
    text: Result<Option<String>, Failure>,
) -> Next<Model, Outcome<()>, Error> {
    let Libraries { config, left, pins, problems } = libraries;
    match left.split_first() {
        Some(((name, library), rest)) => next_library(Libraries {
            problems: problems
                .into_iter()
                .chain(named(&config, name, library, text).err())
                .collect(),
            left: rest.to_vec(),
            config,
            pins,
        }),
        None => Next::Done(Err(Error::Internal { step: "a library check" })),
    }
}

/// Whether the package.json `text` of `library` names it `name`, the key of
/// its entry in `config`.
fn named(
    config: &Path,
    name: &str,
    library: &Path,
    text: Result<Option<String>, Failure>,
) -> Result<(), Problem> {
    let path = library.join("package.json");
    text.map_err(Problem::File)
        .and_then(|text| text.ok_or_else(|| Problem::Missing { path: path.clone() }))
        .and_then(|text| config_file::library_name(&path, &text))
        .and_then(|found| {
            (found == name).then_some(()).ok_or_else(|| Problem::NameMismatch {
                name: name.to_owned(),
                path,
                found,
            })
        })
        .map_err(|problem| Problem::Entry {
            path: config.to_owned(),
            name: name.to_owned(),
            problem: Box::new(problem),
        })
}

/// The lock found above `manifest`, read next.
fn lock_found(
    manifest: &Path,
    found: Result<Option<PathBuf>, Failure>,
) -> Next<Model, Outcome<()>, Error> {
    match found {
        Ok(Some(lock)) => Next::Run {
            model: Model::Lock { lock: lock.clone() },
            say: Vec::new(),
            cmd: Cmd::Read(lock),
        },
        Ok(None) => Next::Done(Err(Error::NoLock {
            dir: manifest.parent().unwrap_or_else(|| Path::new("")).to_owned(),
        })),
        Err(failure) => Next::Done(Err(failure.into())),
    }
}

/// The packages of the lock read, after `.npmrc`.
fn lock_read(
    lock: &Path,
    text: Result<Option<String>, Failure>,
) -> Next<Model, Outcome<()>, Error> {
    let todo = present(lock, text)
        .and_then(|text| {
            serde_json::from_str::<serde_json::Value>(&text)
                .map_err(|source| Error::LockSyntax { path: lock.to_owned(), source })
        })
        .and_then(|value| lock_todo(&value));
    match todo {
        Ok(todo) => loading(Label::Lock(lock.to_owned()), config_dir(lock).to_owned(), todo),
        Err(error) => Next::Done(Err(error)),
    }
}

/// Loads the `.npmrc` of `dir`, then installs `todo`.
pub(crate) fn loading(
    label: Label,
    dir: PathBuf,
    todo: Vec<Todo>,
) -> Next<Model, Outcome<()>, Error> {
    Next::Run { model: Model::Npmrc { label, todo }, say: Vec::new(), cmd: Cmd::LoadNpmrc(dir) }
}

/// `next` of the installs, as a step of `sofi fetch`.
fn installing(label: Label, next: Next<Installs, Tally, Error>) -> Next<Model, Outcome<()>, Error> {
    match next {
        Next::Run { model, say, cmd } => {
            Next::Run { model: Model::Installing { label, installs: model }, say, cmd }
        }
        Next::Done(result) => Next::Done(result.map(|tally| view(&label, tally))),
    }
}

/// The lines of the last install and the summary: `[pins]: 1 fetched, 2
/// already cached`, none for no pins; for a lock, its path.
pub(crate) fn view(label: &Label, tally: Tally) -> Outcome<()> {
    let summary = format!("{} fetched, {} already cached", tally.fetched, tally.cached);
    let line = match label {
        Label::Pins => (tally.fetched + tally.cached > 0).then(|| format!("[pins]: {summary}")),
        Label::Lock(lock) => Some(format!("{}: {summary}", lock.display())),
    };
    Outcome { writes: Vec::new(), say: tally.report.into_iter().chain(line).collect(), done: () }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        commands::generate::report::Format,
        dependencies::{npmrc, program::feed, types::RegistryUrl},
        render::render,
    };

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    const CONFIG: &str = r#"
[dependencies]
"@acme/ui" = { version = "^1", output = "src/ui.rs" }

[pins]
"@acme/ui" = { version = "1.0.0", integrity = "sha512-ui" }
"#;

    const TARBALL: &str = "https://npm.acme.dev/@acme/ui/-/ui-1.0.0.tgz";

    #[test]
    fn a_library_without_package_json_says_it_does_not_exist() {
        let library = Path::new("kit");
        let problem = named(Path::new("sofi.toml"), "kit", library, Ok(None)).err();
        assert_eq!(
            problem.map(|problem| render(&problem, Format::Text)),
            Some(vec![
                "error: cannot use the entry kit of sofi.toml".to_owned(),
                format!("  cause: {} does not exist", library.join("package.json").display())
            ])
        );
    }

    fn ui() -> Result<Package, Box<dyn std::error::Error>> {
        Ok(Package {
            name: PackageName::try_from("@acme/ui")?,
            pin: Pin {
                version: Version::parse("1.0.0").map_err(|error| error.to_string())?,
                integrity: Integrity::try_from("sha512-ui")?,
            },
        })
    }

    fn acme() -> Result<RegistryUrl, ParseError> {
        RegistryUrl::try_from("https://npm.acme.dev")
    }

    /// The routes of an `.npmrc` that sends `@acme` to npm.acme.dev.
    fn routes() -> Result<Routes, npmrc::Error> {
        npmrc::parse("", "@acme:registry=https://npm.acme.dev/\n", &|_| None)
            .map(|(routes, _)| routes)
    }

    /// The packument of `@acme/ui` with one release whose tarball is `TARBALL`.
    fn packument() -> Result<Packument, Box<dyn std::error::Error>> {
        let body = format!(
            r#"{{"versions": {{"1.0.0": {{"dist": {{"tarball": "{TARBALL}", "integrity": "sha512-other"}}}}}}}}"#
        );
        Ok(registry::answer(
            &acme()?,
            &PackageName::try_from("@acme/ui")?,
            200,
            Ok(body.into_bytes()),
        )?)
    }

    fn read(text: &str) -> Msg {
        Msg::Read(Ok(Some(text.to_owned())))
    }

    /// How a run ended: its lines, or the lines of its error; none while it runs.
    fn ended(next: Next<Model, Outcome<()>, Error>) -> Option<Result<Vec<String>, Vec<String>>> {
        let done = next.step().err()?;
        Some(done.map(|outcome| outcome.say).map_err(|error| render(&error, Format::Text)))
    }

    fn pins_of(config: &str) -> Input {
        Input::Pins { config: PathBuf::from(config) }
    }

    #[test]
    fn a_pin_not_cached_is_located_at_its_routed_registry_then_installed() -> TestResult {
        let (cmds, next) = feed::<Fetch>(
            pins_of("app/sofi.toml"),
            vec![
                read(CONFIG),
                Msg::Npmrc(Ok(routes()?)),
                Msg::Cached(false),
                Msg::Packument(Ok(packument()?)),
                Msg::Installed(Ok(Installed::Downloaded)),
            ],
        );
        assert_eq!(
            cmds,
            [
                Cmd::Read("app/sofi.toml".into()),
                Cmd::LoadNpmrc("app".into()),
                Cmd::Cached(ui()?),
                Cmd::Packument { name: PackageName::try_from("@acme/ui")?, registry: acme()? },
                Cmd::Install { package: ui()?, tarball: TarballUrl::try_from(TARBALL)? },
            ]
        );
        assert_eq!(
            ended(next),
            Some(Ok(vec![
                "fetched @acme/ui 1.0.0".to_owned(),
                "[pins]: 1 fetched, 0 already cached".to_owned()
            ]))
        );
        Ok(())
    }

    #[test]
    fn a_cached_pin_asks_no_packument() -> TestResult {
        let (cmds, next) = feed::<Fetch>(
            pins_of("sofi.toml"),
            vec![read(CONFIG), Msg::Npmrc(Ok(routes()?)), Msg::Cached(true)],
        );
        assert_eq!(
            cmds,
            [Cmd::Read("sofi.toml".into()), Cmd::LoadNpmrc(".".into()), Cmd::Cached(ui()?)]
        );
        assert_eq!(ended(next), Some(Ok(vec!["[pins]: 0 fetched, 1 already cached".to_owned()])));
        Ok(())
    }

    #[test]
    fn no_pins_say_nothing() -> TestResult {
        let (_, next) = feed::<Fetch>(
            pins_of("sofi.toml"),
            vec![read("[dependencies]\n"), Msg::Npmrc(Ok(routes()?))],
        );
        assert_eq!(ended(next), Some(Ok(Vec::new())));
        Ok(())
    }

    #[test]
    fn a_path_library_named_otherwise_is_a_problem() {
        let config = "[dependencies]\nkit = { path = \"../kit\", output = \"src/kit.rs\" }\n";
        let (cmds, next) = feed::<Fetch>(
            pins_of("sofi.toml"),
            vec![read(config), read(r#"{"name": "other", "customElements": "c.json"}"#)],
        );
        assert_eq!(cmds, [Cmd::Read("sofi.toml".into()), Cmd::Read("../kit/package.json".into())]);
        assert!(matches!(next, Next::Done(Err(Error::Problems(_)))));
    }

    #[test]
    fn a_missing_config_file_says_it_does_not_exist() {
        let (_, next) = feed::<Fetch>(pins_of("sofi.toml"), vec![Msg::Read(Ok(None))]);
        assert_eq!(ended(next), Some(Err(vec!["error: sofi.toml does not exist".to_owned()])));
    }

    #[test]
    fn a_lock_that_is_not_json_names_the_lock_then_the_fault() {
        let (_, next) = feed::<Fetch>(
            Input::Lock { manifest: "kit/custom-elements.json".into() },
            vec![Msg::Lock(Ok(Some("kit/package-lock.json".into()))), read("x")],
        );
        assert_eq!(
            ended(next),
            Some(Err(vec![
                "error: cannot read the lock kit/package-lock.json".to_owned(),
                "  cause: expected value at line 1 column 1".to_owned(),
            ]))
        );
    }

    #[test]
    fn an_answer_to_another_request_is_an_internal_error() {
        let (_, next) = feed::<Fetch>(pins_of("sofi.toml"), vec![Msg::Cached(true)]);
        assert_eq!(
            ended(next),
            Some(Err(vec![
                "error: internal error, sofi fetch got the answer to another request".to_owned(),
                "  help: this is a bug of sofi; please report it".to_owned(),
            ]))
        );
    }

    #[test]
    fn a_lock_is_found_read_then_installed_entry_by_entry() -> TestResult {
        let lock = format!(
            r#"{{"packages": {{"": {{"name": "kit"}},
              "node_modules/@acme/ui": {{"version": "1.0.0", "resolved": "{TARBALL}", "integrity": "sha512-ui"}},
              "node_modules/typescript": {{"version": "5.9.2", "resolved": "https://r/ts.tgz", "integrity": "sha512-c", "dev": true}}}}}}"#
        );
        let (cmds, next) = feed::<Fetch>(
            Input::Lock { manifest: "kit/custom-elements.json".into() },
            vec![
                Msg::Lock(Ok(Some("kit/package-lock.json".into()))),
                read(&lock),
                Msg::Npmrc(Ok(Routes::default())),
                Msg::Installed(Ok(Installed::AlreadyCached)),
            ],
        );
        assert_eq!(
            cmds,
            [
                Cmd::FindLock("kit/custom-elements.json".into()),
                Cmd::Read("kit/package-lock.json".into()),
                Cmd::LoadNpmrc("kit".into()),
                Cmd::Install { package: ui()?, tarball: TarballUrl::try_from(TARBALL)? },
            ]
        );
        assert_eq!(
            ended(next),
            Some(Ok(vec!["kit/package-lock.json: 0 fetched, 1 already cached".to_owned()]))
        );
        Ok(())
    }

    #[test]
    fn a_manifest_without_a_lock_says_so() {
        let (_, next) = feed::<Fetch>(
            Input::Lock { manifest: "kit/custom-elements.json".into() },
            vec![Msg::Lock(Ok(None))],
        );
        assert_eq!(
            ended(next),
            Some(Err(vec![
                "error: the library at kit has no package-lock.json; run npm install there once"
                    .to_owned()
            ]))
        );
    }

    #[test]
    fn a_tarball_that_does_not_match_its_pin_fails_the_package() -> TestResult {
        let (_, next) = feed::<Fetch>(
            pins_of("sofi.toml"),
            vec![
                read(CONFIG),
                Msg::Npmrc(Ok(routes()?)),
                Msg::Cached(false),
                Msg::Packument(Ok(packument()?)),
                Msg::Installed(Err(registry::Error::Mismatch)),
            ],
        );
        assert_eq!(
            ended(next),
            Some(Err(vec![
                "error: cannot download @acme/ui 1.0.0".to_owned(),
                "  cause: the tarball does not match its pinned integrity".to_owned(),
            ]))
        );
        Ok(())
    }

    #[test]
    fn a_registry_error_names_the_package_then_the_cause_and_the_help() -> TestResult {
        let (_, next) = feed::<Fetch>(
            pins_of("sofi.toml"),
            vec![
                read(CONFIG),
                Msg::Npmrc(Ok(routes()?)),
                Msg::Cached(false),
                Msg::Packument(Err(registry::Error::Timeout { host: "npm.acme.dev".to_owned() })),
            ],
        );
        assert_eq!(
            ended(next),
            Some(Err(vec![
                "error: cannot download @acme/ui 1.0.0".to_owned(),
                "  cause: the registry npm.acme.dev did not answer in time".to_owned(),
                "  help: check the network and run again".to_owned(),
            ]))
        );
        Ok(())
    }

    #[test]
    fn a_pin_the_registry_has_no_release_of_names_both() -> TestResult {
        let (_, next) = feed::<Fetch>(
            pins_of("sofi.toml"),
            vec![
                read(&CONFIG.replace("1.0.0", "1.0.1")),
                Msg::Npmrc(Ok(routes()?)),
                Msg::Cached(false),
                Msg::Packument(Ok(packument()?)),
            ],
        );
        assert_eq!(
            ended(next),
            Some(Err(vec![
                "error: cannot download @acme/ui 1.0.1".to_owned(),
                "  cause: the registry npm.acme.dev has no release 1.0.1 of @acme/ui".to_owned(),
            ]))
        );
        Ok(())
    }

    /// A lock entry of `name` at `version`, from `url`.
    fn entry(
        name: &str,
        version: &str,
        url: &str,
        integrity: &str,
    ) -> Result<Result<Locked, String>, Box<dyn std::error::Error>> {
        let pin = Pin {
            version: Version::parse(version).map_err(|error| error.to_string())?,
            integrity: Integrity::try_from(integrity)?,
        };
        Ok(Ok((Package { name: PackageName::try_from(name)?, pin }, TarballUrl::try_from(url))))
    }

    #[test]
    fn a_lock_entry_without_a_sha512_integrity_fails_the_package() {
        let (cmds, next) = feed::<Fetch>(
            Input::Lock { manifest: "kit/custom-elements.json".into() },
            vec![
                Msg::Lock(Ok(Some("kit/package-lock.json".into()))),
                read(
                    r#"{"lockfileVersion": 3, "packages": {
                      "node_modules/lit": {"version": "3.3.1", "resolved": "https://r/lit-3.3.1.tgz", "integrity": "sha1-a"}
                    }}"#,
                ),
            ],
        );
        assert_eq!(cmds.len(), 2);
        assert_eq!(
            ended(next),
            Some(Err(vec![
                "error: cannot use the lock entry lit 3.3.1".to_owned(),
                "  cause: sha1-a has no sha512 digest".to_owned(),
            ]))
        );
    }

    #[test]
    fn a_lock_lists_its_runtime_packages_without_the_root_and_dev_only_ones() -> TestResult {
        let found = locked(&serde_json::from_str(
            r#"{"lockfileVersion": 3, "packages": {
              "": {"name": "kit", "version": "0.0.0"},
              "node_modules/lit": {"version": "3.3.1", "resolved": "https://r/lit-3.3.1.tgz", "integrity": "sha512-a"},
              "node_modules/lit/node_modules/@lit/reactive": {"version": "2.0.0", "resolved": "https://r/reactive-2.0.0.tgz", "integrity": "sha512-b"},
              "node_modules/typescript": {"version": "5.9.2", "resolved": "https://r/ts.tgz", "integrity": "sha512-c", "dev": true},
              "node_modules/linked": {"resolved": "../linked", "link": true}
            }}"#,
        )?);
        assert_eq!(
            found
                .into_iter()
                .map(|entry| entry.map_err(|error| error.to_string()))
                .collect::<Vec<_>>(),
            [
                entry("lit", "3.3.1", "https://r/lit-3.3.1.tgz", "sha512-a")?,
                entry("@lit/reactive", "2.0.0", "https://r/reactive-2.0.0.tgz", "sha512-b")?,
            ]
        );
        Ok(())
    }
}

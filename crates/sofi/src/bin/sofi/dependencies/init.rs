//! `sofi init` as a pure core: the questions (flags answer them), then
//! `sofi add`, then the lines for what the project does with the code.

use std::path::{Path, PathBuf};

use super::{
    add::{self, Add, Added, Given, Read, Spec, default_output, package_json_text},
    config_file::{self, Kind, Problem},
    npmrc::Routes,
    program::{self, Cmd, Failure, Msg, Next, Outcome, Program, Write},
    project::{self, TarballChange, config_dir},
    registry::{self, Packument},
    types::{PackageName, RegistryUrl},
};
use crate::{
    commands::generate::job::BackendChoice,
    render::{Advice, Help},
};

/// How the project uses the generated code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Use {
    /// `build.rs` regenerates it.
    BuildRs,
    /// The generated file is committed.
    Commit,
}

/// Where the library comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Origin {
    Registry,
    Folder,
}

/// What `sofi init` asks the person; the shell puts it to the terminal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Question {
    Origin,
    /// A package name with an optional range; the shell checks it with `parse_spec`.
    PackageName,
    /// A library folder under `dir`; the shell checks it by reading its package.json.
    Folder {
        dir: PathBuf,
    },
    /// The registry of the package's scope; the shell checks it parses.
    RegistryUrl {
        scope: String,
    },
    /// `given` is what a flag already answered, so the terminal shows it settled.
    Backend {
        given: Option<BackendChoice>,
    },
    Output {
        default: String,
        given: Option<String>,
    },
    Use {
        given: Option<Use>,
    },
}

/// The answer to a [`Question`].
#[derive(Debug, PartialEq)]
pub(crate) enum Answer {
    Origin(Origin),
    Spec(Spec),
    Folder(PathBuf),
    RegistryUrl(RegistryUrl),
    Backend(BackendChoice),
    Output(String),
    Use(Use),
}

/// Why a question got no answer.
#[derive(Debug)]
pub(crate) enum PromptFailure {
    /// There is no terminal to ask, and the question has no default.
    NoDefault,
    Cancelled,
    Terminal(clacky::prelude::Error),
    /// An answer the prompt took does not parse; a bug, as the prompt
    /// checks each answer with the same parser.
    Unparsable,
}

/// A run of `sofi init`: the flags, checked.
#[derive(Debug)]
pub(crate) struct Input {
    pub(crate) spec: Option<Spec>,
    pub(crate) backend: Option<BackendChoice>,
    pub(crate) output: Option<String>,
    pub(crate) registry: Option<RegistryUrl>,
    pub(crate) usage: Option<Use>,
    pub(crate) config: PathBuf,
}

/// Where the generated code goes.
#[derive(Debug, PartialEq, Eq)]
enum Target {
    /// `build.rs` writes it into `OUT_DIR` from the library folder.
    BuildRs,
    /// `sofi gen` writes it to `output`, which is committed.
    Commit { output: String },
}

/// Everything `sofi init` asked, ready for `sofi add`.
#[derive(Debug)]
pub(crate) struct Answers {
    spec: Spec,
    /// The registry URL of the package's scope, when it was asked or flagged.
    registry: Option<RegistryUrl>,
    backend: BackendChoice,
    target: Target,
    config: PathBuf,
}

/// Why `sofi init` stopped.
#[derive(Debug, thiserror::Error)]
pub(crate) enum Error {
    #[error(transparent)]
    Add(#[from] program::Error),
    // build.rs names its manifest by path, and a registry package has one only
    // in this machine's cache.
    #[error("build.rs can only generate from a library folder")]
    BuildRsRegistry { name: PackageName },
    /// The person cancelled; there is nothing to tell them.
    #[error("cancelled")]
    Cancelled,
    #[error("no package or folder was given")]
    NoSpec,
    #[error("the terminal cannot ask")]
    Terminal {
        #[source]
        source: clacky::prelude::Error,
    },
    #[error("the terminal took an answer that does not parse")]
    Unparsable,
}

impl Advice for Error {
    fn help(&self) -> Option<Help> {
        match self {
            Self::Add(error) => error.help(),
            Self::BuildRsRegistry { name } => Some(Help::UseCommit { name: name.clone() }),
            Self::NoSpec => Some(Help::GiveSpec),
            Self::Unparsable => Some(Help::ReportBug),
            Self::Cancelled | Self::Terminal { .. } => None,
        }
    }

    fn blocks(&self) -> Vec<&dyn Advice> {
        match self {
            Self::Add(error) => error.blocks(),
            Self::Cancelled => Vec::new(),
            own @ (Self::BuildRsRegistry { .. }
            | Self::NoSpec
            | Self::Terminal { .. }
            | Self::Unparsable) => vec![own],
        }
    }
}

impl From<Failure> for Error {
    fn from(failure: Failure) -> Self {
        Self::Add(failure.into())
    }
}

impl From<PromptFailure> for Error {
    fn from(failure: PromptFailure) -> Self {
        match failure {
            PromptFailure::NoDefault => Self::NoSpec,
            PromptFailure::Cancelled => Self::Cancelled,
            PromptFailure::Terminal(source) => Self::Terminal { source },
            PromptFailure::Unparsable => Self::Unparsable,
        }
    }
}

/// `sofi init`.
pub(crate) struct Init;

/// What is known once the library to add is chosen.
#[derive(Debug)]
pub(crate) struct Chosen {
    input: Input,
    spec: Spec,
    /// The registry URL of the package's scope, asked or flagged.
    url: Option<RegistryUrl>,
}

/// A chosen library with its package name, at the backend question.
#[derive(Debug)]
pub(crate) struct Asking {
    chosen: Chosen,
    name: String,
}

/// A finished `sofi add` for `build.rs`: what it did, and the library it added.
#[derive(Debug)]
pub(crate) struct Built {
    answers: Answers,
    added: Outcome<Added>,
    library: PathBuf,
}

/// Where a run of `sofi init` is.
#[derive(Debug)]
pub(crate) enum Model {
    Origin(Input),
    PackageName(Input),
    Folder(Input),
    /// Loading `.npmrc`, to probe the package.
    Npmrc(Chosen),
    /// Asking the registry whether it knows the package.
    Probe {
        chosen: Chosen,
        /// The routes the probe goes by, the asked scope's URL included.
        routes: Routes,
        name: PackageName,
    },
    /// Asking for the registry of an unrouted scope, once.
    ScopeUrl {
        chosen: Chosen,
        routes: Routes,
    },
    /// Reading the library's package.json for its name.
    LibraryName {
        chosen: Chosen,
        package_json: PathBuf,
    },
    Backend(Asking),
    Output {
        asking: Asking,
        backend: BackendChoice,
    },
    Usage {
        asking: Asking,
        backend: BackendChoice,
    },
    Adding {
        answers: Answers,
        add: Box<add::Model>,
    },
    /// Reading `build.rs`.
    BuildRs(Built),
    /// Reading the library's package.json for its manifest.
    Manifest {
        built: Built,
        build_rs: Option<String>,
    },
}

/// A step of `sofi init`.
type Step = Next<Model, Outcome<()>, Error>;

impl Program for Init {
    type Input = Input;
    type Model = Model;
    type Done = ();
    type Error = Error;

    fn init(input: Input) -> Step {
        match input.spec.clone() {
            Some(spec) => given(input, spec),
            None => run(Model::Origin(input), Cmd::Ask(Question::Origin)),
        }
    }

    fn update(model: Model, msg: Msg) -> Step {
        answered(model, msg)
    }
}

/// The library `spec` the flags gave, with the registry URL they gave.
fn given(input: Input, spec: Spec) -> Step {
    let url = input.registry.clone();
    named(Chosen { input, spec, url })
}

fn run(model: Model, cmd: Cmd) -> Step {
    Next::Run { model, say: Vec::new(), cmd }
}

fn failed(error: impl Into<program::Error>) -> Step {
    Next::Done(Err(Error::Add(error.into())))
}

/// The next step of `sofi init` once `msg` answers the request of `model`.
fn answered(model: Model, msg: Msg) -> Step {
    match (model, msg) {
        (_, Msg::Unanswered(failure)) => Next::Done(Err(failure.into())),
        (Model::Origin(input), Msg::Answered(Answer::Origin(Origin::Registry))) => {
            run(Model::PackageName(input), Cmd::Ask(Question::PackageName))
        }
        (Model::Origin(input), Msg::Answered(Answer::Origin(Origin::Folder))) => {
            let dir = config_dir(&input.config).to_owned();
            run(Model::Folder(input), Cmd::Ask(Question::Folder { dir }))
        }
        (Model::PackageName(input), Msg::Answered(Answer::Spec(spec))) => {
            let url = input.registry.clone();
            let cmd = Cmd::LoadNpmrc(config_dir(&input.config).to_owned());
            run(Model::Npmrc(Chosen { input, spec, url }), cmd)
        }
        (Model::Folder(input), Msg::Answered(Answer::Folder(path))) => {
            // The prompt answers text, so a path that is not UTF-8 is a bug.
            path.into_os_string()
                .into_string()
                .map(|path| Chosen { input, spec: Spec::Path(path), url: None })
                .map_or_else(|_| failed(program::Error::Internal { step: "sofi init" }), named)
        }
        (Model::Npmrc(chosen), Msg::Npmrc(routes)) => match routes {
            Ok(routes) => probe(chosen, routes),
            Err(error) => failed(error),
        },
        (Model::Probe { chosen, routes, name }, Msg::Packument(found)) => {
            probed(chosen, (routes, name), found)
        }
        (Model::ScopeUrl { chosen, routes }, Msg::Answered(Answer::RegistryUrl(url))) => {
            probe(Chosen { url: Some(url), ..chosen }, routes)
        }
        (Model::LibraryName { chosen, package_json }, Msg::Read(text)) => {
            library_named(chosen, &package_json, text)
        }
        (Model::Backend(asking), Msg::Answered(Answer::Backend(backend))) => {
            backed(asking, backend)
        }
        (Model::Usage { asking, backend }, Msg::Answered(Answer::Use(Use::BuildRs))) => {
            adding(answers(asking.chosen, backend, Target::BuildRs))
        }
        (Model::Usage { asking, backend }, Msg::Answered(Answer::Use(Use::Commit))) => {
            output_asked(asking, backend)
        }
        (Model::Output { asking, backend }, Msg::Answered(Answer::Output(output))) => {
            adding(answers(asking.chosen, backend, Target::Commit { output }))
        }
        (Model::Adding { answers, add }, msg) => added(answers, Add::update(*add, msg)),
        (Model::BuildRs(built), Msg::Read(text)) => build_rs_read(built, text),
        (Model::Manifest { built, build_rs }, Msg::Read(text)) => {
            manifest_read(built, build_rs.as_deref(), text)
        }
        (_, _) => failed(program::Error::Internal { step: "sofi init" }),
    }
}

/// The answers once the library, backend and target are known.
fn answers(chosen: Chosen, backend: BackendChoice, target: Target) -> Answers {
    let Chosen { input, spec, url } = chosen;
    Answers { spec, registry: url, backend, target, config: input.config }
}

/// Asks the registry about the package of `chosen`, where its scope routes
/// (to the URL of `chosen` when it has one).
fn probe(chosen: Chosen, routes: Routes) -> Step {
    let Spec::Registry(name, _) = &chosen.spec else {
        return named(chosen);
    };
    let name = name.clone();
    let routes = match (&chosen.url, name.scope()) {
        (Some(url), Some(scope)) => routes.routed(scope, url.clone()),
        (_, _) => routes,
    };
    let cmd = Cmd::Packument { registry: routes.registry_for(&name), name: name.clone() };
    run(Model::Probe { chosen, routes, name }, cmd)
}

/// The registry's answer about the package `name`, probed by `routes`; an
/// unrouted scope it does not know asks for the scope's registry, once.
fn probed(
    chosen: Chosen,
    (routes, name): (Routes, PackageName),
    found: Result<Packument, registry::Error>,
) -> Step {
    match found.map_err(|error| project::unrouted(&routes, &name, error)) {
        Ok(_) => named(chosen),
        Err(program::Error::LookUp {
            source: registry::Error::NotFound { scope: Some(scope), .. },
            ..
        }) if chosen.url.is_none() => {
            run(Model::ScopeUrl { chosen, routes }, Cmd::Ask(Question::RegistryUrl { scope }))
        }
        Err(error) => failed(error),
    }
}

/// The library named: a registry package by its spec, a folder by its package.json.
fn named(chosen: Chosen) -> Step {
    match chosen.spec.clone() {
        Spec::Registry(name, _) if chosen.input.usage == Some(Use::BuildRs) => {
            Next::Done(Err(Error::BuildRsRegistry { name }))
        }
        Spec::Registry(name, _) => backend(Asking { chosen, name: name.to_string() }),
        Spec::Path(path) => {
            let package_json = config_dir(&chosen.input.config).join(path).join("package.json");
            run(
                Model::LibraryName { chosen, package_json: package_json.clone() },
                Cmd::Read(package_json),
            )
        }
    }
}

/// The folder's package.json `text` read: its name.
fn library_named(chosen: Chosen, package_json: &Path, text: Read) -> Step {
    match package_json_text(text, package_json.to_owned())
        .and_then(|text| config_file::library_name(package_json, &text))
    {
        Ok(name) => backend(Asking { chosen, name }),
        Err(problem) => failed(program::Error::Library(problem)),
    }
}

fn backend(asking: Asking) -> Step {
    let given = asking.chosen.input.backend;
    run(Model::Backend(asking), Cmd::Ask(Question::Backend { given }))
}

/// A registry package is committed; a folder may be used from `build.rs`.
fn backed(asking: Asking, backend: BackendChoice) -> Step {
    match asking.chosen.spec {
        Spec::Registry(..) => output_asked(asking, backend),
        Spec::Path(_) => {
            let given = asking.chosen.input.usage;
            run(Model::Usage { asking, backend }, Cmd::Ask(Question::Use { given }))
        }
    }
}

fn output_asked(asking: Asking, backend: BackendChoice) -> Step {
    let question = Question::Output {
        default: default_output(&asking.name),
        given: asking.chosen.input.output.clone(),
    };
    run(Model::Output { asking, backend }, Cmd::Ask(question))
}

/// Runs `sofi add` on the answers.
fn adding(answers: Answers) -> Step {
    let output = match &answers.target {
        Target::Commit { output } => Some(output.clone()),
        Target::BuildRs => None,
    };
    let input = add::Input {
        spec: answers.spec.clone(),
        backend: Some(answers.backend),
        output,
        given: Given::Prompts,
        registry: answers.registry.clone(),
        config: answers.config.clone(),
        change: TarballChange::Refuse,
    };
    added(answers, Add::init(input))
}

/// `next` of `sofi add`, as a step of `sofi init`; its end goes on to what the
/// target needs.
fn added(answers: Answers, next: Next<add::Model, Outcome<Added>, program::Error>) -> Step {
    match next {
        Next::Run { model, say, cmd } => {
            Next::Run { model: Model::Adding { answers, add: Box::new(model) }, say, cmd }
        }
        Next::Done(Err(error)) => failed(error),
        Next::Done(Ok(added)) => match (&answers.target, added.done.library.clone()) {
            (Target::Commit { output }, _) => {
                Next::Done(Ok(committed(output, answers.backend, added)))
            }
            (Target::BuildRs, Some(library)) => {
                let cmd = Cmd::Read(config_dir(&answers.config).join("build.rs"));
                run(Model::BuildRs(Built { answers, added, library }), cmd)
            }
            (Target::BuildRs, None) => failed(program::Error::Internal { step: "sofi init" }),
        },
    }
}

/// `build.rs` read: the library's package.json next.
fn build_rs_read(built: Built, text: Read) -> Step {
    match text {
        Ok(build_rs) => {
            let package_json =
                config_dir(&built.answers.config).join(&built.library).join("package.json");
            run(Model::Manifest { built, build_rs }, Cmd::Read(package_json))
        }
        Err(failure) => Next::Done(Err(failure.into())),
    }
}

/// The library's package.json read: the end of the run.
fn manifest_read(built: Built, build_rs: Option<&str>, text: Read) -> Step {
    let package_json = config_dir(&built.answers.config).join(&built.library).join("package.json");
    let text = package_json_text(text, package_json);
    match text.map_err(program::Error::Library).and_then(|text| built_view(built, build_rs, &text))
    {
        Ok(outcome) => Next::Done(Ok(outcome)),
        Err(error) => failed(error),
    }
}

/// What `sofi init` says last: the commands that follow.
const VENDOR: &str =
    "Run `sofi vendor <dir>` to copy the scripts it names where the server serves them.";

/// The line about the import map of the backend.
fn head(backend: BackendChoice) -> String {
    let call = match backend {
        BackendChoice::Maud => "importmap_markup()",
        BackendChoice::Html | BackendChoice::Dioxus | BackendChoice::Leptos => "importmap()",
    };
    format!("Put `{call}` in the page head, before the module scripts.")
}

// init prints `sofi gen` instead of running it: gen's own flags and errors stay its own.
/// What `sofi add` did, then the lines for a committed file.
fn committed(output: &str, backend: BackendChoice, added: Outcome<Added>) -> Outcome<()> {
    let lines = match added.done.kind {
        Kind::Library { .. } => {
            vec![format!("Run `sofi gen` to write {output}."), head(backend), VENDOR.to_owned()]
        }
        Kind::Script => vec![VENDOR.to_owned()],
    };
    Outcome { writes: added.writes, say: added.say.into_iter().chain(lines).collect(), done: () }
}

/// What `sofi add` did, then `build.rs` written when the project has none, else
/// the lines to add to it, and the lines for Cargo.toml and the module; the
/// manifest is the `customElements` of the library's package.json `text`.
fn built_view(
    built: Built,
    build_rs: Option<&str>,
    text: &str,
) -> Result<Outcome<()>, program::Error> {
    let Built { answers, added, library } = built;
    let manifest = super::package_field(Some(text), &["customElements"])
        .and_then(|field| sofi_core::package_file(&library, &field))
        .ok_or_else(|| {
            let path = config_dir(&answers.config).join(&library).join("package.json");
            program::Error::Library(Problem::NoCustomElements { path })
        })?;
    let module = answers.backend.name();
    let snippet = format!(
        "fn main() -> Result<(), sofi::Errors> {{\n    sofi::{module}::build({:?})\n}}\n",
        manifest.display().to_string()
    );
    let path = config_dir(&answers.config).join("build.rs");
    let shown = path.display().to_string().trim_start_matches("./").to_owned();
    let features = if answers.backend == BackendChoice::Html {
        String::new()
    } else {
        format!(", features = [\"{module}\"]")
    };
    let cargo = format!(
        "Add to [build-dependencies] in Cargo.toml: sofi = {{ version = \"{}\", default-features = false{features} }}",
        env!("CARGO_PKG_VERSION")
    );
    let (fresh, steps) = match build_rs {
        Some(_) => (
            None,
            std::iter::once(format!("Add to {shown}:"))
                .chain(snippet.lines().map(|line| format!("    {line}")))
                .collect::<Vec<_>>(),
        ),
        None => (Some(Write { path, text: snippet }), vec![format!("wrote {shown}")]),
    };
    let lines = steps.into_iter().chain([
        cargo,
        r#"Put `include!(concat!(env!("OUT_DIR"), "/elements.rs"));` in the module that uses the elements."#
            .to_owned(),
        head(answers.backend),
        VENDOR.to_owned(),
    ]);
    Ok(Outcome {
        writes: added.writes.into_iter().chain(fresh).collect(),
        say: added.say.into_iter().chain(lines).collect(),
        done: (),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        commands::generate::report::Format,
        dependencies::program::{
            feed,
            fixtures::{Fallible, LIT, packument},
        },
        render::render,
    };

    const KIT: &str = r#"{"name": "kit", "version": "1.0.0", "customElements": "cem.json"}"#;

    fn input(spec: Option<Spec>) -> Input {
        Input {
            spec,
            backend: None,
            output: None,
            registry: None,
            usage: None,
            config: "sofi.toml".into(),
        }
    }

    fn answered(answer: Answer) -> Msg {
        Msg::Answered(answer)
    }

    fn read(text: &str) -> Msg {
        Msg::Read(Ok(Some(text.to_owned())))
    }

    fn acme() -> Fallible<RegistryUrl> {
        Ok(RegistryUrl::try_from("https://npm.acme.dev")?)
    }

    /// How a run ended: its outcome, or the lines its error prints.
    fn ended(next: Step) -> Fallible<Result<Outcome<()>, Vec<String>>> {
        let lines = |error: Error| program::printed(&error);
        Ok(next.step().err().ok_or("still running")?.map_err(lines))
    }

    #[test]
    fn flags_answer_every_question_of_a_registry_package() -> Fallible<()> {
        // given every answer as a flag
        let flags = Input {
            backend: Some(BackendChoice::Leptos),
            output: Some("src/ui.rs".into()),
            usage: Some(Use::Commit),
            ..input(Some(add::parse_spec("lit@^3")?))
        };

        // when the shell answers each question as the flag does
        let (cmds, next) = feed::<Init>(
            flags,
            vec![
                answered(Answer::Backend(BackendChoice::Leptos)),
                answered(Answer::Output("src/ui.rs".into())),
            ],
        );

        // then each question carried its flag, and sofi add starts
        assert_eq!(
            cmds,
            [
                Cmd::Ask(Question::Backend { given: Some(BackendChoice::Leptos) }),
                Cmd::Ask(Question::Output {
                    default: "src/lit.rs".into(),
                    given: Some("src/ui.rs".into())
                }),
            ]
        );
        assert_eq!(next.step().map(|(_, _, cmd)| cmd).ok(), Some(Cmd::Read("sofi.toml".into())));
        Ok(())
    }

    #[test]
    fn flags_answer_every_question_of_a_folder() {
        // given a folder with every answer as a flag
        let flags = Input {
            backend: Some(BackendChoice::Maud),
            output: Some("src/kit.rs".into()),
            usage: Some(Use::Commit),
            ..input(Some(Spec::Path("kit".into())))
        };

        // when the shell answers each question as the flag does
        let (cmds, _) = feed::<Init>(
            flags,
            vec![
                read(KIT),
                answered(Answer::Backend(BackendChoice::Maud)),
                answered(Answer::Use(Use::Commit)),
                answered(Answer::Output("src/kit.rs".into())),
            ],
        );

        // then the package.json is read for the name, and every question carries its flag
        assert_eq!(
            cmds,
            [
                Cmd::Read("./kit/package.json".into()),
                Cmd::Ask(Question::Backend { given: Some(BackendChoice::Maud) }),
                Cmd::Ask(Question::Use { given: Some(Use::Commit) }),
                Cmd::Ask(Question::Output {
                    default: "src/kit.rs".into(),
                    given: Some("src/kit.rs".into())
                }),
            ]
        );
    }

    #[test]
    fn an_unknown_scope_asks_for_its_registry_once_and_probes_again() -> Fallible<()> {
        // given a package of a scope the default registry does not know
        let name = PackageName::try_from("@acme/ui-kit")?;
        let not_found = registry::answer(&RegistryUrl::npmjs(), &name, 404, Ok(Vec::new()));

        // when init asks for the package, then for the registry of @acme
        let (cmds, next) = feed::<Init>(
            input(None),
            vec![
                answered(Answer::Origin(Origin::Registry)),
                answered(Answer::Spec(add::parse_spec("@acme/ui-kit")?)),
                Msg::Npmrc(Ok(Routes::default())),
                Msg::Packument(not_found),
                answered(Answer::RegistryUrl(acme()?)),
            ],
        );

        // then the second probe goes to the routed URL, and nothing is written yet
        assert_eq!(
            cmds,
            [
                Cmd::Ask(Question::Origin),
                Cmd::Ask(Question::PackageName),
                Cmd::LoadNpmrc(".".into()),
                Cmd::Packument { name: name.clone(), registry: RegistryUrl::npmjs() },
                Cmd::Ask(Question::RegistryUrl { scope: "@acme".into() }),
            ]
        );
        assert_eq!(
            next.step().map(|(_, _, cmd)| cmd).ok(),
            Some(Cmd::Packument { name, registry: acme()? })
        );
        Ok(())
    }

    #[test]
    fn a_scope_that_stays_unknown_is_the_registry_error() -> Fallible<()> {
        // given a scope whose registry was asked for
        let name = PackageName::try_from("@acme/ui-kit")?;
        let url = acme()?;
        let not_found = || registry::answer(&url, &name, 404, Ok(Vec::new()));

        // when the package is not at that registry either
        let (_, next) = feed::<Init>(
            input(None),
            vec![
                answered(Answer::Origin(Origin::Registry)),
                answered(Answer::Spec(add::parse_spec("@acme/ui-kit")?)),
                Msg::Npmrc(Ok(Routes::default())),
                Msg::Packument(not_found()),
                answered(Answer::RegistryUrl(url.clone())),
                Msg::Packument(not_found()),
            ],
        );

        // then init stops with it, without asking again
        assert_eq!(
            ended(next)?.map(drop),
            Err(vec![
                "error: cannot look up @acme/ui-kit".to_owned(),
                "  cause: package @acme/ui-kit was not found on npm.acme.dev".to_owned(),
            ])
        );
        Ok(())
    }

    #[test]
    fn a_known_package_is_not_asked_for_a_registry() -> Fallible<()> {
        // given a package the registry knows
        let lit = packument(LIT, "lit", &RegistryUrl::npmjs())?;

        // when init probes it
        let (_, next) = feed::<Init>(
            input(None),
            vec![
                answered(Answer::Origin(Origin::Registry)),
                answered(Answer::Spec(add::parse_spec("lit")?)),
                Msg::Npmrc(Ok(Routes::default())),
                Msg::Packument(Ok(lit)),
            ],
        );

        // then the backend is asked next
        assert_eq!(
            next.step().map(|(_, _, cmd)| cmd).ok(),
            Some(Cmd::Ask(Question::Backend { given: None }))
        );
        Ok(())
    }

    #[test]
    fn a_cancelled_question_ends_the_run_without_a_write() -> Fallible<()> {
        let (_, next) = feed::<Init>(input(None), vec![Msg::Unanswered(PromptFailure::Cancelled)]);
        assert_eq!(ended(next)?.map(|outcome| outcome.writes), Err(Vec::new()));
        Ok(())
    }

    #[test]
    fn a_question_without_a_default_asks_for_a_package() -> Fallible<()> {
        let (_, next) = feed::<Init>(input(None), vec![Msg::Unanswered(PromptFailure::NoDefault)]);
        let error = next.step().err().ok_or("still running")?.err().ok_or("no error")?;
        assert_eq!(
            render(&error, Format::Text),
            [
                "error: no package or folder was given",
                "  help: run sofi init <package>, or run it in a terminal",
            ]
        );
        Ok(())
    }

    #[test]
    fn an_answer_that_does_not_parse_is_a_bug() -> Fallible<()> {
        let (_, next) = feed::<Init>(input(None), vec![Msg::Unanswered(PromptFailure::Unparsable)]);
        let error = next.step().err().ok_or("still running")?.err().ok_or("no error")?;
        assert_eq!(
            render(&error, Format::Text),
            [
                "error: the terminal took an answer that does not parse",
                "  help: this is a bug of sofi; please report it",
            ]
        );
        Ok(())
    }

    #[test]
    fn a_terminal_that_fails_is_the_cause() {
        let error = Error::Terminal { source: clacky::prelude::Error::Aborted };
        let lines = render(&error, Format::Text);
        assert_eq!(lines.first().map(String::as_str), Some("error: the terminal cannot ask"));
        assert_eq!(lines.len(), 2);
    }

    #[test]
    fn an_answer_to_another_question_is_a_bug() -> Fallible<()> {
        let (_, next) = feed::<Init>(input(None), vec![Msg::Cached(true)]);
        assert_eq!(
            ended(next)?.map(drop),
            Err(vec![
                "error: internal error, sofi init got the answer to another request".to_owned(),
                "  help: this is a bug of sofi; please report it".to_owned(),
            ])
        );
        Ok(())
    }

    #[test]
    fn a_cancelled_run_prints_nothing() {
        assert!(Error::Cancelled.blocks().is_empty());
    }

    #[test]
    fn the_problems_of_sofi_add_print_one_by_one() {
        let error =
            Error::Add(program::Error::Problems(vec![Problem::NoSource, Problem::NoSource]));
        assert_eq!(error.blocks().len(), 2);
    }

    #[test]
    fn build_rs_for_a_registry_package_is_refused_before_any_question() -> Fallible<()> {
        let flags = Input { usage: Some(Use::BuildRs), ..input(Some(add::parse_spec("lit")?)) };
        let (cmds, next) = feed::<Init>(flags, vec![]);
        assert_eq!(cmds, []);
        let error = next.step().err().ok_or("still running")?.err().ok_or("no error")?;
        assert_eq!(
            render(&error, Format::Text),
            [
                "error: build.rs can only generate from a library folder",
                "  help: run sofi init lit --commit",
            ]
        );
        Ok(())
    }

    /// The run of a folder `kit` for `build.rs`, with `build_rs` the text of
    /// the project's build.rs, if it has one.
    fn built(build_rs: Msg) -> Fallible<Outcome<()>> {
        let flags = Input {
            backend: Some(BackendChoice::Maud),
            usage: Some(Use::BuildRs),
            ..input(Some(Spec::Path("kit".into())))
        };
        let (cmds, next) = feed::<Init>(
            flags,
            vec![
                read(KIT),
                answered(Answer::Backend(BackendChoice::Maud)),
                answered(Answer::Use(Use::BuildRs)),
                read(KIT),
                Msg::Read(Ok(None)),
                read(KIT),
                Msg::Npmrc(Ok(Routes::default())),
                build_rs,
                read(KIT),
            ],
        );
        assert_eq!(cmds.last(), Some(&Cmd::Read("./kit/package.json".into())));
        ended(next)?.map_err(|lines| lines.join("\n").into())
    }

    #[test]
    fn a_build_rs_that_exists_is_left_alone_and_the_lines_to_add_are_said() -> Fallible<()> {
        let outcome = built(read("fn main() {}\n"))?;
        assert_eq!(
            outcome.writes.iter().map(|write| write.path.clone()).collect::<Vec<_>>(),
            [PathBuf::from("sofi.toml")]
        );
        assert!(outcome.say.contains(&"Add to build.rs:".to_owned()));
        assert_eq!(
            outcome.say.iter().find(|line| line.starts_with("    ")),
            Some(&"    fn main() -> Result<(), sofi::Errors> {".to_owned())
        );
        Ok(())
    }

    #[test]
    fn a_missing_build_rs_is_written_beside_the_config_file() -> Fallible<()> {
        let outcome = built(Msg::Read(Ok(None)))?;
        assert_eq!(
            outcome.writes.last().map(|write| (write.path.clone(), write.text.clone())),
            Some((
                PathBuf::from("./build.rs"),
                "fn main() -> Result<(), sofi::Errors> {\n    sofi::maud::build(\"kit/cem.json\")\n}\n"
                    .to_owned()
            ))
        );
        assert!(outcome.say.contains(&"wrote build.rs".to_owned()));
        Ok(())
    }
}

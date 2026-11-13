//! `sofi init`: questions about what to add, then `sofi add`.

use std::{
    io::{IsTerminal as _, Write},
    path::{Path, PathBuf},
};

use clacky::{
    prelude::{Defaults, Peek as _, Prefill as _, Session, select, text},
    terminal::Terminal,
};

use super::{
    add::{self, Add, Spec},
    generate::job::BackendChoice,
};
use crate::dependencies::{
    config_file,
    npmrc::{self, Npmrc},
    registry,
    types::RegistryUrl,
};

/// Asks what to add and how to use it, then runs `sofi add`; flags answer
/// their questions, and without a terminal every other question takes its
/// default.
#[derive(Debug, clap::Args)]
pub(crate) struct Init {
    /// `name`, `name@range` or a library directory; asked when missing.
    #[arg(value_parser = add::parse_spec)]
    spec: Option<Spec>,
    /// What the generated code plugs into; default: `html`.
    #[arg(long, value_enum)]
    backend: Option<BackendChoice>,
    /// A `.rs` file, or a directory; default: `src/<package name>.rs`.
    #[arg(long, value_name = "PATH", conflicts_with = "build_rs")]
    output: Option<PathBuf>,
    /// Appends `@scope:registry=URL` to the `.npmrc` next to the config file.
    #[arg(long, value_name = "URL")]
    registry: Option<String>,
    /// `build.rs` regenerates the code.
    #[arg(long, conflicts_with = "commit")]
    build_rs: bool,
    /// The generated file is committed; the default.
    #[arg(long)]
    commit: bool,
    /// The config file to write; created when missing.
    #[arg(long, value_name = "PATH", default_value = "sofi.toml")]
    config: PathBuf,
    /// The cache to fill; for tests.
    #[arg(long, hide = true)]
    cache: Option<PathBuf>,
}

/// How the project uses the generated code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Use {
    /// `build.rs` regenerates it.
    BuildRs,
    /// The generated file is committed.
    Commit,
}

/// Where the generated code goes.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Target {
    /// `build.rs` writes it into `OUT_DIR` from the library folder `library`.
    BuildRs { library: PathBuf },
    /// `sofi gen` writes it to `output`, which is committed.
    Commit { output: PathBuf },
}

/// Everything `sofi init` asked, ready for `sofi add`.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Answers {
    spec: Spec,
    /// The registry URL of the package's scope, when it was asked or flagged.
    registry: Option<String>,
    backend: BackendChoice,
    target: Target,
}

/// Why `sofi init` stopped.
#[derive(Debug, thiserror::Error)]
pub(crate) enum InitError {
    #[error(transparent)]
    Add(#[from] add::Error),
    // build.rs names its manifest by path, and a registry package has one only
    // in this machine's cache.
    #[error("build.rs can only generate from a library folder: run `sofi init {0} --commit`")]
    BuildRsRegistry(String),
    #[error("cancelled")]
    Cancelled,
    #[error("no package or folder given: run `sofi init <package>`, or run it in a terminal")]
    NoSpec,
    #[error("{0}")]
    Terminal(String),
}

/// Whether the registry knows the package, given the URL asked for its scope.
pub(crate) type Probe<'a> = &'a dyn Fn(&str, Option<&str>) -> Result<(), add::Error>;

impl From<clacky::prelude::Error> for InitError {
    fn from(error: clacky::prelude::Error) -> Self {
        prompt_failure(&error)
    }
}

/// What a failed prompt means for `sofi init`.
fn prompt_failure(error: &clacky::prelude::Error) -> InitError {
    if matches!(error, clacky::prelude::Error::NoDefault { .. }) {
        InitError::NoSpec
    } else if error.is_cancel() || matches!(error, clacky::prelude::Error::Aborted) {
        InitError::Cancelled
    } else {
        InitError::Terminal(error.to_string())
    }
}

impl InitError {
    /// The line to add to `.npmrc` that fixes the error, if one would.
    pub(crate) fn help(&self) -> Option<String> {
        match self {
            Self::Add(error) => error.help(),
            Self::BuildRsRegistry(_) | Self::Cancelled | Self::NoSpec | Self::Terminal(_) => None,
        }
    }
}

impl Init {
    /// The use asked for by a flag.
    const fn usage(&self) -> Option<Use> {
        match (self.build_rs, self.commit) {
            (true, _) => Some(Use::BuildRs),
            (false, true) => Some(Use::Commit),
            (false, false) => None,
        }
    }
}

/// Where the library comes from.
#[derive(Debug, Clone, Copy)]
enum Origin {
    Registry,
    Folder,
}

/// The answers: the flags, else the questions.
pub(crate) fn ask(
    args: &Init,
    ui: &Session<impl Terminal>,
    probe: Probe<'_>,
) -> Result<Answers, InitError> {
    let (spec, registry) = match &args.spec {
        Some(spec) => (spec.clone(), args.registry.clone()),
        None => ask_spec(args, ui, probe)?,
    };
    let name = match &spec {
        Spec::Registry(name, _) if args.build_rs => Err(InitError::BuildRsRegistry(name.clone())),
        Spec::Registry(name, _) => Ok(name.clone()),
        Spec::Path(path) => config_file::library_name(&add::config_dir(&args.config).join(path))
            .map_err(|error| add::Error::Library(error).into()),
    }?;
    let backend = ui.ask(
        select("Generate for")
            .item(BackendChoice::Html, "html")
            .item(BackendChoice::Maud, "maud")
            .item(BackendChoice::Leptos, "leptos")
            .item(BackendChoice::Dioxus, "dioxus")
            .default_at(0)
            .given(args.backend),
    )?;
    let commit = || ask_output(args, ui, &name).map(|output| Target::Commit { output });
    let target = match &spec {
        Spec::Registry(..) => commit(),
        Spec::Path(library) => match ask_use(args, ui)? {
            Use::BuildRs => Ok(Target::BuildRs { library: library.clone() }),
            Use::Commit => commit(),
        },
    }?;
    Ok(Answers { spec, registry, backend, target })
}

/// Whether `build.rs` regenerates the code or the file is committed.
fn ask_use(args: &Init, ui: &Session<impl Terminal>) -> Result<Use, InitError> {
    Ok(ui.ask(
        select("How does the project use it?")
            .item(Use::BuildRs, "build.rs regenerates it")
            .item(Use::Commit, "Commit the generated file")
            .default_at(1)
            .given(args.usage()),
    )?)
}

/// Where `sofi gen` writes the code of the package `name`.
fn ask_output(args: &Init, ui: &Session<impl Terminal>, name: &str) -> Result<PathBuf, InitError> {
    let given = args
        .output
        .as_ref()
        .map(|path| {
            path.to_str().map(str::to_owned).ok_or_else(|| add::Error::NotUtf8(path.clone()))
        })
        .transpose()?;
    Ok(ui
        .ask(text("Where to put the code").default(add::default_output(name)).given(given))?
        .into())
}

/// The library to add, and the registry URL of its scope when one was asked.
fn ask_spec(
    args: &Init,
    ui: &Session<impl Terminal>,
    probe: Probe<'_>,
) -> Result<(Spec, Option<String>), InitError> {
    let origin = ui.ask(
        select("What do you want to add?")
            .item(Origin::Registry, "A package from a registry")
            .item(Origin::Folder, "A library in a folder"),
    )?;
    match origin {
        Origin::Registry => {
            let spec = ui
                .ask(text("Package name").validate(|name: &str| add::parse_spec(name).map(drop)))?;
            settle(
                ui,
                probe,
                add::parse_spec(&spec).map_err(InitError::Terminal)?,
                args.registry.clone(),
            )
        }
        Origin::Folder => {
            let dir = add::config_dir(&args.config).to_owned();
            let path = ui.ask(
                text("Path to the library")
                    .validate(|path: &str| config_file::library_name(&dir.join(path)).map(drop)),
            )?;
            Ok((Spec::Path(path.into()), None))
        }
    }
}

/// `spec` with the registry URL its scope needs: when the registry does not
/// know a package of an unrouted scope, asks for the scope's registry once.
fn settle(
    ui: &Session<impl Terminal>,
    probe: Probe<'_>,
    spec: Spec,
    url: Option<String>,
) -> Result<(Spec, Option<String>), InitError> {
    match &spec {
        Spec::Path(_) => Ok((spec, url)),
        Spec::Registry(name, _) => match probe(name, url.as_deref()) {
            Ok(()) => Ok((spec, url)),
            Err(add::Error::Registry(registry::Error::NotFound { scope: Some(scope), .. }))
                if url.is_none() =>
            {
                let routed = ui.ask(text(format!("Registry URL for {scope}")).validate(is_url))?;
                settle(ui, probe, spec, Some(routed))
            }
            Err(error) => Err(error.into()),
        },
    }
}

fn is_url(text: &str) -> Result<(), &'static str> {
    (text.starts_with("https://") || text.starts_with("http://"))
        .then_some(())
        .ok_or("A registry URL starts with https://")
}

/// Whether the registry `.npmrc` routes `name` to knows it, with `url` as the
/// registry of its scope.
fn probe(args: &Init, name: &str, url: Option<&str>) -> Result<(), add::Error> {
    let npmrc = add::load_npmrc(add::config_dir(&args.config))?;
    let npmrc = match url.zip(npmrc::scope(name)) {
        Some((url, scope)) => {
            let url = RegistryUrl::parse(url).map_err(|message| npmrc::Error::Url {
                key: format!("{scope}:registry"),
                message,
            })?;
            Npmrc { routes: npmrc.routes.routed(scope, url), ..npmrc }
        }
        None => npmrc,
    };
    npmrc.packument(name).map(drop).map_err(add::Error::Registry)
}

/// Runs `sofi init`: the questions, then `sofi add` and what the use needs.
pub(crate) fn run(args: &Init, out: &mut impl Write) -> Result<(), InitError> {
    let ui = Session::detect()?;
    let ui = if std::io::stdin().is_terminal() { ui } else { ui.defaults(Defaults::Take) };
    let answers = ask(args, &ui, &|name, url| probe(args, name, url))?;
    let committed = match &answers.target {
        Target::Commit { output } => Some(output.clone()),
        Target::BuildRs { .. } => None,
    };
    add::add(
        &Add {
            spec: answers.spec.clone(),
            backend: Some(answers.backend),
            output: committed,
            registry: answers.registry.clone(),
            config: args.config.clone(),
            accept_tarball_change: false,
            cache: args.cache.clone(),
        },
        out,
    )?;
    let call = match answers.backend {
        BackendChoice::Maud => "importmap_markup()",
        BackendChoice::Html | BackendChoice::Dioxus | BackendChoice::Leptos => "importmap()",
    };
    let head = format!("Put `{call}` in the page head, before the module scripts.");
    let vendor =
        "Run `sofi vendor <dir>` to copy the scripts it names where the server serves them.";
    // init prints `sofi gen` instead of running it: gen's own flags and errors stay its own.
    let lines: Vec<String> = match &answers.target {
        Target::BuildRs { library } => build_rs(args, answers.backend, library)?
            .into_iter()
            .chain([
                r#"Put `include!(concat!(env!("OUT_DIR"), "/elements.rs"));` in the module that uses the elements."#
                    .to_owned(),
                head,
            ])
            .collect(),
        Target::Commit { output } => {
            vec![format!("Run `sofi gen` to write {}.", output.display()), head]
        }
    };
    // A closed stream only loses the notes, not the run.
    drop(
        lines
            .iter()
            .map(String::as_str)
            .chain([vendor])
            .try_for_each(|line| writeln!(out, "{line}")),
    );
    Ok(())
}

/// Writes `build.rs` when the project has none, else the lines to add to it;
/// then the line for Cargo.toml.
fn build_rs(args: &Init, backend: BackendChoice, library: &Path) -> Result<Vec<String>, InitError> {
    let module = backend.name();
    let snippet = format!(
        "fn main() -> Result<(), sofi::Errors> {{\n    sofi::{module}::build({:?})\n}}\n",
        manifest_path(args, library).display().to_string()
    );
    let path = add::config_dir(&args.config).join("build.rs");
    let shown = path.display().to_string().trim_start_matches("./").to_owned();
    let features = if backend == BackendChoice::Html {
        String::new()
    } else {
        format!(", features = [\"{module}\"]")
    };
    let cargo = format!(
        "Add to [build-dependencies] in Cargo.toml: sofi = {{ version = \"{}\", default-features = false{features} }}",
        env!("CARGO_PKG_VERSION")
    );
    let unwritable = |error: std::io::Error| add::Error::Config {
        path: path.display().to_string(),
        message: error.to_string(),
    };
    let build = if path.exists() {
        Ok(std::iter::once(format!("Add to {shown}:"))
            .chain(snippet.lines().map(|line| format!("    {line}")))
            .collect())
    } else {
        std::fs::write(&path, &snippet).map(|()| vec![format!("wrote {shown}")]).map_err(unwritable)
    }?;
    Ok(build.into_iter().chain([cargo]).collect())
}

/// The custom-elements.json of the folder `library` as `build.rs` names it: in
/// the folder as written.
fn manifest_path(args: &Init, library: &Path) -> PathBuf {
    let package_json =
        std::fs::read_to_string(add::config_dir(&args.config).join(library).join("package.json"))
            .ok();
    let manifest = crate::dependencies::package_field(package_json.as_deref(), &["customElements"])
        .and_then(|field| sofi_core::package_file(library, &field));
    manifest.unwrap_or_else(|| library.join("custom-elements.json"))
}

#[cfg(test)]
mod tests {
    use clacky::{
        core::settings::Settings, fake::Script, prelude::Key, render::color::ColorChoice,
        terminal::TerminalKind,
    };

    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn args(dir: &Path, spec: Option<Spec>) -> Init {
        Init {
            spec,
            backend: None,
            output: None,
            registry: None,
            build_rs: false,
            commit: false,
            config: dir.join("sofi.toml"),
            cache: None,
        }
    }

    fn session(keys: impl IntoIterator<Item = Key>) -> Session<Script> {
        Session::new(Script::new(TerminalKind::Live, keys, []), Settings::new(ColorChoice::Plain))
    }

    /// The keys of a text answer: its characters, then Enter.
    fn typed(text: &str) -> impl Iterator<Item = Key> + '_ {
        text.chars().map(Key::Char).chain([Key::Enter])
    }

    /// A registry that serves `@acme` only once the scope is routed.
    fn private(name: &str, url: Option<&str>) -> Result<(), add::Error> {
        url.map(drop).ok_or(add::Error::Registry(registry::Error::NotFound {
            host: "registry.npmjs.org".into(),
            name: name.into(),
            scope: Some("@acme".into()),
        }))
    }

    #[test]
    fn a_registry_package_is_asked_for_by_name_then_backend_and_output() -> TestResult {
        // given a project and a registry that knows every package
        let dir = tempfile::tempdir()?;
        let keys =
            [Key::Enter].into_iter().chain(typed("lit")).chain([Key::Down, Key::Enter, Key::Enter]);

        // when init asks: registry, lit, the second backend and the default
        // output
        let asked = ask(&args(dir.path(), None), &session(keys), &|_, _| Ok(()));

        // then the answers say so, committed at the default output of the
        // package
        assert_eq!(
            asked.ok(),
            Some(Answers {
                spec: Spec::Registry("lit".into(), None),
                registry: None,
                backend: BackendChoice::Maud,
                target: Target::Commit { output: "src/lit.rs".into() },
            })
        );
        Ok(())
    }

    #[test]
    fn a_folder_for_build_rs_is_not_asked_for_an_output() -> TestResult {
        // given a library folder `kit`
        let dir = tempfile::tempdir()?;
        std::fs::create_dir(dir.path().join("kit"))?;
        std::fs::write(
            dir.path().join("kit/package.json"),
            r#"{ "name": "@acme/kit", "customElements": "cem.json" }"#,
        )?;
        let keys = [Key::Down, Key::Enter].into_iter().chain(typed("kit")).chain([
            Key::Enter,
            Key::Up,
            Key::Enter,
        ]);

        // when init asks: folder, kit, the first backend and build.rs
        let asked = ask(&args(dir.path(), None), &session(keys), &|_, _| Ok(()));

        // then build.rs reads the folder, and no output was asked
        assert_eq!(
            asked.ok(),
            Some(Answers {
                spec: Spec::Path("kit".into()),
                registry: None,
                backend: BackendChoice::Html,
                target: Target::BuildRs { library: "kit".into() },
            })
        );
        Ok(())
    }

    #[test]
    fn build_rs_for_a_registry_package_is_refused() -> TestResult {
        // given a registry package flagged for build.rs
        let dir = tempfile::tempdir()?;
        let flags =
            Init { build_rs: true, ..args(dir.path(), Some(Spec::Registry("lit".into(), None))) };

        // when init runs
        let asked = ask(&flags, &session([Key::Enter]), &|_, _| Ok(()));

        // then it says to commit the code instead
        assert_eq!(
            asked.map(drop).map_err(|error| error.to_string()),
            Err("build.rs can only generate from a library folder: run `sofi init lit --commit`"
                .to_owned())
        );
        Ok(())
    }

    #[test]
    fn a_folder_that_is_no_library_is_refused_and_asked_again() -> TestResult {
        // given a library folder `kit` with a package.json
        let dir = tempfile::tempdir()?;
        std::fs::create_dir(dir.path().join("kit"))?;
        std::fs::write(
            dir.path().join("kit/package.json"),
            r#"{ "name": "@acme/kit", "customElements": "cem.json" }"#,
        )?;
        let keys = [Key::Down, Key::Enter]
            .into_iter()
            .chain(typed("nope"))
            .chain([Key::Backspace; 4])
            .chain(typed("kit"))
            .chain([Key::Enter, Key::Enter, Key::Enter]);

        // when the person types a folder that is not there, then the right one
        let asked = ask(&args(dir.path(), None), &session(keys), &|_, _| Ok(()));

        // then the second answer is taken, and the output comes from the name
        assert_eq!(
            asked.ok(),
            Some(Answers {
                spec: Spec::Path("kit".into()),
                registry: None,
                backend: BackendChoice::Html,
                target: Target::Commit { output: "src/kit.rs".into() },
            })
        );
        Ok(())
    }

    #[test]
    fn an_unknown_scope_asks_for_its_registry_and_writes_nothing_yet() -> TestResult {
        // given a package the default registry does not know
        let dir = tempfile::tempdir()?;
        let keys = [Key::Enter]
            .into_iter()
            .chain(typed("@acme/ui-kit"))
            .chain(typed("https://npm.acme.dev/"))
            .chain([Key::Enter, Key::Enter]);

        // when init asks for the registry of @acme
        let asked = ask(&args(dir.path(), None), &session(keys), &private);

        // then the URL is an answer, and no .npmrc exists before `sofi add`
        // runs
        assert_eq!(
            asked.ok(),
            Some(Answers {
                spec: Spec::Registry("@acme/ui-kit".into(), None),
                registry: Some("https://npm.acme.dev/".into()),
                backend: BackendChoice::Html,
                target: Target::Commit { output: "src/ui_kit.rs".into() },
            })
        );
        assert!(!dir.path().join(".npmrc").exists());
        Ok(())
    }

    #[test]
    fn ctrl_c_ends_the_questions_and_writes_nothing() -> TestResult {
        // given a person who types a package name
        let dir = tempfile::tempdir()?;
        let keys = [Key::Enter].into_iter().chain(typed("lit")).chain([Key::Interrupt]);

        // when they press Ctrl-C at the backend question
        let asked = ask(&args(dir.path(), None), &session(keys), &|_, _| Ok(()));

        // then init is cancelled and the directory is empty
        assert!(matches!(asked, Err(InitError::Cancelled)));
        assert_eq!(std::fs::read_dir(dir.path())?.count(), 0);
        Ok(())
    }

    #[test]
    fn flags_answer_their_questions() -> TestResult {
        // given every answer as a flag
        let dir = tempfile::tempdir()?;
        let flags = Init {
            backend: Some(BackendChoice::Leptos),
            output: Some("src/ui.rs".into()),
            commit: true,
            ..args(dir.path(), Some(Spec::Registry("lit".into(), Some("^3".into()))))
        };

        // when init runs without a key to press
        let asked = ask(&flags, &session([]), &|_, _| Ok(()));

        // then the flags are the answers
        assert_eq!(
            asked.ok(),
            Some(Answers {
                spec: Spec::Registry("lit".into(), Some("^3".into())),
                registry: None,
                backend: BackendChoice::Leptos,
                target: Target::Commit { output: "src/ui.rs".into() },
            })
        );
        Ok(())
    }

    #[test]
    fn without_a_terminal_a_missing_package_is_an_error() -> TestResult {
        // given a session that takes defaults, as when stdin is not a terminal
        let dir = tempfile::tempdir()?;
        let ui = Session::new(
            Script::new(TerminalKind::Redirected, [], []),
            Settings::new(ColorChoice::Plain),
        )
        .defaults(Defaults::Take);

        // when init has no package to add
        let asked = ask(&args(dir.path(), None), &ui, &|_, _| Ok(()));

        // then it says what to run instead
        assert!(matches!(asked, Err(InitError::NoSpec)));
        Ok(())
    }
}

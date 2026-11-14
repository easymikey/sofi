//! `sofi init`: questions about what to add, then `sofi add`.

use std::{
    io::{IsTerminal as _, Write},
    path::PathBuf,
};

use clacky::{
    prelude::{Defaults, Peek as _, Prefill as _, Session, select, text},
    terminal::Terminal,
};

use super::generate::job::BackendChoice;
use crate::{
    dependencies::{
        add::{Spec, parse_spec},
        config_file,
        init::{Answer, Error, Init as Core, Input, Origin, PromptFailure, Question, Use},
        npmrc, program,
        types::RegistryUrl,
    },
    shell::{self, Shell},
};

/// Asks what to add and how to use it, then runs `sofi add`; flags answer
/// their questions, and without a terminal every other question takes its
/// default.
#[derive(Debug, clap::Args)]
pub(crate) struct Init {
    /// `name`, `name@range` or a library folder; asked when missing
    #[arg(value_parser = parse_spec)]
    spec: Option<Spec>,
    /// What the generated code plugs into [default: html]
    #[arg(long, value_enum)]
    backend: Option<BackendChoice>,
    /// A `.rs` file, or a directory [default: src/<package name>.rs]
    #[arg(long, value_name = "PATH", conflicts_with = "build_rs")]
    output: Option<PathBuf>,
    /// Registry of a scoped package, for example `https://npm.acme.dev/`; appends `@scope:registry=URL` to the .npmrc next to the config file
    #[arg(long, value_name = "URL")]
    registry: Option<String>,
    /// Let build.rs regenerate the code
    #[arg(long, conflicts_with = "commit")]
    build_rs: bool,
    /// Commit the generated file [default]
    #[arg(long)]
    commit: bool,
    /// The config file to write; created when missing
    #[arg(long, value_name = "PATH", default_value = "sofi.toml")]
    config: PathBuf,
    /// The cache to fill; for tests.
    #[arg(long, hide = true)]
    cache: Option<PathBuf>,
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

/// What a failed prompt means for `sofi init`.
impl From<clacky::prelude::Error> for PromptFailure {
    fn from(error: clacky::prelude::Error) -> Self {
        let no_default = matches!(error, clacky::prelude::Error::NoDefault { .. });
        let cancelled = error.is_cancel() || matches!(error, clacky::prelude::Error::Aborted);
        match (no_default, cancelled) {
            (true, _) => Self::NoDefault,
            (false, true) => Self::Cancelled,
            (false, false) => Self::Terminal(error.to_string()),
        }
    }
}

/// The answer of the person at `ui` to `question`, as the core's message.
fn ask(ui: &Session<impl Terminal>, question: &Question) -> program::Msg {
    asked(ui, question).map_or_else(program::Msg::Unanswered, program::Msg::Answered)
}

fn asked(ui: &Session<impl Terminal>, question: &Question) -> Result<Answer, PromptFailure> {
    match question {
        Question::Origin => ui
            .ask(
                select("What do you want to add?")
                    .item(Origin::Registry, "A package from a registry")
                    .item(Origin::Folder, "A library in a folder"),
            )
            .map(Answer::Origin)
            .map_err(PromptFailure::from),
        Question::PackageName => {
            let name = ui
                .ask(text("Package name").validate(|name: &str| parse_spec(name).map(drop)))
                .map_err(PromptFailure::from)?;
            parse_spec(&name).map(Answer::Spec).map_err(PromptFailure::Terminal)
        }
        Question::Folder { dir } => {
            let named = |path: &str| config_file::library_name_at(&dir.join(path)).map(drop);
            ui.ask(text("Path to the library").validate(named))
                .map(|path| Answer::Folder(path.into()))
                .map_err(PromptFailure::from)
        }
        Question::RegistryUrl { scope } => {
            let url = ui
                .ask(
                    text(format!("Registry URL for {scope}"))
                        .validate(|url: &str| RegistryUrl::parse(url).map(drop)),
                )
                .map_err(PromptFailure::from)?;
            RegistryUrl::parse(&url).map(Answer::RegistryUrl).map_err(PromptFailure::Terminal)
        }
        Question::Backend { given } => ui
            .ask(
                select("Generate for")
                    .item(BackendChoice::Html, "html")
                    .item(BackendChoice::Maud, "maud")
                    .item(BackendChoice::Leptos, "leptos")
                    .item(BackendChoice::Dioxus, "dioxus")
                    .default_at(0)
                    .given(*given),
            )
            .map(Answer::Backend)
            .map_err(PromptFailure::from),
        Question::Output { default, given } => ui
            .ask(text("Where to put the code").default(default.clone()).given(given.clone()))
            .map(Answer::Output)
            .map_err(PromptFailure::from),
        Question::Use { given } => ui
            .ask(
                select("How does the project use it?")
                    .item(Use::BuildRs, "build.rs regenerates it")
                    .item(Use::Commit, "Commit the generated file")
                    .default_at(1)
                    .given(*given),
            )
            .map(Answer::Use)
            .map_err(PromptFailure::from),
    }
}

/// Runs `sofi init`: the flags checked first, so a bad one asks nothing.
pub(crate) fn run(args: &Init, out: &mut impl Write) -> Result<(), Error> {
    let ui = Session::detect().map_err(PromptFailure::from)?;
    let ui = if std::io::stdin().is_terminal() { ui } else { ui.defaults(Defaults::Take) };
    let output = args
        .output
        .as_ref()
        .map(|path| {
            path.to_str().map(str::to_owned).ok_or_else(|| program::Error::NotUtf8(path.clone()))
        })
        .transpose()?;
    let registry = args
        .registry
        .as_deref()
        .map(|url| {
            RegistryUrl::parse(url)
                .map_err(|message| npmrc::Error::Url { key: "--registry".to_owned(), message })
        })
        .transpose()
        .map_err(program::Error::from)?;
    let input = Input {
        spec: args.spec.clone(),
        backend: args.backend,
        output,
        registry,
        usage: args.usage(),
        config: args.config.clone(),
    };
    let prompt = |question: &Question| ask(&ui, question);
    let shell = Shell::new(shell::cache_dir(args.cache.as_ref())?).prompting(&prompt);
    shell::run::<Core>(input, &shell, out)
}

#[cfg(test)]
mod tests {
    use clacky::{
        core::settings::Settings, fake::Script, prelude::Key, render::color::ColorChoice,
        terminal::TerminalKind,
    };

    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn session(keys: impl IntoIterator<Item = Key>) -> Session<Script> {
        Session::new(Script::new(TerminalKind::Live, keys, []), Settings::new(ColorChoice::Plain))
    }

    /// The keys of a text answer: its characters, then Enter.
    fn typed(text: &str) -> impl Iterator<Item = Key> + '_ {
        text.chars().map(Key::Char).chain([Key::Enter])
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
        let keys = typed("nope").chain([Key::Backspace; 4]).chain(typed("kit")).collect::<Vec<_>>();

        // when the person types a folder that is not there, then the right one
        let answer = asked(&session(keys), &Question::Folder { dir: dir.path().to_owned() });

        // then the second answer is taken
        assert_eq!(answer, Ok(Answer::Folder("kit".into())));
        Ok(())
    }

    #[test]
    fn ctrl_c_is_a_cancel() {
        // given a person who presses Ctrl-C at the backend question
        let answer = asked(&session([Key::Interrupt]), &Question::Backend { given: None });

        // then the question is cancelled
        assert_eq!(answer, Err(PromptFailure::Cancelled));
    }

    #[test]
    fn without_a_terminal_a_question_without_a_default_has_no_answer() {
        // given a session that takes defaults, as when stdin is not a terminal
        let ui = Session::new(
            Script::new(TerminalKind::Redirected, [], []),
            Settings::new(ColorChoice::Plain),
        )
        .defaults(Defaults::Take);

        // when init asks where the library comes from
        let answer = asked(&ui, &Question::Origin);

        // then there is no default to take
        assert_eq!(answer, Err(PromptFailure::NoDefault));
    }
}

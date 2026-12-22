//! Terminal capabilities and command output.

use std::io::{self, IsTerminal as _, Write as _};

use sofi_core::{
    Cli, Responses,
    error::Error,
    event::Event,
    report::{ExitStatus, Format, Report},
};

use crate::{
    color::ColorChoice,
    presentation::{self, Presentation},
    progress, render,
    shell::commit,
};

pub(crate) fn detect(matches: &clap::ArgMatches) -> Presentation {
    let format = matches
        .subcommand()
        .and_then(|(_, args)| args.try_get_one::<Format>("format").ok().flatten());
    if format == Some(&Format::Json) {
        return Presentation::Json;
    }
    let color = ColorChoice::from_matches(matches);
    if !matches.get_flag("quiet")
        && io::stderr().is_terminal()
        && std::env::var_os("CI").is_none()
        && std::env::var_os("TERM").is_none_or(|term| term != "dumb")
    {
        Presentation::Terminal(color)
    } else {
        Presentation::Text(color)
    }
}

pub(crate) fn during<T>(output: Presentation, label: &'static str, work: impl FnOnce() -> T) -> T {
    let animate = matches!(output, Presentation::Terminal(ColorChoice::Always))
        && std::env::var_os("NO_MOTION").is_none();
    progress::during(animate, label, work)
}

// Closed streams do not change the command's exit status.
pub(crate) fn event(output: Presentation, event: &Event) {
    match output {
        Presentation::Terminal(color) => {
            drop(writeln!(io::stderr(), "{}", presentation::event_line(event, color)));
        }
        Presentation::Json | Presentation::Text(_) => drop(writeln!(io::stderr(), "{event}")),
    }
}

pub(crate) fn diagnostic(output: Presentation, error: &dyn miette::Diagnostic) {
    let message = output.diagnostic(error);
    let mut stream = io::stderr().lock();
    for line in message.lines() {
        drop(writeln!(stream, "{line}"));
    }
}

pub(crate) fn failure(output: Presentation, error: Error) -> ExitStatus {
    for cause in error.separately() {
        diagnostic(output, cause.as_ref());
    }
    ExitStatus::Error
}

fn publish_event(output: Presentation, visible: bool, written: &Event) {
    if visible {
        event(output, written);
    }
}

pub(crate) fn apply_report(
    report: Report,
    cli: &Cli,
    output: Presentation,
    responses: &Responses,
) -> ExitStatus {
    let Report { changes, lines, stderr, warnings, errors, status } = report;
    let show_writes = output.show_writes(cli);
    let publish = |written| publish_event(output, show_writes, &written);
    let files = match commit::apply(changes, &responses.read, publish) {
        Ok(files) => files,
        Err(error) => return failure(output, error.into()),
    };
    for line in lines {
        drop(writeln!(io::stdout(), "{line}"));
    }
    let show_messages = output.show_messages(cli);
    for line in stderr.into_iter().filter(|_| show_messages) {
        drop(writeln!(io::stderr(), "{line}"));
    }
    for warning in warnings {
        diagnostic(output, &warning);
    }
    for error in errors.iter().flat_map(|errors| errors.iter()) {
        diagnostic(output, &render::GenerationError(error));
    }
    if let Some(line) = presentation::summary(output, &cli.command, status, &files) {
        drop(writeln!(io::stderr(), "{line}"));
    }
    status
}

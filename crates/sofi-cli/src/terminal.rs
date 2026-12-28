//! Terminal capabilities and command output.

use std::io::{self, IsTerminal as _, Write as _};

use sofi_core::{
    Responses,
    error::Error,
    event::Event,
    report::{ExitStatus, Format, Report},
};

use crate::{
    Cli, Subcommand,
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
    if animate { progress::during(label, work) } else { work() }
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
        diagnostic(output, &render::CoreNode::new(cause.as_ref()));
    }
    ExitStatus::Error
}

#[derive(Clone, Copy)]
enum EventVisibility {
    Hidden,
    Visible,
}

fn publish_event(output: Presentation, visibility: EventVisibility, written: &Event) {
    match visibility {
        EventVisibility::Visible => event(output, written),
        EventVisibility::Hidden => {}
    }
}

pub(crate) fn apply_report(
    report: Report,
    cli: &Cli,
    output: Presentation,
    responses: &Responses,
) -> ExitStatus {
    let Report { changes, lines, stderr, warnings, errors, status } = report;
    let visibility =
        if output.show_writes(cli) { EventVisibility::Visible } else { EventVisibility::Hidden };
    let publish = |written| publish_event(output, visibility, &written);
    let result = if let Subcommand::Vendor(args) = &cli.command {
        let project = args.manifest.as_ref().unwrap_or(&args.config);
        commit::apply_vendor(changes, responses, project, publish)
    } else if let Subcommand::Sync(args) = &cli.command {
        commit::apply_vendor(changes, responses, &args.config, publish)
    } else {
        commit::apply(changes, &responses.read, publish).map_err(Error::from)
    };
    let files = match result {
        Ok(files) => files,
        Err(error) => return failure(output, error),
    };
    for line in lines {
        drop(writeln!(io::stdout(), "{line}"));
    }
    let show_messages = output.show_messages(cli);
    for line in stderr.into_iter().filter(|_| show_messages) {
        drop(writeln!(io::stderr(), "{line}"));
    }
    for warning in warnings {
        diagnostic(output, &render::CoreNode::new(&warning));
    }
    for error in errors.iter().flat_map(|errors| errors.iter()) {
        diagnostic(output, &render::GenerationError(error));
    }
    if let Some(line) = presentation::summary(output, &cli.command, status, &files) {
        drop(writeln!(io::stderr(), "{line}"));
    }
    status
}

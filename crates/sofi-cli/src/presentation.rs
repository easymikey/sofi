//! CLI progress, reports and diagnostics.

use std::fmt::{self, Display, Write as _};

use clap::builder::styling::{AnsiColor, Style};
use sofi_core::{
    event::{Event, Verbosity},
    report::{ExitStatus, Format},
};

use crate::{Cli, Subcommand, color::ColorChoice, render, shell::commit};

#[derive(Clone, Copy)]
pub(crate) enum Presentation {
    Json,
    Text(ColorChoice),
    Terminal(ColorChoice),
}

impl Presentation {
    pub(crate) fn for_format(self, format: Format) -> Self {
        match format {
            Format::Json => Self::Json,
            Format::Text => self,
        }
    }

    pub(crate) fn diagnostic(self, diagnostic: &dyn miette::Diagnostic) -> String {
        let (format, color) = match self {
            Self::Json => (Format::Json, ColorChoice::Never),
            Self::Text(color) | Self::Terminal(color) => (Format::Text, color),
        };
        render::render_with_color(diagnostic, format, color)
    }

    pub(crate) fn show_writes(self, cli: &Cli) -> bool {
        let verbosity = Verbosity::from((cli.quiet, cli.verbose));
        match (&cli.command, self) {
            (Subcommand::Generate(_), Self::Terminal(_)) => verbosity == Verbosity::Verbose,
            (Subcommand::Generate(_), _) => false,
            _ => verbosity != Verbosity::Quiet,
        }
    }

    pub(crate) fn show_messages(self, cli: &Cli) -> bool {
        !(cli.quiet
            && matches!(self, Self::Json)
            && matches!(cli.command, Subcommand::Add(_) | Subcommand::Update(_)))
    }
}

// Escape external data, never the terminal's own style sequences.
struct SingleLine<W>(W);

fn printable(ch: char) -> char {
    if ch.is_control() { '�' } else { ch }
}

impl<W: fmt::Write> fmt::Write for SingleLine<W> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        s.chars().map(printable).try_for_each(|ch| self.0.write_char(ch))
    }
}

fn status(label: &str, detail: impl Display, color: AnsiColor, choice: ColorChoice) -> String {
    let style = match choice {
        ColorChoice::Always => color.on_default().bold(),
        ColorChoice::Never => Style::new(),
    };
    let safe = fmt::from_fn(|f| write!(SingleLine(f), "{detail}"));
    format!("  {style}{label:<12}{style:#} {safe}")
}

pub(crate) fn event_line(event: &Event, choice: ColorChoice) -> String {
    let green = AnsiColor::Green;
    match event {
        Event::Reading(path) => status("Reading", path.display(), green, choice),
        Event::Npmrc(dir) => status("Routing", dir.join(".npmrc").display(), green, choice),
        Event::Listing(dir) => status("Listing", dir, green, choice),
        Event::Describing(manifest) => status("Inspecting", manifest, green, choice),
        Event::LookingUp { name, registry } => {
            status("Resolving", format_args!("{name} from {}", registry.as_str()), green, choice)
        }
        Event::Auditing { id, registry } => {
            status("Auditing", format_args!("{id} at {}", registry.as_str()), green, choice)
        }
        Event::Installed(id) => status("Installed", id, green, choice),
        Event::Wrote(path) => status("Wrote", path.display(), green, choice),
    }
}

pub(crate) fn summary(
    output: Presentation,
    command: &Subcommand,
    outcome: ExitStatus,
    files: &commit::Summary,
) -> Option<String> {
    let Presentation::Terminal(choice) = output else { return None };
    let check = match command {
        Subcommand::Generate(args) => args.check,
        Subcommand::Sync(args) => args.check,
        Subcommand::Vendor(_)
        | Subcommand::Add(_)
        | Subcommand::Update(_)
        | Subcommand::Remove(_)
        | Subcommand::Init(_)
        | Subcommand::Fetch(_) => false,
        Subcommand::Build(_)
        | Subcommand::Css(_)
        | Subcommand::New { .. }
        | Subcommand::Diff(_)
        | Subcommand::Lint(_)
        | Subcommand::Registry(_)
        | Subcommand::Why(_)
        | Subcommand::Outdated(_)
        | Subcommand::Pins(_)
        | Subcommand::Audit(_)
        | Subcommand::Prune(_)
        | Subcommand::Completions(_)
        | Subcommand::Man(_) => return None,
    };
    match (outcome, check) {
        (ExitStatus::Failure, true) => Some(status(
            "Changes",
            "rerun without --check to apply changes",
            AnsiColor::Yellow,
            choice,
        )),
        (ExitStatus::Success, true) => {
            Some(status("Checked", "outputs are up to date", AnsiColor::Green, choice))
        }
        (ExitStatus::Success, false) => Some(status(
            "Finished",
            format_args!("{} written, {} removed", files.written, files.removed),
            AnsiColor::Green,
            choice,
        )),
        (ExitStatus::Failure, false) | (ExitStatus::Error, _) => None,
    }
}

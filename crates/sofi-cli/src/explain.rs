//! Offline catalog queries. Never echo an unrecognised argument.

use std::{io::Write as _, process::ExitCode};

use serde_json::json;
use sofi_core::{
    diagnostics::{self, Entry},
    report::Format,
};

#[derive(Debug, thiserror::Error, miette::Diagnostic)]
#[error("unknown diagnostic code")]
#[diagnostic(code(SOFI0002), help("run `sofi explain --list` to see the available codes"))]
struct UnknownCode;

pub(crate) fn run(args: &clap::ArgMatches) -> ExitCode {
    let format = args.get_one::<Format>("format").copied().unwrap_or(Format::Text);
    if args.get_flag("list") {
        let lines = diagnostics::entries().map(|entry| summary(entry, format));
        print_lines(std::io::stdout().lock(), lines);
        return ExitCode::SUCCESS;
    }
    let Some(entry) = args.get_one::<String>("code").and_then(|code| diagnostics::lookup(code))
    else {
        print_lines(std::io::stderr().lock(), crate::render::render(&UnknownCode, format));
        return ExitCode::from(2);
    };
    drop(writeln!(std::io::stdout(), "{}", article(entry, format)));
    ExitCode::SUCCESS
}

fn print_lines(mut out: impl std::io::Write, lines: impl IntoIterator<Item = String>) {
    // A closed pipe only loses the remaining output, as for other reports.
    drop(lines.into_iter().try_for_each(|line| writeln!(out, "{line}")));
}

fn summary(entry: &Entry, format: Format) -> String {
    match format {
        Format::Text => format!("{}  {}", entry.code, entry.title),
        Format::Json => json!({"code": entry.code, "title": entry.title}).to_string(),
    }
}

fn article(entry: &Entry, format: Format) -> String {
    let Entry { code, title, explanation, help, incorrect, correct, related } = entry;
    match format {
        Format::Text => format!(
            "{code}: {title}\n\n{explanation}\n\nHelp: {help}\n\nIncorrect:\n{incorrect}\n\nCorrect:\n{correct}\n\nRelated: {}",
            related.join(", ")
        ),
        Format::Json => json!({
            "code": code, "title": title, "explanation": explanation, "help": help,
            "incorrect": incorrect, "correct": correct, "related": related,
        })
        .to_string(),
    }
}

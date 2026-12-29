//! The Sofi command-line interface for Maud projects.
#![cfg_attr(not(test), deny(clippy::disallowed_macros))]

mod build;
pub mod cli;
mod color;
mod dependencies;
mod error;
mod presentation;
mod render;
mod shell;

use std::{
    io::{self, Write},
    process::ExitCode,
};

use clap::{
    CommandFactory as _, Parser as _,
    error::{ContextKind, ContextValue},
};
pub use cli::Cli;

use crate::{color::ColorChoice, error::Error, presentation::Output};

/// Parses the command line and runs one command. Returns 1 for drift and 2 for errors.
///
/// # Examples
/// ```no_run
/// fn main() -> std::process::ExitCode {
///     sofi_cli::command()
/// }
/// ```
pub fn command() -> ExitCode {
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(error) => return usage(&error),
    };
    let output = Output::new(cli.quiet, cli.verbose, ColorChoice::new(cli.color));
    match dependencies::run(cli.command, output, &mut io::stdout().lock()) {
        Ok(status) => status,
        Err(Error::Output(error)) if error.kind() == io::ErrorKind::BrokenPipe => ExitCode::SUCCESS,
        Err(error) => {
            let _reported = render::failure(&mut io::stderr().lock(), output.color, &error);
            ExitCode::from(2)
        }
    }
}

fn usage(error: &clap::Error) -> ExitCode {
    if !error.use_stderr() {
        return error.print().map(|()| ExitCode::SUCCESS).unwrap_or(ExitCode::from(2));
    }
    // A parse error has no matches. Recover the valid global options parsed before it.
    let color = Cli::command()
        .ignore_errors(true)
        .try_get_matches()
        .ok()
        .and_then(|matches| matches.get_one::<clap::ColorChoice>("color").copied())
        .map(ColorChoice::new)
        .unwrap_or_else(ColorChoice::auto);
    let _reported = write_usage(&mut io::stderr().lock(), color, error);
    ExitCode::from(2)
}

fn write_usage(out: &mut impl Write, color: ColorChoice, error: &clap::Error) -> io::Result<()> {
    let style = color.style(clap::builder::styling::AnsiColor::Red);
    let code = match error.get(ContextKind::Custom) {
        Some(ContextValue::String(code)) => code.as_str(),
        _ => "SOFI0001",
    };
    let message = error.to_string().replace(|c: char| c.is_control() && c != '\n', " ");
    let detail = message.strip_prefix("error: ").unwrap_or(&message);
    // An embedded apostrophe can split a quoted argument in the formatted error.
    let rejected = error
        .context()
        .any(|(_, value)| matches!(value, ContextValue::String(raw) if sensitive(raw)));
    // Suggestions and usage hints can also repeat the rejected value.
    let text = if rejected || contains_sensitive(detail) {
        "invalid argument (URL redacted); see `sofi --help`\n"
    } else {
        detail
    };
    write!(out, "{style}error[{code}]{style:#}: {text}")
}

fn contains_sensitive(message: &str) -> bool {
    // Check between consecutive quotes so an apostrophe in the prose cannot shift the pairs.
    let quoted = |quote| {
        message.rsplit_once(quote).is_some_and(|(head, _)| head.split(quote).skip(1).any(sensitive))
    };
    quoted('\'') || quoted('"') || message.split_whitespace().any(sensitive)
}

fn sensitive(value: &str) -> bool {
    value.rsplit_once('@').is_some_and(|(user, _)| user.contains(':'))
        || (value.contains("//") && value.contains(['@', '?', '#']))
}

#[cfg(test)]
mod tests {
    use clap::Parser as _;

    use crate::{Cli, color::ColorChoice, write_usage};

    #[test]
    fn redacts_a_spaced_url_in_a_rejected_argument() {
        let error =
            Cli::try_parse_from(["sofi", "fetch", "--https://host/p ?token=hide-me"]).unwrap_err();
        let mut output = Vec::new();
        write_usage(&mut output, ColorChoice::Never, &error).unwrap();

        let text = String::from_utf8(output).unwrap();
        assert!(text.contains("URL redacted"));
        assert!(!text.contains("hide-me"));
    }
}

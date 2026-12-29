//! Cargo-style diagnostics. Never render parser excerpts or network response bodies.

use std::{
    error::Error as StdError,
    fmt::Display,
    io::{self, Write},
};

use clap::builder::styling::AnsiColor;
use sofi_core::diagnostics::Diagnostic;

use crate::{color::ColorChoice, error::Error};

// Configuration values and paths can contain terminal escapes or misplaced credentials.
fn line(message: impl Display) -> String {
    let text = message.to_string();
    if crate::contains_sensitive(&text) {
        return "invalid input (URL redacted)".into();
    }
    text.replace(char::is_control, " ")
}

pub(crate) fn failure(out: &mut impl Write, color: ColorChoice, error: &Error) -> io::Result<()> {
    match error {
        Error::Configuration(problems) => {
            problems.iter().try_for_each(|problem| diagnostic(out, color, problem))
        }
        Error::Edit(e) => diagnostic(out, color, e),
        Error::Parse(e) => diagnostic(out, color, e),
        Error::Resolve(e) => diagnostic(out, color, e),
        Error::Registry(e) => diagnostic(out, color, e),
        Error::Fetch(e) => diagnostic(out, color, e.as_ref()),
        Error::Build(e) => {
            let style = color.style(AnsiColor::Red);
            writeln!(out, "{style}error[{}]:{style:#} {}", e.diagnostic_code(), line(e))
        }
        Error::Conflict(_) => report(out, color, error, "SOFI0102"),
        Error::File { .. } | Error::Rollback { .. } => report(out, color, error, "SOFI0100"),
        Error::Package { .. } | Error::PackageName(_) => report(out, color, error, "SOFI0526"),
        Error::Unknown(_) => report(out, color, error, "SOFI0910"),
        Error::Offline(_) => report(out, color, error, "SOFI0109"),
        Error::Output(_) => report(out, color, error, "SOFI0505"),
        Error::Invalid(_) => report(out, color, error, "SOFI0001"),
    }
}

fn diagnostic(out: &mut impl Write, color: ColorChoice, error: &impl Diagnostic) -> io::Result<()> {
    let details = error.details();
    report(out, color, error, details.entry.map(|entry| entry.code).unwrap_or("SOFI0001"))?;
    if let Some(hint) = details.help {
        let style = color.style(AnsiColor::Cyan);
        writeln!(out, "  {style}help:{style:#} {}", line(hint))?;
    }
    Ok(())
}

fn report(
    out: &mut impl Write,
    color: ColorChoice,
    error: &dyn StdError,
    code: &str,
) -> io::Result<()> {
    let style = color.style(AnsiColor::Red);
    writeln!(out, "{style}error[{code}]:{style:#} {}", line(error))?;
    let mut next = error.source();
    while let Some(cause) = next {
        write_cause(out, cause)?;
        next = cause.source();
    }
    Ok(())
}

fn write_cause(out: &mut impl Write, cause: &(dyn StdError + 'static)) -> io::Result<()> {
    if cause.is::<sofi_core::config::TomlDeError>()
        || cause.is::<Box<sofi_core::config::TomlDeError>>()
    {
        return writeln!(out, "  caused by: invalid TOML or unsupported configuration key");
    }
    if cause.is::<serde_json::Error>() {
        return writeln!(out, "  caused by: invalid package metadata");
    }
    writeln!(out, "  caused by: {}", line(cause))
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use crate::{
        color::ColorChoice,
        error::Error,
        render::{failure, line},
    };

    #[rstest]
    #[case::query("unexpected argument '--https://host/p ?token=hide-me' found")]
    #[case::apostrophe("can't access 'https://host/p ?token=hide-me'")]
    #[case::fragment(r#"invalid path "//host/p #hide-me""#)]
    #[case::userinfo(r#"invalid value "user:hide-me @host""#)]
    fn redacts_spaced_credentials_in_diagnostics(#[case] message: &'static str) {
        let mut output = Vec::new();
        failure(&mut output, ColorChoice::Never, &Error::Invalid(message)).unwrap();

        let text = String::from_utf8(output).unwrap();
        assert!(text.contains("URL redacted"));
        assert!(!text.contains("hide-me"));
    }

    #[test]
    fn keeps_separate_package_and_registry_values_visible() {
        let message = "cannot find '@scope/pkg' on 'https://registry.example'";
        assert_eq!(line(message), message);
    }
}

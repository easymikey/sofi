//! The one place that turns an error into what the user sees: `miette`'s
//! report, graphical in text mode and its JSON object in JSON mode. Colour is
//! `miette`'s own call: only when stderr is a terminal, never with `NO_COLOR`.

use core::fmt;

use miette::{
    Diagnostic, GraphicalReportHandler, GraphicalTheme, JSONReportHandler, MietteHandlerOpts,
    ReportHandler as _,
};

use crate::Outcome;

pub(crate) use sofi_core::report::Format;

/// An error of sofi on its way to the user. It gives no advice: its
/// message and causes say what is wrong.
#[derive(Debug, thiserror::Error, Diagnostic)]
#[error(transparent)]
pub(crate) enum CoreError {
    /// The error of sofi.
    Core(#[from] sofi::Error),
}

/// A diagnostic as `format` shows it.
struct Shown<'a>(&'a dyn Diagnostic, Format);

impl fmt::Display for Shown<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.1 {
            Format::Text => handler().debug(self.0, f),
            Format::Json => JSONReportHandler::new().render_report(f, self.0),
        }
    }
}

/// `miette`'s own handler; it decides colour and unicode from the terminal
/// (the tests pin them). Lines are never wrapped: a path or URL stays whole.
fn handler() -> miette::MietteHandler {
    let opts = MietteHandlerOpts::new().wrap_lines(false);
    #[cfg(test)]
    let opts = opts.color(false).unicode(true);
    opts.build()
}

/// The lines of `error`: `miette`'s graphical report in text, its JSON
/// object (one line) in JSON.
pub(crate) fn render(error: &dyn Diagnostic, format: Format) -> Vec<String> {
    Shown(error, format).to_string().lines().map(str::to_owned).collect()
}

/// The lines of `warning` in `miette`'s graphical text, without colour: the
/// same on every terminal.
pub(crate) fn warn(warning: &dyn Diagnostic) -> Vec<String> {
    Drawn(warning).to_string().lines().map(str::to_owned).collect()
}

/// A diagnostic in the graphical text without colour.
struct Drawn<'a>(&'a dyn Diagnostic);

impl fmt::Display for Drawn<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        GraphicalReportHandler::new_themed(GraphicalTheme::unicode_nocolor())
            .with_wrap_lines(false)
            .render_report(f, self.0)
    }
}

/// Writes the lines of each of `errors` to `stderr`; the run failed.
pub(crate) fn fail(
    stderr: &mut impl std::io::Write,
    errors: impl IntoIterator<Item = impl Diagnostic>,
    format: Format,
) -> Outcome {
    // A closed stderr loses the lines, not the failure.
    errors
        .into_iter()
        .flat_map(|error| render(&error, format))
        .for_each(|line| drop(writeln!(stderr, "{line}")));
    Outcome::Failed
}

/// What a text report says, without its drawing: the lines of `error` with
/// the tree glyphs and the blank lines gone.
#[cfg(test)]
pub(crate) fn words(error: &dyn Diagnostic) -> Vec<String> {
    render(error, Format::Text)
        .iter()
        .map(|line| line.trim_start_matches(|c: char| c.is_whitespace() || "│├╰─▶×⚠".contains(c)))
        .map(str::trim_end)
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect()
}

#[cfg(test)]
mod tests {
    use miette::Diagnostic;

    use super::{Format, render};

    /// An error with a head, an optional help and an optional cause.
    #[derive(Debug, thiserror::Error, Diagnostic)]
    #[error("{head}")]
    struct Case {
        head: &'static str,
        #[help]
        help: Option<&'static str>,
        #[source]
        source: Option<Box<Case>>,
    }

    #[derive(Debug, thiserror::Error, Diagnostic)]
    #[error("cannot prune the pins")]
    #[diagnostic(severity(Warning))]
    struct Warned;

    #[test]
    fn an_error_prints_its_head_causes_and_help() {
        let error = Case {
            head: "cannot download @acme/ui 1.0.0",
            help: Some("check the network"),
            source: Some(Box::new(Case { head: "connection refused", help: None, source: None })),
        };
        assert_eq!(
            render(&error, Format::Text),
            [
                "  × cannot download @acme/ui 1.0.0",
                "  ╰─▶ connection refused",
                "  help: check the network"
            ]
        );
    }

    #[test]
    fn an_error_is_one_json_line() {
        let error = Case { head: "OUT_DIR is not set", help: None, source: None };
        assert_eq!(
            render(&error, Format::Json),
            [
                r#"{"message": "OUT_DIR is not set","severity": "error","causes": [],"labels": [],"related": []}"#
            ]
        );
    }

    #[test]
    fn a_warning_has_its_own_severity() {
        assert_eq!(render(&Warned, Format::Text), ["  ⚠ cannot prune the pins"]);
        assert_eq!(
            render(&Warned, Format::Json),
            [
                r#"{"message": "cannot prune the pins","severity": "warning","causes": [],"labels": [],"related": []}"#
            ]
        );
    }
}

//! Renders CLI diagnostics. In JSON mode, each record includes a `kind` and
//! the nearest available help. In text mode, terminal stderr gets ANSI
//! colour unless `NO_COLOR` is set.

use core::error::Error;
use core::fmt;
use core::iter::successors;

use miette::{Diagnostic, GraphicalReportHandler, GraphicalTheme, Severity, SourceCode};
use serde_json::{Value, json};

pub(crate) use sofi_core::report::Format;

/// An error of sofi on its way to the user. It gives no advice: its
/// message and causes say what is wrong.
#[derive(Debug, thiserror::Error, Diagnostic)]
#[error(transparent)]
pub(crate) struct GenerationError<'a>(pub(crate) &'a sofi::Error);

/// A diagnostic as it appears in text mode.
struct TextDiagnostic<'a>(&'a dyn Diagnostic);

impl fmt::Display for TextDiagnostic<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        GraphicalReportHandler::new_themed(theme())
            .with_urls(false)
            .with_wrap_lines(false)
            // Neighbouring configuration lines may contain credentials.
            .with_context_lines(0)
            .render_report(f, self.0)
    }
}

fn theme() -> GraphicalTheme {
    use std::io::IsTerminal as _;
    if !cfg!(test) && std::io::stderr().is_terminal() && std::env::var_os("NO_COLOR").is_none() {
        GraphicalTheme::unicode()
    } else {
        GraphicalTheme::unicode_nocolor()
    }
}

enum Cause<'a> {
    Diagnostic(&'a dyn Diagnostic),
    Standard(&'a (dyn Error + 'static)),
}

fn diagnostic_causes(error: &dyn Diagnostic) -> impl Iterator<Item = Cause<'_>> {
    successors(Some(Cause::Diagnostic(error)), |cause| match *cause {
        Cause::Diagnostic(diagnostic) => diagnostic
            .diagnostic_source()
            .map(Cause::Diagnostic)
            .or_else(|| diagnostic.source().map(Cause::Standard)),
        Cause::Standard(source) => source.source().map(Cause::Standard),
    })
    .skip(1)
}

/// Renders a graphical report in text mode or one compact record in JSON mode.
pub(crate) fn render(error: &dyn Diagnostic, format: Format) -> Vec<String> {
    match format {
        Format::Text => TextDiagnostic(error).to_string().lines().map(str::to_owned).collect(),
        Format::Json => vec![json_report(error, None, true).to_string()],
    }
}

fn json_report(
    error: &dyn Diagnostic,
    parent_source: Option<&dyn SourceCode>,
    root: bool,
) -> Value {
    let severity = match error.severity() {
        None | Some(Severity::Error) => "error",
        Some(Severity::Warning) => "warning",
        Some(Severity::Advice) => "advice",
    };
    let source = error.source_code().or(parent_source);
    let own_help = error.help().map(|help| Value::from(help.to_string()));
    let inherited_help = if root && own_help.is_none() {
        successors(error.diagnostic_source(), |cause| cause.diagnostic_source())
            .find_map(Diagnostic::help)
            .map(|help| Value::from(help.to_string()))
    } else {
        None
    };
    let labels = error.labels().into_iter().flatten().map(|label| {
        let span = json!({ "offset": label.offset(), "length": label.len() });
        match label.label() {
            Some(name) => json!({ "label": name, "span": span }),
            None => json!({ "span": span }),
        }
    });
    let related =
        error.related().into_iter().flatten().map(|item| json_report(item, source, false));
    let fields = [
        ("message", Some(error.to_string().into())),
        ("code", error.code().map(|code| code.to_string().into())),
        ("severity", Some(severity.into())),
        ("causes", Some(Value::Array(cause_messages(error).collect()))),
        ("url", error.url().map(|url| url.to_string().into())),
        ("help", own_help),
        ("filename", source.map(|code| filename(error, code).into())),
        ("labels", Some(Value::Array(labels.collect()))),
        ("related", Some(Value::Array(related.collect()))),
        ("kind", root.then_some(severity.into())),
        ("help", inherited_help),
    ];
    Value::Object(
        fields
            .into_iter()
            .filter_map(|(key, value)| value.map(|value| (key.to_owned(), value)))
            .collect(),
    )
}

fn cause_messages(error: &dyn Diagnostic) -> impl Iterator<Item = Value> + '_ {
    diagnostic_causes(error).map(|cause| match cause {
        Cause::Diagnostic(diagnostic) => diagnostic.to_string().into(),
        Cause::Standard(source) => source.to_string().into(),
    })
}

fn filename(error: &dyn Diagnostic, source: &dyn SourceCode) -> String {
    error
        .labels()
        .and_then(|mut labels| labels.next())
        .and_then(|label| source.read_span(label.inner(), 0, 0).ok())
        .and_then(|contents| contents.name().map(str::to_owned))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use miette::{Diagnostic, LabeledSpan, MietteDiagnostic, NamedSource, SourceSpan};
    use serde_json::{Value, json};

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
    struct PruneWarning;

    #[derive(Debug, thiserror::Error, Diagnostic)]
    #[error("bad \0 path")]
    #[diagnostic(severity(Advice), code(test::bad_path), url("https://example.com/\"a\\b\""))]
    struct InvalidPath {
        #[source]
        #[diagnostic_source]
        source: Case,
        #[source_code]
        text: NamedSource<&'static str>,
        #[label("bad path")]
        span: SourceSpan,
        #[related]
        related: Vec<MietteDiagnostic>,
    }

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
        assert_eq!(
            render(&error, Format::Json),
            [
                r#"{"message":"cannot download @acme/ui 1.0.0","severity":"error","causes":["connection refused"],"help":"check the network","labels":[],"related":[],"kind":"error"}"#
            ]
        );
    }

    #[test]
    fn an_error_is_one_json_line() {
        let error = Case { head: "OUT_DIR is not set", help: None, source: None };
        assert_eq!(
            render(&error, Format::Json),
            [
                r#"{"message":"OUT_DIR is not set","severity":"error","causes":[],"labels":[],"related":[],"kind":"error"}"#
            ]
        );
    }

    #[test]
    fn a_warning_has_its_own_severity() {
        assert_eq!(render(&PruneWarning, Format::Text), ["  ⚠ cannot prune the pins"]);
        assert_eq!(
            render(&PruneWarning, Format::Json),
            [
                r#"{"message":"cannot prune the pins","severity":"warning","causes":[],"labels":[],"related":[],"kind":"warning"}"#
            ]
        );
    }

    #[test]
    fn text_shows_the_label_and_location_without_neighbouring_secrets() {
        let prefix = "token = 'private'\npath = '";
        let diagnostic = miette::Report::new(
            MietteDiagnostic::new("invalid entry")
                .with_labels([LabeledSpan::at(prefix.len()..prefix.len() + 4, "bad path")]),
        )
        .with_source_code(NamedSource::new("sofi.toml", format!("{prefix}oops'\n")));
        let text = render(diagnostic.as_ref(), Format::Text).join("\n");
        assert!(text.contains("sofi.toml:2:9"), "{text}");
        assert!(text.contains("oops"));
        assert!(text.contains("bad path"));
        assert!(!text.contains("private"));
    }

    #[test]
    fn advice_with_a_control_character_keeps_its_json_fields() {
        let advice = InvalidPath {
            source: Case {
                head: "invalid name",
                help: Some("rename the path"),
                source: Some(Box::new(Case { head: "contains \0", help: None, source: None })),
            },
            text: NamedSource::new("source\0.txt", "path"),
            span: (0, 4).into(),
            related: vec![
                MietteDiagnostic::new("also invalid\n")
                    .with_url(r"https://example.com/a\b")
                    .with_labels([LabeledSpan::new(None, 1, 2)]),
            ],
        };
        let records = render(&advice, Format::Json);
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].lines().count(), 1);
        assert_eq!(
            serde_json::from_str::<Value>(&records[0]).unwrap(),
            json!({
                "message": "bad \0 path",
                "code": "test::bad_path",
                "severity": "advice",
                "causes": ["invalid name", "contains \0"],
                "url": "https://example.com/\"a\\b\"",
                "filename": "source\0.txt",
                "labels": [{"label": "bad path", "span": {"offset": 0, "length": 4}}],
                "related": [{
                    "message": "also invalid\n",
                    "severity": "error",
                    "causes": [],
                    "url": r"https://example.com/a\b",
                    "filename": "source\0.txt",
                    "labels": [{"span": {"offset": 1, "length": 2}}],
                    "related": [],
                }],
                "kind": "advice",
                "help": "rename the path",
            })
        );
    }
}

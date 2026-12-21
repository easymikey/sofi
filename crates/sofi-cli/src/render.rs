//! Renders CLI diagnostics. JSON records include a `kind` and the nearest
//! available help. Only text diagnostics use the stderr color policy.

use core::error::Error;
use core::fmt;
use core::iter::successors;
use core::num::NonZeroUsize;

use miette::{Diagnostic, GraphicalReportHandler, GraphicalTheme, Severity, SourceCode};
use serde_json::{Value, json};
use sofi_core::diagnostics;

pub(crate) use sofi_core::report::Format;

use crate::color::ColorChoice;

/// Keep the generator's display and source chain intact while exposing its typed code.
#[derive(Debug, thiserror::Error)]
#[error(transparent)]
pub(crate) struct GenerationError<'a>(pub(crate) &'a sofi::Error);

impl Diagnostic for GenerationError<'_> {
    fn code(&self) -> Option<Box<dyn fmt::Display + '_>> {
        Some(Box::new(self.0.diagnostic_code()))
    }

    fn source_code(&self) -> Option<&dyn SourceCode> {
        self.0.diagnostic_path()?;
        Some(self)
    }
}

// Only the filename is available. Do not invent labels or read the file again.
impl SourceCode for GenerationError<'_> {
    fn read_span<'a>(
        &'a self,
        span: &miette::SourceSpan,
        _before: usize,
        _after: usize,
    ) -> Result<Box<dyn miette::SpanContents<'a> + 'a>, miette::MietteError> {
        let path = self
            .0
            .diagnostic_path()
            .filter(|_| span.offset() == 0 && span.is_empty())
            .ok_or(miette::MietteError::OutOfBounds)?;
        Ok(Box::new(miette::MietteSpanContents::new_named(
            path.display().to_string(),
            b"",
            *span,
            0,
            0,
            0,
        )))
    }
}

/// A diagnostic as it appears in text mode.
struct TextDiagnostic<'a> {
    error: &'a dyn Diagnostic,
    color: ColorChoice,
}

impl fmt::Display for TextDiagnostic<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        GraphicalReportHandler::new_themed(theme(self.color))
            .with_urls(false)
            .with_wrap_lines(false)
            // Neighbouring configuration lines may contain credentials.
            .with_context_lines(0)
            .render_report(f, &TextNode::new(self.error))
    }
}

// Miette renders each typed cause and related diagnostic independently. Put a
// registered code in its actionable hint instead of repeating it in the header.
#[derive(Debug, thiserror::Error)]
#[error("{original}")]
struct TextNode<'a> {
    original: &'a dyn Diagnostic,
    entry: Option<&'static diagnostics::Entry>,
    cause: Option<Box<Self>>,
    source: Option<TextCause>,
    related: Vec<Self>,
}

impl<'a> TextNode<'a> {
    fn diagnostic(&self) -> &dyn Diagnostic {
        self
    }

    fn new(original: &'a dyn Diagnostic) -> Self {
        let cause = original.diagnostic_source().map(Self::new).map(Box::new);
        let source = original.source().filter(|_| cause.is_none()).map(TextCause::new);
        Self {
            original,
            entry: registered(original),
            cause,
            source,
            related: own_related(original).map(Self::new).collect(),
        }
    }
}

// Miette walks the standard source chain itself. Adapt every link, including
// generator errors that wrap a pins failure in manifest context.
#[derive(Debug, thiserror::Error)]
#[error("{message}")]
struct TextCause {
    message: String,
    source: Option<Box<Self>>,
}

impl TextCause {
    fn new(error: &(dyn Error + 'static)) -> Self {
        Self { message: cause_message(error), source: error.source().map(Self::new).map(Box::new) }
    }
}

// A build script returns an owned report rather than printing via TextNode.
// Keep normal core diagnostics downcastable, but never give the default
// miette handler a raw TOML source or the unredacted Display of sofi::Errors.
#[derive(Debug, thiserror::Error, Diagnostic)]
#[error("{detail}")]
#[diagnostic(forward(detail))]
struct BuildDiagnostic {
    detail: miette::MietteDiagnostic,
    source: Option<TextCause>,
    #[related]
    related: Vec<Self>,
}

impl BuildDiagnostic {
    fn new(error: &dyn Diagnostic) -> Self {
        let chain = || successors(Some(error), |node| node.diagnostic_source());
        let entry = chain().find_map(registered);
        let mut detail = miette::MietteDiagnostic::new(error.to_string());
        detail.code = entry.map(|item| item.code.to_owned());
        detail.help = chain()
            .find_map(Diagnostic::help)
            .map(|help| help.to_string())
            .or_else(|| entry.map(|item| item.help.to_owned()));
        Self {
            detail,
            source: error.source().map(TextCause::new),
            related: related_chain(error).map(Self::new).collect(),
        }
    }
}

fn has_toml_source(error: &dyn Diagnostic) -> bool {
    successors(error.source(), |source| (*source).source()).any(|source| {
        cause_ref::<toml_edit::de::Error>(source).is_some()
            || cause_ref::<toml_edit::TomlError>(source).is_some()
    }) || related_chain(error).any(has_toml_source)
}

pub(crate) fn build_report(error: sofi_core::error::Error) -> miette::Report {
    if has_toml_source(&error) {
        miette::Report::new(BuildDiagnostic::new(&error))
    } else {
        miette::Report::new(error)
    }
}

#[derive(Debug, thiserror::Error, Diagnostic)]
#[error("multiple generation errors")]
#[diagnostic(code(SOFI0959))]
struct BuildErrors(#[related] Vec<BuildDiagnostic>);

pub(crate) fn generation_report(errors: &sofi::Errors) -> miette::Report {
    let mut items = errors.iter().map(|error| BuildDiagnostic::new(&GenerationError(error)));
    match (items.next(), items.next()) {
        (Some(only), None) => miette::Report::new(only),
        (first, second) => {
            miette::Report::new(BuildErrors(first.into_iter().chain(second).chain(items).collect()))
        }
    }
}

/// Renders one standard cause, including before diff and lint flatten a chain.
pub(crate) fn cause_message(source: &(dyn Error + 'static)) -> String {
    toml_location(source).unwrap_or_else(|| source.to_string())
}

fn cause_ref<'a, T: Error + 'static>(source: &'a (dyn Error + 'static)) -> Option<&'a T> {
    source.downcast_ref::<T>().or_else(|| source.downcast_ref::<Box<T>>().map(Box::as_ref))
}

// toml_edit exposes byte spans but only prints line and column. Never pass its
// source excerpt, key path or rejected value to either CLI renderer.
fn toml_location(source: &(dyn Error + 'static)) -> Option<String> {
    let span = match cause_ref::<toml_edit::de::Error>(source) {
        Some(error) => error.span(),
        None => cause_ref::<toml_edit::TomlError>(source)?.span(),
    };
    let Some(span) = span else {
        return Some("invalid TOML configuration".to_owned());
    };
    let message = source.to_string();
    let coordinates = message
        .lines()
        .next()
        .and_then(|header| header.strip_prefix("TOML parse error at line "))
        .and_then(|line| line.split_once(", column "))
        .and_then(|(line, column)| {
            Some((line.parse::<NonZeroUsize>().ok()?, column.parse::<NonZeroUsize>().ok()?))
        });
    Some(match coordinates {
        Some((line, column)) => format!("TOML parse error at line {line}, column {column}"),
        None => format!("TOML parse error at byte {}", span.start),
    })
}

impl Diagnostic for TextNode<'_> {
    fn code(&self) -> Option<Box<dyn fmt::Display + '_>> {
        self.entry.is_none().then(|| self.original.code()).flatten()
    }

    fn help(&self) -> Option<Box<dyn fmt::Display + '_>> {
        text_help(self)
    }

    fn severity(&self) -> Option<Severity> {
        self.original.severity()
    }

    fn url(&self) -> Option<Box<dyn fmt::Display + '_>> {
        self.original.url()
    }

    fn source_code(&self) -> Option<&dyn SourceCode> {
        self.original.source_code()
    }

    fn labels(&self) -> Option<Box<dyn Iterator<Item = miette::LabeledSpan> + '_>> {
        self.original.labels()
    }

    fn diagnostic_source(&self) -> Option<&dyn Diagnostic> {
        self.cause.as_deref().map(Self::diagnostic)
    }

    fn related(&self) -> Option<Box<dyn Iterator<Item = &dyn Diagnostic> + '_>> {
        Some(Box::new(self.related.iter().map(Self::diagnostic)))
    }
}

fn text_help<'a>(node: &TextNode<'a>) -> Option<Box<dyn fmt::Display + 'a>> {
    let Some(entry) = node.entry else { return node.original.help() };
    // Forwarding wrappers expose their cause's native help to API callers.
    // Miette already renders the same hint on that cause.
    if node.cause.as_ref().and_then(|c| c.entry).is_some_and(|cause| entry.code == cause.code) {
        return None;
    }
    let help = node.original.help().unwrap_or_else(|| Box::new(entry.help));
    Some(Box::new(format!("{help}\nRun `sofi explain {}` for details.", entry.code)))
}

fn registered(error: &dyn Diagnostic) -> Option<&'static diagnostics::Entry> {
    diagnostics::lookup(&error.code()?.to_string())
}

// A miette `forward` wrapper exposes its source's related items too. Visit
// those on the source, not twice. Distinct siblings can share a code.
fn own_related(error: &dyn Diagnostic) -> impl Iterator<Item = &dyn Diagnostic> {
    let cause = error.diagnostic_source();
    let forwarded = cause.is_some_and(|inner| {
        error.related().into_iter().flatten().map(std::ptr::from_ref).eq(inner
            .related()
            .into_iter()
            .flatten()
            .map(std::ptr::from_ref))
    });
    error.related().into_iter().flatten().filter(move |_| !forwarded)
}

// JSON flattens diagnostic sources into cause strings. Retain the related
// diagnostics of each nested aggregate alongside those strings.
fn related_chain(error: &dyn Diagnostic) -> impl Iterator<Item = &dyn Diagnostic> {
    successors(Some(error), |node| node.diagnostic_source()).flat_map(own_related)
}

fn theme(color: ColorChoice) -> GraphicalTheme {
    if color.use_color() { GraphicalTheme::unicode() } else { GraphicalTheme::unicode_nocolor() }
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

/// Renders a diagnostic with automatic stderr color detection.
pub(crate) fn render(error: &dyn Diagnostic, format: Format) -> Vec<String> {
    let message = render_with_color(error, format, ColorChoice::auto());
    match format {
        Format::Text => message.lines().map(str::to_owned).collect(),
        Format::Json => vec![message],
    }
}

/// Renders a graphical report in text mode or one compact record in JSON mode.
pub(crate) fn render_with_color(
    error: &dyn Diagnostic,
    format: Format,
    color: ColorChoice,
) -> String {
    match format {
        Format::Text => TextDiagnostic { error, color }.to_string(),
        Format::Json => json_report(error, None, true).to_string(),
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
    let code = error.code().map(|code| code.to_string());
    let entry = match &code {
        Some(code) => diagnostics::lookup(code),
        None => successors(error.diagnostic_source(), |cause| cause.diagnostic_source())
            .find_map(registered),
    };
    let code = code.map(Value::from).or_else(|| entry.map(|entry| entry.code.into()));
    let own_help = error.help().map(|help| Value::from(help.to_string()));
    let fallback_help = if (root || entry.is_some()) && own_help.is_none() {
        successors(error.diagnostic_source(), |cause| cause.diagnostic_source())
            .find_map(Diagnostic::help)
            .map(|help| Value::from(help.to_string()))
            .or_else(|| entry.map(|entry| entry.help.into()))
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
    let related = related_chain(error).map(|item| json_report(item, source, false));
    let fields = [
        ("message", Some(error.to_string().into())),
        ("code", code),
        ("severity", Some(severity.into())),
        ("causes", Some(Value::Array(cause_messages(error).collect()))),
        ("url", error.url().map(|url| url.to_string().into())),
        ("help", own_help),
        ("filename", source.map(|source| filename(error, source).into())),
        ("labels", Some(Value::Array(labels.collect()))),
        ("related", Some(Value::Array(related.collect()))),
        ("kind", root.then_some(severity.into())),
        ("help", fallback_help),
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
        Cause::Standard(source) => cause_message(source).into(),
    })
}

fn filename(error: &dyn Diagnostic, source: &dyn SourceCode) -> String {
    // Generator diagnostics can name a file without having its text or a label.
    let span = error
        .labels()
        .and_then(|mut labels| labels.next())
        .map(|label| *label.inner())
        .unwrap_or_else(|| (0, 0).into());
    source
        .read_span(&span, 0, 0)
        .ok()
        .and_then(|contents| contents.name().map(str::to_owned))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use miette::{Diagnostic, LabeledSpan, MietteDiagnostic, NamedSource, SourceSpan};
    use serde_json::{Value, json};
    use sofi_core::{
        config::{ConfigDocument, Error as ConfigError},
        fetch,
        package_name::PackageId,
    };

    use crate::color::ColorChoice;
    use crate::generate::report::render_errors;
    use crate::render::{Format, GenerationError, render, render_with_color};

    const INVALID_TOML: &str = "[package]\ntoken = 'private-marker' !";

    #[rstest::rstest]
    #[case::read(toml_edit::de::from_str::<String>(INVALID_TOML).unwrap_err())]
    #[case::edit(INVALID_TOML.parse::<toml_edit::DocumentMut>().unwrap_err())]
    fn native_toml_causes_show_only_coordinates_with_or_without_a_box(
        #[case] error: impl core::error::Error + 'static,
    ) {
        let expected = "TOML parse error at line 2, column 26";
        assert_eq!(crate::render::cause_message(&error), expected);
        assert_eq!(crate::render::cause_message(&Box::new(error)), expected);
    }

    #[rstest::rstest]
    fn toml_reports_keep_coordinates_but_not_rejected_values(
        #[values(Format::Text, Format::Json)] format: Format,
    ) {
        let text = "[dependencies]\nui = { backend = 'private-marker' }";
        let problems =
            sofi_core::config::read_file(std::path::Path::new("sofi.toml"), text).unwrap_err();
        let error = sofi_core::error::Error::from(problems);
        let report = render(&error, format).join("\n");
        assert!(report.contains("line 2, column 18"), "{report}");
        assert!(!report.contains("private-marker"));
    }

    #[test]
    fn a_spanless_pin_error_keeps_its_api_context_but_only_shows_a_safe_fallback() {
        let input = "[pins]\nprivate-marker = {}";
        let error = ConfigDocument::parse(std::path::Path::new("sofi.toml"), input).unwrap_err();
        assert!(matches!(
            &error,
            ConfigError::Toml { source, .. }
                if source.span().is_none()
                    && source.message() == "pin private-marker is missing string field `version`"
        ));
        let text = render(&error, Format::Text).join("\n");
        assert!(text.contains("invalid TOML configuration"));
        assert!(!text.contains("private-marker"));
        let json = &render(&error, Format::Json)[0];
        assert!(!json.contains("private-marker"));
        let record: Value = serde_json::from_str(json).unwrap();
        assert_eq!(record["causes"], json!(["invalid TOML configuration"]));
    }

    #[test]
    fn a_build_reports_one_leaf_or_each_related_failure_in_order() {
        let source = toml_edit::de::from_str::<String>(INVALID_TOML).unwrap_err();
        let errors = sofi::Errors::from(sofi::Error::Pins {
            path: "sofi.toml".into(),
            source: Box::new(source),
        });
        let single = crate::render::generation_report(&errors);
        assert_eq!(single.code().unwrap().to_string(), "SOFI0501");
        assert!(!format!("{single:?}").contains("private-marker"));
        let combined =
            crate::render::generation_report(&errors.combine(sofi::Error::OutDir.into()));
        assert_eq!(combined.code().unwrap().to_string(), "SOFI0959");
        let codes: Vec<_> =
            combined.related().unwrap().map(|item| item.code().unwrap().to_string()).collect();
        assert_eq!(codes, ["SOFI0501", "SOFI0507"]);
        assert!(!format!("{combined:?}").contains("private-marker"));
    }

    #[derive(Debug, thiserror::Error, Diagnostic)]
    #[error("cannot use the project")]
    #[diagnostic(forward(source))]
    struct ProjectFailure {
        #[diagnostic_source]
        source: sofi_core::error::Error,
    }

    #[test]
    fn forwarding_an_aggregate_preserves_distinct_siblings_without_repeating_them() {
        let config = "[dependencies]\na = {}\nb = {}";
        let problems =
            sofi_core::config::read_file(std::path::Path::new("sofi.toml"), config).unwrap_err();
        let error = ProjectFailure { source: problems.into() };
        let text = render(&error, Format::Text).join("\n");
        assert_eq!(text.matches("SOFI0221").count(), 1, "{text}");
        assert_eq!(text.matches("SOFI0211").count(), 2, "{text}");
        let record: Value = serde_json::from_str(&render(&error, Format::Json)[0]).unwrap();
        assert_eq!(record["code"], "SOFI0221");
        assert_eq!(record["related"].as_array().unwrap().len(), 2);
        assert_eq!(record["related"][0]["code"], "SOFI0211");
        assert_eq!(record["related"][1]["code"], "SOFI0211");
    }

    #[test]
    fn a_download_reports_forwarded_help_once_and_keeps_the_cause() {
        let id = PackageId { name: "kit".parse().unwrap(), version: "1.0.0".parse().unwrap() };
        let help = "check read permission on packages.example";
        let source = fetch::RegistryError::Unauthorized {
            name: id.name.clone(),
            authority: "packages.example".into(),
            status: 403,
            help: help.into(),
        };
        let error = fetch::Error::Download { id, source };
        let text = render(&error, Format::Text).join("\n");
        assert_eq!(text.matches("sofi explain SOFI0315").count(), 1, "{text}");
        assert_eq!(text.matches(help).count(), 1, "{text}");
        let record: Value = serde_json::from_str(&render(&error, Format::Json)[0]).unwrap();
        assert_eq!(record["code"], "SOFI0315");
        assert_eq!(record["help"], help);
        assert_eq!(record["causes"], json!(["packages.example returned HTTP 403 for kit"]));
    }

    #[test]
    fn generation_reports_preserve_manifest_and_placement_causes() {
        let error = sofi::Error::In {
            manifest: "lib/cem.json".into(),
            error: Box::new(sofi::Error::Placement {
                path: "../ui.rs".into(),
                problem: sofi::PlacementProblem::Parent,
            }),
        };
        let report = |format| render_errors([GenerationError(&error)], format);
        let json = report(Format::Json);
        assert_eq!(json.status, sofi_core::report::ExitStatus::Error);
        assert_eq!(json.stderr.len(), 1);
        let record: Value = serde_json::from_str(&json.stderr[0]).unwrap();
        assert_eq!(record["code"], "SOFI0515");
        assert_eq!(record["filename"], "lib/cem.json");
        assert_eq!(record["message"], "cannot generate from lib/cem.json");
        assert_eq!(
            record["causes"],
            json!(["cannot place \"../ui.rs\"", "the path has a `..` component"])
        );
        assert_eq!(record["labels"], json!([]));
        let text = report(Format::Text).stderr.join("\n");
        assert!(text.contains("sofi explain SOFI0515"));
        assert!(text.contains(record["help"].as_str().unwrap()));
    }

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
    fn color_overrides_affect_only_text_diagnostics() {
        let error = MietteDiagnostic::new("bad arguments").with_code("SOFI0001");
        let always = render_with_color(&error, Format::Text, ColorChoice::Always);
        let never = render_with_color(&error, Format::Text, ColorChoice::Never);
        assert!(always.contains("\x1b["), "{always:?}");
        assert!(!never.contains('\x1b'), "{never:?}");
        assert!(never.contains("bad arguments"));
        assert_eq!(
            render_with_color(&error, Format::Json, ColorChoice::Always),
            render_with_color(&error, Format::Json, ColorChoice::Never)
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

    #[derive(Debug, thiserror::Error, Diagnostic)]
    #[error("cannot run command")]
    struct Context {
        #[source]
        #[diagnostic_source]
        source: MietteDiagnostic,
        #[related]
        related: Vec<MietteDiagnostic>,
    }

    #[test]
    fn typed_causes_and_related_diagnostics_keep_their_own_codes_and_help() {
        let error = Context {
            source: MietteDiagnostic::new("bad arguments").with_code("SOFI0001"),
            related: vec![
                MietteDiagnostic::new("unknown code")
                    .with_code("SOFI0002")
                    .with_help("try another code"),
            ],
        };
        let help = sofi_core::diagnostics::lookup("SOFI0001").unwrap().help;
        let text = render(&error, Format::Text).join("\n");
        assert_eq!(text.matches("SOFI0001").count(), 1, "{text}");
        assert_eq!(text.matches("SOFI0002").count(), 1, "{text}");
        assert!(text.contains("sofi explain SOFI0001"), "{text}");
        assert!(text.contains("sofi explain SOFI0002"), "{text}");
        assert!(text.contains(help));
        assert!(text.contains("try another code"));
        assert!(!text.contains('\x1b'));
        let record: Value = serde_json::from_str(&render(&error, Format::Json)[0]).unwrap();
        assert_eq!(record["code"], "SOFI0001");
        assert_eq!(record["help"], help);
        assert_eq!(record["causes"], json!(["bad arguments"]));
        assert_eq!(record["related"][0]["code"], "SOFI0002");
        assert_eq!(record["related"][0]["help"], "try another code");
    }

    #[test]
    fn registered_diagnostic_keeps_labels_without_exposing_adjacent_credentials() {
        let prefix = "token = 'private'\npath = '";
        let error = miette::Report::new(
            MietteDiagnostic::new("invalid entry")
                .with_code("SOFI0001")
                .with_labels([LabeledSpan::at(prefix.len()..prefix.len() + 4, "bad path")]),
        )
        .with_source_code(NamedSource::new("sofi.toml", format!("{prefix}oops'\n")));
        let text = render(error.as_ref(), Format::Text).join("\n");
        assert!(text.contains("sofi.toml:2:9"));
        assert!(text.contains("sofi explain SOFI0001"));
        assert!(!text.contains("private"));
        let records = render(error.as_ref(), Format::Json);
        assert!(!records[0].contains("private"));
        let record: Value = serde_json::from_str(&records[0]).unwrap();
        assert_eq!(record["code"], "SOFI0001");
        assert_eq!(record["filename"], "sofi.toml");
        assert_eq!(record["labels"][0]["label"], "bad path");
    }
}

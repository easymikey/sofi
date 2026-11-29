//! What a `sofi gen` run tells its user, as lines: errors in, text or JSON
//! lines out. Pure: `main.rs` prints them.
use crate::render::{Format, render};

/// The lines for stdout and for stderr. Reports combine: `Default` is empty
/// and `FromIterator` concatenates.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Report {
    /// Lines for stdout.
    pub stdout: Vec<String>,
    /// Lines for stderr.
    pub stderr: Vec<String>,
}

impl FromIterator<Report> for Report {
    fn from_iter<I: IntoIterator<Item = Self>>(iter: I) -> Self {
        let (out, err): (Vec<_>, Vec<_>) =
            iter.into_iter().map(|report| (report.stdout, report.stderr)).unzip();
        Self {
            stdout: out.into_iter().flatten().collect(),
            stderr: err.into_iter().flatten().collect(),
        }
    }
}

/// The lines of each of `errors`, as [`render`] gives them.
pub(crate) fn render_errors(
    errors: impl IntoIterator<Item = impl miette::Diagnostic>,
    format: Format,
) -> Report {
    Report {
        stdout: Vec::new(),
        stderr: errors.into_iter().flat_map(|error| render(&error, format)).collect(),
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use sofi::{Error, PlacementProblem};

    use super::{Format, render_errors};
    use crate::render::GenerationError;

    #[test]
    fn an_error_prints_its_cause() {
        let error = Error::In {
            manifest: PathBuf::from("a.json"),
            error: Box::new(Error::Placement {
                path: PathBuf::new(),
                problem: PlacementProblem::Empty,
            }),
        };
        assert_eq!(
            render_errors([GenerationError(&error)], Format::Text).stderr,
            [
                "  × cannot generate from a.json",
                "  ├─▶ cannot place \"\"",
                "  ╰─▶ the path is empty"
            ]
        );
    }

    #[test]
    fn an_error_is_one_json_object() {
        assert_eq!(
            render_errors([GenerationError(&Error::OutDir)], Format::Json).stderr,
            [
                r#"{"message":"OUT_DIR is not set, run from a build script","severity":"error","causes":[],"labels":[],"related":[],"kind":"error"}"#
            ]
        );
    }
}

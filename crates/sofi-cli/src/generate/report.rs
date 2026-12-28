//! Error rendering for `sofi gen` pre-plan job problems.
use sofi_core::report::{ExitStatus, Format, Report};

use crate::render::render;

/// Renders `errors` onto stderr in `format` with [`ExitStatus::Error`].
pub(crate) fn render_errors(
    errors: impl IntoIterator<Item = impl miette::Diagnostic>,
    format: Format,
) -> Report {
    Report { stderr: error_lines(errors, format), status: ExitStatus::Error, ..Report::default() }
}

pub(crate) fn error_lines(
    errors: impl IntoIterator<Item = impl miette::Diagnostic>,
    format: Format,
) -> Vec<String> {
    errors.into_iter().flat_map(|error| render(&error, format)).collect()
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use sofi::{Error, PlacementProblem};
    use sofi_core::report::Format;

    use crate::{generate::report::render_errors, render::GenerationError};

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
                "  ╰─▶ the path is empty",
                "  help: Give the placement a file or directory name relative to the output root.",
                "        Run `sofi explain SOFI0516` for details."
            ]
        );
    }

    #[test]
    fn an_error_is_one_json_object() {
        assert_eq!(
            render_errors([GenerationError(&Error::OutDir)], Format::Json).stderr,
            [
                r#"{"message":"OUT_DIR is not set, run from a build script","code":"SOFI0507","severity":"error","causes":[],"labels":[],"related":[],"kind":"error","help":"Call run from build.rs or use write_to with an explicit directory."}"#
            ]
        );
    }
}

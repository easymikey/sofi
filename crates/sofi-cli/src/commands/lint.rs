//! `sofi lint`: custom elements in HTML and maud files against a manifest.

use std::{
    ops::ControlFlow,
    path::{Path, PathBuf},
};

use sofi_codegen::{Errors, Generated};

use super::generate::job::RenameRule;
use crate::render::Format;
use crate::{
    Outcome,
    render::{self, CoreError},
};

#[derive(Debug, clap::Args)]
pub(crate) struct Lint {
    /// The custom-elements.json the markup uses
    #[arg(long)]
    manifest: PathBuf,
    /// Directory of the `.d.ts` files the manifest's module paths map onto [default: `types` in the package.json next to the manifest, else the manifest's directory]
    #[arg(long)]
    types: Option<PathBuf>,
    /// Rename tags as `sofi gen --rename` does, for example `sl-*=acme-*`; repeatable, the first rule that matches renames the tag
    #[arg(long, value_name = "FROM=TO")]
    rename: Vec<RenameRule>,
    /// How findings are printed on stdout: `text`, or `json` for one object per line
    #[arg(long, value_enum, default_value_t = Format::Text)]
    format: Format,
    /// HTML files, and `.rs` files whose maud `html! { … }` blocks are checked
    #[arg(required = true)]
    files: Vec<PathBuf>,
}

/// Prints every finding on stdout; failure when there is one or a file
/// cannot be read.
pub(crate) fn lint(args: &Lint, stderr: &mut impl std::io::Write) -> Outcome {
    let generated = match described(args) {
        Ok(generated) => generated,
        Err(errors) => {
            return render::fail(stderr, errors.into_iter().map(CoreError::from), args.format);
        }
    };
    let linter = sofi_codegen::Linter::new(&generated);
    let stdout = &mut std::io::stdout().lock();
    let ended = args.files.iter().try_fold(Outcome::Clean, |code, file| {
        let findings = match read(file) {
            Ok(source) => linter.check(&source, syntax_of(file)),
            Err(error) => return ControlFlow::Break(render::fail(stderr, [error], args.format)),
        };
        findings
            .iter()
            .map(|finding| finding_line(file, finding, args.format))
            .try_fold(code, |_, line| print_line(stdout, &line))
    });
    match ended {
        ControlFlow::Break(code) | ControlFlow::Continue(code) => code,
    }
}

/// The elements of `args.manifest`, renamed as `args.rename` says.
fn described(args: &Lint) -> Result<Generated, Errors> {
    let elements = args
        .rename
        .iter()
        .fold(sofi_codegen::html::Elements::new(&args.manifest), |elements, rule| {
            elements.rename(&rule.from, &rule.to)
        });
    args.types.iter().fold(elements, sofi_codegen::Elements::types).generate()
}

/// Which markup `file` holds: maud in `.rs` files, else HTML.
fn syntax_of(file: &Path) -> sofi_codegen::Syntax {
    if file.extension().is_some_and(|ext| ext == "rs") {
        sofi_codegen::Syntax::Maud
    } else {
        sofi_codegen::Syntax::Html
    }
}

/// How `finding` in `file` is printed in `format`.
fn finding_line(file: &Path, finding: &sofi_codegen::Finding, format: Format) -> String {
    match format {
        Format::Json => serde_json::json!({
            "kind": "finding",
            "file": file,
            "line": finding.line,
            "tag": finding.tag,
            "message": finding.to_string(),
        })
        .to_string(),
        Format::Text => format!("{}:{}: {finding}", file.display(), finding.line),
    }
}

/// Prints one finding `line`; a finding drifts the run, a closed stdout ends it.
fn print_line(stdout: &mut impl std::io::Write, line: &str) -> ControlFlow<Outcome, Outcome> {
    if writeln!(stdout, "{line}").is_err() {
        ControlFlow::Break(Outcome::Drift)
    } else {
        ControlFlow::Continue(Outcome::Drift)
    }
}

fn read(path: &Path) -> Result<String, CoreError> {
    std::fs::read_to_string(path)
        .map_err(|source| sofi_codegen::Error::Read { path: path.to_path_buf(), source }.into())
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::{Format, Lint, described};
    use crate::render::{CoreError, words};

    #[test]
    fn each_tag_a_rename_breaks_is_its_own_error() -> Result<(), Box<dyn std::error::Error>> {
        let args = Lint {
            manifest: PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../sofi-codegen/tests/fixtures/diff-old.json"),
            types: None,
            rename: vec!["x-*=X-*".parse()?],
            format: Format::Text,
            files: Vec::new(),
        };
        let lines: Vec<String> = described(&args)
            .err()
            .into_iter()
            .flatten()
            .flat_map(|error| words(&CoreError::from(error)))
            .collect();
        assert_eq!(
            lines,
            [
                r#"renaming <x-button> with "x-*" = "X-*" gives "X-button", which is not a custom element name"#,
                r#"renaming <x-old> with "x-*" = "X-*" gives "X-old", which is not a custom element name"#,
            ]
        );
        Ok(())
    }
}

//! `sofi lint`: custom elements in HTML and maud files against a manifest.

use std::{
    ops::ControlFlow,
    path::{Path, PathBuf},
};

use sofi_core::Error;

use super::generate::{
    job::RenameRule,
    report::{Format, fail},
};
use crate::Outcome;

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
    let elements = args
        .rename
        .iter()
        .fold(sofi_core::html::Elements::new(&args.manifest), |elements, rule| {
            elements.rename(&rule.from, &rule.to)
        });
    let described = args.types.iter().fold(elements, sofi_core::Elements::types).generate();
    let generated = match described {
        Ok(generated) => generated,
        Err(errors) => {
            return fail(stderr, errors.to_string(), args.format);
        }
    };
    let linter = sofi_core::Linter::new(&generated);
    let stdout = &mut std::io::stdout().lock();
    let ended = args.files.iter().try_fold(Outcome::Clean, |code, file| {
        let findings = match read(file) {
            Ok(source) => linter.check(&source, syntax_of(file)),
            Err(error) => return ControlFlow::Break(fail(stderr, error.to_string(), args.format)),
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

/// Which markup `file` holds: maud in `.rs` files, else HTML.
fn syntax_of(file: &Path) -> sofi_core::Syntax {
    if file.extension().is_some_and(|ext| ext == "rs") {
        sofi_core::Syntax::Maud
    } else {
        sofi_core::Syntax::Html
    }
}

/// How `finding` in `file` is printed in `format`.
fn finding_line(file: &Path, finding: &sofi_core::Finding, format: Format) -> String {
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

fn read(path: &Path) -> Result<String, Error> {
    std::fs::read_to_string(path).map_err(|source| Error::Read { path: path.to_path_buf(), source })
}

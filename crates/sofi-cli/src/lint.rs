// style: legacy
//! `sofi lint`: custom elements in HTML and maud files against a manifest.

use std::{io::Write as _, ops::ControlFlow, path::PathBuf};

use crate::{Format, Outcome, config::RenameRule, read};

#[derive(Debug, clap::Args)]
pub(crate) struct Lint {
    /// The custom-elements.json the markup uses.
    #[arg(long)]
    manifest: PathBuf,
    /// Directory of the `.d.ts` files the manifest's module paths map onto;
    /// default: `types` in package.json next to the manifest, else the
    /// manifest's directory.
    #[arg(long)]
    types: Option<PathBuf>,
    /// Rename tags: `FROM=TO`, as in `sofi gen`; repeatable, the first rule
    /// that matches a tag renames it.
    #[arg(long, value_name = "FROM=TO")]
    rename: Vec<RenameRule>,
    /// How findings are printed on stdout: `json` is one object per line.
    #[arg(long, value_enum, default_value_t = Format::Text)]
    format: Format,
    /// HTML files, and `.rs` files whose maud `html! { … }` blocks are
    /// checked.
    #[arg(required = true)]
    files: Vec<PathBuf>,
}

/// Prints every finding on stdout; failure when there is one or a file
/// cannot be read.
pub(crate) fn lint(args: &Lint, stderr: &mut impl std::io::Write) -> Outcome {
    let elements = args.rename.iter().fold(
        sofi_core::html::Elements::new(&args.manifest),
        |elements, rule| elements.rename(&rule.from, &rule.to),
    );
    let described = args
        .types
        .iter()
        .fold(elements, sofi_core::Elements::types)
        .generate();
    let generated = match described {
        Ok(generated) => generated,
        Err(errors) => {
            return crate::report::fail(stderr, errors.to_string(), args.format);
        }
    };
    let linter = sofi_core::Linter::new(&generated);
    let mut stdout = std::io::stdout().lock();
    let ended = args.files.iter().try_fold(Outcome::Clean, |code, file| {
        let syntax = if file.extension().is_some_and(|ext| ext == "rs") {
            sofi_core::Syntax::Maud
        } else {
            sofi_core::Syntax::Html
        };
        let findings = match read(file) {
            Ok(source) => linter.check(&source, syntax),
            Err(error) => {
                return ControlFlow::Break(crate::report::fail(
                    stderr,
                    error.to_string(),
                    args.format,
                ));
            }
        };
        findings.iter().try_fold(code, |_, finding| {
            let line = match args.format {
                Format::Json => serde_json::json!({
                    "kind": "finding",
                    "file": file,
                    "line": finding.line,
                    "tag": finding.tag,
                    "message": finding.to_string(),
                })
                .to_string(),
                Format::Text => {
                    format!("{}:{}: {finding}", file.display(), finding.line)
                }
            };
            if writeln!(stdout, "{line}").is_err() {
                ControlFlow::Break(Outcome::Drift)
            } else {
                ControlFlow::Continue(Outcome::Drift)
            }
        })
    });
    match ended {
        ControlFlow::Break(code) | ControlFlow::Continue(code) => code,
    }
}

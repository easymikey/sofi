// style: legacy
//! `sofi lint`: custom elements in HTML and maud files against a manifest.

use std::{io::Write as _, path::PathBuf};

use crate::{Format, Outcome, config::RenameRule, read};

#[derive(Debug, clap::Args)]
pub(crate) struct Lint {
    /// The custom-elements.json the markup uses.
    #[arg(long)]
    manifest: PathBuf,
    /// Directory the manifest's module paths are relative to, searched for
    /// `.d.ts` files; default: none.
    #[arg(long)]
    package: Option<PathBuf>,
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
        .package
        .iter()
        .fold(elements, sofi_core::Elements::types)
        .generate();
    let generated = match described {
        Ok(generated) => generated,
        Err(errors) => {
            drop(writeln!(stderr, "sofi: {errors}"));
            return Outcome::Failed;
        }
    };
    let linter = sofi_core::Linter::new(&generated);
    let mut stdout = std::io::stdout().lock();
    let mut code = Outcome::Clean;
    for file in &args.files {
        let syntax = if file.extension().is_some_and(|ext| ext == "rs") {
            sofi_core::Syntax::Maud
        } else {
            sofi_core::Syntax::Html
        };
        let findings = read(file).map(|source| linter.check(&source, syntax));
        let findings = match findings {
            Ok(findings) => findings,
            Err(error) => {
                drop(writeln!(stderr, "sofi: {error}"));
                return Outcome::Failed;
            }
        };
        for finding in &findings {
            code = Outcome::Drift;
            let line = match args.format {
                Format::Json => serde_json::json!({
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
                return code;
            }
        }
    }
    code
}

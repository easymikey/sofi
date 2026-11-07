// style: legacy
//! `sofi lint`: custom elements in HTML and maud files against a manifest.

use std::{io::Write as _, path::PathBuf, process::ExitCode};

use crate::{Format, read};

#[derive(Debug, clap::Args)]
pub(crate) struct Lint {
    /// The custom-elements.json the markup uses.
    #[arg(long)]
    manifest: PathBuf,
    /// Directory the manifest's module paths are relative to, searched for
    /// `.d.ts` files; default: none.
    #[arg(long)]
    package: Option<PathBuf>,
    /// Rename tags starting with this prefix (default: every tag) to
    /// `--tag-prefix-to`, as in `sofi gen`.
    #[arg(long, default_value = "")]
    tag_prefix_from: String,
    /// The prefix that replaces `--tag-prefix-from`.
    #[arg(long, default_value = "")]
    tag_prefix_to: String,
    /// Appended to every renamed tag.
    #[arg(long, default_value = "")]
    tag_suffix: String,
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
pub(crate) fn lint(args: &Lint, stderr: &mut impl std::io::Write) -> ExitCode {
    let options = sofi_core::Options {
        tag_prefix_from: &args.tag_prefix_from,
        tag_prefix_to: &args.tag_prefix_to,
        tag_suffix: &args.tag_suffix,
        ..sofi_core::Options::default()
    };
    let manifest = match read(&args.manifest) {
        Ok(manifest) => manifest,
        Err(error) => {
            drop(writeln!(stderr, "sofi: {error}"));
            return ExitCode::FAILURE;
        }
    };
    let mut stdout = std::io::stdout().lock();
    let mut code = ExitCode::SUCCESS;
    for file in &args.files {
        let syntax = if file.extension().is_some_and(|ext| ext == "rs") {
            sofi_core::Syntax::Maud
        } else {
            sofi_core::Syntax::Html
        };
        let findings = read(file).and_then(|source| {
            sofi_core::lint(
                &manifest,
                args.package.as_deref(),
                &options,
                &source,
                syntax,
            )
        });
        let findings = match findings {
            Ok(findings) => findings,
            Err(error) => {
                drop(writeln!(stderr, "sofi: {error}"));
                return ExitCode::FAILURE;
            }
        };
        for finding in &findings {
            code = ExitCode::FAILURE;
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

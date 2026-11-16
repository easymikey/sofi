//! The cargo side: `OUT_DIR`, and what a build script tells cargo.
use std::{collections::BTreeSet, io::Write, path::PathBuf};

use crate::{Codegen, Effect, Error, Errors, Input, codegen::Link};

/// [`Codegen::run`] with the `OUT_DIR` result and the output given.
/// Without an `OUT_DIR` nothing is printed: cargo would watch files of a
/// build that cannot run.
pub(super) fn run_in(
    plan: &Codegen,
    out: Result<PathBuf, Error>,
    stdout: &mut impl Write,
) -> Result<(), Errors> {
    let staged = plan.stage(|dir| Link::Include(dir));
    let manifests = staged.manifests.clone();
    let has_out = out.is_ok();
    let effects = staged.resolve(out);
    let rerun = rerun_lines(&manifests, effects.as_deref().unwrap_or_default());
    has_out.then(|| print_all(stdout, &rerun)).transpose()?;
    let effects = effects?;
    crate::files::write::apply(&effects)?;
    print_all(stdout, &warning_lines(&effects)).map_err(Errors::from)
}

/// `cargo::rerun-if-changed=` for the manifests, also of a placement that
/// failed, and every [`Effect::Input`] of the project, each file once. A
/// cached package does not change under its version, which the lock names.
fn rerun_lines(manifests: &[PathBuf], effects: &[Effect]) -> String {
    let read = effects.iter().filter_map(|effect| match effect {
        Effect::Input { file: Input::Project { path } } => Some(path),
        Effect::Input { file: Input::Cached { .. } }
        | Effect::Write { .. }
        | Effect::Remove { .. }
        | Effect::Keep { .. }
        | Effect::Warn { .. }
        | Effect::Features { .. } => None,
    });
    manifests
        .iter()
        .chain(read)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .map(|file| format!("cargo::rerun-if-changed={}\n", file.display()))
        .collect::<Vec<_>>()
        .concat()
}

/// `cargo::warning=` for every [`Effect::Warn`], and for every
/// [`Effect::Features`] the table to add to Cargo.toml, a line each.
fn warning_lines(effects: &[Effect]) -> String {
    effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::Warn { manifest, diagnostic } => {
                Some(format!("{}: {diagnostic}", manifest.display()))
            }
            Effect::Features { dir, table } => {
                Some(format!("add to Cargo.toml for the features of {}:\n{table}", dir.display()))
            }
            Effect::Input { .. }
            | Effect::Write { .. }
            | Effect::Remove { .. }
            | Effect::Keep { .. } => None,
        })
        .map(|text| warnings(&text))
        .collect()
}

/// `text` as `cargo::warning=` lines, split at every `\n` and `\r`, so text
/// from a manifest cannot start a line with another cargo instruction.
fn warnings(text: &str) -> String {
    text.split(['\n', '\r'])
        .filter(|line| !line.is_empty())
        .map(|line| ["cargo::warning=", line, "\n"].concat())
        .collect()
}

/// Writes `text` to `stdout`.
fn print_all(stdout: &mut impl Write, text: &str) -> Result<(), Error> {
    stdout.write_all(text.as_bytes()).map_err(Error::Stdout)
}

/// An output that fails on any write, so a test sees that something was
/// printed. Outside `tests` to keep its methods within the nesting limit.
#[cfg(test)]
struct Closed;

#[cfg(test)]
impl Write for Closed {
    fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
        Err(std::io::Error::other("printed"))
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::placement::FeatureTable;

    #[test]
    fn a_failed_print_is_a_stdout_error() {
        assert!(matches!(print_all(&mut Closed, "text"), Err(Error::Stdout(_))));
    }

    #[test]
    fn manifest_text_cannot_inject_cargo_instructions() {
        let effects = [Effect::Warn {
            manifest: PathBuf::from("custom-elements.json"),
            diagnostic: crate::Diagnostic::InvalidPackageJson {
                path: PathBuf::from("package.json"),
                problem: "x\ncargo::rustc-link-arg=-evil\rcargo::rustc-env=A=B".to_owned(),
            },
        }];
        let lines = warning_lines(&effects);
        assert!(
            lines.lines().all(|line| line.starts_with("cargo::warning=") && !line.contains('\r')),
            "{lines:?}"
        );
    }

    #[test]
    fn rerun_lines_name_each_manifest_and_input_once() {
        let input =
            |path: &str| Effect::Input { file: Input::Project { path: PathBuf::from(path) } };
        let lit = Input::Cached { name: "lit".to_owned(), version: "3.3.1".to_owned() };
        let lines = rerun_lines(
            &[PathBuf::from("a.json"), PathBuf::from("bad.json")],
            &[
                input("a.json"),
                input("a/package.json"),
                input("a/x.d.ts"),
                Effect::Input { file: lit },
            ],
        );
        assert_eq!(
            lines,
            "cargo::rerun-if-changed=a/package.json\n\
             cargo::rerun-if-changed=a/x.d.ts\n\
             cargo::rerun-if-changed=a.json\n\
             cargo::rerun-if-changed=bad.json\n"
        );
    }

    #[test]
    fn without_out_dir_nothing_is_printed() {
        let plan = Codegen::file("a.rs", crate::html::Elements::new("a.json"));
        let result =
            run_in(&plan, Err(Error::OutDir), &mut Closed).map_err(|errors| errors.to_string());
        assert!(
            result
                .is_err_and(|text| text.contains("OUT_DIR is not set")
                    && !text.contains("printed")),
            "OUT_DIR error, nothing printed"
        );
    }

    #[test]
    fn features_print_the_table_to_add() {
        let effects = [Effect::Features {
            dir: PathBuf::from("elements"),
            table: FeatureTable(vec![("sl-button".to_owned(), vec!["sl-icon".to_owned()])]),
        }];
        assert_eq!(
            warning_lines(&effects),
            [
                "cargo::warning=add to Cargo.toml for the features of elements:\n",
                "cargo::warning=[features]\n",
                "cargo::warning=\"sl-button\" = [\"sl-icon\"]\n",
            ]
            .concat()
        );
    }
}

//! The cargo side: `OUT_DIR`, and what a build script tells cargo.
#![expect(clippy::disallowed_methods, reason = "the imperative shell")]
use std::{collections::BTreeSet, io::Write, path::PathBuf};

use crate::{Effect, Error, Errors, Plan, emit::Link};

/// The directory cargo gives a build script: the `OUT_DIR` environment
/// variable.
fn out_dir() -> Result<PathBuf, Error> {
    std::env::var_os("OUT_DIR")
        .map(PathBuf::from)
        .ok_or(Error::OutDir)
}

impl Plan {
    /// For a build script: writes the plan into `OUT_DIR` and tells cargo
    /// what to watch. Prints `cargo::rerun-if-changed=` for every manifest,
    /// also of a placement that failed, so cargo runs the script again once
    /// the manifest is fixed, and for the package.json and `.d.ts` files that
    /// were read; then, when nothing failed, `cargo::warning=` for every
    /// diagnostic.
    ///
    /// # Errors
    ///
    /// As [`write_to`](Self::write_to), and [`Error::OutDir`] when `OUT_DIR`
    /// is not set, as outside a build script, together with the rest.
    pub fn run(&self) -> Result<(), Errors> {
        let staged = self.stage(|dir| Link::Include(dir));
        let manifests = staged.manifests.clone();
        let effects = staged.resolve(out_dir());
        print_all(&rerun_lines(
            &manifests,
            effects.as_deref().unwrap_or_default(),
        ))?;
        let effects = effects?;
        crate::disk::apply(&effects)?;
        print_all(&warning_lines(&effects)).map_err(Errors::from)
    }
}

/// `cargo::rerun-if-changed=` for the manifests, also of a placement that
/// failed, and every [`Effect::Input`], each file once.
fn rerun_lines(manifests: &[PathBuf], effects: &[Effect]) -> String {
    let read = effects.iter().filter_map(|effect| match effect {
        Effect::Input { path } => Some(path),
        Effect::Write { .. }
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
            Effect::Warn {
                manifest,
                diagnostic,
            } => Some(format!("{}: {diagnostic}", manifest.display())),
            Effect::Features { dir, table } => Some(format!(
                "add to Cargo.toml for the features of {}:\n{table}",
                dir.display()
            )),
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

/// Writes `text` to stdout.
fn print_all(text: &str) -> Result<(), Error> {
    std::io::stdout()
        .lock()
        .write_all(text.as_bytes())
        .map_err(|source| Error::Write {
            path: PathBuf::from("<stdout>"),
            source,
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::FeatureTable;

    #[test]
    fn manifest_text_cannot_inject_cargo_instructions() {
        let effects = [Effect::Warn {
            manifest: PathBuf::from("custom-elements.json"),
            diagnostic: crate::Diagnostic::InvalidPackageJson {
                path: PathBuf::from("package.json"),
                problem: "x\ncargo::rustc-link-arg=-evil\rcargo::rustc-env=A=B"
                    .to_owned(),
            },
        }];
        let lines = warning_lines(&effects);
        assert!(
            lines
                .lines()
                .all(|line| line.starts_with("cargo::warning=") && !line.contains('\r')),
            "{lines:?}"
        );
    }

    #[test]
    fn rerun_lines_name_each_manifest_and_input_once() {
        let input = |path: &str| Effect::Input {
            path: PathBuf::from(path),
        };
        let lines = rerun_lines(
            &[PathBuf::from("a.json"), PathBuf::from("bad.json")],
            &[input("a.json"), input("a/package.json"), input("a/x.d.ts")],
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
    fn features_print_the_table_to_add() {
        let effects = [Effect::Features {
            dir: PathBuf::from("elements"),
            table: FeatureTable(vec![(
                "sl-button".to_owned(),
                vec!["sl-icon".to_owned()],
            )]),
        }];
        assert_eq!(
            warning_lines(&effects),
            "cargo::warning=add to Cargo.toml for the features of elements:\n\
             cargo::warning=[features]\n\
             cargo::warning=\"sl-button\" = [\"sl-icon\"]\n"
        );
    }
}

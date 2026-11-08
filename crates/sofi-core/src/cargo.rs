//! The cargo side: `OUT_DIR`, and what a build script tells cargo.
use std::{io::Write, path::PathBuf};

use crate::{Effect, Error, Errors, Plan, emit::Link, plan::Staged};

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
        print_all(&rerun_lines(&staged))?;
        let effects = staged.resolve(out_dir())?;
        crate::disk::apply(&effects)?;
        print_all(&warning_lines(&effects)).map_err(Errors::from)
    }
}

/// `cargo::rerun-if-changed=` for the manifests and what generation read,
/// each file once.
fn rerun_lines(staged: &Staged) -> String {
    staged
        .inputs()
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
            } => Some(format!(
                "cargo::warning={}: {diagnostic}\n",
                manifest.display()
            )),
            Effect::Features { dir, table } => Some(
                format!(
                    "add to Cargo.toml for the features of {}:\n{table}",
                    dir.display()
                )
                .lines()
                .map(|line| ["cargo::warning=", line, "\n"].concat())
                .collect(),
            ),
            Effect::Write { .. } | Effect::Remove { .. } | Effect::Keep { .. } => None,
        })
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

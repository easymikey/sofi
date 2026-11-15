//! `sofi diff`: the element changes between two manifests.

use std::path::{Path, PathBuf};

use sofi_core::{Errors, Generated, Impact};

use super::generate::report::Format;
use crate::{
    Outcome,
    render::{self, Advice, Help},
};

#[derive(Debug, clap::Args)]
pub(crate) struct Diff {
    /// The custom-elements.json before the change
    old: PathBuf,
    /// The custom-elements.json after the change
    new: PathBuf,
    /// Directory both manifests' module paths are relative to, searched for `.d.ts` files [default: none]
    #[arg(long)]
    types: Option<PathBuf>,
    /// Only elements whose tag matches one of these comma-separated globs (`*` any text, `?` one character)
    #[arg(long, value_delimiter = ',', value_name = "GLOBS")]
    only: Vec<String>,
    /// Skip elements whose tag matches one of these comma-separated globs (`*` any text, `?` one character)
    #[arg(long, value_delimiter = ',', value_name = "GLOBS")]
    except: Vec<String>,
    /// How changes are printed on stdout: `text`, or `json` for one object per line
    #[arg(long, value_enum, default_value_t = Format::Text)]
    format: Format,
}

/// Why `sofi diff` cannot compare two manifests.
#[derive(Debug, thiserror::Error)]
pub(crate) enum Error {
    /// A manifest cannot be read or described.
    #[error(transparent)]
    Core(#[from] sofi_core::Error),
    /// `--only` and `--except` keep no element of either manifest.
    #[error("no element of {} or {} is kept", old.display(), new.display())]
    NothingKept {
        /// The manifest before the change.
        old: PathBuf,
        /// The manifest after the change.
        new: PathBuf,
    },
}

impl Advice for Error {
    fn help(&self) -> Option<Help> {
        match self {
            Self::Core(error) => error.help(),
            Self::NothingKept { .. } => Some(Help::CheckSelection),
        }
    }
}

/// `generated`, or `None` when its only errors are
/// [`sofi_core::Error::NothingSelected`] or [`sofi_core::Error::NoElements`]:
/// a selection that keeps no element of one side is an empty side for
/// `diff`, where the element may exist on the other side only. Else every
/// error.
fn side(generated: Result<Generated, Errors>) -> Result<Option<Generated>, Vec<sofi_core::Error>> {
    generated.map(Some).or_else(|errors| {
        let errors: Vec<sofi_core::Error> = errors.into_iter().collect();
        errors.iter().all(empties_a_side).then_some(None).ok_or(errors)
    })
}

/// Whether `error` only says that a manifest keeps no element.
const fn empties_a_side(error: &sofi_core::Error) -> bool {
    matches!(error, sofi_core::Error::NothingSelected { .. } | sofi_core::Error::NoElements { .. })
}

fn impact_name(impact: Impact) -> &'static str {
    match impact {
        Impact::Breaking => "breaking",
        Impact::Additive => "additive",
    }
}

/// The line `sofi diff` prints for `change`.
pub(crate) fn change_text(change: &sofi_core::Change) -> String {
    format!("{} <{}> {}", impact_name(change.impact), change.tag, change.what)
}

/// The changes from the elements of manifest `old` to those of `new`, with
/// dependency types read from `cache`.
pub(crate) fn changed_elements(
    old: &Path,
    new: &Path,
    cache: &sofi_core::Cache,
) -> Result<Vec<sofi_core::Change>, Vec<sofi_core::Error>> {
    let module =
        |manifest: &Path| sofi_core::html::Elements::new(manifest).cache(cache.clone()).generate();
    side(module(old)).and_then(|old| Ok(sofi_core::diff(old.as_ref(), side(module(new))?.as_ref())))
}

/// The changes from `args.old` to `args.new`, or every error that stops
/// the comparison.
fn changes(args: &Diff) -> Result<Vec<sofi_core::Change>, Vec<Error>> {
    let module = |manifest: &Path| {
        let elements =
            sofi_core::html::Elements::new(manifest).only(&args.only).except(&args.except);
        args.types.iter().fold(elements, sofi_core::Elements::types).generate()
    };
    let core =
        |errors: Vec<sofi_core::Error>| errors.into_iter().map(Error::Core).collect::<Vec<_>>();
    let old = side(module(&args.old)).map_err(core)?;
    let new = side(module(&args.new)).map_err(core)?;
    match (old, new) {
        (None, None) => {
            Err(vec![Error::NothingKept { old: args.old.clone(), new: args.new.clone() }])
        }
        (old, new) => Ok(sofi_core::diff(old.as_ref(), new.as_ref())),
    }
}

/// Prints the changes from `args.old` to `args.new` on stdout; failure when
/// one is breaking, a manifest cannot be read or neither side keeps an
/// element.
pub(crate) fn diff(args: &Diff, stderr: &mut impl std::io::Write) -> Outcome {
    use std::io::Write as _;
    let changes = match changes(args) {
        Ok(changes) => changes,
        Err(errors) => return render::fail(stderr, errors, args.format),
    };
    let stdout = &mut std::io::stdout().lock();
    // A closed stdout ends the output; the outcome stays that of the changes.
    changes
        .iter()
        .map(|change| match args.format {
            Format::Json => serde_json::json!({
                "kind": "change",
                "impact": impact_name(change.impact),
                "tag": change.tag,
                "change": change.what,
            })
            .to_string(),
            Format::Text => change_text(change),
        })
        .take_while(|line| writeln!(stdout, "{line}").is_ok())
        .for_each(drop);
    if changes.iter().any(|change| change.impact == Impact::Breaking) {
        Outcome::Drift
    } else {
        Outcome::Clean
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use sofi_core::{Error, Errors};

    use super::{Diff, Format, changes, side};
    use crate::render::render;

    fn fixture(name: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../sofi-core/tests/fixtures").join(name)
    }

    #[test]
    fn a_side_with_only_nothing_selected_is_empty() -> Result<(), Vec<Error>> {
        let nothing =
            Errors::from(Error::NothingSelected { manifest: "a.json".into(), hint: None });
        assert!(side(Err(nothing))?.is_none());
        Ok(())
    }

    #[test]
    fn a_side_with_another_error_fails_with_it() {
        let errors = side(Err(Errors::from(Error::OutDir))).err().unwrap_or_default();
        assert!(matches!(errors.as_slice(), [Error::OutDir]), "{errors:?}");
    }

    #[test]
    fn a_selection_that_keeps_nothing_names_both_manifests_and_the_flags() {
        let args = Diff {
            old: fixture("diff-old.json"),
            new: fixture("diff-new.json"),
            types: None,
            only: vec!["typo-*".to_owned()],
            except: Vec::new(),
            format: Format::Text,
        };
        let lines: Vec<String> = changes(&args)
            .err()
            .into_iter()
            .flatten()
            .flat_map(|error| render(&error, Format::Text))
            .collect();
        assert_eq!(
            lines,
            [
                format!(
                    "error: no element of {} or {} is kept",
                    args.old.display(),
                    args.new.display()
                ),
                "  help: check --only and --except".to_owned(),
            ]
        );
    }
}

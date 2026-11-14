//! `sofi diff`: the element changes between two manifests.

use std::path::{Path, PathBuf};

use sofi_core::{Error, Errors, Generated, Impact};

use super::generate::report::{self, Format};
use crate::Outcome;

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

/// `generated`, or `None` when its only errors are [`Error::NothingSelected`]:
/// a selection that keeps no element of one side is an empty side for `diff`,
/// where the element may exist on the other side only. Else the errors as text.
fn side(generated: Result<Generated, Errors>) -> Result<Option<Generated>, String> {
    generated.map(Some).or_else(|errors| {
        let text = errors.to_string();
        errors
            .into_iter()
            .all(|error| matches!(error, Error::NothingSelected { .. } | Error::NoElements { .. }))
            .then_some(None)
            .ok_or(text)
    })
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
) -> Result<Vec<sofi_core::Change>, String> {
    let module =
        |manifest: &Path| sofi_core::html::Elements::new(manifest).cache(cache.clone()).generate();
    side(module(old)).and_then(|old| Ok(sofi_core::diff(old.as_ref(), side(module(new))?.as_ref())))
}

/// Prints the changes from `args.old` to `args.new` on stdout; failure when
/// one is breaking, a manifest cannot be read or neither side keeps an
/// element.
pub(crate) fn diff(args: &Diff, stderr: &mut impl std::io::Write) -> Outcome {
    use std::io::Write as _;
    let module = |manifest: &Path| {
        let elements =
            sofi_core::html::Elements::new(manifest).only(&args.only).except(&args.except);
        args.types.iter().fold(elements, sofi_core::Elements::types).generate()
    };
    let changes = side(module(&args.old))
        .and_then(|old| Ok((old, side(module(&args.new))?)))
        .and_then(|sides| match sides {
            (None, None) => Err(format!(
                "no element of {} or {} is kept; check --only and --except",
                args.old.display(),
                args.new.display()
            )),
            (old, new) => Ok(sofi_core::diff(old.as_ref(), new.as_ref())),
        });
    let changes = match changes {
        Ok(changes) => changes,
        Err(error) => {
            return report::fail(stderr, error, args.format);
        }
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
    use sofi_core::{Error, Errors};

    use super::side;

    #[test]
    fn a_side_with_only_nothing_selected_is_empty() -> Result<(), String> {
        let nothing =
            Errors::from(Error::NothingSelected { manifest: "a.json".into(), hint: None });
        assert!(side(Err(nothing))?.is_none());
        Ok(())
    }

    #[test]
    fn a_side_with_another_error_fails_with_its_text() {
        let text = side(Err(Errors::from(Error::OutDir))).err();
        assert_eq!(text.as_deref(), Some("OUT_DIR is not set, run from a build script"));
    }
}

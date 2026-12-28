//! Errors that stop a run, and [`Errors`] that accumulate them.

use alloc::{collections::BTreeMap, vec::IntoIter};
use core::{
    error, fmt,
    iter::{Chain, Once, once, successors},
};
use std::{
    io,
    path::{Path, PathBuf},
};

use crate::{
    element::TagName,
    reconcile::{FeatureConflict, ForeignFileConflict},
    validated::NonEmptyVec,
};

/// Boxes a foreign error cause without exposing its concrete type.
pub type Source = Box<dyn error::Error + Send + Sync>;

/// Represents a fatal failure that stops a `sofi gen` run.
///
/// # Examples
///
/// ```
/// use sofi_types::codegen::Error;
/// assert_eq!(Error::OutDir.diagnostic_code(), "SOFI0507");
/// ```
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The manifest or the `sofi.toml` could not be read.
    #[error("cannot read {}", path.display())]
    Read {
        /// The path of the file.
        path: PathBuf,
        /// Why reading failed.
        source: io::Error,
    },
    /// The `sofi.toml` the generator reads its pins from is not valid TOML
    /// or has a pin that does not parse.
    #[error("cannot read the pins of {}", path.display())]
    Pins {
        /// The `sofi.toml` path.
        path: PathBuf,
        /// What is wrong with it: a TOML error.
        source: Source,
    },
    /// The config is in a `sofi.toml` and in the `[package.metadata.sofi]` of
    /// a `Cargo.toml`.
    #[error("the config is in both {} and {}", sofi_toml.display(), cargo_toml.display())]
    BothConfigs {
        /// The `sofi.toml` path.
        sofi_toml: PathBuf,
        /// The `Cargo.toml` path.
        cargo_toml: PathBuf,
    },
    /// The output file could not be written.
    #[error("cannot write {}", path.display())]
    Write {
        /// The output path.
        path: PathBuf,
        /// Why writing failed.
        source: io::Error,
    },
    /// A generated file is, or sits under, a symbolic link, which sofi does not write through.
    #[error("{} is a symbolic link; sofi does not write through it", link.display())]
    Symlink {
        /// The link.
        link: PathBuf,
    },
    /// The build script output could not be printed.
    #[error("cannot write to stdout")]
    Stdout(#[source] io::Error),
    /// The manifest is not valid JSON of the expected shape.
    #[error("cannot parse the manifest {}", path.display())]
    Json {
        /// The manifest path, or a stand-in such as `<manifest>` when the
        /// JSON came as text.
        path: PathBuf,
        /// What is wrong with it.
        source: serde_json::Error,
    },
    /// An error of the placement of one manifest in a plan, with the manifest
    /// it is about. [`Json`](Self::Json) and [`Read`](Self::Read) name their
    /// path themselves and are not wrapped.
    #[error("cannot generate from {}", manifest.display())]
    In {
        /// The manifest as given.
        manifest: PathBuf,
        /// What went wrong with it.
        #[source]
        error: Box<Error>,
    },
    /// `OUT_DIR` is not set: the build was not started by cargo's build script
    /// runner.
    #[error("OUT_DIR is not set, run from a build script")]
    OutDir,
    /// A module path of a plan cannot be placed under an output root.
    #[error("cannot place {:?}", path.display().to_string())]
    Placement {
        /// The path as given.
        path: PathBuf,
        /// What is wrong with it.
        #[source]
        problem: PlacementProblem,
    },
    /// Renaming produced a tag that is not a valid custom element name.
    #[error(
        "renaming <{tag}> with {from:?} = {to:?} gives {renamed:?}, which is not a custom element name"
    )]
    RenamedTag {
        /// The tag before `rename`.
        tag: TagName,
        /// The `from` pattern of the rule that renamed it, as given.
        from: String,
        /// The `to` pattern of the rule, as given.
        to: String,
        /// The invalid result.
        renamed: String,
    },
    /// Renaming gave two kept elements one tag.
    #[error("<{first}> and <{second}> both become <{renamed}> by the rename {from:?} = {to:?}")]
    RenameCollision {
        /// The element earlier in the manifest, as the manifest names it.
        first: TagName,
        /// The element later in the manifest, as the manifest names it.
        second: TagName,
        /// The tag both become.
        renamed: TagName,
        /// The `from` pattern of the rule that renamed one of them, as given.
        from: String,
        /// The `to` pattern of that rule, as given.
        to: String,
    },
    /// The manifest declares no custom element at all.
    #[error("nothing to generate, {:?} declares no custom element", manifest.display().to_string())]
    NoElements {
        /// The manifest as given.
        manifest: PathBuf,
    },
    /// `only` and `except` leave no element to generate.
    #[error(
        "nothing to generate, no element of {:?} is left after only and except{}",
        manifest.display().to_string(),
        hint.as_ref().map(|tag| format!(", did you mean {tag:?}?")).unwrap_or_default()
    )]
    NothingSelected {
        /// The manifest as given.
        manifest: PathBuf,
        /// The tag the first glob that matches no tag is closest to.
        hint: Option<String>,
    },
    /// A check of sofi's own output failed: a bug of sofi, not of the input.
    #[error("sofi generated invalid code for {}; please report it", manifest.display())]
    Internal {
        /// The manifest as given.
        manifest: PathBuf,
        /// Which check failed.
        #[source]
        source: Source,
    },
}

impl Error {
    /// Returns the stable diagnostic code of the underlying generation failure.
    ///
    /// # Examples
    ///
    /// ```
    /// use sofi_types::codegen::Error;
    /// assert_eq!(Error::OutDir.diagnostic_code(), "SOFI0507");
    /// ```
    #[must_use]
    pub fn diagnostic_code(&self) -> &'static str {
        match self {
            Self::Read { .. } => "SOFI0500",
            Self::Pins { .. } => "SOFI0501",
            Self::BothConfigs { .. } => "SOFI0502",
            Self::Write { source, .. } => write_error_code(source),
            Self::Symlink { .. } => "SOFI0504",
            Self::Stdout(_) => "SOFI0505",
            Self::Json { .. } => "SOFI0506",
            Self::In { error, .. } => error.diagnostic_code(),
            Self::OutDir => "SOFI0507",
            Self::Placement { problem, .. } => problem.diagnostic_code(),
            Self::RenamedTag { .. } => "SOFI0508",
            Self::RenameCollision { .. } => "SOFI0509",
            Self::NoElements { .. } => "SOFI0510",
            Self::NothingSelected { .. } => "SOFI0511",
            Self::Internal { .. } => "SOFI0512",
        }
    }

    /// Returns the primary path named by this diagnostic, if any.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::path::Path;
    /// use sofi_types::codegen::Error;
    /// let err = Error::NoElements { manifest: "cem.json".into() };
    /// assert_eq!(err.diagnostic_path(), Some(Path::new("cem.json")));
    /// ```
    #[must_use]
    pub fn diagnostic_path(&self) -> Option<&Path> {
        match self {
            Self::Read { path, .. }
            | Self::Pins { path, .. }
            | Self::Write { path, .. }
            | Self::Json { path, .. }
            | Self::Placement { path, .. } => Some(path),
            Self::BothConfigs { sofi_toml, .. } => Some(sofi_toml),
            Self::Symlink { link } => Some(link),
            Self::In { manifest, .. }
            | Self::NoElements { manifest }
            | Self::NothingSelected { manifest, .. }
            | Self::Internal { manifest, .. } => Some(manifest),
            Self::Stdout(_)
            | Self::OutDir
            | Self::RenamedTag { .. }
            | Self::RenameCollision { .. } => None,
        }
    }
}

// Feature table merges carry the typed conflict through io::Error::other.
fn write_error_code(source: &io::Error) -> &'static str {
    match source.get_ref() {
        Some(error) if error.is::<FeatureConflict>() => FeatureConflict::DIAGNOSTIC_CODE,
        _ => "SOFI0503",
    }
}

/// Describes why a module placement path cannot sit under the output root.
///
/// # Examples
///
/// ```
/// use sofi_types::codegen::PlacementProblem;
/// assert_eq!(PlacementProblem::Empty.diagnostic_code(), "SOFI0516");
/// ```
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum PlacementProblem {
    /// The path is absolute; placements are relative to the output root.
    #[error("the path is absolute, give a path relative to the output root")]
    Absolute,
    /// A component of the path is not valid UTF-8, so no generated text can name it.
    #[error("the path is not valid UTF-8")]
    NotUtf8,
    /// The path has a `..` component, so it could leave the output root.
    #[error("the path has a `..` component")]
    Parent,
    /// The path is empty, so it would be the output root itself.
    #[error("the path is empty")]
    Empty,
    /// The path equals or contains another placement's path, or is contained
    /// in it.
    #[error("the path overlaps {}", .0.display())]
    Overlaps(PathBuf),
    /// A file the placement writes exists without the generated header, so
    /// sofi did not write it and will not overwrite it.
    #[error("{} exists and was not written by sofi; move it or pick another path", .0.display())]
    NotGenerated(PathBuf),
}

impl PlacementProblem {
    /// Returns the stable diagnostic code for this placement failure.
    ///
    /// # Examples
    ///
    /// ```
    /// use sofi_types::codegen::PlacementProblem;
    /// assert_eq!(PlacementProblem::Parent.diagnostic_code(), "SOFI0515");
    /// ```
    #[must_use]
    pub const fn diagnostic_code(&self) -> &'static str {
        match self {
            Self::Absolute => "SOFI0513",
            Self::NotUtf8 => "SOFI0514",
            Self::Parent => "SOFI0515",
            Self::Empty => "SOFI0516",
            Self::Overlaps(_) => "SOFI0517",
            Self::NotGenerated(_) => ForeignFileConflict::DIAGNOSTIC_CODE,
        }
    }
}

/// Accumulates one or more fatal [`Error`]s from a generation run.
///
/// # Examples
///
/// ```
/// use sofi_types::codegen::{Error, Errors};
/// let errors = Errors::from(Error::OutDir);
/// assert_eq!(errors.iter().count(), 1);
/// ```
#[must_use]
#[derive(thiserror::Error)]
#[error("{}", format_errors(.first, .rest))]
pub struct Errors {
    first: Error,
    rest: Vec<Error>,
}

impl Errors {
    /// The errors of `self`, then those of `other`.
    ///
    /// # Examples
    ///
    /// Import with `use sofi::{Error, Errors};`.
    ///
    /// ```
    /// # use sofi_types::codegen::{Error, Errors};
    ///
    /// let both = Errors::from(Error::OutDir).combine(Errors::from(Error::OutDir));
    /// assert_eq!(both.into_iter().count(), 2);
    /// ```
    pub fn combine(self, other: Self) -> Self {
        Self { first: self.first, rest: self.rest.into_iter().chain(other).collect() }
    }

    /// The errors in order, borrowed.
    ///
    /// # Examples
    ///
    /// Import with `use sofi::{Error, Errors};`.
    ///
    /// ```
    /// # use sofi_types::codegen::{Error, Errors};
    ///
    /// let errors = Errors::from(Error::OutDir).combine(Errors::from(Error::OutDir));
    /// assert_eq!(errors.iter().count(), 2);
    /// ```
    pub fn iter(&self) -> impl Iterator<Item = &Error> {
        once(&self.first).chain(&self.rest)
    }

    /// Each error replaced by `f` of it.
    ///
    /// # Examples
    ///
    /// Import with `use sofi::{Error, Errors};`.
    ///
    /// ```
    /// # use sofi_types::codegen::{Error, Errors};
    ///
    /// let errors = Errors::from(Error::OutDir).map(|_| Error::NoElements { manifest: "a.json".into() });
    /// assert_eq!(errors.to_string(), "nothing to generate, \"a.json\" declares no custom element");
    /// ```
    pub fn map(self, mut f: impl FnMut(Error) -> Error) -> Self {
        Self { first: f(self.first), rest: self.rest.into_iter().map(f).collect() }
    }
}

impl From<Error> for Errors {
    fn from(error: Error) -> Self {
        Self { first: error, rest: Vec::new() }
    }
}

impl From<NonEmptyVec<Error>> for Errors {
    fn from(errors: NonEmptyVec<Error>) -> Self {
        let (first, rest) = errors.into_parts();
        Self { first, rest }
    }
}

impl IntoIterator for Errors {
    type Item = Error;
    type IntoIter = Chain<Once<Error>, IntoIter<Error>>;

    fn into_iter(self) -> Self::IntoIter {
        once(self.first).chain(self.rest)
    }
}

fn format_chain(error: &Error) -> String {
    let first: &(dyn error::Error + 'static) = error;
    successors(Some(first), |cause| (*cause).source())
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(": ")
}

fn distinct_lines(lines: impl Iterator<Item = String>) -> Vec<String> {
    let seen = lines.enumerate().fold(BTreeMap::new(), |mut seen, (seq, line)| {
        seen.entry(line).or_insert(seq);
        seen
    });
    let mut ordered: Vec<(usize, String)> =
        seen.into_iter().map(|(line, seq)| (seq, line)).collect();
    ordered.sort_unstable_by_key(|&(seq, _)| seq);
    ordered.into_iter().map(|(_, line)| line).collect()
}

fn format_errors(first: &Error, rest: &[Error]) -> String {
    let lines = distinct_lines(once(first).chain(rest).map(format_chain));
    let [line] = lines.as_slice() else {
        let header = format!("{} errors:", lines.len());
        return once(header.as_str())
            .chain(lines.iter().map(String::as_str))
            .collect::<Vec<_>>()
            .join("\n  ");
    };
    line.clone()
}

impl fmt::Debug for Errors {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

#[cfg(test)]
mod tests {
    use rstest::rstest;
    use serde::de::Error as _;

    use crate::{
        error::{Error, Errors, PlacementProblem},
        reconcile::FeatureConflict,
        validated::NonEmptyVec,
    };

    fn io() -> std::io::Error {
        std::io::Error::other("x")
    }

    #[test]
    fn preserves_typed_feature_conflict_code() {
        let conflict = FeatureConflict {
            feature: "ui-card".to_owned(),
            existing: Vec::new(),
            incoming: vec!["ui-icon".to_owned()],
        };
        let write = |source| Error::Write { path: "Cargo.toml".into(), source };
        let ordinary = write(std::io::Error::other(conflict.to_string()));
        let feature = write(std::io::Error::other(conflict));
        assert_eq!(ordinary.diagnostic_code(), "SOFI0503");
        assert_eq!(feature.diagnostic_code(), "SOFI0519");
    }

    fn placement(problem: PlacementProblem) -> Error {
        Error::Placement { path: "a/b".into(), problem }
    }

    #[rstest]
    #[case::read(Error::Read { path: "a.json".into(), source: io() }, "cannot read a.json")]
    #[case::pins(
        Error::Pins { path: "sofi.toml".into(), source: "x".into() },
        "cannot read the pins of sofi.toml"
    )]
    #[case::both_configs(
        Error::BothConfigs { sofi_toml: "sofi.toml".into(), cargo_toml: "Cargo.toml".into() },
        "the config is in both sofi.toml and Cargo.toml"
    )]
    #[case::write(Error::Write { path: "out.rs".into(), source: io() }, "cannot write out.rs")]
    #[case::symlink(
        Error::Symlink { link: "out/a".into() },
        "out/a is a symbolic link; sofi does not write through it"
    )]
    #[case::stdout(Error::Stdout(io()), "cannot write to stdout")]
    #[case::json(
        Error::Json { path: "a.json".into(), source: serde_json::Error::custom("x") },
        "cannot parse the manifest a.json"
    )]
    #[case::in_manifest(
        Error::In { manifest: "a.json".into(), error: Box::new(Error::OutDir) },
        "cannot generate from a.json"
    )]
    #[case::internal(
        Error::Internal { manifest: "a.json".into(), source: "x".into() },
        "sofi generated invalid code for a.json; please report it"
    )]
    #[case::out_dir(Error::OutDir, "OUT_DIR is not set, run from a build script")]
    #[case::placement(placement(PlacementProblem::Empty), "cannot place \"a/b\"")]
    #[case::rename_collision(
        Error::RenameCollision {
            first: "sl-button".parse().unwrap(),
            second: "x-button".parse().unwrap(),
            renamed: "x-button".parse().unwrap(),
            from: "sl-*".to_owned(),
            to: "x-*".to_owned(),
        },
        "<sl-button> and <x-button> both become <x-button> by the rename \"sl-*\" = \"x-*\""
    )]
    #[case::no_elements(
        Error::NoElements { manifest: "a.json".into() },
        "nothing to generate, \"a.json\" declares no custom element"
    )]
    #[case::nothing_selected(
        Error::NothingSelected { manifest: "a.json".into(), hint: None },
        "nothing to generate, no element of \"a.json\" is left after only and except"
    )]
    #[case::nothing_selected_with_hint(
        Error::NothingSelected { manifest: "a.json".into(), hint: Some("x-a".into()) },
        "nothing to generate, no element of \"a.json\" is left after only and except, did you mean \"x-a\"?"
    )]
    #[case::renamed_tag(
        Error::RenamedTag {
            tag: "x-a".parse().unwrap(),
            from: "x-*".to_owned(),
            to: "y-*".to_owned(),
            renamed: "y".to_owned(),
        },
        "renaming <x-a> with \"x-*\" = \"y-*\" gives \"y\", which is not a custom element name"
    )]
    fn formats_generation_error_messages(#[case] error: Error, #[case] text: &str) {
        assert_eq!(error.to_string(), text);
    }

    #[rstest]
    #[case::absolute(
        PlacementProblem::Absolute,
        "the path is absolute, give a path relative to the output root"
    )]
    #[case::not_utf8(PlacementProblem::NotUtf8, "the path is not valid UTF-8")]
    #[case::parent(PlacementProblem::Parent, "the path has a `..` component")]
    #[case::empty(PlacementProblem::Empty, "the path is empty")]
    #[case::overlaps(PlacementProblem::Overlaps("a".into()), "the path overlaps a")]
    #[case::not_generated(
        PlacementProblem::NotGenerated("a.rs".into()),
        "a.rs exists and was not written by sofi; move it or pick another path"
    )]
    fn formats_placement_problem_messages(#[case] problem: PlacementProblem, #[case] text: &str) {
        assert_eq!(problem.to_string(), text);
    }

    fn in_a(error: Error) -> Error {
        Error::In { manifest: "a.json".into(), error: Box::new(error) }
    }

    #[rstest]
    #[case::one(
        Errors::from(in_a(Error::OutDir)),
        "cannot generate from a.json: OUT_DIR is not set, run from a build script"
    )]
    #[case::read(
        Errors::from(Error::Read { path: "a.json".into(), source: io() }),
        "cannot read a.json: x"
    )]
    #[case::several(
        Errors::from(in_a(Error::OutDir)).combine(Errors::from(Error::NoElements { manifest: "b.json".into() })),
        "2 errors:\n  cannot generate from a.json: OUT_DIR is not set, run from a build script\n  nothing to generate, \"b.json\" declares no custom element"
    )]
    #[case::identical_ones_once(
        Errors::from(Error::OutDir).combine(Errors::from(Error::OutDir)),
        "OUT_DIR is not set, run from a build script"
    )]
    fn formats_error_chains_and_deduplicates(#[case] errors: Errors, #[case] text: &str) {
        assert_eq!((errors.to_string(), format!("{errors:?}")), (text.to_owned(), text.to_owned()));
    }

    #[test]
    fn preserves_error_order_in_iterator() {
        let paths = ["b", "a", "b"].map(std::path::Path::new);
        let errors =
            NonEmptyVec::try_from_iter(paths.map(|link| Error::Symlink { link: link.into() }))
                .unwrap();

        assert!(Errors::from(errors).iter().map(Error::diagnostic_path).eq(paths.map(Some)));
    }

    #[test]
    fn deduplicates_displayed_lines_by_first_appearance() {
        let link = |name: &str| Errors::from(Error::Symlink { link: name.into() });
        let errors = link("b")
            .combine(link("a"))
            .combine(link("b"))
            .combine(link("c"))
            .combine(link("a"))
            .combine(link("d"));

        assert_eq!(
            errors.to_string(),
            "4 errors:\n  b is a symbolic link; sofi does not write through it\n  a is a symbolic link; sofi does not write through it\n  c is a symbolic link; sofi does not write through it\n  d is a symbolic link; sofi does not write through it"
        );
    }

    #[rstest]
    #[case::all_equal(1)]
    #[case::many_repeats(1_000)]
    #[case::all_distinct(2_000)]
    fn deduplicates_large_error_batches(#[case] unique: usize) {
        let link = |idx: usize| Error::Symlink { link: format!("link-{:04}", idx % unique).into() };
        let first = link(0);
        let rest = (1..2_000).map(link).collect();
        let rendered = Errors { first, rest }.to_string();
        if unique == 1 {
            assert_eq!(rendered, link(0).to_string());
        } else {
            let mut lines = rendered.lines();
            assert_eq!(lines.next(), Some(format!("{unique} errors:").as_str()));
            assert!(lines.eq((0..unique).map(|idx| format!("  {}", link(idx)))));
        }
    }
}

//! The answers of the shell: [`Resolved`], [`Audited`], [`Read`],
//! [`Listed`], [`Fetched`] and [`ComparedManifests`]. Their fields are private to the
//! parent module, and only the effect steps of [`Plan`](crate::plan::Plan) build
//! them: a value of one of these types is proof that the effect ran. Their
//! accessors share four names, and each answer has only those a command or a
//! test calls: `value()` (the value the effect was asked for), a getter named
//! after the answer (`advisories()`, `dirs()`, `outcomes()`, `diffs()`),
//! `into_value()` and `into_parts()`. That none can be forged is pinned by
//! `tests/compile_fail.md`.

use std::path::PathBuf;

use sofi_types::package_name::PackageName;

use crate::{
    advisory::Advisory,
    command::{generate::work::CodegenResponse, vendor::VendorOutcome},
    elements::{Error, FileFinding, ManifestDiff},
    exchange::InCache,
    fetch::FetchOutcome,
    file::{CopyStatus, Dir, File},
    npmrc::Registries,
    resolve::Resolution,
};

/// A value and what the search found: what `.resolve()` answered. Only
/// [`Plan::resolve`](crate::plan::Plan::resolve) and
/// [`Plan::try_resolve`](crate::plan::Plan::try_resolve) make one, and a failed
/// search never does.
#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use = "a finished search does nothing until a pure step reads what it found"]
pub struct Resolved<T> {
    pub(in crate::plan) value: T,
    pub(in crate::plan) resolution: Resolution,
}

impl<T> Resolved<T> {
    pub(crate) const fn parts(&self) -> (&T, &Resolution) {
        (&self.value, &self.resolution)
    }

    /// The value and what was found, each owned.
    pub fn into_parts(self) -> (T, Resolution) {
        (self.value, self.resolution)
    }
}

/// A value and what the registries warn of its packages, in the order of
/// their names: what `.audit()` answered. No advisory is an empty list:
/// whether one is a failure is for the command to say.
#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use = "advisories do nothing until a pure step reads them"]
pub struct Audited<T> {
    pub(in crate::plan) value: T,
    pub(in crate::plan) advisories: Vec<Advisory>,
}

impl<T> Audited<T> {
    /// What the registries warn of.
    pub fn advisories(&self) -> &[Advisory] {
        &self.advisories
    }

    /// The value and the advisories, each owned.
    pub fn into_parts(self) -> (T, Vec<Advisory>) {
        (self.value, self.advisories)
    }
}

/// Selected configuration file paired with an optional external `sofi.lock`.
#[doc(hidden)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SelectedConfig {
    /// Standalone config or `Cargo.toml` with inline pins.
    Inline(File),
    /// `Cargo.toml` whose pins live in `sofi.lock`.
    WithLock {
        /// The selected `Cargo.toml`.
        config: File,
        /// The sibling `sofi.lock`.
        lock: File,
    },
}

impl SelectedConfig {
    fn into_file(self) -> File {
        match self {
            Self::Inline(file) | Self::WithLock { config: file, .. } => file,
        }
    }

    fn into_pair(self) -> (File, Option<File>) {
        match self {
            Self::Inline(file) => (file, None),
            Self::WithLock { config, lock } => (config, Some(lock)),
        }
    }
}

/// A value, its selected config file if any, and the non-config files it wanted:
/// what `.read()` answered.
#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use = "files that were read do nothing until a pure step uses them"]
pub struct Read<T> {
    pub(in crate::plan) value: T,
    pub(in crate::plan) config: Option<SelectedConfig>,
    pub(in crate::plan) files: Vec<File>,
    pub(in crate::plan) registries: Registries,
}

impl<T> Read<T> {
    /// The value and its non-config files, each owned.
    pub fn into_parts(self) -> (T, Vec<File>) {
        (self.value, self.files)
    }

    /// The value, its non-config files and the registries of the `.npmrc` it named
    /// ([`Paths::npmrc`](crate::file::Paths::npmrc)), each owned; the default
    /// registries when it named none.
    pub fn into_parts_with_registries(self) -> (T, Vec<File>, Registries) {
        (self.value, self.files, self.registries)
    }

    /// The value, its selected config file ([`Paths::config`](crate::file::Paths::config)),
    /// its non-config files ([`Paths::paths`](crate::file::Paths::paths)), and the
    /// registries of its `.npmrc` ([`Paths::npmrc`](crate::file::Paths::npmrc)), each owned.
    pub fn into_config_parts(self) -> (T, Option<File>, Vec<File>, Registries) {
        (self.value, self.config.map(SelectedConfig::into_file), self.files, self.registries)
    }

    pub(crate) fn into_config_and_lock_parts(
        self,
    ) -> (T, Option<File>, Option<File>, Vec<File>, Registries) {
        let (config, lockfile) = match self.config.map(SelectedConfig::into_pair) {
            Some((file, lock)) => (Some(file), lock),
            None => (None, None),
        };
        (self.value, config, lockfile, self.files, self.registries)
    }
}

/// A value and, for each of its directories, where the shell keeps it and
/// the files under it, relative to it: what `.list()` answered.
#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use = "a listing does nothing until a pure step uses it"]
pub struct Listed<T> {
    pub(in crate::plan) value: T,
    pub(in crate::plan) dirs: Vec<(Dir, PathBuf, Vec<PathBuf>)>,
}

impl<T> Listed<T> {
    /// Each directory, where it is, and its files.
    pub fn dirs(&self) -> &[(Dir, PathBuf, Vec<PathBuf>)] {
        &self.dirs
    }

    /// The value and its directories, each owned.
    pub fn into_parts(self) -> (T, Vec<(Dir, PathBuf, Vec<PathBuf>)>) {
        (self.value, self.dirs)
    }
}

/// A value and the comparison status of each `(source, destination)` pair it named:
/// what `.check_copies()` answered.
#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use = "copy checks do nothing until a pure step uses them"]
pub struct CheckedCopies<T> {
    pub(in crate::plan) value: T,
    pub(in crate::plan) statuses: Vec<CopyStatus>,
}

impl<T> CheckedCopies<T> {
    /// The value and its per-pair copy statuses, each owned.
    pub fn into_parts(self) -> (T, Vec<CopyStatus>) {
        (self.value, self.statuses)
    }
}

/// A value and what the cache holds of each release it named, in the order
/// it named them: what `.cached()` answered. A release the cache lacks is an
/// answer, not a failure.
#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use = "the cache state does nothing until a pure step uses it"]
pub struct Cached<T> {
    pub(in crate::plan) value: T,
    pub(in crate::plan) found: Vec<InCache>,
}

impl<T> Cached<T> {
    /// The value and the cache state of its releases, each owned.
    pub fn into_parts(self) -> (T, Vec<InCache>) {
        (self.value, self.found)
    }
}

/// A value and how each of its packages got into the cache: what
/// `.fetch()` answered.
#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use = "fetched packages are not reported until a pure step ends the plan"]
pub struct Fetched<T> {
    pub(in crate::plan) value: T,
    pub(in crate::plan) outcomes: Vec<(PackageName, FetchOutcome)>,
}

impl<T> Fetched<T> {
    /// The value the packages were fetched for.
    pub const fn value(&self) -> &T {
        &self.value
    }

    /// The value, what was fetched dropped.
    pub fn into_value(self) -> T {
        self.value
    }

    /// What became of each package.
    pub fn outcomes(&self) -> &[(PackageName, FetchOutcome)] {
        &self.outcomes
    }
}

/// A value and the result of each manifest comparison it requested, in order.
/// The command decides how to report a failed comparison.
#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use = "manifest diffs do nothing until a pure step uses them"]
pub struct ComparedManifests<T> {
    pub(in crate::plan) value: T,
    pub(in crate::plan) diffs: Vec<Result<ManifestDiff, Error>>,
}

/// Pairs the context retained by [`crate::Plan::generate`] with the shell's
/// response or the lines explaining why generation stopped.
#[derive(Debug, Clone)]
#[must_use = "the generator's response does nothing until a pure step reports it"]
pub struct Generated<T> {
    pub(in crate::plan) value: T,
    pub(in crate::plan) response: Result<CodegenResponse, Vec<String>>,
}

impl<T> Generated<T> {
    /// The value and the response, each owned.
    pub fn into_parts(self) -> (T, Result<CodegenResponse, Vec<String>>) {
        (self.value, self.response)
    }
}

/// A value and what `--used` / `--bundle` vendoring produced in the shell.
#[derive(Debug, Clone)]
#[must_use = "the vendor response does nothing until a pure step reads it"]
pub struct Vendored<T> {
    pub(in crate::plan) value: T,
    pub(in crate::plan) response: Option<Result<VendorOutcome, Vec<String>>>,
}

impl<T> Vendored<T> {
    /// The value and the optional vendor response, each owned.
    pub fn into_parts(self) -> (T, Option<Result<VendorOutcome, Vec<String>>>) {
        (self.value, self.response)
    }
}

/// The mistakes found in the markup files: what `.lint()` answered.
#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use = "lint findings do nothing until a pure step uses them"]
pub struct Linted {
    pub(in crate::plan) findings: Vec<FileFinding>,
}

impl Linted {
    /// The findings, file by file in the order of the sources.
    #[must_use]
    pub fn findings(&self) -> &[FileFinding] {
        &self.findings
    }
}

impl<T> ComparedManifests<T> {
    /// The value that requested the comparisons.
    pub const fn value(&self) -> &T {
        &self.value
    }

    /// The value, the diffs dropped.
    pub fn into_value(self) -> T {
        self.value
    }

    /// The result of each comparison.
    pub fn diffs(&self) -> &[Result<ManifestDiff, Error>] {
        &self.diffs
    }

    /// The value and its diffs, each owned.
    pub fn into_parts(self) -> (T, Vec<Result<ManifestDiff, Error>>) {
        (self.value, self.diffs)
    }
}

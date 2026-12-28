//! Command results, diagnostics and file changes for the shell to apply.

use alloc::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};
use std::path::{Path, PathBuf};

pub use sofi_types::reconcile;
use sofi_types::{codegen::Errors, package_name::PackageName};

use crate::{elements, file::CopyPair};

/// Something a run says to the person that is not a failure; the shell draws
/// it.
///
/// # Examples
///
/// ```
/// # use sofi_core::{elements::{Error, Manifest}, package_name::PackageName, report::Warning};
/// # fn main() -> Result<(), Box<dyn core::error::Error>> {
/// let why = Error::NoElements { manifest: Manifest::File("m.json".into()) };
/// let warning = Warning::NotCompared { name: "lit".parse::<PackageName>()?, why };
/// assert_eq!(warning.to_string(), "cannot compare the elements of lit");
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Warning {
    /// The elements of a dependency were not compared; the pins are updated anyway.
    #[error("cannot compare the elements of {name}")]
    NotCompared {
        /// The dependency.
        name: PackageName,
        /// Why its elements are not known.
        #[source]
        why: elements::Error,
    },
}

impl crate::diagnostics::Diagnostic for Warning {
    fn details(&self) -> crate::diagnostics::Details<'_> {
        use crate::diagnostics::Details;
        match self {
            Self::NotCompared { why, .. } => Details::default().warning().caused_by(why),
        }
    }
}

/// How a run ended: the worst of its parts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum ExitStatus {
    /// Nothing to flag: exit code 0.
    #[default]
    Success,
    /// Drift under `--check`, a breaking change, a lint error: exit code 1.
    Failure,
    /// A part of the run failed, and said why on stderr; the other parts were
    /// done: exit code 2.
    Error,
}

impl From<ExitStatus> for std::process::ExitCode {
    fn from(status: ExitStatus) -> Self {
        match status {
            ExitStatus::Success => Self::SUCCESS,
            ExitStatus::Failure => Self::from(1),
            ExitStatus::Error => Self::from(2),
        }
    }
}

/// The precondition for publishing a project file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Expected {
    /// Match the command's original read, including missing vs empty and the file mode.
    OriginalRead,
    /// Create only: the destination name must still be free at publication.
    Missing,
}

/// Publication ordering role of a generated output file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileRole {
    /// Any generated file other than a module root (`mod.rs`).
    Ordinary,
    /// A module root (`mod.rs`), renamed after ordinary submodules so it
    /// never points to an unpublished sibling.
    ModuleRoot,
}

impl FileRole {
    /// Classifies `path` as [`Self::ModuleRoot`] when its file name is `mod.rs`.
    #[must_use]
    pub fn for_path(path: &Path) -> Self {
        match path.file_name() {
            Some(name) if name == "mod.rs" => Self::ModuleRoot,
            Some(_) | None => Self::Ordinary,
        }
    }
}

/// How the shell validates and commits a planned file write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WritePolicy {
    /// A generated or vendored file guarded against symlink traversal below `guard_root`.
    Generated {
        /// Boundary directory under which symlink components are rejected.
        guard_root: Option<PathBuf>,
        /// Unix permission bits applied when staging the file, if specified.
        mode: Option<u32>,
        /// Publication ordering role (`mod.rs` publishes last).
        role: FileRole,
    },
    /// A managed Rust output checked against the file observed by reconciliation.
    Reconciled {
        /// Boundary directory below which symbolic links are rejected.
        guard_root: PathBuf,
        /// Previous generated text, or `None` when the name must still be free.
        original: Option<String>,
    },
    /// A project-owned file (`sofi.toml`, `Cargo.toml`, `build.rs`) rechecked against its original read.
    GuardedProject {
        /// Precondition checked against the original read before committing.
        expected: Expected,
        /// Publication order (ascending; config edits use `0` so companions follow).
        order: u8,
    },
}

impl WritePolicy {
    /// A generated write policy with `guard_root`, `mode`, and `role`.
    #[must_use]
    pub const fn generated(guard_root: Option<PathBuf>, mode: Option<u32>, role: FileRole) -> Self {
        Self::Generated { guard_root, mode, role }
    }

    /// A guarded project write policy with `expected` and publication `order`.
    #[must_use]
    pub const fn guarded_project(expected: Expected, order: u8) -> Self {
        Self::GuardedProject { expected, order }
    }

    /// The Unix permission bits requested by this write, if any.
    #[must_use]
    pub const fn mode(&self) -> Option<u32> {
        match self {
            Self::Generated { mode, .. } => *mode,
            Self::Reconciled { .. } | Self::GuardedProject { .. } => None,
        }
    }
}

/// One filesystem operation planned by a command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileOp {
    /// Write `bytes` to the path according to `policy`.
    Write {
        /// Full contents to write.
        bytes: Vec<u8>,
        /// Validation and publication policy.
        policy: WritePolicy,
    },
    /// Copy the file at `from` to the path guarded below `guard_root`.
    Copy {
        /// Source file path to copy from.
        from: PathBuf,
        /// Boundary directory under which symlink components are rejected.
        guard_root: Option<PathBuf>,
        /// Unix permission bits applied when staging the file, if specified.
        mode: Option<u32>,
    },
    /// Remove a stale generated file below `guard_root`.
    Remove {
        /// Boundary directory under which symlink components are rejected before removal.
        guard_root: PathBuf,
        /// Previous generated text for a reconciled file, absent for other removals.
        original: Option<String>,
    },
}

fn conflicting_path(
    other: &BTreeMap<PathBuf, FileOp>,
    path: &Path,
    existing: &FileOp,
) -> Option<PathBuf> {
    other.get(path).filter(|incoming| *incoming != existing).map(|_| path.to_path_buf())
}

/// Two [`FileChanges`] plans scheduled differing operations for the same path.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("conflicting file change at {}", path.display())]
pub struct FileChangeConflict {
    /// The path with colliding operations.
    pub path: PathBuf,
}

impl crate::diagnostics::Diagnostic for FileChangeConflict {
    fn details(&self) -> crate::diagnostics::Details<'_> {
        use crate::diagnostics::Details;
        Details::coded("SOFI0520")
    }
}

/// The ordered map of filesystem operations planned by a command.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileChanges(BTreeMap<PathBuf, FileOp>);

impl FileChanges {
    /// An empty set of file changes.
    #[must_use]
    pub const fn new() -> Self {
        Self(BTreeMap::new())
    }

    /// Whether no filesystem operation is planned.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// How many paths have planned operations.
    #[must_use]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// All planned operations in path order.
    #[must_use]
    pub const fn ops(&self) -> &BTreeMap<PathBuf, FileOp> {
        &self.0
    }

    /// Consumes the plan and returns the underlying map.
    #[must_use]
    pub fn into_ops(self) -> BTreeMap<PathBuf, FileOp> {
        self.0
    }

    /// The operation planned for `path`, if any.
    #[must_use]
    pub fn get(&self, path: &Path) -> Option<&FileOp> {
        self.0.get(path)
    }

    /// The bytes to be written to `path`, if `path` has a [`FileOp::Write`].
    #[must_use]
    pub fn written_bytes(&self, path: &Path) -> Option<&[u8]> {
        match self.0.get(path)? {
            FileOp::Write { bytes, .. } => Some(bytes.as_slice()),
            FileOp::Copy { .. } | FileOp::Remove { .. } => None,
        }
    }

    /// The source path to be copied to `path`, if `path` has a [`FileOp::Copy`].
    ///
    /// # Examples
    ///
    /// ```
    /// # use std::path::Path;
    /// # use sofi_core::report::FileChanges;
    /// let changes = FileChanges::new().with_copy(
    ///     sofi_core::file::CopyPair { from: "cache/a.js".into(), to: "out/a.js".into() },
    ///     Some("out".into()),
    ///     Some(0o644),
    /// );
    /// assert_eq!(changes.copied_from(Path::new("out/a.js")), Some(Path::new("cache/a.js")));
    /// ```
    #[must_use]
    pub fn copied_from(&self, path: &Path) -> Option<&Path> {
        match self.0.get(path)? {
            FileOp::Copy { from, .. } => Some(from.as_path()),
            FileOp::Write { .. } | FileOp::Remove { .. } => None,
        }
    }

    /// Every planned write `(path, bytes)` in path order.
    pub fn written_files(&self) -> impl Iterator<Item = (&Path, &[u8])> {
        self.0.iter().filter_map(|(path, op)| match op {
            FileOp::Write { bytes, .. } => Some((path.as_path(), bytes.as_slice())),
            FileOp::Copy { .. } | FileOp::Remove { .. } => None,
        })
    }

    /// Every planned copy `(destination, source)` in destination path order.
    pub fn copied_files(&self) -> impl Iterator<Item = (&Path, &Path)> {
        self.0.iter().filter_map(|(path, op)| match op {
            FileOp::Copy { from, .. } => Some((path.as_path(), from.as_path())),
            FileOp::Write { .. } | FileOp::Remove { .. } => None,
        })
    }

    /// Every path scheduled for removal, in path order.
    pub fn removed_paths(&self) -> impl Iterator<Item = &Path> {
        self.0.iter().filter_map(|(path, op)| match op {
            FileOp::Remove { .. } => Some(path.as_path()),
            FileOp::Write { .. } | FileOp::Copy { .. } => None,
        })
    }

    fn with_entry(mut self, path: PathBuf, op: FileOp) -> Self {
        self.0.entry(path).insert_entry(op);
        self
    }

    /// Schedules a write at `path` with `policy`.
    #[must_use]
    pub fn with_write(self, path: PathBuf, bytes: Vec<u8>, policy: WritePolicy) -> Self {
        self.with_entry(path, FileOp::Write { bytes, policy })
    }

    /// Schedules a file copy described by `pair` guarded under `guard_root`
    /// with optional Unix permission `mode`.
    ///
    /// # Examples
    ///
    /// ```
    /// # use std::path::Path;
    /// # use sofi_core::{file::CopyPair, report::FileChanges};
    /// let pair = CopyPair { from: "cache/a.js".into(), to: "out/a.js".into() };
    /// let changes = FileChanges::new().with_copy(pair, Some("out".into()), Some(0o644));
    /// assert_eq!(changes.copied_from(Path::new("out/a.js")), Some(Path::new("cache/a.js")));
    /// ```
    #[must_use]
    pub fn with_copy(self, pair: CopyPair, guard_root: Option<PathBuf>, mode: Option<u32>) -> Self {
        self.with_entry(pair.to, FileOp::Copy { from: pair.from, guard_root, mode })
    }

    /// Schedules a generated write with a path guard but no prior contents to check.
    /// Reconciled Rust outputs use [`WritePolicy::Reconciled`] instead.
    #[must_use]
    pub fn with_generated_write(
        self,
        path: PathBuf,
        bytes: Vec<u8>,
        guard_root: Option<PathBuf>,
    ) -> Self {
        let role = FileRole::for_path(&path);
        self.with_write(path, bytes, WritePolicy::generated(guard_root, None, role))
    }

    /// Schedules removal of `path` guarded under `guard_root` without a content snapshot.
    #[must_use]
    pub fn with_generated_remove(self, path: PathBuf, guard_root: PathBuf) -> Self {
        self.with_entry(path, FileOp::Remove { guard_root, original: None })
    }

    /// Schedules a guarded project edit at `path` with `order: 0`.
    #[must_use]
    pub fn with_project_edit(self, path: PathBuf, bytes: Vec<u8>, expected: Expected) -> Self {
        self.with_write(path, bytes, WritePolicy::guarded_project(expected, 0))
    }

    /// Combines `self` and `other`, unifying identical entries, removing any
    /// colliding path from the merged plan, and returning each collision.
    #[must_use]
    pub fn merge(self, other: Self) -> (Self, Vec<FileChangeConflict>) {
        let other_map = other.0;
        let conflicts: BTreeSet<PathBuf> = self
            .0
            .iter()
            .filter_map(|(path, existing)| conflicting_path(&other_map, path, existing))
            .collect();
        let merged = self
            .0
            .into_iter()
            .chain(other_map)
            .filter(|(path, _)| !conflicts.contains(path))
            .collect();
        (Self(merged), conflicts.into_iter().map(|path| FileChangeConflict { path }).collect())
    }

    /// Combines `self` and `other` if no path has conflicting operations.
    ///
    /// # Errors
    ///
    /// Returns every colliding path when `self` and `other` schedule differing
    /// operations at the same path.
    pub fn try_merge(self, other: Self) -> Result<Self, Vec<FileChangeConflict>> {
        let (merged, conflicts) = self.merge(other);
        conflicts.is_empty().then_some(merged).ok_or(conflicts)
    }
}

impl FromIterator<(PathBuf, FileOp)> for FileChanges {
    fn from_iter<I: IntoIterator<Item = (PathBuf, FileOp)>>(iter: I) -> Self {
        Self(iter.into_iter().collect())
    }
}

impl IntoIterator for FileChanges {
    type Item = (PathBuf, FileOp);
    type IntoIter = alloc::collections::btree_map::IntoIter<PathBuf, FileOp>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}

/// What a run wants done and said, as data: nothing here has happened yet.
///
/// # Examples
///
/// ```
/// # use sofi_core::report::{Report, ExitStatus};
/// let report = Report { lines: vec!["done".to_owned()], ..Report::default() };
/// assert_eq!(report.lines.len(), 1);
/// ```
#[derive(Debug, Clone, Default)]
#[must_use = "a report is only data: the shell applies it"]
pub struct Report {
    /// Filesystem writes and removals to commit, each carrying its own policy and guard root.
    pub changes: FileChanges,
    /// Lines for stdout.
    pub lines: Vec<String>,
    /// Lines for stderr.
    pub stderr: Vec<String>,
    /// The generator's errors, which the shell draws on stderr after its lines.
    pub errors: Vec<Arc<Errors>>,
    /// What the shell says after the lines, in its own way.
    pub warnings: Vec<Warning>,
    /// How the run ended.
    pub status: ExitStatus,
}

impl Report {
    /// One config write for the shell to apply against the document it read.
    pub(crate) fn config_edit(path: PathBuf, text: String) -> Self {
        Self {
            changes: FileChanges::new().with_project_edit(
                path,
                text.into_bytes(),
                Expected::OriginalRead,
            ),
            ..Self::default()
        }
    }

    /// The same report with nothing written or removed: each change becomes a
    /// line, in path order, saying what would have been written or removed in `format`.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_core::report::{FileChanges, Format, Report};
    /// let changes = FileChanges::new().with_generated_write("a.rs".into(), vec![1], None);
    /// let report = Report { changes, lines: vec!["done".to_owned()], ..Report::default() };
    /// let preview = report.preview(Format::Text);
    /// assert_eq!(preview.lines, ["would write a.rs", "done"]);
    /// assert!(preview.changes.is_empty());
    /// ```
    pub fn preview(self, format: Format) -> Self {
        let previews: Vec<String> =
            self.changes.ops().iter().map(|(path, op)| preview_line(path, op, format)).collect();
        Self {
            lines: previews.into_iter().chain(self.lines).collect(),
            changes: FileChanges::new(),
            ..self
        }
    }
}

/// The line that says `path` would have been written or removed, in `format`.
fn preview_line(path: &Path, op: &FileOp, format: Format) -> String {
    let (verb, kind) = match op {
        FileOp::Write { .. } => ("write", "would-write"),
        FileOp::Copy { .. } => ("copy", "would-copy"),
        FileOp::Remove { .. } => ("remove", "would-remove"),
    };
    match format {
        Format::Text => format!("would {verb} {}", path.display()),
        Format::Json => {
            serde_json::json!({ "kind": kind, "path": path.display().to_string() }).to_string()
        }
    }
}

/// A value a plan may be reported from.
#[diagnostic::on_unimplemented(
    message = "`report` needs a report: `{Self}` has none",
    label = "this says nothing of what to write or print",
    note = "`.report()` goes once, last, on a value with `impl IntoReport`"
)]
pub trait IntoReport {
    /// What the value wants written and said; its lines in `format`, the
    /// `--format` of the command, which the plan keeps and hands over.
    fn report(self, format: Format) -> Report;
}

/// A report reports itself.
impl IntoReport for Report {
    fn report(self, _: Format) -> Report {
        self
    }
}

/// What becomes of the changes of a report. `--dry-run` is `Preview`.
///
/// # Examples
///
/// ```
/// # use sofi_core::report::Write;
/// assert_eq!(Write::from(true), Write::Preview);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Write {
    /// Write the files.
    Apply,
    /// Say what would be written, write nothing.
    Preview,
}

/// The flag `--dry-run`.
impl From<bool> for Write {
    fn from(dry: bool) -> Self {
        write_mode(dry)
    }
}

const fn write_mode(dry: bool) -> Write {
    if dry { Write::Preview } else { Write::Apply }
}

/// How lines for a program or a person are laid out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Format {
    /// Human-readable lines.
    Text,
    /// One JSON object per line.
    Json,
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use rstest::rstest;

    use crate::{
        file::CopyPair,
        report::{Expected, FileChangeConflict, FileChanges, Format, Report},
    };

    #[rstest]
    #[case::text(Format::Text, &["would write out/a.rs", "would remove out/b.rs", "would copy out/c.js", "done"])]
    #[case::json(
        Format::Json,
        &[
            r#"{"kind":"would-write","path":"out/a.rs"}"#,
            r#"{"kind":"would-remove","path":"out/b.rs"}"#,
            r#"{"kind":"would-copy","path":"out/c.js"}"#,
            "done",
        ]
    )]
    fn preview_emits_writes_and_removals_in_path_order_and_clears_changes(
        #[case] format: Format,
        #[case] expected: &[&str],
    ) {
        let changes = FileChanges::new()
            .with_generated_write("out/a.rs".into(), b"new".to_vec(), Some("out".into()))
            .with_copy(
                CopyPair { from: "cache/c.js".into(), to: "out/c.js".into() },
                Some("out".into()),
                Some(0o644),
            )
            .with_generated_remove("out/b.rs".into(), "out".into());
        let report = Report { changes, lines: vec!["done".to_owned()], ..Report::default() };

        let preview = report.preview(format);

        assert_eq!(preview.lines, expected);
        assert!(preview.changes.is_empty());
    }

    #[rstest]
    #[case::disjoint_preserves_guarded_project(
        FileChanges::new().with_project_edit("sofi.toml".into(), b"cfg".to_vec(), Expected::OriginalRead),
        FileChanges::new().with_generated_write("ui.rs".into(), b"rust".to_vec(), Some(PathBuf::new())),
        Ok(FileChanges::new()
            .with_project_edit("sofi.toml".into(), b"cfg".to_vec(), Expected::OriginalRead)
            .with_generated_write("ui.rs".into(), b"rust".to_vec(), Some(PathBuf::new())))
    )]
    #[case::identical_entry_unifies(
        FileChanges::new().with_generated_write("ui.rs".into(), b"same".to_vec(), Some(PathBuf::new())),
        FileChanges::new().with_generated_write("ui.rs".into(), b"same".to_vec(), Some(PathBuf::new())),
        Ok(FileChanges::new().with_generated_write("ui.rs".into(), b"same".to_vec(), Some(PathBuf::new())))
    )]
    #[case::differing_writes_conflict(
        FileChanges::new().with_generated_write("ui.rs".into(), b"a".to_vec(), Some(PathBuf::new())),
        FileChanges::new().with_generated_write("ui.rs".into(), b"b".to_vec(), Some(PathBuf::new())),
        Err(vec![FileChangeConflict { path: "ui.rs".into() }])
    )]
    #[case::write_versus_remove_conflicts(
        FileChanges::new().with_generated_write("out/a.rs".into(), b"a".to_vec(), Some("out".into())),
        FileChanges::new().with_generated_remove("out/a.rs".into(), "out".into()),
        Err(vec![FileChangeConflict { path: "out/a.rs".into() }])
    )]
    #[case::copy_versus_write_conflicts(
        FileChanges::new().with_copy(
            CopyPair { from: "cache/a.js".into(), to: "out/a.js".into() },
            Some("out".into()),
            Some(0o644),
        ),
        FileChanges::new().with_generated_write("out/a.js".into(), b"a".to_vec(), Some("out".into())),
        Err(vec![FileChangeConflict { path: "out/a.js".into() }])
    )]
    fn try_merge_checks_conflicts_and_preserves_policies(
        #[case] left: FileChanges,
        #[case] right: FileChanges,
        #[case] expected: Result<FileChanges, Vec<FileChangeConflict>>,
    ) {
        assert_eq!(left.try_merge(right), expected);
    }
}

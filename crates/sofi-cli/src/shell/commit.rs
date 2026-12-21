//! Publishes the file changes in a command report.

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt as _;
use std::{
    collections::BTreeMap,
    fs,
    io::{self, ErrorKind, Write as _},
    path::{Path, PathBuf},
};

use sha2::{Digest as _, Sha256};
use sofi_core::{
    event::Event,
    file::{self, Cause},
    report::{Expected, FileChanges, FileOp, FileRole, WritePolicy},
};
use sofi_fs::OutputSnapshot;
use tempfile::TempPath;

use crate::shell::filesystem;

#[cfg(test)]
mod tests;

type OriginalReads = BTreeMap<PathBuf, Result<file::File, file::Error>>;

/// Validates in path order and stages all outputs before publishing any change.
/// A late error stops publication but does not roll back earlier files.
pub(crate) fn commit_changes(
    changes: FileChanges,
    original_reads: &OriginalReads,
    mut emit_event: impl FnMut(Event),
) -> Result<PublishedFiles, file::Error> {
    let checked_ops = changes
        .into_ops()
        .into_iter()
        .map(|(path, op)| preflight(resolve_file_op(path, op, original_reads)?))
        .filter_map(Result::transpose)
        .collect::<Result<Vec<_>, _>>()?;
    let mut staged_ops =
        checked_ops.into_iter().map(CommitOp::stage).collect::<Result<Vec<_>, _>>()?;
    // Stable ordering keeps path order within each publication group.
    staged_ops.sort_by_key(CommitOp::publish_order);
    staged_ops.into_iter().try_fold(PublishedFiles::default(), |counts, op| {
        publish(op).map(|result| record_publication(counts, result, &mut emit_event))
    })
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct PublishedFiles {
    pub(crate) written: usize,
    pub(crate) removed: usize,
}

enum Publication {
    Written(PathBuf),
    Removed,
    Unchanged,
}

enum CommitOp<'reads, WriteState> {
    Project(ProjectEdit<'reads>),
    Write(WriteState),
    Remove { path: PathBuf, guard: OutputGuard },
}

struct ProjectEdit<'reads> {
    path: PathBuf,
    original: &'reads file::File,
    expected: Expected,
    bytes: Vec<u8>,
    order: u8,
}

// Removal always checks the root and can never expect a missing file.
enum OutputGuard {
    PathOnly(PathBuf),
    Unchanged { root: PathBuf, digest: [u8; 32] },
}

enum WriteGuard {
    Unrestricted,
    Guarded(OutputGuard),
    CreateNew(PathBuf),
}

struct OutputTarget {
    path: PathBuf,
    guard: WriteGuard,
    role: FileRole,
}

enum WriteSource {
    Bytes(Vec<u8>),
    Copy(PathBuf),
}

struct PendingWrite {
    target: OutputTarget,
    source: WriteSource,
    mode: Option<u32>,
}

struct StagedWrite {
    target: OutputTarget,
    temp: TempPath,
}

fn resolve_file_op(
    path: PathBuf,
    op: FileOp,
    original_reads: &OriginalReads,
) -> Result<CommitOp<'_, PendingWrite>, file::Error> {
    Ok(match op {
        FileOp::Write { bytes, policy: WritePolicy::GuardedProject { expected, order } } => {
            let original = original_reads
                .get(&path)
                .ok_or_else(|| file::Error::ConfigChanged { path: path.clone() })?
                .as_ref()
                .map_err(Clone::clone)?;
            CommitOp::Project(ProjectEdit { path, original, expected, bytes, order })
        }
        FileOp::Write { bytes, policy: WritePolicy::Reconciled { guard_root, original } } => {
            let guard = match original {
                Some(text) => WriteGuard::Guarded(OutputGuard::unchanged(guard_root, &text)),
                None => WriteGuard::CreateNew(guard_root),
            };
            let role = FileRole::for_path(&path);
            CommitOp::Write(PendingWrite {
                target: OutputTarget { path, guard, role },
                source: WriteSource::Bytes(bytes),
                mode: None,
            })
        }
        FileOp::Write { bytes, policy: WritePolicy::Generated { guard_root, mode, role } } => {
            let guard = WriteGuard::generated(guard_root);
            CommitOp::Write(PendingWrite {
                target: OutputTarget { path, guard, role },
                source: WriteSource::Bytes(bytes),
                mode,
            })
        }
        FileOp::Copy { from, guard_root, mode } => {
            let guard = WriteGuard::generated(guard_root);
            CommitOp::Write(PendingWrite {
                target: OutputTarget { path, guard, role: FileRole::Ordinary },
                source: WriteSource::Copy(from),
                mode,
            })
        }
        FileOp::Remove { guard_root, original } => {
            let guard = match original {
                Some(text) => OutputGuard::unchanged(guard_root, &text),
                None => OutputGuard::PathOnly(guard_root),
            };
            CommitOp::Remove { path, guard }
        }
    })
}

impl OutputGuard {
    fn unchanged(root: PathBuf, text: &str) -> Self {
        Self::Unchanged { root, digest: Sha256::digest(text.as_bytes()).into() }
    }
}

fn verify_output(guard: &OutputGuard, path: &Path) -> Result<(), file::Error> {
    match guard {
        OutputGuard::PathOnly(root) => filesystem::reject_output_symlinks(root, path),
        OutputGuard::Unchanged { root, digest } => {
            verify_snapshot(root, path, OutputSnapshot::Present(*digest))
        }
    }
}

fn verify_snapshot(root: &Path, path: &Path, snapshot: OutputSnapshot) -> Result<(), file::Error> {
    filesystem::reject_output_symlinks(root, path)?;
    snapshot.verify(path).map_err(|error| write_error(path, &error))
}

impl WriteGuard {
    fn generated(root: Option<PathBuf>) -> Self {
        root.map(OutputGuard::PathOnly).map(Self::Guarded).unwrap_or(Self::Unrestricted)
    }

    fn verify(&self, path: &Path) -> Result<(), file::Error> {
        match self {
            Self::Unrestricted => Ok(()),
            Self::Guarded(guard) => verify_output(guard, path),
            Self::CreateNew(root) => verify_snapshot(root, path, OutputSnapshot::Missing),
        }
    }
}

fn preflight(
    op: CommitOp<'_, PendingWrite>,
) -> Result<Option<CommitOp<'_, PendingWrite>>, file::Error> {
    match &op {
        CommitOp::Project(edit) => {
            filesystem::verify_project_edit(&edit.path, edit.expected, edit.original)?;
        }
        CommitOp::Write(write) if can_skip_write(write)? => return Ok(None),
        CommitOp::Write(_) => {}
        CommitOp::Remove { path, guard } => verify_output(guard, path)?,
    }
    Ok(Some(op))
}

fn can_skip_write(write: &PendingWrite) -> Result<bool, file::Error> {
    // Reconciliation has already compared the bytes; only its snapshot needs checking.
    write.target.guard.verify(&write.target.path)?;
    if matches!(
        write.target.guard,
        WriteGuard::CreateNew(_) | WriteGuard::Guarded(OutputGuard::Unchanged { .. })
    ) {
        return Ok(false);
    }
    let path = &write.target.path;
    let existing = fs::metadata(path);
    if existing.as_ref().is_ok_and(fs::Metadata::is_dir) {
        return Err(file::Error::Write {
            path: path.clone(),
            cause: ErrorKind::IsADirectory.into(),
        });
    }
    match &write.source {
        WriteSource::Bytes(bytes) => {
            Ok(write.mode.is_none() && existing.is_ok() && filesystem::output_matches(path, bytes)?)
        }
        WriteSource::Copy(from)
            if fs::symlink_metadata(from).is_ok_and(|meta| meta.is_symlink()) =>
        {
            Err(file::Error::Symlink { link: from.clone() })
        }
        WriteSource::Copy(_) => Ok(false),
    }
}

impl<'reads> CommitOp<'reads, PendingWrite> {
    fn stage(self) -> Result<CommitOp<'reads, StagedWrite>, file::Error> {
        Ok(match self {
            Self::Project(edit) => CommitOp::Project(edit),
            Self::Write(write) => CommitOp::Write(write.stage()?),
            Self::Remove { path, guard } => CommitOp::Remove { path, guard },
        })
    }
}

impl PendingWrite {
    fn stage(self) -> Result<StagedWrite, file::Error> {
        let path = &self.target.path;
        let stage_error = |error: io::Error| write_error(path, &error);
        let parent =
            path.parent().filter(|dir| !dir.as_os_str().is_empty()).unwrap_or(Path::new("."));
        fs::create_dir_all(parent).map_err(stage_error)?;
        let permissions = staged_permissions(path, self.mode).map_err(stage_error)?;
        let temp = match self.source {
            WriteSource::Bytes(bytes) => stage_bytes(parent, &bytes, permissions),
            WriteSource::Copy(from) => stage_copy(parent, &from, permissions),
        }
        .map_err(stage_error)?;
        Ok(StagedWrite { temp, target: self.target })
    }
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum PublishOrder {
    Project(u8),
    Ordinary,
    ModuleRoot,
    Removal,
}

impl CommitOp<'_, StagedWrite> {
    fn publish_order(&self) -> PublishOrder {
        match self {
            Self::Project(edit) => PublishOrder::Project(edit.order),
            Self::Write(write) => match write.target.role {
                FileRole::Ordinary => PublishOrder::Ordinary,
                FileRole::ModuleRoot => PublishOrder::ModuleRoot,
            },
            Self::Remove { .. } => PublishOrder::Removal,
        }
    }
}

fn publish_project(edit: ProjectEdit<'_>) -> Result<Publication, file::Error> {
    let changed = filesystem::replace_project_file(edit.original, &edit.bytes)?;
    Ok(if changed { Publication::Written(edit.path) } else { Publication::Unchanged })
}

fn publish(op: CommitOp<'_, StagedWrite>) -> Result<Publication, file::Error> {
    match op {
        CommitOp::Project(edit) => publish_project(edit),
        CommitOp::Write(write) => write.persist().map(Publication::Written),
        CommitOp::Remove { path, guard } => {
            verify_output(&guard, &path)?;
            fs::remove_file(&path).map_err(|error| write_error(&path, &error))?;
            Ok(Publication::Removed)
        }
    }
}

fn record_publication(
    counts: PublishedFiles,
    result: Publication,
    emit_event: &mut impl FnMut(Event),
) -> PublishedFiles {
    match result {
        Publication::Written(path) => {
            emit_event(Event::Wrote(path));
            PublishedFiles { written: counts.written + 1, ..counts }
        }
        Publication::Removed => PublishedFiles { removed: counts.removed + 1, ..counts },
        Publication::Unchanged => counts,
    }
}

impl StagedWrite {
    fn persist(self) -> Result<PathBuf, file::Error> {
        // Verification does not reserve the path against a concurrent edit.
        let OutputTarget { path, guard, .. } = self.target;
        guard.verify(&path)?;
        match guard {
            WriteGuard::CreateNew(_) => self.temp.persist_noclobber(&path),
            WriteGuard::Guarded(_) | WriteGuard::Unrestricted => self.temp.persist(&path),
        }
        .map_err(|error| write_error(&path, &error.error))?;
        Ok(path)
    }
}

fn write_error(path: &Path, error: &io::Error) -> file::Error {
    file::Error::Write { path: path.to_owned(), cause: Cause::from(error) }
}

enum StagedPermissions {
    Default,
    Preserve(fs::Permissions),
    #[cfg(unix)]
    Explicit(u32),
}

fn staged_permissions(path: &Path, mode: Option<u32>) -> io::Result<StagedPermissions> {
    // Even an explicit mode must not mask a metadata error after creating the parent.
    let existing = match fs::metadata(path) {
        Ok(metadata) => StagedPermissions::Preserve(metadata.permissions()),
        Err(error) if error.kind() == ErrorKind::NotFound => StagedPermissions::Default,
        Err(error) => return Err(error),
    };
    Ok(match mode {
        None => existing,
        #[cfg(unix)]
        Some(bits) => StagedPermissions::Explicit(bits),
        #[cfg(not(unix))]
        Some(_) => StagedPermissions::Default,
    })
}

fn stage_bytes(
    parent: &Path,
    bytes: &[u8],
    permissions: StagedPermissions,
) -> io::Result<TempPath> {
    let temp = tempfile::Builder::new()
        .prefix(".sofi-tmp-")
        .make_in(parent, |staging_path| fs::File::create_new(staging_path))?;
    let mut file = temp.as_file();
    match permissions {
        StagedPermissions::Default => (),
        StagedPermissions::Preserve(perms) => file.set_permissions(perms)?,
        #[cfg(unix)]
        StagedPermissions::Explicit(bits) => {
            file.set_permissions(fs::Permissions::from_mode(bits))?;
        }
    }
    file.write_all(bytes)?;
    Ok(temp.into_temp_path())
}

fn stage_copy(parent: &Path, from: &Path, permissions: StagedPermissions) -> io::Result<TempPath> {
    let temp = tempfile::Builder::new()
        .prefix(".sofi-tmp-")
        .make_in(parent, |staging_path| fs::copy(from, staging_path).map(drop))?;
    match permissions {
        StagedPermissions::Default => (),
        StagedPermissions::Preserve(perms) => fs::set_permissions(temp.path(), perms)?,
        #[cfg(unix)]
        StagedPermissions::Explicit(bits) => set_copy_mode(temp.path(), bits)?,
    }
    Ok(temp.into_temp_path())
}

#[cfg(unix)]
fn set_copy_mode(path: &Path, bits: u32) -> io::Result<()> {
    if fs::metadata(path)?.permissions().mode() & 0o7777 != bits {
        filesystem::chmod(path, bits)?;
    }
    Ok(())
}

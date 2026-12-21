//! Publishes the file changes in a command report.

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt as _;
use std::{
    collections::BTreeMap,
    fs,
    io::{self, ErrorKind, Write as _},
    path::{Path, PathBuf},
};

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
) -> Result<(), file::Error> {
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
    staged_ops.into_iter().try_for_each(|op| publish(op, &mut emit_event))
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

struct OutputGuard {
    root: PathBuf,
    // None checks only symlinks; Some(OutputSnapshot::Missing) also requires a vacant path.
    snapshot: Option<OutputSnapshot>,
}

struct OutputTarget {
    path: PathBuf,
    guard: Option<OutputGuard>,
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
            let snapshot =
                original.as_deref().map(snapshot_text).unwrap_or(OutputSnapshot::Missing);
            let guard = OutputGuard { root: guard_root, snapshot: Some(snapshot) };
            let role = FileRole::for_path(&path);
            CommitOp::Write(PendingWrite {
                target: OutputTarget { path, guard: Some(guard), role },
                source: WriteSource::Bytes(bytes),
                mode: None,
            })
        }
        FileOp::Write { bytes, policy: WritePolicy::Generated { guard_root, mode, role } } => {
            let guard = guard_root.map(|root| OutputGuard { root, snapshot: None });
            CommitOp::Write(PendingWrite {
                target: OutputTarget { path, guard, role },
                source: WriteSource::Bytes(bytes),
                mode,
            })
        }
        FileOp::Copy { from, guard_root, mode } => {
            let guard = guard_root.map(|root| OutputGuard { root, snapshot: None });
            CommitOp::Write(PendingWrite {
                target: OutputTarget { path, guard, role: FileRole::Ordinary },
                source: WriteSource::Copy(from),
                mode,
            })
        }
        FileOp::Remove { guard_root, original } => {
            let guard =
                OutputGuard { root: guard_root, snapshot: original.as_deref().map(snapshot_text) };
            CommitOp::Remove { path, guard }
        }
    })
}

fn snapshot_text(text: &str) -> OutputSnapshot {
    OutputSnapshot::from(text.as_bytes())
}

impl OutputGuard {
    fn verify(&self, path: &Path) -> Result<(), file::Error> {
        filesystem::reject_output_symlinks(&self.root, path)?;
        self.snapshot
            .map(|snapshot| snapshot.verify(path))
            .unwrap_or(Ok(()))
            .map_err(|error| write_error(path, &error))
    }
}

impl OutputTarget {
    fn verify_guard(&self) -> Result<Option<OutputSnapshot>, file::Error> {
        match &self.guard {
            Some(guard) => guard.verify(&self.path).map(|()| guard.snapshot),
            None => Ok(None),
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
        CommitOp::Remove { path, guard } => guard.verify(path)?,
    }
    Ok(Some(op))
}

fn can_skip_write(write: &PendingWrite) -> Result<bool, file::Error> {
    // Reconciliation has already compared the bytes; only its snapshot needs checking.
    if write.target.verify_guard()?.is_some() {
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

fn publish(
    op: CommitOp<'_, StagedWrite>,
    emit_event: &mut impl FnMut(Event),
) -> Result<(), file::Error> {
    let written_path = match op {
        CommitOp::Project(edit) => {
            filesystem::replace_project_file(edit.original, &edit.bytes)?.then_some(edit.path)
        }
        CommitOp::Write(write) => Some(write.persist()?),
        CommitOp::Remove { path, guard } => {
            guard.verify(&path)?;
            fs::remove_file(&path).map_err(|error| write_error(&path, &error))?;
            None
        }
    };
    if let Some(path) = written_path {
        emit_event(Event::Wrote(path));
    }
    Ok(())
}

impl StagedWrite {
    fn persist(self) -> Result<PathBuf, file::Error> {
        // Verification does not reserve the path against a concurrent edit.
        let snapshot = self.target.verify_guard()?;
        let path = self.target.path;
        match snapshot {
            Some(OutputSnapshot::Missing) => self.temp.persist_noclobber(&path),
            Some(OutputSnapshot::Present(_)) | None => self.temp.persist(&path),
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

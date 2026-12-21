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
    originals: &OriginalReads,
    mut report: impl FnMut(Event),
) -> Result<(), file::Error> {
    let checked = changes
        .into_ops()
        .into_iter()
        .map(|entry| preflight(classify_op(entry, originals)?))
        .filter_map(Result::transpose)
        .collect::<Result<Vec<_>, _>>()?;
    let mut staged = checked.into_iter().map(Change::stage).collect::<Result<Vec<_>, _>>()?;
    // Stable ordering keeps path order within each publication group.
    staged.sort_by_key(Change::order);
    for change in staged {
        publish(change, &mut report)?;
    }
    Ok(())
}

enum Change<'r, W> {
    Project(ProjectEdit<'r>),
    Write(W),
    Remove { path: PathBuf, guard: Guard },
}

struct ProjectEdit<'r> {
    path: PathBuf,
    original: &'r file::File,
    expected: Expected,
    bytes: Vec<u8>,
    order: u8,
}

struct Guard {
    root: PathBuf,
    original: Option<OutputSnapshot>,
}

struct Output {
    path: PathBuf,
    guard: Option<Guard>,
    role: FileRole,
}

enum Source {
    Bytes(Vec<u8>),
    Copy(PathBuf),
}

struct GeneratedWrite {
    output: Output,
    source: Source,
    mode: Option<u32>,
}

struct StagedWrite {
    output: Output,
    temp: TempPath,
}

fn classify_op(
    (path, op): (PathBuf, FileOp),
    originals: &OriginalReads,
) -> Result<Change<'_, GeneratedWrite>, file::Error> {
    let change = match op {
        FileOp::Write { bytes, policy: WritePolicy::GuardedProject { expected, order } } => {
            let original = originals
                .get(&path)
                .ok_or_else(|| file::Error::ConfigChanged { path: path.clone() })?
                .as_ref()
                .map_err(Clone::clone)?;
            Change::Project(ProjectEdit { path, original, expected, bytes, order })
        }
        FileOp::Write { bytes, policy: WritePolicy::Reconciled { guard_root, original } } => {
            let snapshot =
                original.as_deref().map(snapshot_text).unwrap_or(OutputSnapshot::Missing);
            let guard = Guard { root: guard_root, original: Some(snapshot) };
            let role = FileRole::for_path(&path);
            Change::Write(GeneratedWrite {
                output: Output { path, guard: Some(guard), role },
                source: Source::Bytes(bytes),
                mode: None,
            })
        }
        FileOp::Write { bytes, policy: WritePolicy::Generated { guard_root, mode, role } } => {
            let guard = guard_root.map(|root| Guard { root, original: None });
            Change::Write(GeneratedWrite {
                output: Output { path, guard, role },
                source: Source::Bytes(bytes),
                mode,
            })
        }
        FileOp::Copy { from, guard_root, mode } => {
            let guard = guard_root.map(|root| Guard { root, original: None });
            Change::Write(GeneratedWrite {
                output: Output { path, guard, role: FileRole::Ordinary },
                source: Source::Copy(from),
                mode,
            })
        }
        FileOp::Remove { guard_root, original } => {
            let guard =
                Guard { root: guard_root, original: original.as_deref().map(snapshot_text) };
            Change::Remove { path, guard }
        }
    };
    Ok(change)
}

fn snapshot_text(text: &str) -> OutputSnapshot {
    OutputSnapshot::from(text.as_bytes())
}

impl Guard {
    fn check(&self, path: &Path) -> Result<(), file::Error> {
        filesystem::check_link(&self.root, path)?;
        self.original
            .map(|original| original.verify(path))
            .unwrap_or(Ok(()))
            .map_err(|error| write_error(path, &error))
    }
}

impl Output {
    fn check(&self) -> Result<Option<OutputSnapshot>, file::Error> {
        match &self.guard {
            Some(guard) => guard.check(&self.path).map(|()| guard.original),
            None => Ok(None),
        }
    }
}

fn preflight(
    change: Change<'_, GeneratedWrite>,
) -> Result<Option<Change<'_, GeneratedWrite>>, file::Error> {
    match &change {
        Change::Project(edit) => {
            filesystem::check_project_edit(&edit.path, edit.expected, edit.original)?;
        }
        Change::Write(write) if can_skip_write(write)? => return Ok(None),
        Change::Write(_) => {}
        Change::Remove { path, guard } => guard.check(path)?,
    }
    Ok(Some(change))
}

fn can_skip_write(write: &GeneratedWrite) -> Result<bool, file::Error> {
    // Reconciliation has already compared the bytes; only its snapshot needs checking.
    if write.output.check()?.is_some() {
        return Ok(false);
    }
    let path = &write.output.path;
    let existing = fs::metadata(path);
    if existing.as_ref().is_ok_and(fs::Metadata::is_dir) {
        return Err(file::Error::Write {
            path: path.clone(),
            cause: ErrorKind::IsADirectory.into(),
        });
    }
    match &write.source {
        Source::Bytes(bytes) => {
            Ok(write.mode.is_none() && existing.is_ok() && filesystem::output_matches(path, bytes)?)
        }
        Source::Copy(from) if fs::symlink_metadata(from).is_ok_and(|meta| meta.is_symlink()) => {
            Err(file::Error::Symlink { link: from.clone() })
        }
        Source::Copy(_) => Ok(false),
    }
}

impl<'r> Change<'r, GeneratedWrite> {
    fn stage(self) -> Result<Change<'r, StagedWrite>, file::Error> {
        Ok(match self {
            Self::Project(edit) => Change::Project(edit),
            Self::Write(write) => Change::Write(write.stage()?),
            Self::Remove { path, guard } => Change::Remove { path, guard },
        })
    }
}

impl GeneratedWrite {
    fn stage(self) -> Result<StagedWrite, file::Error> {
        let path = &self.output.path;
        let failed = |error: io::Error| write_error(path, &error);
        let parent =
            path.parent().filter(|dir| !dir.as_os_str().is_empty()).unwrap_or(Path::new("."));
        fs::create_dir_all(parent).map_err(failed)?;
        let permissions = staged_permissions(path, self.mode).map_err(failed)?;
        let temp = match self.source {
            Source::Bytes(bytes) => stage_bytes(parent, &bytes, permissions),
            Source::Copy(from) => stage_copy(parent, &from, permissions),
        }
        .map_err(failed)?;
        Ok(StagedWrite { temp, output: self.output })
    }
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum PublishOrder {
    Project(u8),
    Ordinary,
    ModuleRoot,
    Removal,
}

impl Change<'_, StagedWrite> {
    fn order(&self) -> PublishOrder {
        match self {
            Self::Project(edit) => PublishOrder::Project(edit.order),
            Self::Write(write) => match write.output.role {
                FileRole::Ordinary => PublishOrder::Ordinary,
                FileRole::ModuleRoot => PublishOrder::ModuleRoot,
            },
            Self::Remove { .. } => PublishOrder::Removal,
        }
    }
}

fn publish(
    change: Change<'_, StagedWrite>,
    report: &mut impl FnMut(Event),
) -> Result<(), file::Error> {
    let written = match change {
        Change::Project(edit) => {
            filesystem::replace_project_file(edit.original, &edit.bytes)?.then_some(edit.path)
        }
        Change::Write(write) => Some(write.persist()?),
        Change::Remove { path, guard } => {
            guard.check(&path)?;
            fs::remove_file(&path).map_err(|error| write_error(&path, &error))?;
            None
        }
    };
    if let Some(path) = written {
        report(Event::Wrote(path));
    }
    Ok(())
}

impl StagedWrite {
    fn persist(self) -> Result<PathBuf, file::Error> {
        let original = self.output.check()?;
        let path = self.output.path;
        match original {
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
        .make_in(parent, |path| fs::File::create_new(path))?;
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
        .make_in(parent, |tmp_path| fs::copy(from, tmp_path).map(drop))?;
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

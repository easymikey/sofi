//! Publishes the file changes in a command report.

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt as _;
use std::{
    collections::BTreeMap,
    fs,
    io::{self, ErrorKind, Write as _},
    path::{Path, PathBuf},
};

use sofi::cli_files::OutputSnapshot;
use sofi_core::{
    event::Event,
    file::{self, Cause},
    report::{Expected, FileChanges, FileOp, FileRole, WritePolicy},
};
use tempfile::TempPath;

use crate::shell::{commit::vendor_ownership::Publication, filesystem};

mod vendor_ownership;

#[cfg(test)]
mod tests;

type ProjectReads = BTreeMap<PathBuf, Result<file::File, file::Error>>;

/// Validates in path order and stages all outputs before publishing any change.
/// A late error stops publication but does not roll back earlier files.
pub(crate) fn apply(
    changes: FileChanges,
    reads: &ProjectReads,
    emit: impl FnMut(Event),
) -> Result<Summary, file::Error> {
    commit(checked(changes, reads)?, None, emit)
}

pub(crate) fn apply_vendor(
    changes: FileChanges,
    responses: &sofi_core::Responses,
    project: &Path,
    emit: impl FnMut(Event),
) -> Result<Summary, sofi_core::error::Error> {
    let ops = checked(changes, &responses.read)?;
    let publication = vendor_ownership::begin(
        &ops,
        responses,
        project,
        vendor_ownership::state_home().as_deref(),
    )?;
    Ok(commit(ops, publication, emit)?)
}

fn checked(
    changes: FileChanges,
    reads: &ProjectReads,
) -> Result<Vec<Operation<'_, PendingWrite>>, file::Error> {
    changes
        .into_iter()
        .map(|(path, op)| preflight(resolve(path, op, reads)?))
        .filter_map(Result::transpose)
        .collect()
}

fn commit(
    checked: Vec<Operation<'_, PendingWrite>>,
    mut publication: Option<Publication>,
    mut emit: impl FnMut(Event),
) -> Result<Summary, file::Error> {
    let mut staged = checked.into_iter().map(Operation::stage).collect::<Result<Vec<_>, _>>()?;
    // Stable ordering keeps path order within each publication group.
    staged.sort_by_key(Operation::order);
    let prepared =
        publication.as_mut().map(|owner| vendor_ownership::prepare(owner, &staged)).transpose()?;
    let summary = staged.into_iter().try_fold(Summary::default(), |counts, op| {
        publish(op, publication.as_ref()).map(|result| record(counts, result, &mut emit))
    })?;
    if let Some(receipt) = prepared {
        receipt.publish()?;
    }
    Ok(summary)
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Summary {
    pub(crate) written: usize,
    pub(crate) removed: usize,
}

enum Outcome {
    Written(PathBuf),
    Removed,
    Unchanged,
}

enum Operation<'reads, WriteState> {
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
    Unchanged { root: PathBuf, snapshot: OutputSnapshot },
}

enum WriteGuard {
    Unrestricted,
    Require(OutputGuard),
    CreateNew(PathBuf),
}

struct Destination {
    path: PathBuf,
    guard: WriteGuard,
    role: FileRole,
}

enum Source {
    Bytes(Vec<u8>),
    Copy(PathBuf),
}

struct PendingWrite {
    target: Destination,
    source: Source,
    mode: Option<u32>,
}

struct StagedWrite {
    target: Destination,
    temp: TempPath,
}

fn resolve(
    path: PathBuf,
    op: FileOp,
    reads: &ProjectReads,
) -> Result<Operation<'_, PendingWrite>, file::Error> {
    Ok(match op {
        FileOp::Write { bytes, policy: WritePolicy::GuardedProject { expected, order } } => {
            let original = reads
                .get(&path)
                .ok_or_else(|| file::Error::ConfigChanged { path: path.clone() })?
                .as_ref()
                .map_err(Clone::clone)?;
            Operation::Project(ProjectEdit { path, original, expected, bytes, order })
        }
        FileOp::Write { bytes, policy: WritePolicy::Reconciled { guard_root, original } } => {
            let guard = match original {
                Some(text) => WriteGuard::Require(OutputGuard::unchanged(guard_root, &text)),
                None => WriteGuard::CreateNew(guard_root),
            };
            let role = FileRole::for_path(&path);
            Operation::Write(PendingWrite {
                target: Destination { path, guard, role },
                source: Source::Bytes(bytes),
                mode: None,
            })
        }
        FileOp::Write { bytes, policy: WritePolicy::Generated { guard_root, mode, role } } => {
            let guard = WriteGuard::generated(guard_root);
            Operation::Write(PendingWrite {
                target: Destination { path, guard, role },
                source: Source::Bytes(bytes),
                mode,
            })
        }
        FileOp::Copy { from, guard_root, mode } => {
            let guard = WriteGuard::generated(guard_root);
            Operation::Write(PendingWrite {
                target: Destination { path, guard, role: FileRole::Ordinary },
                source: Source::Copy(from),
                mode,
            })
        }
        FileOp::Remove { guard_root, original } => {
            let guard = match original {
                Some(text) => OutputGuard::unchanged(guard_root, &text),
                None => OutputGuard::PathOnly(guard_root),
            };
            Operation::Remove { path, guard }
        }
    })
}

impl OutputGuard {
    fn unchanged(root: PathBuf, text: &str) -> Self {
        Self::Unchanged { root, snapshot: OutputSnapshot::from(text.as_bytes()) }
    }
}

fn verify_output(guard: &OutputGuard, path: &Path) -> Result<(), file::Error> {
    match guard {
        OutputGuard::PathOnly(root) => filesystem::reject_output_symlinks(root, path),
        OutputGuard::Unchanged { root, snapshot } => verify_snapshot(root, path, *snapshot),
    }
}

fn verify_snapshot(root: &Path, path: &Path, snapshot: OutputSnapshot) -> Result<(), file::Error> {
    filesystem::reject_output_symlinks(root, path)?;
    snapshot.verify(path).map_err(|error| write_error(path, &error))
}

impl WriteGuard {
    fn generated(root: Option<PathBuf>) -> Self {
        root.map(OutputGuard::PathOnly).map(Self::Require).unwrap_or(Self::Unrestricted)
    }

    fn verify(&self, path: &Path) -> Result<(), file::Error> {
        match self {
            Self::Unrestricted => Ok(()),
            Self::Require(guard) => verify_output(guard, path),
            Self::CreateNew(root) => verify_snapshot(root, path, OutputSnapshot::Missing),
        }
    }
}

#[derive(PartialEq, Eq)]
enum WriteDisposition {
    Skip,
    Write,
}

fn preflight(
    op: Operation<'_, PendingWrite>,
) -> Result<Option<Operation<'_, PendingWrite>>, file::Error> {
    match &op {
        Operation::Project(edit) => {
            filesystem::verify_project_edit(&edit.path, edit.expected, edit.original)?;
        }
        Operation::Write(write) if write_disposition(write)? == WriteDisposition::Skip => {
            return Ok(None);
        }
        Operation::Write(_) => {}
        Operation::Remove { path, guard } => verify_output(guard, path)?,
    }
    Ok(Some(op))
}

fn write_disposition(write: &PendingWrite) -> Result<WriteDisposition, file::Error> {
    // Reconciliation has already compared the bytes; only its snapshot needs checking.
    write.target.guard.verify(&write.target.path)?;
    if matches!(
        write.target.guard,
        WriteGuard::CreateNew(_) | WriteGuard::Require(OutputGuard::Unchanged { .. })
    ) {
        return Ok(WriteDisposition::Write);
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
        Source::Bytes(bytes)
            if write.mode.is_none()
                && existing.is_ok()
                && filesystem::output_matches(path, bytes)? == filesystem::OutputMatch::Matches =>
        {
            Ok(WriteDisposition::Skip)
        }
        Source::Copy(from) if fs::symlink_metadata(from).is_ok_and(|meta| meta.is_symlink()) => {
            Err(file::Error::Symlink { link: from.clone() })
        }
        Source::Bytes(_) | Source::Copy(_) => Ok(WriteDisposition::Write),
    }
}

impl<'reads> Operation<'reads, PendingWrite> {
    fn stage(self) -> Result<Operation<'reads, StagedWrite>, file::Error> {
        Ok(match self {
            Self::Project(edit) => Operation::Project(edit),
            Self::Write(write) => Operation::Write(write.stage()?),
            Self::Remove { path, guard } => Operation::Remove { path, guard },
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
        let permissions = permissions_for(path, self.mode).map_err(stage_error)?;
        let temp = match self.source {
            Source::Bytes(bytes) => stage_bytes(parent, &bytes, permissions),
            Source::Copy(from) => stage_copy(parent, &from, permissions),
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

impl Operation<'_, StagedWrite> {
    fn order(&self) -> PublishOrder {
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

fn publish_project(edit: ProjectEdit<'_>) -> Result<Outcome, file::Error> {
    match filesystem::replace_project_file(edit.original, &edit.bytes)? {
        filesystem::FileEditOutcome::Replaced => Ok(Outcome::Written(edit.path)),
        filesystem::FileEditOutcome::Unchanged => Ok(Outcome::Unchanged),
    }
}

fn verify_removal(
    owner: Option<&Publication>,
    guard: &OutputGuard,
    path: &Path,
) -> Result<(), file::Error> {
    if let (Some(owner), OutputGuard::PathOnly(root)) = (owner, guard) {
        return owner.recheck(root, path);
    }
    verify_output(guard, path)
}

fn publish(
    op: Operation<'_, StagedWrite>,
    publication: Option<&Publication>,
) -> Result<Outcome, file::Error> {
    match op {
        Operation::Project(edit) => publish_project(edit),
        Operation::Write(write) => write.persist().map(Outcome::Written),
        Operation::Remove { path, guard } => {
            verify_removal(publication, &guard, &path)?;
            fs::remove_file(&path).map_err(|error| write_error(&path, &error))?;
            Ok(Outcome::Removed)
        }
    }
}

fn record(counts: Summary, result: Outcome, emit: &mut impl FnMut(Event)) -> Summary {
    match result {
        Outcome::Written(path) => {
            emit(Event::Wrote(path));
            Summary { written: counts.written + 1, ..counts }
        }
        Outcome::Removed => Summary { removed: counts.removed + 1, ..counts },
        Outcome::Unchanged => counts,
    }
}

impl StagedWrite {
    fn persist(self) -> Result<PathBuf, file::Error> {
        // Verification does not reserve the path against a concurrent edit.
        let Destination { path, guard, .. } = self.target;
        guard.verify(&path)?;
        match guard {
            WriteGuard::CreateNew(_) => self.temp.persist_noclobber(&path),
            WriteGuard::Require(_) | WriteGuard::Unrestricted => self.temp.persist(&path),
        }
        .map_err(|error| write_error(&path, &error.error))?;
        Ok(path)
    }
}

fn write_error(path: &Path, error: &io::Error) -> file::Error {
    file::Error::Write { path: path.to_owned(), cause: Cause::from(error) }
}

enum Permissions {
    Default,
    Preserve(fs::Permissions),
    #[cfg(unix)]
    Explicit(u32),
}

fn permissions_for(path: &Path, mode: Option<u32>) -> io::Result<Permissions> {
    // Even an explicit mode must not mask a metadata error after creating the parent.
    let existing = match fs::metadata(path) {
        Ok(metadata) => Permissions::Preserve(metadata.permissions()),
        Err(error) if error.kind() == ErrorKind::NotFound => Permissions::Default,
        Err(error) => return Err(error),
    };
    Ok(match mode {
        None => existing,
        #[cfg(unix)]
        Some(bits) => Permissions::Explicit(bits),
        #[cfg(not(unix))]
        Some(_) => Permissions::Default,
    })
}

fn stage_bytes(parent: &Path, bytes: &[u8], permissions: Permissions) -> io::Result<TempPath> {
    let temp = tempfile::Builder::new()
        .prefix(".sofi-tmp-")
        .make_in(parent, |staging_path| fs::File::create_new(staging_path))?;
    let mut file = temp.as_file();
    match permissions {
        Permissions::Default => (),
        Permissions::Preserve(perms) => file.set_permissions(perms)?,
        #[cfg(unix)]
        Permissions::Explicit(bits) => {
            file.set_permissions(fs::Permissions::from_mode(bits))?;
        }
    }
    file.write_all(bytes)?;
    Ok(temp.into_temp_path())
}

fn stage_copy(parent: &Path, from: &Path, permissions: Permissions) -> io::Result<TempPath> {
    let temp = tempfile::Builder::new()
        .prefix(".sofi-tmp-")
        .make_in(parent, |staging_path| fs::copy(from, staging_path).map(drop))?;
    match permissions {
        Permissions::Default => (),
        Permissions::Preserve(perms) => fs::set_permissions(temp.path(), perms)?,
        #[cfg(unix)]
        Permissions::Explicit(bits) => set_copy_mode(temp.path(), bits)?,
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

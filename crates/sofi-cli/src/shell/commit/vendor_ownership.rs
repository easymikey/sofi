//! Private receipts for vendor outputs. A receipt can veto a planned removal,
//! never supply a path to remove.

#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _};
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    io::{self, ErrorKind, Write as _},
    path::{Path, PathBuf},
};

use sha2::{Digest as _, Sha256};
use sofi_core::{Responses, command::VendorError, error::Error, file};

use crate::{
    generate::resolved_output,
    shell::{
        commit::{
            Operation, OutputGuard, PendingWrite, Source, StagedWrite, WriteGuard, write_error,
        },
        filesystem, listing,
    },
};

type Receipts = BTreeMap<String, String>;

pub(in crate::shell::commit) struct Publication {
    root: PathBuf,
    resolved: PathBuf,
    receipt: PathBuf,
    _lock: fs::File,
    writes: BTreeSet<PathBuf>,
    previous: Receipts,
    next: Receipts,
}

pub(in crate::shell::commit) fn begin(
    ops: &[Operation<'_, PendingWrite>],
    responses: &Responses,
    project: &Path,
    home: Option<&Path>,
) -> Result<Option<Publication>, Error> {
    // Plain `vendor` reports copies directly. Sync also writes non-vendor
    // generated files; only enroll destinations from the vendor response.
    let destinations = responses
        .vendor
        .values()
        .filter_map(|answer| answer.as_ref().ok())
        .flat_map(|outcome| outcome.writes.iter())
        .filter(|write| matches!(write.source, sofi_core::exchange::VendorWriteSource::Bytes(_)))
        .map(|write| write.destination.as_path())
        .collect::<BTreeSet<_>>();
    let writes = ops.iter().filter_map(|op| vendor_write(op, &destinations));
    let removals = ops.iter().filter_map(removal);
    let Some((root, _)) = writes.clone().chain(removals.clone()).next() else {
        return Ok(None);
    };
    // Preflight guards descendants but allows a link at the root itself.
    listing::real_directory(root)?;
    let approved = writes
        .map(|(dir, path)| {
            (dir == root && path != root).then(|| path.to_owned()).ok_or_else(|| changed(path))
        })
        .collect::<Result<_, file::Error>>()?;
    let mut owner = Publication::open(root, project, approved, home)
        .map_err(|error| write_error(root, &error))?;
    for (dir, path) in removals {
        validate_path(root, dir, path)?;
        approve_removal(&mut owner, path)?;
    }
    Ok(Some(owner))
}

#[derive(PartialEq, Eq)]
enum ReceiptMatch {
    Verified,
    Unverified,
}

enum FilePresence {
    Regular,
    Missing,
}

fn matches(owner: &Publication, path: &Path, key: &str) -> Result<ReceiptMatch, file::Error> {
    owner.check_root()?;
    let Some(expected) = owner.previous.get(key) else {
        return Ok(ReceiptMatch::Unverified);
    };
    let actual = stamp(path, key).map_err(|error| write_error(path, &error))?;
    Ok(if *expected == actual { ReceiptMatch::Verified } else { ReceiptMatch::Unverified })
}

fn approve_removal(owner: &mut Publication, path: &Path) -> Result<(), Error> {
    let key = owner.key(path)?;
    if matches(owner, path, &key)? == ReceiptMatch::Unverified {
        let stale = VendorError::Stale { path: path.to_owned() };
        return Err(Error::Command(stale.into()));
    }
    owner.next.remove(&key);
    Ok(())
}

impl Publication {
    fn open(
        root: &Path,
        project: &Path,
        writes: BTreeSet<PathBuf>,
        home: Option<&Path>,
    ) -> io::Result<Self> {
        let resolved = resolve(root)?;
        let dir = state_directory(&resolved, home.ok_or_else(invalid)?)?;
        let id = token(&resolved);
        let lock_path = dir.join(format!("{id}.lock"));
        let receipt = dir.join(format!("{id}-{}.json", token(&resolve(project)?)));
        regular_or_missing(&lock_path)?;
        let lock = fs::File::options().create(true).truncate(false).write(true).open(lock_path)?;
        lock.lock()?;
        let previous = read(&receipt)?;
        Ok(Self {
            root: root.to_owned(),
            resolved,
            receipt,
            writes,
            _lock: lock,
            next: previous.clone(),
            previous,
        })
    }

    fn key(&self, path: &Path) -> Result<String, file::Error> {
        let relative = path.strip_prefix(&self.root).map_err(|_| changed(path))?;
        let scoped = Sha256::new().chain_update(self.receipt.as_os_str().as_encoded_bytes());
        Ok(format!("{:x}", scoped.chain_update(relative.as_os_str().as_encoded_bytes()).finalize()))
    }

    fn check_root(&self) -> Result<(), file::Error> {
        listing::real_directory(&self.root)?;
        let current =
            fs::canonicalize(&self.root).map_err(|error| write_error(&self.root, &error))?;
        (current == self.resolved).then_some(()).ok_or_else(|| changed(&self.root))
    }

    pub(in crate::shell::commit) fn recheck(
        &self,
        root: &Path,
        path: &Path,
    ) -> Result<(), file::Error> {
        validate_path(&self.root, root, path)?;
        match matches(self, path, &self.key(path)?)? {
            ReceiptMatch::Verified => Ok(()),
            ReceiptMatch::Unverified => Err(changed(path)),
        }
    }
}

pub(in crate::shell::commit) fn prepare(
    owner: &mut Publication,
    staged: &[Operation<'_, StagedWrite>],
) -> Result<PreparedReceipt, file::Error> {
    owner.check_root()?;
    let writes = staged.iter().filter_map(|op| match op {
        Operation::Write(write) => Some(write),
        Operation::Project(_) | Operation::Remove { .. } => None,
    });
    for write in writes.filter(|write| owner.writes.contains(&write.target.path)) {
        let path = &write.target.path;
        let key = owner.key(path)?;
        let digest = stamp(&write.temp, &key).map_err(|error| write_error(path, &error))?;
        owner.next.entry(key).insert_entry(digest);
    }
    let prepared = stage(&owner.receipt, &owner.next)?;
    // A failed publish cannot roll back earlier renames. Revoke stale
    // permissions before the first change and grant new ones only on success.
    if !owner.previous.is_empty() {
        stage(&owner.receipt, &Receipts::new())?.publish()?;
    }
    Ok(prepared)
}

fn vendor_write<'a>(
    op: &'a Operation<'_, PendingWrite>,
    destinations: &BTreeSet<&Path>,
) -> Option<(&'a Path, &'a Path)> {
    let Operation::Write(write) = op else { return None };
    let WriteGuard::Require(OutputGuard::PathOnly(root)) = &write.target.guard else { return None };
    let path = write.target.path.as_path();
    (matches!(write.source, Source::Copy(_)) || destinations.contains(path)).then_some((root, path))
}

fn removal<'a>(op: &'a Operation<'_, PendingWrite>) -> Option<(&'a Path, &'a Path)> {
    let Operation::Remove { path, guard: OutputGuard::PathOnly(root) } = op else { return None };
    Some((root, path))
}

fn validate_path(root: &Path, dir: &Path, path: &Path) -> Result<(), file::Error> {
    if root != dir || path == root {
        return Err(changed(path));
    }
    filesystem::reject_output_symlinks(root, path)
}

fn changed(path: &Path) -> file::Error {
    write_error(
        path,
        &io::Error::new(ErrorKind::AlreadyExists, "vendor output changed since it was checked"),
    )
}

fn invalid() -> io::Error {
    io::Error::new(ErrorKind::InvalidData, "invalid vendor ownership state")
}

fn token(path: &Path) -> String {
    format!("{:x}", Sha256::digest(path.as_os_str().as_encoded_bytes()))
}

fn stamp(path: &Path, key: &str) -> io::Result<String> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_file() {
        return Err(invalid());
    }
    #[cfg(unix)]
    if meta.nlink() != 1 {
        return Err(invalid());
    }
    // Bind the receipt to the scoped path and to the staged file, not just
    // to bytes that another output or a user-created file might share.
    let mut digest = Sha256::new().chain_update(key);
    #[cfg(unix)]
    {
        digest.update(meta.dev().to_le_bytes());
        digest.update(meta.ino().to_le_bytes());
        digest.update(meta.mode().to_le_bytes());
    }
    #[cfg(not(unix))]
    digest.update([u8::from(meta.permissions().readonly())]);
    let birth = meta.created();
    #[cfg(not(unix))]
    if birth.is_err() {
        return Err(invalid());
    }
    if let Ok(birth) = birth {
        let since_epoch = birth.duration_since(std::time::UNIX_EPOCH).map_err(|_| invalid())?;
        digest.update(since_epoch.as_nanos().to_le_bytes());
    }
    io::copy(&mut fs::File::open(path)?, &mut digest)?;
    Ok(format!("{:x}", digest.finalize()))
}

fn resolve(path: &Path) -> io::Result<PathBuf> {
    resolved_output(path).map_err(|_| invalid())
}

pub(in crate::shell::commit) fn state_home() -> Option<PathBuf> {
    env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/state")))
        .or_else(|| env::var_os("LOCALAPPDATA").map(PathBuf::from))
        .filter(|path| path.is_absolute())
}

fn state_directory(root: &Path, home: &Path) -> io::Result<PathBuf> {
    let dir = home.join("sofi/vendor-v1");
    if sofi_core::paths::overlap(&resolve(&dir)?, root) || sofi::link_under(home, &dir)?.is_some() {
        return Err(invalid());
    }
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    builder.mode(0o700);
    builder.recursive(true).create(&dir)?;
    #[cfg(unix)]
    if fs::symlink_metadata(&dir)?.mode() & 0o077 != 0 {
        return Err(invalid());
    }
    fs::canonicalize(dir)
}

fn regular_or_missing(path: &Path) -> io::Result<FilePresence> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() => Ok(FilePresence::Regular),
        Ok(_) => Err(invalid()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(FilePresence::Missing),
        Err(error) => Err(error),
    }
}

fn read(path: &Path) -> io::Result<Receipts> {
    match regular_or_missing(path)? {
        FilePresence::Missing => return Ok(Receipts::new()),
        FilePresence::Regular => {}
    }
    #[cfg(unix)]
    let meta = fs::symlink_metadata(path)?;
    #[cfg(unix)]
    if meta.mode() & 0o077 != 0 || meta.nlink() != 1 {
        return Err(invalid());
    }
    let bytes = sofi::cli_files::read_text_bytes(path)?;
    let receipts: Receipts = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
    let valid =
        |value: &str| value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit());
    if receipts.iter().any(|(key, stamp)| !valid(key) || !valid(stamp))
        || serde_json::to_vec(&receipts)? != bytes
    {
        return Err(invalid());
    }
    Ok(receipts)
}

pub(in crate::shell::commit) struct PreparedReceipt {
    path: PathBuf,
    temp: tempfile::TempPath,
}

impl PreparedReceipt {
    pub(in crate::shell::commit) fn publish(self) -> Result<(), file::Error> {
        self.temp.persist(&self.path).map_err(|error| write_error(&self.path, &error.error))
    }
}

// Do not publish a receipt the bounded project reader cannot reopen.
fn check_size(size: usize) -> io::Result<()> {
    (size <= 64 * 1024 * 1024).then_some(()).ok_or_else(invalid)
}

fn stage(path: &Path, receipts: &Receipts) -> Result<PreparedReceipt, file::Error> {
    let store = || -> io::Result<PreparedReceipt> {
        let mut temp = tempfile::NamedTempFile::new_in(path.parent().ok_or_else(invalid)?)?;
        let bytes = serde_json::to_vec(receipts)?;
        check_size(bytes.len())?;
        temp.write_all(&bytes)?;
        Ok(PreparedReceipt { path: path.to_owned(), temp: temp.into_temp_path() })
    };
    store().map_err(|error| write_error(path, &error))
}

//! Stage the whole edit before publishing any file. Undo earlier writes on a failed rename.

use std::{
    fs,
    io::{self, ErrorKind, Write as _},
    path::{Path, PathBuf},
};

use sofi::cli_files::{OutputSnapshot, read_text_bytes};
use tempfile::NamedTempFile;

use crate::error::Error;

pub(crate) struct Input {
    pub(crate) path: PathBuf,
    pub(crate) text: Option<String>,
}

pub(crate) fn at(path: &Path) -> impl Fn(io::Error) -> Error + '_ {
    |source| Error::File { path: path.to_owned(), source }
}

impl Input {
    pub(crate) fn read(path: PathBuf) -> Result<Self, Error> {
        let text = match read_text_bytes(&path) {
            Ok(bytes) => Some(
                String::from_utf8(bytes)
                    .map_err(|error| at(&path)(io::Error::new(ErrorKind::InvalidData, error)))?,
            ),
            Err(error) if error.kind() == ErrorKind::NotFound => None,
            Err(error) => return Err(at(&path)(error)),
        };
        Ok(Self { path, text })
    }

    pub(crate) fn required(&self) -> Result<&str, Error> {
        self.text.as_deref().ok_or_else(|| at(&self.path)(ErrorKind::NotFound.into()))
    }

    pub(crate) fn edit(self, next: Option<String>) -> Edit {
        let replacement = next.filter(|text| Some(text) != self.text.as_ref());
        Edit { original: self, replacement }
    }

    fn snapshot(&self) -> OutputSnapshot {
        self.text
            .as_ref()
            .map(|text| OutputSnapshot::from(text.as_bytes()))
            .unwrap_or(OutputSnapshot::Missing)
    }
}

pub(crate) struct Edit {
    original: Input,
    replacement: Option<String>,
}

fn stage(path: &Path, text: &str) -> Result<NamedTempFile, Error> {
    let parent = path.parent().ok_or(Error::Invalid("expected a file path"))?;
    let mut pending = tempfile::Builder::new()
        .prefix(".sofi-")
        .make_in(parent, |temp| fs::File::create_new(temp))
        .map_err(at(path))?;
    match fs::symlink_metadata(path) {
        Ok(metadata) if !metadata.is_file() => return Err(Error::Conflict(path.to_owned())),
        Ok(metadata) => {
            pending.as_file().set_permissions(metadata.permissions()).map_err(at(path))?;
        }
        Err(error) if error.kind() == ErrorKind::NotFound => (),
        Err(error) => return Err(at(path)(error)),
    }
    pending.write_all(text.as_bytes()).map_err(at(path))?;
    pending.as_file().sync_all().map_err(at(path))?;
    Ok(pending)
}

pub(crate) fn publish(edits: &[Edit]) -> Result<(), Error> {
    let Some(first) = edits.first() else { return Ok(()) };
    let dir = first.original.path.parent().ok_or(Error::Invalid("expected a file path"))?;
    let _guard = tempfile::Builder::new()
        .prefix(".sofi-edit.lock")
        .rand_bytes(0)
        .make_in(dir, |path| fs::File::create_new(path))
        .map_err(|source| lock_error(&first.original.path, source))?;
    let pending = edits
        .iter()
        .enumerate()
        .filter_map(|(index, edit)| {
            let text = edit.replacement.as_ref()?;
            Some(stage(&edit.original.path, text).map(|file| (index, &edit.original, file)))
        })
        .collect::<Result<Vec<_>, _>>()?;
    for edit in edits {
        verify(&edit.original.path, edit.original.snapshot())?;
    }
    for (index, original, file) in pending {
        persist(&original.path, original.snapshot(), file)
            .map_err(|error| rollback(edits, index, error))?;
    }
    Ok(())
}

// Keep restoring other files even if one of them has since been edited by someone else.
fn rollback(edits: &[Edit], count: usize, mut failure: Error) -> Error {
    for edit in edits.iter().take(count).rev() {
        failure = match restore(edit) {
            Ok(()) => failure,
            Err(reason) => Error::Rollback { failure: Box::new(failure), reason: Box::new(reason) },
        };
    }
    failure
}

fn restore(edit: &Edit) -> Result<(), Error> {
    let Some(written) = &edit.replacement else { return Ok(()) };
    let original = &edit.original;
    let path = &original.path;
    let ours = OutputSnapshot::from(written.as_bytes());
    if let Some(text) = &original.text {
        return persist(path, ours, stage(path, text)?);
    }
    verify(path, ours)?;
    fs::remove_file(path).map_err(at(path))
}

fn lock_error(path: &Path, source: io::Error) -> Error {
    if source.kind() == ErrorKind::AlreadyExists {
        return Error::Conflict(path.to_owned());
    }
    at(path)(source)
}

fn verify(path: &Path, snapshot: OutputSnapshot) -> Result<(), Error> {
    snapshot.verify(path).map_err(|_| Error::Conflict(path.to_owned()))
}

fn persist(path: &Path, original: OutputSnapshot, file: NamedTempFile) -> Result<(), Error> {
    verify(path, original)?;
    let result = match original {
        OutputSnapshot::Present(_) => file.persist(path),
        OutputSnapshot::Missing => file.persist_noclobber(path),
    };
    result.map_err(|error| at(path)(error.error))?;
    Ok(())
}

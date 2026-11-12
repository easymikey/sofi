//! The shell: every write of the files sofi touches, and the read of the target
//! they replace. The pure core
//! gets text in and gives text out; see `plan.rs` for the effects this module
//! carries out.
#![expect(clippy::disallowed_methods, reason = "the imperative shell")]
use std::{
    collections::BTreeSet,
    io::ErrorKind,
    path::{Path, PathBuf},
};

use crate::{
    Effect,
    Error,
    plan::{OnDisk, Placed},
};

/// What `root` holds at the files and module directories of `placed`: the
/// text of each file a placement writes that exists, and of every `.rs` file
/// in a module directory (empty for a file that is not text).
pub(crate) fn read_target(root: &Path, placed: &[Placed]) -> Result<OnDisk, Error> {
    let listed = placed
        .iter()
        .filter_map(|placed| placed.dir(root))
        .map(|dir| list_rs(&dir))
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .flatten()
        .map(|path| {
            let text = std::fs::read_to_string(&path).unwrap_or_default();
            (path, text)
        });
    let planned = placed
        .iter()
        .flat_map(|placed| placed.paths(root))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .map(|path| read_existing(&path).map(|text| text.map(|text| (path, text))))
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .flatten();
    Ok(listed.chain(planned).collect())
}

/// The `.rs` files directly in `dir`; none when it does not exist.
fn list_rs(dir: &Path) -> Result<Vec<PathBuf>, Error> {
    match std::fs::read_dir(dir) {
        Ok(entries) => entries
            .map(|entry| entry.map(|entry| entry.path()))
            .collect::<Result<Vec<_>, _>>(),
        Err(source) if source.kind() == ErrorKind::NotFound => Ok(Vec::new()),
        Err(source) => Err(source),
    }
    .map(|paths| {
        paths
            .into_iter()
            .filter(|path| path.extension().is_some_and(|ext| ext == "rs"))
            .collect()
    })
    .map_err(|source| Error::Read {
        path: dir.to_path_buf(),
        source,
    })
}

/// Does what `effects` say: writes the files, creating directories, and
/// removes the stale ones.
pub(crate) fn apply(effects: &[Effect]) -> Result<(), Error> {
    effects.iter().try_for_each(|effect| match effect {
        Effect::Write { path, new, .. } => write_file(path, new),
        Effect::Remove { path, .. } => {
            std::fs::remove_file(path).map_err(|source| Error::Write {
                path: path.clone(),
                source,
            })
        }
        Effect::Input { .. }
        | Effect::Keep { .. }
        | Effect::Warn { .. }
        | Effect::Features { .. } => Ok(()),
    })
}

/// Creates the directory of `path` and writes `text` to it.
fn write_file(path: &Path, text: &str) -> Result<(), Error> {
    path.parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::write(path, text))
        .map_err(|source| Error::Write {
            path: path.to_path_buf(),
            source,
        })
}

/// The text of `path`, or `None` when it does not exist.
fn read_existing(path: &Path) -> Result<Option<String>, Error> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(source) if source.kind() == ErrorKind::NotFound => Ok(None),
        Err(source) => Err(Error::Read {
            path: path.to_path_buf(),
            source,
        }),
    }
}

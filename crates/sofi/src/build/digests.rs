//! A disposable `OUT_DIR` index. The fingerprint uses only paths and content digests,
//! never filesystem timestamps. Unknown metadata means read the file, not cache it.
#[cfg(unix)]
use std::os::unix::fs::MetadataExt as _;
use std::{collections::BTreeMap, io, path::Path};

use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use crate::{
    build::{digest, safe_destination, write_changed},
    files::bounded::{self, File, Metadata},
};

#[derive(Serialize, Deserialize, PartialEq, Eq)]
struct Stamp {
    device: u64,
    inode: u64,
    size: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}

#[cfg(unix)]
fn stamp(metadata: &Metadata) -> Option<Stamp> {
    // Coarse timestamps cannot distinguish a same-size in-place rewrite.
    (metadata.is_file()
        && metadata.ino() != 0
        && metadata.ctime_nsec() % 1_000_000 != 0
        && metadata.mtime_nsec() != 0)
        .then(|| Stamp {
            device: metadata.dev(),
            inode: metadata.ino(),
            size: metadata.len(),
            modified: (metadata.mtime(), metadata.mtime_nsec()),
            changed: (metadata.ctime(), metadata.ctime_nsec()),
        })
}

#[cfg(not(unix))]
fn stamp(_: &Metadata) -> Option<Stamp> {
    None
}

#[derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
enum SaveMode {
    #[default]
    IfChanged,
    Replace,
}

#[derive(Default)]
pub(in crate::build) struct Index {
    previous: BTreeMap<String, (Stamp, String)>,
    current: BTreeMap<String, (Stamp, String)>,
    certified_at: Option<u128>,
    save_mode: SaveMode,
}

const NAME: &str = "sofi-local-digests-v1.json";

impl Index {
    pub(in crate::build) fn load(out: &Path) -> io::Result<Self> {
        let path = safe_destination(out, Path::new(NAME))?;
        Ok(bounded::open(path).map(read_index).unwrap_or_default())
    }

    pub(in crate::build) fn save(&self, out: &Path) -> io::Result<()> {
        let path = safe_destination(out, Path::new(NAME))?;
        save_index(&path, self)
    }

    pub(in crate::build) fn hash(
        &mut self,
        path: &Path,
        open: impl FnOnce(&Path) -> io::Result<File>,
    ) -> io::Result<String> {
        let key = digest(path.as_os_str().as_encoded_bytes());
        let before = stamp(&bounded::metadata(path)?);
        let matching = self.previous.remove(&key).filter(|(old, _)| Some(old) == before.as_ref());
        let reusable = matching.as_ref().is_some_and(|(s, _)| settled(s, self.certified_at));
        self.save_mode = match (matching.is_some(), reusable) {
            (true, false) => SaveMode::Replace,
            _ => self.save_mode,
        };
        let (after, hash) = match matching {
            Some((s, h)) if reusable => (Some(s), h),
            _ => read_verified(path, before.as_ref(), open)?,
        };
        record(&mut self.current, key, after, &hash);
        Ok(hash)
    }
}

fn record(
    current: &mut BTreeMap<String, (Stamp, String)>,
    key: String,
    after: Option<Stamp>,
    hash: &str,
) {
    if let Some(stamp) = after {
        current.entry(key).or_insert_with(|| (stamp, hash.to_owned()));
    }
}

fn save_index(path: &Path, index: &Index) -> io::Result<()> {
    let bytes = serde_json::to_vec(&index.current)?;
    match index.save_mode {
        SaveMode::IfChanged => write_changed(path, &bytes),
        // Identical bytes still need a new certification time after a racy rehash.
        SaveMode::Replace => bounded::replace(path, &bytes),
    }
}

fn read_index(file: File) -> Index {
    let certified_at = bounded::modified_nanos(&file);
    Index {
        previous: bounded::read_file_bytes(file)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default(),
        certified_at,
        ..Index::default()
    }
}

// A change too close to the index write may occupy the same filesystem tick. Rehash it.
fn settled(stamp: &Stamp, certified_at: Option<u128>) -> bool {
    let changed_ns = i128::from(stamp.changed.0) * 1_000_000_000 + i128::from(stamp.changed.1);
    certified_at.and_then(|t| i128::try_from(t).ok()).is_some_and(|t| t - changed_ns >= 1_000_000)
}

fn read_verified(
    path: &Path,
    before: Option<&Stamp>,
    open: impl FnOnce(&Path) -> io::Result<File>,
) -> io::Result<(Option<Stamp>, String)> {
    // These inputs include both source files and arbitrary binary assets.
    let mut hash = Sha256::new();
    io::copy(&mut open(path)?, &mut hash)?;
    let hash = data_encoding::HEXLOWER.encode(&hash.finalize());
    let after = stamp(&bounded::metadata(path)?).filter(|s| Some(s) == before);
    Ok((after, hash))
}

#[cfg(test)]
mod tests;

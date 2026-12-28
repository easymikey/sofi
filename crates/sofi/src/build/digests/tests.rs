#[cfg(unix)]
use std::os::unix::fs::MetadataExt as _;
use std::{
    io,
    path::{Path, PathBuf},
    time::{Duration, UNIX_EPOCH},
};

use sofi_test_common::fixture;

use crate::{
    build::digests::{Index, NAME, stamp},
    files::bounded::{self, Metadata},
};

#[cfg(unix)]
fn ctime_of(path: &Path) -> io::Result<(i64, i64)> {
    let meta = bounded::metadata(path)?;
    Ok((meta.ctime(), meta.ctime_nsec()))
}

#[cfg(unix)]
fn ctime_advanced(path: &Path, modified: Duration, prior: (i64, i64)) -> io::Result<bool> {
    if ctime_of(path)? != prior {
        return Ok(true);
    }
    std::thread::yield_now();
    fixture::set_modified(path, modified)?;
    Ok(false)
}

#[cfg(unix)]
fn wait_for_ctime_change(path: &Path, modified: Duration, previous: &Metadata) -> io::Result<()> {
    let prior = (previous.ctime(), previous.ctime_nsec());
    let mut remaining = 1_000_000_u32;
    while remaining > 0 && !ctime_advanced(path, modified, prior)? {
        remaining -= 1;
    }
    Ok(())
}

#[cfg(not(unix))]
fn wait_for_ctime_change(_: &Path, _: Duration, _: &Metadata) -> io::Result<()> {
    Ok(())
}

fn measure(out: &Path, files: &[PathBuf]) -> io::Result<(Vec<String>, usize)> {
    let mut index = Index::load(out)?;
    let mut reads = 0;
    let mut counted = |p: &Path| {
        reads += 1;
        bounded::open(p)
    };
    let hashes =
        files.iter().map(|file| index.hash(file, &mut counted)).collect::<io::Result<_>>()?;
    index.save(out)?;
    Ok((hashes, reads))
}

#[test]
fn cache_and_content_fallback_agree_after_restored_mtime_and_replacement() {
    let tmp = tempfile::tempdir().unwrap();
    let files = [tmp.path().join("file")];
    let path = &files[0];
    fixture::write(path, b"aaaaaaaa").unwrap();

    let metadata = bounded::metadata(path).unwrap();
    let (cold, reads) = measure(tmp.path(), &files).unwrap();
    assert_eq!(reads, 1);
    let original = metadata.modified().unwrap().duration_since(UNIX_EPOCH).unwrap();
    let certified = original + Duration::from_secs(1);
    fixture::set_modified(&tmp.path().join(NAME), certified).unwrap();
    let (warm, warm_reads) = measure(tmp.path(), &files).unwrap();
    assert_eq!(warm, cold);
    assert_eq!(warm_reads, usize::from(stamp(&metadata).is_none()));
    fixture::write(path, b"bbbbbbbb").unwrap();
    fixture::set_modified(path, original).unwrap();
    if stamp(&metadata).is_some() {
        wait_for_ctime_change(path, original, &metadata).unwrap();
    }
    let (changed, changed_reads) = measure(tmp.path(), &files).unwrap();
    assert_eq!(changed_reads, 1);
    assert_ne!(changed, cold);
    bounded::remove_file(path).unwrap();
    fixture::write(path, b"cccccccc").unwrap();
    fixture::set_modified(path, original).unwrap();
    let (replaced, _) = measure(tmp.path(), &files).unwrap();
    assert_ne!(changed, replaced);
    fixture::write(tmp.path().join(NAME), "truncated").unwrap();
    assert_eq!(measure(tmp.path(), &files).unwrap(), (replaced, 1));
}

#[cfg(unix)]
#[test]
fn racy_index_rehashes_once_then_reuses_without_rewriting() {
    let tmp = tempfile::tempdir().unwrap();
    let files = [tmp.path().join("file")];
    fixture::write(&files[0], b"unchanged").unwrap();
    let Some(source) = stamp(&bounded::metadata(&files[0]).unwrap()) else {
        // Coarse timestamps intentionally never produce hits.
        assert_eq!(measure(tmp.path(), &files).unwrap().1, 1);
        assert_eq!(measure(tmp.path(), &files).unwrap().1, 1);
        return;
    };
    let (cold, _) = measure(tmp.path(), &files).unwrap();
    let index = tmp.path().join(NAME);
    let changed =
        Duration::new(source.changed.0.try_into().unwrap(), source.changed.1.try_into().unwrap());
    // A certification earlier than the change forces the racy rehash.
    let stale = changed.saturating_sub(Duration::from_secs(1));
    fixture::set_modified(&index, stale).unwrap();
    assert_eq!(measure(tmp.path(), &files).unwrap(), (cold.clone(), 1));
    assert_ne!(bounded::metadata(&index).unwrap().modified().unwrap(), UNIX_EPOCH + stale);
    // Model a settled certification without waiting for a filesystem tick.
    let certified = changed + Duration::from_secs(1);
    fixture::set_modified(&index, certified).unwrap();
    assert_eq!(measure(tmp.path(), &files).unwrap(), (cold, 0));
    assert_eq!(bounded::metadata(index).unwrap().modified().unwrap(), UNIX_EPOCH + certified);
}

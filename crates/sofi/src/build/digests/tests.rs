use super::*;

fn measure(out: &Path, files: &[std::path::PathBuf]) -> io::Result<(Vec<String>, usize)> {
    let mut index = Index::load(out)?;
    let mut reads = 0;
    let mut counted = |p: &Path| {
        reads += 1;
        fs::open(p)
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
    sofi_io::fixtures::write(path, b"aaaaaaaa").unwrap();

    let metadata = fs::metadata(path).unwrap();
    let (cold, reads) = measure(tmp.path(), &files).unwrap();
    assert_eq!(reads, 1);
    let original = metadata.modified().unwrap().duration_since(std::time::UNIX_EPOCH).unwrap();
    let certified = original + std::time::Duration::from_secs(1);
    sofi_io::fixtures::set_modified(&tmp.path().join(NAME), certified).unwrap();
    let (warm, warm_reads) = measure(tmp.path(), &files).unwrap();
    assert_eq!(warm, cold);
    assert_eq!(warm_reads, usize::from(stamp(&metadata).is_none()));
    sofi_io::fixtures::write(path, b"bbbbbbbb").unwrap();
    sofi_io::fixtures::set_modified(path, original).unwrap();
    let (changed, changed_reads) = measure(tmp.path(), &files).unwrap();
    assert_eq!(changed_reads, 1);
    assert_ne!(changed, cold);
    fs::remove_file(path).unwrap();
    sofi_io::fixtures::write(path, b"cccccccc").unwrap();
    sofi_io::fixtures::set_modified(path, original).unwrap();
    let (replaced, _) = measure(tmp.path(), &files).unwrap();
    assert_ne!(changed, replaced);
    sofi_io::fixtures::write(tmp.path().join(NAME), "truncated").unwrap();
    assert_eq!(measure(tmp.path(), &files).unwrap(), (replaced, 1));
}

#[cfg(unix)]
#[test]
fn racy_index_rehashes_once_then_reuses_without_rewriting() {
    use std::time::{Duration, UNIX_EPOCH};

    let tmp = tempfile::tempdir().unwrap();
    let files = [tmp.path().join("file")];
    sofi_io::fixtures::write(&files[0], b"unchanged").unwrap();
    let Some(source) = stamp(&fs::metadata(&files[0]).unwrap()) else {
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
    sofi_io::fixtures::set_modified(&index, stale).unwrap();
    assert_eq!(measure(tmp.path(), &files).unwrap(), (cold.clone(), 1));
    assert_ne!(fs::metadata(&index).unwrap().modified().unwrap(), UNIX_EPOCH + stale);
    // Model a settled certification without waiting for a filesystem tick.
    let certified = changed + Duration::from_secs(1);
    sofi_io::fixtures::set_modified(&index, certified).unwrap();
    assert_eq!(measure(tmp.path(), &files).unwrap(), (cold, 0));
    assert_eq!(fs::metadata(index).unwrap().modified().unwrap(), UNIX_EPOCH + certified);
}

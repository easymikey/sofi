use super::*;

fn measure(out: &Path, files: &[std::path::PathBuf]) -> io::Result<(Vec<String>, usize)> {
    let mut index = Index::load(out)?;
    let mut reads = 0;
    let mut counted = |p: &Path| {
        reads += 1;
        fs::read(p)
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
    fs::write(path, b"aaaaaaaa").unwrap();
    std::thread::sleep(std::time::Duration::from_millis(5));
    let metadata = fs::metadata(path).unwrap();
    let (cold, reads) = measure(tmp.path(), &files).unwrap();
    assert_eq!(reads, 1);
    let (warm, warm_reads) = measure(tmp.path(), &files).unwrap();
    assert_eq!(warm, cold);
    assert_eq!(warm_reads, usize::from(stamp(&metadata).is_none()));
    fs::write(path, b"bbbbbbbb").unwrap();
    fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(metadata.modified().unwrap())
        .unwrap();
    let (changed, changed_reads) = measure(tmp.path(), &files).unwrap();
    assert_eq!(changed_reads, 1);
    assert_ne!(changed, cold);
    fs::remove_file(path).unwrap();
    fs::write(path, b"cccccccc").unwrap();
    fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(metadata.modified().unwrap())
        .unwrap();
    let (replaced, _) = measure(tmp.path(), &files).unwrap();
    assert_ne!(changed, replaced);
    fs::write(tmp.path().join(NAME), "truncated").unwrap();
    assert_eq!(measure(tmp.path(), &files).unwrap(), (replaced, 1));
}

#[cfg(unix)]
#[test]
fn racy_index_rehashes_once_then_reuses_without_rewriting() {
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    let tmp = tempfile::tempdir().unwrap();
    let files = [tmp.path().join("file")];
    fs::write(&files[0], b"unchanged").unwrap();
    let Some(source) = stamp(&fs::metadata(&files[0]).unwrap()) else {
        // Coarse timestamps intentionally never produce hits.
        assert_eq!(measure(tmp.path(), &files).unwrap().1, 1);
        assert_eq!(measure(tmp.path(), &files).unwrap().1, 1);
        return;
    };
    let (cold, _) = measure(tmp.path(), &files).unwrap();
    let index = tmp.path().join(NAME);
    let changed = UNIX_EPOCH
        + Duration::new(source.changed.0.try_into().unwrap(), source.changed.1.try_into().unwrap());
    fs::File::open(&index).unwrap().set_modified(changed).unwrap();
    // Force the original race, but let the next certification fall outside its window.
    if let Ok(wait) = (changed + Duration::from_millis(5)).duration_since(SystemTime::now()) {
        std::thread::sleep(wait);
    }
    assert_eq!(measure(tmp.path(), &files).unwrap(), (cold.clone(), 1));
    let certified = fs::metadata(&index).unwrap().modified().unwrap();
    assert_eq!(measure(tmp.path(), &files).unwrap(), (cold, 0));
    assert_eq!(fs::metadata(index).unwrap().modified().unwrap(), certified);
}

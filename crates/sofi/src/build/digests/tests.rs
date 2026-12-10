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

//! Verify a tarball before staging its regular files in the package cache.

use std::{
    io::{self, ErrorKind, Read},
    path::{Component, Path, PathBuf},
};

use sha2::{Digest as _, Sha256, Sha384, Sha512};
use sofi::{Cache, PackageDir};
use sofi_core::{
    fetch::{self, RegistryError},
    file::Cause,
    integrity::{Algorithm, Integrity},
};

use crate::shell::{download_error, filesystem::chmod};

/// The most a tarball may unpack to, so a small gzip bomb cannot fill the disk.
const MAX_UNPACKED_BYTES: u64 = 2 * 1024 * 1024 * 1024;

/// The most entries a tarball may have, so a small gzip of empty files cannot fill the inodes.
const MAX_ENTRIES: usize = 100_000;

/// Derive the cache key and verify the download from the same pin. A complete
/// cache hit needs neither the registry lookup nor the download.
pub(in crate::shell) fn store(
    cache: &Cache,
    package: &fetch::Package,
    download: impl FnOnce() -> Result<Vec<u8>, fetch::Error>,
) -> Result<(PackageDir, fetch::FetchStatus), fetch::Error> {
    let integrity = &package.integrity;
    let dir = cache.package(integrity);
    if dir.exists() {
        return Ok((dir, fetch::FetchStatus::Cached));
    }
    let bytes = download()?;
    matches_integrity(&bytes, integrity)
        .then_some(())
        .ok_or_else(|| download_error(package, RegistryError::Mismatch))?;
    dir.store(|destination| unpack(&bytes, destination, MAX_UNPACKED_BYTES, MAX_ENTRIES))
        .map_err(|error| unpack_error(package, dir.path(), &error))?;
    Ok((dir, fetch::FetchStatus::Downloaded))
}

/// `package` did not unpack into `path` of the cache: the world said `kind`;
/// a stream that is not gzip or tar, or ends early, is the archive's fault,
/// anything else the cache's.
fn unpack_error(package: &fetch::Package, path: &Path, error: &io::Error) -> fetch::Error {
    let (kind, cause) = (error.kind(), Cause::from(error));
    let unreadable =
        matches!(kind, ErrorKind::InvalidInput | ErrorKind::InvalidData | ErrorKind::UnexpectedEof);
    if unreadable {
        download_error(package, RegistryError::Archive { name: package.id.name.clone(), cause })
    } else {
        fetch::Error::Store { path: path.to_path_buf(), cause }
    }
}

/// Whether `bytes` has the digest of `integrity`, hashed with its algorithm.
fn matches_integrity(bytes: &[u8], integrity: &Integrity) -> bool {
    let matches = |digest: &[u8]| digest == integrity.digest();
    match integrity.algorithm() {
        Algorithm::Sha256 => matches(&Sha256::digest(bytes)),
        Algorithm::Sha384 => matches(&Sha384::digest(bytes)),
        Algorithm::Sha512 => matches(&Sha512::digest(bytes)),
    }
}

/// Extracts regular files below `destination`, stripping their leading `package/`.
/// Limits the decompressed byte count and the number of entries independently.
fn unpack(bytes: &[u8], destination: &Path, max_bytes: u64, max_entries: usize) -> io::Result<()> {
    std::fs::create_dir_all(destination)?;
    tar::Archive::new(flate2::read::GzDecoder::new(bytes).take(max_bytes))
        .entries()?
        .enumerate()
        .try_for_each(|(index, entry)| {
            extract(
                (index < max_entries).then_some(entry).ok_or(ErrorKind::InvalidData)??,
                destination,
            )
        })
}

/// Writes `entry` under `destination` when it is a regular file with a safe path, as
/// 0o755 when the entry has an execute bit and 0o644 otherwise, as npm does.
// `mut` because tar's `unpack` takes `&mut self`.
fn extract(mut entry: tar::Entry<'_, impl Read>, destination: &Path) -> io::Result<()> {
    let path: PathBuf = entry.path()?.components().skip(1).collect();
    let safe = !path.as_os_str().is_empty()
        && path.components().all(|part| matches!(part, Component::Normal(_)));
    let target = destination.join(&path);
    if safe && entry.header().entry_type().is_file() {
        let mode = match entry.header().mode()? & 0o111 {
            0 => 0o644,
            _ => 0o755,
        };
        target
            .parent()
            .map(std::fs::create_dir_all)
            .unwrap_or(Ok(()))
            .and_then(|()| entry.unpack(&target).map(drop))
            .and_then(|()| chmod(&target, mode))
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt as _;
    use std::{
        io::{self, ErrorKind},
        path::Path,
    };

    use data_encoding::BASE64;
    use rstest::rstest;
    use sha2::{Digest as _, Sha512};
    use sofi::Cache;
    use sofi_core::{
        exchange::{InCache, PackumentMap},
        fetch::{self, RegistryError},
    };

    use crate::shell::archive::{MAX_ENTRIES, MAX_UNPACKED_BYTES, store, unpack, unpack_error};
    use crate::shell::{
        TINY_INTEGRITY, chain,
        http::HttpPool,
        registry::{self, in_cache},
        tiny,
    };

    /// A package tarball whose `integrity` is the sha512 of its bytes.
    const TINY: &[u8] = include_bytes!("../../tests/fixtures/tiny-1.0.0.tgz");

    #[rstest]
    #[case::sha256("sha256-BfbZfpKrqG/kKfU6oJJTtbOYP0vpd3bsWTUzFS+ZZMc=")]
    #[case::sha384("sha384-92TKRVyyrereR3vlo7F6rZ4iv9koNL1gcTLx4mGvICZKGDfJBPh5iG7WaVV1/dy2")]
    #[case::sha512(TINY_INTEGRITY)]
    #[case::among_other_algorithms(&format!("sha1-eA== {TINY_INTEGRITY}"))]
    fn only_a_matching_tarball_is_published_under_its_digest(#[case] sri: &str) {
        let tmp = tempfile::tempdir().unwrap();
        let cache = Cache::new(tmp.path());
        let package = fetch::Package { integrity: sri.parse().unwrap(), ..tiny("") };
        let expected = cache.package(&package.integrity);
        // A different but still unpackable archive must never reach staging.
        let mismatch = store(&cache, &package, || Ok([TINY, b"extra"].concat()));
        assert!(matches!(
            mismatch,
            Err(fetch::Error::Download { source: RegistryError::Mismatch, .. })
        ));
        assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 0);

        let (tiny, status) = store(&cache, &package, || Ok(TINY.to_vec())).unwrap();
        assert_eq!(status, fetch::FetchStatus::Downloaded);
        assert_eq!(tiny.path(), expected.path());
        let (_, hit) = store(&cache, &package, || panic!("cache hit downloaded again")).unwrap();
        assert_eq!(hit, fetch::FetchStatus::Cached);
        let dir = tiny.path();
        assert_eq!(
            std::fs::read_to_string(dir.join("index.d.ts")).unwrap(),
            "export type Tiny = \"a\" | \"b\";\n"
        );
        assert!(dir.join("package.json").is_file());
        // Nothing but the package is left in its parent.
        assert_eq!(std::fs::read_dir(dir.parent().unwrap()).unwrap().count(), 1);
    }

    /// A tar entry: its path as written, its symlink target, its contents.
    type TarEntryFixture<'a> = (&'a str, Option<&'a Path>, &'a [u8]);

    type TarballBuilder = tar::Builder<flate2::write::GzEncoder<Vec<u8>>>;

    /// `header` for `path` as written, which `tar::Header::set_path` would
    /// refuse for a `..`: a symlink to `link` when given, else a file of `data`.
    // `mut` because tar's setters take `&mut self`.
    fn raw_header(
        mut header: tar::Header,
        (path, link, data): TarEntryFixture<'_>,
    ) -> io::Result<tar::Header> {
        header.as_old_mut().name.iter_mut().zip(path.bytes()).for_each(|(slot, byte)| *slot = byte);
        header.set_size(u64::try_from(data.len()).map_err(io::Error::other)?);
        header.set_mode(0o644);
        header.set_entry_type(
            link.map(|_| tar::EntryType::Symlink).unwrap_or(tar::EntryType::Regular),
        );
        link.map(|target| header.set_link_name(target)).unwrap_or(Ok(()))?;
        header.set_cksum();
        Ok(header)
    }

    /// `builder` with the entry `raw` appended.
    // `mut` because tar's `append` takes `&mut self`.
    fn append_entry(
        builder: TarballBuilder,
        raw: TarEntryFixture<'_>,
    ) -> io::Result<TarballBuilder> {
        let header = raw_header(tar::Header::new_gnu(), raw)?;
        append_header(builder, &header, raw.2)
    }

    /// `builder` with the entry of `header` and `data` appended.
    // `mut` because tar's `append` takes `&mut self`.
    fn append_header(
        mut builder: TarballBuilder,
        header: &tar::Header,
        data: &[u8],
    ) -> io::Result<TarballBuilder> {
        builder.append(header, data).map(|()| builder)
    }

    /// `header` with the permission bits `mode`.
    // `mut` because tar's setters take `&mut self`.
    fn with_mode(mut header: tar::Header, mode: u32) -> tar::Header {
        header.set_mode(mode);
        header.set_cksum();
        header
    }

    /// A `.tgz` of `entries`.
    fn tarball(entries: &[TarEntryFixture<'_>]) -> io::Result<Vec<u8>> {
        let gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        entries
            .iter()
            .try_fold(tar::Builder::new(gzip), |builder, &raw| append_entry(builder, raw))?
            .into_inner()?
            .finish()
    }

    #[test]
    fn no_tarball_entry_lands_outside_the_package() {
        // given a tarball that climbs out with `..` and through a symlink
        let tmp = tempfile::tempdir().unwrap();
        let outside = tmp.path().join("outside");
        std::fs::create_dir(&outside).unwrap();
        let into = tmp.path().join("npm").join("evil@1.0.0");
        let bytes = tarball(&[
            ("package/../../x.js", None, b"evil"),
            ("package/link", Some(&outside), b""),
            ("package/link/passwd", None, b"evil"),
            ("package/ok.js", None, b"fine"),
        ])
        .unwrap();

        // when it is unpacked
        unpack(&bytes, &into, MAX_UNPACKED_BYTES, MAX_ENTRIES).unwrap();

        // then only the plain file lands, and only inside the package
        assert!(!tmp.path().join("x.js").exists());
        assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0);
        assert!(!std::fs::symlink_metadata(into.join("link")).unwrap().file_type().is_symlink());
        assert_eq!(std::fs::read_to_string(into.join("ok.js")).unwrap(), "fine");
    }

    #[test]
    fn a_tarball_that_unpacks_past_the_limit_fails() {
        // given a small gzip of a file larger than the limit
        let tmp = tempfile::tempdir().unwrap();
        let bytes = tarball(&[("package/big.js", None, &[b'x'; 4096])]).unwrap();

        // when it is unpacked with a limit below that size
        let result = unpack(&bytes, &tmp.path().join("big@1.0.0"), 1024, MAX_ENTRIES);

        // then it fails
        assert!(result.is_err());
    }

    #[test]
    fn a_tarball_of_more_entries_than_the_cap_fails_as_an_unreadable_archive() {
        let tmp = tempfile::tempdir().unwrap();
        let package = tiny("");
        let bytes = tarball(&[
            ("package/a.js", None, b"a"),
            ("package/b.js", None, b"b"),
            ("package/c.js", None, b"c"),
        ])
        .unwrap();

        let error =
            unpack(&bytes, &tmp.path().join("many@1.0.0"), MAX_UNPACKED_BYTES, 2).unwrap_err();

        assert!(matches!(
            unpack_error(&package, tmp.path(), &error),
            fetch::Error::Download { source: RegistryError::Archive { .. }, .. }
        ));
    }

    #[test]
    fn a_tarball_at_the_cap_unpacks() {
        let tmp = tempfile::tempdir().unwrap();
        let bytes = tarball(&[("package/a.js", None, b"a"), ("package/b.js", None, b"b")]).unwrap();

        unpack(&bytes, &tmp.path().join("two@1.0.0"), MAX_UNPACKED_BYTES, 2).unwrap();

        assert!(tmp.path().join("two@1.0.0/b.js").is_file());
    }

    #[cfg(unix)]
    #[rstest]
    #[case::everyone(0o777, 0o755)]
    #[case::nothing(0o000, 0o644)]
    #[case::private(0o600, 0o644)]
    #[case::group_writable(0o664, 0o644)]
    #[case::owner_executes(0o100, 0o755)]
    #[case::setuid(0o4755, 0o755)]
    fn an_unpacked_file_is_0o644_or_0o755_when_the_entry_executes(
        #[case] entry: u32,
        #[case] kept: u32,
    ) {
        let tmp = tempfile::tempdir().unwrap();
        let header = raw_header(tar::Header::new_gnu(), ("package/a.js", None, b"x")).unwrap();
        let gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        let bytes = append_header(tar::Builder::new(gzip), &with_mode(header, entry), b"x")
            .unwrap()
            .into_inner()
            .unwrap()
            .finish()
            .unwrap();
        let into = tmp.path().join("modes@1.0.0");

        unpack(&bytes, &into, MAX_UNPACKED_BYTES, MAX_ENTRIES).unwrap();

        let mode = std::fs::metadata(into.join("a.js")).unwrap().permissions().mode();
        assert_eq!(mode & 0o7777, kept);
    }

    #[rstest]
    #[case::not_gzip(
        ErrorKind::InvalidInput,
        &["cannot download tiny@1.0.0", "the tarball of tiny is not a readable archive"],
    )]
    #[case::bad_data(
        ErrorKind::InvalidData,
        &["cannot download tiny@1.0.0", "the tarball of tiny is not a readable archive"],
    )]
    #[case::cut_short(
        ErrorKind::UnexpectedEof,
        &["cannot download tiny@1.0.0", "the tarball of tiny is not a readable archive"],
    )]
    #[case::read_only(
        ErrorKind::PermissionDenied,
        &["cannot write /cache/tiny", "permission denied"],
    )]
    #[case::disk_full(ErrorKind::StorageFull, &["cannot write /cache/tiny", "no storage space"])]
    fn an_unpack_failure_names_the_archive_or_the_cache_path(
        #[case] kind: ErrorKind,
        #[case] messages: &[&str],
    ) {
        let error = unpack_error(&tiny(""), Path::new("/cache/tiny"), &io::Error::from(kind));
        assert_eq!(chain(&error)[..2], *messages);
    }

    #[test]
    fn fetch_rejects_a_verified_tarball_without_a_manifest() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = Cache::new(tmp.path());
        let bytes = tarball(&[("package/index.js", None, b"export {}")]).unwrap();
        let sri = format!("sha512-{}", BASE64.encode(&Sha512::digest(&bytes)));
        let integrity = sri.parse().unwrap();
        let registry = sofi_test_common::serve_registry(move |base, path, _| match path {
            "/tiny" => (
                "200 OK",
                serde_json::json!({"versions": {"1.0.0": {"dist": {
                    "tarball": format!("{base}/tiny.tgz"), "integrity": sri
                }}}})
                .to_string()
                .into_bytes(),
            ),
            "/tiny.tgz" => ("200 OK", bytes.clone()),
            _ => ("404 Not Found", Vec::new()),
        })
        .unwrap();
        let package = fetch::Package { integrity, ..tiny(&format!("registry={registry}")) };
        let result =
            registry::fetch(&HttpPool::new(), Some(&cache), &package, &PackumentMap::new());
        assert!(
            matches!(
                result,
                Err(fetch::Error::Download { source: RegistryError::Archive { .. }, .. })
            ),
            "{result:?}"
        );
        assert_eq!(in_cache(Some(&cache), &package.integrity), InCache::Absent);
        let dir = cache.package(&package.integrity);
        assert_eq!(std::fs::read_dir(dir.path().parent().unwrap()).unwrap().count(), 0);
    }

    #[test]
    fn bytes_that_are_not_gzip_are_an_unreadable_archive() {
        // given a cache and bytes that are no gzip
        let tmp = tempfile::tempdir().unwrap();
        let package = tiny("");
        let dir = Cache::new(tmp.path()).package(&package.integrity);

        // when they are unpacked into it
        let unpacks = |into: &Path| unpack(b"not a tarball", into, MAX_UNPACKED_BYTES, MAX_ENTRIES);
        let error = dir.store(unpacks).unwrap_err();

        // then the failure is the archive's, not the cache's
        assert!(matches!(
            unpack_error(&package, dir.path(), &error),
            fetch::Error::Download { source: RegistryError::Archive { .. }, .. }
        ));
    }
}

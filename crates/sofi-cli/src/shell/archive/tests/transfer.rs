use std::io::{self, ErrorKind, Read};

use rstest::rstest;
use sofi::Cache;
use sofi_core::{
    diagnostics::Diagnostic as _,
    fetch::{self, RegistryError},
};

use crate::shell::{
    archive::{store, tests::TINY},
    tiny,
};

struct Reset;

impl Read for Reset {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        Err(io::Error::new(ErrorKind::ConnectionReset, "connection reset"))
    }
}

#[rstest]
#[case::reset(b"partial".as_slice().chain(Reset))]
#[case::oversized(ureq::Body::builder().data(TINY).into_with_config().limit(1).reader())]
fn interrupted_tarballs_report_a_download_failure(#[case] body: impl Read) {
    let tmp = tempfile::tempdir().unwrap();
    let cache = Cache::new(tmp.path());
    let package = tiny("");

    let error = store(&cache, &package, || Ok(body)).unwrap_err();

    assert_eq!(error.code(), Some("SOFI0310"));
    assert!(matches!(error, fetch::Error::Download { source: RegistryError::NoAnswer { .. }, .. }));
    assert!(!cache.package(&package.integrity).exists());
}

#[test]
fn a_blocked_cache_directory_reports_a_store_failure() {
    let file = tempfile::NamedTempFile::new().unwrap();
    let cache = Cache::new(file.path());
    let package = tiny("");

    let error = store(&cache, &package, || Ok(TINY)).unwrap_err();

    assert_eq!(error.code(), Some("SOFI0321"));
    assert!(matches!(error, fetch::Error::Store { path, .. }
        if path == cache.package(&package.integrity).path()));
}

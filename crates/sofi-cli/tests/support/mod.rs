//! Test support shared by the integration tests of the `sofi` binary.

#![cfg(test)]

use base64::{Engine, engine::general_purpose::STANDARD};
use sha2::{Digest, Sha512};
use std::path::Path;

/// The integrity `sofi` records for the registry fixture tarball at `tarball`
/// (relative to `tests/fixtures/registry/tarballs`), computed from its bytes.
pub(crate) fn tarball_integrity(tarball: &str) -> std::io::Result<String> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/registry/tarballs");
    let bytes = std::fs::read(path.join(tarball))?;
    Ok(format!("sha512-{}", STANDARD.encode(Sha512::digest(bytes))))
}

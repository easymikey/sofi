//! Test support shared by the unit tests of `sofi`.

use base64::{Engine, engine::general_purpose::STANDARD};
use sha2::{Digest, Sha512};
use sofi_types::integrity::Integrity;

/// The integrity `sofi` records for a tarball with these `bytes`.
pub(crate) fn integrity(bytes: &[u8]) -> Integrity {
    let sri = format!("sha512-{}", STANDARD.encode(Sha512::digest(bytes)));
    sri.parse().unwrap()
}

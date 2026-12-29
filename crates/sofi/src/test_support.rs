//! Test support shared by the unit tests of `sofi`.

use data_encoding::BASE64;
use graviola::hashing::{Hash as _, Sha512};
use sofi_types::integrity::Integrity;

/// The integrity `sofi` records for a tarball with these `bytes`.
pub(crate) fn integrity(bytes: &[u8]) -> Integrity {
    let sri = format!("sha512-{}", BASE64.encode(Sha512::hash(bytes).as_ref()));
    sri.parse().unwrap()
}

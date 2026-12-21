//! The side of the dependency commands that touches the world: files, the
//! environment, the network and the cache directory. It performs the requests
//! the core's plans make.

mod archive;
mod commit;
mod filesystem;
mod generation;
mod http;
mod listing;
mod registry;

use sofi_core::fetch::{self, RegistryError};

#[cfg(test)]
use sofi_core::{
    npmrc::Registries,
    package_name::{PackageId, PackageName},
    secret::Text,
};

pub(crate) use commit::{PublishedFiles, commit_changes};
pub(crate) use filesystem::{
    check_copy, check_copy_with_mode, chmod, guarded_output_matches, read_file, read_merged_npmrc,
    read_text,
};
pub(crate) use generation::{compare_manifests, lint_markup};
pub(crate) use http::{HttpPool, fetch_advisories, fetch_packument};
pub(crate) use listing::{list_package_files, list_vendored_files};
pub(crate) use registry::{fetch, in_cache};

/// `package` could not be put into the cache because of `source`.
fn download_error(package: &fetch::Package, source: RegistryError) -> fetch::Error {
    fetch::Error::Download { id: package.id.clone(), source }
}

#[cfg(test)]
const TINY_INTEGRITY: &str = "sha512-7ThNhg4gUCTAuGM7jg15U0fXNM8vaueI+ubaBtyoPbImJEEXborKjBM0skz1LLPeDia5py+conHqJf0m++lgZQ==";

#[cfg(test)]
/// `registry=…` and `tokens` of an `.npmrc` for the package `tiny`.
fn tiny(npmrc: &str) -> fetch::Package {
    let name = "tiny".parse::<PackageName>().unwrap();
    fetch::Package {
        registry: Registries::read(&Text::new(npmrc.to_owned())).unwrap().of(&name),
        id: PackageId { name, version: "1.0.0".parse().unwrap() },
        integrity: TINY_INTEGRITY.parse().unwrap(),
    }
}

#[cfg(test)]
/// `error` and each error of its `source()` chain, as the user reads them.
fn chain(error: &dyn std::error::Error) -> Vec<String> {
    std::iter::successors(Some(error), |error| error.source()).map(ToString::to_string).collect()
}

//! The side of the dependency commands that touches the world: files, the
//! environment, the network and the cache directory. It performs the requests
//! the core's plans make.

mod archive;
pub(crate) mod commit;
pub(crate) mod filesystem;
pub(crate) mod generation;
pub(crate) mod http;
pub(crate) mod listing;
pub(crate) mod registry;

use sofi_core::fetch::{self, RegistryError};

#[cfg(test)]
use sofi_core::{
    npmrc::Registries,
    package_name::{PackageId, PackageName},
    secret::Text,
};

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

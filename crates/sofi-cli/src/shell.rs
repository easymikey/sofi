//! Filesystem, environment, network and cache access for dependency commands.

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
    config::Config,
    package_name::{PackageId, PackageName},
    registries::{EnvCredentials, Registries},
};
#[cfg(test)]
use std::path::Path;

/// `package` could not be put into the cache because of `source`.
fn download_error(package: &fetch::Package, source: RegistryError) -> fetch::Error {
    fetch::Error::Download { id: package.id.clone(), source }
}

#[cfg(test)]
const TINY_INTEGRITY: &str = "sha512-7ThNhg4gUCTAuGM7jg15U0fXNM8vaueI+ubaBtyoPbImJEEXborKjBM0skz1LLPeDia5py+conHqJf0m++lgZQ==";

#[cfg(test)]
/// `sofi.toml` routes for the package `tiny`.
fn tiny(toml: &str) -> fetch::Package {
    tiny_with_env(toml, &[])
}

#[cfg(test)]
/// `sofi.toml` routes and environment credentials for the package `tiny`.
fn tiny_with_env(toml: &str, vars: &[(&str, &str)]) -> fetch::Package {
    let name = "tiny".parse::<PackageName>().unwrap();
    let registry = if toml.is_empty() {
        Registries::default().of(&name)
    } else {
        let creds = EnvCredentials::from_vars(vars.iter().copied());
        Config::read(Path::new("sofi.toml"), toml, Registries::from_env(creds))
            .unwrap()
            .registries()
            .of(&name)
    };
    fetch::Package {
        registry,
        id: PackageId { name, version: "1.0.0".parse().unwrap() },
        integrity: TINY_INTEGRITY.parse().unwrap(),
    }
}

#[cfg(test)]
/// `error` and each error of its `source()` chain, as the user reads them.
fn chain(error: &dyn std::error::Error) -> Vec<String> {
    std::iter::successors(Some(error), |error| error.source()).map(ToString::to_string).collect()
}

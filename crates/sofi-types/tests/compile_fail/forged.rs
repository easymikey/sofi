use std::collections::BTreeMap;

use sofi_types::{
    element::TagName,
    exports::{PackageSubpath, ShippedTarget},
    integrity::Integrity,
    package_json::{CaseFoldedPath, Dependencies},
    package_name::{NpmScope, PackageName},
    pin::Pins,
    registry_url::{RedactedUrl, RegistryUrl, TarballUrl},
};

fn name() -> PackageName {
    PackageName("left-pad".into())
}

fn scope() -> NpmScope {
    NpmScope("@lit".into())
}

fn subpath() -> PackageSubpath {
    PackageSubpath(".".into())
}

fn shipped() -> ShippedTarget {
    ShippedTarget("index.js".into())
}

fn folded() -> CaseFoldedPath {
    CaseFoldedPath("dist".to_owned())
}

fn tag() -> TagName {
    TagName("my-tag".into())
}

fn registry(url: Box<url::Url>) -> RegistryUrl {
    RegistryUrl(url)
}

fn tarball(url: Box<url::Url>) -> TarballUrl {
    TarballUrl(url)
}

fn pins() -> Pins {
    Pins(BTreeMap::new())
}

fn dependencies() -> Dependencies {
    Dependencies(BTreeMap::new())
}

fn redacted_url() -> RedactedUrl {
    RedactedUrl(String::new())
}

fn integrity() -> Integrity {
    Integrity { digest: Box::new([]) }
}

fn main() {}

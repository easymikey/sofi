use std::collections::BTreeMap;

use sofi_types::{
    element::TagName,
    registry_url::{RedactedUrl, RegistryUrl, TarballUrl}, package_json::Dependencies, integrity::Integrity, package_name::PackageName, pin::Pins,
};

fn name() -> PackageName {
    PackageName("left-pad".into())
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

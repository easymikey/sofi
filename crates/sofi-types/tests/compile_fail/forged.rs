use std::collections::BTreeMap;

use sofi_types::{
    element::TagName,
    exports::PackagePath,
    integrity::Integrity,
    package_json::Dependencies,
    package_name::{PackageName, PackageScope},
    pin::Pins,
    registry_url::{RedactedUrl, RegistryUrl, TarballUrl},
};

fn name() -> PackageName {
    PackageName("left-pad".into())
}

fn scope() -> PackageScope {
    PackageScope("@lit".into())
}

fn shipped() -> PackagePath {
    PackagePath("index.js".into())
}

fn tag() -> TagName {
    TagName("my-tag".into())
}

fn registry(url: std::borrow::Cow<'static, str>) -> RegistryUrl {
    RegistryUrl(url)
}

fn tarball(url: Box<str>) -> TarballUrl {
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

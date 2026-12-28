//! Resolve pinned releases and reuse cached packages and packuments before downloading.

use std::path::PathBuf;

use sofi::{Cache, PackageDir};
use sofi_core::{
    exchange::{InCache, PackumentMap, PackumentResponse},
    fetch::{self, FetchOutcome, FetchStatus, PackageKind, RegistryError},
    integrity::Integrity,
    registry_url::TarballUrl,
};

use crate::shell::{
    archive, download_error,
    filesystem::read_text,
    http::{HttpPool, download_tarball, fetch_packument},
};

/// Only a complete, non-symlinked package counts as a cache hit.
pub(crate) fn in_cache(cache: Option<&Cache>, integrity: &Integrity) -> InCache {
    match cache.map(|cache| cache.package(integrity)) {
        None => InCache::NoCache,
        Some(dir) if dir.exists() => InCache::Dir(dir.path().to_path_buf()),
        Some(_) => InCache::Absent,
    }
}

/// A stored package, not yet classified from its own metadata.
#[derive(Debug)]
pub(crate) struct StoredPackage {
    dir: PackageDir,
    status: FetchStatus,
}

/// Transfer failures are replayed by the plan. Reading the stored metadata
/// is a separate local operation, not a download or a cache write.
pub(crate) fn fetch(
    http: &HttpPool,
    cache: Option<&Cache>,
    package: &fetch::Package,
    packuments: &PackumentMap,
) -> Result<StoredPackage, fetch::Error> {
    let (dir, status) = archive::store(cache.ok_or(fetch::Error::NoCache)?, package, || {
        let tarball = resolve_tarball_url(http, package, packuments)?;
        download_tarball(http, package, &tarball).map_err(|e| download_error(package, e))
    })?;
    Ok(StoredPackage { dir, status })
}

#[derive(Debug, thiserror::Error, miette::Diagnostic)]
pub(crate) enum MetadataError {
    #[error("cannot read {}", path.display())]
    #[diagnostic(code(SOFI0100))]
    Read { path: PathBuf, source: std::io::Error },
    #[error("{} is not valid JSON", path.display())]
    #[diagnostic(code(SOFI0526))]
    NotJson { path: PathBuf, source: serde_json::Error },
    #[error("{} must contain a JSON object", .0.display())]
    #[diagnostic(code(SOFI0526))]
    NotObject(PathBuf),
    #[error("customElements in {} must be a string", .0.display())]
    #[diagnostic(code(SOFI0526))]
    NotString(PathBuf),
}

impl StoredPackage {
    pub(crate) fn classify(self) -> Result<FetchOutcome, MetadataError> {
        let path = self.dir.path().join("package.json");
        let text = read_text(&path)
            .map_err(|source| MetadataError::Read { path: path.clone(), source })?;
        // Unrelated npm fields do not determine whether a library ships a manifest.
        let json: serde_json::Value = serde_json::from_str(&text)
            .map_err(|source| MetadataError::NotJson { path: path.clone(), source })?;
        let object = json.as_object().ok_or_else(|| MetadataError::NotObject(path.clone()))?;
        let kind = match object.get("customElements") {
            None => PackageKind::Script,
            Some(serde_json::Value::String(_)) => PackageKind::Library,
            Some(_) => return Err(MetadataError::NotString(path)),
        };
        Ok(FetchOutcome { status: self.status, kind })
    }
}

/// Reuses a parsed answer or fetches one for a pinned package.
fn reuse_or_fetch_packument(
    http: &HttpPool,
    package: &fetch::Package,
    packuments: &PackumentMap,
) -> Result<PackumentResponse, fetch::Error> {
    let key = (package.id.name.clone(), package.registry.clone());
    packuments
        .get(&key)
        .cloned()
        .unwrap_or_else(|| fetch_packument(http, &key.0, &key.1))
        .map_err(|err| download_error(package, err))
}

/// Resolves the pinned release’s tarball URL from a previous response or the registry.
fn resolve_tarball_url(
    http: &HttpPool,
    package: &fetch::Package,
    packuments: &PackumentMap,
) -> Result<TarballUrl, fetch::Error> {
    let registry = &package.registry.url;
    let packument =
        reuse_or_fetch_packument(http, package, packuments)?.parsed().map_err(|_| {
            download_error(
                package,
                RegistryError::NotPackument {
                    name: package.id.name.clone(),
                    registry: registry.clone(),
                },
            )
        })?;
    if let Some(release) = packument.releases().get(&package.id.version) {
        return Ok(release.tarball.clone());
    }
    let cause = if packument.shasum_only().contains(&package.id.version) {
        sofi_core::registry::LegacyShasum(package.id.clone()).into()
    } else {
        RegistryError::NoVersion { id: package.id.clone(), registry: registry.clone() }
    };
    Err(download_error(package, cause))
}

#[cfg(test)]
mod tests {
    use rstest::rstest;
    use sofi::Cache;
    #[cfg(unix)]
    use sofi_core::{exchange::InCache, integrity::Integrity};
    use sofi_core::{exchange::PackumentMap, fetch::PackageKind, registry_url::TarballUrl};

    #[cfg(unix)]
    use crate::shell::registry::in_cache;
    use crate::shell::{
        TINY_INTEGRITY,
        http::HttpPool,
        registry::{fetch, resolve_tarball_url},
        tiny,
    };

    #[cfg(unix)]
    #[rstest]
    #[case::algorithm(2)]
    #[case::digest(1)]
    #[case::manifest(0)]
    fn cli_rejects_cache_links(#[case] level: usize) {
        let tmp = tempfile::tempdir().unwrap();
        let cache = Cache::new(tmp.path());
        let integrity = TINY_INTEGRITY.parse::<Integrity>().unwrap();
        let package = cache.package(&integrity);
        package.store(|dir| std::fs::write(dir.join("package.json"), "{}")).unwrap();
        assert_eq!(in_cache(Some(&cache), &integrity), InCache::Dir(package.path().into()));
        let manifest = package.path().join("package.json");
        let target = manifest.ancestors().nth(level).unwrap();
        let other = tmp.path().join("other");
        let link = other.join(target.strip_prefix(tmp.path()).unwrap());
        std::fs::create_dir_all(link.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(target, link).unwrap();
        let linked = Cache::new(other);
        assert_eq!(in_cache(Some(&linked), &integrity), InCache::Absent);
        assert!(!linked.package(&integrity).exists());
    }

    #[rstest]
    #[case::script(r#"{"name":"tiny"}"#, PackageKind::Script)]
    #[case::library(r#"{"customElements":"cem.json","files":false}"#, PackageKind::Library)]
    fn only_the_manifest_field_determines_the_kind_of_a_stored_package(
        #[case] metadata: &str,
        #[case] expected: PackageKind,
    ) {
        let tmp = tempfile::tempdir().unwrap();
        let cache = Cache::new(tmp.path());
        let package = tiny("");
        cache
            .package(&package.integrity)
            .store(|dir| std::fs::write(dir.join("package.json"), metadata))
            .unwrap();
        let stored = fetch(&HttpPool::new(), Some(&cache), &package, &PackumentMap::new()).unwrap();
        assert_eq!(stored.classify().unwrap().kind, expected);
    }

    #[test]
    fn resolve_tarball_url_reuses_packument_without_network() {
        let package = tiny("registry = \"http://127.0.0.1:1/\"");
        let expected = TarballUrl::try_from("https://packages.example/tiny-1.0.0.tgz").unwrap();
        let packument_json = serde_json::json!({
            "versions": {
                "1.0.0": {
                    "dist": {
                        "tarball": expected.as_str(),
                        "integrity": TINY_INTEGRITY
                    }
                }
            }
        })
        .to_string();
        let packuments = PackumentMap::from([(
            (package.id.name.clone(), package.registry.clone()),
            Ok(packument_json.as_str().into()),
        )]);
        assert_eq!(resolve_tarball_url(&HttpPool::new(), &package, &packuments), Ok(expected));
    }
}

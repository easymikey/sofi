//! Resolve pinned releases and reuse cached packages and packuments before downloading.

use sofi::{Cache, PackageDir};
use sofi_core::{
    exchange::{InCache, PackumentMap, PackumentResponse},
    fetch::{self, RegistryError},
    integrity::Integrity,
    package_json::PackageJson,
    registry_url::TarballUrl,
};

use super::{
    HttpPool, archive, download_error, fetch_packument, http::download_tarball, read_text,
};

/// Only a complete, non-symlinked package counts as a cache hit.
pub(crate) fn in_cache(cache: Option<&Cache>, integrity: &Integrity) -> InCache {
    match cache.map(|cache| cache.package(integrity)) {
        None => InCache::NoCache,
        Some(dir) if dir.exists() => InCache::Dir(dir.path().to_path_buf()),
        Some(_) => InCache::Absent,
    }
}

/// `package` in `cache`, unless it is there under its digest; what it is, by
/// the `customElements` of its package.json. Reuses already-fetched packuments when present.
pub(crate) fn fetch(
    http: &HttpPool,
    cache: Option<&Cache>,
    package: &fetch::Package,
    packuments: &PackumentMap,
) -> Result<fetch::FetchOutcome, fetch::Error> {
    let (dir, status) =
        cache_package(http, cache.ok_or(fetch::Error::NoCache)?, package, packuments)?;
    let manifest_path = read_text(dir.path().join("package.json"))
        .ok()
        .and_then(|json| serde_json::from_str::<PackageJson>(&json).ok())
        .and_then(|package_json| package_json.custom_elements);
    let kind =
        manifest_path.map(|_| fetch::PackageKind::Library).unwrap_or(fetch::PackageKind::Script);
    Ok(fetch::FetchOutcome { status, kind })
}

/// Reuses a parsed answer or fetches one for a pinned package.
fn cached_or_fetched_packument(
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

/// Where the tarball of `package` is served: the cached packument or the registry says.
fn resolve_tarball_url(
    http: &HttpPool,
    package: &fetch::Package,
    packuments: &PackumentMap,
) -> Result<TarballUrl, fetch::Error> {
    let registry = &package.registry.url;
    let packument =
        cached_or_fetched_packument(http, package, packuments)?.parsed().map_err(|_| {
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

/// `package` in `cache` and its directory: left alone when it is there under
/// its digest, else downloaded, which only a tarball with that digest is.
fn cache_package(
    http: &HttpPool,
    cache: &Cache,
    package: &fetch::Package,
    packuments: &PackumentMap,
) -> Result<(PackageDir, fetch::FetchStatus), fetch::Error> {
    let integrity = &package.integrity;
    // The digest is known, so a cached package needs no registry.
    let dir = cache.package(integrity);
    if dir.exists() {
        return Ok((dir, fetch::FetchStatus::Cached));
    }
    let tarball = resolve_tarball_url(http, package, packuments)?;
    let bytes =
        download_tarball(http, package, &tarball).map_err(|e| download_error(package, e))?;
    archive::store(&dir, package, &bytes)?;
    Ok((dir, fetch::FetchStatus::Downloaded))
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use rstest::rstest;

    use super::*;
    use crate::shell::{TINY_INTEGRITY, tiny};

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

    #[test]
    fn resolve_tarball_url_reuses_packument_without_network() {
        let package = tiny("registry=http://127.0.0.1:1/");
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

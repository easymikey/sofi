//! An npm registry client: the packument of a package, as the resolver reads
//! it.

use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};

use nodejs_semver::Version;
use serde::Deserialize;

use super::npmrc::token_key;

/// The largest packument taken from a registry.
const MAX_PACKUMENT: u64 = 64 * 1024 * 1024;

/// The abbreviated packument is enough, and far smaller; npm asks the same way.
const ACCEPT: &str = "application/vnd.npm.install-v1+json; q=1.0, application/json; q=0.8";

/// A registry to ask for packuments.
#[derive(Debug)]
pub(crate) struct Registry {
    url: String,
    token: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum Error {
    /// 401 or 403; `key` is the `//host/path/` an `.npmrc` token line names.
    #[error("{host} needs a token for {name}")]
    Refused { host: String, name: String, key: String },
    /// `scope` is set when the package is scoped and no `.npmrc` line routes
    /// its scope, so a private registry may be the one to ask.
    #[error("package {name} was not found on {host}")]
    NotFound { host: String, name: String, scope: Option<String> },
    #[error("{url}: {message}")]
    Request { url: String, message: String },
    #[error("{name}: the answer of the registry is not a packument: {message}")]
    Malformed { name: String, message: String },
}

impl Error {
    /// The same error with the scope a private registry might serve.
    pub(crate) fn unrouted(self, scope: &str) -> Self {
        let scope = Some(scope.to_owned());
        match self {
            Self::NotFound { host, name, .. } => Self::NotFound { host, name, scope },
            other @ (Self::Refused { .. } | Self::Request { .. } | Self::Malformed { .. }) => other,
        }
    }

    /// The `.npmrc` line that would fix the error.
    pub(crate) fn help(&self) -> Option<String> {
        help(self)
    }
}

/// The `.npmrc` line that would fix `error`.
fn help(error: &Error) -> Option<String> {
    match error {
        Error::Refused { key, .. } => {
            Some(format!("add this line to .npmrc: {key}:_authToken=${{NPM_TOKEN}}"))
        }
        Error::NotFound { scope: Some(scope), .. } => Some(format!(
            "if {scope} is a private scope, add this line to .npmrc: {scope}:registry=https://…"
        )),
        Error::NotFound { scope: None, .. } | Error::Request { .. } | Error::Malformed { .. } => {
            None
        }
    }
}

/// What a registry knows about one package.
#[derive(Debug, Clone)]
pub(crate) struct Packument {
    pub(crate) releases: BTreeMap<Version, Release>,
    /// The `latest` dist-tag, when it names a release.
    pub(crate) latest: Option<Version>,
}

/// One version of a package.
#[derive(Debug, Clone)]
pub(crate) struct Release {
    /// Package name to npm range: `dependencies` and `peerDependencies`
    /// without the optional ones.
    pub(crate) dependencies: BTreeMap<String, String>,
    pub(crate) tarball: String,
    /// The `sha512-<base64>` (or other SRI) digest of the tarball.
    pub(crate) integrity: String,
}

#[derive(Debug, Deserialize)]
struct Raw {
    #[serde(default)]
    versions: BTreeMap<String, RawRelease>,
    #[serde(default, rename = "dist-tags")]
    dist_tags: BTreeMap<String, String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct RawRelease {
    dependencies: BTreeMap<String, String>,
    peer_dependencies: BTreeMap<String, String>,
    optional_dependencies: BTreeMap<String, String>,
    peer_dependencies_meta: BTreeMap<String, RawPeerMeta>,
    dist: RawDist,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct RawPeerMeta {
    optional: bool,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct RawDist {
    tarball: Option<String>,
    integrity: Option<String>,
}

impl RawRelease {
    /// The release, unless it has no tarball or no integrity digest to verify
    /// it with.
    // shortcut: a release with only a legacy `shasum` is skipped; upgrade when
    // a library depends on one.
    fn into_release(self) -> Option<Release> {
        let skipped: BTreeSet<String> = self
            .optional_dependencies
            .into_keys()
            .chain(
                self.peer_dependencies_meta
                    .into_iter()
                    .filter(|(_, meta)| meta.optional)
                    .map(|(name, _)| name),
            )
            .collect();
        Some(Release {
            dependencies: self
                .peer_dependencies
                .into_iter()
                .chain(self.dependencies)
                .filter(|(name, _)| !skipped.contains(name))
                .collect(),
            tarball: self.dist.tarball?,
            integrity: self.dist.integrity?,
        })
    }
}

/// A raw `versions` entry as a release, unless its version or release is unusable.
fn versioned_release((version, release): (String, RawRelease)) -> Option<(Version, Release)> {
    Version::parse(version).ok().zip(release.into_release())
}

impl Raw {
    fn into_packument(self) -> Packument {
        let releases: BTreeMap<Version, Release> =
            self.versions.into_iter().filter_map(versioned_release).collect();
        let latest = self
            .dist_tags
            .get("latest")
            .and_then(|version| Version::parse(version).ok())
            .filter(|version| releases.contains_key(version));
        Packument { releases, latest }
    }
}

/// The packument of `name` in the body of a successful `response` from `url`.
fn packument_of(
    response: ureq::http::Response<ureq::Body>,
    url: &str,
    name: &str,
) -> Result<Packument, Error> {
    let bytes = response
        .into_body()
        .with_config()
        .limit(MAX_PACKUMENT)
        .read_to_vec()
        .map_err(|error| Error::Request { url: url.to_owned(), message: error.to_string() })?;
    serde_json::from_slice::<Raw>(&bytes)
        .map(Raw::into_packument)
        .map_err(|error| Error::Malformed { name: name.to_owned(), message: error.to_string() })
}

/// The host part of `url`, for messages.
pub(crate) fn host(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    rest.split('/').next().unwrap_or(rest)
}

impl Registry {
    /// A registry at `url` (`https://registry.npmjs.org`), asked with a bearer
    /// `token` when there is one.
    pub(crate) fn new(url: &str, token: Option<String>) -> Self {
        Self { url: url.trim_end_matches('/').to_owned(), token }
    }

    /// The packument of `name`; a scoped name goes out as `@scope%2fname`.
    pub(crate) fn packument(&self, name: &str) -> Result<Packument, Error> {
        let url = format!("{}/{}", self.url, name.replace('/', "%2f"));
        let request = ureq::get(&url).header("Accept", ACCEPT);
        let request = match &self.token {
            Some(token) => request.header("Authorization", format!("Bearer {token}")),
            None => request,
        };
        let failed = |message: String| Error::Request { url: url.clone(), message };
        let response = request
            .config()
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(60)))
            .build()
            .call()
            .map_err(|error| failed(error.to_string()))?;
        let status = response.status().as_u16();
        match status {
            200..=299 => packument_of(response, &url, name),
            401 | 403 => Err(Error::Refused {
                host: host(&self.url).to_owned(),
                name: name.to_owned(),
                key: token_key(&self.url),
            }),
            404 => Err(Error::NotFound {
                host: host(&self.url).to_owned(),
                name: name.to_owned(),
                scope: None,
            }),
            other => Err(failed(format!("HTTP {other}"))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn a_packument_keeps_runtime_and_peer_dependencies_but_not_optional_ones() -> TestResult {
        let raw: Raw = serde_json::from_str(
            r#"{"dist-tags": {"latest": "1.0.0"}, "versions": {
              "1.0.0": {
                "dependencies": {"a": "^1", "fsevents": "^2"},
                "optionalDependencies": {"fsevents": "^2"},
                "peerDependencies": {"b": "^2", "c": "^3"},
                "peerDependenciesMeta": {"c": {"optional": true}},
                "dist": {"tarball": "https://r/x.tgz", "integrity": "sha512-x"}
              },
              "1.1.0": {"dist": {"tarball": "https://r/y.tgz"}},
              "not-a-version": {"dist": {"tarball": "t", "integrity": "i"}}
            }}"#,
        )?;
        let packument = raw.into_packument();
        let release =
            packument.releases.get(&Version::parse("1.0.0")?).ok_or("1.0.0 is missing")?;
        assert_eq!(release.dependencies.keys().collect::<Vec<_>>(), ["a", "b"]);
        assert_eq!(packument.releases.len(), 1);
        assert_eq!(packument.latest, Some(Version::parse("1.0.0")?));
        Ok(())
    }

    #[test]
    fn the_host_of_a_registry_url_is_named_without_scheme_and_path() {
        assert_eq!(host("https://npm.acme.dev/private"), "npm.acme.dev");
        assert_eq!(host("http://127.0.0.1:4873"), "127.0.0.1:4873");
    }
}

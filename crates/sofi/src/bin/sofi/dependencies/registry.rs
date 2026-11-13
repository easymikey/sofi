//! An npm registry client: the packument of a package, as the resolver reads
//! it.

use std::{
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
    time::Duration,
};

use serde::Deserialize;

use super::{
    npmrc::Token,
    types::{Integrity, PackageName, Range, RegistryUrl, TarballUrl, Version},
};

/// The largest packument taken from a registry.
const MAX_PACKUMENT: u64 = 64 * 1024 * 1024;

/// The abbreviated packument is enough, and far smaller; npm asks the same way.
const ACCEPT: &str = "application/vnd.npm.install-v1+json; q=1.0, application/json; q=0.8";

/// A registry to ask for packuments, with the token it gets.
#[derive(Debug)]
pub(crate) struct Registry<'a> {
    url: &'a RegistryUrl,
    token: Option<&'a Token>,
}

#[derive(Debug, PartialEq, thiserror::Error)]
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
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Packument {
    pub(crate) releases: BTreeMap<Version, Rc<Release>>,
    /// The `latest` dist-tag, when it names a release.
    pub(crate) latest: Option<Version>,
}

/// One version of a package.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Release {
    /// Package name to npm range: `dependencies` and `peerDependencies`
    /// without the optional ones. Err keeps today's behaviour: a bad range
    /// fails only when the resolver tries this release.
    pub(crate) dependencies: Result<BTreeMap<PackageName, Range>, BadRange>,
    pub(crate) tarball: TarballUrl,
    pub(crate) integrity: Integrity,
}

/// A dependency of a release whose name or range cannot be read.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct BadRange {
    pub(crate) dependency: String,
    pub(crate) range: String,
    pub(crate) message: String,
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
    /// The release, unless it has no usable tarball URL or no sha512 digest to
    /// verify it with.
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
                .map(dependency)
                .collect(),
            tarball: self.dist.tarball.and_then(|url| TarballUrl::parse(&url).ok())?,
            integrity: self.dist.integrity.and_then(|text| Integrity::parse(&text).ok())?,
        })
    }
}

/// A raw dependency entry, read.
pub(super) fn dependency(
    (name, range): (String, String),
) -> Result<(PackageName, Range), BadRange> {
    PackageName::parse(&name)
        .and_then(|package| Range::parse(&range).map(|parsed| (package, parsed)))
        .map_err(|message| BadRange { dependency: name, range, message })
}

/// A raw `versions` entry as a release, unless its version or release is unusable.
fn versioned_release((version, release): (String, RawRelease)) -> Option<(Version, Rc<Release>)> {
    Version::parse(version).ok().zip(release.into_release().map(Rc::new))
}

impl Raw {
    fn into_packument(self) -> Packument {
        let releases: BTreeMap<Version, Rc<Release>> =
            self.versions.into_iter().filter_map(versioned_release).collect();
        let latest = self
            .dist_tags
            .get("latest")
            .and_then(|version| Version::parse(version).ok())
            .filter(|version| releases.contains_key(version));
        Packument { releases, latest }
    }
}

/// The packument of `name` in the answer of `registry` to a GET: its HTTP
/// `status` and its `body` (or why it could not be read).
pub(crate) fn answer(
    registry: &RegistryUrl,
    name: &PackageName,
    status: u16,
    body: Result<Vec<u8>, String>,
) -> Result<Packument, Error> {
    let url = registry.packument(name);
    match status {
        200..=299 => body
            .map_err(|message| Error::Request { url, message })
            .and_then(|bytes| packument_in(name, &bytes)),
        401 | 403 => Err(Error::Refused {
            host: registry.host().to_owned(),
            name: name.to_string(),
            key: registry.token_key(),
        }),
        404 => Err(Error::NotFound {
            host: registry.host().to_owned(),
            name: name.to_string(),
            scope: None,
        }),
        other => Err(Error::Request { url, message: format!("HTTP {other}") }),
    }
}

/// The packument of `name` in the JSON `bytes` of a registry answer.
fn packument_in(name: &PackageName, bytes: &[u8]) -> Result<Packument, Error> {
    serde_json::from_slice::<Raw>(bytes)
        .map(Raw::into_packument)
        .map_err(|error| Error::Malformed { name: name.to_string(), message: error.to_string() })
}

/// The host part of `url`, for messages.
pub(crate) fn host(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    rest.split('/').next().unwrap_or(rest)
}

impl<'a> Registry<'a> {
    /// The registry at `url`, asked with a bearer `token` when there is one.
    pub(crate) fn new(url: &'a RegistryUrl, token: Option<&'a Token>) -> Self {
        Self { url, token }
    }

    /// The packument of `name`.
    pub(crate) fn packument(&self, name: &PackageName) -> Result<Packument, Error> {
        let url = self.url.packument(name);
        let asked = ureq::get(&url).header("Accept", ACCEPT);
        let request = self
            .token
            .iter()
            .fold(asked, |request, token| request.header("Authorization", token.bearer()));
        let response = request
            .config()
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(60)))
            .build()
            .call()
            .map_err(|error| Error::Request { url: url.clone(), message: error.to_string() })?;
        let status = response.status().as_u16();
        let body = response
            .into_body()
            .with_config()
            .limit(MAX_PACKUMENT)
            .read_to_vec()
            .map_err(|error| error.to_string());
        answer(self.url, name, status, body)
    }
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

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
              "1.2.0": {"dist": {"tarball": "https://r/z.tgz", "integrity": "sha1-z"}},
              "1.3.0": {"dist": {"tarball": "http://r/w.tgz", "integrity": "sha512-w"}},
              "not-a-version": {"dist": {"tarball": "t", "integrity": "i"}}
            }}"#,
        )?;
        let packument = raw.into_packument();
        let release =
            packument.releases.get(&Version::parse("1.0.0")?).ok_or("1.0.0 is missing")?;
        assert_eq!(
            release
                .dependencies
                .as_ref()
                .map(|names| names.keys().map(PackageName::as_str).collect()),
            Ok(vec!["a", "b"])
        );
        assert_eq!(packument.releases.len(), 1);
        assert_eq!(packument.latest, Some(Version::parse("1.0.0")?));
        Ok(())
    }

    #[test]
    fn a_bad_dependency_range_waits_in_its_release() -> TestResult {
        let raw: Raw = serde_json::from_str(
            r#"{"versions": {"1.0.0": {
                "dependencies": {"a": "^1", "b": "banana"},
                "dist": {"tarball": "https://r/x.tgz", "integrity": "sha512-x"}
            }}}"#,
        )?;
        let bad = raw
            .into_packument()
            .releases
            .get(&Version::parse("1.0.0")?)
            .and_then(|release| release.dependencies.clone().err())
            .map(|bad| (bad.dependency, bad.range));
        assert_eq!(bad, Some(("b".to_owned(), "banana".to_owned())));
        Ok(())
    }

    #[test]
    fn the_host_of_a_registry_url_is_named_without_scheme_and_path() {
        assert_eq!(host("https://npm.acme.dev/private"), "npm.acme.dev");
        assert_eq!(host("http://127.0.0.1:4873"), "127.0.0.1:4873");
    }

    #[rstest]
    #[case(401, Error::Refused {
        host: "npm.acme.dev".to_owned(),
        name: "@acme/ui".to_owned(),
        key: "//npm.acme.dev/private/".to_owned(),
    })]
    #[case(403, Error::Refused {
        host: "npm.acme.dev".to_owned(),
        name: "@acme/ui".to_owned(),
        key: "//npm.acme.dev/private/".to_owned(),
    })]
    #[case(404, Error::NotFound {
        host: "npm.acme.dev".to_owned(),
        name: "@acme/ui".to_owned(),
        scope: None,
    })]
    #[case(500, Error::Request {
        url: "https://npm.acme.dev/private/@acme%2fui".to_owned(),
        message: "HTTP 500".to_owned(),
    })]
    fn a_failed_answer_says_why(#[case] status: u16, #[case] error: Error) -> TestResult {
        let registry = RegistryUrl::parse("https://npm.acme.dev/private/")?;
        let name = PackageName::parse("@acme/ui")?;
        assert_eq!(answer(&registry, &name, status, Ok(Vec::new())), Err(error));
        Ok(())
    }

    #[test]
    fn a_body_that_is_not_a_packument_or_cannot_be_read_says_so() -> TestResult {
        let registry = RegistryUrl::npmjs();
        let name = PackageName::parse("lit")?;
        assert_eq!(
            answer(&registry, &name, 200, Err("connection reset".to_owned())),
            Err(Error::Request {
                url: "https://registry.npmjs.org/lit".to_owned(),
                message: "connection reset".to_owned(),
            })
        );
        assert!(
            answer(&registry, &name, 200, Ok(b"<html>".to_vec()))
                .err()
                .map(|error| error.to_string())
                .is_some_and(|text| text.starts_with("lit: the answer of the registry is not"))
        );
        Ok(())
    }
}

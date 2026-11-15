//! The packument of a package, as the resolver reads it: the answer of a
//! registry, read. The shell does the asking.

use std::{
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
};

use serde::Deserialize;

use super::{
    program::IoCause,
    types::{Integrity, PackageName, ParseError, Range, RegistryUrl, TarballUrl, Version},
};
use crate::render::{Advice, Help};

/// Why a registry or its tarball gave no package; `host` is the registry's
/// host, as in `npm.acme.dev`.
#[derive(Debug, thiserror::Error)]
pub(crate) enum Error {
    /// 401 or 403; `key` is the `//host/path/` an `.npmrc` token line names.
    #[error("the registry {host} refused to send {name} without a token")]
    Refused { host: String, name: PackageName, key: String },
    /// `scope` is set when the package is scoped and no `.npmrc` line routes
    /// its scope, so a private registry may be the one to ask.
    // `sofi add` and `sofi init` tests outside this lane pin this text.
    #[error("package {name} was not found on {host}")]
    NotFound { host: String, name: PackageName, scope: Option<String> },
    #[error("the registry {host} has no release {version} of {name}")]
    NoRelease { host: String, name: PackageName, version: Version },
    #[error("the registry {host} did not answer in time")]
    Timeout { host: String },
    #[error("the registry {host} answered HTTP {status}")]
    Status { host: String, status: u16 },
    #[error("the request to {host} failed")]
    Transport {
        host: String,
        #[source]
        source: crate::shell::Unanswered,
    },
    #[error("the answer of {host} about {name} is not a packument")]
    Malformed {
        host: String,
        name: PackageName,
        #[source]
        source: serde_json::Error,
    },
    #[error("the tarball does not match its pinned integrity")]
    Mismatch,
    #[error("the tarball cannot be unpacked")]
    Unpack {
        #[source]
        cause: IoCause,
    },
    #[error("the cache has no place for this package")]
    Uncacheable,
}

impl Error {
    /// The same error with the scope a private registry might serve.
    pub(crate) fn unrouted(self, scope: &str) -> Self {
        let scope = Some(scope.to_owned());
        match self {
            Self::NotFound { host, name, .. } => Self::NotFound { host, name, scope },
            other @ (Self::Refused { .. }
            | Self::NoRelease { .. }
            | Self::Timeout { .. }
            | Self::Status { .. }
            | Self::Transport { .. }
            | Self::Malformed { .. }
            | Self::Mismatch
            | Self::Unpack { .. }
            | Self::Uncacheable) => other,
        }
    }
}

impl Advice for Error {
    /// The `.npmrc` line or the check that would fix the error.
    fn help(&self) -> Option<Help> {
        match self {
            Self::Refused { key, .. } => Some(Help::TokenLine { key: key.clone() }),
            Self::NotFound { scope, .. } => scope.clone().map(|scope| Help::ScopeLine { scope }),
            Self::Timeout { .. } | Self::Transport { .. } => Some(Help::Network),
            Self::NoRelease { .. }
            | Self::Status { .. }
            | Self::Malformed { .. }
            | Self::Mismatch
            | Self::Unpack { .. }
            | Self::Uncacheable => None,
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
    pub(crate) dependencies: Result<BTreeMap<PackageName, Range>, BadDependency>,
    pub(crate) tarball: TarballUrl,
    pub(crate) integrity: Integrity,
}

/// A dependency of a release whose name or range cannot be read: its name as
/// written, and which of the two is wrong.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct BadDependency {
    pub(crate) dependency: String,
    pub(crate) source: ParseError,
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
            tarball: self.dist.tarball.and_then(|url| TarballUrl::try_from(url.as_str()).ok())?,
            integrity: self.dist.integrity.and_then(|text| Integrity::try_from(text).ok())?,
        })
    }
}

/// A raw dependency entry, read.
pub(super) fn dependency(
    (name, range): (String, String),
) -> Result<(PackageName, Range), BadDependency> {
    PackageName::try_from(name.as_str())
        .and_then(|package| Range::try_from(range.as_str()).map(|parsed| (package, parsed)))
        .map_err(|source| BadDependency { dependency: name, source })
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
    body: Result<Vec<u8>, Error>,
) -> Result<Packument, Error> {
    let host = registry.host().to_owned();
    match status {
        200..=299 => body.and_then(|bytes| packument_in(host, name, &bytes)),
        401 | 403 => Err(Error::Refused { host, name: name.clone(), key: registry.token_key() }),
        404 => Err(Error::NotFound { host, name: name.clone(), scope: None }),
        status => Err(Error::Status { host, status }),
    }
}

/// The packument of `name` in the JSON `bytes` of an answer of `host`.
fn packument_in(host: String, name: &PackageName, bytes: &[u8]) -> Result<Packument, Error> {
    serde_json::from_slice::<Raw>(bytes)
        .map(Raw::into_packument)
        .map_err(|source| Error::Malformed { host, name: name.clone(), source })
}

/// The host part of `url`, for messages.
pub(crate) fn host(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    rest.split('/').next().unwrap_or(rest)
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
            .map(|bad| (bad.dependency, bad.source));
        assert_eq!(bad, Some(("b".to_owned(), ParseError::Range { text: "banana".to_owned() })));
        Ok(())
    }

    #[test]
    fn the_host_of_a_registry_url_is_named_without_scheme_and_path() {
        assert_eq!(host("https://npm.acme.dev/private"), "npm.acme.dev");
        assert_eq!(host("http://127.0.0.1:4873"), "127.0.0.1:4873");
    }

    /// The lines `render` prints for `error`.
    fn lines(error: &Error) -> Vec<String> {
        crate::render::render(error, crate::commands::generate::report::Format::Text)
    }

    #[rstest]
    #[case::unauthorized(401, &[
        "error: the registry npm.acme.dev refused to send @acme/ui without a token",
        "  help: add the line //npm.acme.dev/private/:_authToken=${NPM_TOKEN} to .npmrc",
    ])]
    #[case::forbidden(403, &[
        "error: the registry npm.acme.dev refused to send @acme/ui without a token",
        "  help: add the line //npm.acme.dev/private/:_authToken=${NPM_TOKEN} to .npmrc",
    ])]
    #[case::not_found(404, &["error: package @acme/ui was not found on npm.acme.dev"])]
    #[case::server(500, &["error: the registry npm.acme.dev answered HTTP 500"])]
    fn a_failed_answer_says_why(#[case] status: u16, #[case] text: &[&str]) -> TestResult {
        let registry = RegistryUrl::try_from("https://npm.acme.dev/private/")?;
        let name = PackageName::try_from("@acme/ui")?;
        let error = answer(&registry, &name, status, Ok(Vec::new())).err().ok_or("no error")?;
        assert_eq!(lines(&error), text);
        Ok(())
    }

    #[test]
    fn an_unrouted_scope_hints_at_its_npmrc_line() -> TestResult {
        let name = PackageName::try_from("@nope/pkg")?;
        let error = answer(&RegistryUrl::npmjs(), &name, 404, Ok(Vec::new()))
            .err()
            .ok_or("no error")?
            .unrouted("@nope");
        assert_eq!(
            lines(&error),
            [
                "error: package @nope/pkg was not found on registry.npmjs.org",
                "  help: if @nope is private, add the line @nope:registry=<URL> to .npmrc",
            ]
        );
        Ok(())
    }

    #[test]
    fn a_body_that_is_not_a_packument_says_so() -> TestResult {
        let name = PackageName::try_from("lit")?;
        let malformed = answer(&RegistryUrl::npmjs(), &name, 200, Ok(b"<html>".to_vec()))
            .err()
            .ok_or("no error")?;
        assert_eq!(
            lines(&malformed).first().map(String::as_str),
            Some("error: the answer of registry.npmjs.org about lit is not a packument")
        );
        Ok(())
    }
}

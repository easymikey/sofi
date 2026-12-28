//! Registry routing and authentication from Sofi configuration and environment values.

mod registry;

use alloc::{collections::BTreeMap, sync::Arc};

pub use registry::Registry;
pub(crate) use registry::TlsVerification;
use sofi_types::{package_name::PackageName, registry_url::RegistryUrl};

use crate::{
    registries::registry::CertificateVerification::{Relaxed, Required},
    secret::{Bearer, Secret},
};

/// Which registry serves which package.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Routes {
    /// `registry = "URL"`.
    pub(crate) default: Option<RegistryUrl>,
    /// `@scope` -> `URL`.
    pub(crate) scopes: BTreeMap<String, RegistryUrl>,
    /// TLS verification policy keyed by the exact registry URL.
    pub(crate) strict_ssl: BTreeMap<RegistryUrl, TlsVerification>,
    /// Named `[registries.<name>]` URLs, by `<name>`.
    pub(crate) named: Option<Arc<BTreeMap<String, RegistryUrl>>>,
}

impl Routes {
    /// The registry of a package: its scope's, else the default, else npmjs.
    fn registry_for(&self, name: &PackageName) -> RegistryUrl {
        name.scope()
            .and_then(|scope| self.scopes.get(scope))
            .or(self.default.as_ref())
            .cloned()
            .unwrap_or_else(RegistryUrl::npmjs)
    }

    /// The same routes with `scope` going to `url`.
    pub(crate) fn with_scope_route(self, scope: &str, url: RegistryUrl) -> Self {
        Self { scopes: self.scopes.into_iter().chain([(scope.to_owned(), url)]).collect(), ..self }
    }

    /// Whether configuration routes the scope of `name`.
    fn is_routed(&self, name: &PackageName) -> bool {
        name.scope().is_some_and(|scope| self.scopes.contains_key(scope))
    }
}

/// Registry credentials scoped to `//host[:port]/path/`, matching the longest prefix.
///
/// # Examples
///
/// ```
/// # use sofi_core::registries::Tokens;
/// assert!(Tokens::default().for_url("https://packages.example/tools").is_none());
/// ```
#[derive(Debug, Clone, Default, PartialOrd, Ord)]
pub struct Tokens(Arc<BTreeMap<TokenScope, (u8, Bearer)>>);

impl PartialEq for Tokens {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0) || self.0 == other.0
    }
}

impl Eq for Tokens {}

impl Tokens {
    /// Returns the token for the most specific matching registry path of a request URL.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_core::registries::Tokens;
    /// assert!(Tokens::default().for_url("https://packages.example/tools").is_none());
    /// ```
    #[must_use]
    pub fn for_url(&self, url: &str) -> Option<&Bearer> {
        let (scheme, rest) = url.split_once(':')?;
        let port = match scheme {
            "http" => 80,
            "https" => 443,
            _ => return None,
        };
        let key = rest.split(['?', '#']).next()?;
        self.matching(&token_scope(key)?, Some(port))
    }

    fn matching(&self, request: &TokenScope, default_port: Option<u16>) -> Option<&Bearer> {
        self.0
            .iter()
            .filter(|(scope, _)| scope.covers(request, default_port))
            .max_by_key(|(scope, (priority, _))| (scope.path.len(), *priority))
            .map(|(_, (_, token))| token)
    }
}

/// Redacted registry credentials read from `SOFI_REGISTRY_*` and
/// `SOFI_REGISTRIES_*` environment variables.
///
/// # Examples
///
/// ```
/// # use sofi_core::registries::EnvCredentials;
/// let creds = EnvCredentials::from_vars([("SOFI_REGISTRY_TOKEN", "s3cret")]);
/// assert_eq!(format!("{creds:?}"), "EnvCredentials(Secret(<hidden>))");
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EnvCredentials(Secret<Option<Arc<BTreeMap<String, String>>>>);

impl EnvCredentials {
    /// Collects `SOFI_REGISTRY_TOKEN`, `SOFI_REGISTRY_AUTH`, and
    /// `SOFI_REGISTRIES_<NAME>_{TOKEN,AUTH}` pairs, trimming non-empty values.
    #[must_use]
    pub fn from_vars<K, V>(vars: impl IntoIterator<Item = (K, V)>) -> Self
    where
        K: Into<String>,
        V: AsRef<str>,
    {
        let map: BTreeMap<String, String> =
            vars.into_iter().filter_map(|(k, v)| credential_pair(k.into(), v.as_ref())).collect();
        Self(Secret::new((!map.is_empty()).then(|| Arc::new(map))))
    }
}

fn credential_pair(key: String, value: &str) -> Option<(String, String)> {
    let trimmed = value.trim();
    (is_sofi_credential_key(&key) && !trimmed.is_empty()).then(|| (key, trimmed.to_owned()))
}

fn is_sofi_credential_key(key: &str) -> bool {
    key == "SOFI_REGISTRY_TOKEN"
        || key == "SOFI_REGISTRY_AUTH"
        || (key.starts_with("SOFI_REGISTRIES_")
            && (key.ends_with("_TOKEN") || key.ends_with("_AUTH")))
}

#[cfg(feature = "cli")]
fn normalize_env_registry_char(ch: char) -> char {
    if ch.is_ascii_alphanumeric() { ch.to_ascii_uppercase() } else { '_' }
}

#[cfg(feature = "cli")]
fn normalize_env_registry_name(name: &str) -> String {
    name.chars().map(normalize_env_registry_char).collect()
}

#[cfg(feature = "cli")]
fn env_bearer(creds: &BTreeMap<String, String>, token_key: &str, auth_key: &str) -> Option<Bearer> {
    if let Some(token) = creds.get(token_key) {
        return Some(Bearer::new(format!("Bearer {token}")));
    }
    creds.get(auth_key).map(|auth| {
        Bearer::new(format!("Basic {}", sofi_types::registry_url::encode_basic_auth(auth)))
    })
}

#[cfg(feature = "cli")]
fn env_token_entry(
    url: &RegistryUrl,
    priority: u8,
    bearer: Option<Bearer>,
) -> Option<(TokenScope, (u8, Bearer))> {
    let scope = token_scope(&url.token_key())?;
    Some((scope, (priority, bearer?)))
}

#[cfg(feature = "cli")]
fn collect_env_overrides(
    creds: Option<&BTreeMap<String, String>>,
    routes: &Routes,
) -> Vec<(TokenScope, (u8, Bearer))> {
    let Some(creds) = creds else { return Vec::new() };
    let default_override = routes.default.as_ref().and_then(|url| {
        env_token_entry(url, 0, env_bearer(creds, "SOFI_REGISTRY_TOKEN", "SOFI_REGISTRY_AUTH"))
    });
    let named_overrides = routes.named.iter().flat_map(|named| {
        named.iter().filter_map(|(name, url)| named_env_override(creds, name, url))
    });
    default_override.into_iter().chain(named_overrides).collect()
}

#[cfg(feature = "cli")]
fn named_env_override(
    creds: &BTreeMap<String, String>,
    name: &str,
    url: &RegistryUrl,
) -> Option<(TokenScope, (u8, Bearer))> {
    let norm = normalize_env_registry_name(name);
    let token_key = format!("SOFI_REGISTRIES_{norm}_TOKEN");
    let auth_key = format!("SOFI_REGISTRIES_{norm}_AUTH");
    env_token_entry(url, 1, env_bearer(creds, &token_key, &auth_key))
}

#[cfg(feature = "cli")]
fn merge_named_urls(
    left: Option<Arc<BTreeMap<String, RegistryUrl>>>,
    right: Option<&Arc<BTreeMap<String, RegistryUrl>>>,
) -> Option<Arc<BTreeMap<String, RegistryUrl>>> {
    match (left, right) {
        (None, None) => None,
        (Some(only), None) => Some(only),
        (None, Some(only)) => Some(Arc::clone(only)),
        (Some(first), Some(second)) => {
            Some(Arc::new((*first).clone().into_iter().chain((**second).clone()).collect()))
        }
    }
}

/// The registries of a project, from Sofi configuration and environment credentials:
/// a pure step gets a [`Registry`] per package and never the text of a token.
///
/// # Examples
///
/// ```
/// # use std::path::Path;
/// # use sofi_core::{config::Config, package_name::PackageName, registries::{EnvCredentials, Registries}};
/// # fn main() -> Result<(), Box<dyn core::error::Error>> {
/// let creds = EnvCredentials::from_vars([("SOFI_REGISTRIES_ACME_TOKEN", "s3cret")]);
/// let toml = "[registries.acme]\nurl = \"https://npm.acme.dev\"\nscopes = [\"@acme\"]\n";
/// let config = Config::read(Path::new("sofi.toml"), toml, Registries::from_env(creds))
///     .map_err(|p| format!("{p:?}"))?;
/// assert!(config.registries().of(&"@acme/ui".parse::<PackageName>()?).token().is_some());
/// assert!(config.registries().of(&"lit".parse::<PackageName>()?).token().is_none());
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[must_use = "registries do nothing until a plan resolves or fetches by them"]
pub struct Registries {
    routes: Routes,
    tokens: Tokens,
    env_credentials: EnvCredentials,
}

impl Registries {
    /// Creates registries holding environment credentials before config routes are applied.
    pub fn from_env(env_credentials: EnvCredentials) -> Self {
        Self { routes: Routes::default(), tokens: Tokens::default(), env_credentials }
    }

    #[cfg(feature = "cli")]
    pub(crate) fn with_routes(self, routes: &Routes) -> Self {
        let merged_routes = Routes {
            default: routes.default.clone().or(self.routes.default),
            scopes: self.routes.scopes.into_iter().chain(routes.scopes.clone()).collect(),
            strict_ssl: self
                .routes
                .strict_ssl
                .into_iter()
                .chain(routes.strict_ssl.clone())
                .collect(),
            named: merge_named_urls(self.routes.named, routes.named.as_ref()),
        };
        let overrides =
            collect_env_overrides(self.env_credentials.0.expose().as_deref(), &merged_routes);
        let merged_tokens = (*self.tokens.0).clone().into_iter().chain(overrides).collect();
        Self {
            routes: merged_routes,
            tokens: Tokens(Arc::new(merged_tokens)),
            env_credentials: self.env_credentials,
        }
    }

    /// The same registries with `scope` going to `registry` as well: it adds or
    /// moves one scope and touches no token.
    pub fn scoped(self, scope: &str, registry: RegistryUrl) -> Self {
        Self { routes: self.routes.with_scope_route(scope, registry), ..self }
    }

    /// Whether configuration routes the scope of `name`.
    #[must_use]
    pub fn is_routed(&self, name: &PackageName) -> bool {
        self.routes.is_routed(name)
    }

    /// Where to ask for `name`, and how: its registry and the tokens, from
    /// which the request picks by the URL it sends to.
    #[must_use]
    pub fn of(&self, name: &PackageName) -> Registry {
        let url = self.routes.registry_for(name);
        let verification = self
            .routes
            .strict_ssl
            .get(&url)
            .filter(|&&mode| mode == TlsVerification::Relaxed)
            .map(|_| Relaxed { nested: nested_tls_policies(&self.routes, &url) })
            .unwrap_or(Required);
        Registry { url, tokens: self.tokens.clone(), verification }
    }
}

/// Path policies inside a relaxed registry, including endpoints with default verification.
fn nested_tls_policies(routes: &Routes, parent: &RegistryUrl) -> BTreeMap<String, TlsVerification> {
    routes
        .default
        .iter()
        .chain(routes.scopes.values())
        .chain(routes.strict_ssl.keys())
        .filter(|child| {
            child.as_str().strip_prefix(parent.as_str()).is_some_and(|rest| rest.starts_with('/'))
        })
        .map(|child| {
            (
                child.path().to_owned(),
                routes.strict_ssl.get(child).copied().unwrap_or(TlsVerification::Required),
            )
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct TokenScope {
    host: RegistryUrl,
    port: Option<u16>,
    path: String,
}

fn token_scope(key: &str) -> Option<TokenScope> {
    let rest = key.strip_prefix("//")?;
    let (authority, path) = rest.split_at_checked(rest.find('/').unwrap_or(rest.len()))?;
    if authority.is_empty() || authority.contains(['?', '#', '@', '\\']) {
        return None;
    }
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) if !authority.ends_with(']') => (host, Some(port.parse().ok()?)),
        _ => (authority, None),
    };
    let host = RegistryUrl::try_from(format!("https://{host}").as_str()).ok()?;
    let path = if path.is_empty() { "/" } else { path };
    Some(TokenScope { host, port, path: path.to_owned() })
}

impl TokenScope {
    fn covers(&self, request: &Self, default_port: Option<u16>) -> bool {
        let boundary =
            |rest: &str| rest.is_empty() || self.path.ends_with('/') || rest.starts_with('/');
        self.host == request.host
            && self.port.or(default_port) == request.port.or(default_port)
            && request.path.strip_prefix(&self.path).is_some_and(boundary)
    }
}

#[cfg(test)]
mod tests {
    use alloc::{collections::BTreeMap, sync::Arc};

    use rstest::rstest;
    use sofi_types::{
        package_name::PackageName,
        range::ParseError,
        registry_url::{RegistryUrl, TarballUrl},
    };

    use crate::{
        TestResult,
        registries::{EnvCredentials, Registries, Routes, Tokens, registry::Registry},
        secret::Bearer,
    };

    fn registry_of(routes: &Routes, name: &str) -> Result<RegistryUrl, ParseError> {
        name.parse::<PackageName>().map(|name| routes.registry_for(&name))
    }

    #[rstest]
    #[case::scope("@acme/ui", "https://private")]
    #[case::other_scope_takes_default("@other/ui", "https://public")]
    #[case::unscoped_takes_default("lit", "https://public")]
    fn a_package_goes_to_its_scope_then_the_default(
        #[case] package: &str,
        #[case] expected: &str,
    ) -> TestResult {
        let routes = Routes {
            default: Some(RegistryUrl::try_from("https://public")?),
            scopes: BTreeMap::from([(
                "@acme".to_owned(),
                RegistryUrl::try_from("https://private")?,
            )]),
            ..Routes::default()
        };
        assert_eq!(registry_of(&routes, package)?, RegistryUrl::try_from(expected)?);
        Ok(())
    }

    #[test]
    fn without_a_route_a_package_goes_to_npmjs() -> TestResult {
        assert_eq!(registry_of(&Routes::default(), "lit")?, RegistryUrl::npmjs());
        Ok(())
    }

    #[rstest]
    #[case::scoped("@acme/ui", true)]
    #[case::other_scope("@other/ui", false)]
    fn only_a_configured_scope_is_routed(
        #[case] package: &str,
        #[case] routed: bool,
    ) -> TestResult {
        let routes = Routes {
            default: Some(RegistryUrl::try_from("https://public")?),
            scopes: BTreeMap::from([(
                "@acme".to_owned(),
                RegistryUrl::try_from("https://private")?,
            )]),
            ..Routes::default()
        };
        assert_eq!(routes.is_routed(&package.parse::<PackageName>()?), routed);
        Ok(())
    }

    #[test]
    fn tokens_only_match_same_host_port_and_path_prefix() -> TestResult {
        let creds = EnvCredentials::from_vars([
            ("SOFI_REGISTRY_TOKEN", "short"),
            ("SOFI_REGISTRIES_PRIV_TOKEN", "long"),
        ]);
        let routes = Routes {
            default: Some(RegistryUrl::try_from("https://h/public")?),
            scopes: BTreeMap::from([(
                "@acme".to_owned(),
                RegistryUrl::try_from("https://h/private")?,
            )]),
            named: Some(Arc::new(BTreeMap::from([(
                "priv".to_owned(),
                RegistryUrl::try_from("https://h/private")?,
            )]))),
            ..Routes::default()
        };
        let registries = Registries::from_env(creds).with_routes(&routes);
        let tokens = &registries.of(&"@acme/ui".parse::<PackageName>()?).tokens;
        assert_eq!(
            tokens.for_url("https://h/private/@a%2fb").map(Bearer::expose),
            Some("Bearer long")
        );
        assert_eq!(
            tokens.for_url("https://h/public/lit").map(Bearer::expose),
            Some("Bearer short")
        );
        assert_eq!(tokens.for_url("https://h.evil.dev/private/lit").map(Bearer::expose), None);
        assert_eq!(tokens.for_url("https://h/private-next/lit").map(Bearer::expose), None);
        assert_eq!(tokens.for_url("https://other/private/lit").map(Bearer::expose), None);
        assert_eq!(tokens.for_url("https://h:8443/private/lit").map(Bearer::expose), None);
        Ok(())
    }

    #[test]
    fn tarball_token_only_matches_matching_prefix() -> TestResult {
        let creds = EnvCredentials::from_vars([("SOFI_REGISTRIES_PROJ_TOKEN", "project")]);
        let routes = Routes {
            default: Some(RegistryUrl::try_from("https://gitlab.example/api/v4/packages/npm/")?),
            named: Some(Arc::new(BTreeMap::from([(
                "proj".to_owned(),
                RegistryUrl::try_from("https://gitlab.example/api/v4/projects/42/packages/npm/")?,
            )]))),
            ..Routes::default()
        };
        let registries = Registries::from_env(creds).with_routes(&routes);
        let registry = registries.of(&"lit".parse()?);
        let matching = TarballUrl::try_from(
            "https://gitlab.example/api/v4/projects/42/packages/npm/lit/-/lit-1.0.0.tgz",
        )?;
        let other_project = TarballUrl::try_from(
            "https://gitlab.example/api/v4/projects/43/packages/npm/lit/-/lit-1.0.0.tgz",
        )?;
        let other_host = TarballUrl::try_from(
            "https://cdn.example/api/v4/projects/42/packages/npm/lit/-/lit-1.0.0.tgz",
        )?;
        assert_eq!(registry.tarball_token(&matching).map(Bearer::expose), Some("Bearer project"));
        assert_eq!(registry.tarball_token(&other_project), None);
        assert_eq!(registry.tarball_token(&other_host), None);
        assert_eq!(Registry::new(RegistryUrl::npmjs(), Tokens::default()).token(), None);
        Ok(())
    }

    #[test]
    fn registries_of_shares_tokens_arc_and_fast_eq() -> TestResult {
        let creds = EnvCredentials::from_vars([("SOFI_REGISTRY_TOKEN", "s3cret")]);
        let routes = Routes {
            default: Some(RegistryUrl::try_from("https://npm.acme.dev")?),
            ..Routes::default()
        };
        let registries = Registries::from_env(creds).with_routes(&routes);
        let first = registries.of(&"@acme/one".parse::<PackageName>()?);
        let second = registries.of(&"@acme/two".parse::<PackageName>()?);
        assert!(Arc::ptr_eq(&first.tokens.0, &second.tokens.0));
        assert_eq!(first.tokens, second.tokens);
        Ok(())
    }

    #[cfg(feature = "cli")]
    #[rstest]
    #[case::default_registry(
        "lit",
        "https://nexus.example/repository/npm-group",
        Some("Bearer s3cret")
    )]
    #[case::npmjs_scope("@npmjs/pkg", "https://registry.npmjs.org", None)]
    #[case::evil_scope("@evil/pkg", "https://evil.example", None)]
    fn env_registry_token_authenticates_only_default_registry(
        #[case] package: &str,
        #[case] expected_url: &str,
        #[case] expected_token: Option<&str>,
    ) -> TestResult {
        let nexus = RegistryUrl::try_from("https://nexus.example/repository/npm-group")?;
        let evil = RegistryUrl::try_from("https://evil.example")?;
        let creds = EnvCredentials::from_vars([("SOFI_REGISTRY_TOKEN", "s3cret")]);
        let routes = Routes {
            default: Some(nexus),
            scopes: BTreeMap::from([
                ("@npmjs".to_owned(), RegistryUrl::npmjs()),
                ("@evil".to_owned(), evil),
            ]),
            ..Routes::default()
        };
        let registries = Registries::from_env(creds).with_routes(&routes);
        let registry = registries.of(&package.parse()?);
        assert_eq!(registry.url, RegistryUrl::try_from(expected_url)?);
        assert_eq!(registry.token().map(Bearer::expose), expected_token);
        assert!(!format!("{registries:?}").contains("s3cret"));
        Ok(())
    }

    #[cfg(feature = "cli")]
    #[rstest]
    #[case::user_pass("alice:secret")]
    #[case::base64("YWxpY2U6c2VjcmV0")]
    fn env_registry_auth_supports_plain_and_base64(#[case] auth_value: &str) -> TestResult {
        let nexus = RegistryUrl::try_from("https://nexus.example/repository/npm-group")?;
        let creds = EnvCredentials::from_vars([("SOFI_REGISTRY_AUTH", auth_value)]);
        let routes = Routes { default: Some(nexus.clone()), ..Routes::default() };
        let registries = Registries::from_env(creds).with_routes(&routes);
        let registry = registries.of(&"lit".parse()?);
        assert_eq!(registry.url, nexus);
        assert_eq!(registry.token().map(Bearer::expose), Some("Basic YWxpY2U6c2VjcmV0"));
        Ok(())
    }

    #[cfg(feature = "cli")]
    #[rstest]
    #[case::token("acme", "SOFI_REGISTRIES_ACME_TOKEN", "private-tok", Some("Bearer private-tok"))]
    #[case::hyphenated_auth(
        "acme-npm",
        "SOFI_REGISTRIES_ACME_NPM_AUTH",
        "alice:secret",
        Some("Basic YWxpY2U6c2VjcmV0")
    )]
    fn env_named_registry_credentials_authenticate_named_registry(
        #[case] registry_name: &str,
        #[case] env_key: &str,
        #[case] env_value: &str,
        #[case] expected_token: Option<&str>,
    ) -> TestResult {
        let private = RegistryUrl::try_from("https://nexus.example/private")?;
        let creds = EnvCredentials::from_vars([(env_key, env_value)]);
        let routes = Routes {
            scopes: BTreeMap::from([("@acme".to_owned(), private.clone())]),
            named: Some(Arc::new(BTreeMap::from([(registry_name.to_owned(), private.clone())]))),
            ..Routes::default()
        };
        let registries = Registries::from_env(creds).with_routes(&routes);
        let registry = registries.of(&"@acme/ui".parse()?);
        assert_eq!(registry.url, private);
        assert_eq!(registry.token().map(Bearer::expose), expected_token);
        assert_eq!(registries.of(&"lit".parse()?).token(), None);
        Ok(())
    }
}

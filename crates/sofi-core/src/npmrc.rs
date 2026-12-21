//! `.npmrc`, as npm and pnpm read it: which registry serves a package and
//! which token that registry gets. The text and the variables come in as
//! values; reading them is the world's job.

mod registry;

pub use registry::Registry;

use alloc::{collections::BTreeMap, sync::Arc};

use sofi_types::{
    package_name::PackageName,
    range::ParseError,
    registry_url::RegistryUrl,
    validated::{self, NonEmptyVec, Validated},
};

use crate::{
    npmrc::registry::CertificateVerification::{Relaxed, Required},
    secret::{Bearer, Text},
};

/// Why an `.npmrc` text cannot be used.
#[derive(Debug, thiserror::Error, miette::Diagnostic)]
pub enum Error {
    /// A `${NAME}` names a variable the environment does not have.
    #[error("the variable {name} that .npmrc uses is not set")]
    #[diagnostic(code(SOFI0300), help("set {name}, or remove the .npmrc line that uses it"))]
    MissingVariable {
        /// The variable's name.
        name: String,
    },
    /// A variable reference is not closed on its line.
    #[error("unclosed variable reference in .npmrc")]
    #[diagnostic(code(SOFI0301))]
    UnclosedVariable,
    /// An invalid registry setting contained an environment variable.
    #[error("the expanded registry setting in .npmrc is not a registry URL")]
    #[diagnostic(code(SOFI0302))]
    InterpolatedUrl,
    /// `key` is the `.npmrc` key whose value is not a registry URL.
    #[error("the value of {key} in .npmrc is not a registry URL")]
    #[diagnostic(code(SOFI0303))]
    Url {
        /// The `.npmrc` key.
        key: String,
        /// Why the value is not a registry URL.
        #[source]
        #[diagnostic_source]
        source: ParseError,
    },
    /// Multiple `.npmrc` lines or variables failed validation.
    #[error("{}", crate::separated(.errors, "; "))]
    #[diagnostic(code(SOFI0304))]
    Multiple {
        /// Every problem found in `.npmrc`.
        #[related]
        errors: Vec<Error>,
    },
}

/// Which registry serves which package.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Routes {
    /// `registry=URL`.
    pub(crate) default: Option<RegistryUrl>,
    /// `@scope:registry=URL`, by `@scope`.
    pub(crate) scopes: BTreeMap<String, RegistryUrl>,
    /// TLS verification policy keyed by the exact registry URL.
    pub(crate) strict_ssl: BTreeMap<RegistryUrl, bool>,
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

    /// Whether a line routes the scope of `name`.
    fn is_routed(&self, name: &PackageName) -> bool {
        name.scope().is_some_and(|scope| self.scopes.contains_key(scope))
    }
}

/// `//host/path/:_authToken=TOKEN` tokens, by `//host/path/`.
///
/// # Examples
///
/// ```
/// # use sofi_core::npmrc::Tokens;
/// assert!(Tokens::default().for_key("//npm.acme.dev/lit.tgz").is_none());
/// ```
#[derive(Debug, Clone, Default, PartialOrd, Ord)]
pub struct Tokens(Arc<BTreeMap<TokenScope, (usize, Bearer)>>);

impl PartialEq for Tokens {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0) || self.0 == other.0
    }
}

impl Eq for Tokens {}

impl Tokens {
    /// Returns the token for the longest matching path with the same host and explicit or omitted port.
    /// A scheme-relative request with an omitted port only matches scopes with an omitted port.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_core::{npmrc::Registries, package_name::PackageName, secret::Text};
    /// # fn main() -> Result<(), Box<dyn core::error::Error>> {
    /// let config = Text::new("//localhost:443/:_authToken=example".to_owned());
    /// let registries = Registries::read(&config)?;
    /// let tokens = registries.of(&"lit".parse::<PackageName>()?).tokens;
    /// assert!(tokens.for_key("//localhost:443/lit").is_some());
    /// assert!(tokens.for_key("//localhost/lit").is_none());
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn for_key(&self, request: &str) -> Option<&Bearer> {
        self.matching(&token_scope(request)?, None)
    }

    /// Returns the token for the most specific matching registry path of a request URL.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_core::npmrc::Tokens;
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
            .max_by_key(|(scope, (line, _))| (scope.path.len(), *line))
            .map(|(_, (_, token))| token)
    }
}

/// The registries of a project, from its `.npmrc`: the routes and the tokens, as a config holds
/// them: a pure step gets a [`Registry`] per package and never the text of a token.
///
/// # Examples
///
/// ```
/// # use sofi_core::{npmrc::Registries, package_name::PackageName, secret::Text};
/// # fn main() -> Result<(), Box<dyn core::error::Error>> {
/// let text = Text::new("@acme:registry=https://npm.acme.dev\n//npm.acme.dev/:_authToken=s3cret\n".to_owned());
/// let registries = Registries::read(&text)?;
/// assert!(registries.of(&"@acme/ui".parse::<PackageName>()?).token().is_some());
/// assert!(registries.of(&"lit".parse::<PackageName>()?).token().is_none());
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[must_use = "registries do nothing until a plan resolves or fetches by them"]
pub struct Registries {
    routes: Routes,
    tokens: Tokens,
}

impl Registries {
    #[cfg(feature = "cli")]
    pub(crate) fn with_routes(self, routes: &Routes) -> Self {
        Self {
            routes: Routes {
                default: routes.default.clone().or(self.routes.default),
                scopes: self.routes.scopes.into_iter().chain(routes.scopes.clone()).collect(),
                strict_ssl: self
                    .routes
                    .strict_ssl
                    .into_iter()
                    .chain(routes.strict_ssl.clone())
                    .collect(),
            },
            ..self
        }
    }

    /// The registries of `text`, the `.npmrc` the shell brought with its
    /// referenced environment values.
    ///
    /// # Errors
    ///
    /// An unresolved or unclosed variable is an error, and a registry line
    /// without a registry URL is [`Error::Url`] or [`Error::InterpolatedUrl`].
    pub fn read(text: &Text) -> Result<Self, Error> {
        parse_all(text).map(|(routes, tokens)| Self { routes, tokens }).map_err(collapse_errors)
    }

    /// The same registries with `scope` going to `registry` as well: it adds or
    /// moves one scope and touches no token.
    pub fn scoped(self, scope: &str, registry: RegistryUrl) -> Self {
        Self { routes: self.routes.with_scope_route(scope, registry), ..self }
    }

    /// Whether a line routes the scope of `name`.
    #[must_use]
    pub fn is_routed(&self, name: &PackageName) -> bool {
        self.routes.is_routed(name)
    }

    /// Where to ask for `name`, and how: its registry and the tokens, from
    /// which the request picks by the URL it sends to.
    #[must_use]
    pub fn of(&self, name: &PackageName) -> Registry {
        let url = self.routes.registry_for(name);
        let verification = match self.routes.strict_ssl.get(&url) {
            Some(false) => Relaxed { nested: nested_tls_policies(&self.routes, &url) },
            _ => Required,
        };
        Registry { url, tokens: self.tokens.clone(), verification }
    }
}

/// Path policies inside a relaxed registry, including endpoints with default verification.
fn nested_tls_policies(routes: &Routes, parent: &RegistryUrl) -> BTreeMap<String, bool> {
    routes
        .default
        .iter()
        .chain(routes.scopes.values())
        .chain(routes.strict_ssl.keys())
        .filter(|child| {
            child.as_str().strip_prefix(parent.as_str()).is_some_and(|rest| rest.starts_with('/'))
        })
        .map(|child| {
            (child.path().to_owned(), routes.strict_ssl.get(child).copied().unwrap_or(true))
        })
        .collect()
}

struct Setting<'a> {
    key: String,
    value: &'a str,
    interpolated: bool,
}

/// `key=value` lines, without blanks, comments (`;`, `#`) and sections.
fn entries(text: &Text) -> Validated<Vec<Setting<'_>>, Error> {
    let lines = text
        .as_str()
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with([';', '#']))
        .filter_map(|line| line.split_once('='));
    validated::collect(lines.map(|(key, value)| {
        let interpolated = key.contains("${") || value.contains("${");
        interpolate_all(key.trim(), &|name| text.variable(name)).map(|key| Setting {
            key,
            value: value.trim().trim_matches('"'),
            interpolated,
        })
    }))
}

fn collapse_errors(errors: NonEmptyVec<Error>) -> Error {
    errors.try_into_single().unwrap_or_else(|errors| Error::Multiple { errors })
}

fn interpolate_all<S: AsRef<str>>(
    value: &str,
    env: &impl Fn(&str) -> Option<S>,
) -> Validated<String, Error> {
    let mut parts = value.split("${");
    let prefix = parts.next().unwrap_or_default();
    let resolved = validated::collect(parts.map(|part| {
        let (name, tail) = part
            .split_once('}')
            .filter(|(name, _)| !name.contains(['\n', '\r']))
            .ok_or(Error::UnclosedVariable)?;
        let replacement =
            env(name).ok_or_else(|| Error::MissingVariable { name: name.to_owned() })?;
        Ok((replacement, tail))
    }))?;
    Ok(core::iter::once(prefix)
        .chain(resolved.iter().flat_map(|(replacement, tail)| [replacement.as_ref(), *tail]))
        .collect())
}

/// `value` with each `${VAR}` replaced by the variable `env` knows.
///
/// # Examples
///
/// ```
/// # use sofi_core::npmrc::{interpolate, Error};
/// # fn main() -> Result<(), Error> {
/// assert_eq!(interpolate("a${X}c", &|_| Some("b".to_owned()))?, "abc");
/// # Ok(())
/// # }
/// ```
///
/// # Errors
///
/// [`Error::MissingVariable`] when `env` does not know a variable, or
/// [`Error::UnclosedVariable`] when a reference has no closing brace on its line.
pub fn interpolate(value: &str, env: &impl Fn(&str) -> Option<String>) -> Result<String, Error> {
    interpolate_all(value, env).map_err(collapse_errors)
}

fn registry_url(text: &Text, setting: &Setting<'_>) -> Validated<RegistryUrl, Error> {
    let url = interpolate_all(setting.value, &|name| text.variable(name))?;
    // Both the key and the URL parser's diagnostic can contain expanded secrets.
    match RegistryUrl::try_from(url.as_str()) {
        Ok(url) => Ok(url),
        Err(_) if setting.interpolated => Err(Error::InterpolatedUrl.into()),
        Err(source) => Err(Error::Url { key: setting.key.clone(), source }.into()),
    }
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

fn read_tokens_all(text: &Text, entries: Vec<Setting<'_>>) -> Validated<Tokens, Error> {
    let scopes: BTreeMap<_, _> = entries
        .into_iter()
        .enumerate()
        .filter_map(|(line, Setting { key, value, .. })| {
            Some((token_scope(key.strip_suffix(":_authToken")?)?, (line, value)))
        })
        .collect();
    let resolved = validated::collect(scopes.into_iter().map(|(scope, (line, value))| {
        interpolate_all(value, &|name| text.variable(name))
            .map(|token| (scope, (line, Bearer::new(format!("Bearer {token}")))))
    }))?;
    Ok(Tokens(Arc::new(resolved.into_iter().collect())))
}

/// The routes and tokens of `text`; a later line wins over an earlier one,
/// accumulating all variable and URL errors across lines.
fn parse_all(text: &Text) -> Validated<(Routes, Tokens), Error> {
    let lines = entries(text)?;
    let settings: BTreeMap<_, _> = lines.iter().map(|line| (line.key.as_str(), line)).collect();
    let default = settings.get("registry").map(|line| registry_url(text, line)).transpose();
    let scopes = validated::collect(settings.iter().filter_map(|(key, value)| {
        let scope = key.strip_suffix(":registry").filter(|scope| scope.starts_with('@'))?;
        Some(registry_url(text, value).map(|url| (scope.to_owned(), url)))
    }))
    .map(|pairs| pairs.into_iter().collect::<BTreeMap<_, _>>());
    let tokens = read_tokens_all(text, lines);
    let ((default, scopes), tokens) = validated::zip(validated::zip(default, scopes), tokens)?;
    // Only named Sofi registries may relax TLS, never npmrc strict-ssl=false.
    // Keep endpoint policies even when a Sofi scope or default supersedes the npmrc route.
    let strict_ssl =
        default.iter().chain(scopes.values()).cloned().map(|url| (url, true)).collect();
    Ok((Routes { default, scopes, strict_ssl }, tokens))
}

#[cfg(test)]
mod tests {
    use alloc::sync::Arc;

    use miette::Diagnostic as _;
    use rstest::rstest;
    use sofi_types::{
        package_name::PackageName,
        range::ParseError,
        registry_url::{RegistryUrl, TarballUrl},
    };

    use crate::{
        TestResult,
        npmrc::{
            Error, Registries, Routes, Tokens, collapse_errors, interpolate, parse_all,
            registry::Registry,
        },
        secret::Text,
    };

    fn parse(text: &str) -> Result<(Routes, Tokens), Error> {
        parse_all(&Text::new(text.to_owned())).map_err(collapse_errors)
    }

    /// The `Authorization` value `tokens` give a registry at `url`.
    fn bearer(tokens: &Tokens, url: &str) -> Result<Option<String>, ParseError> {
        let url = RegistryUrl::try_from(url)?;
        Ok(Registry::new(url, tokens.clone()).token().map(|token| token.expose().to_owned()))
    }

    /// The `Authorization` value `tokens` give a tarball at `url`.
    fn bearer_of_tarball(tokens: &Tokens, url: &str) -> Result<Option<String>, ParseError> {
        let url = TarballUrl::try_from(url)?;
        Ok(Registry::new(RegistryUrl::npmjs(), tokens.clone())
            .tarball_token(&url)
            .map(|token| token.expose().to_owned()))
    }

    fn registry_of(routes: &Routes, name: &str) -> Result<RegistryUrl, ParseError> {
        name.parse::<PackageName>().map(|name| routes.registry_for(&name))
    }

    #[rstest::fixture]
    fn npmrc_template() -> String {
        "registry=https://${HOST}\n//${HOST}/:_authToken=${TOKEN}".to_owned()
    }

    #[rstest]
    #[case::literal_reference("secret${123}")]
    #[case::literal_opening("secret${")]
    fn expanded_tokens_are_not_interpolated_again(
        npmrc_template: String,
        #[case] token: &str,
    ) -> TestResult {
        let env = |name: &str| match name {
            "HOST" => Some("h".to_owned()),
            "TOKEN" => Some(token.to_owned()),
            _ => None,
        };
        let text = Text::with_env(npmrc_template, env);
        let registry = Registries::read(&text)?.of(&"lit".parse()?);
        assert_eq!(registry.token().ok_or("missing token")?.expose(), format!("Bearer {token}"));
        Ok(())
    }

    #[rstest]
    #[case::end("${")]
    #[case::next_line("${OPEN\nregistry=${HOST}")]
    fn an_unclosed_variable_is_an_error(#[case] input: &str) {
        assert!(matches!(
            interpolate(input, &|_| Some("value".to_owned())),
            Err(Error::UnclosedVariable)
        ));
    }

    #[test]
    fn npmrc_cannot_disable_certificate_verification() -> TestResult {
        let registries = Registries::read(&Text::new(format!("{SCOPED}strict-ssl=false")))?;
        assert!(registries.of(&"lit".parse()?).strict_ssl());
        assert!(registries.of(&"@acme/ui".parse()?).strict_ssl());
        Ok(())
    }

    #[test]
    fn a_missing_variable_is_named() {
        assert_eq!(
            parse("//h/:_authToken=${NOPE}").err().map(|error| error.to_string()),
            Some("the variable NOPE that .npmrc uses is not set".to_owned())
        );
    }

    const ACME: &str = "; a comment\n# another\nregistry = https://npm.acme.dev/\n\
         @acme:registry=https://npm.acme.dev/private\n\
         //npm.acme.dev/:_authToken=s3cret\nsave-exact=true\n[section]\n";
    const SCOPED: &str = "registry=https://public/\n@acme:registry=https://private/\n";

    #[rstest]
    #[case::scope_of_the_line(ACME, "@acme/ui", "https://npm.acme.dev/private")]
    #[case::default_of_the_line(ACME, "lit", "https://npm.acme.dev")]
    #[case::later_line_wins(
        "registry=https://first/\nregistry=https://second/\n",
        "lit",
        "https://second"
    )]
    #[case::scope(SCOPED, "@acme/ui", "https://private")]
    #[case::other_scope_takes_default(SCOPED, "@other/ui", "https://public")]
    #[case::unscoped_takes_default(SCOPED, "lit", "https://public")]
    fn a_package_goes_to_its_scope_then_the_default(
        #[case] text: &str,
        #[case] package: &str,
        #[case] expected: &str,
    ) -> TestResult {
        let (routes, _) = parse(text)?;
        assert_eq!(registry_of(&routes, package)?, RegistryUrl::try_from(expected)?);
        Ok(())
    }

    #[test]
    fn without_a_line_a_package_goes_to_npmjs() -> TestResult {
        assert_eq!(registry_of(&Routes::default(), "lit")?, RegistryUrl::npmjs());
        Ok(())
    }

    #[rstest]
    #[case::scoped("@acme/ui", true)]
    #[case::other_scope("@other/ui", false)]
    fn only_a_scope_with_a_line_is_routed(
        #[case] package: &str,
        #[case] routed: bool,
    ) -> TestResult {
        let (routes, _) = parse(SCOPED)?;
        assert_eq!(routes.is_routed(&package.parse::<PackageName>()?), routed);
        Ok(())
    }

    #[rstest]
    #[case::line_of_the_file(ACME, "https://npm.acme.dev", Some("Bearer s3cret"))]
    #[case::later_line_wins(
        "//h/:_authToken=a\n//h/:_authToken=b\n",
        "https://h",
        Some("Bearer b")
    )]
    #[case::longest_key(
        "//h/:_authToken=short\n//h/private/:_authToken=long\n",
        "https://h/private/@a%2fb",
        Some("Bearer long")
    )]
    #[case::shorter_key(
        "//h/:_authToken=short\n//h/private/:_authToken=long\n",
        "https://h/lit",
        Some("Bearer short")
    )]
    #[case::lookalike_host(
        "//h/:_authToken=short\n//h/private/:_authToken=long\n",
        "https://h.evil.dev/lit",
        None
    )]
    #[case::other_host(
        "//h/:_authToken=short\n//h/private/:_authToken=long\n",
        "https://other/lit",
        None
    )]
    #[case::no_trailing_slash(
        "//npm.acme.dev:_authToken=SECRET\n",
        "https://npm.acme.dev/x.tgz",
        Some("Bearer SECRET")
    )]
    #[case::later_equivalent_port(
        "//registry.test:443/:_authToken=a\n//REGISTRY.TEST/:_authToken=b",
        "https://registry.test/p",
        Some("Bearer b")
    )]
    #[case::later_explicit_port(
        "//registry.test/:_authToken=a\n//REGISTRY.TEST:443/:_authToken=b",
        "https://registry.test/p",
        Some("Bearer b")
    )]
    #[case::overridden_configuration(
        "//registry.test/:_authToken=${OLD}\n//REGISTRY.TEST:_authToken=b",
        "https://registry.test/p",
        Some("Bearer b")
    )]
    #[case::other_port("//registry.test:_authToken=x", "https://registry.test:8443/p", None)]
    #[case::explicit_default_port(
        "//REGISTRY.TEST:443/:_authToken=x",
        "https://registry.test/p",
        Some("Bearer x")
    )]
    #[case::explicit_port("//[::1]:4873:_authToken=x", "http://[::1]:4873/p", Some("Bearer x"))]
    #[case::different_default_port("//localhost:443/:_authToken=x", "http://localhost/p", None)]
    #[case::no_trailing_slash_lookalike(
        "//npm.acme.dev:_authToken=SECRET\n",
        "https://npm.acme.dev.evil.com/x.tgz",
        None
    )]
    fn the_longest_key_of_the_host_gives_the_token(
        #[case] text: &str,
        #[case] url: &str,
        #[case] expected: Option<&str>,
    ) -> TestResult {
        let (_, tokens) = parse(text)?;
        assert_eq!(bearer(&tokens, url)?, expected.map(str::to_owned));
        Ok(())
    }

    #[test]
    fn a_scheme_relative_key_preserves_an_omitted_port() -> TestResult {
        let (_, tokens) = parse("//localhost:443/:_authToken=secure")?;
        let local = RegistryUrl::try_from("http://localhost")?;
        assert!(tokens.for_key(&local.token_key()).is_none());
        Ok(())
    }

    const GITLAB: &str = "registry=https://gitlab.example/api/v4/packages/npm/\n\
         //gitlab.example/api/v4/projects/42/packages/npm/:_authToken=project\n";

    #[rstest]
    #[case::other_port("//registry.test:_authToken=x", "https://registry.test:8443/p.tgz", None)]
    #[case::local_default_port(
        "//localhost:80/:_authToken=x",
        "http://localhost/p.tgz",
        Some("Bearer x")
    )]
    #[case::sibling_path(
        "//registry.test/p:_authToken=x",
        "https://registry.test/p:next/x.tgz",
        None
    )]
    #[case::project_path_of_a_group_registry(
        GITLAB,
        "https://gitlab.example/api/v4/projects/42/packages/npm/lit/-/lit-1.0.0.tgz",
        Some("Bearer project")
    )]
    #[case::other_project(
        GITLAB,
        "https://gitlab.example/api/v4/projects/43/packages/npm/lit/-/lit-1.0.0.tgz",
        None
    )]
    #[case::other_host(
        GITLAB,
        "https://cdn.example/api/v4/projects/42/packages/npm/lit/-/lit-1.0.0.tgz",
        None
    )]
    #[case::lookalike_host("//h/:_authToken=a\n", "https://h.evil.dev/lit.tgz", None)]
    #[case::longest_key(
        "//h/:_authToken=short\n//h/p/:_authToken=long\n",
        "https://h/p/lit.tgz",
        Some("Bearer long")
    )]
    fn a_tarball_gets_the_token_of_the_longest_key_that_prefixes_its_url(
        #[case] text: &str,
        #[case] url: &str,
        #[case] expected: Option<&str>,
    ) -> TestResult {
        let (_, tokens) = parse(text)?;
        assert_eq!(bearer_of_tarball(&tokens, url)?, expected.map(str::to_owned));
        Ok(())
    }

    #[test]
    fn registries_of_shares_tokens_arc_and_fast_eq() -> TestResult {
        let text = Text::new("//npm.acme.dev/:_authToken=s3cret\n".to_owned());
        let registries = Registries::read(&text)?;
        let first = registries.of(&"@acme/one".parse::<PackageName>()?);
        let second = registries.of(&"@acme/two".parse::<PackageName>()?);
        assert!(Arc::ptr_eq(&first.tokens.0, &second.tokens.0));
        assert_eq!(first.tokens, second.tokens);
        Ok(())
    }

    #[rstest]
    #[case::invalid_url("registry=secret", "the value of registry in .npmrc is not a registry URL")]
    #[case::expanded(
        "registry=${URL}",
        "the expanded registry setting in .npmrc is not a registry URL"
    )]
    #[case::unclosed("registry=secret${", "unclosed variable reference in .npmrc")]
    fn combined_errors_preserve_order_and_hide_values(#[case] route: &str, #[case] first: &str) {
        let text = Text::with_env(format!("{route}\n//h/:_authToken=secret${{TOKEN}}"), |name| {
            (name == "URL").then(|| "secret".to_owned())
        });
        let error = Registries::read(&text).unwrap_err();
        assert_eq!(
            error.to_string(),
            format!("{first}; the variable TOKEN that .npmrc uses is not set")
        );
    }

    #[test]
    fn invalid_expanded_registry_exposes_no_parser_diagnostic() {
        let text = Text::with_env("registry=${URL}".to_owned(), |_| Some("private".to_owned()));
        let error = Registries::read(&text).unwrap_err();
        assert_eq!(error.code().unwrap().to_string(), "SOFI0302");
        assert!(error.diagnostic_source().is_none());
        assert!(core::error::Error::source(&error).is_none());
        assert!(!error.to_string().contains("private"));
    }

    #[test]
    fn parse_all_accumulates_errors_across_routes_and_tokens() {
        let text = Text::new(
            "registry=not-a-url\n\
             @acme:registry=https://${HOST}/${PATH}\n\
             //h/:_authToken=${TOKEN}\n"
                .to_owned(),
        );
        let errors = parse_all(&text).unwrap_err().into_vec();
        assert_eq!(errors.len(), 4, "expected 4 accumulated errors, got {errors:?}");
        assert!(matches!(errors[0], Error::Url { ref key, .. } if key == "registry"));
        assert!(matches!(errors[1], Error::MissingVariable { ref name } if name == "HOST"));
        assert!(matches!(errors[2], Error::MissingVariable { ref name } if name == "PATH"));
        assert!(matches!(errors[3], Error::MissingVariable { ref name } if name == "TOKEN"));

        let combined = Registries::read(&text).unwrap_err();
        assert_eq!(combined.code().unwrap().to_string(), "SOFI0304");
        let codes = combined.related().unwrap().map(|error| error.code().unwrap().to_string());
        assert_eq!(codes.collect::<Vec<_>>(), ["SOFI0303", "SOFI0300", "SOFI0300", "SOFI0300"]);
        assert!(
            matches!(combined, Error::Multiple { errors: ref nested } if nested.len() == 4),
            "expected Error::Multiple with 4 errors, got {combined:?}"
        );
    }
}

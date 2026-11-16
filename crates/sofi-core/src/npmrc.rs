//! `.npmrc`, as npm and pnpm read it: which registry serves a package and
//! which token that registry gets. The text and the variables come in as
//! values; reading them is the world's job.

use alloc::collections::BTreeMap;
use core::fmt;

use crate::package::{PackageName, ParseError, RegistryUrl};

/// Why an `.npmrc` text cannot be used.
#[derive(Debug, thiserror::Error, miette::Diagnostic)]
pub enum Error {
    /// A `${NAME}` names a variable the environment does not have.
    #[error("the variable {name} that .npmrc uses is not set")]
    #[diagnostic(help("set {name}, or remove the .npmrc line that uses it"))]
    MissingVariable {
        /// The variable's name.
        name: String,
    },
    /// `key` is the `.npmrc` key whose value is not a registry URL.
    #[error("the value of {key} in .npmrc is not a registry URL")]
    Url {
        /// The `.npmrc` key.
        key: String,
        /// Why the value is not a registry URL.
        #[source]
        #[diagnostic_source]
        source: ParseError,
    },
}

/// A registry token; never printed.
///
/// # Examples
///
/// ```
/// # use sofi_core::npmrc::{Error, parse};
/// # fn main() -> Result<(), Error> {
/// let (_, tokens) = parse("", "//h/:_authToken=abc\n", &|_| None)?;
/// assert_eq!(format!("{:?}", tokens.for_url("https://h/x")), "Some(Token(***))");
/// # Ok(())
/// # }
/// ```
pub struct Token(String);

impl fmt::Debug for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Token(***)")
    }
}

impl Token {
    /// The `Authorization` header value.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_core::npmrc::{Error, parse};
    /// # fn main() -> Result<(), Error> {
    /// let (_, tokens) = parse("", "//h/:_authToken=abc\n", &|_| None)?;
    /// assert_eq!(tokens.for_url("https://h/x").map(|token| token.bearer()), Some("Bearer abc".to_owned()));
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn bearer(&self) -> String {
        format!("Bearer {}", self.0)
    }
}

/// Which registry serves which package.
///
/// # Examples
///
/// ```
/// # use sofi_core::{npmrc::Routes, package::{PackageName, ParseError, RegistryUrl}};
/// # fn main() -> Result<(), ParseError> {
/// let routes = Routes::default().routed("@acme", RegistryUrl::try_from("https://npm.acme.dev")?);
/// assert_eq!(routes.registry_for(&PackageName::try_from("@acme/ui")?), RegistryUrl::try_from("https://npm.acme.dev")?);
/// assert_eq!(routes.registry_for(&PackageName::try_from("lit")?), RegistryUrl::npmjs());
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Routes {
    /// `registry=URL`.
    default: Option<RegistryUrl>,
    /// `@scope:registry=URL`, by `@scope`.
    scopes: BTreeMap<String, RegistryUrl>,
}

impl Routes {
    /// The registry of a package: its scope's, else the default, else npmjs.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_core::{npmrc::Routes, package::{PackageName, ParseError, RegistryUrl}};
    /// # fn main() -> Result<(), ParseError> {
    /// let name = PackageName::try_from("lit")?;
    /// assert_eq!(Routes::default().registry_for(&name), RegistryUrl::npmjs());
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn registry_for(&self, name: &PackageName) -> RegistryUrl {
        name.scope()
            .and_then(|scope| self.scopes.get(scope))
            .or(self.default.as_ref())
            .cloned()
            .unwrap_or_else(RegistryUrl::npmjs)
    }

    /// The same routes with `scope` going to `url`.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_core::{npmrc::Routes, package::{PackageName, ParseError, RegistryUrl}};
    /// # fn main() -> Result<(), ParseError> {
    /// let routes = Routes::default().routed("@acme", RegistryUrl::try_from("https://npm.acme.dev")?);
    /// assert!(routes.is_routed(&PackageName::try_from("@acme/ui")?));
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn routed(self, scope: &str, url: RegistryUrl) -> Self {
        Self { scopes: self.scopes.into_iter().chain([(scope.to_owned(), url)]).collect(), ..self }
    }

    /// Whether a line routes the scope of `name`.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_core::{npmrc::Routes, package::{PackageName, ParseError}};
    /// # fn main() -> Result<(), ParseError> {
    /// assert!(!Routes::default().is_routed(&PackageName::try_from("@acme/ui")?));
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn is_routed(&self, name: &PackageName) -> bool {
        name.scope().is_some_and(|scope| self.scopes.contains_key(scope))
    }
}

/// `//host/path/:_authToken=TOKEN` tokens, by `//host/path/`.
///
/// # Examples
///
/// ```
/// # use sofi_core::npmrc::Tokens;
/// assert!(Tokens::default().for_url("https://h/x").is_none());
/// ```
#[derive(Debug, Default)]
pub struct Tokens(BTreeMap<String, Token>);

impl Tokens {
    /// The token of the longest `//host/path/` key that is a prefix of `url`
    /// ending at a `/` or `:`; a key names its host, so no other host gets it,
    /// even when the key lacks its trailing `/`.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_core::npmrc::{Error, parse};
    /// # fn main() -> Result<(), Error> {
    /// let (_, tokens) = parse("", "//h/:_authToken=abc\n", &|_| None)?;
    /// assert!(tokens.for_url("https://h/lit").is_some());
    /// assert!(tokens.for_url("https://h.evil.dev/lit").is_none());
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn for_url(&self, url: &str) -> Option<&Token> {
        let request = token_key(url);
        self.0
            .iter()
            .filter(|(key, _)| covers(key, &request))
            .max_by_key(|(key, _)| key.len())
            .map(|(_, token)| token)
    }
}

/// The `//host/path/` key under which `.npmrc` keeps the token of the registry
/// (or request) at `url`.
///
/// # Examples
///
/// ```
/// # use sofi_core::npmrc::token_key;
/// assert_eq!(token_key("https://npm.acme.dev/private"), "//npm.acme.dev/private/");
/// ```
#[must_use]
pub fn token_key(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    format!("//{}/", rest.trim_end_matches('/'))
}

/// `key=value` lines, without blanks, comments (`;`, `#`) and sections.
fn entries(text: &str) -> impl Iterator<Item = (String, String)> + '_ {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with([';', '#']))
        .filter_map(|line| line.split_once('='))
        .map(|(key, value)| (key.trim().to_owned(), value.trim().trim_matches('"').to_owned()))
}

/// `value` with each `${VAR}` replaced by the variable `env` knows.
fn interpolate(value: &str, env: &impl Fn(&str) -> Option<String>) -> Result<String, Error> {
    match value
        .split_once("${")
        .and_then(|(before, rest)| rest.split_once('}').map(|(name, after)| (before, name, after)))
    {
        None => Ok(value.to_owned()),
        Some((before, name, after)) => {
            let var = env(name).ok_or_else(|| Error::MissingVariable { name: name.to_owned() })?;
            Ok(format!("{before}{var}{}", interpolate(after, env)?))
        }
    }
}

/// The values of the keys `key_of` picks, interpolated and by the name it
/// returns.
fn picked(
    all: &BTreeMap<String, String>,
    key_of: impl Fn(&str) -> Option<&str>,
    env: &impl Fn(&str) -> Option<String>,
) -> Result<BTreeMap<String, String>, Error> {
    all.iter()
        .filter_map(|(key, value)| {
            key_of(key).map(|name| interpolate(value, env).map(|value| (name.to_owned(), value)))
        })
        .collect()
}

/// The registry URL of the `.npmrc` line `key=url`.
fn registry_url(key: &str, url: &str) -> Result<RegistryUrl, Error> {
    RegistryUrl::try_from(url).map_err(|source| Error::Url { key: key.to_owned(), source })
}

/// Whether the token `key` applies to the `request` key: a prefix that ends
/// at a `/` or `:`, so `//h` does not cover `//h.evil.dev/`.
fn covers(key: &str, request: &str) -> bool {
    request.strip_prefix(key).is_some_and(|rest| key.ends_with('/') || rest.starts_with(['/', ':']))
}

/// The routes and tokens of the `project` text over those of the `home` text,
/// key by key; `env` answers `${VAR}`.
///
/// # Errors
///
/// [`Error::MissingVariable`] when `env` lacks a variable a line uses, and
/// [`Error::Url`] when a registry line holds no registry URL.
///
/// # Examples
///
/// ```
/// # use sofi_core::{npmrc::{Error, parse}, package::{PackageName, ParseError, RegistryUrl}};
/// # fn main() -> Result<(), Box<dyn core::error::Error>> {
/// let (routes, _) = parse("", "registry=https://npm.acme.dev/\n", &|_| None)?;
/// assert_eq!(routes.registry_for(&PackageName::try_from("lit")?), RegistryUrl::try_from("https://npm.acme.dev")?);
/// # Ok(())
/// # }
/// ```
pub fn parse(
    home: &str,
    project: &str,
    env: &impl Fn(&str) -> Option<String>,
) -> Result<(Routes, Tokens), Error> {
    let all: BTreeMap<String, String> = entries(home).chain(entries(project)).collect();
    let default = all
        .get("registry")
        .map(|url| interpolate(url, env).and_then(|url| registry_url("registry", &url)))
        .transpose()?;
    let scopes = picked(
        &all,
        |key| key.strip_suffix(":registry").filter(|scope| scope.starts_with('@')),
        env,
    )?
    .into_iter()
    .map(|(scope, url)| registry_url(&format!("{scope}:registry"), &url).map(|url| (scope, url)))
    .collect::<Result<_, _>>()?;
    let tokens = picked(
        &all,
        |key| key.strip_suffix(":_authToken").filter(|key| key.starts_with("//")),
        env,
    )?
    .into_iter()
    .map(|(key, token)| (key, Token(token)))
    .collect();
    Ok((Routes { default, scopes }, Tokens(tokens)))
}

#[cfg(test)]
mod tests {

    use super::*;

    type TestResult = Result<(), Box<dyn core::error::Error>>;

    fn env(name: &str) -> Option<String> {
        (name == "TOKEN").then(|| "s3cret".to_owned())
    }

    /// The `Authorization` value `tokens` give a request at `url`.
    fn bearer(tokens: &Tokens, url: &str) -> Option<String> {
        tokens.for_url(url).map(Token::bearer)
    }

    fn registry_of(routes: &Routes, name: &str) -> Result<RegistryUrl, ParseError> {
        PackageName::try_from(name).map(|name| routes.registry_for(&name))
    }

    #[test]
    fn registry_lines_are_read_and_the_rest_is_ignored() -> TestResult {
        let (routes, tokens) = parse(
            "",
            "; a comment\n# another\nregistry = https://npm.acme.dev/\n\
             @acme:registry=https://npm.acme.dev/private\n\
             //npm.acme.dev/:_authToken=${TOKEN}\nsave-exact=true\n[section]\n",
            &env,
        )?;
        assert_eq!(
            registry_of(&routes, "@acme/ui")?,
            RegistryUrl::try_from("https://npm.acme.dev/private")?
        );
        assert_eq!(registry_of(&routes, "lit")?, RegistryUrl::try_from("https://npm.acme.dev")?);
        assert_eq!(bearer(&tokens, "https://npm.acme.dev/lit"), Some("Bearer s3cret".to_owned()));
        Ok(())
    }

    #[test]
    fn the_project_wins_over_home_key_by_key() -> TestResult {
        let (routes, tokens) = parse(
            "registry=https://home/\n//home/:_authToken=h\n",
            "registry=https://project/\n",
            &env,
        )?;
        assert_eq!(registry_of(&routes, "lit")?, RegistryUrl::try_from("https://project")?);
        assert_eq!(bearer(&tokens, "https://home/lit"), Some("Bearer h".to_owned()));
        Ok(())
    }

    #[test]
    fn a_missing_variable_is_named() {
        assert_eq!(
            parse("", "//h/:_authToken=${NOPE}", &env).err().map(|error| error.to_string()),
            Some("the variable NOPE that .npmrc uses is not set".to_owned())
        );
    }

    #[test]
    fn a_package_goes_to_its_scope_then_the_default_then_npmjs() -> TestResult {
        let (both, _) =
            parse("", "registry=https://public/\n@acme:registry=https://private/\n", &env)?;
        assert_eq!(registry_of(&both, "@acme/ui")?, RegistryUrl::try_from("https://private")?);
        assert_eq!(registry_of(&both, "@other/ui")?, RegistryUrl::try_from("https://public")?);
        assert_eq!(registry_of(&both, "lit")?, RegistryUrl::try_from("https://public")?);
        assert_eq!(registry_of(&Routes::default(), "lit")?, RegistryUrl::npmjs());
        assert!(both.is_routed(&PackageName::try_from("@acme/ui")?));
        assert!(!both.is_routed(&PackageName::try_from("@other/ui")?));
        Ok(())
    }

    #[test]
    fn the_longest_key_gives_the_token_and_another_host_gets_none() -> TestResult {
        let (_, tokens) = parse("", "//h/:_authToken=short\n//h/private/:_authToken=long\n", &env)?;
        assert_eq!(bearer(&tokens, "https://h/private/@a%2fb"), Some("Bearer long".to_owned()));
        assert_eq!(bearer(&tokens, "https://h/lit"), Some("Bearer short".to_owned()));
        assert_eq!(bearer(&tokens, "https://h.evil.dev/lit"), None);
        assert_eq!(bearer(&tokens, "https://other/lit"), None);
        Ok(())
    }

    #[test]
    fn a_key_without_a_trailing_slash_still_names_only_its_host() -> TestResult {
        let (_, tokens) = parse("", "//npm.acme.dev:_authToken=SECRET\n", &env)?;
        assert_eq!(bearer(&tokens, "https://npm.acme.dev/x.tgz"), Some("Bearer SECRET".to_owned()));
        assert_eq!(bearer(&tokens, "https://npm.acme.dev.evil.com/x.tgz"), None);
        Ok(())
    }

    #[test]
    fn a_token_never_shows_in_debug_output() -> TestResult {
        let (_, tokens) = parse("", "//h/:_authToken=s3cret\n", &env)?;
        assert_eq!(format!("{:?}", tokens.for_url("https://h/x")), "Some(Token(***))");
        assert_eq!(format!("{:?}", Token("s3cret".to_owned())), "Token(***)");
        Ok(())
    }
}

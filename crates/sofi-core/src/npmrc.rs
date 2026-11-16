//! `.npmrc`, as npm and pnpm read it: which registry serves a package and
//! which token that registry gets. The text and the variables come in as
//! values; reading them is the world's job.

use alloc::collections::BTreeMap;
use std::path::PathBuf;

use crate::{
    exchange::{Auth, Route},
    package::{PackageName, ParseError, RegistryUrl},
    secret::{Bearer, Text},
};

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

/// Which registry serves which package.
#[derive(Debug, Clone, Default, PartialEq)]
struct Routes {
    /// `registry=URL`.
    default: Option<RegistryUrl>,
    /// `@scope:registry=URL`, by `@scope`.
    scopes: BTreeMap<String, RegistryUrl>,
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
    fn routed(self, scope: &str, url: RegistryUrl) -> Self {
        Self { scopes: self.scopes.into_iter().chain([(scope.to_owned(), url)]).collect(), ..self }
    }

    /// Whether a line routes the scope of `name`.
    fn is_routed(&self, name: &PackageName) -> bool {
        name.scope().is_some_and(|scope| self.scopes.contains_key(scope))
    }
}

/// A value that can be followed by `.routes()`: it names the directory whose
/// `.npmrc` routes its packages.
#[diagnostic::on_unimplemented(
    message = "`routes` needs a value that holds the config: `{Self}` holds none",
    label = "no `.npmrc` is beside this",
    note = "call `.routes()` on a `Config`, a `(Config, flags)` pair, or a struct of yours with `impl plan::Roots`; put the pure step that drops the config after `.routes()`"
)]
pub trait Beside {
    /// The directory of the `.npmrc`.
    fn dir(&self) -> PathBuf;
}

/// `//host/path/:_authToken=TOKEN` tokens, by `//host/path/`.
#[derive(Debug, Default)]
struct Tokens(BTreeMap<String, Bearer>);

impl Tokens {
    /// The token of the longest `//host/path/` key that is a prefix of the
    /// registry's key ending at a `/` or `:`; a key names its host, so no other
    /// host gets it, even when the key lacks its trailing `/`.
    fn for_url(&self, registry: &RegistryUrl) -> Option<&Bearer> {
        let request = registry.token_key();
        self.0
            .iter()
            .filter(|(key, _)| covers(key, &request))
            .max_by_key(|(key, _)| key.len())
            .map(|(_, token)| token)
    }
}

/// The routes of a project and the tokens its `.npmrc` names, as a plan holds
/// them: a pure step gets a [`Route`] per package and never the text of a token.
///
/// # Examples
///
/// ```
/// # use sofi_core::{exchange::Auth, npmrc::Routing, package::PackageName, secret::Text};
/// # fn main() -> Result<(), Box<dyn core::error::Error>> {
/// let text = Text::new("@acme:registry=https://npm.acme.dev\n//npm.acme.dev/:_authToken=s3cret\n".to_owned());
/// let routing = Routing::read(&text)?;
/// assert!(matches!(routing.of(&PackageName::try_from("@acme/ui")?).auth, Auth::Bearer(_)));
/// assert_eq!(routing.of(&PackageName::try_from("lit")?).auth, Auth::Anonymous);
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Default)]
#[must_use = "routing does nothing until a plan resolves or fetches by it"]
pub struct Routing {
    routes: Routes,
    tokens: Tokens,
}

impl Routing {
    /// The routing of `text`, the `.npmrc` the shell brought with its
    /// variables filled.
    ///
    /// # Errors
    ///
    /// A `${NAME}` left in the text is a missing variable, and a registry line
    /// without a registry URL is [`Error::Url`].
    pub fn read(text: &Text) -> Result<Self, Error> {
        parse(text.as_str()).map(|(routes, tokens)| Self { routes, tokens })
    }

    /// The same routing with `scope` going to `registry` as well: it adds or
    /// moves one scope and touches no token.
    pub fn scoped(self, scope: &str, registry: RegistryUrl) -> Self {
        Self { routes: self.routes.routed(scope, registry), ..self }
    }

    /// Whether a line routes the scope of `name`.
    #[must_use]
    pub fn is_routed(&self, name: &PackageName) -> bool {
        self.routes.is_routed(name)
    }

    /// Where to ask for `name`, and how: its registry and that registry's token.
    #[must_use]
    pub fn of(&self, name: &PackageName) -> Route {
        let registry = self.routes.registry_for(name);
        let auth = self
            .tokens
            .for_url(&registry)
            .map(|token| Auth::Bearer(token.clone()))
            .unwrap_or(Auth::Anonymous);
        Route { registry, auth }
    }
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
/// [`Error::MissingVariable`] when `env` does not know a variable.
pub fn interpolate(value: &str, env: &impl Fn(&str) -> Option<String>) -> Result<String, Error> {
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
/// returns; a `${VAR}` still in the text is a missing variable.
fn picked(
    all: &BTreeMap<String, String>,
    key_of: impl Fn(&str) -> Option<&str>,
) -> Result<BTreeMap<String, String>, Error> {
    all.iter()
        .filter_map(|(key, value)| {
            key_of(key)
                .map(|name| interpolate(value, &|_| None).map(|value| (name.to_owned(), value)))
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

/// The routes and tokens of `text`; a later line wins over an earlier one.
fn parse(text: &str) -> Result<(Routes, Tokens), Error> {
    let all: BTreeMap<String, String> = entries(text).collect();
    let default = all
        .get("registry")
        .map(|url| interpolate(url, &|_| None).and_then(|url| registry_url("registry", &url)))
        .transpose()?;
    let scopes =
        picked(&all, |key| key.strip_suffix(":registry").filter(|scope| scope.starts_with('@')))?
            .into_iter()
            .map(|(scope, url)| {
                registry_url(&format!("{scope}:registry"), &url).map(|url| (scope, url))
            })
            .collect::<Result<_, _>>()?;
    let tokens =
        picked(&all, |key| key.strip_suffix(":_authToken").filter(|key| key.starts_with("//")))?
            .into_iter()
            .map(|(key, token)| (key, Bearer::new(format!("Bearer {token}"))))
            .collect();
    Ok((Routes { default, scopes }, Tokens(tokens)))
}

#[cfg(test)]
mod tests {

    use super::*;

    type TestResult = Result<(), Box<dyn core::error::Error>>;

    /// The `Authorization` value `tokens` give a registry at `url`.
    fn bearer(tokens: &Tokens, url: &str) -> Result<Option<String>, ParseError> {
        RegistryUrl::try_from(url)
            .map(|url| tokens.for_url(&url).map(|token| token.expose().to_owned()))
    }

    fn registry_of(routes: &Routes, name: &str) -> Result<RegistryUrl, ParseError> {
        PackageName::try_from(name).map(|name| routes.registry_for(&name))
    }

    #[test]
    fn registry_lines_are_read_and_the_rest_is_ignored() -> TestResult {
        let (routes, tokens) = parse(
            "; a comment\n# another\nregistry = https://npm.acme.dev/\n\
             @acme:registry=https://npm.acme.dev/private\n\
             //npm.acme.dev/:_authToken=s3cret\nsave-exact=true\n[section]\n",
        )?;
        assert_eq!(
            registry_of(&routes, "@acme/ui")?,
            RegistryUrl::try_from("https://npm.acme.dev/private")?
        );
        assert_eq!(registry_of(&routes, "lit")?, RegistryUrl::try_from("https://npm.acme.dev")?);
        assert_eq!(bearer(&tokens, "https://npm.acme.dev")?, Some("Bearer s3cret".to_owned()));
        Ok(())
    }

    #[test]
    fn a_later_line_wins_over_an_earlier_one() -> TestResult {
        let (routes, tokens) = parse(
            "registry=https://first/\nregistry=https://second/\n//h/:_authToken=a\n//h/:_authToken=b\n",
        )?;
        assert_eq!(registry_of(&routes, "lit")?, RegistryUrl::try_from("https://second")?);
        assert_eq!(bearer(&tokens, "https://h")?, Some("Bearer b".to_owned()));
        Ok(())
    }

    #[test]
    fn a_missing_variable_is_named() {
        assert_eq!(
            parse("//h/:_authToken=${NOPE}").err().map(|error| error.to_string()),
            Some("the variable NOPE that .npmrc uses is not set".to_owned())
        );
    }

    #[test]
    fn a_package_goes_to_its_scope_then_the_default_then_npmjs() -> TestResult {
        let (both, _) = parse("registry=https://public/\n@acme:registry=https://private/\n")?;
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
        let (_, tokens) = parse("//h/:_authToken=short\n//h/private/:_authToken=long\n")?;
        assert_eq!(bearer(&tokens, "https://h/private/@a%2fb")?, Some("Bearer long".to_owned()));
        assert_eq!(bearer(&tokens, "https://h/lit")?, Some("Bearer short".to_owned()));
        assert_eq!(bearer(&tokens, "https://h.evil.dev/lit")?, None);
        assert_eq!(bearer(&tokens, "https://other/lit")?, None);
        Ok(())
    }

    #[test]
    fn a_key_without_a_trailing_slash_still_names_only_its_host() -> TestResult {
        let (_, tokens) = parse("//npm.acme.dev:_authToken=SECRET\n")?;
        assert_eq!(
            bearer(&tokens, "https://npm.acme.dev/x.tgz")?,
            Some("Bearer SECRET".to_owned())
        );
        assert_eq!(bearer(&tokens, "https://npm.acme.dev.evil.com/x.tgz")?, None);
        Ok(())
    }
}

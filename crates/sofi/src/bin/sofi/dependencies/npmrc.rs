//! `.npmrc`, as npm and pnpm read it: which registry serves a package and
//! which token that registry gets.

use std::{
    collections::BTreeMap,
    io::ErrorKind,
    path::{Path, PathBuf},
};

use super::registry::{self, Packument, Registry};

/// Where packages come from when no `.npmrc` line says otherwise.
const NPMJS: &str = "https://registry.npmjs.org/";

#[derive(Debug, thiserror::Error)]
pub(crate) enum Error {
    #[error("{}: {message}", path.display())]
    Unreadable { path: PathBuf, message: String },
    #[error("the environment variable {name}, used by an .npmrc line, is not set")]
    MissingVariable { name: String },
}

/// The registry lines of the project `.npmrc` over those of `~/.npmrc`; other
/// keys are ignored.
#[derive(Debug, Default)]
pub(crate) struct Npmrc {
    /// `registry=URL`.
    registry: Option<String>,
    /// `@scope:registry=URL`, by `@scope`.
    scopes: BTreeMap<String, String>,
    /// `//host/path/:_authToken=TOKEN`, by `//host/path/`.
    tokens: BTreeMap<String, String>,
}

/// The `//host/path/` key under which `.npmrc` keeps the token of the registry
/// (or request) at `url`.
pub(crate) fn token_key(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    format!("//{}/", rest.trim_end_matches('/'))
}

/// The scope (`@acme`) of a package name, if it has one.
pub(crate) fn scope(name: &str) -> Option<&str> {
    name.split_once('/').map(|(scope, _)| scope).filter(|scope| scope.starts_with('@'))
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

/// Whether the token `key` applies to the `request` key: a prefix that ends
/// at a `/` or `:`, so `//h` does not cover `//h.evil.dev/`.
fn covers(key: &str, request: &str) -> bool {
    request.strip_prefix(key).is_some_and(|rest| key.ends_with('/') || rest.starts_with(['/', ':']))
}

/// The text of the file at `path`; a missing file is an empty one.
pub(crate) fn read(path: &Path) -> Result<String, Error> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(text),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(String::new()),
        Err(error) => Err(Error::Unreadable { path: path.to_owned(), message: error.to_string() }),
    }
}

impl Npmrc {
    /// The `.npmrc` of `project` over the one of `home`; a missing file is an
    /// empty one. `env` answers `${VAR}`.
    pub(crate) fn load(
        project: &Path,
        home: Option<&Path>,
        env: &impl Fn(&str) -> Option<String>,
    ) -> Result<Self, Error> {
        let home_text =
            home.map(|home| read(&home.join(".npmrc"))).transpose()?.unwrap_or_default();
        Self::parse(&home_text, &read(&project.join(".npmrc"))?, env)
    }

    /// The lines of `project` win over those of `home`, key by key.
    fn parse(
        home: &str,
        project: &str,
        env: &impl Fn(&str) -> Option<String>,
    ) -> Result<Self, Error> {
        let all: BTreeMap<String, String> = entries(home).chain(entries(project)).collect();
        Ok(Self {
            registry: all.get("registry").map(|url| interpolate(url, env)).transpose()?,
            scopes: picked(
                &all,
                |key| key.strip_suffix(":registry").filter(|scope| scope.starts_with('@')),
                env,
            )?,
            tokens: picked(
                &all,
                |key| key.strip_suffix(":_authToken").filter(|key| key.starts_with("//")),
                env,
            )?,
        })
    }

    /// The same routes with `scope` going to `url`.
    pub(crate) fn routed(self, scope: &str, url: &str) -> Self {
        Self {
            scopes: self.scopes.into_iter().chain([(scope.to_owned(), url.to_owned())]).collect(),
            ..self
        }
    }

    /// The registry of a package: its scope's, else the default, else npmjs.
    fn registry_for(&self, name: &str) -> &str {
        scope(name)
            .and_then(|scope| self.scopes.get(scope))
            .or(self.registry.as_ref())
            .map_or(NPMJS, String::as_str)
    }

    /// The token of the longest `//host/path/` key that is a prefix of
    /// `request_url` ending at a `/` or `:`; a key names its host, so no other
    /// host gets it, even when the key lacks its trailing `/`.
    pub(crate) fn token_for(&self, request_url: &str) -> Option<&str> {
        let request = token_key(request_url);
        self.tokens
            .iter()
            .filter(|(key, _)| covers(key, &request))
            .max_by_key(|(key, _)| key.len())
            .map(|(_, token)| token.as_str())
    }

    /// The packument of `name` from the registry `.npmrc` routes it to, with
    /// that registry's token.
    pub(crate) fn packument(&self, name: &str) -> Result<Packument, registry::Error> {
        let url = self.registry_for(name);
        let token = self.token_for(&format!("{}/{name}", url.trim_end_matches('/')));
        let unrouted = scope(name).filter(|scope| !self.scopes.contains_key(*scope));
        Registry::new(url, token.map(str::to_owned)).packument(name).map_err(|error| match unrouted
        {
            Some(scope) => error.unrouted(scope),
            None => error,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn env(name: &str) -> Option<String> {
        (name == "TOKEN").then(|| "s3cret".to_owned())
    }

    #[test]
    fn registry_lines_are_read_and_the_rest_is_ignored() -> TestResult {
        let npmrc = Npmrc::parse(
            "",
            "; a comment\n# another\nregistry = https://npm.acme.dev/\n\
             @acme:registry=https://npm.acme.dev/private\n\
             //npm.acme.dev/:_authToken=${TOKEN}\nsave-exact=true\n[section]\n",
            &env,
        )?;
        assert_eq!(npmrc.registry.as_deref(), Some("https://npm.acme.dev/"));
        assert_eq!(
            npmrc.scopes.get("@acme").map(String::as_str),
            Some("https://npm.acme.dev/private")
        );
        assert_eq!(npmrc.tokens.get("//npm.acme.dev/").map(String::as_str), Some("s3cret"));
        Ok(())
    }

    #[test]
    fn the_project_wins_over_home_key_by_key() -> TestResult {
        let npmrc = Npmrc::parse(
            "registry=https://home/\n//home/:_authToken=h\n",
            "registry=https://project/\n",
            &env,
        )?;
        assert_eq!(npmrc.registry_for("lit"), "https://project/");
        assert_eq!(npmrc.token_for("https://home/lit"), Some("h"));
        Ok(())
    }

    #[test]
    fn a_missing_variable_is_named() {
        let error = Npmrc::parse("", "//h/:_authToken=${NOPE}", &env).err();
        assert_eq!(
            error.map(|error| error.to_string()).as_deref(),
            Some("the environment variable NOPE, used by an .npmrc line, is not set")
        );
    }

    #[test]
    fn a_package_goes_to_its_scope_then_the_default_then_npmjs() -> TestResult {
        let both =
            Npmrc::parse("", "registry=https://public/\n@acme:registry=https://private/\n", &env)?;
        assert_eq!(both.registry_for("@acme/ui"), "https://private/");
        assert_eq!(both.registry_for("@other/ui"), "https://public/");
        assert_eq!(both.registry_for("lit"), "https://public/");
        assert_eq!(Npmrc::default().registry_for("lit"), NPMJS);
        Ok(())
    }

    #[test]
    fn the_longest_key_gives_the_token_and_another_host_gets_none() -> TestResult {
        let npmrc =
            Npmrc::parse("", "//h/:_authToken=short\n//h/private/:_authToken=long\n", &env)?;
        assert_eq!(npmrc.token_for("https://h/private/@a%2fb"), Some("long"));
        assert_eq!(npmrc.token_for("https://h/lit"), Some("short"));
        assert_eq!(npmrc.token_for("https://h.evil.dev/lit"), None);
        assert_eq!(npmrc.token_for("https://other/lit"), None);
        Ok(())
    }

    #[test]
    fn a_key_without_a_trailing_slash_still_names_only_its_host() -> TestResult {
        let npmrc = Npmrc::parse("", "//npm.acme.dev:_authToken=SECRET\n", &env)?;
        assert_eq!(npmrc.token_for("https://npm.acme.dev/x.tgz"), Some("SECRET"));
        assert_eq!(npmrc.token_for("https://npm.acme.dev.evil.com/x.tgz"), None);
        Ok(())
    }
}

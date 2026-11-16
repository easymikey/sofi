//! `.npmrc` as the binary meets it: the parsing is in `sofi_core::npmrc`; what
//! is left is the error of reading the file and the advice for the errors.

use std::path::PathBuf;

pub(crate) use sofi_core::npmrc::{Routes, Tokens, token_key};

use super::program::IoCause;

#[derive(Debug, thiserror::Error, miette::Diagnostic)]
pub(crate) enum Error {
    #[error("cannot read {}", path.display())]
    Unreadable {
        path: PathBuf,
        #[source]
        cause: IoCause,
    },
    #[error(transparent)]
    #[diagnostic(transparent)]
    Parse(#[from] sofi_core::npmrc::Error),
}

/// The routes and tokens of the `project` text over those of the `home` text;
/// `env` answers `${VAR}`.
pub(crate) fn parse(
    home: &str,
    project: &str,
    env: &impl Fn(&str) -> Option<String>,
) -> Result<(Routes, Tokens), Error> {
    Ok(sofi_core::npmrc::parse(home, project, env)?)
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::*;
    use crate::render::words;

    /// The text lines the user reads for the failure of `parse` on `project`.
    fn printed(project: &str) -> Option<Vec<String>> {
        parse("", project, &|name| (name == "TOKEN").then(|| "s3cret".to_owned()))
            .err()
            .map(|error| words(&error))
    }

    #[test]
    fn a_missing_variable_is_named() {
        assert_eq!(
            printed("//h/:_authToken=${NOPE}"),
            Some(vec![
                "the variable NOPE that .npmrc uses is not set".to_owned(),
                "help: set NOPE, or remove the .npmrc line that uses it".to_owned(),
            ])
        );
    }

    #[rstest]
    #[case::user("https://me:pw@npm.acme.dev/", &[
        "the URL https://npm.acme.dev/ carries a user name or password",
        "help: remove the user name and password, and put a token in .npmrc",
    ])]
    #[case::no_scheme("npm.acme.dev", &[
        "npm.acme.dev is not an https URL",
        "help: start the URL with https, as in https://npm.acme.dev",
    ])]
    #[case::plain_http("http://npm.acme.dev", &[
        "http://npm.acme.dev would send the token unencrypted",
        "help: use https, or http only for localhost, 127.0.0.1 or [::1]",
    ])]
    fn a_registry_that_is_not_one_is_refused(#[case] url: &str, #[case] rest: &[&str]) {
        let expected = ["the value of @acme:registry in .npmrc is not a registry URL"]
            .into_iter()
            .chain(rest.iter().copied())
            .map(str::to_owned)
            .collect::<Vec<_>>();
        assert_eq!(printed(&format!("@acme:registry={url}\n")), Some(expected));
    }
}

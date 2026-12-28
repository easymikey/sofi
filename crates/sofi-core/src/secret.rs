//! Redacted registry credentials.
//!
//! `Debug` prints `<hidden>`. Only the shell needs [`Bearer::expose`].

use alloc::collections::BTreeMap;
use core::fmt;

/// A value whose `Debug` output is redacted as `<hidden>`.
///
/// # Examples
///
/// ```
/// # use sofi_core::secret::Secret;
/// let s = Secret::new("s3cret");
/// assert_eq!(format!("{s:?}"), "Secret(<hidden>)");
/// assert_eq!(*s.expose(), "s3cret");
/// ```
#[derive(Clone, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Secret<T>(T);

impl<T> Secret<T> {
    /// Wraps `value` so `Debug` hides it.
    #[must_use]
    pub const fn new(value: T) -> Self {
        Self(value)
    }

    /// Returns a reference to the underlying secret value.
    #[must_use]
    pub const fn expose(&self) -> &T {
        &self.0
    }
}

impl<T> From<T> for Secret<T> {
    fn from(value: T) -> Self {
        Self::new(value)
    }
}

impl<T> fmt::Debug for Secret<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Secret").field(&format_args!("<hidden>")).finish()
    }
}

/// The text of `.npmrc` files as the world read them: it may hold tokens, so
/// `Debug` hides it.
///
/// # Examples
///
/// ```
/// # use sofi_core::secret::Text;
/// let text = Text::new("//h/:_authToken=s3cret\n".to_owned());
/// assert_eq!(format!("{text:?}"), "Text { raw: Secret(<hidden>), variables: Secret(<hidden>) }");
/// assert_eq!(text.as_str(), "//h/:_authToken=s3cret\n");
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Text {
    raw: Secret<String>,
    variables: Secret<BTreeMap<String, String>>,
}

impl Text {
    /// The text as read.
    #[must_use]
    pub const fn new(text: String) -> Self {
        Self { raw: Secret::new(text), variables: Secret::new(BTreeMap::new()) }
    }

    /// Capture only the variables mentioned in the file. Keep their contents
    /// separate so a token cannot introduce more variables or config lines.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_core::secret::Text;
    /// let text = Text::with_env("//h/:_authToken=${TOKEN}".into(), |_| Some("secret".into()));
    /// assert_eq!(format!("{text:?}"), "Text { raw: Secret(<hidden>), variables: Secret(<hidden>) }");
    /// ```
    #[must_use]
    pub fn with_env(raw: String, env: impl Fn(&str) -> Option<String>) -> Self {
        let variables = default_sofi_env_vars(&env)
            .into_iter()
            .chain(
                raw.lines()
                    .flat_map(|line| line.split("${").skip(1))
                    .filter_map(|part| part.split_once('}'))
                    .filter(|(name, _)| !name.contains('\0'))
                    .filter_map(|(name, _)| env(name).map(|value| (name.to_owned(), value))),
            )
            .collect();
        Self { raw: Secret::new(raw), variables: Secret::new(variables) }
    }

    /// Returns `self` with additional redacted environment variables merged in.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_core::secret::Text;
    /// let text = Text::new(String::new()).with_variables([("SOFI_REGISTRY_TOKEN".into(), "s3cret".into())]);
    /// assert_eq!(format!("{text:?}"), "Text { raw: Secret(<hidden>), variables: Secret(<hidden>) }");
    /// ```
    #[must_use]
    pub fn with_variables(self, extra: impl IntoIterator<Item = (String, String)>) -> Self {
        let variables = self.variables.0.into_iter().chain(extra).collect();
        Self { raw: self.raw, variables: Secret::new(variables) }
    }

    pub(crate) fn variable(&self, name: &str) -> Option<&str> {
        self.variables.expose().get(name).map(String::as_str)
    }

    pub(crate) fn sofi_env_credentials(&self) -> impl Iterator<Item = (&str, &str)> {
        self.variables
            .expose()
            .iter()
            .filter(|(key, _)| is_sofi_credential_key(key))
            .map(|(key, value)| (key.as_str(), value.as_str()))
    }

    /// The text, for `Registries::read`, which keeps its tokens sealed.
    #[must_use]
    pub fn as_str(&self) -> &str {
        self.raw.expose()
    }
}

fn default_sofi_env_vars(env: &impl Fn(&str) -> Option<String>) -> Vec<(String, String)> {
    ["SOFI_REGISTRY_TOKEN", "SOFI_REGISTRY_AUTH"]
        .into_iter()
        .filter_map(|name| non_empty_env_pair(name, env(name)))
        .collect()
}

fn non_empty_env_pair(name: &str, value: Option<String>) -> Option<(String, String)> {
    let raw = value?;
    let trimmed = raw.trim();
    (!trimmed.is_empty()).then(|| (name.to_owned(), trimmed.to_owned()))
}

fn is_sofi_credential_key(key: &str) -> bool {
    key == "SOFI_REGISTRY_TOKEN"
        || key == "SOFI_REGISTRY_AUTH"
        || key.starts_with("SOFI_REGISTRIES_")
}

/// The `Authorization` header value of a registry token. `Debug` hides the token.
///
/// # Examples
///
/// ```
/// # use sofi_core::secret::Bearer;
/// let bearer = Bearer::new("Bearer s3cret".to_owned());
/// assert_eq!(format!("{bearer:?}"), "Bearer(Secret(<hidden>))");
/// assert_eq!(bearer.expose(), "Bearer s3cret");
/// ```
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Bearer(Secret<String>);

impl Bearer {
    /// The header value, `Bearer ` and the token.
    #[must_use]
    pub const fn new(text: String) -> Self {
        Self(Secret::new(text))
    }

    /// The header value itself, for the request.
    #[must_use]
    pub fn expose(&self) -> &str {
        self.0.expose()
    }
}

#[cfg(test)]
mod tests {
    use crate::secret::{Bearer, Secret, Text};

    #[test]
    fn a_token_never_prints() {
        let secret = Secret::new("s3cret");
        let text = Text::new("//npm.acme.dev/:_authToken=s3cret\n@acme:registry=x".to_owned())
            .with_variables([("SOFI_REGISTRY_TOKEN".to_owned(), "s3cret".to_owned())]);
        let bearer = Bearer::new("Bearer s3cret".to_owned());
        let shown = format!("{secret:?} {secret:#?} {text:?} {text:#?} {bearer:?} {bearer:#?}");
        assert!(!shown.contains("s3cret"), "{shown}");
        assert!(shown.contains("Secret(<hidden>)"), "{shown}");
    }
}

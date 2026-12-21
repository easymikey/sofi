//! Text that must not be shown. A token prints as `<token>`; the pure side
//! never needs its text, so only the world calls [`Bearer::expose`].

use alloc::collections::BTreeMap;
use core::fmt;

/// The text of `.npmrc` files as the world read them: it may hold tokens, so
/// `Debug` hides it.
///
/// # Examples
///
/// ```
/// # use sofi_core::secret::Text;
/// let text = Text::new("//h/:_authToken=s3cret\n".to_owned());
/// assert_eq!(format!("{text:?}"), "Text(<hidden>)");
/// assert_eq!(text.as_str(), "//h/:_authToken=s3cret\n");
/// ```
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Text {
    raw: String,
    variables: BTreeMap<String, String>,
}

impl Text {
    /// The text as read.
    #[must_use]
    pub const fn new(text: String) -> Self {
        Self { raw: text, variables: BTreeMap::new() }
    }

    /// Capture only the variables mentioned in the file. Keep their contents
    /// separate so a token cannot introduce more variables or config lines.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_core::secret::Text;
    /// let text = Text::with_env("//h/:_authToken=${TOKEN}".into(), |_| Some("secret".into()));
    /// assert_eq!(format!("{text:?}"), "Text(<hidden>)");
    /// ```
    #[must_use]
    pub fn with_env(raw: String, env: impl Fn(&str) -> Option<String>) -> Self {
        let variables = raw
            .lines()
            .flat_map(|line| line.split("${").skip(1))
            .filter_map(|part| part.split_once('}'))
            .filter(|(name, _)| !name.contains('\0'))
            .filter_map(|(name, _)| env(name).map(|value| (name.to_owned(), value)))
            .collect();
        Self { raw, variables }
    }

    pub(crate) fn variable(&self, name: &str) -> Option<&str> {
        self.variables.get(name).map(String::as_str)
    }

    /// The text, for `Registries::read`, which keeps its tokens sealed.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.raw
    }
}

impl fmt::Debug for Text {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Text(<hidden>)")
    }
}

/// The `Authorization` header value of a registry token. `Debug` and
/// `Display` print `<token>`.
///
/// # Examples
///
/// ```
/// # use sofi_core::secret::Bearer;
/// let bearer = Bearer::new("Bearer s3cret".to_owned());
/// assert_eq!(bearer.to_string(), "<token>");
/// assert_eq!(bearer.expose(), "Bearer s3cret");
/// ```
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Bearer(String);

impl Bearer {
    /// The header value, `Bearer ` and the token.
    #[must_use]
    pub const fn new(text: String) -> Self {
        Self(text)
    }

    /// The header value itself, for the request.
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Bearer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<token>")
    }
}

impl fmt::Display for Bearer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<token>")
    }
}

#[cfg(test)]
mod tests {
    use crate::secret::{Bearer, Text};

    #[test]
    fn a_token_never_prints() {
        let text = Text::new("//npm.acme.dev/:_authToken=s3cret\n@acme:registry=x".to_owned());
        let bearer = Bearer::new("Bearer s3cret".to_owned());
        let shown = format!("{text:?} {bearer:?} {bearer}");
        assert!(!shown.contains("s3cret"), "{shown}");
        assert!(shown.contains("<token>"), "{shown}");
    }
}

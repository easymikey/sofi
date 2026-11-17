//! Text that must not be shown. A token prints as `<token>`; the pure side
//! never needs its text, so only the world calls [`Bearer::expose`].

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
pub struct Text(String);

impl Text {
    /// The text as read.
    #[must_use]
    pub const fn new(text: String) -> Self {
        Self(text)
    }

    /// The text, for `Registries::read`, which keeps its tokens sealed.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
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
    use super::*;

    #[test]
    fn a_token_never_prints() {
        let text = Text::new("//npm.acme.dev/:_authToken=s3cret\n@acme:registry=x".to_owned());
        let bearer = Bearer::new("Bearer s3cret".to_owned());
        let shown = format!("{text:?} {bearer:?} {bearer}");
        assert!(!shown.contains("s3cret"), "{shown}");
        assert!(shown.contains("<token>"), "{shown}");
    }
}

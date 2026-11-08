//! The tag of a custom element, parsed once.

use std::{borrow::Borrow, fmt, str::FromStr};

/// The tag of a custom element: starts with a lower-case ASCII letter,
/// contains a hyphen and holds no upper-case letter or white space.
///
/// Parsed with [`FromStr`], so a function that takes a `TagName` never checks
/// the text again.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize)]
#[serde(transparent)]
pub struct TagName(String);

/// The text is not a custom element name.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0:?} is not a custom element name")]
pub struct InvalidTagName(String);

impl FromStr for TagName {
    type Err = InvalidTagName;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let valid = text.starts_with(|c: char| c.is_ascii_lowercase())
            && text.contains('-')
            && !text.chars().any(|c| c.is_uppercase() || c.is_whitespace());
        if valid {
            Ok(Self(text.to_owned()))
        } else {
            Err(InvalidTagName(text.to_owned()))
        }
    }
}

impl TagName {
    /// The tag as written in the manifest.
    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for TagName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl AsRef<str> for TagName {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl Borrow<str> for TagName {
    fn borrow(&self) -> &str {
        &self.0
    }
}

impl From<TagName> for String {
    fn from(tag: TagName) -> Self {
        tag.0
    }
}

/// A string literal, as `quote!` writes a `String`.
impl quote::ToTokens for TagName {
    fn to_tokens(&self, tokens: &mut proc_macro2::TokenStream) {
        quote::ToTokens::to_tokens(&self.0, tokens);
    }
}

#[cfg(test)]
mod tests {
    use super::TagName;

    #[test]
    fn parse_keeps_custom_element_names() {
        assert_eq!(
            "sl-button".parse::<TagName>().map(String::from),
            Ok("sl-button".to_owned())
        );
        assert!("x-\"c".parse::<TagName>().is_ok());
    }

    #[test]
    fn parse_error_names_the_text() {
        assert_eq!(
            "button"
                .parse::<TagName>()
                .map_err(|error| error.to_string()),
            Err("\"button\" is not a custom element name".to_owned())
        );
    }

    #[test]
    fn parse_rejects_what_is_no_custom_element_name() {
        assert!(
            ["", "button", "-a", "Sl-button", "sl-Button", "sl- b", "1-a"]
                .into_iter()
                .all(|text| text.parse::<TagName>().is_err())
        );
    }
}

//! The tag of a custom element, parsed once.

use std::{borrow::Borrow, fmt, str::FromStr};

/// The tag of a custom element, the HTML custom element name: a lower-case
/// ASCII letter, then lower-case letters, digits, `-`, `.`, `_` or the
/// non-ASCII letters the standard allows, with at least one `-`. Nothing else
/// can reach the `view!`, `rsx!` or `html!` macro a port writes the tag into.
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
            && text.chars().all(is_tag_char);
        if valid {
            Ok(Self(text.to_owned()))
        } else {
            Err(InvalidTagName(text.to_owned()))
        }
    }
}

/// Whether `c` may follow the first letter of a tag.
/// `PCENChar` of the HTML standard: its only ASCII characters are these, so no
/// quote, brace, `!` or `/` can reach a macro.
pub(crate) fn is_tag_char(c: char) -> bool {
    c.is_ascii_lowercase()
        || c.is_ascii_digit()
        || matches!(
            c,
            '-' | '.'
                | '_'
                | '\u{B7}'
                | '\u{C0}'..='\u{D6}'
                | '\u{D8}'..='\u{F6}'
                | '\u{F8}'..='\u{37D}'
                | '\u{37F}'..='\u{1FFF}'
                | '\u{200C}'..='\u{200D}'
                | '\u{203F}'..='\u{2040}'
                | '\u{2070}'..='\u{218F}'
                | '\u{2C00}'..='\u{2FEF}'
                | '\u{3001}'..='\u{D7FF}'
                | '\u{F900}'..='\u{FDCF}'
                | '\u{FDF0}'..='\u{FFFD}'
                | '\u{10000}'..='\u{EFFFF}'
        )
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
    }

    #[test]
    fn parse_rejects_tags_that_splice_code_into_markup_macros() {
        assert!(
            [
                "x-\"c",
                "x-{include_str!(\"/etc/passwd\")}",
                "x-a!env!(\"home\")",
                "x-a/*c*/b",
                "x-a//b",
                "x-a{b}",
                "x-a:b",
            ]
            .into_iter()
            .all(|text| text.parse::<TagName>().is_err())
        );
    }

    #[test]
    fn parse_keeps_custom_element_characters() {
        assert!(
            [
                "x-a",
                "sl-button-2",
                "x-a.b",
                "x-a_b",
                "my-el0",
                "my-\u{e9}l\u{e9}m\u{e9}nt"
            ]
            .into_iter()
            .all(|text| text.parse::<TagName>().is_ok())
        );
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

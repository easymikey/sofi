//! The tag of a custom element, parsed once.

use std::{borrow::Borrow, fmt, str::FromStr};

/// The tag of a custom element, the HTML custom element name: a lower-case
/// ASCII letter, then lower-case letters, digits, `-`, `.`, `_` or the
/// non-ASCII letters the standard allows, with at least one `-`. The
/// [HTML standard](https://html.spec.whatwg.org/multipage/custom-elements.html#valid-custom-element-name)
/// reserves eight SVG and `MathML` names, which parsing rejects. Nothing else
/// can reach the `view!`, `rsx!` or `html!` macro a port writes the tag into.
///
/// Parsed with [`FromStr`], so a function that takes a `TagName` never checks
/// the text again.
///
/// # Examples
///
/// ```
/// # use sofi_types::element::{InvalidTagName, TagName};
/// # fn main() -> Result<(), InvalidTagName> {
/// assert_eq!("sl-button".parse::<TagName>()?.to_string(), "sl-button");
/// assert!("button".parse::<TagName>().is_err());
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize)]
#[serde(transparent)]
pub struct TagName(Box<str>);

/// The text is not a custom element name.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0:?} is not a custom element name")]
pub struct InvalidTagName(String);

impl FromStr for TagName {
    type Err = InvalidTagName;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let valid = text.starts_with(|c: char| c.is_ascii_lowercase())
            && text.contains('-')
            && text.chars().all(is_tag_char)
            && !matches!(
                text,
                "annotation-xml"
                    | "color-profile"
                    | "font-face"
                    | "font-face-src"
                    | "font-face-uri"
                    | "font-face-format"
                    | "font-face-name"
                    | "missing-glyph"
            );
        valid.then(|| Self(text.into())).ok_or_else(|| InvalidTagName(text.to_owned()))
    }
}

/// Whether `c` may follow the first letter of a tag (`PCENChar` of the HTML standard).
///
/// No quote, brace, `!` or `/` passes, so none can reach a macro.
///
/// # Examples
///
/// ```
/// # use sofi_types::element::is_tag_char;
/// assert!(is_tag_char('-'));
/// assert!(!is_tag_char('"'));
/// ```
#[must_use]
pub fn is_tag_char(c: char) -> bool {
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
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_types::element::{InvalidTagName, TagName};
    /// # fn main() -> Result<(), InvalidTagName> {
    /// assert_eq!("x-a".parse::<TagName>()?.as_str(), "x-a");
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn as_str(&self) -> &str {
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
        tag.0.into()
    }
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::*;

    #[rstest]
    #[case::plain("sl-button")]
    #[case::short("x-a")]
    #[case::digit_suffix("sl-button-2")]
    #[case::dot("x-a.b")]
    #[case::underscore("x-a_b")]
    #[case::digit_end("my-el0")]
    #[case::non_ascii("my-\u{e9}l\u{e9}m\u{e9}nt")]
    fn custom_element_names_are_kept(#[case] text: &str) {
        assert_eq!(text.parse::<TagName>().unwrap().as_str(), text);
    }

    #[rstest]
    #[case::quote("x-\"c")]
    #[case::macro_include("x-{include_str!(\"/etc/passwd\")}")]
    #[case::bang("x-a!env!(\"home\")")]
    #[case::block_comment("x-a/*c*/b")]
    #[case::line_comment("x-a//b")]
    #[case::braces("x-a{b}")]
    #[case::colon("x-a:b")]
    #[case::empty("")]
    #[case::no_hyphen("button")]
    #[case::leading_hyphen("-a")]
    #[case::upper_first("Sl-button")]
    #[case::upper_later("sl-Button")]
    #[case::space("sl- b")]
    #[case::digit_first("1-a")]
    #[case::annotation_xml("annotation-xml")]
    #[case::color_profile("color-profile")]
    #[case::font_face("font-face")]
    #[case::font_face_src("font-face-src")]
    #[case::font_face_uri("font-face-uri")]
    #[case::font_face_format("font-face-format")]
    #[case::font_face_name("font-face-name")]
    #[case::missing_glyph("missing-glyph")]
    fn what_is_no_custom_element_name_is_refused(#[case] text: &str) {
        assert_eq!(
            text.parse::<TagName>().unwrap_err().to_string(),
            format!("{text:?} is not a custom element name")
        );
    }
}

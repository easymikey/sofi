//! The tag of a custom element, parsed once.

/// Emit the same guard as Rust here and as tokens in standalone generated modules.
///
/// # Examples
///
/// ```
/// macro_rules! define { ($guard:item) => { $guard }; }
/// sofi_types::attribute_name_guard!(define);
/// assert!(is_name("data-mode"));
/// ```
#[macro_export]
macro_rules! attribute_name_guard {
    ($emit:ident) => {
        $emit! {
            /// Whether `name` can sit in markup as an attribute name: not empty, no
            /// whitespace or control character, none of `"'<>/=`.
            fn is_name(name: &str) -> bool {
                !name.is_empty()
                    && !name.chars().any(|c| {
                        c.is_whitespace() || c.is_control() || "\"'<>/=".contains(c)
                    })
            }
        }
    };
}

/// Whether a raw attribute name can be written directly into markup.
///
/// # Examples
///
/// ```
/// # use sofi_types::element::is_attribute_name;
/// assert!(is_attribute_name("aria-label"));
/// assert!(!is_attribute_name("data-value="));
/// ```
#[must_use]
pub fn is_attribute_name(name: &str) -> bool {
    macro_rules! define {
        ($guard:item) => {
            $guard
        };
    }
    attribute_name_guard!(define);
    is_name(name)
}

/// The tag of a custom element, the HTML custom element name: a lower-case
/// ASCII letter, then lower-case letters, digits, `-`, `.`, `_` or the
/// non-ASCII letters the standard allows, with at least one `-`. The
/// [HTML standard](https://html.spec.whatwg.org/multipage/custom-elements.html#valid-custom-element-name)
/// reserves eight SVG and `MathML` names, which parsing rejects. Nothing else
/// can reach the `view!`, `rsx!` or `html!` macro a port writes the tag into.
///
/// Parsed with [`FromStr`](core::str::FromStr), so a function that takes a `TagName` never checks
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
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[cfg_attr(feature = "model", derive(serde::Serialize), serde(transparent))]
pub struct TagName(Box<str>);

#[cfg(feature = "model")]
impl<'de> serde::Deserialize<'de> for TagName {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer)?.parse().map_err(serde::de::Error::custom)
    }
}

impl_str_newtype!(
    TagName,
    err = InvalidTagName,
    parse = parse_tag_name,
    doc = "The tag as written in the manifest."
);

/// Reports text that is not a custom element name.
///
/// # Examples
///
/// ```
/// use sofi_types::element::{InvalidTagName, TagName};
/// let result: Result<TagName, InvalidTagName> = "button".parse();
/// assert!(result.is_err());
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvalidTagName(String);

impl core::fmt::Display for InvalidTagName {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{:?} is not a custom element name", self.0)
    }
}

impl core::error::Error for InvalidTagName {}

fn parse_tag_name(text: &str) -> Result<TagName, InvalidTagName> {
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
    valid.then(|| TagName(text.into())).ok_or_else(|| InvalidTagName(text.to_owned()))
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

impl From<TagName> for String {
    fn from(tag: TagName) -> Self {
        tag.0.into()
    }
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use crate::element::{TagName, is_attribute_name};

    #[rstest]
    #[case::braces_in_raw_name("data-{key}", true)]
    #[case::empty("", false)]
    #[case::unicode_space("aria-\u{a0}label", false)]
    #[case::control("data-\0", false)]
    #[case::assignment("onfocus=", false)]
    fn raw_attribute_names(#[case] name: &str, #[case] valid: bool) {
        assert_eq!(is_attribute_name(name), valid);
    }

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

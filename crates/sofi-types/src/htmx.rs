//! Validated htmx specifications shared by the template macro and application code.
mod interval;
pub mod values;

use alloc::borrow::Cow;
#[cfg(not(any(feature = "model", test)))]
use alloc::string::String;
use core::{fmt, str::FromStr};

/// Holds a validated `hx-swap` style with optional modifiers, or modifiers alone.
///
/// # Examples
///
/// ```
/// # use sofi_types::htmx::{HxSwap, InvalidHxSwap};
/// # fn main() -> Result<(), InvalidHxSwap> {
/// let swap: HxSwap = "outerHTML swap:1s".parse()?;
/// assert_eq!(swap.to_string(), "outerHTML swap:1s");
/// # Ok(())
/// # }
/// ```
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HxSwap(Cow<'static, str>);

/// Identifies why an `hx-swap` specification was rejected.
///
/// # Examples
///
/// ```
/// use sofi_types::htmx::{HxSwap, InvalidHxSwap};
/// assert_eq!(HxSwap::try_from("innerHtml"), Err(InvalidHxSwap::UnknownStyle));
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum InvalidHxSwap {
    /// No style or modifier was supplied.
    Empty,
    /// The first word is not a known style or a modifier.
    UnknownStyle,
    /// A style appears after another style or a modifier.
    UnexpectedStyle,
    /// A modifier name is not recognized.
    UnknownModifier,
    /// A known modifier lacks a colon or a nonempty value.
    MissingModifierValue,
    /// A `swap` or `settle` value is not a decimal htmx interval.
    InvalidInterval,
    /// A boolean modifier is neither `true` nor `false`.
    InvalidBoolean,
    /// A `scroll` or `show` target is empty or the direction is invalid.
    InvalidScroll,
}

impl fmt::Display for InvalidHxSwap {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        const USAGE: &str = "use one of innerHTML, outerHTML, textContent, beforebegin, afterbegin, \
            beforeend, afterend, delete, none with optional modifiers (swap:, settle:, \
            show:, scroll:, transition:, ignoreTitle:, focus-scroll:)";
        const INTERVAL: &str = "use a nonnegative decimal for swap: or settle: \
            (e.g. 100, 50ms, 0.5s or 1m)";
        const BOOLEAN: &str = "use true or false for transition:, ignoreTitle: or focus-scroll:";
        const SCROLL: &str = "use top or bottom for scroll: or show:, optionally with a target \
            (e.g. show:#card:top), or use show:none";
        const MISSING: &str = "supply a value immediately after the modifier colon (e.g. swap:1s)";
        f.write_str(match self {
            Self::InvalidInterval => INTERVAL,
            Self::InvalidBoolean => BOOLEAN,
            Self::InvalidScroll => SCROLL,
            Self::MissingModifierValue => MISSING,
            Self::UnexpectedStyle => "put a single swap style before any modifiers",
            Self::Empty | Self::UnknownStyle | Self::UnknownModifier => USAGE,
        })
    }
}
impl core::error::Error for InvalidHxSwap {}

/// Binds the literal supplied by `hx_swap!` to its checked, borrowed value.
///
/// # Examples
///
/// ```compile_fail,E0080
/// use sofi_types::htmx::{HxSwap, SwapLiteral};
/// struct Bad;
/// impl SwapLiteral for Bad {
///     const VALUE: &'static str = "innerHtml";
/// }
/// const BAD: HxSwap = Bad::SWAP;
/// ```
#[doc(hidden)]
pub trait SwapLiteral {
    /// The string literal returned by the procedural checker.
    const VALUE: &'static str;

    /// The validated swap, borrowing the original literal.
    const SWAP: HxSwap = match validate(Self::VALUE) {
        Ok(()) => HxSwap(Cow::Borrowed(Self::VALUE)),
        Err(_) => panic!("invalid hx-swap literal"),
    };
}

impl HxSwap {
    /// Validates a static swap specification without allocating.
    ///
    /// # Errors
    ///
    /// Returns [`InvalidHxSwap`] for empty input, an unknown or misplaced style,
    /// or a malformed modifier.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_types::htmx::{HxSwap, InvalidHxSwap};
    /// # fn main() -> Result<(), InvalidHxSwap> {
    /// const SWAP: Result<HxSwap, InvalidHxSwap> = HxSwap::from_static("textContent show:none");
    /// assert_eq!(SWAP?.to_string(), "textContent show:none");
    /// # Ok(())
    /// # }
    /// ```
    pub const fn from_static(value: &'static str) -> Result<Self, InvalidHxSwap> {
        match validate(value) {
            Ok(()) => Ok(Self(Cow::Borrowed(value))),
            Err(error) => Err(error),
        }
    }

    /// Returns the validated `hx-swap` specification.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_types::htmx::{HxSwap, InvalidHxSwap};
    /// # fn main() -> Result<(), InvalidHxSwap> {
    /// let swap = HxSwap::from_static("innerHTML swap:1s")?;
    /// assert_eq!(swap.as_str(), "innerHTML swap:1s");
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl_str_newtype!(@str_traits HxSwap);
impl FromStr for HxSwap {
    type Err = InvalidHxSwap;
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        validate(value)?;
        Ok(Self(Cow::Owned(value.into())))
    }
}
impl TryFrom<&str> for HxSwap {
    type Error = InvalidHxSwap;
    fn try_from(value: &str) -> Result<Self, Self::Error> {
        value.parse()
    }
}
impl TryFrom<String> for HxSwap {
    type Error = InvalidHxSwap;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        validate(&value)?;
        Ok(Self(Cow::Owned(value)))
    }
}

const fn validate(value: &str) -> Result<(), InvalidHxSwap> {
    let mut input = value.as_bytes();
    let mut role = WordRole::StyleOrModifier;
    while let Some((name, rest)) = next_name(input) {
        input = match validate_word(name, rest, role) {
            Ok(tail) => tail,
            Err(error) => return Err(error),
        };
        role = WordRole::Modifier;
    }
    match role {
        WordRole::StyleOrModifier => Err(InvalidHxSwap::Empty),
        WordRole::Modifier => Ok(()),
    }
}

#[derive(Clone, Copy)]
enum WordRole {
    StyleOrModifier,
    Modifier,
}

#[derive(Clone, Copy)]
enum TokenStop {
    WhitespaceOnly,
    ColonOrWhitespace,
}

impl TokenStop {
    const fn matches(self, byte: u8) -> bool {
        match self {
            Self::WhitespaceOnly => false,
            Self::ColonOrWhitespace => byte == b':',
        }
    }
}

const fn is_style(name: &[u8]) -> bool {
    matches!(
        name,
        b"innerHTML"
            | b"outerHTML"
            | b"textContent"
            | b"beforebegin"
            | b"afterbegin"
            | b"beforeend"
            | b"afterend"
            | b"delete"
            | b"none"
    )
}

const fn non_modifier_outcome<'a>(
    name: &[u8],
    rest: &'a [u8],
    role: WordRole,
) -> Result<&'a [u8], InvalidHxSwap> {
    if matches!(rest, [b':', ..]) {
        return Err(InvalidHxSwap::UnknownModifier);
    }
    match (role, is_style(name)) {
        (WordRole::StyleOrModifier, true) => Ok(rest),
        (WordRole::StyleOrModifier, false) => Err(InvalidHxSwap::UnknownStyle),
        (WordRole::Modifier, true) => Err(InvalidHxSwap::UnexpectedStyle),
        (WordRole::Modifier, false) => Err(InvalidHxSwap::UnknownModifier),
    }
}

const fn validate_word<'a>(
    name: &[u8],
    rest: &'a [u8],
    role: WordRole,
) -> Result<&'a [u8], InvalidHxSwap> {
    let (payload, tail): (&[u8], _) = match rest {
        [b':', value @ ..] => split_token(value, TokenStop::WhitespaceOnly),
        _ => (&[], rest),
    };
    let (valid, error) = match name {
        b"swap" | b"settle" => (interval::valid(payload), InvalidHxSwap::InvalidInterval),
        b"transition" | b"ignoreTitle" | b"focus-scroll" => {
            (matches!(payload, b"true" | b"false"), InvalidHxSwap::InvalidBoolean)
        }
        b"show" if matches!(payload, b"none") => return Ok(tail),
        b"scroll" | b"show" => (valid_scroll(payload), InvalidHxSwap::InvalidScroll),
        _ => return non_modifier_outcome(name, rest, role),
    };
    if payload.is_empty() {
        Err(InvalidHxSwap::MissingModifierValue)
    } else if valid {
        Ok(tail)
    } else {
        Err(error)
    }
}

const fn valid_scroll(value: &[u8]) -> bool {
    // Only the final colon separates the direction; selectors can contain pseudo-classes.
    match value {
        b"top" | b"bottom" => true,
        [target @ .., b':', b't', b'o', b'p']
        | [target @ .., b':', b'b', b'o', b't', b't', b'o', b'm'] => !target.is_empty(),
        _ => false,
    }
}

const fn next_name(mut input: &[u8]) -> Option<(&[u8], &[u8])> {
    while let Some(rest) = strip_whitespace(input) {
        input = rest;
    }
    if input.is_empty() { None } else { Some(split_token(input, TokenStop::ColonOrWhitespace)) }
}

const fn split_token(input: &[u8], stop: TokenStop) -> (&[u8], &[u8]) {
    let mut tail = input;
    while let [byte, rest @ ..] = tail
        && !stop.matches(*byte)
        && strip_whitespace(tail).is_none()
    {
        tail = rest;
    }
    let Some(len) = input.len().checked_sub(tail.len()) else { return (&[], tail) };
    match input.split_at_checked(len) {
        Some(parts) => parts,
        None => (&[], tail),
    }
}

// Match the UTF-8 encodings of Unicode White_Space because str::split_whitespace is not const.
const fn strip_whitespace(input: &[u8]) -> Option<&[u8]> {
    match input {
        [b' ' | b'\t'..=b'\r', rest @ ..]
        | [0xc2, 0x85 | 0xa0, rest @ ..]
        | [0xe1, 0x9a, 0x80, rest @ ..]
        | [0xe2, 0x80, 0x80..=0x8a | 0xa8 | 0xa9 | 0xaf, rest @ ..]
        | [0xe2, 0x81, 0x9f, rest @ ..]
        | [0xe3, 0x80, 0x80, rest @ ..] => Some(rest),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use crate::htmx::{HxSwap, InvalidHxSwap};

    #[rstest]
    #[case::text_content("textContent")]
    #[case::booleans("transition:true ignoreTitle:false focus-scroll:true")]
    #[case::intervals("swap:0 settle:1.5m")]
    #[case::fraction("swap:.5s settle:0.25ms")]
    #[case::directions("show:top scroll:bottom")]
    #[case::no_show("outerHTML show:none")]
    #[case::targets("scroll:window:top show::is(#card,.item):first-child:bottom")]
    #[case::opaque_selector("show:#card:top swap:1s")]
    #[case::whitespace("\touterHTML\u{a0}show:#項目:top\u{2003}settle:5ms\n")]
    fn preserves_swap_specifications(#[case] value: &'static str) {
        let swap = HxSwap::from_static(value).unwrap();
        assert_eq!(swap.to_string(), value);
        assert_eq!(HxSwap::try_from(String::from(value)), Ok(swap));
    }

    #[rstest]
    #[case::empty("", InvalidHxSwap::Empty)]
    #[case::whitespace(" \u{b}\u{3000}", InvalidHxSwap::Empty)]
    #[case::misspelled_style("innerHtml", InvalidHxSwap::UnknownStyle)]
    #[case::missing_colon("textContent swap", InvalidHxSwap::MissingModifierValue)]
    #[case::empty_modifier("swap:", InvalidHxSwap::MissingModifierValue)]
    #[case::separated_value("textContent show: top", InvalidHxSwap::MissingModifierValue)]
    #[case::nonnumeric("outerHTML swap:banana", InvalidHxSwap::InvalidInterval)]
    #[case::unknown_unit("settle:1min", InvalidHxSwap::InvalidInterval)]
    #[case::missing_number("swap:ms", InvalidHxSwap::InvalidInterval)]
    #[case::negative("swap:-1s", InvalidHxSwap::InvalidInterval)]
    #[case::malformed_decimal("settle:1.2.3s", InvalidHxSwap::InvalidInterval)]
    #[case::transition("transition:yes", InvalidHxSwap::InvalidBoolean)]
    #[case::title("ignoreTitle:1", InvalidHxSwap::InvalidBoolean)]
    #[case::focus("focus-scroll:False", InvalidHxSwap::InvalidBoolean)]
    #[case::empty_target("show::top", InvalidHxSwap::InvalidScroll)]
    #[case::missing_direction("scroll:#card:", InvalidHxSwap::InvalidScroll)]
    #[case::unknown_direction("show:window:left", InvalidHxSwap::InvalidScroll)]
    #[case::scroll_none("scroll:none", InvalidHxSwap::InvalidScroll)]
    #[case::multiple_styles("none outerHTML", InvalidHxSwap::UnexpectedStyle)]
    #[case::misplaced_style("swap:1s\u{2003}textContent", InvalidHxSwap::UnexpectedStyle)]
    #[case::style_as_modifier("none:1s", InvalidHxSwap::UnknownModifier)]
    #[case::unknown_modifier("outerHTML wrong:1s", InvalidHxSwap::UnknownModifier)]
    fn rejects_invalid_swaps(#[case] value: &'static str, #[case] error: InvalidHxSwap) {
        assert_eq!(value.parse::<HxSwap>(), Err(error));
        assert_eq!(HxSwap::from_static(value), Err(error));
        assert_eq!(HxSwap::try_from(String::from(value)), Err(error));
    }
}

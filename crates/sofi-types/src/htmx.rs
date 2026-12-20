//! Validated htmx swap specifications shared by the template macro and application code.
use alloc::borrow::Cow;
use core::{fmt, str::FromStr};

/// Represents an `hx-swap` style with optional modifiers, or modifiers alone.
///
/// Checks style and modifier names and requires nonempty modifier values.
/// Modifier payloads such as selectors and durations are not interpreted.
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
}

impl fmt::Display for InvalidHxSwap {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(
            "use one of innerHTML, outerHTML, textContent, beforebegin, afterbegin, \
             beforeend, afterend, delete, none with optional modifiers (swap:, settle:, \
             show:, scroll:, transition:, ignoreTitle:, focus-scroll:)",
        )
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
    #[expect(
        clippy::disallowed_macros,
        reason = "this assertion only runs during constant evaluation, never at runtime"
    )]
    const SWAP: HxSwap = {
        let value = Self::VALUE;
        assert!(validate(value).is_ok(), "invalid hx-swap literal");
        HxSwap(Cow::Borrowed(value))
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
}

impl fmt::Display for HxSwap {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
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
    let mut first = true;
    while let Some((name, rest)) = next_name(input) {
        let next = match name {
            b"swap" | b"settle" | b"show" | b"scroll" | b"transition" | b"ignoreTitle"
            | b"focus-scroll" => after_modifier(rest),
            _ if matches!(rest, [b':', ..]) => Err(InvalidHxSwap::UnknownModifier),
            _ if first && is_style(name) => Ok(rest),
            _ if first => Err(InvalidHxSwap::UnknownStyle),
            _ if is_style(name) => Err(InvalidHxSwap::UnexpectedStyle),
            _ => Err(InvalidHxSwap::UnknownModifier),
        };
        input = match next {
            Ok(tail) => tail,
            Err(error) => return Err(error),
        };
        first = false;
    }
    if first { Err(InvalidHxSwap::Empty) } else { Ok(()) }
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

const fn after_modifier(input: &[u8]) -> Result<&[u8], InvalidHxSwap> {
    let [b':', value @ ..] = input else { return Err(InvalidHxSwap::MissingModifierValue) };
    let mut tail = value;
    while let [_, rest @ ..] = tail
        && whitespace(tail).is_none()
    {
        tail = rest;
    }
    if tail.len() == value.len() {
        return Err(InvalidHxSwap::MissingModifierValue);
    }
    Ok(tail)
}

const fn next_name(mut input: &[u8]) -> Option<(&[u8], &[u8])> {
    while let Some(rest) = whitespace(input) {
        input = rest;
    }
    if input.is_empty() {
        return None;
    }
    let mut tail = input;
    while let [byte, rest @ ..] = tail
        && *byte != b':'
        && whitespace(tail).is_none()
    {
        tail = rest;
    }
    let Some(len) = input.len().checked_sub(tail.len()) else { return None };
    input.split_at_checked(len)
}

// Match the UTF-8 encodings of Unicode White_Space because str::split_whitespace is not const.
const fn whitespace(input: &[u8]) -> Option<&[u8]> {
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
    use super::{HxSwap, InvalidHxSwap};
    use rstest::rstest;

    #[rstest]
    #[case::text_content("textContent")]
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

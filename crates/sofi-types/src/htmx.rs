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

/// Reports an invalid `hx-swap` specification.
///
/// # Examples
///
/// ```
/// use sofi_types::htmx::{HxSwap, InvalidHxSwap};
/// assert_eq!(HxSwap::try_from("innerHtml"), Err(InvalidHxSwap));
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InvalidHxSwap;

impl fmt::Display for InvalidHxSwap {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("use one of innerHTML, outerHTML, beforebegin, afterbegin, beforeend, afterend, delete, none with optional modifiers (swap:, settle:, show:, scroll:, transition:, ignoreTitle:, focus-scroll:)")
    }
}
impl core::error::Error for InvalidHxSwap {}

impl HxSwap {
    // The macro rejects invalid literals; direct calls must still preserve the invariant.
    #[doc(hidden)]
    #[must_use]
    pub fn literal_or_none(value: &'static str) -> Self {
        Self::from_static(value).unwrap_or(Self(Cow::Borrowed("none")))
    }

    /// Validates a static swap specification without allocating.
    ///
    /// # Errors
    ///
    /// Returns [`InvalidHxSwap`] for empty input, an unknown style or a malformed modifier.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_types::htmx::{HxSwap, InvalidHxSwap};
    /// # fn main() -> Result<(), InvalidHxSwap> {
    /// let swap = HxSwap::from_static("outerHTML show:none")?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn from_static(value: &'static str) -> Result<Self, InvalidHxSwap> {
        valid(value).then_some(Self(Cow::Borrowed(value))).ok_or(InvalidHxSwap)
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
        valid(value).then(|| Self(Cow::Owned(value.into()))).ok_or(InvalidHxSwap)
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
        valid(&value).then_some(Self(Cow::Owned(value))).ok_or(InvalidHxSwap)
    }
}

fn valid(value: &str) -> bool {
    let words = value.split_whitespace();
    let Some(first) = words.clone().next() else { return false };
    let style = matches!(
        first,
        "innerHTML"
            | "outerHTML"
            | "beforebegin"
            | "afterbegin"
            | "beforeend"
            | "afterend"
            | "delete"
            | "none"
    );
    words.skip(usize::from(style)).all(modifier)
}

fn modifier(word: &str) -> bool {
    let Some((name, value)) = word.split_once(':') else { return false };
    !value.is_empty()
        && matches!(
            name,
            "swap" | "settle" | "show" | "scroll" | "transition" | "ignoreTitle" | "focus-scroll"
        )
}

#[cfg(test)]
mod tests {
    use super::{HxSwap, InvalidHxSwap};
    use rstest::rstest;

    #[rstest]
    #[case::empty("")]
    #[case::misspelled_style("innerHtml")]
    #[case::empty_modifier("swap:")]
    #[case::multiple_styles("none outerHTML")]
    #[case::unknown_modifier("outerHTML wrong:1s")]
    fn rejects_invalid_swaps(#[case] value: &'static str) {
        assert_eq!(value.parse::<HxSwap>(), Err(InvalidHxSwap));
        assert_eq!(HxSwap::from_static(value), Err(InvalidHxSwap));
    }
}

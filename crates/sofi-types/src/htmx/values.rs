//! Classifies htmx attributes and checks their values without interpreting CSS or JavaScript.
use core::{error::Error, fmt};

use crate::htmx::InvalidHxSwap;

mod trigger;

#[doc(hidden)]
pub use trigger::split_top_level_commas;

/// Lists recognized attribute names, excluding dynamic `hx-on` event suffixes.
pub const KNOWN: &[&str] = &[
    "hx-boost",
    "hx-confirm",
    "hx-delete",
    "hx-disable",
    "hx-disabled-elt",
    "hx-disinherit",
    "hx-encoding",
    "hx-ext",
    "hx-get",
    "hx-headers",
    "hx-history",
    "hx-history-elt",
    "hx-include",
    "hx-indicator",
    "hx-inherit",
    "hx-on",
    "hx-params",
    "hx-patch",
    "hx-post",
    "hx-preserve",
    "hx-prompt",
    "hx-push-url",
    "hx-put",
    "hx-replace-url",
    "hx-request",
    "hx-select",
    "hx-select-oob",
    "hx-sse",
    "hx-swap",
    "hx-swap-oob",
    "hx-sync",
    "hx-target",
    "hx-trigger",
    "hx-validate",
    "hx-vals",
    "hx-vars",
    "hx-ws",
];

/// Selects the value grammar for a recognized htmx attribute.
///
/// # Examples
///
/// ```
/// use sofi_types::htmx::values::Attribute;
/// assert_eq!(Attribute::classify("hx-get"), Some(Attribute::Other));
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Attribute {
    /// A boolean `hx-boost` flag.
    Boost,
    /// An extended `hx-target` selector.
    Target,
    /// An `hx-trigger` event or polling specification.
    Trigger,
    /// An `hx-sync` selector and optional strategy.
    Sync,
    /// An `hx-swap` specification.
    Swap,
    /// A known attribute without value checks.
    Other,
}

fn event_suffix(name: &str) -> Option<&str> {
    let (prefix, event) = name.split_at_checked(6)?;
    (prefix.eq_ignore_ascii_case("hx-on:") || prefix.eq_ignore_ascii_case("hx-on-"))
        .then_some(event.trim_start_matches([':', '-']))
}

impl Attribute {
    /// Matches an attribute name without regard to ASCII case.
    ///
    /// # Examples
    ///
    /// ```
    /// use sofi_types::htmx::values::Attribute;
    /// assert_eq!(Attribute::classify("HX-ON::after-request"), Some(Attribute::Other));
    /// assert_eq!(Attribute::classify("hx-targt"), None);
    /// ```
    #[must_use]
    pub fn classify(name: &str) -> Option<Self> {
        match event_suffix(name) {
            Some("") => return None,
            Some(_) => return Some(Self::Other),
            None => (),
        }
        let canonical = KNOWN.iter().copied().find(|key| key.eq_ignore_ascii_case(name))?;
        Some(match canonical {
            "hx-boost" => Self::Boost,
            "hx-target" => Self::Target,
            "hx-trigger" => Self::Trigger,
            "hx-sync" => Self::Sync,
            "hx-swap" => Self::Swap,
            _ => Self::Other,
        })
    }

    /// Checks the htmx structure of a value. [`Self::Other`] accepts any value.
    ///
    /// # Errors
    ///
    /// Returns [`InvalidValue`] if the value violates the selected grammar.
    ///
    /// # Examples
    ///
    /// ```
    /// use sofi_types::htmx::values::Attribute;
    /// assert_eq!(Attribute::Sync.validate("closest form:abort"), Ok(()));
    /// ```
    pub fn validate(self, value: &str) -> Result<(), InvalidValue> {
        match self {
            Self::Boost if !matches!(value, "true" | "false") => Err(InvalidValue::Boost),
            Self::Target => selector(value),
            Self::Trigger => trigger::validate(value).map_err(InvalidValue::Trigger),
            Self::Sync => sync(value),
            Self::Swap => crate::htmx::validate(value).map_err(InvalidValue::Swap),
            Self::Boost | Self::Other => Ok(()),
        }
    }
}

/// Identifies the rejected part of an htmx attribute value.
///
/// # Examples
///
/// ```
/// use sofi_types::htmx::values::{Attribute, InvalidValue};
/// assert_eq!(Attribute::Boost.validate("yes"), Err(InvalidValue::Boost));
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum InvalidValue {
    /// Expected an exact boolean literal.
    Boost,
    /// A target or synchronization selector lacks an operand.
    Selector,
    /// A trigger specification is malformed.
    Trigger(&'static str),
    /// A synchronization strategy is malformed.
    Strategy,
    /// A swap specification is malformed.
    Swap(InvalidHxSwap),
}

impl fmt::Display for InvalidValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Boost => "expected `true` or `false`",
            Self::Selector => "expected a selector, e.g. `this`, `#panel` or `closest form`",
            Self::Trigger(reason) => reason,
            Self::Strategy => "expected `drop`, `abort`, `replace` or `queue` with optional `first`, `last` or `all`",
            Self::Swap(source) => return source.fmt(f),
        })
    }
}

impl Error for InvalidValue {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Swap(source) => Some(source),
            Self::Boost | Self::Selector | Self::Strategy | Self::Trigger(_) => None,
        }
    }
}

fn selector(value: &str) -> Result<(), InvalidValue> {
    let mut target = value.trim();
    while let Some(rest) = target.strip_prefix("global ") {
        target = rest.trim_start();
    }
    if matches!(target, "" | "global" | "closest" | "find") {
        return Err(InvalidValue::Selector);
    }
    Ok(())
}

fn sync(value: &str) -> Result<(), InvalidValue> {
    // htmx splits at the first colon even when it belongs to a CSS pseudo-class.
    let Some((target, strategy)) = value.split_once(':') else {
        return selector(value);
    };
    selector(target)?;
    match strategy.trim() {
        "drop" | "abort" | "replace" | "queue" | "queue first" | "queue last" | "queue all" => {
            Ok(())
        }
        _ => Err(InvalidValue::Strategy),
    }
}

#[cfg(test)]
mod tests {
    use crate::htmx::values::{Attribute, InvalidValue};

    use rstest::rstest;

    #[test]
    fn distinguishes_events_from_malformed_names() {
        assert_eq!(Attribute::classify("HX-BOOST"), Some(Attribute::Boost));
        assert_eq!(Attribute::classify("hx-on--before-request"), Some(Attribute::Other));
        assert_eq!(Attribute::classify("hx-on:"), None);
        assert_eq!(Attribute::classify("hx-on--"), None);
        assert_eq!(Attribute::classify("hx-random"), None);
    }

    #[rstest]
    #[case::upper("True")]
    #[case::leading_space(" false")]
    #[case::digit("1")]
    #[case::empty("")]
    fn rejects_non_exact_boost_booleans(#[case] value: &str) {
        assert_eq!(Attribute::Boost.validate(value), Err(InvalidValue::Boost));
    }

    #[rstest]
    #[case::boost_true(Attribute::Boost, "true")]
    #[case::boost_false(Attribute::Boost, "false")]
    #[case::target_id(Attribute::Target, "#results")]
    #[case::swap_inner(Attribute::Swap, "innerHTML")]
    #[case::target_next(Attribute::Target, "next")]
    #[case::target_prev(Attribute::Target, "previous")]
    #[case::target_global_find(Attribute::Target, "global find .row")]
    #[case::target_closest_pseudo(Attribute::Target, "closest :is(a, button)")]
    #[case::target_hover(Attribute::Target, "#a:hover")]
    #[case::sync_plain(Attribute::Sync, "#panel")]
    #[case::sync_replace(Attribute::Sync, "this:replace")]
    #[case::sync_closest_abort(Attribute::Sync, "closest form:abort")]
    #[case::sync_drop(Attribute::Sync, "this:drop")]
    #[case::sync_queue(Attribute::Sync, "#panel:queue")]
    #[case::sync_queue_first(Attribute::Sync, "#panel:queue first")]
    #[case::sync_queue_last(Attribute::Sync, "#panel:queue last")]
    #[case::sync_queue_all(Attribute::Sync, "#panel:queue all")]
    fn accepts_valid_htmx_values(#[case] attr: Attribute, #[case] value: &str) {
        assert_eq!(attr.validate(value), Ok(()));
    }

    #[rstest]
    #[case::blank_target(Attribute::Target, "  ")]
    #[case::bare_closest(Attribute::Target, "closest")]
    #[case::bare_find(Attribute::Target, "find ")]
    #[case::bare_global(Attribute::Target, "global")]
    #[case::global_closest(Attribute::Target, "global closest")]
    #[case::missing_sync_selector(Attribute::Sync, ":drop")]
    #[case::bare_closest_sync(Attribute::Sync, "closest:abort")]
    #[case::blank_sync(Attribute::Sync, " ")]
    fn rejects_missing_target_selectors(#[case] attr: Attribute, #[case] value: &str) {
        assert_eq!(attr.validate(value), Err(InvalidValue::Selector));
    }

    #[rstest]
    #[case::empty_strategy("this:")]
    #[case::invalid_queue_mode("#panel:queue any")]
    #[case::abort_with_mode("this:abort all")]
    #[case::pseudo_class_colon("a:hover:drop")]
    #[case::double_strategy("this:drop:abort")]
    fn rejects_invalid_sync_strategies(#[case] value: &str) {
        assert_eq!(Attribute::Sync.validate(value), Err(InvalidValue::Strategy));
    }
}

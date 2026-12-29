//! Conservative checks for trigger lists, leaving JavaScript and CSS to the browser.

use crate::htmx::interval;

pub(in crate::htmx::values) fn validate(value: &str) -> Result<(), &'static str> {
    split_top_level_commas(value).try_for_each(specification)
}

/// Splits trigger and selector lists, keeping grouped and escaped commas intact.
#[doc(hidden)]
pub fn split_top_level_commas(value: &str) -> impl Iterator<Item = &str> {
    value.split(outside_groups(|ch| ch == ',')).map(str::trim)
}

fn specification(spec: &str) -> Result<(), &'static str> {
    let mut words = spec.split(outside_groups(char::is_whitespace)).filter(|s| !s.is_empty());
    let event = words.next().unwrap_or_default();
    if event.is_empty() || event.starts_with('[') {
        return Err("expected an event name or `every` followed by an interval");
    }
    if event == "every" {
        let period = words.next().unwrap_or_default();
        let period = period.split_once('[').map(|(time, _)| time).unwrap_or(period);
        return interval::valid(period.as_bytes())
            .then_some(())
            .ok_or("expected a polling interval after `every`, e.g. `every 2s`");
    }
    while let Some(word) = words.next() {
        match word {
            "from:closest" | "from:find" => words
                .next()
                .filter(|arg| !empty_selector(arg))
                .map(|_| ())
                .ok_or("expected a selector after `from:closest` or `from:find`"),
            _ => modifier(word),
        }?;
    }
    Ok(())
}

fn empty_selector(arg: &str) -> bool {
    arg.trim_matches(['(', ')', '{', '}']).trim().is_empty()
}

fn modifier(word: &str) -> Result<(), &'static str> {
    let (name, arg) = word.split_once(':').unwrap_or((word, ""));
    match name {
        "delay" | "throttle" if !interval::valid(arg.as_bytes()) => {
            Err("expected an interval after `delay:` or `throttle:`, e.g. `delay:150ms`")
        }
        "queue" if !matches!(arg, "first" | "last" | "all" | "none") => {
            Err("expected `queue:first`, `queue:last`, `queue:all` or `queue:none`")
        }
        "threshold" if !arg.parse::<f64>().is_ok_and(|n| (0.0..=1.0).contains(&n)) => {
            Err("expected a threshold between 0 and 1")
        }
        "from" | "target" | "root" if empty_selector(arg) => {
            Err("expected a selector after `from:`, `target:` or `root:`")
        }
        _ => Ok(()),
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum QuoteState {
    #[default]
    Unquoted,
    EscapedUnquoted,
    Quoted(char),
    EscapedQuoted(char),
}

#[derive(Clone, Copy, Default)]
struct GroupScan {
    depth: usize,
    quote: QuoteState,
}

fn step_group(state: GroupScan, ch: char, is_sep: bool) -> (GroupScan, bool) {
    match state.quote {
        QuoteState::EscapedUnquoted => (GroupScan { quote: QuoteState::Unquoted, ..state }, false),
        QuoteState::EscapedQuoted(delim) => {
            (GroupScan { quote: QuoteState::Quoted(delim), ..state }, false)
        }
        QuoteState::Quoted(delim) if ch == '\\' => {
            (GroupScan { quote: QuoteState::EscapedQuoted(delim), ..state }, false)
        }
        QuoteState::Quoted(delim) if ch == delim => {
            (GroupScan { quote: QuoteState::Unquoted, ..state }, false)
        }
        QuoteState::Quoted(_) => (state, false),
        QuoteState::Unquoted => step_unquoted(state.depth, ch, is_sep),
    }
}

fn step_unquoted(depth: usize, ch: char, is_sep: bool) -> (GroupScan, bool) {
    match ch {
        '\\' => (GroupScan { depth, quote: QuoteState::EscapedUnquoted }, false),
        '\'' | '"' | '`' if depth != 0 => {
            (GroupScan { depth, quote: QuoteState::Quoted(ch) }, false)
        }
        '[' | '(' | '{' => {
            (GroupScan { depth: depth.saturating_add(1), quote: QuoteState::Unquoted }, false)
        }
        ']' | ')' | '}' => {
            (GroupScan { depth: depth.saturating_sub(1), quote: QuoteState::Unquoted }, false)
        }
        _ => (GroupScan { depth, quote: QuoteState::Unquoted }, depth == 0 && is_sep),
    }
}

// Only split at top level. An ambiguous or unfinished group stays opaque.
fn outside_groups(separator: impl Fn(char) -> bool) -> impl FnMut(char) -> bool {
    let mut state = GroupScan::default();
    move |ch| {
        let (next, split) = step_group(state, ch, separator(ch));
        state = next;
        split
    }
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use crate::htmx::values::Attribute;

    #[rstest]
    #[case::delayed_events("input delay:150ms, tui-search-bar-clear, tui-search-bar-submit")]
    #[case::changed_delay("input changed delay:150ms, tui-search-bar-clear, tui-search-bar-submit")]
    #[case::closest_once("htmx:afterSwap from:closest form once")]
    #[case::grouped_selectors("click from:closest (form .row), input from:find {main > input}")]
    #[case::quoted_filter_and_queue(
        "click[check(event, '], delay:no') && items[0]] from:(body .row, .card) queue:none"
    )]
    #[case::intersect_threshold("intersect root:{main > .item:first-child} threshold:.5")]
    #[case::polling_with_filter("every .5m[ready(a, b)], every 300 [active]")]
    #[case::throttle_consume("keydown from:window target:input:focus throttle:1s consume")]
    fn accepts_valid_trigger_specifications(#[case] value: &str) {
        assert_eq!(Attribute::Trigger.validate(value), Ok(()));
    }

    #[rstest]
    #[case::blank(" ")]
    #[case::trailing_comma("click,")]
    #[case::empty_middle("load, ,click")]
    #[case::filter_without_event("[active]")]
    #[case::bare_every("every")]
    #[case::invalid_polling_interval("every abc")]
    #[case::invalid_delay("click[check(a, b)] delay:banana")]
    #[case::empty_throttle("input throttle:")]
    #[case::invalid_queue("change queue:latest")]
    #[case::nan_threshold("intersect threshold:NaN")]
    #[case::high_threshold("intersect threshold:1.1")]
    #[case::negative_threshold("intersect threshold:-1")]
    #[case::bare_from_closest("click from:closest")]
    #[case::empty_parens_selector("click from:closest ( )")]
    #[case::empty_braces_selector("click from:find { }")]
    #[case::empty_target("click target:")]
    #[case::empty_from_group("click from:( )")]
    #[case::bare_root("intersect root")]
    #[case::second_spec_invalid("load, click from:")]
    fn rejects_invalid_trigger_specifications(#[case] value: &str) {
        assert!(Attribute::Trigger.validate(value).is_err());
    }
}

//! Zero-allocation bounded edit-distance helpers.

/// Returns the optimal string alignment distance between `a` and `b` when it is at most `limit`.
///
/// # Examples
///
/// ```
/// assert_eq!(sofi_types::text::bounded_osa("htmx", "xhmx", 2), Some(2));
/// assert_eq!(sofi_types::text::bounded_osa("xy", "yx", 1), Some(1));
/// assert_eq!(sofi_types::text::bounded_osa("alpha", "omega", 2), None);
/// ```
#[must_use]
pub fn bounded_osa(a: &str, b: &str, limit: usize) -> Option<usize> {
    bounded_edit(a, b, limit, true)
}

/// Returns the Levenshtein edit distance between `a` and `b` when it is at most `limit`.
///
/// # Examples
///
/// ```
/// assert_eq!(sofi_types::text::bounded_levenshtein("hx-target", "hx-targt", 2), Some(1));
/// assert_eq!(sofi_types::text::bounded_levenshtein("xy", "yx", 1), None);
/// assert_eq!(sofi_types::text::bounded_levenshtein("alpha", "omega", 2), None);
/// ```
#[must_use]
pub fn bounded_levenshtein(a: &str, b: &str, limit: usize) -> Option<usize> {
    bounded_edit(a, b, limit, false)
}

fn bounded_edit(a: &str, b: &str, limit: usize, allow_transpose: bool) -> Option<usize> {
    if a.chars().count().abs_diff(b.chars().count()) > limit {
        return None;
    }
    edit_step(a, b, limit, allow_transpose)
}

fn edit_step(mut a: &str, mut b: &str, limit: usize, allow_transpose: bool) -> Option<usize> {
    while let (Some((ca, rest_a)), Some((cb, rest_b))) = (split_first(a), split_first(b))
        && ca == cb
    {
        a = rest_a;
        b = rest_b;
    }
    let Some((ca, rest_a)) = split_first(a) else {
        let len = b.chars().count();
        return (len <= limit).then_some(len);
    };
    let Some((cb, rest_b)) = split_first(b) else {
        let len = a.chars().count();
        return (len <= limit).then_some(len);
    };
    let next_limit = limit.checked_sub(1)?;
    let transpose = allow_transpose
        .then(|| match (split_first(rest_a), split_first(rest_b)) {
            (Some((ca2, tail_a)), Some((cb2, tail_b))) if ca == cb2 && cb == ca2 => {
                edit_step(tail_a, tail_b, next_limit, true)
            }
            _ => None,
        })
        .flatten();
    [
        edit_step(rest_a, b, next_limit, allow_transpose),
        edit_step(a, rest_b, next_limit, allow_transpose),
        edit_step(rest_a, rest_b, next_limit, allow_transpose),
        transpose,
    ]
    .into_iter()
    .flatten()
    .min()
    .map(|d| d + 1)
}

fn split_first(text: &str) -> Option<(char, &str)> {
    let mut chars = text.chars();
    Some((chars.next()?, chars.as_str()))
}

#[cfg(test)]
mod tests {
    use crate::text::{bounded_levenshtein, bounded_osa};

    #[test]
    fn bounded_edit_matches_exact_and_transposed_distances() {
        assert_eq!(bounded_osa("", "", 2), Some(0));
        assert_eq!(bounded_osa("same", "same", 0), Some(0));
        assert_eq!(bounded_osa("xy", "yx", 1), Some(1));
        assert_eq!(bounded_levenshtein("xy", "yx", 1), None);
        assert_eq!(bounded_levenshtein("xy", "yx", 2), Some(2));
        // Restricted OSA forbids inserting inside an already-transposed pair.
        assert_eq!(bounded_osa("ca", "abc", 2), None);
        assert_eq!(bounded_osa("abc", "ca", 2), None);
        assert_eq!(bounded_osa("hx-targt", "hx-target", 2), Some(1));
        assert_eq!(bounded_osa("hx-swp", "hx-swap", 2), Some(1));
        assert_eq!(bounded_osa("café", "cafe", 1), Some(1));
    }
}

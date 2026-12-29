//! Zero-allocation iterative `*` and `?` glob matcher.

type State<'p, 't> = (&'p str, &'t str, Option<(&'p str, &'t str)>);

pub(crate) fn matches_glob(pattern: &str, text: &str) -> bool {
    if pattern.contains('?') {
        return matches_wildcards(pattern, text);
    }
    let Some((prefix, suffix)) = pattern.split_once('*') else { return pattern == text };
    if suffix.contains('*') {
        return matches_wildcards(pattern, text);
    }
    text.strip_prefix(prefix).is_some_and(|rest| rest.ends_with(suffix))
}

fn matches_wildcards(pattern: &str, text: &str) -> bool {
    let mut state = Some((pattern, text, None));
    while let Some(current) = state
        && !(current.0.is_empty() && current.1.is_empty())
    {
        state = step(current);
    }
    state.is_some()
}

fn step<'p, 't>((pattern, text, star): State<'p, 't>) -> Option<State<'p, 't>> {
    if let Some(('*', rest_pat)) = split_first(pattern) {
        return Some((rest_pat, text, Some((rest_pat, text))));
    }
    if let (Some((pc, rest_pat)), Some((tc, rest_text))) = (split_first(pattern), split_first(text))
        && (pc == '?' || pc == tc)
    {
        return Some((rest_pat, rest_text, star));
    }
    let (star_pat, star_text) = star?;
    let (_, next_text) = split_first(star_text)?;
    Some((star_pat, next_text, Some((star_pat, next_text))))
}

fn split_first(text: &str) -> Option<(char, &str)> {
    let mut chars = text.chars();
    Some((chars.next()?, chars.as_str()))
}

#[cfg(test)]
mod tests {
    use crate::glob::matches_glob;

    #[test]
    fn matches_star_and_question_globs() {
        assert!(matches_glob("", ""));
        assert!(matches_glob("*", ""));
        assert!(matches_glob("***", "abc"));
        assert!(matches_glob("sl-*", "sl-button"));
        assert!(!matches_glob("sl-*", "md-button"));
        assert!(matches_glob("a?c", "abc"));
        assert!(matches_glob("a?c", "aéc"));
        assert!(!matches_glob("a?c", "ac"));
        assert!(matches_glob("*.css", "dist/theme.css"));
        assert!(matches_glob("ab*bc", "abbc"));
        assert!(!matches_glob("ab*bc", "abc"));
        assert!(matches_glob("a*?c", "aéc"));
        assert!(!matches_glob("a*?c", "ac"));
        assert!(matches_glob("a*b*c", "a_b_x_b_c"));
        assert!(!matches_glob("a*b", "axxxbc"));
    }
}

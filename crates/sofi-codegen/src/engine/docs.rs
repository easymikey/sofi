//! Doc comments and deprecation attributes.

use std::collections::BTreeSet;

use proc_macro2::{Delimiter, Ident, TokenStream, TokenTree};
use quote::quote;

use crate::ir::{Deprecated, Element, Named};

/// `#[doc]` attributes for the lines of `description`, none when absent. The
/// text is manifest input: see `inert_markdown`.
#[must_use]
pub(crate) fn description(description: Option<&str>) -> Option<TokenStream> {
    let description = description?;
    let normalized =
        description.contains('\r').then(|| description.replace("\r\n", "\n").replace('\r', "\n"));
    let mut prose = inert_markdown(normalized.as_deref().unwrap_or(description)).peekable();
    let lines = std::iter::from_fn(|| {
        let line = prose.next()?;
        // Joining lines with `\n` and reading them with `lines()` omitted a final blank.
        match line.as_str() {
            "" if prose.peek().is_none() => None,
            "" => Some(line),
            _ => Some(format!(" {line}")),
        }
    });
    Some(quote! { #(#[doc = #lines])* })
}

/// `text` for the inside of a code span of a generated doc line: one line, and
/// no backtick that could end the span.
pub(crate) fn code(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '`' => '\'',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect()
}

/// `text` for a generated doc line outside of code spans: one line, with
/// `<`, `&` and `[` escaped.
pub(in crate::engine) fn prose_text(text: &str) -> String {
    escaped_line(&text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect::<String>())
}

/// The fence a line opens or closes: its character and length, and the text
/// after it.
fn fence(line: &str) -> Option<(char, usize, &str)> {
    let indent = line.len() - line.trim_start_matches(' ').len();
    let rest = line.get(indent..).filter(|_| indent < 4)?;
    let mark = rest.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let length = rest.chars().take_while(|c| *c == mark).count();
    let after = rest.get(length..)?;
    (length >= 3 && !(mark == '`' && after.contains('`'))).then_some((mark, length, after))
}

/// Backslash-escapes a fence that follows only container marks (`>`, `-`,
/// `1.`): a fence inside a quote or list item is not tracked, so none may form.
fn without_nested_fence(line: &str) -> String {
    let body = line.trim_start_matches(|c: char| {
        c.is_ascii_digit() || matches!(c, '>' | '-' | '*' | '+' | '.' | ')' | ' ' | '\t')
    });
    let nested = body.starts_with("```") || body.starts_with("~~~");
    let head = line.strip_suffix(body).unwrap_or_default();
    if nested { format!("{head}\\{body}") } else { line.to_owned() }
}

/// `line` with `<`, `&` and `[` turned into text outside of code spans, so no
/// inline HTML, entity or link (intra-doc ones too) survives.
fn escaped_line(line: &str) -> String {
    std::iter::successors(Some(("", line)), |(_, rest)| escape_step(rest))
        .map(|(piece, _)| piece)
        .collect()
}

/// The escaped text of the first token of `rest` (a char, a backslash pair or
/// a code span) and what follows it; none at the end.
fn escape_step(rest: &str) -> Option<(&str, &str)> {
    let c = rest.chars().next()?;
    let (first, after) = rest.split_at_checked(c.len_utf8())?;
    Some(match (c, after.chars().next()) {
        ('`', _) => code_span(rest),
        // `[text](https://…)` names its target: no intra-doc link, no script URL.
        ('[', _) if is_web_link(after) => (first, after),
        ('\\', Some(next)) if next.is_ascii_punctuation() => {
            let (pair, beyond) = rest.split_at_checked(2)?;
            (escaped_char(next, pair), beyond)
        }
        _ => (escaped_char(c, first), after),
    })
}

/// Whether `after`, the text after a `[`, is `text](http://…` or `text](https://…`.
fn is_web_link(after: &str) -> bool {
    let Some(tail) = after.find(['[', ']']).and_then(|at| after.get(at..)) else {
        return false;
    };
    tail.starts_with("](https://") || tail.starts_with("](http://")
}

fn escaped_char(c: char, original: &str) -> &str {
    match c {
        '<' => "&lt;",
        '&' => "&amp;",
        '[' => "\\[",
        _ => original,
    }
}

/// The code span at the start of `rest` (which starts with a backtick) kept
/// as it is, and what follows it; the run of backticks alone when it is not
/// closed.
fn code_span(rest: &str) -> (&str, &str) {
    let body = rest.trim_start_matches('`');
    let run = rest.len() - body.len();
    let ticks = rest.get(..run).unwrap_or_default();
    body.match_indices(ticks)
        .find_map(|(at, _)| {
            let (before, tail) = (body.get(..at)?, body.get(at + run..)?);
            let end = (!before.ends_with('`') && !tail.starts_with('`'))
                .then_some(rest.len() - tail.len())?;
            rest.split_at_checked(end)
        })
        .unwrap_or((ticks, body))
}

/// A line outside a fence: indented by at most three columns (a tab is four),
/// so it is never an indented code block but a list may still nest, escaped.
fn prose(line: &str) -> String {
    let text = line.trim_start_matches([' ', '\t']);
    let indent = line.strip_suffix(text).unwrap_or_default();
    let columns: usize = indent.chars().map(|c| if c == '\t' { 4 } else { 1 }).sum();
    let pad = " ".repeat(if text.is_empty() { 0 } else { columns.min(3) });
    format!("{pad}{}", escaped_line(&without_nested_fence(text)))
}

/// `text` as markdown that rustdoc shows as prose and never runs or renders as
/// HTML: fenced blocks get the info string `text`, so they are no doctests;
/// outside fences indentation is capped at three columns (no indented code block), a fence
/// inside a quote or a list item is escaped, and `<`, `&` and `[` become text
/// (no HTML, entity or link) outside of code spans.
fn inert_markdown(text: &str) -> impl Iterator<Item = String> {
    text.lines().scan(None, |open, line| {
        let (kept, next) = fence_step(*open, line);
        *open = next;
        Some(kept)
    })
}

/// The open fence (character and length): the text `line` becomes, and the
/// fence open after it. An opener is written at column 0 with the info string
/// `text`, so no container can hold it.
fn fence_step(open: Option<(char, usize)>, line: &str) -> (String, Option<(char, usize)>) {
    match (open, fence(line)) {
        (Some((mark, length)), Some((m, l, after)))
            if m == mark && l >= length && after.trim().is_empty() =>
        {
            (line.to_owned(), None)
        }
        (Some(open), _) => (line.to_owned(), Some(open)),
        (None, Some((mark, length, _))) => {
            (format!("{}text", mark.to_string().repeat(length)), Some((mark, length)))
        }
        (None, None) => (prose(line), None),
    }
}

/// A `# title` doc section listing `items`, none when there are none.
fn section<'a>(
    title: &'a str,
    items: impl ExactSizeIterator<Item = (&'a str, &'a str)>,
) -> Option<String> {
    if items.len() == 0 {
        return None;
    }
    Some(["# ", title, "\n"].into_iter().chain(items.flat_map(section_line)).collect())
}

fn section_line<'a>((name, text): (&'a str, &'a str)) -> [&'a str; 6] {
    let (tick, name) = if name.is_empty() { ("", "default") } else { ("`", name) };
    let separator = if text.is_empty() { "" } else { ": " };
    ["\n- ", tick, name, tick, separator, text]
}

/// The element rustdoc: summary, description, then lists of its slots,
/// events, CSS custom properties, CSS parts and methods.
pub(in crate::engine) fn element(element: &Element) -> Option<TokenStream> {
    let style = &element.style;
    let events = element.events.iter().map(|event| {
        let description = event.description.as_deref().unwrap_or_default();
        (event.name.as_str(), description.lines().next().unwrap_or_default().trim())
    });
    let properties = style
        .css_custom_properties
        .iter()
        .map(|item| (item.name.as_str(), item.description.as_str()));
    let sections = [
        section("Slots", pairs(&style.slots)),
        section("Events", events),
        section("CSS custom properties", properties),
        section("CSS parts", pairs(&style.parts)),
        section("Methods", pairs(&element.methods)),
    ];
    let mut blocks = [element.summary.as_deref(), element.description.as_deref()]
        .into_iter()
        .chain(sections.iter().map(Option::as_deref))
        .flatten();
    let first = blocks.next()?;
    let text: String =
        std::iter::once(first).chain(blocks.flat_map(|block| ["\n\n", block])).collect();
    description(Some(&text))
}

fn pairs(list: &[Named]) -> impl ExactSizeIterator<Item = (&str, &str)> {
    list.iter().map(|item| (item.name.as_str(), item.description.as_str()))
}

/// `note` as the one inert line of a `#[deprecated]` note: rustdoc renders it
/// as markdown, so lines are joined and `prose` escapes what is left.
fn note_line(note: &str) -> String {
    let words: Vec<&str> = note
        .split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|word| !word.is_empty())
        .collect();
    prose(&words.join(" "))
}

fn marked(value: &Deprecated) -> bool {
    match value {
        Deprecated::Flag(flag) => *flag,
        Deprecated::Note(note) => note != "false",
    }
}

/// `#[deprecated]` with an optional note as one line of inert markdown.
pub(in crate::engine) fn deprecation(deprecated: Option<&Deprecated>) -> Option<TokenStream> {
    match deprecated.filter(|value| marked(value))? {
        Deprecated::Note(note) if note != "true" && !note.trim().is_empty() => {
            let note = note_line(note);
            Some(quote! { #[deprecated(note = #note)] })
        }
        Deprecated::Flag(_) | Deprecated::Note(_) => Some(quote! { #[deprecated] }),
    }
}

/// Whether `element` is deprecated or has a deprecated attribute: its impls
/// use the marked items and carry `#[allow(deprecated)]`.
pub(in crate::engine) fn touches_deprecated(element: &Element) -> bool {
    element.deprecated.as_ref().is_some_and(marked)
        || element.attributes.iter().any(|attr| attr.deprecated.as_ref().is_some_and(marked))
}

fn ends_item(tree: &TokenTree) -> bool {
    matches!(tree, TokenTree::Punct(p) if p.as_char() == ';')
        || matches!(tree, TokenTree::Group(g) if g.delimiter() == Delimiter::Brace)
}

/// Writes `tokens` one top-level item per line without parsing with `syn`.
pub(in crate::engine) fn write_raw_items(
    tokens: &TokenStream,
    f: &mut core::fmt::Formatter<'_>,
) -> core::fmt::Result {
    let trees: Vec<TokenTree> = tokens.clone().into_iter().collect();
    trees
        .split_inclusive(ends_item)
        .map(|slice| slice.iter().cloned().collect::<TokenStream>())
        .try_for_each(|item| writeln!(f, "{item}"))
}

/// Suppress warnings on generated items only. An impl of a marked type
/// also needs `allow(deprecated)` before its `allow(dead_code)`.
pub(in crate::engine) fn allow_generated(tokens: TokenStream) -> TokenStream {
    let trees: Vec<TokenTree> = tokens.into_iter().collect();
    let marked: BTreeSet<String> =
        trees.split_inclusive(ends_item).filter_map(marked_type_name).collect();
    trees.split_inclusive(ends_item).flat_map(|slice| annotate_item(slice, &marked)).collect()
}

fn split_attrs(slice: &[TokenTree]) -> (&[TokenTree], &[TokenTree]) {
    let mut rest = slice;
    while let [TokenTree::Punct(hash), TokenTree::Group(group), tail @ ..] = rest
        && hash.as_char() == '#'
        && group.delimiter() == Delimiter::Bracket
    {
        rest = tail;
    }
    let attr_len = slice.len() - rest.len();
    let attrs = slice.get(..attr_len).unwrap_or_default();
    (attrs, rest)
}

fn skip_visibility(rest: &[TokenTree]) -> &[TokenTree] {
    match rest {
        [TokenTree::Ident(id), TokenTree::Group(group), tail @ ..]
            if id == "pub" && group.delimiter() == Delimiter::Parenthesis =>
        {
            tail
        }
        [TokenTree::Ident(id), tail @ ..] if id == "pub" => tail,
        _ => rest,
    }
}

fn is_deprecated_group(group: &proc_macro2::Group) -> bool {
    group.delimiter() == Delimiter::Bracket
        && matches!(group.stream().into_iter().next(), Some(TokenTree::Ident(id)) if id == "deprecated")
}

fn has_deprecated_attr(trees: &[TokenTree]) -> bool {
    trees.windows(2).any(|pair| {
        matches!(
            pair,
            [TokenTree::Punct(hash), TokenTree::Group(group)]
                if hash.as_char() == '#' && is_deprecated_group(group)
        )
    })
}

fn as_body_group(tree: &TokenTree) -> Option<&proc_macro2::Group> {
    match tree {
        TokenTree::Group(group)
            if matches!(group.delimiter(), Delimiter::Brace | Delimiter::Parenthesis) =>
        {
            Some(group)
        }
        TokenTree::Group(_) | TokenTree::Ident(_) | TokenTree::Punct(_) | TokenTree::Literal(_) => {
            None
        }
    }
}

fn has_deprecated_in_body(tail: &[TokenTree]) -> bool {
    tail.iter().filter_map(as_body_group).any(|group| {
        let inner: Vec<TokenTree> = group.stream().into_iter().collect();
        has_deprecated_attr(&inner)
    })
}

fn marked_type_name(slice: &[TokenTree]) -> Option<String> {
    let (attrs, rest) = split_attrs(slice);
    let [TokenTree::Ident(kw), TokenTree::Ident(name), tail @ ..] = skip_visibility(rest) else {
        return None;
    };
    if kw != "struct" && kw != "enum" {
        return None;
    }
    (has_deprecated_attr(attrs) || has_deprecated_in_body(tail)).then(|| name.to_string())
}

fn impl_target_ident(rest: &[TokenTree]) -> Option<&Ident> {
    let impl_rest = match rest {
        [TokenTree::Ident(id), tail @ ..] if id == "unsafe" => tail,
        _ => rest,
    };
    let [TokenTree::Ident(kw), header_and_body @ ..] = impl_rest else {
        return None;
    };
    if kw != "impl" {
        return None;
    }
    let [header @ .., TokenTree::Group(body)] = header_and_body else {
        return None;
    };
    if body.delimiter() != Delimiter::Brace {
        return None;
    }
    let scanned = header.iter().try_fold((0usize, None), |(depth, target), tree| match tree {
        TokenTree::Punct(p) if p.as_char() == '<' => {
            core::ops::ControlFlow::Continue((depth + 1, target))
        }
        TokenTree::Punct(p) if p.as_char() == '>' => {
            core::ops::ControlFlow::Continue((depth.saturating_sub(1), target))
        }
        TokenTree::Ident(id) if depth == 0 && id == "where" => {
            core::ops::ControlFlow::Break(target)
        }
        TokenTree::Ident(id) if depth == 0 => core::ops::ControlFlow::Continue((depth, Some(id))),
        TokenTree::Group(_) | TokenTree::Ident(_) | TokenTree::Punct(_) | TokenTree::Literal(_) => {
            core::ops::ControlFlow::Continue((depth, target))
        }
    });
    match scanned {
        core::ops::ControlFlow::Continue((_, id)) | core::ops::ControlFlow::Break(id) => id,
    }
}

fn needs_allow_dead_code(rest: &[TokenTree]) -> bool {
    let mut kw_rest = skip_visibility(rest);
    while let [TokenTree::Ident(id), tail @ ..] = kw_rest
        && (id == "unsafe" || id == "async")
    {
        kw_rest = tail;
    }
    matches!(
        kw_rest,
        [TokenTree::Ident(kw), ..]
            if kw == "struct"
                || kw == "enum"
                || kw == "impl"
                || kw == "fn"
                || kw == "const"
                || kw == "static"
                || kw == "type"
                || kw == "trait"
                || kw == "mod"
    )
}

fn annotate_item(slice: &[TokenTree], marked: &BTreeSet<String>) -> TokenStream {
    let (attrs, rest) = split_attrs(slice);
    let is_empty_or_semi =
        rest.is_empty() || matches!(rest, [TokenTree::Punct(p)] if p.as_char() == ';');
    let is_macro = matches!(rest, [TokenTree::Ident(id), ..] if id == "macro_rules")
        || rest
            .iter()
            .take_while(|tree| !matches!(tree, TokenTree::Group(_)))
            .any(|tree| matches!(tree, TokenTree::Punct(p) if p.as_char() == '!'));
    if is_empty_or_semi || is_macro {
        return slice.iter().cloned().collect();
    }
    let allow_deprecated = (!marked.is_empty())
        .then(|| impl_target_ident(rest))
        .flatten()
        .is_some_and(|target| marked.contains(&target.to_string()))
        .then(|| quote!(#[allow(deprecated)]));
    let allow_dead_code = needs_allow_dead_code(rest).then(|| quote!(#[allow(dead_code)]));
    quote! { #(#attrs)* #allow_deprecated #allow_dead_code #(#rest)* }
}

#[cfg(test)]
mod tests {
    use quote::quote;

    use crate::engine::docs::{description, prose_text};

    #[test]
    fn only_the_innermost_label_can_form_a_web_link() {
        let prefix = "[".repeat(4096);
        let text = format!(r"{prefix}[é](https://a) \! \< \[ ``<&`[``");
        assert_eq!(
            prose_text(&text),
            format!(r"{}[é](https://a) \! &lt; \[ ``<&`[``", r"\[".repeat(4096))
        );
    }

    #[test]
    fn doc_lines_normalize_cr_and_keep_only_internal_blanks() {
        let actual = description(Some("a\r\n\rb\n\n  ")).unwrap();
        let expected = quote!(#[doc = " a"] #[doc = ""] #[doc = " b"] #[doc = ""]);
        assert_eq!(actual.to_string(), expected.to_string());
    }

    #[test]
    fn rust_fences_in_descriptions_become_text() {
        let attrs = description(Some("Go.\n\n```rust\nrun();\n```"));
        assert!(attrs.is_some_and(|attrs| attrs.to_string().contains("```text")));
    }
}

//! Doc comments and deprecation attributes.

#[cfg(feature = "pretty")]
use std::collections::BTreeSet;

use super::{Deprecated, Element, Named, TokenStream, quote};

/// `#[doc]` attributes for the lines of `description`, none when absent. The
/// text is manifest input: see `inert_markdown`.
#[must_use]
pub(crate) fn docs(description: Option<&str>) -> Option<TokenStream> {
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
pub(crate) fn code_text(text: &str) -> String {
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
pub(super) fn prose_text(text: &str) -> String {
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
pub(super) fn element_docs(element: &Element) -> Option<TokenStream> {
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
    docs(Some(&text))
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
pub(super) fn deprecation(deprecated: Option<&Deprecated>) -> Option<TokenStream> {
    match deprecated.filter(|value| marked(value))? {
        Deprecated::Note(note) if note != "true" && !note.trim().is_empty() => {
            let note = note_line(note);
            Some(quote! { #[deprecated(note = #note)] })
        }
        Deprecated::Flag(_) | Deprecated::Note(_) => Some(quote! { #[deprecated] }),
    }
}

/// Whether `attrs` hold a `#[deprecated]`.
#[cfg(feature = "pretty")]
fn is_deprecated(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|attr| attr.path().is_ident("deprecated"))
}

/// Whether `element` is deprecated or has a deprecated attribute: its impls
/// use the marked items and carry `#[allow(deprecated)]`.
pub(super) fn touches_deprecated(element: &Element) -> bool {
    element.deprecated.as_ref().is_some_and(marked)
        || element.attributes.iter().any(|attr| attr.deprecated.as_ref().is_some_and(marked))
}

/// The name of a struct or enum deprecated directly or by a field or variant.
#[cfg(feature = "pretty")]
fn marked_name(item: &syn::Item) -> Option<String> {
    if let syn::Item::Struct(item) = item {
        return (is_deprecated(&item.attrs)
            || item.fields.iter().any(|field| is_deprecated(&field.attrs)))
        .then(|| item.ident.to_string());
    }
    if let syn::Item::Enum(item) = item {
        return (is_deprecated(&item.attrs)
            || item.variants.iter().any(|variant| is_deprecated(&variant.attrs)))
        .then(|| item.ident.to_string());
    }
    None
}

/// Suppress warnings on generated items only. An impl of a marked type
/// also needs `allow(deprecated)` before its `allow(dead_code)`.
#[cfg(feature = "pretty")]
pub(super) fn allow_generated(mut file: syn::File) -> syn::File {
    let marked: BTreeSet<String> = file.items.iter().filter_map(marked_name).collect();
    for item in &mut file.items {
        allow_deprecated_impl(item, &marked);
        with_allow_dead_code(item);
    }
    file
}

#[cfg(feature = "pretty")]
fn allow_deprecated_impl(item: &mut syn::Item, marked: &BTreeSet<String>) {
    if !marked.is_empty()
        && let syn::Item::Impl(item) = item
        && let syn::Type::Path(ty) = &*item.self_ty
        && ty
            .path
            .segments
            .last()
            .is_some_and(|segment| marked.contains(&segment.ident.to_string()))
    {
        item.attrs.resize_with(item.attrs.len() + 1, || syn::parse_quote!(#[allow(deprecated)]));
    }
}

/// Leave macro items untouched so `unused_attributes` does not fire.
#[cfg(feature = "pretty")]
fn with_allow_dead_code(item: &mut syn::Item) {
    if let syn::Item::Struct(syn::ItemStruct { attrs, .. })
    | syn::Item::Enum(syn::ItemEnum { attrs, .. })
    | syn::Item::Impl(syn::ItemImpl { attrs, .. })
    | syn::Item::Fn(syn::ItemFn { attrs, .. })
    | syn::Item::Const(syn::ItemConst { attrs, .. })
    | syn::Item::Static(syn::ItemStatic { attrs, .. })
    | syn::Item::Type(syn::ItemType { attrs, .. })
    | syn::Item::Trait(syn::ItemTrait { attrs, .. })
    | syn::Item::Mod(syn::ItemMod { attrs, .. }) = item
    {
        attrs.resize_with(attrs.len() + 1, || syn::parse_quote!(#[allow(dead_code)]));
    }
}

/// Attaches `#[allow(dead_code, deprecated)]` to every non-macro top-level item
/// without parsing with `syn`.
#[cfg(not(feature = "pretty"))]
pub(super) fn allow_items(tokens: TokenStream) -> TokenStream {
    let trees: Vec<proc_macro2::TokenTree> = tokens.into_iter().collect();
    trees.split_inclusive(ends_item).flat_map(annotate_item).collect()
}

#[cfg(not(feature = "pretty"))]
fn ends_item(tree: &proc_macro2::TokenTree) -> bool {
    matches!(tree, proc_macro2::TokenTree::Punct(p) if p.as_char() == ';')
        || matches!(
            tree,
            proc_macro2::TokenTree::Group(g) if g.delimiter() == proc_macro2::Delimiter::Brace
        )
}

#[cfg(not(feature = "pretty"))]
fn annotate_item(slice: &[proc_macro2::TokenTree]) -> TokenStream {
    use proc_macro2::{Delimiter, TokenTree};

    let mut rest = slice;
    while let [TokenTree::Punct(hash), TokenTree::Group(group), tail @ ..] = rest
        && hash.as_char() == '#'
        && group.delimiter() == Delimiter::Bracket
    {
        rest = tail;
    }
    let is_empty_or_semi =
        rest.is_empty() || matches!(rest, [TokenTree::Punct(p)] if p.as_char() == ';');
    let is_macro = matches!(rest, [TokenTree::Ident(id), ..] if id == "macro_rules")
        || rest
            .iter()
            .take_while(|tree| !matches!(tree, TokenTree::Group(_)))
            .any(|tree| matches!(tree, TokenTree::Punct(p) if p.as_char() == '!'));
    if is_empty_or_semi || is_macro {
        slice.iter().cloned().collect()
    } else {
        quote! { #[allow(dead_code, deprecated)] #(#slice)* }
    }
}

#[cfg(test)]
mod tests {
    use super::docs;

    #[test]
    fn only_the_innermost_label_can_form_a_web_link() {
        let prefix = "[".repeat(4096);
        let text = format!(r"{prefix}[é](https://a) \! \< \[ ``<&`[``");
        assert_eq!(
            super::prose_text(&text),
            format!(r"{}[é](https://a) \! &lt; \[ ``<&`[``", r"\[".repeat(4096))
        );
    }

    #[test]
    fn doc_lines_normalize_cr_and_keep_only_internal_blanks() {
        let actual = docs(Some("a\r\n\rb\n\n  ")).unwrap();
        let expected = quote::quote!(#[doc = " a"] #[doc = ""] #[doc = " b"] #[doc = ""]);
        assert_eq!(actual.to_string(), expected.to_string());
    }

    #[test]
    fn rust_fences_in_descriptions_become_text() {
        let attrs = docs(Some("Go.\n\n```rust\nrun();\n```"));
        assert!(attrs.is_some_and(|attrs| attrs.to_string().contains("```text")));
    }
}

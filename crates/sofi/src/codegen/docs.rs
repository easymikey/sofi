//! Doc comments and deprecation attributes.

#[cfg(feature = "pretty")]
use std::collections::BTreeSet;

use super::{Deprecated, Element, Named, TokenStream, quote};

/// `#[doc]` attributes for the lines of `description`, none when absent. The
/// text is manifest input: see `inert_markdown`.
#[must_use]
pub(crate) fn docs(description: Option<&str>) -> Option<TokenStream> {
    let text = inert_markdown(&description?.replace("\r\n", "\n").replace('\r', "\n"));
    let lines =
        text.lines().map(|line| if line.is_empty() { String::new() } else { format!(" {line}") });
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
    std::iter::successors(Some((String::new(), line)), |(_, rest)| escape_step(rest))
        .map(|(piece, _)| piece)
        .collect()
}

/// The escaped text of the first token of `rest` (a char, a backslash pair or
/// a code span) and what follows it; none at the end.
fn escape_step(rest: &str) -> Option<(String, &str)> {
    let c = rest.chars().next()?;
    let after = rest.get(c.len_utf8()..)?;
    let next = after.chars().next();
    let beyond = next.and_then(|next| after.get(next.len_utf8()..)).unwrap_or(after);
    Some(match (c, next) {
        ('`', _) => code_span(rest),
        // `[text](https://…)` names its target: no intra-doc link, no script URL.
        ('[', _) if is_web_link(after) => ("[".to_owned(), after),
        ('\\', Some(next @ ('<' | '&' | '['))) => (escaped_char(next), beyond),
        ('\\', Some(next)) if next.is_ascii_punctuation() => (format!("\\{next}"), beyond),
        _ => (escaped_char(c), after),
    })
}

/// Whether `after`, the text after a `[`, is `text](http://…` or `text](https://…`.
fn is_web_link(after: &str) -> bool {
    after.split_once(']').is_some_and(|(text, target)| {
        !text.contains('[') && (target.starts_with("(https://") || target.starts_with("(http://"))
    })
}

/// The text of `c` for markdown: `&lt;`, `&amp;`, `\[`, or itself.
fn escaped_char(c: char) -> String {
    match c {
        '<' => "&lt;".to_owned(),
        '&' => "&amp;".to_owned(),
        '[' => "\\[".to_owned(),
        c => c.to_string(),
    }
}

/// The code span at the start of `rest` (which starts with a backtick) kept
/// as it is, and what follows it; the run of backticks alone when it is not
/// closed.
fn code_span(rest: &str) -> (String, &str) {
    let body = rest.trim_start_matches('`');
    let run = rest.len() - body.len();
    let ticks = "`".repeat(run);
    let after = body.match_indices(&ticks).find_map(|(at, _)| {
        let (before, tail) = (body.get(..at)?, body.get(at + run..)?);
        (!before.ends_with('`') && !tail.starts_with('`')).then_some(tail)
    });
    match after {
        Some(tail) => (rest.strip_suffix(tail).unwrap_or(rest).to_owned(), tail),
        None => (ticks, body),
    }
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
fn inert_markdown(text: &str) -> String {
    text.lines()
        .scan(None, |open, line| {
            let (kept, next) = fence_step(*open, line);
            *open = next;
            Some(kept)
        })
        .collect::<Vec<_>>()
        .join("\n")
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
fn section(title: &str, items: &[(&str, &str)]) -> Option<String> {
    (!items.is_empty()).then(|| {
        let lines: Vec<String> = items
            .iter()
            .map(|(name, description)| match (*name, *description) {
                ("", "") => "- default".to_owned(),
                ("", text) => format!("- default: {text}"),
                (name, "") => format!("- `{name}`"),
                (name, text) => format!("- `{name}`: {text}"),
            })
            .collect();
        format!("# {title}\n\n{}", lines.join("\n"))
    })
}

/// The element rustdoc: summary, description, then lists of its slots,
/// events, CSS custom properties, CSS parts and methods.
pub(super) fn element_docs(element: &Element) -> Option<TokenStream> {
    let style = &element.style;
    let events: Vec<(&str, &str)> = element
        .events
        .iter()
        .map(|event| {
            let description = event.description.as_deref().unwrap_or_default();
            (event.name.as_str(), description.lines().next().unwrap_or_default().trim())
        })
        .collect();
    let css_custom_properties: Vec<(&str, &str)> = style
        .css_custom_properties
        .iter()
        .map(|item| (item.name.as_str(), item.description.as_str()))
        .collect();
    let blocks: Vec<String> = [
        element.summary.clone(),
        element.description.clone(),
        section("Slots", &pairs(&style.slots)),
        section("Events", &events),
        section("CSS custom properties", &css_custom_properties),
        section("CSS parts", &pairs(&style.parts)),
        section("Methods", &pairs(&element.methods)),
    ]
    .into_iter()
    .flatten()
    .collect();
    (!blocks.is_empty()).then(|| docs(Some(&blocks.join("\n\n")))).flatten()
}

/// Name and description pairs of `list`.
pub(super) fn pairs(list: &[Named]) -> Vec<(&str, &str)> {
    list.iter().map(|item| (item.name.as_str(), item.description.as_str())).collect()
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

/// `#[deprecated]` for a manifest `deprecated`, with its note when it has one,
/// as one line of inert markdown.
pub(super) fn deprecation(deprecated: Option<&Deprecated>) -> Option<TokenStream> {
    match deprecated? {
        Deprecated::Flag(false) => None,
        Deprecated::Note(note) if note == "false" => None,
        Deprecated::Flag(true) => Some(quote! { #[deprecated] }),
        Deprecated::Note(note) if note == "true" || note.trim().is_empty() => {
            Some(quote! { #[deprecated] })
        }
        Deprecated::Note(note) => {
            let note = note_line(note);
            Some(quote! { #[deprecated(note = #note)] })
        }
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
    deprecation(element.deprecated.as_ref()).is_some()
        || element
            .attributes
            .iter()
            .any(|attribute| deprecation(attribute.deprecated.as_ref()).is_some())
}

/// The name of `item` when it is a struct or enum that is deprecated or has a
/// deprecated field or variant.
#[cfg(feature = "pretty")]
fn marked_name(item: &syn::Item) -> Option<String> {
    if let syn::Item::Struct(item) = item {
        let fields = item.fields.iter().any(|field| is_deprecated(&field.attrs));
        return (is_deprecated(&item.attrs) || fields).then(|| item.ident.to_string());
    }
    if let syn::Item::Enum(item) = item {
        let variants = item.variants.iter().any(|variant| is_deprecated(&variant.attrs));
        return (is_deprecated(&item.attrs) || variants).then(|| item.ident.to_string());
    }
    None
}

/// `item` with `#[allow(deprecated)]` when it is an `impl` of a `marked` type.
#[cfg(feature = "pretty")]
fn allowed(item: syn::Item, marked: &BTreeSet<String>) -> syn::Item {
    let syn::Item::Impl(item) = item else {
        return item;
    };
    let touches = matches!(
        &*item.self_ty,
        syn::Type::Path(ty) if ty
            .path
            .segments
            .last()
            .is_some_and(|segment| marked.contains(&segment.ident.to_string()))
    );
    let allow: syn::Attribute = syn::parse_quote!(#[allow(deprecated)]);
    syn::Item::Impl(if touches {
        syn::ItemImpl { attrs: item.attrs.into_iter().chain([allow]).collect(), ..item }
    } else {
        item
    })
}

/// `file` with `#[allow(deprecated)]` on each `impl` of a struct or enum that
/// is deprecated or has a deprecated field or variant: those impls use the
/// marked items themselves, so only the user's own uses warn.
#[cfg(feature = "pretty")]
pub(super) fn allow_deprecated(file: syn::File) -> syn::File {
    let marked: BTreeSet<String> = file.items.iter().filter_map(marked_name).collect();
    let items = file.items.into_iter().map(|item| allowed(item, &marked)).collect();
    syn::File { items, ..file }
}

/// `file` with `#[allow(dead_code)]` on every generated item so crates using
/// only a subset of elements do not receive unused-code warnings.
#[cfg(feature = "pretty")]
pub(super) fn allow_dead_code(file: syn::File) -> syn::File {
    let items = file.items.into_iter().map(with_allow_dead_code).collect();
    syn::File { items, ..file }
}

/// Attaches `#[allow(dead_code)]` to an item that `dead_code` inspects, leaving
/// macro items untouched so `unused_attributes` does not fire.
#[cfg(feature = "pretty")]
fn with_allow_dead_code(item: syn::Item) -> syn::Item {
    let allow: syn::Attribute = syn::parse_quote!(#[allow(dead_code)]);
    let with_attr = |attrs: Vec<syn::Attribute>| attrs.into_iter().chain([allow]).collect();
    // `syn::Item` is non-exhaustive, so supported item kinds are matched individually.
    if let syn::Item::Struct(item) = item {
        syn::Item::Struct(syn::ItemStruct { attrs: with_attr(item.attrs), ..item })
    } else if let syn::Item::Enum(item) = item {
        syn::Item::Enum(syn::ItemEnum { attrs: with_attr(item.attrs), ..item })
    } else if let syn::Item::Impl(item) = item {
        syn::Item::Impl(syn::ItemImpl { attrs: with_attr(item.attrs), ..item })
    } else if let syn::Item::Fn(item) = item {
        syn::Item::Fn(syn::ItemFn { attrs: with_attr(item.attrs), ..item })
    } else if let syn::Item::Const(item) = item {
        syn::Item::Const(syn::ItemConst { attrs: with_attr(item.attrs), ..item })
    } else if let syn::Item::Static(item) = item {
        syn::Item::Static(syn::ItemStatic { attrs: with_attr(item.attrs), ..item })
    } else if let syn::Item::Type(item) = item {
        syn::Item::Type(syn::ItemType { attrs: with_attr(item.attrs), ..item })
    } else if let syn::Item::Trait(item) = item {
        syn::Item::Trait(syn::ItemTrait { attrs: with_attr(item.attrs), ..item })
    } else if let syn::Item::Mod(item) = item {
        syn::Item::Mod(syn::ItemMod { attrs: with_attr(item.attrs), ..item })
    } else {
        item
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
    fn rust_fences_in_descriptions_become_text() {
        let attrs = docs(Some("Go.\n\n```rust\nrun();\n```"));
        assert!(attrs.is_some_and(|attrs| attrs.to_string().contains("```text")));
    }
}

//! Discover template invocations in Rust token trees. Read markup from its
//! original source range: string values, hyphens and diagnostic lines matter.
use super::{Attribute, StartTag, is_doc_comment, is_name};
use proc_macro2::{Delimiter, Ident, TokenStream, TokenTree, token_stream::IntoIter};
use std::iter::Peekable;

pub(crate) fn maud_tags(source: &str) -> Vec<StartTag> {
    source.parse().map(|stream| walk(source, stream)).unwrap_or_default()
}

pub(crate) fn walk(source: &str, stream: TokenStream) -> Vec<StartTag> {
    let mut tokens = stream.into_iter().peekable();
    std::iter::from_fn(|| {
        let token = tokens.next()?;
        Some(item(source, token, &mut tokens))
    })
    .flatten()
    .collect()
}

fn item(source: &str, token: TokenTree, tokens: &mut Peekable<IntoIter>) -> Vec<StartTag> {
    match token {
        TokenTree::Group(group) => walk(source, group.stream()),
        TokenTree::Ident(name) if tokens.next_if(|t| punct(t, '!')).is_some() => {
            invocation(source, &name, tokens)
        }
        TokenTree::Ident(_) | TokenTree::Punct(_) | TokenTree::Literal(_) => Vec::new(),
    }
}

fn punct(token: &TokenTree, ch: char) -> bool {
    matches!(token, TokenTree::Punct(p) if p.as_char() == ch)
}

fn invocation(source: &str, name: &Ident, tokens: &mut Peekable<IntoIter>) -> Vec<StartTag> {
    if name == "macro_rules" {
        drop(tokens.next_if(|t| matches!(t, TokenTree::Ident(_))));
    }
    let Some(TokenTree::Group(group)) = tokens.next_if(|t| matches!(t, TokenTree::Group(_))) else {
        return Vec::new();
    };
    if name == "stringify" || name == "macro_rules" {
        return Vec::new();
    }
    if name != "html" && name != "maud_html" {
        return walk(source, group.stream());
    }
    let mut markup = group.stream().into_iter();
    if name == "maud_html" {
        drop(markup.find(|t| punct(t, ';')));
    }
    // Rust splices are opaque to markup but can contain distinct templates.
    block(source, markup, None).into_iter().chain(walk(source, group.stream())).collect()
}

fn block(source: &str, tokens: IntoIter, parent: Option<&str>) -> Vec<StartTag> {
    let mut tokens = tokens.filter(|t| !is_doc_comment(source, t)).peekable();
    std::iter::from_fn(|| markup_item(source, &mut tokens, parent)).flatten().collect()
}

fn braces(token: &TokenTree) -> bool {
    matches!(token, TokenTree::Group(g) if g.delimiter() == Delimiter::Brace)
}

fn brackets(token: &TokenTree) -> bool {
    matches!(token, TokenTree::Group(g) if g.delimiter() == Delimiter::Bracket)
}

fn eat(tokens: &mut Peekable<impl Iterator<Item = TokenTree>>, ch: char) -> bool {
    tokens.next_if(|t| punct(t, ch)).is_some()
}

// Whitespace separates names. Keep contiguous hyphens, colons and numeric
// fragments using the original byte offsets, not TokenStream::to_string().
fn name<'a>(
    source: &'a str,
    tokens: &mut Peekable<impl Iterator<Item = TokenTree>>,
) -> Option<&'a str> {
    let mut range = tokens.peek()?.span().byte_range();
    range.end = range.start;
    while let Some(token) = tokens.next_if(|token| {
        let span = token.span().byte_range();
        span.start == range.end && source.get(span).is_some_and(|s| s.chars().all(is_name))
    }) {
        range.end = token.span().byte_range().end;
    }
    source.get(range).filter(|s| !s.is_empty())
}

fn markup_item(
    source: &str,
    tokens: &mut Peekable<impl Iterator<Item = TokenTree>>,
    parent: Option<&str>,
) -> Option<Vec<StartTag>> {
    let line = tokens.peek()?.span().start().line;
    if eat(tokens, '@') {
        statement(tokens);
        return Some(vec![]);
    }
    if let Some(TokenTree::Group(g)) = tokens.next_if(braces) {
        return Some(block(source, g.stream().into_iter(), parent));
    }
    let Some(name) = name(source, tokens) else {
        tokens.next()?;
        return Some(vec![]);
    };
    let attributes = std::iter::from_fn(|| attribute(source, tokens)).collect();
    let tag =
        StartTag { name: name.to_owned(), line, parent: parent.map(str::to_owned), attributes };
    if let Some(TokenTree::Group(g)) = tokens.next_if(braces) {
        let children = block(source, g.stream().into_iter(), Some(name));
        Some(std::iter::once(tag).chain(children).collect())
    } else if eat(tokens, ';') || tokens.peek().is_none() {
        Some(vec![tag])
    } else {
        Some(vec![])
    }
}

// Stop before a directive body so its children retain the enclosing parent.
fn statement(tokens: &mut Peekable<impl Iterator<Item = TokenTree>>) {
    while tokens.next_if(|t| !braces(t) && !punct(t, ';')).is_some() {}
    eat(tokens, ';');
}

fn attribute(
    source: &str,
    tokens: &mut Peekable<impl Iterator<Item = TokenTree>>,
) -> Option<Attribute> {
    while eat(tokens, '.') || eat(tokens, '#') {
        skip_shorthand(source, tokens);
    }
    let name = name(source, tokens)
        .map(str::to_owned)
        .or_else(|| string_literal(tokens.next_if(|t| matches!(t, TokenTree::Literal(_)))?))?;
    let value = if eat(tokens, '=') {
        value(tokens)
    } else {
        eat(tokens, '?');
        drop(tokens.next_if(brackets));
        None
    };
    Some((name, value))
}

fn skip_shorthand(source: &str, tokens: &mut Peekable<impl Iterator<Item = TokenTree>>) {
    if name(source, tokens).is_none() {
        drop(tokens.next_if(|t| !braces(t) && !punct(t, ';')));
    }
    drop(tokens.next_if(brackets));
}

fn value(tokens: &mut Peekable<impl Iterator<Item = TokenTree>>) -> Option<String> {
    let token = tokens.next_if(|t| !punct(t, ';'))?;
    if punct(&token, '@') {
        skip_branches(tokens);
        return None;
    }
    string_literal(token)
}

fn string_literal(token: TokenTree) -> Option<String> {
    let TokenTree::Literal(literal) = token else { return None };
    let syn::Lit::Str(value) = syn::Lit::new(literal) else { return None };
    Some(value.value())
}

fn skip_branches(tokens: &mut Peekable<impl Iterator<Item = TokenTree>>) {
    statement(tokens);
    while tokens.next_if(braces).is_some() && eat(tokens, '@') {
        statement(tokens);
    }
}

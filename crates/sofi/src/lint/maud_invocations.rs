//! Discover template invocations in Rust token trees. Read markup from its
//! original source range: string values, hyphens and diagnostic lines matter.
use super::{Attribute, StartTag, is_doc_comment};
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

// Maud joins fragments around separators even across whitespace and comments.
fn name(tokens: &mut Peekable<impl Iterator<Item = TokenTree>>) -> Option<String> {
    let fragment = |token: &TokenTree| matches!(token, TokenTree::Ident(_) | TokenTree::Literal(_));
    let first = tokens.next_if(fragment)?;
    let tail = std::iter::from_fn(|| {
        let separator = tokens.next_if(|t| punct(t, '-') || punct(t, ':'))?;
        Some(std::iter::once(separator).chain(tokens.next_if(fragment)))
    });
    Some(
        std::iter::once(first)
            .chain(tail.flatten())
            .map(|token| string_literal(&token).unwrap_or_else(|| token.to_string()))
            .collect(),
    )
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
    // A standalone literal is text, not the start of an element name.
    if tokens.next_if(|t| matches!(t, TokenTree::Literal(_))).is_some() {
        return Some(vec![]);
    }
    let Some(name) = name(tokens) else {
        tokens.next()?;
        return Some(vec![]);
    };
    let attributes = std::iter::from_fn(|| attribute(tokens)).collect();
    let tag = StartTag { name, line, parent: parent.map(str::to_owned), attributes };
    if let Some(TokenTree::Group(g)) = tokens.next_if(braces) {
        let children = block(source, g.stream().into_iter(), Some(&tag.name));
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

fn attribute(tokens: &mut Peekable<impl Iterator<Item = TokenTree>>) -> Option<Attribute> {
    while eat(tokens, '.') || eat(tokens, '#') {
        skip_shorthand(tokens);
    }
    let name = name(tokens)?;
    let value = if eat(tokens, '=') {
        value(tokens)
    } else {
        eat(tokens, '?');
        drop(tokens.next_if(brackets));
        None
    };
    Some((name, value))
}

fn skip_shorthand(tokens: &mut Peekable<impl Iterator<Item = TokenTree>>) {
    if name(tokens).is_none() {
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
    string_literal(&token)
}

fn string_literal(token: &TokenTree) -> Option<String> {
    let TokenTree::Literal(literal) = token else { return None };
    let syn::Lit::Str(value) = syn::Lit::new(literal.clone()) else { return None };
    Some(value.value())
}

fn skip_branches(tokens: &mut Peekable<impl Iterator<Item = TokenTree>>) {
    statement(tokens);
    while tokens.next_if(braces).is_some() && eat(tokens, '@') {
        statement(tokens);
    }
}

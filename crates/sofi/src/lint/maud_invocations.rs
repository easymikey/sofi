//! Discover template invocations in Rust token trees. Read markup from its
//! original source range: string values, hyphens and diagnostic lines matter.
use super::{Cursor, StartTag, maud_block};
use proc_macro2::{Group, Ident, TokenStream, TokenTree, token_stream::IntoIter};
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
        TokenTree::Ident(name)
            if tokens.next_if(|t| punct(t, '!')).is_some() && is_macro_name(&name) =>
        {
            invocation(source, &name, tokens)
        }
        TokenTree::Ident(_) | TokenTree::Punct(_) | TokenTree::Literal(_) => Vec::new(),
    }
}

// A keyword followed by `!` can begin a Rust expression (`if !(...)`),
// not an opaque macro call. Leave the following group for the normal walk.
fn is_macro_name(name: &Ident) -> bool {
    syn::parse2::<Ident>(TokenTree::Ident(name.clone()).into()).is_ok()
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
    let tags = markup(source, &group, name == "maud_html");
    // Maud's markup walker intentionally skips Rust splices. A splice can
    // contain a distinct template from another kit; discover that separately.
    tags.into_iter().chain(walk(source, group.stream())).collect()
}

fn markup(source: &str, group: &Group, direct: bool) -> Vec<StartTag> {
    let start = if direct {
        group.stream().into_iter().find(|t| punct(t, ';')).map(|t| t.span())
    } else {
        Some(group.span_open())
    };
    let Some(start) = start else { return Vec::new() };
    let range = start.byte_range().end..group.span_close().byte_range().start;
    let Some(rest) = source.get(range) else { return Vec::new() };
    maud_block(Cursor { rest, line: start.end().line }, None).0
}

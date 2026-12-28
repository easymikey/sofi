//! Discover template invocations in Rust token trees. Read markup from its
//! original source range: string values, hyphens and diagnostic lines matter.
use std::iter::Peekable;

use proc_macro2::{Delimiter, Group, TokenStream, TokenTree, token_stream::IntoIter};

use crate::lint::{Attribute, Levels, StartTag, enter, is_doc_comment};

pub(crate) enum Event {
    Token(TokenTree),
    Tag(StartTag),
}

pub(crate) fn maud_tags(source: &str) -> Vec<StartTag> {
    let Ok(stream) = source.parse() else { return Vec::new() };
    walk(source, stream)
        .filter_map(|event| match event {
            Event::Token(_) => None,
            Event::Tag(tag) => Some(tag),
        })
        .collect()
}

#[derive(Clone, Copy)]
enum Invocation {
    Html,
    Bound,
    Definition,
    Quoted,
}

// Track macro syntax without consuming lookahead: --used still needs to see
// every identifier and literal, including those inside inert macro bodies.
#[derive(Default)]
enum Context {
    #[default]
    Rust,
    Name(Invocation),
    Bang(Invocation),
    Inert,
}

fn observe(context: &mut Context, token: &TokenTree) {
    *context = match (&*context, token) {
        (Context::Inert, _) => Context::Inert,
        (Context::Name(kind), t) if punct(t, '!') => Context::Bang(*kind),
        (Context::Bang(Invocation::Definition), TokenTree::Ident(_)) => {
            Context::Bang(Invocation::Quoted)
        }
        (_, TokenTree::Ident(name)) if name == "html" => Context::Name(Invocation::Html),
        (_, TokenTree::Ident(name)) if name == "maud_html" => Context::Name(Invocation::Bound),
        (_, TokenTree::Ident(name)) if name == "macro_rules" => {
            Context::Name(Invocation::Definition)
        }
        (_, TokenTree::Ident(name)) if name == "stringify" => Context::Name(Invocation::Quoted),
        _ => Context::Rust,
    };
}

type Block<I> = (Peekable<I>, Option<String>);

fn markup_step<I: Iterator<Item = TokenTree>>(
    blocks: &mut Levels<Option<Block<I>>>,
    tokens_for: impl Fn(IntoIter) -> Peekable<I>,
) -> Option<Event> {
    let (tokens, parent) = blocks.current()?.as_mut()?;
    let Some(first) = tokens.peek() else {
        blocks.leave();
        return None;
    };
    let line = first.span().start().line;
    let (tag, children) = markup_item(tokens, parent.as_deref(), line);
    if let Some(children) = children {
        let enclosing = tag.as_ref().map(|t| t.name.clone()).or_else(|| parent.clone());
        enter(blocks, Some((tokens_for(children.into_iter()), enclosing)));
    }
    tag.map(Event::Tag)
}

type RustGroup = (IntoIter, Context);

fn rust_step<I: Iterator<Item = TokenTree>>(
    source: &str,
    rust: &mut Levels<Option<RustGroup>>,
    blocks: &mut Levels<Option<Block<I>>>,
    tokens_for: impl Fn(IntoIter) -> Peekable<I>,
) -> Option<Event> {
    let (tokens, context) = rust.current()?.as_mut()?;
    let Some(token) = tokens.next() else {
        rust.leave();
        return None;
    };
    if is_doc_comment(source, &token) {
        observe(context, &token);
        return None;
    }
    let TokenTree::Group(group) = &token else {
        observe(context, &token);
        return Some(Event::Token(token));
    };
    let (child, markup) = invocation(context, group);
    enter(rust, Some((group.stream().into_iter(), child)));
    if let Some(body) = markup {
        enter(blocks, Some((tokens_for(body), None)));
    }
    Some(Event::Token(token))
}

/// Stream Rust tokens and template starts together. Drain a matched template
/// before resuming the Rust walk to find nested templates in its splices.
pub(crate) fn walk(source: &str, stream: TokenStream) -> impl Iterator<Item = Event> {
    let mut rust = Levels::new();
    enter(&mut rust, Some((stream.into_iter(), Context::Rust)));
    let mut blocks = Levels::new();
    let tokens_for =
        move |tokens: IntoIter| tokens.filter(move |t| !is_doc_comment(source, t)).peekable();
    std::iter::from_fn(move || match (blocks.depth, rust.depth) {
        (0, 0) => None,
        (0, _) => Some(rust_step(source, &mut rust, &mut blocks, tokens_for)),
        _ => Some(markup_step(&mut blocks, tokens_for)),
    })
    .flatten()
}

fn punct(token: &TokenTree, ch: char) -> bool {
    matches!(token, TokenTree::Punct(p) if p.as_char() == ch)
}

fn invocation(context: &mut Context, group: &Group) -> (Context, Option<IntoIter>) {
    if matches!(context, Context::Inert) {
        return (Context::Inert, None);
    }
    match std::mem::take(context) {
        Context::Bang(Invocation::Definition | Invocation::Quoted) => (Context::Inert, None),
        Context::Bang(Invocation::Html) => (Context::Rust, Some(group.stream().into_iter())),
        Context::Bang(Invocation::Bound) => {
            let mut markup = group.stream().into_iter();
            drop(markup.find(|t| punct(t, ';')));
            (Context::Rust, Some(markup))
        }
        Context::Inert | Context::Name(_) | Context::Rust => (Context::Rust, None),
    }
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
    tokens: &mut Peekable<impl Iterator<Item = TokenTree>>,
    parent: Option<&str>,
    line: usize,
) -> (Option<StartTag>, Option<TokenStream>) {
    if eat(tokens, '@') {
        statement(tokens);
        return (None, None);
    }
    if let Some(TokenTree::Group(g)) = tokens.next_if(braces) {
        return (None, Some(g.stream()));
    }
    // A standalone literal is text, not the start of an element name.
    if tokens.next_if(|t| matches!(t, TokenTree::Literal(_))).is_some() {
        return (None, None);
    }
    let Some(name) = name(tokens) else {
        drop(tokens.next());
        return (None, None);
    };
    let component = name.contains('-');
    let (attributes, props): (_, TokenStream) =
        std::iter::from_fn(|| attribute(tokens, component)).unzip();
    let tag = StartTag { name, line, parent: parent.map(str::to_owned), attributes };
    match tokens.next_if(braces) {
        Some(TokenTree::Group(body)) if props.is_empty() => (Some(tag), Some(body.stream())),
        // Keep prop blocks separate so a directive cannot consume the next block.
        Some(body) => (Some(tag), Some(props.into_iter().chain([body]).collect())),
        None if eat(tokens, ';') || tokens.peek().is_none() => {
            (Some(tag), (!props.is_empty()).then_some(props))
        }
        None => (None, None),
    }
}

// Stop before a directive body so its children retain the enclosing parent.
fn statement(tokens: &mut Peekable<impl Iterator<Item = TokenTree>>) {
    while tokens.next_if(|t| !braces(t) && !punct(t, ';')).is_some() {}
    eat(tokens, ';');
}

fn attribute(
    tokens: &mut Peekable<impl Iterator<Item = TokenTree>>,
    component: bool,
) -> Option<(Attribute, TokenStream)> {
    while eat(tokens, '.') || eat(tokens, '#') {
        skip_shorthand(tokens);
    }
    let name = name(tokens)?;
    if !eat(tokens, '=') {
        eat(tokens, '?');
        drop(tokens.next_if(brackets));
        return Some(((name, None), TokenStream::new()));
    }
    if component
        && name != "style"
        && let Some(group) = tokens.next_if(braces)
    {
        return Some(((name, None), group.into()));
    }
    Some(((name, value(tokens)), TokenStream::new()))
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

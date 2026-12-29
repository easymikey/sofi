//! Scan Rust tokens and recognize Maud markup inside live template invocations.

use std::iter::Peekable;

use proc_macro2::{Delimiter, Group, TokenStream, TokenTree, token_stream::IntoIter};

use crate::used::{Scan, TokenContext, record_attribute, record_tag, scan_token, string_value};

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
        (_, TokenTree::Ident(name)) if name == "html" || name == "html_lazy" => {
            Context::Name(Invocation::Html)
        }
        (_, TokenTree::Ident(name)) if name == "maud_html" => Context::Name(Invocation::Bound),
        (_, TokenTree::Ident(name)) if name == "macro_rules" => {
            Context::Name(Invocation::Definition)
        }
        (_, TokenTree::Ident(name)) if name == "stringify" => Context::Name(Invocation::Quoted),
        _ => Context::Rust,
    };
}

// Each frame resumes where it yielded its child. Neither deep Rust groups
// nor nested Maud elements consume the thread stack.
fn walk<T>(root: T, mut next_child: impl FnMut(&mut T) -> Option<T>) {
    let mut stack = Vec::new();
    let mut frame = Some(stack.push_mut(root));
    while let Some(current) = frame {
        frame = match next_child(current) {
            Some(child) => Some(stack.push_mut(child)),
            None => resume_parent(&mut stack),
        };
    }
}

fn resume_parent<T>(stack: &mut Vec<T>) -> Option<&mut T> {
    drop(stack.pop());
    stack.last_mut()
}

pub(in crate::used) fn scan(stream: TokenStream, mentions: &mut Scan) {
    walk((stream.into_iter(), Context::Rust), |(tokens, context)| {
        next_group(tokens, context, mentions)
    });
}

fn next_group(
    tokens: &mut IntoIter,
    context: &mut Context,
    mentions: &mut Scan,
) -> Option<(IntoIter, Context)> {
    let mut previous = TokenContext::Normal;
    let group = without_docs(tokens)
        .find_map(|token| rust_token(token, context, &mut previous, mentions))?;
    let (child, markup) = invocation(context, &group);
    if let Some(body) = markup {
        scan_markup(body, mentions);
    }
    // Splices can contain further template invocations.
    Some((group.stream().into_iter(), child))
}

fn rust_token(
    token: TokenTree,
    context: &mut Context,
    previous: &mut TokenContext,
    mentions: &mut Scan,
) -> Option<Group> {
    if let TokenTree::Group(group) = token {
        return Some(group);
    }
    observe(context, &token);
    *previous = scan_token(token, *previous, mentions);
    None
}

fn scan_markup(body: IntoIter, mentions: &mut Scan) {
    let block = |tokens: IntoIter| without_docs(tokens).peekable();
    walk(block(body), |tokens| next_block(tokens, mentions).map(|child| block(child.into_iter())));
}

fn next_block(
    tokens: &mut Peekable<impl Iterator<Item = TokenTree>>,
    mentions: &mut Scan,
) -> Option<TokenStream> {
    std::iter::from_fn(|| {
        tokens.peek()?;
        Some(markup_item(tokens, mentions))
    })
    .flatten()
    .next()
}

// Rust tokenizes doc comments as `#[doc = "..."]`. Neither form renders markup.
fn without_docs(tokens: impl Iterator<Item = TokenTree>) -> impl Iterator<Item = TokenTree> {
    let mut attribute = false;
    tokens.filter(move |token| {
        let doc = attribute && is_doc_group(token);
        attribute = punct(token, '#') || (attribute && punct(token, '!'));
        !doc
    })
}

fn is_doc_group(token: &TokenTree) -> bool {
    let TokenTree::Group(group) = token else { return false };
    if group.delimiter() != Delimiter::Bracket {
        return false;
    }
    let mut tokens = group.stream().into_iter();
    matches!(tokens.next(), Some(TokenTree::Ident(name)) if name == "doc")
        && tokens.next().is_some_and(|t| punct(&t, '='))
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
    Some(std::iter::once(first).chain(tail.flatten()).map(fragment_text).collect())
}

fn fragment_text(token: TokenTree) -> String {
    if let TokenTree::Literal(literal) = token {
        return string_value(&literal).unwrap_or_else(|| literal.to_string());
    }
    token.to_string()
}

fn markup_item(
    tokens: &mut Peekable<impl Iterator<Item = TokenTree>>,
    mentions: &mut Scan,
) -> Option<TokenStream> {
    if eat(tokens, '@') {
        statement(tokens);
        return None;
    }
    if let Some(TokenTree::Group(g)) = tokens.next_if(braces) {
        return Some(g.stream());
    }
    // A standalone literal is text, not the start of an element name.
    if tokens.next_if(|t| matches!(t, TokenTree::Literal(_))).is_some() {
        return None;
    }
    let Some(name) = name(tokens) else {
        drop(tokens.next());
        return None;
    };
    let component = name.contains('-');
    let (attributes, props): (Vec<_>, TokenStream) =
        std::iter::from_fn(|| attribute(tokens, component))
            .filter(|(attr, prop)| attr.starts_with("data-") || !prop.is_empty())
            .unzip();
    let children = match tokens.next_if(braces) {
        Some(TokenTree::Group(body)) if props.is_empty() => Some(body.stream()),
        // Keep prop blocks separate so a directive cannot consume the next block.
        Some(body) => Some(props.into_iter().chain([body]).collect()),
        None if eat(tokens, ';') || tokens.peek().is_none() => (!props.is_empty()).then_some(props),
        None => return None,
    };
    record_tag(mentions, name);
    for attr in attributes {
        record_attribute(mentions, attr);
    }
    children
}

// Leave the directive body for the markup walk.
fn statement(tokens: &mut Peekable<impl Iterator<Item = TokenTree>>) {
    while tokens.next_if(|t| !braces(t) && !punct(t, ';')).is_some() {}
    eat(tokens, ';');
}

fn attribute(
    tokens: &mut Peekable<impl Iterator<Item = TokenTree>>,
    component: bool,
) -> Option<(String, TokenStream)> {
    while eat(tokens, '.') || eat(tokens, '#') {
        skip_shorthand(tokens);
    }
    let name = name(tokens)?;
    if !eat(tokens, '=') {
        eat(tokens, '?');
        drop(tokens.next_if(brackets));
        return Some((name, TokenStream::new()));
    }
    if component
        && name != "style"
        && let Some(group) = tokens.next_if(braces)
    {
        return Some((name, group.into()));
    }
    if tokens.next_if(|t| !punct(t, ';')).is_some_and(|t| punct(&t, '@')) {
        skip_branches(tokens);
    }
    Some((name, TokenStream::new()))
}

fn skip_shorthand(tokens: &mut Peekable<impl Iterator<Item = TokenTree>>) {
    if name(tokens).is_none() {
        drop(tokens.next_if(|t| !braces(t) && !punct(t, ';')));
    }
    drop(tokens.next_if(brackets));
}

fn skip_branches(tokens: &mut Peekable<impl Iterator<Item = TokenTree>>) {
    statement(tokens);
    while tokens.next_if(braces).is_some() && eat(tokens, '@') {
        statement(tokens);
    }
}

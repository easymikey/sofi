//! Readable `view!` and `rsx!` bodies. prettyplease prints macro bodies on
//! one long line, so components put a placeholder in the macro and the body
//! the backend printed as text is spliced in here, indented to the macro.

use core::fmt::{self, Write as _};
use std::collections::BTreeMap;
#[cfg(any(test, feature = "dioxus", feature = "leptos"))]
use std::collections::btree_map::Entry;

#[cfg(any(test, feature = "dioxus", feature = "leptos"))]
use proc_macro2::Ident;
use proc_macro2::{Delimiter, TokenStream, TokenTree};
#[cfg(any(test, feature = "dioxus", feature = "leptos"))]
use quote::format_ident;
#[cfg(any(feature = "dioxus", feature = "leptos"))]
use quote::quote;
#[cfg(any(test, feature = "dioxus", feature = "leptos"))]
use syn::ext::IdentExt as _;

use crate::engine::error::GenerationError;

/// Macro bodies by placeholder. A component names its body by the struct it
/// belongs to and a role, the macro it goes into: the placeholder of the
/// `view` body of `SlButton` is `__sofi_body_SlButton_view`.
#[derive(Debug, Default)]
pub(crate) struct Bodies {
    entries: BTreeMap<String, String>,
    first_duplicate: Option<String>,
}

impl Bodies {
    /// The identifier to put in the macro where the `role` body of `name`
    /// goes. [`Bodies::with`] keys the body by the text of this identifier,
    /// so raw identifiers (`r#type`) find their way back.
    #[cfg(any(test, feature = "dioxus", feature = "leptos"))]
    #[must_use]
    pub(crate) fn placeholder(name: &Ident, role: &str) -> Ident {
        format_ident!("{PREFIX}{}_{role}", name.unraw())
    }

    /// These bodies and `body` as the `role` body of `name`. A second body
    /// under the same name and role is an error when the file is printed.
    #[cfg(any(test, feature = "dioxus", feature = "leptos"))]
    #[must_use]
    pub(crate) fn with(self, name: &Ident, role: &str, body: String) -> Self {
        insert_entry(self, (Self::placeholder(name, role).to_string(), body))
    }

    /// The bodies of both.
    #[cfg(any(test, feature = "dioxus", feature = "leptos"))]
    #[must_use]
    pub(crate) fn merge(mut self, other: Self) -> Self {
        self.first_duplicate = self.first_duplicate.into_iter().chain(other.first_duplicate).min();
        other.entries.into_iter().fold(self, insert_entry)
    }

    /// Checks the printed `tokens` against the bodies.
    ///
    /// Each body needs one matching braced macro invocation. Check the whole
    /// module before splitting it into files with subsets of the bodies.
    ///
    /// # Errors
    ///
    /// Returns [`GenerationError`] when two bodies share a placeholder, when a doc, a
    /// string or a body contains one, when a body's placeholder is not exactly
    /// one identifier of `tokens` or a placeholder identifier has no body.
    pub(in crate::engine) fn verify(
        self,
        tokens: &TokenStream,
    ) -> Result<VerifiedBodies, GenerationError> {
        verify_bodies(&self.entries, self.first_duplicate, tokens)?;
        Ok(VerifiedBodies { entries: self.entries })
    }
}

/// Bodies verified against the unsplit module's tokens.
#[derive(Debug)]
pub(in crate::engine) struct VerifiedBodies {
    entries: BTreeMap<String, String>,
}

impl VerifiedBodies {
    /// `code`, the printed module or a file of it, with each
    /// `{ placeholder }` replaced by its body, indented one level deeper than
    /// the placeholder's line. A placeholder `code` lacks is skipped.
    pub(in crate::engine) fn apply<'a>(&'a self, code: &'a str) -> impl fmt::Display + 'a {
        fmt::from_fn(move |f| write_bodies(f, &self.entries, code))
    }

    /// The tokens of the body behind `placeholder`; none for any other name,
    /// or for a body that does not lex.
    #[cfg(any(test, feature = "pretty"))]
    pub(in crate::engine) fn tokens(&self, placeholder: &str) -> TokenStream {
        placeholder
            .starts_with(PREFIX)
            .then(|| self.entries.get(placeholder))
            .flatten()
            .and_then(|body| body.parse().ok())
            .unwrap_or_default()
    }
}

fn verify_bodies(
    entries: &BTreeMap<String, String>,
    first_duplicate: Option<String>,
    tokens: &TokenStream,
) -> Result<(), GenerationError> {
    if let Some(duplicate) = first_duplicate {
        return Err(GenerationError::DuplicateBody(duplicate));
    }
    if entries.is_empty() {
        return Ok(());
    }
    let scan = scan_tokens(tokens, entries);
    let in_bodies = entries.values().filter_map(|body| placeholder_in(entries, body));
    if let Some(hit) = in_bodies.chain(scan.placeholder_in_literal.as_ref()).min() {
        return Err(GenerationError::PlaceholderInText(hit.clone()));
    }
    let unmatched = entries
        .keys()
        .find(|placeholder| scan.occurrences.get(*placeholder) != Some(&Occurrence::Once))
        .or_else(|| scan.occurrences.keys().find(|ident| !entries.contains_key(*ident)))
        .cloned()
        .map(GenerationError::UnmatchedPlaceholder);
    unmatched.map(Err).unwrap_or(Ok(()))
}

#[cfg(any(test, feature = "dioxus", feature = "leptos"))]
fn insert_entry(mut bodies: Bodies, (key, body): (String, String)) -> Bodies {
    match bodies.entries.entry(key) {
        Entry::Vacant(slot) => {
            slot.insert(body);
        }
        Entry::Occupied(slot) => {
            bodies.first_duplicate =
                bodies.first_duplicate.into_iter().chain([slot.key().clone()]).min();
        }
    }
    bodies
}

// Most bodies and literals contain no prefix. Check that once per text, not once per key.
fn placeholder_in<'a>(entries: &'a BTreeMap<String, String>, text: &str) -> Option<&'a String> {
    if !text.contains(PREFIX) {
        return None;
    }
    entries.keys().find(|placeholder| text.contains(placeholder.as_str()))
}

fn write_bodies(
    f: &mut fmt::Formatter<'_>,
    entries: &BTreeMap<String, String>,
    code: &str,
) -> fmt::Result {
    if entries.is_empty() {
        return f.write_str(code);
    }
    let mut cursor = 0;
    let mut matches = code.match_indices(PREFIX);
    while let Some((open, close, body)) =
        matches.find_map(|(at, _)| splice_target(entries, code, cursor, at))
    {
        f.write_str(code.get(cursor..open).unwrap_or_default())?;
        write_spliced_body(f, code, open, body)?;
        cursor = close + 1;
    }
    f.write_str(code.get(cursor..).unwrap_or_default())
}

fn splice_target<'a>(
    entries: &'a BTreeMap<String, String>,
    code: &str,
    cursor: usize,
    at: usize,
) -> Option<(usize, usize, &'a str)> {
    let before = code.get(cursor..at)?.trim_end().strip_suffix('{')?;
    let open = cursor + before.len();
    let tail = code.get(at..)?;
    let len = tail.find(|c: char| c.is_whitespace() || c == '}')?;
    let body = entries.get(tail.get(..len)?)?;
    let rest = tail.get(len..)?.trim_start();
    let close = code.len() - rest.len();
    rest.strip_prefix('}')?;
    Some((open, close, body.as_str()))
}

#[derive(Debug, PartialEq, Eq)]
enum Occurrence {
    Once,
    Invalid,
}

/// What [`Bodies::verify`] looks at in the tokens, collected in one streaming
/// pass: placeholder occurrences and the lexically first placeholder found
/// inside a literal (docs are `#[doc = "…"]`).
#[derive(Debug, Default)]
struct Scan {
    occurrences: BTreeMap<String, Occurrence>,
    placeholder_in_literal: Option<String>,
}

fn scan_tokens(tokens: &TokenStream, entries: &BTreeMap<String, String>) -> Scan {
    let mut text = String::new();
    token_trees(tokens)
        .fold(Scan::default(), |scan, tree| scan_tree(scan, tree, entries, &mut text))
}

fn scan_tree(
    mut scan: Scan,
    (tree, role): (TokenTree, Option<&str>),
    entries: &BTreeMap<String, String>,
    text: &mut String,
) -> Scan {
    match tree {
        TokenTree::Literal(literal) => {
            text.clear();
            write!(text, "{literal}").unwrap_or_default();
            record_literal(&mut scan, entries, text);
        }
        TokenTree::Ident(ident) => {
            text.clear();
            write!(text, "{ident}").unwrap_or_default();
            record_ident(&mut scan, entries, text, role);
        }
        TokenTree::Group(_) | TokenTree::Punct(_) => {}
    }
    scan
}

fn record_ident(
    scan: &mut Scan,
    entries: &BTreeMap<String, String>,
    text: &str,
    role: Option<&str>,
) {
    let name = text.strip_prefix("r#").unwrap_or(text);
    if !name.starts_with(PREFIX) || (role.is_none() && !entries.contains_key(name)) {
        return;
    }
    // A known key anywhere else would make textual replacement ambiguous.
    let suffix = name.rsplit_once('_').map(|(_, suffix)| suffix);
    let occurrence = if name == text && role.is_some() && suffix == role {
        Occurrence::Once
    } else {
        Occurrence::Invalid
    };
    scan.occurrences
        .entry(name.to_owned())
        .and_modify(|seen| *seen = Occurrence::Invalid)
        .or_insert(occurrence);
}

fn record_literal(scan: &mut Scan, entries: &BTreeMap<String, String>, text: &str) {
    let Some(hit) = placeholder_in(entries, text) else {
        return;
    };
    if scan.placeholder_in_literal.as_ref().is_none_or(|prev| hit < prev) {
        scan.placeholder_in_literal = Some(hit.clone());
    }
}

/// Resume the enclosing stream after a group, without recursing or copying siblings.
struct TokenFrame {
    tokens: core::iter::Peekable<proc_macro2::token_stream::IntoIter>,
    parent: Option<Box<Self>>,
}

// A placeholder must be the sole token of `view! { ... }` or `rsx! { ... }`.
// A group boundary breaks any partial match in its enclosing stream.
#[derive(Clone, Copy, Default)]
enum MacroPrefix {
    #[default]
    None,
    Name(&'static str),
    Bang(&'static str),
    Open(&'static str),
}

type Leaf = (TokenTree, Option<&'static str>);

fn token_trees(tokens: &TokenStream) -> impl Iterator<Item = Leaf> {
    let mut frame = TokenFrame { tokens: tokens.clone().into_iter().peekable(), parent: None };
    let mut prefix = MacroPrefix::None;
    core::iter::from_fn(move || next_token_tree(&mut frame, &mut prefix))
}

fn next_token_tree(frame: &mut TokenFrame, prefix: &mut MacroPrefix) -> Option<Leaf> {
    loop {
        let previous = *prefix;
        let next = frame.tokens.next();
        *prefix = next.as_ref().map(|tree| macro_prefix(previous, tree)).unwrap_or_default();
        match next {
            Some(TokenTree::Group(group)) => enter_group(frame, &group),
            Some(tree) => return Some((tree, sole_body_role(previous, frame))),
            None => *frame = *frame.parent.take()?,
        }
    }
}

fn sole_body_role(prefix: MacroPrefix, frame: &mut TokenFrame) -> Option<&'static str> {
    let MacroPrefix::Open(role) = prefix else { return None };
    frame.tokens.peek().is_none().then_some(role)
}

fn macro_prefix(previous: MacroPrefix, tree: &TokenTree) -> MacroPrefix {
    match (previous, tree) {
        (_, TokenTree::Ident(name)) if name == "view" => MacroPrefix::Name("view"),
        (_, TokenTree::Ident(name)) if name == "rsx" => MacroPrefix::Name("rsx"),
        (MacroPrefix::Name(role), TokenTree::Punct(p)) if p.as_char() == '!' => {
            MacroPrefix::Bang(role)
        }
        (MacroPrefix::Bang(role), TokenTree::Group(group))
            if group.delimiter() == Delimiter::Brace =>
        {
            MacroPrefix::Open(role)
        }
        (
            MacroPrefix::None | MacroPrefix::Name(_) | MacroPrefix::Bang(_) | MacroPrefix::Open(_),
            _,
        ) => MacroPrefix::None,
    }
}

fn enter_group(frame: &mut TokenFrame, group: &proc_macro2::Group) {
    let tokens = core::mem::replace(&mut frame.tokens, group.stream().into_iter().peekable());
    frame.parent = Some(Box::new(TokenFrame { tokens, parent: frame.parent.take() }));
}

/// Even an interrupted scan releases suspended streams iteratively.
impl Drop for TokenFrame {
    fn drop(&mut self) {
        drop_parents(self);
    }
}

fn drop_parents(frame: &mut TokenFrame) {
    while let Some(mut parent) = frame.parent.take() {
        frame.parent = parent.parent.take();
    }
}

/// How every placeholder starts.
const PREFIX: &str = "__sofi_body_";

/// `{` ... `}` containing `body` indented one level deeper than the line of `open`.
fn write_spliced_body(
    f: &mut fmt::Formatter<'_>,
    code: &str,
    open: usize,
    body: &str,
) -> fmt::Result {
    let before = code.get(..open).unwrap_or_default();
    let line = before.rsplit('\n').next().unwrap_or_default();
    let indent = line.strip_suffix(line.trim_start_matches([' ', '\t'])).unwrap_or_default();
    let newline = if code.ends_with("\r\n") { "\r\n" } else { "\n" };
    write!(f, "{{{newline}")?;
    for body_line in body.lines() {
        write_body_line(f, indent, body_line)?;
        f.write_str(newline)?;
    }
    write!(f, "{indent}}}")
}

// The markup printers use four spaces per level. Match rustfmt's hard tabs
// only in leading indentation, never within a value.
fn write_body_line(f: &mut fmt::Formatter<'_>, indent: &str, mut line: &str) -> fmt::Result {
    if line.is_empty() {
        return Ok(());
    }
    if !indent.starts_with('\t') {
        return write!(f, "{indent}    {line}");
    }
    write!(f, "{indent}\t")?;
    while let Some(rest) = line.strip_prefix("    ") {
        f.write_str("\t")?;
        line = rest;
    }
    f.write_str(line)
}

/// `text` with every line after the first indented one level, for a
/// multi-line value or child nested in a markup body.
#[cfg(any(test, feature = "dioxus", feature = "leptos"))]
#[must_use]
pub(crate) fn indent(text: &str) -> String {
    text.replace('\n', "\n    ")
}

/// One line per child of a markup body, each indented one level.
#[cfg(any(test, feature = "dioxus", feature = "leptos"))]
#[must_use]
pub(crate) fn children(children: &[String]) -> String {
    children.iter().flat_map(|child| child.split('\n')).flat_map(|line| ["\n    ", line]).collect()
}

/// The expression `tokens` as prettyplease prints it, without indentation:
/// an attribute value in a markup body.
#[cfg(any(feature = "dioxus", feature = "leptos"))]
#[must_use]
pub(crate) fn expr(tokens: &TokenStream) -> String {
    inline_expr(tokens).unwrap_or_else(|| formatted_expr(tokens))
}

// Only print shapes whose spacing is fixed. Wider expressions may break at a
// dot, operator or argument list (prettyplease's 89 columns minus one indent).
#[cfg(any(feature = "dioxus", feature = "leptos"))]
fn inline_expr(tokens: &TokenStream) -> Option<String> {
    let trees = tokens.clone().into_iter().collect::<Vec<_>>();
    inline_trees(&trees)
}

#[cfg(any(feature = "dioxus", feature = "leptos"))]
fn inline_trees(trees: &[TokenTree]) -> Option<String> {
    let text = match trees {
        [] => String::new(),
        [TokenTree::Literal(value)] => value.to_string(),
        // Control flow may gain a semicolon in the synthetic function.
        [TokenTree::Ident(name), ..]
            if name == "return" || name == "break" || name == "continue" || name == "yield" =>
        {
            return None;
        }
        [TokenTree::Ident(name)] => name.to_string(),
        [TokenTree::Ident(name), TokenTree::Punct(op), TokenTree::Ident(rhs)]
            if op.as_char() == '+' =>
        {
            format!("{name} + {rhs}")
        }
        [TokenTree::Ident(name), TokenTree::Punct(op), TokenTree::Ident(rhs)]
            if op.as_char() == '.' =>
        {
            format!("{name}.{rhs}")
        }
        [TokenTree::Ident(name), TokenTree::Group(args)] => {
            format!("{name}({})", inline_argument(args)?)
        }
        [TokenTree::Group(tuple)] if tuple.delimiter() == Delimiter::Parenthesis => {
            inline_tuple(tuple)?
        }
        [TokenTree::Ident(_), ..] => {
            inline_path_call(trees).or_else(|| inline_chain(trees, inline_argument))?
        }
        _ => return None,
    };
    (text.len() <= 85 && !text.contains(['\n', '\r'])).then_some(text)
}

#[cfg(any(feature = "dioxus", feature = "leptos"))]
fn inline_path_call(trees: &[TokenTree]) -> Option<String> {
    let [path @ .., TokenTree::Group(args)] = trees else { return None };
    Some(format!("{}({})", inline_path(path)?, inline_argument(args)?))
}

#[cfg(any(feature = "dioxus", feature = "leptos"))]
fn inline_tuple(tuple: &proc_macro2::Group) -> Option<String> {
    let inner = tuple.stream().into_iter().collect::<Vec<_>>();
    if inner.is_empty() {
        return Some("()".to_owned());
    }
    let parts = inner
        .split(|tree| matches!(tree, TokenTree::Punct(p) if p.as_char() == ','))
        .collect::<Vec<_>>();
    if let [single] = parts.as_slice() {
        return Some(format!("({})", inline_trees(single)?));
    }
    if let [single, []] = parts.as_slice()
        && !single.is_empty()
    {
        return Some(format!("({},)", inline_trees(single)?));
    }
    let elements = match parts.as_slice() {
        [head @ .., []] => head,
        all => all,
    };
    if elements.iter().copied().any(<[TokenTree]>::is_empty) {
        return None;
    }
    let formatted = elements.iter().copied().map(inline_trees).collect::<Option<Vec<_>>>()?;
    let joined = fmt::from_fn(|f| write_comma_separated(f, &formatted));
    Some(format!("({joined})"))
}

#[cfg(any(feature = "dioxus", feature = "leptos"))]
fn write_comma_separated(f: &mut fmt::Formatter<'_>, items: &[String]) -> fmt::Result {
    let Some((first, rest)) = items.split_first() else {
        return Ok(());
    };
    f.write_str(first)?;
    rest.iter().try_for_each(|item| write!(f, ", {item}"))
}

#[cfg(any(feature = "dioxus", feature = "leptos"))]
fn inline_path(trees: &[TokenTree]) -> Option<String> {
    match trees {
        [
            TokenTree::Ident(base),
            TokenTree::Punct(first),
            TokenTree::Punct(second),
            TokenTree::Ident(name),
        ] if first.as_char() == ':'
            && first.spacing() == proc_macro2::Spacing::Joint
            && second.as_char() == ':' =>
        {
            Some(format!("{base}::{name}"))
        }
        _ => None,
    }
}

#[cfg(any(feature = "dioxus", feature = "leptos"))]
fn inline_chain(
    trees: &[TokenTree],
    argument: impl Fn(&proc_macro2::Group) -> Option<String>,
) -> Option<String> {
    let [TokenTree::Ident(name), tail @ ..] = trees else { return None };
    let mut calls = tail;
    let mut text = name.to_string();
    while let [TokenTree::Punct(dot), TokenTree::Ident(method), TokenTree::Group(args), rest @ ..] =
        calls
        && dot.as_char() == '.'
    {
        write!(text, ".{method}({})", argument(args)?).ok()?;
        calls = rest;
    }
    calls.is_empty().then_some(text)
}

// Dioxus passes function paths and single-parameter closures to filter/map.
#[cfg(any(feature = "dioxus", feature = "leptos"))]
fn inline_argument(group: &proc_macro2::Group) -> Option<String> {
    if group.delimiter() != Delimiter::Parenthesis {
        return None;
    }
    let trees = group.stream().into_iter().collect::<Vec<_>>();
    let [TokenTree::Punct(open), TokenTree::Ident(param), TokenTree::Punct(close), body @ ..] =
        trees.as_slice()
    else {
        return match trees.as_slice() {
            [] => Some(String::new()),
            [TokenTree::Ident(name)] => Some(name.to_string()),
            _ => inline_path(&trees),
        };
    };
    if open.as_char() != '|' || close.as_char() != '|' {
        return None;
    }
    let value = match body {
        [TokenTree::Literal(value)] => value.to_string(),
        [TokenTree::Punct(star), TokenTree::Ident(name)] if star.as_char() == '*' => {
            format!("*{name}")
        }
        _ => inline_chain(body, |args| {
            (args.delimiter() == Delimiter::Parenthesis && args.stream().is_empty())
                .then(String::new)
        })?,
    };
    Some(format!("|{param}| {value}"))
}

#[cfg(any(feature = "dioxus", feature = "leptos"))]
fn formatted_expr(tokens: &TokenStream) -> String {
    let file = syn::parse2::<syn::File>(quote! { fn f() { #tokens } });
    let Ok(file) = file else {
        return tokens.to_string();
    };
    let text = prettyplease::unparse(&file);
    let mut lines = text.lines();
    lines.next_back();
    let body = lines.skip(1).map(|line| line.strip_prefix("    ").unwrap_or(line));
    body.flat_map(|line| ["\n", line]).skip(1).collect()
}

#[cfg(test)]
mod tests {
    use proc_macro2::{Ident, Span, TokenStream};
    use quote::quote;
    use rstest::rstest;

    use crate::engine::pretty::{Bodies, children, indent, token_trees};
    #[cfg(any(feature = "dioxus", feature = "leptos"))]
    use crate::engine::pretty::{expr, formatted_expr};

    #[test]
    fn deeply_nested_groups_resume_siblings_in_source_order() {
        let deep = (0..8192).fold(quote!(center), |inner, _| quote!({ #inner }));
        assert_eq!(token_trees(&deep).next().unwrap().0.to_string(), "center");
        let tokens = quote!(first (second [#deep third] fourth) last);
        let leaves: TokenStream = token_trees(&tokens).map(|(tree, _)| tree).collect();
        assert_eq!(leaves.to_string(), "first second center third fourth last");
    }

    #[test]
    fn indents_continuation_lines() {
        assert_eq!(indent("a\nb"), "a\n    b");
    }

    #[test]
    fn indents_each_line_of_each_child() {
        assert_eq!(children(&["a".to_owned(), "b\nc".to_owned()]), "\n    a\n    b\n    c");
    }

    #[cfg(any(feature = "dioxus", feature = "leptos"))]
    #[rstest]
    #[case::simple(quote!(a + b), "a + b")]
    #[case::block(quote!({ let x = a; x + b }), "{\n    let x = a;\n    x + b\n}")]
    #[case::empty(quote!(), "")]
    fn formats_attribute_expressions(#[case] tokens: TokenStream, #[case] expected: &str) {
        assert_eq!(expr(&tokens), expected);
    }

    #[cfg(any(feature = "dioxus", feature = "leptos"))]
    #[rstest]
    #[case::literal(quote!("lit"))]
    #[case::field(quote!(self.disabled))]
    #[case::call(quote!(Some(value)))]
    #[case::flag(quote!(disabled.filter(|on| *on).map(|_| "")))]
    #[case::number(quote!(size.map(self::js_number)))]
    #[case::open(quote!(target.as_ref().map(ToString::to_string)))]
    #[case::literals(quote!(r#type.as_ref().map(|value| value.as_str().to_owned())))]
    #[case::mounted(quote!((self::mounted_ref(on_ref),)))]
    #[case::unit(quote!(()))]
    #[case::parenthesized(quote!((a + b)))]
    #[case::tuple_trailing_comma(quote!((self::mounted_ref(on_ref), value.map(self::js_number),)))]
    #[case::tuple(quote!((self.disabled, Some(value), "lit")))]
    #[case::control_flow(quote!(return))]
    #[case::nested_block(quote!(value.map(|v| { let n = v + 1; n })))]
    #[case::statements(quote!(first(); second()))]
    fn matches_expression_printer(#[case] tokens: TokenStream) {
        assert_eq!(expr(&tokens), formatted_expr(&tokens));
    }

    #[cfg(any(feature = "dioxus", feature = "leptos"))]
    #[rstest]
    fn preserves_attribute_line_breaks_at_the_margin(#[values(84, 85, 86)] width: usize) {
        let field = name(&"x".repeat(width - ".map(self::js_number)".len()));
        let tokens = quote!(#field.map(self::js_number));
        assert_eq!(expr(&tokens), formatted_expr(&tokens));
    }

    fn name(text: &str) -> Ident {
        Ident::new(text, Span::call_site())
    }

    fn view(name: &Ident) -> String {
        format!("view! {{ {} }}", Bodies::placeholder(name, "view"))
    }

    /// `code` spliced, its tokens and `extra` the tokens checked.
    fn spliced(bodies: Bodies, extra: &TokenStream, code: &str) -> String {
        let tokens: TokenStream = code.parse().unwrap_or_default();
        bodies
            .verify(&quote! { #extra #tokens })
            .map(|bodies| bodies.apply(code).to_string())
            .unwrap_or_else(|error| error.to_string())
    }

    const ONCE: &str =
        "markup placeholder __sofi_body_One_view must occur once in the code, with one body";
    const IN_TEXT: &str =
        "a doc, a string or a body contains the markup placeholder __sofi_body_One_view";

    #[rstest]
    #[case::a_name_that_prefixes_another(
        Bodies::default().with(&name("Sl"), "view", "short".to_owned()).with(
            &name("SlButton"),
            "view",
            "long".to_owned()
        ),
        quote! {},
        format!("{}\n{}\n", view(&name("SlButton")), view(&name("Sl"))),
        "view! {\n    long\n}\nview! {\n    short\n}\n"
    )]
    #[case::inside_a_longer_identifier(
        Bodies::default().with(&name("Sl"), "view", "body".to_owned()),
        quote! {},
        format!("view! {{ x{} }}", Bodies::placeholder(&name("Sl"), "view")),
        "markup placeholder __sofi_body_Sl_view must occur once in the code, with one body"
    )]
    #[case::ordinary_names_and_prefix_text(
        Bodies::default().with(&name("One"), "view", "body".to_owned()),
        quote! { #[doc = "__sofi_body_"] fn __sofi_body_Two_view() {} },
        format!("fn __sofi_body_field() {{ {} }}", view(&name("One"))),
        "fn __sofi_body_field() { view! {\n    body\n} }"
    )]
    #[case::ordinary_identifier_is_not_a_macro_body(
        Bodies::default().with(&name("One"), "view", "body".to_owned()),
        quote! {},
        "fn f() { let __sofi_body_One_view = 1; }".to_owned(),
        ONCE
    )]
    #[case::extra_tokens_in_macro(
        Bodies::default().with(&name("One"), "view", "body".to_owned()),
        quote! {},
        "view! { __sofi_body_One_view other }".to_owned(),
        ONCE
    )]
    #[case::wrong_macro_role(
        Bodies::default().with(&name("One"), "view", "body".to_owned()),
        quote! {},
        "rsx! { __sofi_body_One_view }".to_owned(),
        ONCE
    )]
    #[case::twice(
        Bodies::default().with(&name("One"), "view", "a".to_owned()),
        quote! {},
        format!("{}\n{}", view(&name("One")), view(&name("One"))),
        ONCE
    )]
    #[case::raw_alias_counts_as_the_same_placeholder(
        Bodies::default().with(&name("One"), "view", "a".to_owned()),
        quote! { r#__sofi_body_One_view },
        view(&name("One")),
        ONCE
    )]
    #[case::without_a_body(
        Bodies::default().with(&name("One"), "view", "a".to_owned()),
        quote! {},
        format!("{}\n{}", view(&name("One")), view(&name("Two"))),
        "markup placeholder __sofi_body_Two_view must occur once in the code, with one body"
    )]
    #[case::a_raw_identifier(
        Bodies::default().with(
            &Ident::new_raw("type", Span::call_site()),
            "view",
            "<x-type>".to_owned()
        ),
        quote! {},
        view(&Ident::new_raw("type", Span::call_site())),
        "view! {\n    <x-type>\n}"
    )]
    #[case::two_bodies_under_one_key(
        Bodies::default().with(&name("One"), "view", "a".to_owned()).with(
            &name("One"),
            "view",
            "b".to_owned()
        ),
        quote! {},
        view(&name("One")),
        "two markup bodies for __sofi_body_One_view"
    )]
    #[case::roles_are_separate(
        Bodies::default().with(&name("One"), "view", "a".to_owned()).with(
            &name("One"),
            "rsx",
            "b".to_owned()
        ),
        quote! {},
        format!(
            "{}\nrsx! {{ {} }}",
            view(&name("One")),
            Bodies::placeholder(&name("One"), "rsx")
        ),
        "view! {\n    a\n}\nrsx! {\n    b\n}"
    )]
    #[case::placeholder_in_a_doc(
        Bodies::default().with(&name("One"), "view", "a".to_owned()),
        quote! { #[doc = "__sofi_body_One_view"] struct One; },
        view(&name("One")),
        IN_TEXT
    )]
    #[case::placeholder_in_a_string(
        Bodies::default().with(&name("One"), "view", "a".to_owned()),
        quote! { fn f() { let _ = ("__sofi_body_One_view"); } },
        view(&name("One")),
        IN_TEXT
    )]
    #[case::placeholder_in_a_body(
        Bodies::default().with(&name("One"), "view", "a".to_owned()).with(
            &name("Two"),
            "view",
            "__sofi_body_One_view".to_owned()
        ),
        quote! {},
        view(&name("One")),
        IN_TEXT
    )]
    #[case::smallest_embedded_placeholder_across_bodies_and_literals(
        Bodies::default()
            .with(&name("One"), "view", "__sofi_body_Two_view".to_owned())
            .with(&name("Two"), "view", "x__sofi_body_One_view_suffix".to_owned()),
        quote! { "__sofi_body_Two_view" },
        String::new(),
        IN_TEXT
    )]
    #[case::multiline_body_preserves_blank_lines(
        Bodies::default().with(&name("One"), "view", "first\n\n    last\n".to_owned()),
        quote! {},
        format!("fn f() {{\n    {}\n}}\n", view(&name("One"))),
        "fn f() {\n    view! {\n        first\n\n            last\n    }\n}\n"
    )]
    #[case::crlf_including_blank_lines(
        Bodies::default().with(&name("One"), "view", "first\n\nlast".to_owned()),
        quote! {},
        format!("fn f() {{\r\n    {}\r\n}}\r\n", view(&name("One"))),
        "fn f() {\r\n    view! {\r\n        first\r\n\r\n        last\r\n    }\r\n}\r\n"
    )]
    #[case::hard_tabs_only_in_indentation(
        Bodies::default().with(&name("One"), "view", "first\n    a    b".to_owned()),
        quote! {},
        format!("fn f() {{\n\t{}\n}}\n", view(&name("One"))),
        "fn f() {\n\tview! {\n\t\tfirst\n\t\t\ta    b\n\t}\n}\n"
    )]
    #[case::an_empty_body_leaves_no_blank_line(
        Bodies::default().with(&name("One"), "view", String::new()),
        quote! {},
        format!("fn f() {{\n    {}\n}}\n", view(&name("One"))),
        "fn f() {\n    view! {\n    }\n}\n"
    )]
    fn splicing_bodies(
        #[case] bodies: Bodies,
        #[case] extra: TokenStream,
        #[case] code: String,
        #[case] expected: &str,
    ) {
        assert_eq!(spliced(bodies, &extra, &code), expected);
    }

    #[test]
    fn merge_detects_duplicates_and_splices_multiple_bodies() {
        let a = Bodies::default().with(&name("Alpha"), "view", "<a-one>\n<a-two>".to_owned()).with(
            &name("Unused"),
            "view",
            "<unused>".to_owned(),
        );
        let b = Bodies::default().with(&name("Beta"), "rsx", "rsx!(\n    div {}\n)".to_owned());
        let merged = a.merge(b);
        let code = format!(
            "fn a() {{\n    {}\n}}\nfn b() {{\n    rsx! {{ {} }}\n}}\n",
            view(&name("Alpha")),
            Bodies::placeholder(&name("Beta"), "rsx"),
        );
        let expected = "\
fn a() {
    view! {
        <a-one>
        <a-two>
    }
}
fn b() {
    rsx! {
        rsx!(
            div {}
        )
    }
}
";
        let tokens: TokenStream = code.parse().unwrap();
        let merged = merged.verify(&quote! { #tokens view! { __sofi_body_Unused_view } }).unwrap();
        assert_eq!(merged.apply(&code).to_string(), expected);
        assert_eq!(
            merged.tokens(&Bodies::placeholder(&name("Beta"), "rsx").to_string()).to_string(),
            quote!(rsx!(div {})).to_string()
        );
        assert!(merged.tokens("not_a_placeholder").is_empty());

        let dup = Bodies::default()
            .with(&name("One"), "view", "first".to_owned())
            .merge(Bodies::default().with(&name("One"), "view", "second".to_owned()));
        assert_eq!(
            spliced(dup, &quote! {}, &view(&name("One"))),
            "two markup bodies for __sofi_body_One_view"
        );
    }

    #[test]
    fn merged_duplicate_diagnostic_uses_the_smallest_placeholder() {
        let left = Bodies::default().with(&name("Zulu"), "view", String::new()).with(
            &name("Zulu"),
            "view",
            String::new(),
        );
        let right = Bodies::default().with(&name("Alpha"), "view", String::new()).with(
            &name("Alpha"),
            "view",
            String::new(),
        );
        let merged = left.merge(right);
        assert_eq!(spliced(merged, &quote! {}, ""), "two markup bodies for __sofi_body_Alpha_view");
    }

    #[test]
    fn verify_scans_ten_thousand_literals_linearly() {
        let bodies = || Bodies::default().with(&name("One"), "view", "ok".to_owned());
        let placeholder = Bodies::placeholder(&name("One"), "view");
        let literals: TokenStream = (0_usize..10_000)
            .map(|i| format!("item_{i}"))
            .map(|text| quote! { let _ = #text; })
            .collect();
        let valid = quote! {
            fn f() {
                #literals
                view! { #placeholder }
            }
        };
        bodies().verify(&valid).unwrap();

        let invalid = quote! {
            fn f() {
                #literals
                let _ = ("__sofi_body_One_view");
                view! { #placeholder }
            }
        };
        assert_eq!(bodies().verify(&invalid).unwrap_err().to_string(), IN_TEXT);
    }
}

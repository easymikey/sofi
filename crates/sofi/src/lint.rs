//! `sofi lint`: checks custom elements in HTML and maud `html!` markup
//! against a manifest without a browser.

use std::collections::{BTreeMap, BTreeSet};

pub use sofi_types::lint::{MarkupFinding, Syntax};

use crate::{GeneratedModule, model};

/// Checks HTML and maud markup against the elements and tags of a [`GeneratedModule`].
///
/// ```no_run
/// # fn main() -> Result<(), sofi::Errors> {
/// use sofi::{lint::{Linter, Syntax}, html::Elements};
///
/// let generated = Elements::new("custom-elements.json").generate()?;
/// let findings =
///     Linter::new(&generated).check("<x-b size=\"m\"></x-b>", Syntax::Html);
/// # let _ = findings;
/// # Ok(())
/// # }
/// ```
#[derive(Debug)]
pub struct Linter {
    elements: BTreeMap<String, ElementSchema>,
    /// `sl-` for `sl-button`: tags with one of these are the library's.
    prefixes: BTreeSet<String>,
}

impl Linter {
    /// A linter for the elements of `generated`.
    #[must_use]
    pub fn new(generated: &GeneratedModule) -> Self {
        Self::from_modules([generated])
    }

    /// A linter for the combined elements of `modules`.
    #[must_use]
    pub fn from_modules<'a>(modules: impl IntoIterator<Item = &'a GeneratedModule>) -> Self {
        let elements: BTreeMap<String, ElementSchema> = modules
            .into_iter()
            .flat_map(|generated| generated.elements().iter().map(element_schema))
            .collect();
        let prefixes = elements
            .keys()
            .filter_map(|tag| tag.get(..=tag.find('-')?))
            .map(str::to_owned)
            .collect();
        Self { elements, prefixes }
    }

    /// Reports unknown elements with the library's tag prefix, unknown attributes and slots,
    /// and literal attribute values outside their allowed set.
    #[must_use]
    pub fn check(&self, source: &str, syntax: Syntax) -> Vec<MarkupFinding> {
        let tags = match syntax {
            Syntax::Html => html_tags(source),
            Syntax::Maud => maud_tags(source),
        };
        tags.iter().flat_map(|tag| tag_findings(self, tag)).collect()
    }
}

/// What markup may use of one element.
#[derive(Debug)]
struct ElementSchema {
    /// Attribute name to its allowed literals; `None` when any value goes.
    attributes: BTreeMap<String, Option<Vec<String>>>,
    slots: BTreeSet<String>,
}

/// What markup may use of `element`, under its tag.
fn element_schema(element: &model::Element) -> (String, ElementSchema) {
    let attributes = element
        .attributes
        .iter()
        .map(|attribute| (attribute.name.to_string(), literals(&attribute.ty.kind)))
        .collect();
    let default = element.slots.iter().any(|s| matches!(s, model::Slot::Default));
    let slots = element
        .style
        .slots
        .iter()
        .map(|s| s.name.clone())
        .chain(default.then(String::new))
        .collect();
    (element.tag.to_string(), ElementSchema { attributes, slots })
}

/// Every mistake in one tag: its slot in the parent, then the element or its
/// attributes.
fn tag_findings(linter: &Linter, tag: &StartTag) -> Vec<MarkupFinding> {
    let slot = unknown_slot(linter, tag);
    let Some(schema) = linter.elements.get(&tag.name) else {
        return slot.into_iter().chain(unknown_element(linter, tag)).collect();
    };
    let attributes = tag
        .attributes
        .iter()
        .filter_map(|(name, value)| attribute_finding(tag, schema, name, value.as_ref()));
    slot.into_iter().chain(attributes).collect()
}

/// A `slot` value the library parent of `tag` does not have.
fn unknown_slot(linter: &Linter, tag: &StartTag) -> Option<MarkupFinding> {
    let parent = tag.parent.as_ref()?;
    let schema = linter.elements.get(parent)?;
    let slot = tag.attributes.iter().find(|(name, _)| name == "slot")?.1.as_ref()?;
    let parent = parent.parse().ok()?;
    (!schema.slots.contains(slot)).then(|| MarkupFinding::UnknownSlot {
        line: tag.line,
        tag: parent,
        slot: slot.clone(),
        suggestion: closest(slot, schema.slots.iter()).map(str::to_owned),
    })
}

/// `tag` when it has the library's prefix but no element.
fn unknown_element(linter: &Linter, tag: &StartTag) -> Option<MarkupFinding> {
    let library = linter.prefixes.iter().any(|prefix| tag.name.starts_with(prefix.as_str()));
    let name = tag.name.parse().ok()?;
    library.then(|| MarkupFinding::UnknownElement {
        line: tag.line,
        tag: name,
        suggestion: closest(&tag.name, linter.elements.keys()).map(str::to_owned),
    })
}

/// The mistake in attribute `name` of `tag`: unknown, or a value outside its
/// literals.
fn attribute_finding(
    tag: &StartTag,
    schema: &ElementSchema,
    name: &str,
    value: Option<&String>,
) -> Option<MarkupFinding> {
    let line = tag.line;
    match schema.attributes.get(name) {
        None if !is_global_attribute(name) => Some(MarkupFinding::UnknownAttribute {
            line,
            tag: tag.name.parse().ok()?,
            name: name.to_owned(),
            suggestion: closest(name, schema.attributes.keys()).map(str::to_owned),
        }),
        Some(Some(allowed)) => value.filter(|value| !allowed.contains(*value)).and_then(|value| {
            Some(MarkupFinding::BadValue {
                line,
                tag: tag.name.parse().ok()?,
                name: name.to_owned(),
                value: value.clone(),
                allowed: allowed.clone(),
            })
        }),
        None | Some(None) => None,
    }
}

/// The literals a closed union allows; `None` for any other type.
fn literals(kind: &model::ValueKind) -> Option<Vec<String>> {
    kind.union_members()?.iter().map(|member| member.literal_text().map(str::to_owned)).collect()
}

/// Attributes every HTML element accepts.
fn is_global_attribute(name: &str) -> bool {
    const GLOBAL: &[&str] = &[
        "id",
        "class",
        "style",
        "slot",
        "role",
        "title",
        "hidden",
        "inert",
        "lang",
        "dir",
        "tabindex",
        "autofocus",
        "part",
        "exportparts",
        "is",
        "nonce",
        "popover",
        "draggable",
        "contenteditable",
        "spellcheck",
        "translate",
        "accesskey",
        "inputmode",
        "enterkeyhint",
        "autocapitalize",
    ];
    GLOBAL.contains(&name)
        || name.starts_with("aria-")
        || name.starts_with("data-")
        || name.starts_with("on")
}

/// The candidate within edit distance 2 of `name`, the nearest first.
pub(crate) fn closest<'a, T: AsRef<str> + ?Sized + 'a>(
    name: &str,
    candidates: impl Iterator<Item = &'a T>,
) -> Option<&'a str> {
    candidates
        .map(|candidate| (strsim::levenshtein(name, candidate.as_ref()), candidate.as_ref()))
        .filter(|(d, _)| *d <= 2)
        .min()
        .map(|(_, candidate)| candidate)
}

/// An element start in markup.
#[derive(Debug)]
pub(crate) struct StartTag {
    pub(crate) name: String,
    pub(crate) line: usize,
    /// The tag of the enclosing element.
    pub(crate) parent: Option<String>,
    /// Name and literal value; `None` for a bare or computed value.
    pub(crate) attributes: Vec<Attribute>,
}

/// HTML elements that have no end tag.
const VOID: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "source", "track",
    "wbr",
];

fn is_name(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == ':'
}

/// A position in source text that knows its line; every move returns the new
/// position.
#[derive(Clone, Copy)]
struct Cursor<'s> {
    rest: &'s str,
    line: usize,
}

impl<'s> Cursor<'s> {
    fn new(source: &'s str) -> Self {
        Self { rest: source, line: 1 }
    }

    fn peek(self) -> Option<char> {
        self.rest.chars().next()
    }

    fn bump(self) -> Self {
        self.peek().map(|c| self.advance(c.len_utf8())).unwrap_or(self)
    }

    fn advance(self, len: usize) -> Self {
        let (skipped, rest) =
            self.rest.split_at_checked(len.min(self.rest.len())).unwrap_or(("", self.rest));
        Self { rest, line: self.line + skipped.matches('\n').count() }
    }

    /// Skips past `end`, or to the end.
    fn skip_past(self, end: &str) -> Self {
        self.advance(self.rest.find(end).map(|at| at + end.len()).unwrap_or(self.rest.len()))
    }

    fn take_while(self, keep: impl Fn(char) -> bool) -> (&'s str, Self) {
        let len = self.rest.find(|c| !keep(c)).unwrap_or(self.rest.len());
        (self.rest.get(..len).unwrap_or_default(), self.advance(len))
    }

    fn skip_space(self) -> Self {
        self.take_while(char::is_whitespace).1
    }

    /// Reads a string quoted with the next char, with `\` escapes when
    /// `escapes` is `Backslash`.
    fn quoted(self, escapes: Escapes) -> (String, Self) {
        let quote = self.peek();
        let body = self.bump();
        // `Err` is the offset of the closing quote; `Ok` means it never closes.
        let closing = body
            .rest
            .char_indices()
            .try_fold(false, |escaped, (at, c)| match (escaped, c) {
                (false, '\\') if escapes == Escapes::Backslash => Ok(true),
                (false, c) if Some(c) == quote => Err(at),
                _ => Ok(false),
            })
            .err();
        let text_end = closing.unwrap_or(body.rest.len());
        let text = unescape(body.rest.get(..text_end).unwrap_or_default(), escapes);
        let used =
            closing.map(|at| at + quote.map(char::len_utf8).unwrap_or(0)).unwrap_or(text_end);
        (text, body.advance(used))
    }
}

/// How a quoted string treats `\`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Escapes {
    /// `\` escapes the next char and is dropped.
    Backslash,
    /// `\` is a plain char.
    None,
}

/// `text` without its `\` escape chars when `escapes` is `Backslash`.
fn unescape(text: &str, escapes: Escapes) -> String {
    text.chars()
        .scan(false, |escaped, c| {
            let skipped = escapes == Escapes::Backslash && !*escaped && c == '\\';
            *escaped = skipped;
            Some((!skipped).then_some(c))
        })
        .flatten()
        .collect()
}

/// An attribute name and its value, if it has one.
type Attribute = (String, Option<String>);

/// One step of a scan: what it found, where the cursor is and whether the
/// scan ends here.
struct Step<'s, T> {
    output: T,
    cursor: Cursor<'s>,
    done: bool,
}

fn step_flow<T>(done: bool, state: T) -> core::ops::ControlFlow<T, T> {
    if done {
        core::ops::ControlFlow::Break(state)
    } else {
        core::ops::ControlFlow::Continue(state)
    }
}

fn unwrap_flow<T>(flow: core::ops::ControlFlow<T, T>) -> T {
    match flow {
        core::ops::ControlFlow::Break(done) | core::ops::ControlFlow::Continue(done) => done,
    }
}

/// Threads `acc` and `cursor` across scan steps without allocating a `Vec<Step>`.
fn fold_steps<'s, T, A>(
    cursor: Cursor<'s>,
    acc: A,
    next: impl Fn(Cursor<'s>) -> Step<'s, T>,
    mut combine: impl FnMut(A, T) -> A,
) -> (A, Cursor<'s>) {
    unwrap_flow(core::iter::repeat(()).try_fold((acc, cursor), |(acc, cursor), ()| {
        let step = next(cursor);
        step_flow(step.done, (combine(acc, step.output), step.cursor))
    }))
}

pub(crate) fn html_tags(source: &str) -> Vec<StartTag> {
    std::iter::successors(Some((None, Cursor::new(source), Vec::new())), |(_, cursor, open)| {
        html_tag(*cursor, open)
    })
    .filter_map(|(tag, ..)| tag)
    .collect()
}

/// The tag after the next `<` (`None` for a comment, an end tag or a bare
/// `<`), the cursor after it and the open tags then; `None` at the end.
fn html_tag<'s>(
    cursor: Cursor<'s>,
    open: &[String],
) -> Option<(Option<StartTag>, Cursor<'s>, Vec<String>)> {
    let cursor = cursor.skip_past("<");
    if cursor.rest.is_empty() {
        return None;
    }
    if cursor.rest.starts_with("!--") {
        return Some((None, cursor.skip_past("-->"), open.to_vec()));
    }
    if cursor.rest.starts_with('/') {
        let (name, cursor) = cursor.bump().take_while(is_name);
        let name = name.to_ascii_lowercase();
        let kept = open
            .iter()
            .rposition(|tag| *tag == name)
            .map(|at| open.get(..at).unwrap_or(open))
            .unwrap_or(open);
        return Some((None, cursor, kept.to_vec()));
    }
    let line = cursor.line;
    let (name, cursor) = cursor.take_while(is_name);
    let name = name.to_ascii_lowercase();
    if name.is_empty() {
        return Some((None, cursor, open.to_vec()));
    }
    let (attributes, self_closing, cursor) = html_attributes(cursor);
    let cursor = cursor.bump();
    let tag = StartTag { parent: open.last().cloned(), name: name.clone(), line, attributes };
    if matches!(name.as_str(), "script" | "style") {
        return Some((Some(tag), cursor.skip_past(&format!("</{name}")), open.to_vec()));
    }
    let nested = !self_closing && !VOID.contains(&name.as_str());
    let open = open.iter().cloned().chain(nested.then_some(name)).collect();
    Some((Some(tag), cursor, open))
}

/// What one step through a start tag found: an attribute, and whether a `/`
/// was seen.
type HtmlAttributeToken = (Option<Attribute>, bool);

/// The attributes of a start tag from after its name, whether it ends in
/// `/`, and the cursor at its `>`.
fn html_attributes(cursor: Cursor<'_>) -> (Vec<Attribute>, bool, Cursor<'_>) {
    let ((attributes, self_closing), end) =
        fold_steps(cursor, (Vec::new(), false), html_attribute, |(mut attrs, _), (attr, slash)| {
            #[expect(
                clippy::disallowed_methods,
                reason = "accumulate HTML attributes directly during zero-step-alloc fold_steps"
            )]
            attrs.extend(attr);
            (attrs, slash)
        });
    (attributes, self_closing, end.skip_space())
}

/// One step through a start tag: an attribute, or a `/` or stray character
/// skipped; done at `>` or the end.
fn html_attribute(cursor: Cursor<'_>) -> Step<'_, HtmlAttributeToken> {
    let cursor = cursor.skip_space();
    let skipped =
        |next, self_closing| Step { output: (None, self_closing), cursor: next, done: false };
    match cursor.peek() {
        None | Some('>') => Step { output: (None, false), cursor, done: true },
        Some('/') => skipped(cursor.bump(), true),
        _ => html_named_attribute(cursor),
    }
}

/// An attribute name and its optional `=` value, or a stray character
/// skipped when no name starts here.
fn html_named_attribute(cursor: Cursor<'_>) -> Step<'_, HtmlAttributeToken> {
    let (attribute, cursor) =
        cursor.take_while(|c| !c.is_whitespace() && !matches!(c, '=' | '>' | '/'));
    if attribute.is_empty() {
        return Step { output: (None, false), cursor: cursor.bump(), done: false };
    }
    let attribute = attribute.to_ascii_lowercase();
    let cursor = cursor.skip_space();
    let (value, cursor) = if cursor.peek() == Some('=') {
        let (value, cursor) = html_value(cursor.bump().skip_space());
        (Some(value), cursor)
    } else {
        (None, cursor)
    };
    Step { output: (Some((attribute, value)), false), cursor, done: false }
}

/// The value after `=`: quoted, or up to whitespace or `>`.
fn html_value(cursor: Cursor<'_>) -> (String, Cursor<'_>) {
    if matches!(cursor.peek(), Some('"' | '\'')) {
        cursor.quoted(Escapes::None)
    } else {
        let (value, cursor) = cursor.take_while(|c| !c.is_whitespace() && c != '>');
        (value.to_owned(), cursor)
    }
}

mod maud_invocations;
pub(crate) use maud_invocations::{maud_tags, walk as maud_tags_in_stream};

/// Skips a bracketed group starting at the cursor, strings inside included.
fn skip_group(cursor: Cursor<'_>) -> Cursor<'_> {
    if cursor.peek() == Some('"') {
        cursor.quoted(Escapes::Backslash).1
    } else {
        skip_depth(cursor)
    }
}

/// Skips to just past the bracket that closes the group the cursor is in, or
/// to the end.
fn skip_depth(cursor: Cursor<'_>) -> Cursor<'_> {
    std::iter::successors(Some((cursor, 0usize, false)), |&(cursor, depth, done)| {
        (!done).then(|| depth_step(cursor, depth))
    })
    .last()
    .map(|(cursor, ..)| cursor)
    .unwrap_or(cursor)
}

/// The cursor and depth after one character at `depth`, and whether the group
/// ended there.
fn depth_step(cursor: Cursor<'_>, depth: usize) -> (Cursor<'_>, usize, bool) {
    match cursor.peek() {
        None => (cursor, depth, true),
        Some('"') => (cursor.quoted(Escapes::Backslash).1, depth, false),
        Some('(' | '[' | '{') => (cursor.bump(), depth + 1, false),
        Some(')' | ']' | '}') => (cursor.bump(), depth.saturating_sub(1), depth <= 1),
        Some(_) => (cursor.bump(), depth, false),
    }
}

/// Skips `@if …`, `@for …` or `@let …;` up to the block or past the `;`.
fn skip_statement(cursor: Cursor<'_>) -> Cursor<'_> {
    std::iter::successors(Some((cursor, false)), |&(cursor, done)| {
        (!done).then(|| statement_step(cursor))
    })
    .last()
    .map(|(cursor, _)| cursor)
    .unwrap_or(cursor)
}

/// The cursor after one part of a statement, and whether the statement ended.
fn statement_step(cursor: Cursor<'_>) -> (Cursor<'_>, bool) {
    match cursor.peek() {
        None | Some('{' | '}') => (cursor, true),
        Some(';') => (cursor.bump(), true),
        Some('(' | '[' | '"') => (skip_group(cursor), false),
        Some(_) => (cursor.bump(), false),
    }
}

/// Reads maud markup up to the `}` closing the block of `parent`; returns the
/// tags and the cursor after the `}`.
fn maud_block<'s>(cursor: Cursor<'s>, parent: Option<&str>) -> (Vec<StartTag>, Cursor<'s>) {
    fold_steps(
        cursor,
        Vec::new(),
        |cursor| maud_item(cursor, parent),
        |mut tags, item| {
            #[expect(
                clippy::disallowed_methods,
                reason = "accumulate maud tags directly during zero-step-alloc fold_steps"
            )]
            tags.extend(item);
            tags
        },
    )
}

/// One item of a maud block: markup, or something skipped; done at the `}`.
fn maud_item<'s>(cursor: Cursor<'s>, parent: Option<&str>) -> Step<'s, Vec<StartTag>> {
    let cursor = cursor.skip_space();
    let step = |output, next| Step { output, cursor: next, done: false };
    if cursor.rest.starts_with("//") {
        return step(vec![], cursor.skip_past("\n"));
    }
    match cursor.peek() {
        None => Step { output: vec![], cursor, done: true },
        Some('}' | ')' | ']') => Step { output: vec![], cursor: cursor.bump(), done: true },
        Some('{') => {
            let (tags, cursor) = maud_block(cursor.bump(), parent);
            step(tags, cursor)
        }
        // `@if …`, `@for …`, `@let …;`: children stay the parent's.
        Some('@') => step(vec![], skip_statement(cursor.bump())),
        Some('(' | '[' | '"') => step(vec![], skip_group(cursor)),
        Some(c) if is_name(c) => {
            let (tags, cursor) = maud_element(cursor, parent);
            step(tags, cursor)
        }
        Some(_) => step(vec![], cursor.bump()),
    }
}

/// Reads one maud element from its name through its `;` or block.
fn maud_element<'s>(cursor: Cursor<'s>, parent: Option<&str>) -> (Vec<StartTag>, Cursor<'s>) {
    let line = cursor.line;
    let (name, cursor) = cursor.take_while(is_name);
    let parent = parent.map(str::to_owned);
    maud_attributes(cursor, StartTag { name: name.to_owned(), line, parent, attributes: vec![] })
}

/// Reads the attributes and classes after an element name into `element`.
fn maud_attributes(cursor: Cursor<'_>, element: StartTag) -> (Vec<StartTag>, Cursor<'_>) {
    let (attributes, end) = fold_steps(cursor, Vec::new(), maud_attribute, |mut attrs, attr| {
        #[expect(
            clippy::disallowed_methods,
            reason = "accumulate maud attributes directly during zero-step-alloc fold_steps"
        )]
        attrs.extend(attr);
        attrs
    });
    let element = StartTag { attributes, ..element };
    match end.peek() {
        None => (vec![element], end),
        Some(';') => (vec![element], end.bump()),
        Some('{') => {
            let (children, after) = maud_block(end.bump(), Some(&element.name));
            (std::iter::once(element).chain(children).collect(), after)
        }
        // A bare string or splice: `name` was text, not an element.
        Some(_) => (vec![], end),
    }
}

/// One step through the attributes of a maud element: an attribute, or a
/// class or id skipped; done at the first other character.
fn maud_attribute(cursor: Cursor<'_>) -> Step<'_, Option<Attribute>> {
    let cursor = cursor.skip_space();
    match cursor.peek() {
        Some('.' | '#') => {
            Step { output: None, cursor: skip_shorthand(cursor.bump()), done: false }
        }
        Some(c) if is_name(c) => {
            let (attribute, cursor) = cursor.take_while(is_name);
            let cursor = cursor.skip_space();
            let (value, cursor) = attribute_value(cursor);
            Step { output: Some((attribute.to_owned(), value)), cursor, done: false }
        }
        _ => Step { output: None, cursor, done: true },
    }
}

fn attribute_value(cursor: Cursor<'_>) -> (Option<String>, Cursor<'_>) {
    match cursor.peek() {
        Some('=') => maud_value(cursor.bump().skip_space()),
        Some('?') if cursor.bump().skip_space().peek() == Some('[') => {
            (None, skip_group(cursor.bump().skip_space()))
        }
        Some('[') => (None, skip_group(cursor)),
        _ => (None, cursor),
    }
}

/// Skips a class or id name after `.` or `#` and its optional `[toggle]`.
fn skip_shorthand(cursor: Cursor<'_>) -> Cursor<'_> {
    let cursor = match cursor.peek() {
        Some('(' | '"') => skip_group(cursor),
        _ => cursor.take_while(is_name).1,
    };
    if cursor.peek() == Some('[') { skip_group(cursor) } else { cursor }
}

fn skip_directive_value(cursor: Cursor<'_>) -> Cursor<'_> {
    let first = skip_branch(cursor);
    std::iter::successors(Some(first), |next| {
        (next.peek() == Some('@') && next.bump().skip_space().take_while(is_name).0 == "else")
            .then(|| skip_branch(*next))
    })
    .last()
    .unwrap_or(first)
}

fn skip_branch(at: Cursor<'_>) -> Cursor<'_> {
    let block = skip_statement(at.bump());
    if block.peek() == Some('{') { skip_group(block).skip_space() } else { block }
}

/// The value after `=`: a string is kept, anything else skipped.
fn maud_value(cursor: Cursor<'_>) -> (Option<String>, Cursor<'_>) {
    match cursor.peek() {
        Some('"') => {
            let (value, cursor) = cursor.quoted(Escapes::Backslash);
            (Some(value), cursor)
        }
        Some('(' | '[' | '{') => (None, skip_group(cursor)),
        Some('@') => (None, skip_directive_value(cursor)),
        _ => (None, cursor.take_while(|next| is_name(next) || next == '.').1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type ExpectedAttr<'a> = (&'a str, Option<&'a str>);
    type ExpectedTag<'a> = (&'a str, &'a [ExpectedAttr<'a>]);
    type ActualTag<'a> = (&'a str, Vec<ExpectedAttr<'a>>);

    #[test]
    fn maud_dynamic_attributes_preserve_elements() {
        let source = r#"html! {
            x-if label=@if a { "A" } @else if b { "B" } @else { "C" };
            x-match label=@match value { true => "yes", false => "no" };
            x-flag disabled?[enabled] { x-child; }
        }"#;
        let tags = maud_tags(source);
        assert_eq!(
            tags.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(),
            ["x-if", "x-match", "x-flag", "x-child"]
        );
        assert_eq!(
            tags.iter().flat_map(|t| &t.attributes).collect::<Vec<_>>(),
            [&("label".into(), None), &("label".into(), None), &("disabled".into(), None)]
        );
    }

    #[test]
    fn finds_only_template_invocations_in_rust_code() {
        let source = r##"
            let _ = r#"ui::html! { x-string {} }"#;
            // ui::html! { x-comment {} }
            something_html! { x-other {} }
            stringify!(ui::html! { x-quoted {} });
            ui::html ! { x-outer label = "Save" { (b::html ! { x-inner {} }) } }
            sofi::maud_html ! (crate::kit; x-direct {});
            if !(ui::html! { x-condition {} }.0.is_empty()) {}
            consume!([maud::html! { x-native {} }]);
            macro_rules! inert { () => { html! { x-definition {} } } }
        "##;
        let actual: Vec<_> = maud_tags(source).into_iter().map(|t| (t.name, t.line)).collect();
        assert_eq!(
            actual,
            [
                ("x-outer".into(), 6),
                ("x-inner".into(), 6),
                ("x-direct".into(), 7),
                ("x-condition".into(), 8),
                ("x-native".into(), 9)
            ]
        );
    }

    #[rstest::rstest]
    #[case::html_single_quote_and_flag(
        Syntax::Html,
        "<sl-button variant='primary' disabled slot=\"s\"></sl-button>",
        &[("sl-button", &[("variant", Some("primary")), ("disabled", None), ("slot", Some("s"))][..])],
    )]
    #[case::maud_blocks_escaped_quote_and_shorthands(
        Syntax::Maud,
        r#"html! { sl-button.primary#cta[is_active] variant="a\"b" { @let x = 1; sl-icon name="x"; } }"#,
        &[("sl-button", &[("variant", Some("a\"b"))][..]), ("sl-icon", &[("name", Some("x"))][..])],
    )]
    fn zero_alloc_fold_steps_parses_html_and_maud(
        #[case] syntax: Syntax,
        #[case] source: &str,
        #[case] expected: &[ExpectedTag<'_>],
    ) {
        let tags = match syntax {
            Syntax::Html => html_tags(source),
            Syntax::Maud => maud_tags(source),
        };
        let summary: Vec<ActualTag<'_>> = tags
            .iter()
            .filter(|tag| tag.name.starts_with("sl-"))
            .map(|tag| {
                (
                    tag.name.as_str(),
                    tag.attributes.iter().map(|(k, v)| (k.as_str(), v.as_deref())).collect(),
                )
            })
            .collect();
        let wanted: Vec<ActualTag<'_>> =
            expected.iter().map(|(n, attrs)| (*n, attrs.to_vec())).collect();
        assert_eq!(summary, wanted);
    }
}

//! `sofi lint`: checks custom elements in HTML and maud `html!` markup
//! against a manifest without a browser.

use std::collections::{BTreeMap, BTreeSet};

use crate::{Generated, manifest::tag::TagName, model};

/// One mistake in markup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarkupError {
    /// 1-based line of the element's start.
    pub line: usize,
    /// The element's tag.
    pub tag: TagName,
    /// What is wrong.
    pub kind: MarkupErrorKind,
}

/// What a [`MarkupError`] reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MarkupErrorKind {
    /// A tag with the library's prefix that the manifest does not define.
    UnknownElement {
        /// The closest known tag.
        suggestion: Option<String>,
    },
    /// An attribute the element does not have and that is not global.
    UnknownAttribute {
        /// The attribute as written.
        name: String,
        /// The closest attribute of the element.
        suggestion: Option<String>,
    },
    /// A literal value outside the attribute's union.
    BadValue {
        /// The attribute.
        name: String,
        /// The value as written.
        value: String,
        /// The values the union allows.
        allowed: Vec<String>,
    },
    /// A child's `slot="…"` naming a slot the parent does not have.
    UnknownSlot {
        /// The slot as written.
        slot: String,
        /// The closest slot of the parent.
        suggestion: Option<String>,
    },
}

impl std::fmt::Display for MarkupError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write_error(self, f)
    }
}

fn write_error(error: &MarkupError, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    let mean = |suggestion: &Option<String>| {
        suggestion.as_ref().map(|s| format!(" (did you mean \"{s}\"?)")).unwrap_or_default()
    };
    match &error.kind {
        MarkupErrorKind::UnknownElement { suggestion } => {
            let suggestion =
                suggestion.as_ref().map(|s| format!(" (did you mean <{s}>?)")).unwrap_or_default();
            write!(f, "unknown element <{}>{suggestion}", error.tag)
        }
        MarkupErrorKind::UnknownAttribute { name, suggestion } => {
            write!(f, "<{}> unknown attribute \"{name}\"{}", error.tag, mean(suggestion))
        }
        MarkupErrorKind::BadValue { name, value, allowed } => {
            let allowed: Vec<String> = allowed.iter().map(|v| format!("\"{v}\"")).collect();
            write!(f, "<{}> {name}: value \"{value}\" not in {}", error.tag, allowed.join(" | "))
        }
        MarkupErrorKind::UnknownSlot { slot, suggestion } => {
            write!(f, "<{}> unknown slot \"{slot}\"{}", error.tag, mean(suggestion))
        }
    }
}

/// The markup language of a linted source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Syntax {
    /// Plain HTML.
    Html,
    /// Rust with maud `html! { … }` blocks.
    Maud,
}

/// Checks HTML and maud markup against the elements of one [`Generated`]
/// module, under the tags it emits.
///
/// ```no_run
/// # fn main() -> Result<(), sofi::Errors> {
/// use sofi::{Linter, Syntax, html::Elements};
///
/// let generated = Elements::new("custom-elements.json").generate()?;
/// let errors =
///     Linter::new(&generated).check("<x-b size=\"m\"></x-b>", Syntax::Html);
/// # let _ = errors;
/// # Ok(())
/// # }
/// ```
#[derive(Debug)]
pub struct Linter {
    elements: BTreeMap<String, Known>,
    /// `sl-` for `sl-button`: tags with one of these are the library's.
    prefixes: BTreeSet<String>,
}

impl Linter {
    /// A linter for the elements of `generated`.
    #[must_use]
    pub fn new(generated: &Generated) -> Self {
        let elements: BTreeMap<String, Known> = generated.elements().iter().map(known).collect();
        let prefixes = elements
            .keys()
            .filter_map(|tag| tag.get(..=tag.find('-')?))
            .map(str::to_owned)
            .collect();
        Self { elements, prefixes }
    }

    /// Every mistake in `source`: unknown elements with the library's tag
    /// prefix, attributes, literal values and slots.
    #[must_use]
    pub fn check(&self, source: &str, syntax: Syntax) -> Vec<MarkupError> {
        let tags = match syntax {
            Syntax::Html => html_tags(source),
            Syntax::Maud => maud_tags(source),
        };
        tags.iter().flat_map(|tag| tag_errors(self, tag)).collect()
    }
}

/// What markup may use of one element.
#[derive(Debug)]
struct Known {
    /// Attribute name to its allowed literals; `None` when any value goes.
    attributes: BTreeMap<String, Option<Vec<String>>>,
    slots: BTreeSet<String>,
}

/// What markup may use of `element`, under its tag.
fn known(element: &model::Element) -> (String, Known) {
    let attributes = element
        .attributes
        .iter()
        .map(|attribute| (attribute.name.clone(), literals(&attribute.ty.kind)))
        .collect();
    let default = element.slots.iter().any(|s| matches!(s, model::Slot::Default));
    let slots = element
        .style
        .slots
        .iter()
        .map(|s| s.name.clone())
        .chain(default.then(String::new))
        .collect();
    (element.tag.to_string(), Known { attributes, slots })
}

/// Every mistake in one tag: its slot in the parent, then the element or its
/// attributes.
fn tag_errors(linter: &Linter, tag: &Tag) -> Vec<MarkupError> {
    let slot = unknown_slot(linter, tag);
    let Some(known) = linter.elements.get(&tag.name) else {
        return slot.into_iter().chain(unknown_element(linter, tag)).collect();
    };
    let attributes = tag
        .attributes
        .iter()
        .filter_map(|(name, value)| attribute_error(tag, known, name, value.as_ref()));
    slot.into_iter().chain(attributes).collect()
}

/// A `slot` value the library parent of `tag` does not have.
fn unknown_slot(linter: &Linter, tag: &Tag) -> Option<MarkupError> {
    let parent = tag.parent.as_ref()?;
    let known = linter.elements.get(parent)?;
    let slot = tag.attributes.iter().find(|(name, _)| name == "slot")?.1.as_ref()?;
    let kind = || MarkupErrorKind::UnknownSlot {
        slot: slot.clone(),
        suggestion: closest(slot, known.slots.iter()).map(str::to_owned),
    };
    let parent = parent.parse().ok()?;
    (!known.slots.contains(slot)).then(|| MarkupError { line: tag.line, tag: parent, kind: kind() })
}

/// `tag` when it has the library's prefix but no element.
fn unknown_element(linter: &Linter, tag: &Tag) -> Option<MarkupError> {
    let kind = || MarkupErrorKind::UnknownElement {
        suggestion: closest(&tag.name, linter.elements.keys()).map(str::to_owned),
    };
    let library = linter.prefixes.iter().any(|prefix| tag.name.starts_with(prefix.as_str()));
    let name = tag.name.parse().ok()?;
    library.then(|| MarkupError { line: tag.line, tag: name, kind: kind() })
}

/// The mistake in attribute `name` of `tag`: unknown, or a value outside its
/// literals.
fn attribute_error(
    tag: &Tag,
    known: &Known,
    name: &str,
    value: Option<&String>,
) -> Option<MarkupError> {
    let kind = match known.attributes.get(name) {
        None if !global(name) => Some(MarkupErrorKind::UnknownAttribute {
            name: name.to_owned(),
            suggestion: closest(name, known.attributes.keys()).map(str::to_owned),
        }),
        Some(Some(allowed)) => {
            value.filter(|value| !allowed.contains(*value)).map(|value| MarkupErrorKind::BadValue {
                name: name.to_owned(),
                value: value.clone(),
                allowed: allowed.clone(),
            })
        }
        None | Some(None) => None,
    };
    Some(MarkupError { line: tag.line, tag: tag.name.parse().ok()?, kind: kind? })
}

/// The literals a closed union allows; `None` for any other type.
fn literals(kind: &model::AttributeKind) -> Option<Vec<String>> {
    kind.union_members()?.iter().map(|member| member.literal_text().map(str::to_owned)).collect()
}

/// Attributes every HTML element accepts.
fn global(name: &str) -> bool {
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
struct Tag {
    name: String,
    line: usize,
    /// The enclosing element.
    parent: Option<String>,
    /// Name and literal value; `None` for a bare or computed value.
    attributes: Vec<(String, Option<String>)>,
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
    found: T,
    cursor: Cursor<'s>,
    done: bool,
}

/// The steps of a scan from `cursor`, each made from the one before until one
/// is `done`; the first step is `start`.
fn steps<'s, T>(
    start: T,
    cursor: Cursor<'s>,
    next: impl Fn(Cursor<'s>) -> Step<'s, T>,
) -> Vec<Step<'s, T>> {
    std::iter::successors(Some(Step { found: start, cursor, done: false }), |step| {
        (!step.done).then(|| next(step.cursor))
    })
    .collect()
}

fn html_tags(source: &str) -> Vec<Tag> {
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
) -> Option<(Option<Tag>, Cursor<'s>, Vec<String>)> {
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
    let tag = Tag { parent: open.last().cloned(), name: name.clone(), line, attributes };
    if matches!(name.as_str(), "script" | "style") {
        return Some((Some(tag), cursor.skip_past(&format!("</{name}")), open.to_vec()));
    }
    let nested = !self_closing && !VOID.contains(&name.as_str());
    let open = open.iter().cloned().chain(nested.then_some(name)).collect();
    Some((Some(tag), cursor, open))
}

/// What one step through a start tag found: an attribute, and whether a `/`
/// was seen.
type Found = (Option<Attribute>, bool);

/// The attributes of a start tag from after its name, whether it ends in
/// `/`, and the cursor at its `>`.
fn html_attributes(cursor: Cursor<'_>) -> (Vec<Attribute>, bool, Cursor<'_>) {
    let scanned = steps((None, false), cursor, html_attribute);
    let (end, self_closing) = scanned
        .last()
        .map(|step| (step.cursor.skip_space(), step.found.1))
        .unwrap_or((cursor, false));
    let attributes = scanned.into_iter().filter_map(|step| step.found.0).collect();
    (attributes, self_closing, end)
}

/// One step through a start tag: an attribute, or a `/` or stray character
/// skipped; done at `>` or the end.
fn html_attribute(cursor: Cursor<'_>) -> Step<'_, Found> {
    let cursor = cursor.skip_space();
    let skipped =
        |next, self_closing| Step { found: (None, self_closing), cursor: next, done: false };
    match cursor.peek() {
        None | Some('>') => Step { found: (None, false), cursor, done: true },
        Some('/') => skipped(cursor.bump(), true),
        _ => html_named_attribute(cursor),
    }
}

/// An attribute name and its optional `=` value, or a stray character
/// skipped when no name starts here.
fn html_named_attribute(cursor: Cursor<'_>) -> Step<'_, Found> {
    let (attribute, cursor) =
        cursor.take_while(|c| !c.is_whitespace() && !matches!(c, '=' | '>' | '/'));
    if attribute.is_empty() {
        return Step { found: (None, false), cursor: cursor.bump(), done: false };
    }
    let attribute = attribute.to_ascii_lowercase();
    let cursor = cursor.skip_space();
    let (value, cursor) = if cursor.peek() == Some('=') {
        let (value, cursor) = html_value(cursor.bump().skip_space());
        (Some(value), cursor)
    } else {
        (None, cursor)
    };
    Step { found: (Some((attribute, value)), false), cursor, done: false }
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

fn maud_tags(source: &str) -> Vec<Tag> {
    std::iter::successors(Some((Vec::new(), Cursor::new(source))), |(_, cursor)| maud_html(*cursor))
        .flat_map(|(tags, _)| tags)
        .collect()
}

/// The tags of the next `html! { … }` and the cursor after it; `None` when
/// there is none.
fn maud_html(cursor: Cursor<'_>) -> Option<(Vec<Tag>, Cursor<'_>)> {
    let cursor = cursor.skip_past("html!");
    if cursor.rest.is_empty() {
        return None;
    }
    let cursor = cursor.skip_space();
    Some(if cursor.peek() == Some('{') {
        maud_block(cursor.bump(), None)
    } else {
        (vec![], cursor)
    })
}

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
fn maud_block<'s>(cursor: Cursor<'s>, parent: Option<&str>) -> (Vec<Tag>, Cursor<'s>) {
    let scanned = steps(vec![], cursor, |cursor| maud_item(cursor, parent));
    let end = scanned.last().map(|step| step.cursor).unwrap_or(cursor);
    (scanned.into_iter().flat_map(|step| step.found).collect(), end)
}

/// One item of a maud block: markup, or something skipped; done at the `}`.
fn maud_item<'s>(cursor: Cursor<'s>, parent: Option<&str>) -> Step<'s, Vec<Tag>> {
    let cursor = cursor.skip_space();
    let step = |found, next| Step { found, cursor: next, done: false };
    if cursor.rest.starts_with("//") {
        return step(vec![], cursor.skip_past("\n"));
    }
    match cursor.peek() {
        None => Step { found: vec![], cursor, done: true },
        Some('}') => Step { found: vec![], cursor: cursor.bump(), done: true },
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
fn maud_element<'s>(cursor: Cursor<'s>, parent: Option<&str>) -> (Vec<Tag>, Cursor<'s>) {
    let line = cursor.line;
    let (name, cursor) = cursor.take_while(is_name);
    let parent = parent.map(str::to_owned);
    maud_attributes(cursor, Tag { name: name.to_owned(), line, parent, attributes: vec![] })
}

/// Reads the attributes and classes after an element name into `element`.
fn maud_attributes(cursor: Cursor<'_>, element: Tag) -> (Vec<Tag>, Cursor<'_>) {
    let scanned = steps(None, cursor, maud_attribute);
    let end = scanned.last().map(|step| step.cursor).unwrap_or(cursor);
    let attributes = scanned.into_iter().filter_map(|step| step.found).collect();
    let element = Tag { attributes, ..element };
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
        Some('.' | '#') => Step { found: None, cursor: skip_shorthand(cursor.bump()), done: false },
        Some(c) if is_name(c) => {
            let (attribute, cursor) = cursor.take_while(is_name);
            let (value, cursor) = match cursor.peek() {
                Some('=') => maud_value(cursor.bump().skip_space()),
                Some('[') => (None, skip_group(cursor)),
                _ => (None, cursor),
            };
            Step { found: Some((attribute.to_owned(), value)), cursor, done: false }
        }
        _ => Step { found: None, cursor, done: true },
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

/// The value after `=`: a string is kept, anything else skipped.
fn maud_value(cursor: Cursor<'_>) -> (Option<String>, Cursor<'_>) {
    match cursor.peek() {
        Some('"') => {
            let (value, cursor) = cursor.quoted(Escapes::Backslash);
            (Some(value), cursor)
        }
        Some('(' | '[' | '{') => (None, skip_group(cursor)),
        _ => (None, cursor.take_while(|next| is_name(next) || next == '.').1),
    }
}

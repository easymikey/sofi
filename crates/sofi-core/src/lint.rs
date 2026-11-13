//! `sofi lint`: checks custom elements in HTML and maud `html!` markup
//! against a manifest without a browser.

use std::collections::{BTreeMap, BTreeSet};

use crate::{Generated, model};

/// One mistake in markup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    /// 1-based line of the element's start.
    pub line: usize,
    /// The element's tag.
    pub tag: String,
    /// What is wrong.
    pub kind: FindingKind,
}

/// What a [`Finding`] reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FindingKind {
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

impl std::fmt::Display for Finding {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write_finding(self, f)
    }
}

fn write_finding(finding: &Finding, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    let mean = |suggestion: &Option<String>| {
        suggestion.as_ref().map(|s| format!(" (did you mean \"{s}\"?)")).unwrap_or_default()
    };
    match &finding.kind {
        FindingKind::UnknownElement { suggestion } => {
            let suggestion =
                suggestion.as_ref().map(|s| format!(" (did you mean <{s}>?)")).unwrap_or_default();
            write!(f, "unknown element <{}>{suggestion}", finding.tag)
        }
        FindingKind::UnknownAttribute { name, suggestion } => {
            write!(f, "<{}> unknown attribute \"{name}\"{}", finding.tag, mean(suggestion))
        }
        FindingKind::BadValue { name, value, allowed } => {
            let allowed: Vec<String> = allowed.iter().map(|v| format!("\"{v}\"")).collect();
            write!(f, "<{}> {name}: value \"{value}\" not in {}", finding.tag, allowed.join(" | "))
        }
        FindingKind::UnknownSlot { slot, suggestion } => {
            write!(f, "<{}> unknown slot \"{slot}\"{}", finding.tag, mean(suggestion))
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
/// # fn main() -> Result<(), sofi_core::Errors> {
/// use sofi_core::{Linter, Syntax, html::Elements};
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
    checker: Checker,
}

impl Linter {
    /// A linter for the elements of `generated`.
    #[must_use]
    pub fn new(generated: &Generated) -> Self {
        Self { checker: Checker::new(generated.elements()) }
    }

    /// Every mistake in `source`: unknown elements with the library's tag
    /// prefix, attributes, literal values and slots.
    #[must_use]
    pub fn check(&self, source: &str, syntax: Syntax) -> Vec<Finding> {
        self.checker.check(source, syntax)
    }
}

/// What markup may use of one element.
#[derive(Debug)]
struct Known {
    /// Attribute name to its allowed literals; `None` when any value goes.
    attributes: BTreeMap<String, Option<Vec<String>>>,
    slots: BTreeSet<String>,
}

/// The elements of a manifest, ready to check markup.
#[derive(Debug)]
pub(crate) struct Checker {
    elements: BTreeMap<String, Known>,
    /// `sl-` for `sl-button`: tags with one of these are the library's.
    prefixes: BTreeSet<String>,
}

impl Checker {
    pub(crate) fn new(elements: &[model::Element]) -> Self {
        let elements: BTreeMap<String, Known> = elements.iter().map(known).collect();
        let prefixes = elements
            .keys()
            .filter_map(|tag| tag.find('-').and_then(|end| tag.get(..=end)))
            .map(str::to_owned)
            .collect();
        Self { elements, prefixes }
    }

    pub(crate) fn check(&self, source: &str, syntax: Syntax) -> Vec<Finding> {
        let tags = match syntax {
            Syntax::Html => html_tags(source),
            Syntax::Maud => maud_tags(source),
        };
        tags.iter().flat_map(|tag| tag_findings(self, tag)).collect()
    }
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
fn tag_findings(checker: &Checker, tag: &Tag) -> Vec<Finding> {
    let slot = unknown_slot(checker, tag);
    let Some(known) = checker.elements.get(&tag.name) else {
        return slot.into_iter().chain(unknown_element(checker, tag)).collect();
    };
    let attributes = tag
        .attributes
        .iter()
        .filter_map(|(name, value)| attribute_finding(tag, known, name, value.as_ref()));
    slot.into_iter().chain(attributes).collect()
}

/// A `slot` value the library parent of `tag` does not have.
fn unknown_slot(checker: &Checker, tag: &Tag) -> Option<Finding> {
    let parent = tag.parent.as_ref()?;
    let known = checker.elements.get(parent)?;
    let slot = tag.attributes.iter().find(|(name, _)| name == "slot")?.1.as_ref()?;
    let kind = || FindingKind::UnknownSlot {
        slot: slot.clone(),
        suggestion: closest(slot, known.slots.iter()),
    };
    (!known.slots.contains(slot)).then(|| Finding {
        line: tag.line,
        tag: parent.clone(),
        kind: kind(),
    })
}

/// `tag` when it has the library's prefix but no element.
fn unknown_element(checker: &Checker, tag: &Tag) -> Option<Finding> {
    let kind =
        || FindingKind::UnknownElement { suggestion: closest(&tag.name, checker.elements.keys()) };
    let library = checker.prefixes.iter().any(|prefix| tag.name.starts_with(prefix.as_str()));
    library.then(|| Finding { line: tag.line, tag: tag.name.clone(), kind: kind() })
}

/// The mistake in attribute `name` of `tag`: unknown, or a value outside its
/// literals.
fn attribute_finding(
    tag: &Tag,
    known: &Known,
    name: &str,
    value: Option<&String>,
) -> Option<Finding> {
    let kind = match known.attributes.get(name) {
        None if !global(name) => Some(FindingKind::UnknownAttribute {
            name: name.to_owned(),
            suggestion: closest(name, known.attributes.keys()),
        }),
        Some(Some(allowed)) => {
            value.filter(|value| !allowed.contains(*value)).map(|value| FindingKind::BadValue {
                name: name.to_owned(),
                value: value.clone(),
                allowed: allowed.clone(),
            })
        }
        None | Some(None) => None,
    };
    kind.map(|kind| Finding { line: tag.line, tag: tag.name.clone(), kind })
}

/// The literals a closed union allows; `None` for any other type.
fn literals(kind: &model::AttributeKind) -> Option<Vec<String>> {
    let (model::AttributeKind::Union(members) | model::AttributeKind::Alias { members, .. }) = kind
    else {
        return None;
    };
    members
        .iter()
        .map(|member| match member {
            model::UnionMember::StringLiteral { value, .. } => Some(value.clone()),
            model::UnionMember::NumberLiteral { text, .. } => Some(text.clone()),
            model::UnionMember::String
            | model::UnionMember::Number
            | model::UnionMember::Boolean => None,
        })
        .collect()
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
fn closest<'a>(name: &str, candidates: impl Iterator<Item = &'a String>) -> Option<String> {
    candidates
        .map(|candidate| (strsim::levenshtein(name, candidate), candidate))
        .filter(|(d, _)| *d <= 2)
        .min()
        .map(|(_, candidate)| candidate.clone())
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
        self.peek().map_or(self, |c| self.advance(c.len_utf8()))
    }

    fn advance(self, len: usize) -> Self {
        let (skipped, rest) =
            self.rest.split_at_checked(len.min(self.rest.len())).unwrap_or(("", self.rest));
        Self { rest, line: self.line + skipped.matches('\n').count() }
    }

    /// Skips past `end`, or to the end.
    fn skip_past(self, end: &str) -> Self {
        self.advance(self.rest.find(end).map_or(self.rest.len(), |at| at + end.len()))
    }

    fn take_while(self, keep: impl Fn(char) -> bool) -> (&'s str, Self) {
        let len = self.rest.find(|c| !keep(c)).unwrap_or(self.rest.len());
        (self.rest.get(..len).unwrap_or_default(), self.advance(len))
    }

    fn skip_space(self) -> Self {
        self.take_while(char::is_whitespace).1
    }

    /// Reads a string quoted with the next char, with `\` escapes when
    /// `escapes`.
    fn quoted(self, escapes: bool) -> (String, Self) {
        let quote = self.peek();
        let body = self.bump();
        // `Err` is the offset of the closing quote; `Ok` means it never closes.
        let closing = body
            .rest
            .char_indices()
            .try_fold(false, |escaped, (at, c)| match (escaped, c) {
                (false, '\\') if escapes => Ok(true),
                (false, c) if Some(c) == quote => Err(at),
                _ => Ok(false),
            })
            .err();
        let text_end = closing.unwrap_or(body.rest.len());
        let text = unescape(body.rest.get(..text_end).unwrap_or_default(), escapes);
        let used = closing.map_or(text_end, |at| at + quote.map_or(0, char::len_utf8));
        (text, body.advance(used))
    }
}

/// `text` without its `\` escape chars when `escapes`.
fn unescape(text: &str, escapes: bool) -> String {
    text.chars()
        .scan(false, |escaped, c| {
            let skipped = escapes && !*escaped && c == '\\';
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
            .map_or(open, |at| open.get(..at).unwrap_or(open));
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
    let (end, self_closing) =
        scanned.last().map_or((cursor, false), |step| (step.cursor.skip_space(), step.found.1));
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
        cursor.quoted(false)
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
    if cursor.peek() == Some('"') { cursor.quoted(true).1 } else { skip_depth(cursor, 0) }
}

fn skip_depth(cursor: Cursor<'_>, depth: usize) -> Cursor<'_> {
    match cursor.peek() {
        None => cursor,
        Some('"') => skip_depth(cursor.quoted(true).1, depth),
        Some('(' | '[' | '{') => skip_depth(cursor.bump(), depth + 1),
        Some(')' | ']' | '}') if depth <= 1 => cursor.bump(),
        Some(')' | ']' | '}') => skip_depth(cursor.bump(), depth - 1),
        Some(_) => skip_depth(cursor.bump(), depth),
    }
}

/// Skips `@if …`, `@for …` or `@let …;` up to the block or past the `;`.
fn skip_statement(cursor: Cursor<'_>) -> Cursor<'_> {
    match cursor.peek() {
        None | Some('{' | '}') => cursor,
        Some(';') => cursor.bump(),
        Some('(' | '[' | '"') => skip_statement(skip_group(cursor)),
        Some(_) => skip_statement(cursor.bump()),
    }
}

/// Reads maud markup up to the `}` closing the block of `parent`; returns the
/// tags and the cursor after the `}`.
fn maud_block<'s>(cursor: Cursor<'s>, parent: Option<&str>) -> (Vec<Tag>, Cursor<'s>) {
    let scanned = steps(vec![], cursor, |cursor| maud_item(cursor, parent));
    let end = scanned.last().map_or(cursor, |step| step.cursor);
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
    let cursor = cursor.skip_space();
    match cursor.peek() {
        None => (vec![element], cursor),
        Some(';') => (vec![element], cursor.bump()),
        Some('{') => {
            let (children, cursor) = maud_block(cursor.bump(), Some(&element.name));
            (std::iter::once(element).chain(children).collect(), cursor)
        }
        Some('.' | '#') => maud_attributes(skip_shorthand(cursor.bump()), element),
        Some(c) if is_name(c) => {
            let (attribute, cursor) = cursor.take_while(is_name);
            let (value, cursor) = match cursor.peek() {
                Some('=') => maud_value(cursor.bump().skip_space()),
                Some('[') => (None, skip_group(cursor)),
                _ => (None, cursor),
            };
            let attributes =
                element.attributes.iter().cloned().chain([(attribute.to_owned(), value)]).collect();
            maud_attributes(cursor, Tag { attributes, ..element })
        }
        // A bare string or splice: `name` was text, not an element.
        Some(_) => (vec![], cursor),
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
            let (value, cursor) = cursor.quoted(true);
            (Some(value), cursor)
        }
        Some('(' | '[' | '{') => (None, skip_group(cursor)),
        _ => (None, cursor.take_while(|next| is_name(next) || next == '.').1),
    }
}

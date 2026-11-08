// style: legacy
//! `sofi lint`: checks custom elements in HTML and maud `html!` markup
//! against a manifest without a browser.

use std::collections::{HashMap, HashSet};

use crate::{Generated, ir};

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
        let mean = |suggestion: &Option<String>| {
            suggestion
                .as_ref()
                .map(|s| format!(" (did you mean \"{s}\"?)"))
                .unwrap_or_default()
        };
        match &self.kind {
            FindingKind::UnknownElement { suggestion } => {
                let suggestion = suggestion
                    .as_ref()
                    .map(|s| format!(" (did you mean <{s}>?)"))
                    .unwrap_or_default();
                write!(f, "unknown element <{}>{suggestion}", self.tag)
            }
            FindingKind::UnknownAttribute { name, suggestion } => write!(
                f,
                "<{}> unknown attribute \"{name}\"{}",
                self.tag,
                mean(suggestion)
            ),
            FindingKind::BadValue {
                name,
                value,
                allowed,
            } => {
                let allowed: Vec<String> =
                    allowed.iter().map(|v| format!("\"{v}\"")).collect();
                write!(
                    f,
                    "<{}> {name}: value \"{value}\" not in {}",
                    self.tag,
                    allowed.join(" | ")
                )
            }
            FindingKind::UnknownSlot { slot, suggestion } => write!(
                f,
                "<{}> unknown slot \"{slot}\"{}",
                self.tag,
                mean(suggestion)
            ),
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
        Self {
            checker: Checker::new(generated.elements()),
        }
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
    attributes: HashMap<String, Option<Vec<String>>>,
    slots: HashSet<String>,
}

/// The elements of a manifest, ready to check markup.
#[derive(Debug)]
pub(crate) struct Checker {
    elements: HashMap<String, Known>,
    /// `sl-` for `sl-button`: tags with one of these are the library's.
    prefixes: HashSet<String>,
}

impl Checker {
    pub(crate) fn new(elements: &[ir::Element]) -> Self {
        let elements: HashMap<String, Known> = elements
            .iter()
            .map(|element| {
                let attributes = element
                    .attributes
                    .iter()
                    .map(|attribute| {
                        (attribute.name.clone(), literals(&attribute.ty.kind))
                    })
                    .collect();
                let slots = element
                    .style
                    .slots
                    .iter()
                    .map(|s| s.name.clone())
                    .chain(
                        element
                            .slots
                            .iter()
                            .any(|s| matches!(s, ir::Slot::Default))
                            .then(String::new),
                    )
                    .collect();
                (element.tag.to_string(), Known { attributes, slots })
            })
            .collect();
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
        let mut findings = Vec::new();
        for tag in &tags {
            self.tag(tag, &mut findings);
        }
        findings
    }

    fn tag(&self, tag: &Tag, findings: &mut Vec<Finding>) {
        let finding = |kind| Finding {
            line: tag.line,
            tag: tag.name.clone(),
            kind,
        };
        if let (Some(parent), Some((_, Some(slot)))) = (
            tag.parent
                .as_ref()
                .and_then(|p| self.elements.get(p).map(|k| (p, k))),
            tag.attributes.iter().find(|(name, _)| name == "slot"),
        ) && !parent.1.slots.contains(slot)
        {
            findings.push(Finding {
                line: tag.line,
                tag: parent.0.clone(),
                kind: FindingKind::UnknownSlot {
                    slot: slot.clone(),
                    suggestion: closest(slot, parent.1.slots.iter()),
                },
            });
        }
        let Some(known) = self.elements.get(&tag.name) else {
            if self
                .prefixes
                .iter()
                .any(|prefix| tag.name.starts_with(prefix.as_str()))
            {
                findings.push(finding(FindingKind::UnknownElement {
                    suggestion: closest(&tag.name, self.elements.keys()),
                }));
            }
            return;
        };
        for (name, value) in &tag.attributes {
            match known.attributes.get(name) {
                None if !global(name) => {
                    findings.push(finding(FindingKind::UnknownAttribute {
                        name: name.clone(),
                        suggestion: closest(name, known.attributes.keys()),
                    }));
                }
                Some(Some(allowed)) => {
                    if let Some(value) = value
                        && !allowed.contains(value)
                    {
                        findings.push(finding(FindingKind::BadValue {
                            name: name.clone(),
                            value: value.clone(),
                            allowed: allowed.clone(),
                        }));
                    }
                }
                None | Some(None) => {}
            }
        }
    }
}

/// The literals a closed union allows; `None` for any other type.
fn literals(kind: &ir::Kind) -> Option<Vec<String>> {
    let (ir::Kind::Union(members) | ir::Kind::Named { members, .. }) = kind else {
        return None;
    };
    members
        .iter()
        .map(|member| match member {
            ir::Member::StringLiteral { value, .. } => Some(value.clone()),
            ir::Member::NumberLiteral { text, .. } => Some(text.clone()),
            ir::Member::String | ir::Member::Number | ir::Member::Boolean => None,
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
fn closest<'a>(
    name: &str,
    candidates: impl Iterator<Item = &'a String>,
) -> Option<String> {
    candidates
        .map(|candidate| (distance(name, candidate), candidate))
        .filter(|(d, _)| *d <= 2)
        .min()
        .map(|(_, candidate)| candidate.clone())
}

/// Levenshtein distance.
fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut previous = row.first().copied().unwrap_or_default();
        let mut next = vec![i + 1];
        for (j, cb) in b.iter().enumerate() {
            let above = row.get(j + 1).copied().unwrap_or_default();
            let left = next.last().copied().unwrap_or_default();
            next.push(
                (previous + usize::from(ca != *cb))
                    .min(above + 1)
                    .min(left + 1),
            );
            previous = above;
        }
        row = next;
    }
    row.last().copied().unwrap_or_default()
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
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta",
    "source", "track", "wbr",
];

fn is_name(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == ':'
}

/// A cursor over source text that knows its line.
struct Cursor<'s> {
    rest: &'s str,
    line: usize,
}

impl<'s> Cursor<'s> {
    fn new(source: &'s str) -> Self {
        Self {
            rest: source,
            line: 1,
        }
    }

    fn peek(&self) -> Option<char> {
        self.rest.chars().next()
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.advance(c.len_utf8());
        Some(c)
    }

    fn advance(&mut self, len: usize) {
        let (skipped, rest) = self.rest.split_at(len.min(self.rest.len()));
        self.line += skipped.matches('\n').count();
        self.rest = rest;
    }

    /// Skips past `end`, or to the end.
    fn skip_past(&mut self, end: &str) {
        let len = self
            .rest
            .find(end)
            .map_or(self.rest.len(), |at| at + end.len());
        self.advance(len);
    }

    fn take_while(&mut self, keep: impl Fn(char) -> bool) -> &'s str {
        let len = self.rest.find(|c| !keep(c)).unwrap_or(self.rest.len());
        let (taken, _) = self.rest.split_at(len);
        self.advance(len);
        taken
    }

    fn skip_space(&mut self) {
        self.take_while(char::is_whitespace);
    }

    /// Reads a string quoted with the next char, with `\` escapes when
    /// `escapes`.
    fn quoted(&mut self, escapes: bool) -> String {
        let quote = self.bump();
        let mut value = String::new();
        while let Some(c) = self.bump() {
            match c {
                '\\' if escapes => value.extend(self.bump()),
                c if Some(c) == quote => break,
                c => value.push(c),
            }
        }
        value
    }
}

fn html_tags(source: &str) -> Vec<Tag> {
    let mut cursor = Cursor::new(source);
    let mut open: Vec<String> = Vec::new();
    let mut tags = Vec::new();
    loop {
        cursor.skip_past("<");
        if cursor.rest.is_empty() {
            return tags;
        }
        if cursor.rest.starts_with("!--") {
            cursor.skip_past("-->");
            continue;
        }
        if cursor.rest.starts_with('/') {
            cursor.bump();
            let name = cursor.take_while(is_name).to_ascii_lowercase();
            if let Some(at) = open.iter().rposition(|tag| *tag == name) {
                open.truncate(at);
            }
            continue;
        }
        let line = cursor.line;
        let name = cursor.take_while(is_name).to_ascii_lowercase();
        if name.is_empty() {
            continue;
        }
        let mut attributes = Vec::new();
        let mut self_closing = false;
        loop {
            cursor.skip_space();
            match cursor.peek() {
                None | Some('>') => break,
                Some('/') => {
                    cursor.bump();
                    self_closing = true;
                    continue;
                }
                _ => {}
            }
            let attribute = cursor
                .take_while(|c| !c.is_whitespace() && !matches!(c, '=' | '>' | '/'))
                .to_ascii_lowercase();
            if attribute.is_empty() {
                cursor.bump();
                continue;
            }
            cursor.skip_space();
            let value = if cursor.peek() == Some('=') {
                cursor.bump();
                cursor.skip_space();
                Some(match cursor.peek() {
                    Some('"' | '\'') => cursor.quoted(false),
                    _ => cursor
                        .take_while(|c| !c.is_whitespace() && c != '>')
                        .to_owned(),
                })
            } else {
                None
            };
            attributes.push((attribute, value));
        }
        cursor.bump();
        tags.push(Tag {
            parent: open.last().cloned(),
            name: name.clone(),
            line,
            attributes,
        });
        if matches!(name.as_str(), "script" | "style") {
            cursor.skip_past(&format!("</{name}"));
        } else if !self_closing && !VOID.contains(&name.as_str()) {
            open.push(name);
        }
    }
}

fn maud_tags(source: &str) -> Vec<Tag> {
    let mut cursor = Cursor::new(source);
    let mut tags = Vec::new();
    loop {
        cursor.skip_past("html!");
        if cursor.rest.is_empty() {
            return tags;
        }
        cursor.skip_space();
        if cursor.peek() == Some('{') {
            cursor.bump();
            maud_block(&mut cursor, None, &mut tags);
        }
    }
}

/// Skips a bracketed group starting at the cursor, strings inside included.
fn skip_group(cursor: &mut Cursor<'_>) {
    if cursor.peek() == Some('"') {
        cursor.quoted(true);
        return;
    }
    let mut depth = 0_usize;
    while let Some(c) = cursor.peek() {
        match c {
            '"' => {
                cursor.quoted(true);
                continue;
            }
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    cursor.bump();
                    return;
                }
            }
            _ => {}
        }
        cursor.bump();
    }
}

/// Reads maud markup up to the `}` closing the block of `parent`.
fn maud_block(cursor: &mut Cursor<'_>, parent: Option<&str>, tags: &mut Vec<Tag>) {
    loop {
        cursor.skip_space();
        if cursor.rest.starts_with("//") {
            cursor.skip_past("\n");
            continue;
        }
        let Some(c) = cursor.peek() else { return };
        match c {
            '}' => {
                cursor.bump();
                return;
            }
            '{' => {
                cursor.bump();
                maud_block(cursor, parent, tags);
            }
            '@' => {
                // `@if …`, `@for …`, `@let …;`: children stay the parent's.
                while let Some(next) = cursor.peek() {
                    match next {
                        '{' | ';' | '}' => break,
                        '(' | '[' | '"' => skip_group(cursor),
                        _ => {
                            cursor.bump();
                        }
                    }
                }
                if cursor.peek() == Some(';') {
                    cursor.bump();
                }
            }
            '(' | '[' | '"' => skip_group(cursor),
            c if is_name(c) => maud_element(cursor, parent, tags),
            _ => {
                cursor.bump();
            }
        }
    }
}

/// Reads one maud element from its name through its `;` or block.
fn maud_element(cursor: &mut Cursor<'_>, parent: Option<&str>, tags: &mut Vec<Tag>) {
    let line = cursor.line;
    let name = cursor.take_while(is_name).to_owned();
    let mut attributes = Vec::new();
    loop {
        cursor.skip_space();
        match cursor.peek() {
            None => break,
            Some(';') => {
                cursor.bump();
                break;
            }
            Some('{') => {
                cursor.bump();
                tags.push(Tag {
                    name: name.clone(),
                    line,
                    parent: parent.map(str::to_owned),
                    attributes,
                });
                maud_block(cursor, Some(&name), tags);
                return;
            }
            Some('.' | '#') => {
                cursor.bump();
                match cursor.peek() {
                    Some('(' | '"') => skip_group(cursor),
                    _ => {
                        cursor.take_while(is_name);
                    }
                }
                if cursor.peek() == Some('[') {
                    skip_group(cursor);
                }
            }
            Some(c) if is_name(c) => {
                let attribute = cursor.take_while(is_name).to_owned();
                let value = match cursor.peek() {
                    Some('=') => {
                        cursor.bump();
                        cursor.skip_space();
                        if cursor.peek() == Some('"') {
                            Some(cursor.quoted(true))
                        } else {
                            if matches!(cursor.peek(), Some('(' | '[' | '{')) {
                                skip_group(cursor);
                            } else {
                                cursor.take_while(|next| is_name(next) || next == '.');
                            }
                            None
                        }
                    }
                    Some('[') => {
                        skip_group(cursor);
                        None
                    }
                    _ => None,
                };
                attributes.push((attribute, value));
            }
            Some(_) => {
                // A bare string or splice: `name` was text, not an element.
                return;
            }
        }
    }
    tags.push(Tag {
        name,
        line,
        parent: parent.map(str::to_owned),
        attributes,
    });
}

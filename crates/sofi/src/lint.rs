//! `sofi lint`: checks custom elements in HTML and maud `html!` markup
//! against a manifest without a browser.

use std::collections::{BTreeMap, BTreeSet};

use sofi_codegen::ir::{Element, Slot, ValueKind};
use sofi_types::element::TagName;
pub use sofi_types::lint::{MarkupFinding, Syntax};

use crate::GeneratedModule;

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
    elements: BTreeMap<TagName, ElementSchema>,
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
        let elements: BTreeMap<TagName, ElementSchema> = modules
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
fn element_schema(element: &Element) -> (TagName, ElementSchema) {
    let attributes = element
        .attributes
        .iter()
        .map(|attribute| (attribute.name.to_string(), literals(&attribute.ty.kind)))
        .collect();
    let default = element.slots.iter().any(|s| matches!(s, Slot::Default));
    let slots = element
        .style
        .slots
        .iter()
        .map(|s| s.name.clone())
        .chain(default.then(String::new))
        .collect();
    (element.tag.clone(), ElementSchema { attributes, slots })
}

/// Every mistake in one tag: its slot in the parent, then the element or its
/// attributes.
fn tag_findings(linter: &Linter, tag: &StartTag) -> Vec<MarkupFinding> {
    let slot = unknown_slot(linter, tag);
    let Some((known_tag, schema)) = linter.elements.get_key_value(tag.name.as_str()) else {
        return slot.into_iter().chain(unknown_element(linter, tag)).collect();
    };
    let attributes = tag
        .attributes
        .iter()
        .filter_map(|attribute| attribute_finding(known_tag, tag.line, schema, attribute));
    slot.into_iter().chain(attributes).collect()
}

/// A `slot` value the library parent of `tag` does not have.
fn unknown_slot(linter: &Linter, tag: &StartTag) -> Option<MarkupFinding> {
    let parent = tag.parent.as_deref()?;
    let (known_parent, schema) = linter.elements.get_key_value(parent)?;
    let slot = tag.attributes.iter().find(|(name, _)| name == "slot")?.1.as_ref()?;
    (!schema.slots.contains(slot)).then(|| MarkupFinding::UnknownSlot {
        line: tag.line,
        tag: known_parent.clone(),
        slot: slot.clone(),
        suggestion: closest(slot, schema.slots.iter()).cloned(),
    })
}

/// `tag` when it has the library's prefix but no element.
fn unknown_element(linter: &Linter, tag: &StartTag) -> Option<MarkupFinding> {
    let library = linter.prefixes.iter().any(|prefix| tag.name.starts_with(prefix.as_str()));
    let name = tag.name.parse().ok()?;
    library.then(|| MarkupFinding::UnknownElement {
        line: tag.line,
        tag: name,
        suggestion: closest(&tag.name, linter.elements.keys()).map(|t| t.as_str().to_owned()),
    })
}

/// The mistake in attribute `name` of `tag`: unknown, or a value outside its
/// literals.
fn attribute_finding(
    tag: &TagName,
    line: usize,
    schema: &ElementSchema,
    (name, value): &(String, Option<String>),
) -> Option<MarkupFinding> {
    match schema.attributes.get(name) {
        None if !is_global_attribute(name) => Some(MarkupFinding::UnknownAttribute {
            line,
            tag: tag.clone(),
            name: name.clone(),
            suggestion: closest(name, schema.attributes.keys()).cloned(),
        }),
        Some(Some(allowed)) => {
            value.as_ref().filter(|v| !allowed.contains(*v)).map(|value| MarkupFinding::BadValue {
                line,
                tag: tag.clone(),
                name: name.clone(),
                value: value.clone(),
                allowed: allowed.clone(),
            })
        }
        None | Some(None) => None,
    }
}

/// The literals a closed union allows; `None` for any other type.
fn literals(kind: &ValueKind) -> Option<Vec<String>> {
    kind.union_members()?.iter().map(|member| member.literal_text().map(str::to_owned)).collect()
}

/// Attributes every HTML element accepts.
fn is_global_attribute(name: &str) -> bool {
    sofi_codegen::engine::tooling::has_global_attribute(name)
        || matches!(
            name,
            "is" | "nonce" | "accesskey" | "inputmode" | "enterkeyhint" | "autocapitalize"
        )
        || name.starts_with("aria-")
        || name.starts_with("data-")
        || name.starts_with("on")
}

/// The candidate within edit distance 2 of `name`, the nearest first.
pub(crate) fn closest<'a, T: AsRef<str> + Ord + ?Sized + 'a>(
    name: &str,
    candidates: impl Iterator<Item = &'a T>,
) -> Option<&'a T> {
    candidates
        .filter_map(|candidate| {
            sofi_types::text::bounded_levenshtein(name, candidate.as_ref(), 2)
                .map(|d| (d, candidate))
        })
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
    c == ':' || sofi_types::element::is_tag_char(c.to_ascii_lowercase())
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
}

type Attribute = (String, Option<String>);

// Keep one reusable slot per nesting level. Both scanners use this scratch
// space across siblings, not a copy of the path for every tag.
struct Levels<T> {
    slots: Vec<T>,
    depth: usize,
}

impl<T: Default> Levels<T> {
    fn new() -> Self {
        Self { slots: Vec::new(), depth: 0 }
    }

    fn current(&mut self) -> Option<&mut T> {
        self.slots.get_mut(self.depth.checked_sub(1)?)
    }

    fn leave(&mut self) {
        self.depth = self.depth.saturating_sub(1);
    }

    fn active(&self) -> &[T] {
        self.slots.get(..self.depth).unwrap_or_default()
    }
}

fn enter<T: Default>(levels: &mut Levels<T>, value: T) {
    if levels.depth == levels.slots.len() {
        levels.slots.resize_with(levels.depth.max(4) * 2, T::default);
    }
    if let Some(slot) = levels.slots.get_mut(levels.depth) {
        *slot = value;
        levels.depth += 1;
    }
}

pub(crate) fn html_tags(source: &str) -> Vec<StartTag> {
    let mut cursor = Cursor::new(source);
    let mut open = Levels::new();
    std::iter::from_fn(|| {
        let (tag, next) = html_tag(cursor, &mut open)?;
        cursor = next;
        Some(tag)
    })
    .flatten()
    .collect()
}

/// The tag after the next `<` (`None` for a comment, an end tag or a bare
/// `<`) and the cursor after it; `None` at the end.
fn html_tag<'s>(
    cursor: Cursor<'s>,
    open: &mut Levels<&'s str>,
) -> Option<(Option<StartTag>, Cursor<'s>)> {
    let cursor = cursor.skip_past("<");
    if cursor.rest.is_empty() {
        return None;
    }
    if cursor.rest.starts_with("!--") {
        return Some((None, cursor.skip_past("-->")));
    }
    if cursor.rest.starts_with('/') {
        let (name, cursor) = cursor.bump().take_while(is_name);
        open.depth = open
            .active()
            .iter()
            .rposition(|tag| tag.eq_ignore_ascii_case(name))
            .unwrap_or(open.depth);
        return Some((None, cursor));
    }
    let line = cursor.line;
    let (raw, cursor) = cursor.take_while(is_name);
    if raw.is_empty() {
        return Some((None, cursor));
    }
    let ParsedAttributes { attributes, closing, cursor } = html_attributes(cursor);
    let cursor = cursor.bump();
    let parent = open.active().last().map(|name| name.to_ascii_lowercase());
    let tag = StartTag { parent, name: raw.to_ascii_lowercase(), line, attributes };
    if matches!(tag.name.as_str(), "script" | "style") {
        let end = skip_raw_text(cursor, &tag.name);
        return Some((Some(tag), end));
    }
    if closing == TagClosing::Open && !VOID.contains(&tag.name.as_str()) {
        enter(open, raw);
    }
    Some((Some(tag), cursor))
}

// A longer name like `</scripture>` does not end a raw-text element.
fn skip_raw_text<'s>(cursor: Cursor<'s>, name: &str) -> Cursor<'s> {
    let end = cursor.rest.match_indices("</").find_map(|(offset, prefix)| {
        let start = offset + prefix.len();
        let (candidate, tail) = cursor.rest.get(start..)?.split_at_checked(name.len())?;
        (candidate.eq_ignore_ascii_case(name)
            && tail.starts_with(|c: char| c.is_ascii_whitespace() || matches!(c, '/' | '>')))
        .then_some(start + name.len())
    });
    cursor.advance(end.unwrap_or(cursor.rest.len()))
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum TagClosing {
    #[default]
    Open,
    SelfClosing,
}

struct ParsedAttributes<'s> {
    attributes: Vec<Attribute>,
    closing: TagClosing,
    cursor: Cursor<'s>,
}

/// Stops at `>` without consuming it. Only a final slash closes the tag.
fn html_attributes(mut cursor: Cursor<'_>) -> ParsedAttributes<'_> {
    let mut closing = TagClosing::Open;
    let attributes = std::iter::from_fn(|| {
        cursor = cursor.skip_space();
        let c = cursor.peek().filter(|c| *c != '>')?;
        closing = match c {
            '/' => TagClosing::SelfClosing,
            _ => TagClosing::Open,
        };
        let (attr, next) = html_attribute(cursor);
        cursor = next;
        Some(attr)
    })
    .flatten()
    .collect();
    ParsedAttributes { attributes, closing, cursor }
}

fn html_attribute(cursor: Cursor<'_>) -> (Option<Attribute>, Cursor<'_>) {
    let (name, cursor) = cursor.take_while(|c| !c.is_whitespace() && !matches!(c, '=' | '>' | '/'));
    if name.is_empty() {
        return (None, cursor.bump());
    }
    let name = name.to_ascii_lowercase();
    let cursor = cursor.skip_space();
    if cursor.peek() != Some('=') {
        return (Some((name, None)), cursor);
    }
    let cursor = cursor.bump().skip_space();
    let (value, cursor) = match cursor.peek() {
        Some(quote @ ('"' | '\'')) => {
            let (value, end) = cursor.bump().take_while(|c| c != quote);
            (value, end.bump())
        }
        _ => cursor.take_while(|c| !c.is_whitespace() && c != '>'),
    };
    (Some((name, Some(value.to_owned()))), cursor)
}

pub(crate) mod maud_invocations;
use maud_invocations::maud_tags;

// Rust expands documentation comments to synthetic #[doc = "..."] tokens sharing
// the original comment span. An explicit doc attribute is ordinary Rust syntax.
fn is_doc_comment(source: &str, token: &proc_macro2::TokenTree) -> bool {
    source
        .get(token.span().byte_range())
        .is_some_and(|s| s.starts_with("//") || s.starts_with("/*"))
}

#[cfg(test)]
mod tests {
    use sofi_types::lint::{MarkupFinding, Syntax};

    use crate::{
        lint::{Linter, html_tags, maud_invocations::maud_tags},
        plan::elements::html,
    };

    type ExpectedAttr<'a> = (&'a str, Option<&'a str>);
    type ExpectedTag<'a> = (&'a str, &'a [ExpectedAttr<'a>]);
    type ActualTag<'a> = (&'a str, Vec<ExpectedAttr<'a>>);

    #[rstest::rstest]
    #[case::unicode_and_doc_comments(
        "/* 🦀 */ html! { /** sl-fake {} */\n/// sl-buton {}\nsl-button /* 🪶 */ variant=\"oops\"; }",
        Syntax::Maud, &[3]
    )]
    #[case::raw_and_escaped_values(
        r##"sofi::maud_html!(crate::ui; sl-button variant="pri\u{6d}ary";
            sl-button variant=r#"invalid"#;)"##,
        Syntax::Maud, &[2]
    )]
    #[case::deep_sibling_after_close(
        &format!("<sl-button>{}{}\n<span slot='bad'>", "<div>".repeat(128), "</div>".repeat(128)),
        Syntax::Html, &[2]
    )]
    #[case::unwind_mixed_case(
        "<SL-BUTTON><div><i></DIV><!-- comment --></unknown>\n<br><span slot='invalid'></sl-button>\n<span slot='invalid'>",
        Syntax::Html, &[2]
    )]
    #[case::nested_template_order(
        "html! { sl-button { (html! { sl-wrong; })\n span slot=\"invalid\"; } }",
        Syntax::Maud, &[2, 1]
    )]
    #[case::self_closing_sibling(
        r#"<sl-button /><span slot="invalid"></span>"#, Syntax::Html, &[]
    )]
    fn findings_keep_source_lines(
        #[case] source: &str,
        #[case] syntax: Syntax,
        #[case] expected: &[usize],
    ) {
        let generated = html::Elements::new("../../tests/fixtures/button.json").generate().unwrap();
        let findings = Linter::new(&generated).check(source, syntax);
        assert_eq!(findings.iter().map(MarkupFinding::line).collect::<Vec<_>>(), expected);
    }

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
        r#"html! { sl-button.primary #cta[is_active] variant="a\"b" { @let x = 1; sl-icon name="x"; } }"#,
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

    #[test]
    fn findings_preserve_tag_names_and_closest_suggestions() {
        let generated = html::Elements::new("../../tests/fixtures/button.json").generate().unwrap();
        let findings = Linter::new(&generated).check(
            "<sl-buton></sl-buton>\n<sl-button varint=\"x\" variant=\"oops\"><span slot=\"prefx\"></span></sl-button>",
            Syntax::Html,
        );
        assert_eq!(
            findings,
            [
                MarkupFinding::UnknownElement {
                    line: 1,
                    tag: "sl-buton".parse().unwrap(),
                    suggestion: Some("sl-button".to_owned()),
                },
                MarkupFinding::UnknownAttribute {
                    line: 2,
                    tag: "sl-button".parse().unwrap(),
                    name: "varint".to_owned(),
                    suggestion: Some("variant".to_owned()),
                },
                MarkupFinding::BadValue {
                    line: 2,
                    tag: "sl-button".parse().unwrap(),
                    name: "variant".to_owned(),
                    value: "oops".to_owned(),
                    allowed: ["primary", "danger", "2x"].map(str::to_owned).to_vec(),
                },
                MarkupFinding::UnknownSlot {
                    line: 2,
                    tag: "sl-button".parse().unwrap(),
                    slot: "prefx".to_owned(),
                    suggestion: Some("prefix".to_owned()),
                },
            ]
        );
    }
}

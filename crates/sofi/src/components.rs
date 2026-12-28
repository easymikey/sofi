//! Slot content and root attributes for Maud components.
use core::{fmt, iter::successors};
use std::{
    borrow::Cow,
    collections::{BTreeMap, btree_map::Entry},
};

use ::sofi::Markup;
use maud::{PreEscaped, Render};
use sofi_types::element::is_attribute_name;

// An empty manifest uses the same lowering and htmx checks as a generated kit.
#[doc(hidden)]
#[macro_export]
macro_rules! __sofi_local_schema {
    ($sofi:ident, $kit:path; $($markup:tt)*) => {
        $sofi::lower_maud! { $kit; $sofi; [{};] $($markup)* }
    };
}
#[doc(hidden)]
pub use crate::__sofi_local_schema as __sofi_schema;

#[doc(hidden)]
pub trait PropsBuilder {
    type Builder<Render>;
    fn builder<Render>(render: Render) -> Self::Builder<Render>;
}

/// Explains why [`Attrs::try_apply`] could not forward attributes.
///
/// # Examples
///
/// ```
/// use sofi::components::{Attrs, ApplyError};
/// let root = maud::html! { input disabled; };
/// let result = Attrs::new().with("disabled", None).try_apply(root);
/// assert!(matches!(result, Err(ApplyError::Conflict(_))));
/// ```
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum ApplyError {
    /// No complete, supported opening tag follows the optional declarations.
    InvalidRoot,
    /// A duplicate attribute cannot be combined safely.
    Conflict(String),
}

impl fmt::Display for ApplyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidRoot => f.write_str("expected a complete opening tag"),
            Self::Conflict(name) => write!(f, "conflicting root attribute `{name}`"),
        }
    }
}

impl core::error::Error for ApplyError {}

/// Raw attributes collected by `data-*`, `aria-*`, `hx-*` and similar tags of a local component.
///
/// Declare `attrs: Attrs` on a `#[component]` function and call [`Attrs::apply`] on the root
/// element it renders. Maud cannot splice attribute names, so `apply` writes the attributes
/// into the first start tag of the rendered markup.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Attrs(String);

impl Attrs {
    /// An empty set.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds an attribute, ignoring invalid names. `None` is a bare flag.
    #[must_use]
    pub fn with(mut self, name: &str, value: Option<String>) -> Self {
        render_attribute(&mut self.0, name, value);
        self
    }

    /// Merges forwarded attributes into a trusted Maud root, checking for conflicts.
    ///
    /// Combines `class` values with spaces and `style` declarations with semicolons,
    /// root first. Compares HTML names without ASCII case and normalizes attribute
    /// order and quoting. This is not a sanitizer: only forward trusted names and CSS.
    /// Use [`Self::apply`] for the original unchecked insertion behavior.
    ///
    /// # Errors
    ///
    /// Returns [`ApplyError`] for an unsupported root, duplicate flags or other
    /// duplicate names, including conflicts among forwarded attributes.
    ///
    /// # Examples
    ///
    /// ```
    /// # fn main() -> Result<(), sofi::components::ApplyError> {
    /// let attrs = sofi::components::Attrs::new().with("class", Some("active".into()));
    /// let _ = attrs.try_apply(maud::html! { button.button { "Save" } })?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn try_apply(&self, root: Markup) -> Result<Markup, ApplyError> {
        merge_root(root.into_string(), &self.0)
    }

    /// Writes the attributes into the first start tag of `root`.
    ///
    /// Skips leading whitespace, comments and a doctype. Without a complete
    /// opening tag at that point, returns `root` unchanged.
    #[must_use]
    pub fn apply(&self, mut root: Markup) -> Markup {
        insert_attributes(&mut root.0, &self.0);
        root
    }
}

impl Render for Attrs {
    fn render_to(&self, buffer: &mut String) {
        PreEscaped(&self.0).render_to(buffer);
    }
}

/// Renders borrowed or owned content in a component slot.
///
/// Maud escapes strings once, when rendering the slot. Pass trusted [`Markup`]
/// from `maud::html!` to preserve formatting without escaping it again.
///
/// # Examples
///
/// ```
/// use sofi::components::Slot;
///
/// let label = Slot::from("Save & continue");
/// let hint = maud::html! { em { "Required" } };
/// let help = Slot::from(&hint);
/// let _ = maud::html! { button { (label) } small { (help) } };
/// ```
#[derive(Clone, Debug)]
pub enum Slot<'a> {
    /// Plain text to escape when rendered.
    Text(Cow<'a, str>),
    /// Trusted Maud output to render as is.
    Markup(Cow<'a, Markup>),
}

impl Default for Slot<'_> {
    fn default() -> Self {
        Self::from("")
    }
}

impl<'a> From<&'a str> for Slot<'a> {
    fn from(value: &'a str) -> Self {
        Self::Text(Cow::Borrowed(value))
    }
}

impl From<String> for Slot<'_> {
    fn from(value: String) -> Self {
        Self::Text(Cow::Owned(value))
    }
}

impl<'a> From<Cow<'a, str>> for Slot<'a> {
    fn from(value: Cow<'a, str>) -> Self {
        Self::Text(value)
    }
}

impl From<Markup> for Slot<'_> {
    fn from(value: Markup) -> Self {
        Self::Markup(Cow::Owned(value))
    }
}

impl<'a> From<&'a Markup> for Slot<'a> {
    fn from(value: &'a Markup) -> Self {
        Self::Markup(Cow::Borrowed(value))
    }
}

impl Render for Slot<'_> {
    fn render_to(&self, buffer: &mut String) {
        match self {
            Self::Text(text) => text.as_ref().render_to(buffer),
            Self::Markup(markup) => markup.as_ref().render_to(buffer),
        }
    }
}

struct RenderFn<F>(F);

impl<F: Fn(&mut String)> Render for RenderFn<F> {
    fn render_to(&self, buffer: &mut String) {
        (self.0)(buffer);
    }
}

/// Streams raw markup into Maud's buffer from a closure without intermediate allocations.
///
/// # Examples
///
/// ```
/// use sofi::prelude::*;
///
/// let item = render_fn(|buf| *buf += "<span>hi</span>");
/// assert_eq!(html! { div { (item) } }.into_string(), "<div><span>hi</span></div>");
/// ```
#[must_use]
pub fn render_fn<F: Fn(&mut String)>(f: F) -> impl Render {
    RenderFn(f)
}

fn render_attribute(buffer: &mut String, name: &str, value: Option<String>) {
    if !is_attribute_name(name) {
        return;
    }
    PreEscaped(" ").render_to(buffer);
    PreEscaped(name).render_to(buffer);
    if let Some(value) = value {
        PreEscaped("=\"").render_to(buffer);
        value.render_to(buffer);
        PreEscaped("\"").render_to(buffer);
    }
}

fn merge_root(mut html: String, forwarded: &str) -> Result<Markup, ApplyError> {
    let tail = tag_tail(&html).ok_or(ApplyError::InvalidRoot)?;
    let mut attributes = BTreeMap::new();
    let end = collect_attributes(tail, &mut attributes)?.trim_ascii_start();
    if !(end.starts_with('>') || end.starts_with("/>"))
        || !collect_attributes(forwarded, &mut attributes)?.is_empty()
    {
        return Err(ApplyError::InvalidRoot);
    }
    let start = html.len().checked_sub(tail.len()).ok_or(ApplyError::InvalidRoot)?;
    let stop = html.len().checked_sub(end.len()).ok_or(ApplyError::InvalidRoot)?;
    let mut output = String::new();
    for attribute in attributes.into_values() {
        write_attribute(attribute, &mut output);
    }
    html.replace_range(start..stop, &output);
    Ok(PreEscaped(html))
}

fn insert_attributes(html: &mut String, attrs: &str) {
    if !attrs.is_empty()
        && let Some(tail) = tag_tail(html)
        && let Some(end) = successors(Some(tail), |s| attribute(s).map(|(_, rest)| rest)).last()
        && (end.trim_ascii_start().starts_with('>') || end.trim_ascii_start().starts_with("/>"))
        && let Some(at) = html.len().checked_sub(tail.len())
    {
        html.insert_str(at, attrs);
    }
}

fn tag_tail(html: &str) -> Option<&str> {
    let root = successors(Some(html.trim_ascii_start()), |s| {
        after_declaration(s).map(str::trim_ascii_start)
    })
    .last()?;
    let tag = root.strip_prefix('<')?;
    if !tag.starts_with(|c: char| c.is_ascii_alphabetic()) {
        return None;
    }
    Some(
        tag.trim_start_matches(|c: char| c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | ':')),
    )
}

/// Skips one comment or HTML doctype, never arbitrary declarations or text.
fn after_declaration(html: &str) -> Option<&str> {
    let declaration = html.strip_prefix("<!")?;
    if let Some(comment) = declaration.strip_prefix("--") {
        return comment.split_once("-->").map(|(_, tail)| tail);
    }
    let (body, tail) = declaration.split_once('>')?;
    let (kind, name) = body.split_once(|c: char| c.is_ascii_whitespace())?;
    (kind.eq_ignore_ascii_case("doctype")
        && name.split_ascii_whitespace().next()?.eq_ignore_ascii_case("html")
        && !name.contains('<'))
    .then_some(tail)
}

/// Consumes one existing attribute without mistaking a quoted `>` for the end of the tag.
fn attribute(tail: &str) -> Option<(Attribute<'_>, &str)> {
    let attr = tail.strip_prefix(|c: char| c.is_ascii_whitespace())?.trim_ascii_start();
    let end = attr
        .find(|c: char| c.is_ascii_whitespace() || matches!(c, '=' | '/' | '>'))
        .unwrap_or(attr.len());
    let (name, rest) = attr.split_at_checked(end)?;
    if !is_attribute_name(name) {
        return None;
    }
    let Some(value) = rest.trim_ascii_start().strip_prefix('=') else {
        return Some((Attribute { name, value: None }, rest));
    };
    let (value, remaining) = attribute_value(value.trim_ascii_start())?;
    Some((Attribute { name, value: Some(Cow::Borrowed(value)) }, remaining))
}

fn attribute_value(value: &str) -> Option<(&str, &str)> {
    if let quote @ ('\'' | '"') = value.chars().next()? {
        return value.strip_prefix(quote)?.split_once(quote);
    }
    let after = value.trim_start_matches(|c: char| {
        !c.is_ascii_whitespace() && !matches!(c, '\'' | '"' | '`' | '=' | '<' | '>')
    });
    let raw = value.get(..value.len().checked_sub(after.len())?)?;
    (!raw.is_empty()).then_some((raw, after))
}

struct Attribute<'a> {
    name: &'a str,
    // Values have already been escaped by Maud, including those from Attrs::with.
    value: Option<Cow<'a, str>>,
}

fn write_attribute(attr: Attribute<'_>, output: &mut String) {
    *output += " ";
    *output += attr.name;
    if let Some(value) = attr.value {
        *output += "=\"";
        *output += &value.replace('"', "&quot;");
        *output += "\"";
    }
}

fn merge(attr: &mut Attribute<'_>, next: &Attribute<'_>) -> Result<(), ApplyError> {
    let delimiter = if attr.name.eq_ignore_ascii_case("class") {
        " "
    } else if attr.name.eq_ignore_ascii_case("style") {
        "; "
    } else {
        return Err(ApplyError::Conflict(attr.name.to_owned()));
    };
    let (Some(left), Some(right)) = (&mut attr.value, &next.value) else {
        return Err(ApplyError::Conflict(attr.name.to_owned()));
    };
    *left.to_mut() += delimiter;
    *left.to_mut() += right;
    Ok(())
}

fn add_attribute<'a>(
    entry: Entry<'_, String, Attribute<'a>>,
    attr: Attribute<'a>,
) -> Result<(), ApplyError> {
    match entry {
        Entry::Vacant(slot) => {
            slot.insert(attr);
        }
        Entry::Occupied(mut slot) => merge(slot.get_mut(), &attr)?,
    }
    Ok(())
}

fn collect_attributes<'a>(
    mut tail: &'a str,
    attributes: &mut BTreeMap<String, Attribute<'a>>,
) -> Result<&'a str, ApplyError> {
    while let Some((attr, rest)) = attribute(tail) {
        add_attribute(attributes.entry(attr.name.to_ascii_lowercase()), attr)?;
        tail = rest;
    }
    Ok(tail)
}

#[cfg(test)]
mod tests {
    use maud::PreEscaped;

    use crate::components::{Attrs, Slot, render_fn};

    #[test]
    fn applies_escaped_attributes_to_the_root_tag() {
        let attrs = Attrs::new()
            .with("hx-post", Some("/x?a=1&b=\"2\"".to_owned()))
            .with("inert", None)
            .with("bad name", Some("x".to_owned()));
        let root = PreEscaped(r#"<button class="a">Go</button>"#.to_owned());
        assert_eq!(
            attrs.apply(root).into_string(),
            r#"<button hx-post="/x?a=1&amp;b=&quot;2&quot;" inert class="a">Go</button>"#
        );
    }

    #[test]
    fn leaves_text_roots_alone() {
        assert_eq!(
            Attrs::new().with("a", None).apply(PreEscaped("plain".to_owned())).into_string(),
            "plain"
        );
    }

    #[test]
    fn slot_escapes_all_text_inputs_once() {
        use std::borrow::Cow;

        use maud::Render as _;

        let text = r#"&amp; < " >"#;
        let slots = [
            Slot::from(text),
            Slot::from(text.to_owned()),
            Slot::from(Cow::Borrowed(text)),
            Slot::from(Cow::<str>::Owned(text.to_owned())),
        ];
        let rendered = slots.map(|slot| slot.render().into_string());
        assert_eq!(rendered, ["&amp;amp; &lt; &quot; &gt;"; 4]);
    }

    #[test]
    fn slot_preserves_borrowed_and_owned_maud_output() {
        use maud::Render as _;

        let expected = "A &amp; B";
        let markup = PreEscaped(expected.to_owned());
        assert_eq!(Slot::from(&markup).render().into_string(), expected);
        assert_eq!(Slot::from(markup).render().into_string(), expected);
    }

    #[test]
    fn render_fn_streams_directly_into_buffer() {
        use maud::Render as _;

        let rendered = render_fn(|buf| *buf += "<p>hello</p>").render();
        assert_eq!(rendered.into_string(), "<p>hello</p>");
    }
}

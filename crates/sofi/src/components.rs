//! Attributes forwarded to the root element of a `#[component]` (experimental).
use core::iter::successors;

use maud::{Markup, PreEscaped, Render};
use sofi_types::element::is_attribute_name;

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

fn insert_attributes(html: &mut String, attrs: &str) {
    if !attrs.is_empty()
        && let Some(at) = insertion_point(html)
    {
        html.insert_str(at, attrs);
    }
}

/// The offset right after the root tag name, measured from the original string.
fn insertion_point(html: &str) -> Option<usize> {
    let root = successors(Some(html.trim_ascii_start()), |s| {
        after_declaration(s).map(str::trim_ascii_start)
    })
    .last()?;
    let tag = root.strip_prefix('<')?;
    if !tag.starts_with(|c: char| c.is_ascii_alphabetic()) {
        return None;
    }
    let tail =
        tag.trim_start_matches(|c: char| c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | ':'));
    let at = html.len().checked_sub(tail.len())?;
    let end = successors(Some(tail), |s| after_attribute(s)).last()?.trim_ascii_start();
    (end.starts_with('>') || end.starts_with("/>")).then_some(at)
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
fn after_attribute(tail: &str) -> Option<&str> {
    let attr = tail.strip_prefix(|c: char| c.is_ascii_whitespace())?.trim_ascii_start();
    let end = attr.find(|c: char| c.is_ascii_whitespace() || matches!(c, '=' | '/' | '>'))?;
    let (name, rest) = attr.split_at_checked(end)?;
    if !is_attribute_name(name) {
        return None;
    }
    let Some(value) = rest.trim_ascii_start().strip_prefix('=') else {
        return Some(rest);
    };
    let value = value.trim_ascii_start();
    if let quote @ ('\'' | '"') = value.chars().next()? {
        return value.strip_prefix(quote)?.split_once(quote).map(|(_, after)| after);
    }
    let after = value.trim_start_matches(|c: char| {
        !c.is_ascii_whitespace() && !matches!(c, '\'' | '"' | '`' | '=' | '<' | '>')
    });
    (after.len() < value.len()).then_some(after)
}

#[cfg(test)]
mod tests {
    use maud::PreEscaped;

    use crate::components::Attrs;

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
}

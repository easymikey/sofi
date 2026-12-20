//! Attributes forwarded to the root element of a `#[component]` (experimental).
use maud::{Markup, PreEscaped, Render, html};

/// Raw attributes collected by `data-*`, `aria-*`, `hx-*` and similar tags of a local component.
///
/// Declare `attrs: Attrs` on a `#[component]` function and call [`Attrs::apply`] on the root
/// element it renders. Maud cannot splice attribute names, so `apply` writes the attributes
/// into the first start tag of the rendered markup.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Attrs(Vec<(String, Option<String>)>);

impl Attrs {
    /// An empty set.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds an attribute; `None` is a bare flag. Used by the generated `attr*` setters.
    #[must_use]
    pub fn with(self, name: &str, value: Option<String>) -> Self {
        Self(self.0.into_iter().chain([(name.to_owned(), value)]).collect())
    }

    /// Writes the attributes into the first start tag of `root`.
    #[must_use]
    pub fn apply(&self, root: Markup) -> Markup {
        let html = root.into_string();
        let rendered = self.render().into_string();
        let joined = insertion_point(&html)
            .and_then(|at| html.split_at_checked(at))
            .map(|(head, tail)| format!("{head}{rendered}{tail}"));
        PreEscaped(joined.unwrap_or(html))
    }
}

/// The offset right after the tag name of the first start tag.
fn insertion_point(html: &str) -> Option<usize> {
    let rest = html.strip_prefix('<')?;
    rest.find(|c: char| c.is_whitespace() || c == '>' || c == '/').map(|end| end + 1)
}

/// A name that cannot break out of the start tag.
fn safe(name: &str) -> bool {
    !name.is_empty() && !name.contains(|c: char| c.is_whitespace() || "\"'<>/=".contains(c))
}

impl Render for Attrs {
    /// ` name="escaped"` fragments; names that are not valid attribute names are dropped.
    fn render(&self) -> Markup {
        let text: String = self
            .0
            .iter()
            .filter(|(name, _)| safe(name))
            .map(|(name, value)| match value {
                Some(value) => format!(" {name}=\"{}\"", html! { (value) }.into_string()),
                None => format!(" {name}"),
            })
            .collect();
        PreEscaped(text)
    }
}

#[cfg(test)]
mod tests {
    use super::Attrs;
    use maud::PreEscaped;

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

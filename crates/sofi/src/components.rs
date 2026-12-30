//! Slot content and root attributes for Maud components.
use std::{borrow::Cow, fmt::Display};

use ::sofi::Markup;
use render::{Output, Render};
use sofi_types::element::is_attribute_name;

#[cfg_attr(all(feature = "maud-0-28", not(feature = "maud-0-27")), path = "components/maud_028.rs")]
#[cfg_attr(any(not(feature = "maud-0-28"), feature = "maud-0-27"), path = "components/maud_027.rs")]
pub(crate) mod render;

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

// The output can vary with the props lifetime, including a class borrowed for one splice.
#[doc(hidden)]
pub trait RenderProps<P> {
    type Output: Render;
    fn __sofi_render(self, props: P) -> Self::Output;
}

impl<P, R: Render, F: FnOnce(P) -> R> RenderProps<P> for F {
    type Output = R;

    fn __sofi_render(self, props: P) -> R {
        self(props)
    }
}

// Handwritten local builders expose only `children` and Maud's rendering trait.
// Inherent methods on generated builders take precedence over these fallbacks.
#[doc(hidden)]
pub trait IntoRender: Sized {
    #[must_use]
    fn __sofi_into_render(self, _: &mut String) -> Self {
        self
    }

    fn __sofi_owned_children<C, T>(
        self,
        body: C,
        _: impl FnOnce(Markup) -> Markup,
        set: impl FnOnce(Self, C) -> T,
    ) -> T {
        set(self, body)
    }
}

impl<T> IntoRender for T {}

// Inherent prop setters take precedence over these methods, including on partial builders.
#[doc(hidden)]
pub trait GlobalAttrsFallback: Sized {
    #[must_use]
    fn __sofi_global_attr(self, name: &str, value: Option<impl Display>) -> Self;

    #[must_use]
    fn role(self, value: impl Display) -> Self {
        self.role_opt(Some(value))
    }

    #[must_use]
    fn role_opt(self, value: Option<impl Display>) -> Self {
        self.__sofi_global_attr("role", value)
    }

    #[must_use]
    fn slot(self, value: impl Display) -> Self {
        self.slot_opt(Some(value))
    }

    #[must_use]
    fn slot_opt(self, value: Option<impl Display>) -> Self {
        self.__sofi_global_attr("slot", value)
    }

    #[must_use]
    fn style(self, value: impl Display) -> Self {
        self.style_opt(Some(value))
    }

    #[must_use]
    fn style_opt(self, value: Option<impl Display>) -> Self {
        self.__sofi_global_attr("style", value)
    }
}

// Travel with the `Attrs` type in the macro namespace. Its path resolves the runtime
// even for `#[component]` users who renamed Sofi or imported it through a UI crate.
#[doc(hidden)]
#[macro_export]
macro_rules! __sofi_global_attrs {
    ($builder:ident $($args:tt)*) => {
        impl $($args)* $crate::components::GlobalAttrsFallback for $builder $($args)* {
            fn __sofi_global_attr(
                self, name: &str, value: ::core::option::Option<impl ::core::fmt::Display>,
            ) -> Self {
                self.attr_optional(name, value)
            }
        }
    };
}
#[doc(hidden)]
pub use crate::__sofi_global_attrs as Attrs;

// Dispatch at the template call site, before a generic setter erases the child type.
// Only an owned Html prop needs to materialize a borrowed or lazy value.
#[doc(hidden)]
pub trait IntoMarkup {
    fn __sofi_into_markup(self) -> Markup;
}

impl IntoMarkup for Markup {
    fn __sofi_into_markup(self) -> Markup {
        self
    }
}

impl IntoMarkup for Slot<'_> {
    fn __sofi_into_markup(self) -> Markup {
        match self {
            Self::Markup(markup) => markup.into_owned(),
            Self::Text(text) => text.as_ref().__sofi_into_markup(),
        }
    }
}

/// Raw attributes collected by `data-*`, `aria-*`, `hx-*` and similar tags of a local component.
///
/// Declare `attrs: &Attrs` on a `#[component]` function to borrow the collected attributes,
/// or use `attrs: Attrs` to take ownership. Use `attrs=(attrs)` on the receiving
/// native or generated custom element in Sofi's `html!`. The macro writes
/// attributes directly into the opening tag and combines `class` and `style` values, root first.
///
/// # Examples
///
/// ```
/// use sofi::prelude::*;
///
/// #[component]
/// fn save_button(attrs: &Attrs) -> Html {
///     html! { button.btn attrs=(attrs) { "Save" } }
/// }
/// let _ = html! { save-button hx-post="/save"; };
/// ```
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Attrs {
    other: String,
    class: Option<String>,
    style: Option<String>,
}

impl Attrs {
    /// An empty set.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds an attribute, ignoring invalid names. `None` is a bare flag.
    /// Bare `class` and `style` flags are ignored.
    #[must_use]
    pub fn with(mut self, name: &str, value: Option<String>) -> Self {
        match value {
            Some(value) if name.eq_ignore_ascii_case("class") => join(&mut self.class, " ", value),
            Some(value) if name.eq_ignore_ascii_case("style") => join(&mut self.style, "; ", value),
            None if name.eq_ignore_ascii_case("class") || name.eq_ignore_ascii_case("style") => (),
            value => render_attribute(&mut self.other, name, value.as_deref()),
        }
        self
    }

    #[doc(hidden)]
    #[must_use]
    pub fn __sofi_other(&self) -> impl Render + '_ {
        render_fn(|output| render::raw(output, &self.other))
    }

    #[doc(hidden)]
    #[must_use]
    pub fn __sofi_raw_str(&self) -> &str {
        &self.other
    }

    #[doc(hidden)]
    #[must_use]
    pub fn __sofi_class(&self) -> Option<&str> {
        self.class.as_deref()
    }

    #[doc(hidden)]
    #[must_use]
    pub fn __sofi_style(&self) -> Option<&str> {
        self.style.as_deref()
    }

    fn write_to(&self, output: &mut Output) {
        render::raw(output, &self.other);
        write_optional(output, " class=\"", self.class.as_deref());
        write_optional(output, " style=\"", self.style.as_deref());
    }
}

fn write_optional(output: &mut Output, start: &str, value: Option<&str>) {
    if let Some(value) = value {
        render::raw(output, start);
        render::text(output, value);
        render::raw(output, "\"");
    }
}

fn join(field: &mut Option<String>, separator: &str, value: String) {
    if let Some(previous) = field {
        *previous += separator;
        *previous += &value;
    } else {
        *field = Some(value);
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

struct RenderFn<F>(F);

/// Streams raw markup into Maud's buffer from a closure without intermediate allocations.
/// The buffer is `&mut String` on Maud 0.27 and `&mut maud::Output` on 0.28.
///
/// # Examples
///
/// ```
/// use sofi::prelude::*;
///
/// # #[cfg(any(not(feature = "maud-0-28"), feature = "maud-0-27"))]
/// let item = render_fn(|buf| *buf += "<span>hi</span>");
/// # #[cfg(all(feature = "maud-0-28", not(feature = "maud-0-27")))]
/// let item = render_fn(|buf| buf.push_already_escaped("<span>hi</span>"));
/// assert_eq!(html! { div { (item) } }.into_string(), "<div><span>hi</span></div>");
/// ```
#[must_use]
pub fn render_fn<F: Fn(&mut Output)>(f: F) -> impl Render {
    RenderFn(f)
}

/// Embeds serialized JSON in a non-executable script element, with an optional HTML id.
///
/// Pass valid JSON. Every `<` becomes a JSON Unicode escape so neither an HTML comment
/// nor a closing script tag can change how the browser parses the data.
///
/// # Examples
///
/// ```
/// use sofi::prelude::*;
/// let data = json_script(Some("settings"), r#"{"note":"</script>"}"#);
/// let _: Markup = html! { (data) };
/// ```
#[must_use]
pub fn json_script(id: Option<&str>, json: &str) -> impl Render {
    render_fn(move |output| {
        render::raw(output, r#"<script type="application/json""#);
        write_optional(output, " id=\"", id);
        render::raw(output, ">");
        write_json(output, json);
        render::raw(output, "</script>");
    })
}

fn write_json(output: &mut Output, mut json: &str) {
    while let Some((prefix, suffix)) = json.split_once('<') {
        render::raw(output, prefix);
        render::raw(output, "\\u003c");
        json = suffix;
    }
    render::raw(output, json);
}

fn render_attribute(buffer: &mut String, name: &str, value: Option<&str>) {
    if !is_attribute_name(name) {
        return;
    }
    *buffer += " ";
    *buffer += name;
    if let Some(value) = value {
        *buffer += "=\"";
        render::escape(buffer, value);
        *buffer += "\"";
    }
}

#[cfg(test)]
mod tests {
    use crate::components::{Attrs, Render, Slot, render::trusted, render_fn};

    fn rendered(value: impl Render) -> String {
        #[cfg(any(not(feature = "maud-0-28"), feature = "maud-0-27"))]
        let markup = value.render();
        #[cfg(all(feature = "maud-0-28", not(feature = "maud-0-27")))]
        let markup = value.to_html();
        markup.into_string()
    }

    #[test]
    fn attribute_escaping_matches_maud_across_unicode_boundaries() {
        let text = "<λ&\"'🦀>x&";
        let mut buffer = String::from("prefix");
        crate::components::render::escape(&mut buffer, text);
        assert_eq!(buffer, format!("prefix{}", rendered(text)));
    }

    #[test]
    fn bare_class_and_style_do_not_add_flags_or_replace_values() {
        let attrs = Attrs::new()
            .with("hidden", None)
            .with("class", Some("primary".into()))
            .with("style", Some("color:red".into()));

        assert_eq!(attrs.clone().with("CLASS", None).with("Style", None), attrs);
    }

    #[test]
    fn slot_escapes_all_text_inputs_once() {
        use std::borrow::Cow;

        let text = r#"&amp; < " >"#;
        let slots = [
            Slot::from(text),
            Slot::from(text.to_owned()),
            Slot::from(Cow::Borrowed(text)),
            Slot::from(Cow::<str>::Owned(text.to_owned())),
        ];
        assert_eq!(slots.map(rendered), ["&amp;amp; &lt; &quot; &gt;"; 4]);
    }

    #[test]
    fn slot_preserves_borrowed_and_owned_maud_output() {
        let expected = "A &amp; B";
        let markup = trusted(expected.to_owned());
        assert_eq!(rendered(Slot::from(&markup)), expected);
        assert_eq!(rendered(Slot::from(markup)), expected);
    }

    #[test]
    fn render_fn_streams_directly_into_buffer() {
        #[cfg(any(not(feature = "maud-0-28"), feature = "maud-0-27"))]
        let item = render_fn(|buf| *buf += "<p>hello</p>");
        #[cfg(all(feature = "maud-0-28", not(feature = "maud-0-27")))]
        let item = render_fn(|buf| buf.push_already_escaped("<p>hello</p>"));
        assert_eq!(rendered(item), "<p>hello</p>");
    }
}

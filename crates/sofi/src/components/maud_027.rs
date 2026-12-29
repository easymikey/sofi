//! Maud 0.27 writes directly to a `String`.
use std::borrow::Cow;

#[cfg(test)]
pub(crate) use maud::PreEscaped as trusted;
pub use maud::{DOCTYPE, Markup, PreEscaped, Render, Render as ToHtml, display};

use crate::components::{Attrs, IntoMarkup, RenderFn, Slot};

/// Names the eager Maud 0.27 result using the same spelling as 0.28.
///
/// # Examples
///
/// ```
/// let page: sofi::Html = sofi::html! { main {} };
/// ```
pub type Html = Markup;

/// Names the buffer passed to [`crate::components::render_fn`] on Maud 0.27.
///
/// # Examples
///
/// ```
/// use sofi::prelude::*;
/// let value = render_fn(|output: &mut Output| "a & b".render_to(output));
/// ```
pub type Output = String;

pub(crate) fn escape(buffer: &mut String, text: &str) {
    text.render_to(buffer);
}

pub(crate) use escape as text;

pub(crate) fn raw(buffer: &mut Output, html: &str) {
    *buffer += html;
}

pub(crate) fn markup_text(markup: &Markup) -> Cow<'_, str> {
    Cow::Borrowed(&markup.0)
}

impl<T: Render + ?Sized> IntoMarkup for &T {
    fn __sofi_into_markup(self) -> Markup {
        self.render()
    }
}

impl Render for Attrs {
    fn render_to(&self, buffer: &mut String) {
        self.write_to(buffer);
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

impl<F: Fn(&mut String)> Render for RenderFn<F> {
    fn render_to(&self, buffer: &mut String) {
        (self.0)(buffer);
    }
}

#[cfg(any(feature = "htmx", feature = "maud-0-28"))]
impl Render for crate::HxTriggers {
    fn render_to(&self, buffer: &mut String) {
        self.as_str().render_to(buffer);
    }
}

#[doc(hidden)]
#[macro_export]
macro_rules! __sofi_pre_escaped {
    ($vis:vis) => {
        #[allow(unused_imports, reason = "crate-local bindings may use only some helpers")]
        $vis use $crate::prelude::PreEscaped;
    };
}

//! Maud 0.28 escapes writes to `Output` unless explicitly marked as trusted.
use std::borrow::Cow;

pub use maud_028::{DOCTYPE, Html, Html as Markup, Output, ToHtml, ToHtml as Render, display};

use crate::components::{Attrs, IntoMarkup, RenderFn, Slot};

#[cfg(test)]
pub(crate) fn trusted(html: String) -> Html {
    Html::from_already_escaped(html)
}

pub(crate) fn escape(buffer: &mut String, text: &str) {
    let mut start = 0;
    for (index, byte) in text.bytes().enumerate() {
        let entity = match byte {
            b'&' => "&amp;",
            b'"' => "&quot;",
            b'<' => "&lt;",
            b'>' => "&gt;",
            _ => continue,
        };
        // Only ASCII delimiters split the input, so both ends are UTF-8 boundaries.
        *buffer += text.get(start..index).unwrap_or_default();
        *buffer += entity;
        start = index.saturating_add(1);
    }
    *buffer += text.get(start..).unwrap_or_default();
}

pub(crate) fn text(output: &mut Output, value: &str) {
    output.push(value);
}

pub(crate) fn raw(output: &mut Output, html: &str) {
    output.push_already_escaped(html);
}

pub(crate) fn markup_text(markup: &Html) -> Cow<'_, str> {
    Cow::Owned(markup.clone().into_string())
}

impl<T: ToHtml + ?Sized> IntoMarkup for &T {
    fn __sofi_into_markup(self) -> Html {
        self.to_html()
    }
}

impl ToHtml for Attrs {
    fn append_html_to(&self, output: &mut Output) {
        self.write_to(output);
    }
}

impl ToHtml for Slot<'_> {
    fn append_html_to(&self, output: &mut Output) {
        match self {
            Self::Text(text) => output.push(text.as_ref()),
            Self::Markup(markup) => output.push(markup.as_ref()),
        }
    }
}

impl<F: Fn(&mut Output)> ToHtml for RenderFn<F> {
    fn append_html_to(&self, output: &mut Output) {
        (self.0)(output);
    }
}

impl ToHtml for crate::HxTriggers {
    fn append_html_to(&self, output: &mut Output) {
        output.push(self.as_str());
    }
}

#[doc(hidden)]
#[macro_export]
macro_rules! __sofi_pre_escaped {
    ($vis:vis) => {};
}

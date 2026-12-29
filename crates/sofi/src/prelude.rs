//! Re-exports [`crate::html!`], [`crate::html_lazy!`] and the local component API.
//!
//! For a generated kit, use `use slay::*;` at the crate root after [`crate::slay!`] instead.
//! Both Maud versions support `Html` (`Markup`), `ToHtml` (`Render`) and `display`.
//! On 0.27, `ToHtml` uses `render_to` with a `String`; on 0.28 it uses `append_html_to`
//! with Maud's `Output`. Splicing a value into a template works on either version.
//!
//! ```
//! use sofi::prelude::*;
//! #[component]
//! pub fn app_badge(label: &str) -> impl ToHtml + '_ { html_lazy! { span { (label) } } }
//! let out: Html = html! { (DOCTYPE) app-badge label="New"; };
//! ```

#[cfg(any(not(feature = "maud-0-28"), feature = "maud-0-27"))]
pub use crate::components::render::PreEscaped;

pub use crate::{
    Html, Markup, Output, Props, Render, ToHtml, component,
    components::{Attrs, Slot, json_script, render::DOCTYPE, render_fn},
    display, html, html_lazy,
};
#[cfg(any(feature = "htmx", feature = "maud-0-28"))]
pub use crate::{HxSwap, htmx::HxTriggers, hx_swap};

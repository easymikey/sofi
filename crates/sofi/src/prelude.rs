//! Re-exports [`crate::html!`] and component traits for native HTML and local `kit-*` components.
//!
//! For a generated kit, import `crate::ui::prelude::*` after [`crate::ui!`] instead.
//!
//! ```
//! use sofi::prelude::*;
//! # mod kit {
//! #     use sofi::prelude::*;
//! #     #[component]
//! #     pub fn badge(label: &str) -> Markup { html! { span { (label) } } }
//! # }
//! let out: Markup = html! { (DOCTYPE) (PreEscaped("<!-- ok -->")) kit-badge label="New"; };
//! assert_eq!(out.into_string(), "<!DOCTYPE html><!-- ok --><span>New</span>");
//! ```

pub use ::maud::{DOCTYPE, PreEscaped, Render};

#[cfg(feature = "htmx")]
pub use crate::{HxSwap, htmx::HxTriggers, hx_swap};
pub use crate::{
    Markup, Props, component,
    components::{Attrs, Slot, render_fn},
    html,
};

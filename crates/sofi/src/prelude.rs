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
//! let out: Markup = html! { kit-badge label="New"; };
//! assert_eq!(out.into_string(), "<span>New</span>");
//! ```

pub use ::maud::Render;

#[cfg(feature = "htmx")]
pub use crate::{HxSwap, htmx::HxTriggers, hx_swap};
pub use crate::{Markup, Props, component, components::Attrs, html};

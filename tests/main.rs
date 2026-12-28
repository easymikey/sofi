//! Integration test suite.

mod architecture;
mod backend_layouts;
mod boundary;
mod build_script;
mod cem_definitions;
mod css;
mod deprecated;
mod diagnostics;
mod diff;
#[cfg(feature = "dioxus")]
mod dioxus_backend;
mod docs;
mod dos;
mod dotdot;
mod escaping;
mod events;
mod events_detail;
mod exports;
mod generate;
mod json;
#[cfg(feature = "leptos")]
mod leptos_backend;
mod lint;
#[cfg(feature = "maud")]
mod maud_backend;
#[cfg(feature = "maud")]
mod maud_split;
mod module_names;
mod named;
mod names;
mod properties;
mod real;
mod rename;
mod scripts;
mod setters;
mod split;
mod support;
mod texts;
mod ui_kit;

#![expect(
    missing_docs,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "integration tests: no public items to document, and tests inspect disk/clocks"
)]

mod architecture;
#[cfg(feature = "askama")]
mod askama_backend;
mod backend_layouts;
mod bare;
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
#[cfg(all(feature = "maud", feature = "leptos"))]
mod facade;
mod generate;
mod json;
#[cfg(feature = "leptos")]
mod leptos_backend;
mod lint;
#[cfg(feature = "maud")]
mod maud_backend;
#[cfg(feature = "maud")]
mod maud_deprecated;
#[cfg(feature = "maud")]
mod maud_rename;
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

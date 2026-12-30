//! Typed Web Components and local Maud components for Rust applications.
//!
#![cfg_attr(
    any(feature = "maud-macro", feature = "maud-0-28"),
    doc = "Import [`prelude`] for native HTML and local components. For Web Components,
bind `OUT_DIR/ui.rs` with [`slay!`] and import `slay::*` at the crate root."
)]
//!
//! Maud 0.27 is the default and takes precedence when both version features are enabled.
//! For Maud 0.28, use `default-features = false, features = ["maud-0-28"]` alongside
//! `maud = "0.28.0"`. This includes HTMX checks. Use the same selection plus `maud`
//! on the in-process build dependency. Standalone `sofi build` detects projects
//! that use only Maud 0.28 from their Cargo metadata.
//!
//! ```no_run
//! # #[cfg(feature = "codegen")]
//! fn main() -> Result<(), sofi::Errors> {
//!     sofi::maud::build("../ui-kit/custom-elements.json")
//! }
//! # #[cfg(not(feature = "codegen"))]
//! # fn main() {}
//! ```
#![cfg_attr(
    feature = "codegen",
    doc = r#"
Use [`Elements`] and [`Codegen`] in `build.rs` to filter tags or choose files under `OUT_DIR`.
Every module includes Maud builders and a schema for typed templates. For in-memory generation,
use [`Codegen::output`].

```no_run
# fn main() -> Result<(), Box<dyn std::error::Error>> {
use sofi::{Codegen, Elements};
Codegen::file("elements.rs", Elements::new("custom-elements.json").only(["sl-*".parse()?])).run()?;
# Ok(())
# }
```
"#
)]
#![cfg_attr(docsrs, feature(doc_cfg))]
#![cfg_attr(not(test), deny(clippy::disallowed_macros))]

// The generated Props path is also valid inside this library and in doctests.
#[cfg(any(feature = "maud-macro", feature = "maud-0-28"))]
extern crate self as sofi;

/// The version of the `sofi` library linked into the caller, independent of `sofi-cli`.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[cfg_attr(not(feature = "build"), path = "cli_build.rs")]
pub mod build;
mod build_host;
#[cfg(any(feature = "maud-macro", feature = "maud-0-28"))]
#[doc(hidden)]
pub mod completions;
#[cfg(any(feature = "maud-macro", feature = "maud-0-28"))]
pub mod components;
#[cfg(any(feature = "maud-macro", feature = "maud-0-28"))]
pub mod prelude;
#[cfg(any(feature = "maud-macro", feature = "maud-0-28"))]
pub use components::{
    json_script,
    render::{Html, Markup, Output, Render, ToHtml, display},
};
/// Comparing two generated custom-element modules.
#[cfg(feature = "build")]
#[doc(hidden)]
pub mod diff {
    pub use sofi_types::diff::{Change, Magnitude};

    pub use crate::plan::diff::diff;
}
#[cfg(feature = "codegen")]
mod error;
#[cfg(feature = "codegen")]
mod files;
#[cfg(feature = "codegen")]
mod glob;
#[cfg(feature = "codegen")]
mod manifest;
#[cfg(feature = "codegen")]
pub mod maud;
#[cfg(feature = "codegen")]
mod model;
#[cfg(feature = "codegen")]
mod numbers;
#[cfg(feature = "codegen")]
mod packages;
#[cfg(feature = "codegen")]
mod plan;
#[cfg(test)]
#[cfg(feature = "build")]
mod test_support;
#[cfg(feature = "build")]
pub mod used;

/// Shared filesystem policies for the companion CLI.
#[cfg(feature = "codegen")]
#[doc(hidden)]
pub mod cli_files {
    #[cfg(feature = "build")]
    pub use crate::build_host::is_offline_env;
    pub use crate::files::{
        bounded::read_text_bytes, output::unchanged, stage::OutputSnapshot,
        watch::absent_watch_path, write::link_under,
    };
}
#[cfg(feature = "build")]
pub use packages::{Cache, PackageDir};
#[cfg(feature = "codegen")]
pub use plan::elements::Elements;
#[cfg(feature = "codegen")]
pub use plan::placement::Codegen;
#[cfg(feature = "codegen")]
pub use sofi_types::{
    codegen::{
        CodegenOutput, Diagnostic, Error, Errors, GlobProblem, Input, Member, PlacementProblem,
        TagGlob,
    },
    element::{InvalidTagName, TagName},
    exports::{InvalidPackagePath, PackagePath},
    integrity::{Algorithm, Integrity},
    package_name::{PackageId, PackageName},
    pin::{Pin, PinDiff, Pins},
    range::{ParseError, Version},
};

#[cfg(feature = "codegen")]
type Seen<T> = std::collections::BTreeSet<T>;

#[cfg(feature = "codegen")]
fn record<T: Ord>(seen: &mut Seen<T>, key: T) -> bool {
    seen.replace(key).is_none()
}

/// The Rust module generated from one manifest, with its inputs and diagnostics.
///
/// # Examples
///
/// ```no_run
/// # fn main() -> Result<(), sofi::Errors> {
/// let module = sofi::maud::Elements::new("custom-elements.json").generate()?;
/// let source = module.to_string();
/// # let _ = source;
/// # Ok(())
/// # }
/// ```
#[cfg(feature = "codegen")]
#[derive(Debug)]
pub struct GeneratedModule {
    /// What went wrong without stopping generation.
    pub diagnostics: Vec<Diagnostic>,
    /// Files read while resolving the manifest and its declarations.
    pub inputs: std::collections::BTreeSet<Input>,
    source: String,
    #[cfg(feature = "build")]
    elements: Vec<sofi_codegen::ir::Element>,
}

#[cfg(feature = "codegen")]
impl GeneratedModule {
    /// The elements the module emits, under their renamed tags.
    #[cfg(feature = "build")]
    pub(crate) fn elements(&self) -> &[sofi_codegen::ir::Element] {
        &self.elements
    }

    /// Returns diagnostics that did not stop generation.
    ///
    /// # Examples
    ///
    /// ```
    /// # fn show(module: &sofi::GeneratedModule) {
    /// for diagnostic in module.diagnostics() {
    ///     eprintln!("{diagnostic}");
    /// }
    /// # }
    /// ```
    pub fn diagnostics(&self) -> impl Iterator<Item = &Diagnostic> {
        self.diagnostics.iter()
    }
}

#[cfg(feature = "codegen")]
impl std::fmt::Display for GeneratedModule {
    /// The one-file Rust module.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.source)
    }
}

/// Derives a compile-time checked prop builder for a `#[component]` struct.
///
/// Supports the same field conventions as [`component`]: `Option<T>` (`prop=(val)` or
/// `prop=[opt]`), `bool` (`prop` or `prop?[cond]`), `class: Option<&'a str>` or `Option<String>`,
/// `children: Html` (or `Markup`), `attrs: sofi::components::Attrs`, `#[prop(default)]`,
/// `#[prop(default = expr)]`, and `#[prop(into)]`.
/// Setters for `String`, `Cow<'a, str>` and [`components::Slot`] accept `Into`
/// automatically, including optional values. Use `#[prop(into)]` for custom types.
///
/// # Examples
///
/// ```
/// use sofi::prelude::*;
///
/// #[derive(Props)]
/// pub struct LinkButtonProps<'a> {
///     href: &'a str,
///     label: Option<&'a str>,
///     external: bool,
/// }
///
/// #[component]
/// pub fn link_button(LinkButtonProps { href, label, external }: LinkButtonProps<'_>) -> Markup {
///     html! {
///         a href=(href) target=[external.then_some("_blank")] {
///             @if let Some(label) = label { (label) }
///         }
///     }
/// }
///
/// let markup = html! { link-button href="/docs" label="Docs" external; };
/// assert_eq!(markup.into_string(), r#"<a href="/docs" target="_blank">Docs</a>"#);
/// ```
#[cfg(any(feature = "maud-macro", feature = "maud-0-28"))]
pub use sofi_macros::Props;
#[cfg(any(feature = "htmx", feature = "maud-0-28"))]
#[doc(hidden)]
pub use sofi_macros::checked_swap as __checked_swap;
/// Turns a function into a local component for [`html!`].
///
/// Generates a builder with one setter per argument and a Maud rendering implementation.
/// On both Maud versions, return [`Html`] (also called [`Markup`]) for eager
/// output or `impl ToHtml` (`impl Render`) for a fragment that streams into
/// the surrounding template. [`html_lazy!`] supports both positional and grouped props.
/// A `children: Html` prop takes ownership of its contents. Pass an owned `Html`
/// or [`components::Slot`] as `children=(body)` to reuse its markup buffer.
/// A single `*Props` parameter (by value or shared reference) or a pattern such as
/// `MyProps { title, .. }: MyProps<'_>` selects a [`Props`] builder automatically.
/// Add `#[props]` on the parameter when the props struct name does not end in `Props`.
/// A prop is required unless it is `Option<T>`, `bool`, `children` or has `#[prop(default)]`.
/// Missing required props prevent rendering at compile time.
///
/// # Examples
///
/// ```
/// use sofi::prelude::*;
///
/// #[component]
/// pub fn app_notice(icon: &str, children: Markup) -> Markup {
///     html! { aside { (icon) (children) } }
/// }
///
/// let output: Markup = html! { app-notice icon="lock" { "Private" } };
/// assert_eq!(output.into_string(), "<aside>lockPrivate</aside>");
/// ```
///
/// A lazy component can borrow data from the caller:
///
/// ```
/// use sofi::prelude::*;
///
/// #[derive(Props)]
/// pub struct CardProps<'a> {
///     title: &'a str,
///     count: usize,
/// }
///
/// #[component]
/// pub fn app_card(props: CardProps<'_>) -> impl ToHtml + '_ {
///     html_lazy! { div { h2 { (props.title) } span { (display(props.count)) } } }
/// }
///
/// let page: Html = html! { app-card title="Tasks" count=(3); };
/// ```
#[cfg(any(feature = "maud-macro", feature = "maud-0-28"))]
pub use sofi_macros::component;
#[cfg(any(feature = "maud-macro", feature = "maud-0-28"))]
#[doc(hidden)]
pub use sofi_macros::{export_ui_html, lower_maud};
#[cfg(any(feature = "htmx", feature = "maud-0-28"))]
#[doc(hidden)]
pub use sofi_types::htmx::SwapLiteral as __SwapLiteral;
#[cfg(any(feature = "htmx", feature = "maud-0-28"))]
pub use sofi_types::htmx::{HxSwap, InvalidHxSwap};

/// Checks runtime htmx attribute values without rendering them.
#[cfg(any(feature = "htmx", feature = "maud-0-28"))]
pub mod htmx {
    pub use crate::HxTriggers;
    pub use sofi_types::htmx::values::{Attribute, InvalidValue};
}

#[cfg(any(feature = "htmx", feature = "maud-0-28"))]
/// Holds one validated `hx-trigger` value for multiple events.
///
/// # Examples
///
/// ```
/// # fn main() -> Result<(), sofi::htmx::InvalidValue> {
/// let triggers: sofi::htmx::HxTriggers = "click once, every 5s".parse()?;
/// let _ = sofi::html! { htmx; button hx-trigger=(triggers) {} };
/// # Ok(())
/// # }
/// ```
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HxTriggers(String);

#[cfg(any(feature = "htmx", feature = "maud-0-28"))]
impl HxTriggers {
    /// Returns the validated `hx-trigger` attribute value.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Combines generated event enum values or event names and their modifiers in order.
    /// Pass the result to `hx-trigger=(triggers)` or `.attr("hx-trigger", triggers)`.
    /// Like literal checks, this does not interpret JavaScript or CSS.
    ///
    /// # Errors
    ///
    /// Returns [`htmx::InvalidValue`] for an empty list, missing event or invalid trigger syntax.
    ///
    /// # Examples
    ///
    /// ```
    /// # fn main() -> Result<(), sofi::htmx::InvalidValue> {
    /// let triggers = sofi::htmx::HxTriggers::from_events([
    ///     ("input", "changed delay:150ms"), ("submit", ""),
    /// ])?;
    /// assert_eq!(triggers.to_string(), "input changed delay:150ms, submit");
    /// # Ok(())
    /// # }
    /// ```
    pub fn from_events<'a, E: core::fmt::Display>(
        events: impl IntoIterator<Item = (E, &'a str)>,
    ) -> Result<Self, htmx::InvalidValue> {
        trigger_list(events)
    }
}

#[cfg(any(feature = "htmx", feature = "maud-0-28"))]
fn trigger_list<'a, E: core::fmt::Display>(
    events: impl IntoIterator<Item = (E, &'a str)>,
) -> Result<HxTriggers, htmx::InvalidValue> {
    let list = events
        .into_iter()
        .map(|(event, modifiers)| trigger_spec(event.to_string().trim(), modifiers.trim()))
        .collect::<Result<Vec<_>, _>>()?
        .join(", ");
    htmx::Attribute::Trigger.validate(&list)?;
    Ok(HxTriggers(list))
}

#[cfg(any(feature = "htmx", feature = "maud-0-28"))]
fn trigger_spec(name: &str, modifiers: &str) -> Result<String, htmx::InvalidValue> {
    if name.is_empty() || name.contains(',') || name.contains(char::is_whitespace) {
        return Err(htmx::InvalidValue::Trigger("expected a single event name"));
    }
    let separator = if modifiers.is_empty() { "" } else { " " };
    let spec = format!("{name}{separator}{modifiers}");
    htmx::Attribute::Trigger.validate(&spec)?;
    Ok(spec)
}

#[cfg(any(feature = "htmx", feature = "maud-0-28"))]
impl AsRef<str> for HxTriggers {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

#[cfg(any(feature = "htmx", feature = "maud-0-28"))]
impl core::borrow::Borrow<str> for HxTriggers {
    fn borrow(&self) -> &str {
        self.as_str()
    }
}

#[cfg(any(feature = "htmx", feature = "maud-0-28"))]
impl TryFrom<&str> for HxTriggers {
    type Error = htmx::InvalidValue;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        value.parse()
    }
}

#[cfg(any(feature = "htmx", feature = "maud-0-28"))]
impl TryFrom<String> for HxTriggers {
    type Error = htmx::InvalidValue;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        htmx::Attribute::Trigger.validate(&value)?;
        Ok(Self(value))
    }
}

#[cfg(any(feature = "htmx", feature = "maud-0-28"))]
impl core::str::FromStr for HxTriggers {
    type Err = htmx::InvalidValue;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        htmx::Attribute::Trigger.validate(value)?;
        Ok(Self(value.to_owned()))
    }
}

#[cfg(any(feature = "htmx", feature = "maud-0-28"))]
impl core::fmt::Display for HxTriggers {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(&self.0)
    }
}

/// Creates an [`HxSwap`] from a string literal, rejecting invalid values at compile time.
///
/// The result borrows the literal without allocating. For runtime values, use [`HxSwap::try_from`].
///
/// # Examples
///
/// ```
/// const TEXT: sofi::HxSwap = sofi::hx_swap!("textContent show:none");
/// assert_eq!(TEXT.to_string(), "textContent show:none");
/// ```
///
/// ```compile_fail
/// let bad: sofi::HxSwap = sofi::hx_swap!("innerHtml");
/// ```
#[cfg(any(feature = "htmx", feature = "maud-0-28"))]
#[macro_export]
macro_rules! hx_swap {
    ($value:literal $(,)?) => {{
        struct Literal;
        impl $crate::__SwapLiteral for Literal {
            const VALUE: &'static ::core::primitive::str = $crate::__checked_swap!($value);
        }
        <Literal as $crate::__SwapLiteral>::SWAP
    }};
}

/// Renders a typed Maud template against a generated kit (`crate::kit; markup`).
/// Use `htmx; crate::kit; markup` with the `htmx` feature for additional
/// `hx-*` and configured `data-*` checks. Schema setters apply in all modes.
///
/// Web Component bodies, including named slots, write directly into the current
/// template. A `?` inside an eager body returns from the enclosing Rust function.
#[cfg(any(feature = "maud-macro", feature = "maud-0-28"))]
#[macro_export]
macro_rules! maud_html {
    (htmx; $($kit:ident)::+; $($markup:tt)*) => {
        $crate::__sofi_htmx!(template $($kit)::+; $($markup)*)
    };
    ($($kit:ident)::+; $($markup:tt)*) => {
        $($kit)::+::__sofi_schema!($crate, $($kit)::+; $($markup)*)
    };
}

/// Renders native elements and local components without a generated kit.
///
/// A hyphenated tag such as `app-search-bar` resolves 1-to-1 to `app_search_bar()` in the caller.
/// Prefix the markup with `htmx;` for strict checks with the `htmx` feature.
/// For Web Components, bind a kit with [`slay!`] or [`bind_maud!`] and import `html`
/// from the bound module. The qualified `sofi::html!` never uses a kit.
///
/// # Examples
///
/// ```
/// use sofi::prelude::*;
/// let _: Markup = html! { main { "Hello" } };
/// ```
///
/// Strict mode requires `htmx` or `maud-0-28`:
#[cfg_attr(any(feature = "htmx", feature = "maud-0-28"), doc = "```")]
#[cfg_attr(not(any(feature = "htmx", feature = "maud-0-28")), doc = "```compile_fail")]
/// let _: sofi::Markup = sofi::html! { htmx; button hx-swap="delete" {} };
/// ```
#[cfg(any(feature = "maud-macro", feature = "maud-0-28"))]
#[macro_export]
macro_rules! html {
    (htmx; $($markup:tt)*) => { $crate::maud_html!(htmx; $crate::components; $($markup)*) };
    ($($markup:tt)*) => { $crate::maud_html!($crate::components; $($markup)*) };
}

/// Defers rendering until Maud writes the fragment into the caller's buffer.
///
/// The fragment owns its captures and can render repeatedly. Borrow non-copy
/// values when passing them to setters inside it. Use `slay::html_lazy!` for the
/// same schema and HTMX checks as `slay::html!`.
///
/// # Examples
///
/// ```
/// use sofi::prelude::*;
/// #[component]
/// pub fn app_css(url: &'static str) -> impl ToHtml {
///     html_lazy! { link rel="stylesheet" href=(url); }
/// }
/// let head = html_lazy! { app-css url="/app.css"; };
/// let first: Html = html! { (head) };
/// let second: Html = html! { (head) };
/// assert_eq!(first.into_string(), second.into_string());
/// ```
#[cfg(any(feature = "maud-macro", feature = "maud-0-28"))]
#[macro_export]
macro_rules! html_lazy {
    (htmx; $($markup:tt)*) => { $crate::html!(htmx; @__sofi_lazy $($markup)*) };
    ($($markup:tt)*) => { $crate::html!(@__sofi_lazy $($markup)*) };
}

/// Installs crate-visible `html!`, `html_lazy!` and component helpers in the calling module.
///
/// Pass the crate-qualified path to a generated kit. Append `, htmx` with the `htmx`
/// or `maud-0-28` feature for strict attribute checks.
///
/// Import builders from the module that defines the kit. Generated names take precedence:
/// if the kit defines `Slot`, for example, use `sofi::prelude::Slot` for the runtime type.
///
/// # Examples
///
/// Given a generated `elements.rs` in `OUT_DIR`:
///
/// ```text
/// mod kit {
///     include!(concat!(env!("OUT_DIR"), "/elements.rs"));
///     sofi::bind_maud!(crate::kit);
/// }
/// use kit::{Html, html};
///
/// fn page() -> Html { html! { main { "Hello" } } }
/// ```
#[cfg(any(feature = "maud-macro", feature = "maud-0-28"))]
#[macro_export]
macro_rules! bind_maud {
    (self $(:: $tail:ident)* $(, $($rest:tt)*)?) => { ::core::compile_error!("bind_maud! cannot bind a self-relative path; use the kit's crate-qualified path, e.g. crate::slay"); };
    (super $(:: $tail:ident)* $(, $($rest:tt)*)?) => { ::core::compile_error!("bind_maud! cannot bind a super-relative path; use the kit's crate-qualified path, e.g. crate::slay"); };
    // Resolve the root here, before `html!` can be used from a different module.
    (crate $(, $($rest:tt)*)?) => {
        $crate::bind_maud!(@opts bind_maud [crate] $($($rest)*)?);
    };
    ($kit:ident $(, $($rest:tt)*)?) => {
        $crate::bind_maud!(@opts bind_maud [crate $kit] $($($rest)*)?);
    };
    ($root:ident $(:: $tail:ident)+ $(, $($rest:tt)*)?) => {
        $crate::bind_maud!(@opts bind_maud [$root $($tail)+] $($($rest)*)?);
    };
    (@opts $binder:ident $kit:tt htmx $(,)?) => {
        $crate::$binder!(@emit $kit [htmx] $);
    };
    (@opts $binder:ident $kit:tt $(,)?) => {
        $crate::$binder!(@emit $kit [] $);
    };
    (@emit [$root:ident $($tail:ident)*] [$($mode:ident)?] $d:tt) => {
        macro_rules! __sofi_bound_html {
            ($d($d markup:tt)*) => {
                $crate::maud_html!($($mode;)? $root $(::$tail)*; $d($d markup)*)
            };
        }
        macro_rules! __sofi_bound_html_lazy {
            ($d($d markup:tt)*) => {
                $crate::maud_html!($($mode;)? $root $(::$tail)*; @__sofi_lazy $d($d markup)*)
            };
        }
        pub(crate) use __sofi_bound_html as html;
        pub(crate) use __sofi_bound_html_lazy as html_lazy;
        $crate::bind_maud!(@imports [$root $(::$tail)*] pub(crate) $(, $mode)?);
    };
    (@imports [$($kit:ident)::+] $vis:vis, htmx) => {
        $($kit)::+::__sofi_schema!(@htmx_imports $vis, $crate);
        $crate::bind_maud!(@imports [$($kit)::+] $vis);
    };
    (@imports [$($kit:ident)::+] $vis:vis) => {
        $($kit)::+::__sofi_schema!(@imports $vis, $crate);
    };
}

#[cfg(any(feature = "maud-macro", feature = "maud-0-28"))]
#[doc(hidden)]
#[macro_export]
macro_rules! __sofi_export_maud {
    ($root:ident $(:: $tail:ident)* $(, $($rest:tt)*)?) => {
        $crate::bind_maud!(@opts __sofi_export_maud [$root $($tail)*] $($($rest)*)?);
    };
    (@emit [$root:ident $($tail:ident)*] [$($mode:ident)?] $d:tt) => {
        $crate::export_ui_html!($crate; $root; [$($tail)::*]; [$($mode)?]);
        $crate::bind_maud!(@imports [$root $(::$tail)*] pub $(, $mode)?);
    };
}

#[cfg(any(feature = "htmx", feature = "maud-0-28"))]
#[doc(hidden)]
#[macro_export]
macro_rules! __sofi_slay_opts {
    ($binder:ident, $mod_name:ident $(, htmx)?) => {
        self::__sofi_bind_ui!($binder, $crate, $mod_name, htmx);
    };
}

#[cfg(all(feature = "maud-macro", not(any(feature = "htmx", feature = "maud-0-28"))))]
#[doc(hidden)]
#[macro_export]
macro_rules! __sofi_slay_opts {
    ($binder:ident, $mod_name:ident $(, $mode:ident)?) => {
        self::__sofi_bind_ui!($binder, $crate, $mod_name $(, $mode)?);
    };
}

/// Binds `OUT_DIR/ui.rs` as `mod slay` at the crate root.
///
/// Import `slay::*` for the checked `html!` and `html_lazy!` macros, component helpers
/// and generated builders. In submodules, import the items you need, for example
/// `use crate::slay::{Html, Props, component, html};`.
/// If a generated name shadows a helper, import that helper from [`prelude`] under an alias.
/// A Cargo bundle also provides `slay::head()`, `slay::styles()`, `slay::scripts()` and,
/// with Axum, `slay::router()`.
///
/// Strict HTMX checks are automatic with the `htmx` or `maud-0-28` feature. Use
/// `sofi::slay!(htmx);` or `sofi::slay!(pub htmx);` to require strict mode explicitly.
/// For multiple schemas or custom filenames, use [`include_ui!`].
///
/// # Examples
///
/// ```text
/// sofi::slay!();
/// use slay::*;
///
/// fn page() -> Html { html! { main { "Hello" } } }
/// ```
///
/// In a shared UI crate, use `sofi::slay!(pub);` so consumers can write
/// `use acme_ui::slay::*;`.
#[cfg(any(feature = "maud-macro", feature = "maud-0-28"))]
#[macro_export]
macro_rules! slay {
    (pub $(,)? $($mode:ident $(,)?)?) => {
        $crate::slay!(@bind pub __sofi_export_maud $(, $mode)?);
    };
    ($($mode:ident $(,)?)?) => {
        $crate::slay!(@bind bind_maud $(, $mode)?);
    };
    (@bind $vis:vis $binder:ident $(, $mode:ident)?) => {
        /// Generated UI schema, templates, component helpers and assets.
        $vis mod slay {
            ::core::include!(::core::concat!(::core::env!("OUT_DIR"), "/ui.rs"));
            $crate::__sofi_slay_opts!($binder, slay $(, $mode)?);
        }
    };
}

/// Includes a generated kit from `OUT_DIR` and binds its templates and helpers via [`bind_maud!`].
///
/// Defaults to `"/ui.rs"` when no path suffix is given; pass a second string literal
/// (such as `sofi::include_ui!(crate::slay, "/elements.rs")`) to include another file under `OUT_DIR`.
/// Append `htmx` for strict checks, e.g. `sofi::include_ui!(crate::slay, htmx)`
/// or `sofi::include_ui!(crate::slay, "/elements.rs", htmx)`.
#[cfg(any(feature = "maud-macro", feature = "maud-0-28"))]
#[macro_export]
macro_rules! include_ui {
    ($($kit:ident)::+, $file:literal, $($args:tt)*) => {
        ::core::include!(::core::concat!(::core::env!("OUT_DIR"), $file));
        $crate::bind_maud!($($kit)::+, $($args)*);
    };
    ($($kit:ident)::+, $file:literal) => {
        ::core::include!(::core::concat!(::core::env!("OUT_DIR"), $file));
        $crate::bind_maud!($($kit)::+);
    };
    ($($kit:ident)::+, $($args:tt)*) => {
        $crate::include_ui!($($kit)::+, "/ui.rs", $($args)*);
    };
    ($($kit:ident)::+) => {
        $crate::include_ui!($($kit)::+, "/ui.rs");
    };
}

// Select availability in Sofi, not in the downstream crate expanding the macro.
#[cfg(any(feature = "htmx", feature = "maud-0-28"))]
#[doc(hidden)]
#[macro_export]
macro_rules! __sofi_htmx {
    (template $($kit:ident)::+; $($markup:tt)*) => {{
        // Resolve the runtime type even when the application renames Sofi.
        type __SofiHxSwap = $crate::HxSwap;
        $($kit)::+::__sofi_schema!($crate, $($kit)::+; @__sofi_htmx $($markup)*)
    }};
    (imports $vis:vis) => {};
    (imports $vis:vis $($item:ident),+ $(,)?) => {
        #[allow(unused_imports, reason = "crate-local bindings may use only some helpers")]
        $vis use $crate::prelude::{$($item),+};
    };
}

#[cfg(all(feature = "maud-macro", not(any(feature = "htmx", feature = "maud-0-28"))))]
#[doc(hidden)]
#[macro_export]
macro_rules! __sofi_htmx {
    ($($request:tt)*) => {
        ::core::compile_error! { "strict htmx checking requires the `htmx` feature on sofi" }
    };
}

/// Server-Sent Events helpers for streaming HTML fragments to HTMX clients.
#[cfg(any(feature = "maud-macro", feature = "maud-0-28"))]
pub mod sse;

#[cfg(test)]
#[cfg(any(feature = "htmx", feature = "maud-0-28"))]
mod tests {
    use crate::{HxTriggers, htmx};

    #[test]
    fn hx_triggers_conversions_and_trigger_list() {
        let from_str = HxTriggers::try_from("input changed delay:150ms, submit").unwrap();
        let from_string =
            HxTriggers::try_from("input changed delay:150ms, submit".to_owned()).unwrap();
        let from_events =
            HxTriggers::from_events([("input", "changed delay:150ms"), ("submit", "")]).unwrap();

        assert_eq!(from_string, from_str);
        assert_eq!(from_events, from_str);
        assert_eq!(from_str.to_string(), "input changed delay:150ms, submit");

        let empty_trigger = Err(htmx::InvalidValue::Trigger(
            "expected an event name or `every` followed by an interval",
        ));
        assert_eq!(HxTriggers::try_from(""), empty_trigger);
        assert_eq!(HxTriggers::try_from(String::new()), empty_trigger);
        assert_eq!(HxTriggers::from_events::<&str>([]), empty_trigger);
    }
}

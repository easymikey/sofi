//! Typed Web Components and local Maud components for Rust applications.
//!
//! Import [`prelude`] for native HTML and local components, or bind a generated
//! schema in `OUT_DIR/ui.rs` with [`ui!`] (add `htmx` for checked attributes).
//!
//! ```no_run
//! # #[cfg(feature = "maud")]
//! fn main() -> Result<(), sofi::Errors> {
//!     sofi::maud::build("../ui-kit/custom-elements.json")
//! }
//! # #[cfg(not(feature = "maud"))]
//! # fn main() {}
//! ```
#![cfg_attr(
    feature = "codegen",
    doc = r#"
Use [`Elements`] and [`Codegen`] in `build.rs` to filter tags or choose placements:

```no_run
# fn main() -> Result<(), Box<dyn std::error::Error>> {
use sofi::{Codegen, html};
Codegen::file("elements.rs", html::Elements::new("custom-elements.json").only(["sl-*".parse()?])).run()?;
# Ok(())
# }
```
"#
)]
#![cfg_attr(docsrs, feature(doc_cfg))]
#![cfg_attr(not(test), deny(clippy::disallowed_macros))]

// The generated Props path is also valid inside this library and in doctests.
#[cfg(feature = "maud-macro")]
extern crate self as sofi;

/// The version of the `sofi` library linked into the caller, independent of `sofi-cli`.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[cfg(feature = "build")]
pub mod build;
mod build_host;
pub mod cli_build;
#[cfg(feature = "maud-macro")]
#[doc(hidden)]
pub mod completions;
#[cfg(feature = "maud-macro")]
pub mod components;
#[cfg(feature = "maud-macro")]
pub mod prelude;
#[cfg(feature = "maud-macro")]
pub use ::maud::Markup;
#[cfg(feature = "tooling")]
pub mod custom_data;
/// Comparing two generated custom-element modules.
#[cfg(feature = "tooling")]
pub mod diff {
    pub use sofi_types::diff::{Change, Magnitude};

    pub use crate::plan::diff::diff;
}
#[cfg(feature = "dioxus")]
pub mod dioxus;
#[cfg(feature = "codegen")]
mod error;
#[cfg(feature = "codegen")]
mod files;
#[cfg(feature = "codegen")]
mod glob;
#[cfg(feature = "leptos")]
pub mod leptos;
#[cfg(feature = "tooling")]
pub mod lint;
#[cfg(feature = "codegen")]
mod manifest;
#[cfg(feature = "maud")]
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
#[cfg(feature = "packages")]
mod test_support;
#[cfg(feature = "tooling")]
pub mod used;

#[cfg(feature = "codegen")]
pub use files::write::link_under;

/// Shared filesystem policies for the companion CLI.
#[cfg(feature = "codegen")]
#[doc(hidden)]
pub mod cli_files {
    #[cfg(feature = "build")]
    pub use crate::build::project::preferred_config_path;
    #[cfg(feature = "build")]
    pub use crate::build_host::is_offline_env;
    pub use crate::files::{
        bounded::read_text_bytes, output::unchanged, stage::OutputSnapshot,
        write::read_output_entries,
    };
}
#[cfg(feature = "codegen")]
pub use files::watch::absent_watch_path;
#[cfg(feature = "packages")]
pub use packages::{Cache, PackageDir};
#[cfg(feature = "codegen")]
pub use plan::elements::{Elements, html};
#[cfg(feature = "codegen")]
pub use plan::placement::Codegen;
#[cfg(feature = "codegen")]
pub use plan::reconcile::{OutputFilePlan, reconcile};
#[cfg(feature = "codegen")]
pub use sofi_codegen::{Backend, Html};
#[cfg(feature = "codegen")]
pub use sofi_types::import_base::{ImportBase, ImportBaseProblem};
#[cfg(feature = "codegen")]
pub use sofi_types::{
    codegen::{
        CodegenOutput, Diagnostic, Error, Errors, GlobProblem, Input, Loader, Member,
        PlacementProblem, RenameProblem, RenameRule, RuleError, TagGlob, Unsupported,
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
/// let module = sofi::html::Elements::new("custom-elements.json").generate()?;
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
    /// The `.d.ts` files read to resolve named types, the lock and the
    /// cached package.json files of the import map.
    pub inputs: std::collections::BTreeSet<Input>,
    /// What a [`Codegen`] needs to place the module.
    parts: plan::placement::ModuleParts,
}

#[cfg(feature = "codegen")]
impl std::fmt::Display for GeneratedModule {
    /// The one-file Rust module.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.parts.module_source)
    }
}

/// Derives a compile-time checked prop builder for a `#[component(props)]` struct.
///
/// Supports the same field conventions as [`component`]: `Option<T>` (`prop=(val)` or
/// `prop=[opt]`), `bool` (`prop` or `prop?[cond]`), `class: Option<&'a str>` or `Option<String>`,
/// `children: Markup`, `attrs: sofi::components::Attrs`, `#[prop(default)]`,
/// `#[prop(default = expr)]`, and `#[prop(into)]`.
/// Setters for `String`, `Cow<'a, str>` and [`components::Slot`] accept `Into`
/// automatically, including optional values. Use `#[prop(into)]` for custom types.
///
/// # Examples
///
/// ```
/// use sofi::prelude::*;
///
/// #[derive(sofi::Props)]
/// struct LinkButtonProps<'a> {
///     href: &'a str,
///     label: Option<&'a str>,
///     external: bool,
/// }
///
/// #[sofi::component(props)]
/// fn link_button(props: LinkButtonProps<'_>) -> Markup {
///     html! {
///         a href=(props.href) target=[props.external.then_some("_blank")] {
///             @if let Some(label) = props.label { (label) }
///         }
///     }
/// }
///
/// let markup = LinkButton::new().href("/docs").label("Docs").external().render();
/// assert_eq!(markup.into_string(), r#"<a href="/docs" target="_blank">Docs</a>"#);
/// ```
#[cfg(feature = "maud-macro")]
pub use sofi_macros::Props;
#[cfg(feature = "htmx")]
#[doc(hidden)]
pub use sofi_macros::checked_swap as __checked_swap;
/// Turns a function into a local component for [`html!`].
///
/// Generates a builder with one setter per argument and a `maud::Render` implementation.
/// A single by-value `props: NameProps` or `props: NameProps<'_>` parameter
/// selects a [`Props`] builder. Use `#[component(props)]` or `#[props]` for other names.
/// A prop is required unless it is `Option<T>`, `bool`, `children` or has `#[prop(default)]`.
/// Missing required props prevent rendering at compile time.
///
/// # Examples
///
/// ```
/// use sofi::prelude::*;
///
/// #[sofi::component]
/// fn notice(icon: &str, children: Markup) -> Markup {
///     html! { aside { (icon) (children) } }
/// }
///
/// let notice = Notice::new().icon("lock").children(html! { "Private" });
/// let output: Markup = notice.render();
/// assert_eq!(output.into_string(), "<aside>lockPrivate</aside>");
/// ```
#[cfg(feature = "maud-macro")]
pub use sofi_macros::component;
#[cfg(feature = "maud-macro")]
#[doc(hidden)]
pub use sofi_macros::{checked_local_prefix as __checked_local_prefix, export_ui_html, lower_maud};
#[cfg(feature = "htmx")]
#[doc(hidden)]
pub use sofi_types::htmx::SwapLiteral as __SwapLiteral;
#[cfg(feature = "htmx")]
pub use sofi_types::htmx::{HxSwap, InvalidHxSwap};

/// Checks runtime htmx attribute values without rendering them.
#[cfg(feature = "htmx")]
pub mod htmx {
    pub use crate::HxTriggers;
    pub use sofi_types::htmx::values::{Attribute, InvalidValue};
}

#[cfg(feature = "htmx")]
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

#[cfg(feature = "htmx")]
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

#[cfg(feature = "htmx")]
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

#[cfg(feature = "htmx")]
fn trigger_spec(name: &str, modifiers: &str) -> Result<String, htmx::InvalidValue> {
    if name.is_empty() || name.contains(',') || name.contains(char::is_whitespace) {
        return Err(htmx::InvalidValue::Trigger("expected a single event name"));
    }
    let separator = if modifiers.is_empty() { "" } else { " " };
    let spec = format!("{name}{separator}{modifiers}");
    htmx::Attribute::Trigger.validate(&spec)?;
    Ok(spec)
}

#[cfg(feature = "htmx")]
impl AsRef<str> for HxTriggers {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

#[cfg(feature = "htmx")]
impl core::borrow::Borrow<str> for HxTriggers {
    fn borrow(&self) -> &str {
        self.as_str()
    }
}

#[cfg(feature = "htmx")]
impl TryFrom<&str> for HxTriggers {
    type Error = htmx::InvalidValue;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        value.parse()
    }
}

#[cfg(feature = "htmx")]
impl TryFrom<String> for HxTriggers {
    type Error = htmx::InvalidValue;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        htmx::Attribute::Trigger.validate(&value)?;
        Ok(Self(value))
    }
}

#[cfg(feature = "htmx")]
impl core::str::FromStr for HxTriggers {
    type Err = htmx::InvalidValue;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        htmx::Attribute::Trigger.validate(value)?;
        Ok(Self(value.to_owned()))
    }
}

#[cfg(feature = "htmx")]
impl core::fmt::Display for HxTriggers {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(&self.0)
    }
}

#[cfg(feature = "htmx")]
impl ::maud::Render for HxTriggers {
    fn render_to(&self, buffer: &mut String) {
        self.0.render_to(buffer);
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
#[cfg(feature = "htmx")]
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
/// `hx-*` and configured `data-*` checks, `local = "app";` to resolve `app-*`
/// tags in the current Rust scope, or `local = "app" => crate::components;` to
/// resolve them under an explicit module path. Schema setters apply in all modes.
#[cfg(feature = "maud-macro")]
#[macro_export]
macro_rules! maud_html {
    (htmx; local = $prefix:literal $(=> $path:path)?; $($kit:ident)::+; $($markup:tt)*) => {
        $crate::__sofi_htmx!(template $($kit)::+; @__sofi_local_prefix($prefix $(=> $path)?) $($markup)*)
    };
    (htmx; local = $prefix:ident $(=> $path:path)?; $($kit:ident)::+; $($markup:tt)*) => {
        $crate::__sofi_htmx!(template $($kit)::+; @__sofi_local_prefix($prefix $(=> $path)?) $($markup)*)
    };
    (local = $prefix:literal $(=> $path:path)?; htmx; $($kit:ident)::+; $($markup:tt)*) => {
        $crate::__sofi_htmx!(template $($kit)::+; @__sofi_local_prefix($prefix $(=> $path)?) $($markup)*)
    };
    (local = $prefix:ident $(=> $path:path)?; htmx; $($kit:ident)::+; $($markup:tt)*) => {
        $crate::__sofi_htmx!(template $($kit)::+; @__sofi_local_prefix($prefix $(=> $path)?) $($markup)*)
    };
    (local = $prefix:literal $(=> $path:path)?; $($kit:ident)::+; $($markup:tt)*) => {
        $($kit)::+::__sofi_schema!($crate, $($kit)::+; @__sofi_local_prefix($prefix $(=> $path)?) $($markup)*)
    };
    (local = $prefix:ident $(=> $path:path)?; $($kit:ident)::+; $($markup:tt)*) => {
        $($kit)::+::__sofi_schema!($crate, $($kit)::+; @__sofi_local_prefix($prefix $(=> $path)?) $($markup)*)
    };
    (htmx; $($kit:ident)::+; $($markup:tt)*) => {
        $crate::__sofi_htmx!(template $($kit)::+; $($markup)*)
    };
    ($($kit:ident)::+; $($markup:tt)*) => {
        $($kit)::+::__sofi_schema!($crate, $($kit)::+; $($markup)*)
    };
}

/// Renders native elements and local `kit-*` components without a generated kit.
///
/// A tag such as `kit-search-bar` resolves to `kit::SearchBar` in the caller.
/// Import another module as `kit` to use its components without a schema.
/// Prefix the markup with `htmx;` for strict checks with the `htmx` feature.
/// For Web Components, bind a kit with [`ui!`] or [`bind_maud!`] and replace the import
/// with `use crate::ui::prelude::*;`. The qualified `sofi::html!` never uses a kit.
///
/// # Examples
///
/// ```
/// use sofi::prelude::*;
/// let _: Markup = html! { main { "Hello" } };
/// ```
///
/// Strict mode requires the `htmx` feature:
#[cfg_attr(feature = "htmx", doc = "```")]
#[cfg_attr(not(feature = "htmx"), doc = "```compile_fail")]
/// let _: sofi::Markup = sofi::html! { htmx; button hx-swap="delete" {} };
/// ```
#[cfg(feature = "maud-macro")]
#[macro_export]
macro_rules! html {
    (htmx; $($markup:tt)*) => { $crate::local_html!(htmx; @__sofi_local $($markup)*) };
    ($($markup:tt)*) => { $crate::local_html!(@__sofi_local $($markup)*) };
}

// Older templates may resolve arbitrary module prefixes, not just `kit-*`.
#[cfg(feature = "maud-macro")]
#[doc(hidden)]
#[macro_export]
macro_rules! local_html {
    (htmx; $($markup:tt)*) => { $crate::maud_html!(htmx; $crate::components; $($markup)*) };
    ($($markup:tt)*) => { $crate::maud_html!($crate::components; $($markup)*) };
}

/// Installs a crate-visible `html!` wrapper and `prelude` inside a generated kit module.
///
/// Pass a crate-qualified path such as `sofi::bind_maud!(crate::ui)` (append `, htmx`
/// with the `htmx` feature for strict attribute checks, `, local = "app"` to resolve
/// `app-*` local components in the current Rust scope, or `, local = "app" => crate::components`
/// to resolve them under an explicit module path).
///
/// # Examples
///
/// ```no_run
/// # use sofi::prelude::*;
/// mod kit {
///     # pub use sofi::components::__sofi_schema;
///     sofi::bind_maud!(crate::kit);
/// }
/// # fn main() {}
/// ```
#[cfg(feature = "maud-macro")]
#[macro_export]
macro_rules! bind_maud {
    (self $(:: $tail:ident)* $(, $($rest:tt)*)?) => { ::core::compile_error!("bind_maud! cannot bind a self-relative path; use the kit's crate-qualified path, e.g. crate::ui"); };
    (super $(:: $tail:ident)* $(, $($rest:tt)*)?) => { ::core::compile_error!("bind_maud! cannot bind a super-relative path; use the kit's crate-qualified path, e.g. crate::ui"); };
    // Resolve the root here, before `html!` can be used from a different module.
    (crate, $($rest:tt)*) => { $crate::bind_maud!(@opts crate, [], [$($rest)*]); };
    (crate) => { $crate::bind_maud!(@opts crate, [], []); };
    ($kit:ident, $($rest:tt)*) => { $crate::bind_maud!(@opts crate, [$kit], [$($rest)*]); };
    ($kit:ident) => { $crate::bind_maud!(@opts crate, [$kit], []); };
    ($root:ident $(:: $tail:ident)+, $($rest:tt)*) => { $crate::bind_maud!(@opts $root, [$($tail)::+], [$($rest)*]); };
    ($root:ident $(:: $tail:ident)+) => { $crate::bind_maud!(@opts $root, [$($tail)::+], []); };
    (@opts $root:ident, [$($tail:ident)::*], []) => {
        $crate::bind_maud!(@wrapper $root, [$($tail)::*], [], [], $);
    };
    (@opts $root:ident, [$($tail:ident)::*], [htmx $(,)?]) => {
        $crate::bind_maud!(@wrapper $root, [$($tail)::*], [htmx], [], $);
    };
    (@opts $root:ident, [$($tail:ident)::*], [local = $prefix:literal $(=> $path:path)? $(,)?]) => {
        $crate::bind_maud!(@wrapper $root, [$($tail)::*], [], [$prefix $(=> $path)?], $);
    };
    (@opts $root:ident, [$($tail:ident)::*], [local = $prefix:ident $(=> $path:path)? $(,)?]) => {
        $crate::bind_maud!(@wrapper $root, [$($tail)::*], [], [$prefix $(=> $path)?], $);
    };
    (@opts $root:ident, [$($tail:ident)::*], [htmx, local = $prefix:literal $(=> $path:path)? $(,)?]) => {
        $crate::bind_maud!(@wrapper $root, [$($tail)::*], [htmx], [$prefix $(=> $path)?], $);
    };
    (@opts $root:ident, [$($tail:ident)::*], [htmx, local = $prefix:ident $(=> $path:path)? $(,)?]) => {
        $crate::bind_maud!(@wrapper $root, [$($tail)::*], [htmx], [$prefix $(=> $path)?], $);
    };
    (@opts $root:ident, [$($tail:ident)::*], [local = $prefix:literal $(=> $path:path)?, htmx $(,)?]) => {
        $crate::bind_maud!(@wrapper $root, [$($tail)::*], [htmx], [$prefix $(=> $path)?], $);
    };
    (@opts $root:ident, [$($tail:ident)::*], [local = $prefix:ident $(=> $path:path)?, htmx $(,)?]) => {
        $crate::bind_maud!(@wrapper $root, [$($tail)::*], [htmx], [$prefix $(=> $path)?], $);
    };
    (@wrapper $root:ident, [$($tail:ident)::*], [$($mode:ident)?], [$($prefix:tt $(=> $path:path)?)?], $d:tt) => {
        $( $crate::__checked_local_prefix!($prefix $(=> $path)?); )?
        macro_rules! __sofi_bound_html {
            ($d($d markup:tt)*) => { $crate::maud_html!($($mode;)? $(local = $prefix $(=> $path)?;)? $root $(::$tail)*; $d($d markup)*) };
        }
        pub(crate) use __sofi_bound_html as html;
        /// The checked template macro, local component API and kit bindings.
        pub(crate) mod prelude {
            pub(crate) use super::html;
            pub(crate) use $root $(::$tail)*::*;
            pub(crate) use $crate::prelude::{
                Attrs, DOCTYPE, Markup, PreEscaped, Props, Render, Slot, component,
            };
            $( $crate::__sofi_htmx!(prelude $mode); )?
        }
    };
}

#[cfg(feature = "maud-macro")]
#[doc(hidden)]
#[macro_export]
macro_rules! __sofi_export_maud {
    ($root:ident $(:: $tail:ident)*, $($rest:tt)*) => {
        $crate::__sofi_export_maud!(@opts $root, [$($tail)::*], [$($rest)*]);
    };
    ($root:ident $(:: $tail:ident)*) => {
        $crate::__sofi_export_maud!(@opts $root, [$($tail)::*], []);
    };
    (@opts $root:ident, [$($tail:ident)::*], []) => {
        $crate::__sofi_export_maud!(@emit $root, [$($tail)::*], [], []);
    };
    (@opts $root:ident, [$($tail:ident)::*], [htmx $(,)?]) => {
        $crate::__sofi_export_maud!(@emit $root, [$($tail)::*], [htmx], []);
    };
    (@opts $root:ident, [$($tail:ident)::*], [local = $prefix:literal $(=> $path:path)? $(,)?]) => {
        $crate::__sofi_export_maud!(@emit $root, [$($tail)::*], [], [$prefix $(=> $path)?]);
    };
    (@opts $root:ident, [$($tail:ident)::*], [local = $prefix:ident $(=> $path:path)? $(,)?]) => {
        $crate::__sofi_export_maud!(@emit $root, [$($tail)::*], [], [$prefix $(=> $path)?]);
    };
    (@opts $root:ident, [$($tail:ident)::*], [htmx, local = $prefix:literal $(=> $path:path)? $(,)?]) => {
        $crate::__sofi_export_maud!(@emit $root, [$($tail)::*], [htmx], [$prefix $(=> $path)?]);
    };
    (@opts $root:ident, [$($tail:ident)::*], [htmx, local = $prefix:ident $(=> $path:path)? $(,)?]) => {
        $crate::__sofi_export_maud!(@emit $root, [$($tail)::*], [htmx], [$prefix $(=> $path)?]);
    };
    (@opts $root:ident, [$($tail:ident)::*], [local = $prefix:literal $(=> $path:path)?, htmx $(,)?]) => {
        $crate::__sofi_export_maud!(@emit $root, [$($tail)::*], [htmx], [$prefix $(=> $path)?]);
    };
    (@opts $root:ident, [$($tail:ident)::*], [local = $prefix:ident $(=> $path:path)?, htmx $(,)?]) => {
        $crate::__sofi_export_maud!(@emit $root, [$($tail)::*], [htmx], [$prefix $(=> $path)?]);
    };
    (@emit $root:ident, [$($tail:ident)::*], [$($mode:ident)?], [$($prefix:tt $(=> $path:path)?)?]) => {
        $crate::export_ui_html!($crate; $root; [$($tail)::*]; [$($mode)?]; [$($prefix $(=> $path)?)?]);
        /// The checked template macro, local component API and kit bindings.
        pub mod prelude {
            pub use super::html;
            pub use $root $(::$tail)*::*;
            pub use $crate::prelude::{
                Attrs, DOCTYPE, Markup, PreEscaped, Props, Render, Slot, component,
            };
            $( $crate::__sofi_htmx!(pub_prelude $mode); )?
        }
    };
}

/// Defines `mod ui` (or `pub mod ui` with `pub`) at the crate root and binds `OUT_DIR/ui.rs`.
///
/// Append `htmx` with the `htmx` feature for strict checks (`sofi::ui!(htmx);` or
/// `sofi::ui!(pub htmx);`), `local = "app"` to resolve `app-*` local components in
/// the current Rust scope (`sofi::ui!(htmx, local = "app");`), or
/// `local = "app" => crate::components` to resolve them under an explicit module path
/// (`sofi::ui!(htmx, local = "app" => crate::components);`).
/// For multiple schemas or custom filenames, use [`include_ui!`].
///
/// # Examples
///
/// ```text
/// sofi::ui!(htmx);
/// fn page() -> ui::Markup { ui::html! { main { "Hello" } } }
/// ```
#[cfg(feature = "maud-macro")]
#[macro_export]
macro_rules! ui {
    (pub) => {
        $crate::ui!(@pub);
    };
    (pub,) => {
        $crate::ui!(@pub);
    };
    (pub, $($args:tt)*) => {
        $crate::ui!(@pub $($args)*);
    };
    (pub $($args:tt)+) => {
        $crate::ui!(@pub $($args)+);
    };
    (@pub $($args:tt)*) => {
        /// Generated UI schema, head helpers and asset router.
        pub mod ui {
            pub use $crate::{Props, component};
            // Only the generated schema knows whether a builder already owns this name.
            macro_rules! __sofi_import_markup {
                () => { pub use $crate::Markup; };
            }
            ::core::include!(::core::concat!(::core::env!("OUT_DIR"), "/ui.rs"));
            self::__sofi_bind_ui!(__sofi_export_maud, $crate, $($args)*);
        }
    };
    ($($args:tt)*) => {
        /// Generated UI schema, head helpers and asset router.
        mod ui {
            pub(crate) use $crate::{Props, component};
            // Only the generated schema knows whether a builder already owns this name.
            macro_rules! __sofi_import_markup {
                () => { pub(crate) use $crate::Markup; };
            }
            ::core::include!(::core::concat!(::core::env!("OUT_DIR"), "/ui.rs"));
            self::__sofi_bind_ui!(bind_maud, $crate, $($args)*);
        }
    };
}

/// Includes a generated typed-Maud kit from `OUT_DIR` and binds its `html!` macro via [`bind_maud!`].
///
/// Defaults to `"/ui.rs"` when no path suffix is given; pass a second string literal
/// (such as `sofi::include_ui!(crate::ui, "/elements.rs")`) to include another file under `OUT_DIR`.
/// Append `htmx` for strict checks and/or `local = "app"` (optionally `=> crate::components`)
/// for local component resolution, e.g. `sofi::include_ui!(crate::ui, htmx, local = "app")`
/// or `sofi::include_ui!(crate::ui, "/elements.rs", htmx, local = "app" => crate::components)`.
#[cfg(feature = "maud-macro")]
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
#[cfg(feature = "htmx")]
#[doc(hidden)]
#[macro_export]
macro_rules! __sofi_htmx {
    (template $($kit:ident)::+; $($markup:tt)*) => {{
        // Resolve the runtime type even when the application renames Sofi.
        type __SofiHxSwap = $crate::HxSwap;
        $($kit)::+::__sofi_schema!($crate, $($kit)::+; @__sofi_htmx $($markup)*)
    }};
    (prelude htmx) => {
        pub(crate) use $crate::prelude::{HxSwap, HxTriggers, hx_swap};
    };
    (pub_prelude htmx) => {
        pub use $crate::prelude::{HxSwap, HxTriggers, hx_swap};
    };
}

#[cfg(all(feature = "maud-macro", not(feature = "htmx")))]
#[doc(hidden)]
#[macro_export]
macro_rules! __sofi_htmx {
    ($($request:tt)*) => {
        ::core::compile_error! { "strict htmx checking requires the `htmx` feature on sofi" }
    };
}

/// Server-Sent Events helpers for streaming HTML fragments to HTMX clients.
#[cfg(feature = "maud-macro")]
pub mod sse;

#[cfg(test)]
#[cfg(feature = "htmx")]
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

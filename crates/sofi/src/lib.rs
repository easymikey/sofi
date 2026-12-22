//! Rust types from a Custom Elements Manifest: the library a build script
//! uses. The `sofi` command is the `sofi-cli` crate.
//!
//! A build script depends on this crate under `[build-dependencies]` and names
//! the backends it generates for:
//! `sofi = { version = "0.6", default-features = false, features = ["maud"] }`.
//!
//! ```no_run
//! // build.rs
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
A build script describes the elements to generate with [`Elements`] and
places the module with [`Codegen`]; [`Codegen::run`] writes it under `OUT_DIR`.
[`html::Elements`] selects the elements with or without a backend feature:

```no_run
# fn main() -> Result<(), Box<dyn std::error::Error>> {
use sofi::{Codegen, html};

Codegen::file(
    "elements.rs",
    html::Elements::new(
        "node_modules/@shoelace-style/shoelace/dist/custom-elements.json",
    )
    .only(["sl-*".parse()?]),
)
.run()?;
# Ok(())
# }
```

[`Codegen::write_to`] writes under another directory. [`Codegen::reconcile`]
previews changes against a text snapshot, including module cleanup.
[`Codegen::output`] returns the files without writing; [`reconcile`] compares
only those files. [`Elements::generate`] returns the module of one manifest,
whose `Display` is the code. Include the generated module with
`include!(concat!(env!("OUT_DIR"), "/elements.rs"))`.
"#
)]
#![cfg_attr(docsrs, feature(doc_cfg))]
#![cfg_attr(not(test), deny(clippy::disallowed_macros))]

/// The version of the `sofi` library linked into the caller, independent of `sofi-cli`.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub mod assets;
#[cfg(feature = "build")]
pub mod build;
#[cfg(feature = "codegen")]
mod build_host;
pub mod cli_build;
#[cfg(feature = "experimental-components")]
pub mod components;
#[cfg(feature = "tooling")]
pub mod custom_data;
/// Comparing two generated custom-element modules.
#[cfg(feature = "tooling")]
pub mod diff {
    pub use crate::plan::diff::diff;
    pub use sofi_types::diff::{Change, Magnitude};
}
#[cfg(feature = "askama")]
pub mod askama;
#[cfg(feature = "dioxus")]
pub mod dioxus;
#[cfg(feature = "codegen")]
mod error;
#[cfg(feature = "codegen")]
mod files;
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
pub use sofi_fs::absent_watch_path;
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

/// Assign distinct keys consecutive ordinals on first sight, but enumerate
/// them in key order. No removals: every existing ordinal is below `len`.
#[cfg(feature = "codegen")]
#[derive(Debug, Clone)]
struct Seen<T>(std::collections::BTreeMap<T, usize>);

#[cfg(feature = "codegen")]
impl<T> Default for Seen<T> {
    fn default() -> Self {
        Self(std::collections::BTreeMap::new())
    }
}

#[cfg(feature = "codegen")]
impl<T: Ord> FromIterator<T> for Seen<T> {
    fn from_iter<I: IntoIterator<Item = T>>(iter: I) -> Self {
        iter.into_iter().fold(Self::default(), Self::with)
    }
}

#[cfg(feature = "codegen")]
impl<T: Ord> Seen<T> {
    fn with(mut self, key: T) -> Self {
        self.record(key);
        self
    }

    #[cfg(feature = "build")]
    fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Whether this is the first occurrence of `key`.
    fn record(&mut self, key: T) -> bool {
        let next = self.0.len();
        *self.0.entry(key).or_insert(next) == next
    }

    fn contains<Q: Ord + ?Sized>(&self, key: &Q) -> bool
    where
        T: std::borrow::Borrow<Q>,
    {
        self.0.contains_key(key)
    }

    #[cfg(feature = "tooling")]
    fn iter(&self) -> impl Iterator<Item = &T> {
        self.0.keys()
    }

    fn into_keys(self) -> impl Iterator<Item = T> {
        self.0.into_keys()
    }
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

#[cfg(feature = "maud-macro")]
#[doc(hidden)]
pub use sofi_macros::lower_maud;

/// Turns a function into a local component for `maud_html!`.
///
/// Generates a builder with one setter per argument and a `maud::Render` implementation.
/// For larger components, pair `#[component(props)]` (or a `#[props]` parameter) with a
/// [`Props`] struct instead of positional arguments.
/// A prop is required unless it is `Option<T>`, `bool`, `children` or has `#[prop(default)]`.
/// Missing required props prevent rendering at compile time.
///
/// # Examples
///
/// ```
/// use maud::{Markup, Render, html};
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
#[cfg(feature = "experimental-components")]
pub use sofi_macros::component;

/// Derives a compile-time checked prop builder for a `#[component(props)]` struct.
///
/// Supports the same field conventions as [`component`]: `Option<T>` (`prop=(val)` or
/// `prop=[opt]`), `bool` (`prop` or `prop?[cond]`), `class: Option<&'a str>` or `Option<String>`,
/// `children: Markup`, `attrs: sofi::components::Attrs`, `#[prop(default)]`,
/// `#[prop(default = expr)]`, and `#[prop(into)]`.
///
/// # Examples
///
/// ```
/// use maud::{Markup, Render, html};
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
#[cfg(feature = "experimental-components")]
pub use sofi_macros::Props;

#[cfg(feature = "experimental-htmx")]
#[doc(hidden)]
pub use sofi_macros::checked_swap as __checked_swap;
#[cfg(feature = "experimental-htmx")]
#[doc(hidden)]
pub use sofi_types::htmx::SwapLiteral as __SwapLiteral;
#[cfg(feature = "experimental-htmx")]
pub use sofi_types::htmx::{HxSwap, InvalidHxSwap};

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
#[cfg(feature = "experimental-htmx")]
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
#[cfg(feature = "experimental-htmx")]
#[macro_export]
macro_rules! maud_html {
    ($($kit:ident)::+; $($markup:tt)*) => {{
        // Resolve the runtime type even when the application renames sofi.
        type __SofiHxSwap = $crate::HxSwap;
        $($kit)::+::__sofi_schema!($crate, $($kit)::+; $($markup)*)
    }};
}

/// Renders a typed Maud template against a generated kit (`crate::kit; markup`).
#[cfg(all(feature = "maud-macro", not(feature = "experimental-htmx")))]
#[macro_export]
macro_rules! maud_html {
    ($($kit:ident)::+; $($markup:tt)*) => {
        $($kit)::+::__sofi_schema!($crate, $($kit)::+; $($markup)*)
    };
}

/// Installs a crate-visible `html!` wrapper inside the generated kit's module.
/// Pass its crate-qualified path, e.g. `sofi::bind_maud!(crate::ui)`. A single module name denotes a root module.
/// `self` and `super` paths are rejected because a caller may invoke `html!` in another module.
#[cfg(feature = "maud-macro")]
#[macro_export]
macro_rules! bind_maud {
    (self $(:: $tail:ident)*) => { ::core::compile_error!("bind_maud! cannot bind a self-relative path; use the kit's crate-qualified path, e.g. crate::ui"); };
    (super $(:: $tail:ident)*) => { ::core::compile_error!("bind_maud! cannot bind a super-relative path; use the kit's crate-qualified path, e.g. crate::ui"); };
    // Resolve the root here, before `html!` can be used from a different module.
    (crate) => { $crate::bind_maud!(@wrapper crate, [], $); };
    ($kit:ident) => { $crate::bind_maud!(@wrapper crate, [$kit], $); };
    ($root:ident $(:: $tail:ident)+) => { $crate::bind_maud!(@wrapper $root, [$($tail)::+], $); };
    (@wrapper $root:ident, [$($tail:ident)::*], $d:tt) => {
        macro_rules! html {
            ($d($d markup:tt)*) => { $crate::maud_html!($root $(::$tail)*; $d($d markup)*) };
        }
        pub(crate) use html;
    };
}

/// Includes a generated typed-Maud kit from `OUT_DIR` and binds its `html!` macro via [`bind_maud!`].
///
/// Defaults to `"/ui.rs"` when no path suffix is given; pass a second string literal
/// (such as `sofi::include_ui!(crate::ui, "/elements.rs")`) to include another file under `OUT_DIR`.
/// Pass the module's crate-qualified path, e.g. `sofi::include_ui!(crate::ui)`.
#[cfg(feature = "maud-macro")]
#[macro_export]
macro_rules! include_ui {
    ($($kit:ident)::+ $(,)?) => {
        $crate::include_ui!($($kit)::+, "/ui.rs");
    };
    ($($kit:ident)::+, $file:literal $(,)?) => {
        ::core::include!(::core::concat!(::core::env!("OUT_DIR"), $file));
        $crate::bind_maud!($($kit)::+);
    };
}

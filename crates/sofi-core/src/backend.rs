//! The [`Backend`] trait: everything a port adds to the module core generates.

use proc_macro2::TokenStream;

use crate::{Diagnostic, port};

/// What a port adds to the module core generates. sofi-core implements it for
/// [`HtmlBackend`]; the port crates implement it for theirs. `name`,
/// `content`, `interop`, `scripts`, `layouts`, `element_items` and
/// `module_items` have no default; `header_note`, `reserved_type_names`,
/// `reserved_field_names` and `diagnostics` default to nothing.
pub trait Backend: std::fmt::Debug + Send + Sync {
    /// Lower-case name for `--backend`, `sofi.toml`, diagnostics and the
    /// header.
    fn name(&self) -> &'static str;

    /// The sentence after "Do not edit." naming the crates the module needs;
    /// empty for none.
    fn header_note(&self) -> &'static str {
        ""
    }

    /// The type of element children and named slots, and how `Display` writes
    /// it.
    fn content(&self) -> Content;

    /// Whether generated types also read themselves from JS (`from_js`,
    /// `from_event`).
    fn interop(&self) -> Interop;

    /// Whether `MODULE`, `DEPENDENCIES`, `module_imports` and `script_tags`
    /// are generated, and with them the dependency elements outside the tag
    /// filter.
    fn scripts(&self) -> Scripts;

    /// Layouts other than one file this backend can be split into.
    fn layouts(&self) -> LayoutSupport;

    /// Type names taken before element structs are named, per element base
    /// name (`SlButton` gives `SlButtonProps`).
    fn reserved_type_names(&self, _struct_base: &str) -> Vec<String> {
        Vec::new()
    }

    /// Field names taken in every element struct before its own fields (`key`
    /// for `rsx!`).
    fn reserved_field_names(&self) -> &'static [&'static str] {
        &[]
    }

    /// What this backend cannot express, found in the model (markup tags and
    /// names it rejects).
    fn diagnostics(&self, _elements: &[port::Element]) -> Vec<Diagnostic> {
        Vec::new()
    }

    /// Items after each element's struct and `Display` impl (maud:
    /// `impl maud::Render`).
    fn element_items(&self, element: &port::ElementCode<'_>) -> port::Emitted;

    /// Items once per module, after every element's (leptos and dioxus:
    /// `pub mod components`; maud: `script_markup`).
    fn module_items(&self, module: &port::ModuleCode<'_>) -> port::Emitted;
}

/// The type of children and named slots of an element struct.
#[derive(Debug)]
pub enum Content {
    /// The generated `Html { Text, Raw }` enum; it escapes `Text`.
    Html,
    /// A type of the port's framework.
    Foreign {
        /// The type, as written in the struct.
        ty: TokenStream,
        /// Statements writing the reference `value` to the formatter `f`.
        write: TokenStream,
        /// Whether the type has `PartialEq`.
        equality: Equality,
    },
}

/// Whether a [`Content::Foreign`] type has `PartialEq`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Equality {
    /// It does.
    Comparable,
    /// It does not, so element structs with content do not derive it either.
    NotComparable,
}

/// Whether generated types read themselves from JS.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Interop {
    /// No readers.
    ServerOnly,
    /// `from_js` on types and `from_event` on event details.
    ClientReaders,
}

/// Whether the script helpers are generated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scripts {
    /// `MODULE`, `DEPENDENCIES`, `module_imports` and `script_tags`.
    Included,
    /// None of them.
    Omitted,
}

/// Which layouts the generated module can be split into.
///
/// Split layouts re-print each file with prettyplease, which flattens
/// spliced `view!`/`rsx!` bodies onto one
/// line. A port that emits macro bodies must answer
/// [`LayoutSupport::SingleFileOnly`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayoutSupport {
    /// One file, a module directory or one module per feature.
    AnyLayout,
    /// One file only.
    SingleFileOnly,
}

/// The dependency-free port: `Display` writes HTML.
#[derive(Debug, Clone, Copy, Default)]
pub struct HtmlBackend;

impl Backend for HtmlBackend {
    fn name(&self) -> &'static str {
        "html"
    }

    fn content(&self) -> Content {
        Content::Html
    }

    fn interop(&self) -> Interop {
        Interop::ServerOnly
    }

    fn scripts(&self) -> Scripts {
        Scripts::Included
    }

    fn layouts(&self) -> LayoutSupport {
        LayoutSupport::AnyLayout
    }

    fn element_items(&self, _element: &port::ElementCode<'_>) -> port::Emitted {
        port::Emitted::default()
    }

    fn module_items(&self, _module: &port::ModuleCode<'_>) -> port::Emitted {
        port::Emitted::default()
    }
}

//! The [`Backend`] trait: everything a port adds to the module core generates.

use std::fmt;

use proc_macro2::TokenStream;

use crate::{Diagnostic, error::Unsupported, port};

/// What a backend adds to the module core generates: a profile of consts
/// about the target, and pure methods for what it cannot express and what it
/// adds. Static dispatch; core erases it internally so the emitter is
/// compiled once, not per backend.
///
/// Laws:
/// 1. [`Backend::NAME`] is non-empty `[a-z]+`.
/// 2. Purity: every method is a deterministic function of its arguments, so
///    generating twice gives equal text.
/// 3. Namespace: items define only names derived from
///    [`Backend::RESERVED_SUFFIXES`], from a clone of the element's field
///    names, or inside a module the backend owns.
pub trait Backend: Send + Sync + fmt::Debug {
    /// Lower-case name for `--backend`, `sofi.toml`, diagnostics and the
    /// header.
    const NAME: &'static str;
    /// The sentence after "Do not edit." naming the crates the module needs;
    /// empty for none.
    const NOTE: &'static str = "";
    /// Whether generated types also read themselves from JS.
    const INTEROP: Interop = Interop::ServerOnly;
    /// Whether `MODULE`, `DEPENDENCIES`, `module_imports` and `script_tags`
    /// are generated, and with them the dependency elements outside the tag
    /// filter.
    const SCRIPTS: Scripts = Scripts::Included;
    /// Whether element structs get `new()` and a setter per field, and with
    /// them the `__sofi_globals!` macro. A client port whose users write
    /// `components::X` omits them: the structs only carry slot content.
    const SETTERS: Setters = Setters::Included;
    /// Field and setter names taken in every element struct before its own
    /// fields (`key` for `rsx!`).
    const RESERVED_FIELDS: &'static [&'static str] = &[];
    /// Type-name suffixes taken per element struct before structs are named
    /// (`Props`: `SlButton` reserves `SlButtonProps`).
    const RESERVED_SUFFIXES: &'static [&'static str] = &[];

    /// The type of element children and named slots, and how `Display` writes
    /// it.
    fn content(&self) -> Content {
        Content::Html
    }

    /// What this backend's markup cannot express of `element` (a tag or names
    /// it rejects). Core adds the tag and [`Backend::NAME`] to make the
    /// [`Diagnostic`]s.
    fn unsupported(&self, _element: &port::Element) -> Vec<Unsupported> {
        Vec::new()
    }

    /// Items after each element's struct and `Display` impl (maud:
    /// `impl maud::Render`).
    fn element_items(&self, _element: &port::ElementCode<'_>) -> port::Emitted {
        port::Emitted::default()
    }

    /// Items once per module, after every element's (leptos and dioxus:
    /// `pub mod components`; maud: `script_markup`).
    fn module_items(&self, _module: &port::ModuleCode<'_>) -> port::Emitted {
        port::Emitted::default()
    }
}

/// The object-safe face of a [`Backend`]: what core asks of it, behind one
/// vtable so the emitter is compiled once and not per backend. Every backend
/// is one, so `&B` coerces to `&dyn Erased`. Public only so that
/// [`crate::Options`] can hold one; it is not re-exported.
pub trait Erased: Sync {
    /// [`Backend::NAME`].
    fn name(&self) -> &'static str;
    /// [`Backend::NOTE`].
    fn header_note(&self) -> &'static str;
    /// [`Backend::content`].
    fn content(&self) -> Content;
    /// [`Backend::INTEROP`].
    fn interop(&self) -> Interop;
    /// [`Backend::SCRIPTS`].
    fn scripts(&self) -> Scripts;
    /// [`Backend::SETTERS`].
    fn setters(&self) -> Setters;
    /// `struct_base` followed by each of [`Backend::RESERVED_SUFFIXES`].
    fn reserved_type_names(&self, struct_base: &str) -> Vec<String>;
    /// [`Backend::RESERVED_FIELDS`].
    fn reserved_field_names(&self) -> &'static [&'static str];
    /// The [`Diagnostic::Unsupported`] of every element, from
    /// [`Backend::unsupported`].
    fn diagnostics(&self, elements: &[port::Element]) -> Vec<Diagnostic>;
    /// [`Backend::element_items`].
    fn element_items(&self, element: &port::ElementCode<'_>) -> port::Emitted;
    /// [`Backend::module_items`].
    fn module_items(&self, module: &port::ModuleCode<'_>) -> port::Emitted;
}

impl<B: Backend> Erased for B {
    fn name(&self) -> &'static str {
        B::NAME
    }

    fn header_note(&self) -> &'static str {
        B::NOTE
    }

    fn content(&self) -> Content {
        B::content(self)
    }

    fn interop(&self) -> Interop {
        B::INTEROP
    }

    fn scripts(&self) -> Scripts {
        B::SCRIPTS
    }
    fn setters(&self) -> Setters {
        B::SETTERS
    }

    fn reserved_type_names(&self, struct_base: &str) -> Vec<String> {
        B::RESERVED_SUFFIXES
            .iter()
            .map(|suffix| format!("{struct_base}{suffix}"))
            .collect()
    }

    fn reserved_field_names(&self) -> &'static [&'static str] {
        B::RESERVED_FIELDS
    }

    fn diagnostics(&self, elements: &[port::Element]) -> Vec<Diagnostic> {
        elements
            .iter()
            .flat_map(|element| {
                B::unsupported(self, element).into_iter().map(|what| {
                    Diagnostic::Unsupported {
                        backend: B::NAME,
                        tag: element.tag.clone(),
                        what,
                    }
                })
            })
            .collect()
    }

    fn element_items(&self, element: &port::ElementCode<'_>) -> port::Emitted {
        B::element_items(self, element)
    }

    fn module_items(&self, module: &port::ModuleCode<'_>) -> port::Emitted {
        B::module_items(self, module)
    }
}

impl fmt::Debug for dyn Erased + Send + '_ {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl fmt::Debug for dyn Erased + '_ {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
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

/// Whether element structs get `new()` and setters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Setters {
    /// `new()`, one setter per field and the `__sofi_globals!` macro.
    Included,
    /// None of them; the fields are `pub`.
    Omitted,
}

/// The dependency-free port: `Display` writes HTML.
#[derive(Debug, Clone, Copy, Default)]
pub struct Html;

impl Backend for Html {
    const NAME: &'static str = "html";
}

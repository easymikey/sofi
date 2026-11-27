//! The [`Backend`] trait: everything a backend adds to the module core generates,
//! and what a backend builds on: element views, identifiers, [`BackendOutput`],
//! JSON value writers, markup text helpers and docs helpers.

use std::{collections::BTreeSet, fmt};

use proc_macro2::{Ident, TokenStream};

pub use crate::{
    Diagnostic, Unsupported,
    codegen::{
        Bodies, Names, PropertyStorage, docs as doc_attributes, field_base, field_ident,
        indent_lines, markup_children, markup_expr, property_type, slot_base,
    },
    model::{Access, Attribute, AttributeKind, Element, JsonShape, Slot, UnionMember, Written},
};

/// What a backend adds to the module core generates: a profile of consts
/// about the target, and pure methods for what it cannot express and what it
/// adds. Static dispatch; core erases it internally so the emitter is
/// compiled once, not per backend.
///
/// Laws:
/// 1. [`Backend::NAME`] is non-empty `[a-z]+`; a test of the backend checks
///    it with [`obeys_name_law`].
/// 2. Purity: every method is a deterministic function of its arguments, so
///    generating twice gives equal text.
/// 3. Namespace: items define only names derived from
///    [`Backend::RESERVED_SUFFIXES`], from a clone of the element's field
///    names, or inside a module the backend owns.
///
/// # Examples
///
/// ```
/// #[derive(Debug, Default)]
/// struct Plain;
///
/// impl sofi::Backend for Plain {
///     const NAME: &'static str = "plain";
/// }
///
/// assert!(sofi::__private::obeys_name_law::<Plain>());
/// let generated = sofi::Elements::<Plain>::new("missing.json").generate();
/// assert!(generated.is_err());
/// ```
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
    fn unsupported(&self, _element: &Element) -> Vec<Unsupported> {
        Vec::new()
    }

    /// Items after each element's struct and `Display` impl (maud:
    /// `impl maud::Render`).
    fn element_items(&self, _element: &ElementCode<'_>) -> BackendOutput {
        BackendOutput::default()
    }

    /// Items once per module, after every element's (leptos and dioxus:
    /// `pub mod components`; maud: `script_tags_markup`).
    fn module_items(&self, _module: &ModuleCode<'_>) -> BackendOutput {
        BackendOutput::default()
    }
}

/// The object-safe face of a [`Backend`]: what core asks of it, behind one
/// vtable so the emitter is compiled once and not per backend. Every backend
/// is one, so `&B` coerces to `&dyn Erased`.
pub(crate) trait Erased: Sync {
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
    fn diagnostics(&self, elements: &[Element]) -> Vec<Diagnostic>;
    /// [`Backend::element_items`].
    fn element_items(&self, element: &ElementCode<'_>) -> BackendOutput;
    /// [`Backend::module_items`].
    fn module_items(&self, module: &ModuleCode<'_>) -> BackendOutput;
}

/// Whether `B` keeps law 1 of [`Backend`]: its `NAME` is non-empty
/// `[a-z]+`. A backend calls it from a test.
///
/// # Examples
///
/// ```
/// #[derive(Debug)]
/// struct Shouting;
///
/// impl sofi::Backend for Shouting {
///     const NAME: &'static str = "Shouting";
/// }
///
/// assert!(sofi::__private::obeys_name_law::<sofi::Html>());
/// assert!(!sofi::__private::obeys_name_law::<Shouting>());
/// ```
#[must_use]
pub fn obeys_name_law<B: Backend>() -> bool {
    !B::NAME.is_empty() && B::NAME.bytes().all(|byte| byte.is_ascii_lowercase())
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
        B::RESERVED_SUFFIXES.iter().map(|suffix| format!("{struct_base}{suffix}")).collect()
    }

    fn reserved_field_names(&self) -> &'static [&'static str] {
        B::RESERVED_FIELDS
    }

    fn diagnostics(&self, elements: &[Element]) -> Vec<Diagnostic> {
        elements
            .iter()
            .flat_map(|e| unsupported_diagnostics(B::NAME, e, B::unsupported(self, e)))
            .collect()
    }

    fn element_items(&self, element: &ElementCode<'_>) -> BackendOutput {
        B::element_items(self, element)
    }

    fn module_items(&self, module: &ModuleCode<'_>) -> BackendOutput {
        B::module_items(self, module)
    }
}

/// A [`Diagnostic::Unsupported`] for each of `what` the backend cannot express.
fn unsupported_diagnostics(
    backend: &'static str,
    element: &Element,
    what: Vec<Unsupported>,
) -> impl Iterator<Item = Diagnostic> {
    what.into_iter().map(move |what| Diagnostic::Unsupported {
        backend,
        tag: element.tag.clone(),
        what,
    })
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

/// A runtime function core generates once, when some emitted code calls it.
/// A port that calls one reports it in [`BackendOutput::helpers`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Helper {
    /// `write_json_str`, which JSON writers of strings and maps call.
    WriteJsonStr,
    /// `write_texts` and `write_pairs`, which `Display` calls for global
    /// attributes. They call [`Helper::WriteEscaped`], so report both.
    WriteGlobals,
    /// `write_escaped(f, &str)`, which writes text with `&`, `<`, `>` and `"`
    /// escaped.
    WriteEscaped,
    /// `js_number(f64) -> String`, which formats a number like JS `String(n)`.
    JsNumber,
}

/// What a port emits: code, items for the file, the helpers the code calls
/// and the markup bodies it left as placeholders.
#[derive(Debug, Default)]
pub struct BackendOutput {
    /// The code itself.
    pub tokens: TokenStream,
    /// Items the code needs next to the generated types.
    pub items: Vec<TokenStream>,
    /// Helpers `tokens` and `items` call.
    pub helpers: BTreeSet<Helper>,
    /// The `view!` and `rsx!` bodies behind the placeholders in `tokens`.
    pub bodies: Bodies,
}

impl BackendOutput {
    /// What both emitted: the code of `self`, then the code of `other`.
    #[must_use]
    pub fn merge(self, other: Self) -> Self {
        Self {
            tokens: [self.tokens, other.tokens].into_iter().collect(),
            items: self.items.into_iter().chain(other.items).collect(),
            helpers: self.helpers.into_iter().chain(other.helpers).collect(),
            bodies: self.bodies.merge(other.bodies),
        }
    }
}

/// Whether an element has the default slot, which becomes its children.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Children {
    /// The element renders what is put between its tags.
    Default,
    /// The element has no default slot.
    Absent,
}

/// An attribute of an element and the field of the element struct it became.
#[derive(Debug)]
#[non_exhaustive]
pub struct FieldCode<'a> {
    /// The field name.
    pub ident: &'a Ident,
    /// The field's Rust type, without `Option`.
    pub ty: &'a TokenStream,
    /// The attribute the field holds.
    pub attribute: &'a Attribute,
}

/// An element and the Rust code core generated for it so far.
#[derive(Debug)]
#[non_exhaustive]
pub struct ElementCode<'a> {
    /// The element in the model.
    pub element: &'a Element,
    /// The name of its struct.
    pub struct_name: &'a Ident,
    /// Its attribute fields, in attribute order.
    pub fields: &'a [FieldCode<'a>],
    /// Whether it has children.
    pub children: Children,
    /// The field names the struct took before its slots and global
    /// attributes: `children`, the names the backend reserves, then the
    /// attributes. Take a port's own prop names from a clone, so they never
    /// rename a slot or a global.
    pub field_names: &'a Names,
}

/// Every element of the module being generated.
#[derive(Debug)]
#[non_exhaustive]
pub struct ModuleCode<'a> {
    /// The elements, in module order.
    pub elements: &'a [ElementCode<'a>],
}

impl ModuleCode<'_> {
    /// Whether a component of this module names a type or helper of the
    /// parent module: only the kinds other than a flag or text do.
    #[must_use]
    pub fn uses_parent_types(&self) -> bool {
        self.elements
            .iter()
            .flat_map(|code| &code.element.attributes)
            .any(|a| !matches!(a.ty.kind.written(), Written::Flag | Written::Text))
    }
}

/// [`Unsupported::Tag`] for an `element` whose tag is not a token sequence, so
/// markup has to omit it.
#[must_use]
pub fn invalid_markup_tag(element: &Element) -> Option<Unsupported> {
    element.tag.as_str().parse::<TokenStream>().is_err().then_some(Unsupported::Tag)
}

/// Statements appending the reference `value` of `shape` as JSON to the
/// `out: &mut String` in scope. The helpers they call are in the result.
#[must_use]
pub fn json_value_expression(shape: &JsonShape, value: &Ident) -> BackendOutput {
    let (tokens, helpers) = crate::codegen::json_written(shape, value);
    BackendOutput { tokens, helpers, ..BackendOutput::default() }
}

#[cfg(test)]
mod tests {
    use proc_macro2::Span;

    use super::*;

    fn helpers(shape: &JsonShape) -> BTreeSet<Helper> {
        json_value_expression(shape, &Ident::new("value", Span::call_site())).helpers
    }

    #[test]
    fn strings_and_maps_call_write_json_str() {
        let calls = BTreeSet::from([Helper::WriteJsonStr]);
        assert_eq!(helpers(&JsonShape::String), calls);
        assert_eq!(helpers(&JsonShape::Map(Box::new(JsonShape::Boolean))), calls);
        assert_eq!(helpers(&JsonShape::Array(Box::new(JsonShape::String))), calls);
    }

    #[test]
    fn numbers_call_js_number() {
        assert_eq!(helpers(&JsonShape::Number), BTreeSet::from([Helper::JsNumber]));
    }

    #[test]
    fn booleans_call_no_helper() {
        assert!(helpers(&JsonShape::Boolean).is_empty());
    }
}

//! The sealed backend marker and the generator hooks for built-in backends.

use std::{collections::BTreeSet, fmt};

use proc_macro2::{Ident, TokenStream};
#[cfg(any(feature = "leptos", feature = "dioxus"))]
use quote::format_ident;
#[cfg(any(feature = "maud", feature = "leptos", feature = "dioxus"))]
use quote::quote;
#[cfg(feature = "maud")]
use sofi_types::codegen::DataAttributeName;
use sofi_types::codegen::{Diagnostic, Unsupported};
#[cfg(any(feature = "leptos", feature = "dioxus"))]
use syn::parse::Parser;

#[cfg(all(test, feature = "pretty"))]
use crate::engine::files::InvalidRender;
#[cfg(any(feature = "leptos", feature = "dioxus"))]
use crate::engine::ident::Names;
#[cfg(any(feature = "leptos", feature = "dioxus"))]
use crate::engine::{docs, ident, json};
#[cfg(any(feature = "leptos", feature = "dioxus"))]
use crate::{
    engine::files,
    ir::{Access, AttributeFormat, JsPropertyType, Nullish, ValueKind},
};
use crate::{
    engine::pretty::Bodies,
    ir::{Attribute, Element},
};

/// A manifest value field and the events that report edits to it.
#[cfg(any(feature = "leptos", feature = "dioxus"))]
pub(crate) struct ValueBinding<'a> {
    pub(crate) events: Vec<&'a str>,
    pub(crate) ty: TokenStream,
    decode: TokenStream,
    nullish: Nullish,
    #[cfg(feature = "leptos")]
    pub(crate) js_only: bool,
}

#[cfg(any(feature = "leptos", feature = "dioxus"))]
pub(crate) fn encode_binding(binding: &ValueBinding<'_>, value: &TokenStream) -> TokenStream {
    match binding.nullish {
        Nullish::Neither => quote! { wasm_bindgen::JsValue::from(#value) },
        Nullish::Null => {
            quote! { #value.map_or(wasm_bindgen::JsValue::NULL, wasm_bindgen::JsValue::from) }
        }
        Nullish::Undefined | Nullish::Both => {
            quote! { #value.map_or(wasm_bindgen::JsValue::UNDEFINED, wasm_bindgen::JsValue::from) }
        }
    }
}

#[cfg(any(feature = "leptos", feature = "dioxus"))]
pub(crate) fn changed_binding(binding: &ValueBinding<'_>, current: &TokenStream) -> TokenStream {
    let current = encode_binding(binding, current);
    let decode = &binding.decode;
    if binding.nullish == Nullish::Both {
        quote! {{
            let current = #current;
            self::changed_value(&event, &current)
                .filter(|value| !(current.is_undefined() && value.is_null()))
                #decode
        }}
    } else {
        quote! { self::changed_value(&event, &#current) #decode }
    }
}

#[cfg(any(feature = "leptos", feature = "dioxus"))]
fn primitive_binding(ty: &JsPropertyType) -> (Option<(TokenStream, TokenStream)>, Nullish) {
    let (kind, nullish) = match ty {
        JsPropertyType::Modelled(value) => (&value.kind, value.nullish),
        JsPropertyType::OnlyNullish { allowed, fallback: Some(fallback) } => {
            (&fallback.kind, allowed.union(fallback.nullish))
        }
        JsPropertyType::JsOnly { .. }
        | JsPropertyType::OnlyNullish { fallback: None, .. }
        | JsPropertyType::Unmodelled { .. }
        | JsPropertyType::Untyped => return (None, Nullish::Neither),
    };
    let primitive = match kind {
        ValueKind::String => Some((quote! { String }, quote! { value.as_string() })),
        ValueKind::Number => Some((quote! { f64 }, quote! { value.as_f64() })),
        ValueKind::Boolean => Some((quote! { bool }, quote! { value.as_bool() })),
        ValueKind::Union(_)
        | ValueKind::Alias { .. }
        | ValueKind::Json(_)
        | ValueKind::JsOnly(_)
        | ValueKind::Unknown(_) => None,
    };
    (primitive, nullish)
}

#[cfg(any(feature = "leptos", feature = "dioxus"))]
pub(crate) fn value_binding(element: &Element) -> Option<ValueBinding<'_>> {
    let value = element
        .js_fields()
        .find(|prop| prop.name == "value" && prop.access == Access::ReadWrite)?;
    let prefix = element.manifest_tag.as_str().split('-').next()?;
    let events: Vec<_> = element
        .events
        .iter()
        .map(|event| event.name.as_str())
        .filter(|name| is_value_event(name, prefix))
        .collect();
    if events.is_empty() {
        return None;
    }
    let (primitive, value_nullish) = primitive_binding(&value.ty);
    #[cfg(feature = "leptos")]
    let js_only = primitive.is_none();
    let test = match value_nullish {
        Nullish::Neither => None,
        Nullish::Null => Some(quote! { value.is_null() }),
        Nullish::Undefined => Some(quote! { value.is_undefined() }),
        Nullish::Both => Some(quote! { value.is_null() || value.is_undefined() }),
    };
    let (ty, decode, nullish) = match (primitive, test) {
        (Some((ty, read)), Some(test)) => {
            let decode =
                quote! { .and_then(|value| if #test { Some(None) } else { #read.map(Some) }) };
            (quote! { Option<#ty> }, decode, value_nullish)
        }
        (Some((ty, read)), None) => (ty, quote! { .and_then(|value| #read) }, Nullish::Neither),
        (None, _) => (quote! { wasm_bindgen::JsValue }, TokenStream::new(), Nullish::Neither),
    };
    Some(ValueBinding {
        events,
        ty,
        decode,
        nullish,
        #[cfg(feature = "leptos")]
        js_only,
    })
}

#[cfg(any(feature = "leptos", feature = "dioxus"))]
fn is_value_event(name: &str, prefix: &str) -> bool {
    matches!(name, "input" | "change" | "value-change" | "value-changed")
        || name.strip_prefix(prefix).is_some_and(|suffix| matches!(suffix, "-input" | "-change"))
}

#[cfg(any(feature = "leptos", feature = "dioxus"))]
pub(crate) fn value_binding_helpers() -> [TokenStream; 2] {
    [
        quote! {
            fn changed_value(event: &web_sys::Event, current: &wasm_bindgen::JsValue) -> Option<wasm_bindgen::JsValue> {
                let host = event.current_target()?;
                let value = js_sys::Reflect::get(&host, &wasm_bindgen::JsValue::from_str("value")).ok()?;
                (!js_sys::Object::is(&value, current)).then_some(value)
            }
        },
        quote! {
            fn write_value(host: &web_sys::Element, value: &wasm_bindgen::JsValue) {
                let key = wasm_bindgen::JsValue::from_str("value");
                if js_sys::Reflect::get(host, &key).is_ok_and(|old| !js_sys::Object::is(&old, value)) {
                    let _ = js_sys::Reflect::set(host, &key, value);
                }
            }
        },
    ]
}

/// Selects a built-in renderer for [`PreparedModule::emit`](crate::engine::PreparedModule::emit).
///
/// This trait is sealed; built-in implementations include [`Html`] and the optional framework backends.
///
/// # Examples
///
/// ```
/// # use sofi_codegen::{Backend, Html, engine::PreparedModule};
/// fn generate(backend: &impl Backend) -> Result<String, sofi_types::codegen::Error> {
///     Ok(PreparedModule::new("kit.json", &[]).emit(backend)?.root.included())
/// }
/// assert!(generate(&Html)?.contains("Generated by sofi"));
/// # Ok::<(), sofi_types::codegen::Error>(())
/// ```
pub trait Backend: sealed::Sealed + Send + Sync + fmt::Debug {}

/// Maps a value parameterized by a sealed [`Backend`] to a concrete variant.
#[doc(hidden)]
pub trait BackendFamily {
    type Item<B>;
    type Out;

    fn html(item: Self::Item<Html>) -> Self::Out;

    #[cfg(feature = "maud")]
    fn maud(item: Self::Item<crate::maud::Maud>) -> Self::Out;

    #[cfg(feature = "maud")]
    fn typed_maud(item: Self::Item<crate::maud::TypedMaud>) -> Self::Out;

    #[cfg(feature = "leptos")]
    fn leptos(item: Self::Item<crate::leptos::Leptos>) -> Self::Out;

    #[cfg(feature = "dioxus")]
    fn dioxus(item: Self::Item<crate::dioxus::Dioxus>) -> Self::Out;

    #[cfg(all(test, feature = "pretty"))]
    fn invalid_render(item: Self::Item<InvalidRender>) -> Self::Out;
}

mod sealed {
    use crate::backend::{AnyBackend, BackendFamily};

    /// Only built-in generators supply the closed backend variant used by the emitter.
    pub trait Sealed: Sized {
        /// The closed backend variant, opaque outside this module's parent.
        const KIND: Kind;

        /// Dispatches `item` to the method matching this concrete backend.
        fn map<F: BackendFamily>(item: F::Item<Self>) -> F::Out;
    }

    /// Keeps the `pub(crate)` [`AnyBackend`] enum out of the public marker's interface.
    #[derive(Debug)]
    pub struct Kind(pub(in crate::backend) AnyBackend);
}

macro_rules! impl_backend {
    ($ty:ty, $variant:ident, $map_method:ident) => {
        impl sealed::Sealed for $ty {
            const KIND: sealed::Kind = sealed::Kind(AnyBackend::$variant);

            fn map<F: BackendFamily>(item: F::Item<Self>) -> F::Out {
                F::$map_method(item)
            }
        }

        impl Backend for $ty {}
    };
}

impl_backend!(Html, Html, html);
#[cfg(feature = "maud")]
impl_backend!(crate::maud::Maud, Maud, maud);
#[cfg(feature = "maud")]
impl_backend!(crate::maud::TypedMaud, TypedMaud, typed_maud);
#[cfg(feature = "leptos")]
impl_backend!(crate::leptos::Leptos, Leptos, leptos);
#[cfg(feature = "dioxus")]
impl_backend!(crate::dioxus::Dioxus, Dioxus, dioxus);
#[cfg(all(test, feature = "pretty"))]
impl_backend!(InvalidRender, InvalidRender, invalid_render);

pub(crate) trait Generator {
    const NAME: &'static str;
    const NOTE: &'static str = "";
    const INTEROP: Interop = Interop::ServerOnly;
    const SCRIPTS: Scripts = Scripts::Included;
    const SETTERS: Setters = Setters::Included;
    const RESERVED_FIELDS: &'static [&'static str] = &[];
    const RESERVED_SUFFIXES: &'static [&'static str] = &[];
    #[cfg(any(feature = "leptos", feature = "dioxus"))]
    const COMPONENT_PRELUDE: &'static [&'static str] = &[];
    const RESERVED_PRELUDE_TYPES: &'static [&'static str] = &[];

    fn reserved_component_types(&self, _elements: &[Element]) -> Vec<&'static str> {
        Vec::new()
    }

    fn content(&self) -> Content {
        Content::Html
    }

    fn unsupported(&self, _element: &Element) -> Vec<Unsupported> {
        Vec::new()
    }

    fn element_items(&self, _name: &Ident) -> TokenStream {
        TokenStream::new()
    }

    fn module_items(&self, _module: &ModuleCode<'_>) -> BackendOutput {
        BackendOutput::default()
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum AnyBackend {
    Html,
    #[cfg(feature = "maud")]
    Maud,
    #[cfg(feature = "maud")]
    TypedMaud,
    #[cfg(feature = "leptos")]
    Leptos,
    #[cfg(feature = "dioxus")]
    Dioxus,
    #[cfg(all(test, feature = "pretty"))]
    InvalidRender,
}

macro_rules! dispatch_type {
    ($backend:expr, $gen:ident => $body:expr) => {
        match $backend {
            AnyBackend::Html => {
                type $gen = Html;
                $body
            }
            #[cfg(feature = "maud")]
            AnyBackend::Maud => {
                type $gen = crate::maud::Maud;
                $body
            }
            #[cfg(feature = "maud")]
            AnyBackend::TypedMaud => {
                type $gen = crate::maud::TypedMaud;
                $body
            }
            #[cfg(feature = "leptos")]
            AnyBackend::Leptos => {
                type $gen = crate::leptos::Leptos;
                $body
            }
            #[cfg(feature = "dioxus")]
            AnyBackend::Dioxus => {
                type $gen = crate::dioxus::Dioxus;
                $body
            }
            #[cfg(all(test, feature = "pretty"))]
            AnyBackend::InvalidRender => {
                type $gen = InvalidRender;
                $body
            }
        }
    };
}

macro_rules! dispatch {
    ($backend:expr, $gen:ident => $body:expr) => {
        match $backend {
            AnyBackend::Html => {
                let $gen = Html;
                $body
            }
            #[cfg(feature = "maud")]
            AnyBackend::Maud => {
                let $gen = crate::maud::Maud;
                $body
            }
            #[cfg(feature = "maud")]
            AnyBackend::TypedMaud => {
                let $gen = crate::maud::TypedMaud;
                $body
            }
            #[cfg(feature = "leptos")]
            AnyBackend::Leptos => {
                let $gen = crate::leptos::Leptos;
                $body
            }
            #[cfg(feature = "dioxus")]
            AnyBackend::Dioxus => {
                let $gen = crate::dioxus::Dioxus;
                $body
            }
            #[cfg(all(test, feature = "pretty"))]
            AnyBackend::InvalidRender => {
                let $gen = InvalidRender;
                $body
            }
        }
    };
}

impl AnyBackend {
    pub(crate) const fn of<B: Backend>(_backend: &B) -> Self {
        B::KIND.0
    }

    pub(crate) const fn name(self) -> &'static str {
        dispatch_type!(self, B => B::NAME)
    }

    pub(crate) const fn header_note(self) -> &'static str {
        dispatch_type!(self, B => B::NOTE)
    }

    pub(crate) fn content(self) -> Content {
        dispatch!(self, b => b.content())
    }

    pub(crate) const fn interop(self) -> Interop {
        dispatch_type!(self, B => B::INTEROP)
    }

    pub(crate) const fn scripts(self) -> Scripts {
        dispatch_type!(self, B => B::SCRIPTS)
    }

    pub(crate) const fn setters(self) -> Setters {
        dispatch_type!(self, B => B::SETTERS)
    }

    pub(crate) fn reserved_type_names(self, struct_base: &str) -> Vec<String> {
        let suffixes = dispatch_type!(self, B => B::RESERVED_SUFFIXES);
        suffixes.iter().map(|suffix| format!("{struct_base}{suffix}")).collect()
    }

    pub(crate) const fn reserved_field_names(self) -> &'static [&'static str] {
        dispatch_type!(self, B => B::RESERVED_FIELDS)
    }

    pub(crate) const fn reserved_prelude_types(self) -> &'static [&'static str] {
        dispatch_type!(self, B => B::RESERVED_PRELUDE_TYPES)
    }

    pub(crate) fn reserved_component_types(self, elements: &[Element]) -> Vec<&'static str> {
        dispatch!(self, b => b.reserved_component_types(elements))
    }

    fn unsupported(self, element: &Element) -> Vec<Unsupported> {
        dispatch!(self, b => b.unsupported(element))
    }

    pub(crate) fn diagnostics(self, elements: &[Element]) -> Vec<Diagnostic> {
        let name = self.name();
        elements
            .iter()
            .flat_map(|e| unsupported_diagnostics(name, e, self.unsupported(e)))
            .collect()
    }

    pub(crate) fn element_items(self, name: &Ident) -> TokenStream {
        dispatch!(self, b => b.element_items(name))
    }

    pub(crate) fn module_items(self, module: &ModuleCode<'_>) -> BackendOutput {
        dispatch!(self, b => b.module_items(module))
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

#[derive(Debug)]
#[cfg_attr(not(feature = "maud"), derive(Clone, Copy))]
pub(crate) enum Content {
    Html,
    #[cfg(feature = "maud")]
    Foreign {
        ty: TokenStream,
        param: TokenStream,
        write: TokenStream,
        convert: fn(&Ident) -> TokenStream,
        equality: Equality,
    },
}

#[cfg(feature = "maud")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Equality {
    Comparable,
    NotComparable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Interop {
    ServerOnly,
    ClientReaders,
}

/// Indicates whether selection must include dependencies for per-tag scripts.
///
/// # Examples
///
/// ```
/// use sofi_codegen::{Html, engine::Scripts};
/// assert_eq!(Scripts::for_backend(&Html), Scripts::Included);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scripts {
    /// `MODULE`, `DEPENDENCIES`, `module_imports` and `script_tags`.
    Included,
    /// None of them.
    Omitted,
}

impl Scripts {
    /// Returns the script requirements of `backend` for an import-map loader.
    ///
    /// # Examples
    ///
    /// ```
    /// use sofi_codegen::{Html, engine::Scripts};
    /// let scripts = Scripts::for_backend(&Html);
    /// ```
    #[must_use]
    pub fn for_backend(backend: &impl Backend) -> Self {
        AnyBackend::of(backend).scripts()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Setters {
    Included,
    Omitted,
}

/// Generates elements whose `Display` implementation writes HTML.
///
/// # Examples
///
/// ```
/// # use sofi_codegen::engine::PreparedModule;
/// let output = PreparedModule::new("kit.json", &[]).emit(&sofi_codegen::Html)?;
/// # Ok::<(), sofi_types::codegen::Error>(())
/// ```
#[derive(Debug, Clone, Copy, Default)]
pub struct Html;

impl Generator for Html {
    const NAME: &'static str = "html";
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum WriterHelper {
    JsonString,
    JsonNumber,
    Globals,
    Escaped,
    JsNumber,
}

/// Module-level runtime helpers a component inside `pub mod components` can require.
#[cfg(any(all(test, feature = "pretty"), feature = "leptos", feature = "dioxus"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum ComponentSupport {
    /// `use super::*;` importing parent types and root helpers.
    ParentImport,
    /// `mounted_ref` wiring `on_ref` callbacks to mounted elements.
    #[cfg(any(test, feature = "leptos"))]
    MountedRef,
    /// `changed_value` and `write_value` synchronizing `bind_value` signals.
    #[cfg(any(feature = "leptos", feature = "dioxus"))]
    ValueBinding,
    /// `Listeners`, `use_listeners`, and `listen` attaching DOM event listeners.
    #[cfg(feature = "dioxus")]
    EventListeners,
    /// `SentProperties` and `set_properties` syncing JS properties on mount/render.
    #[cfg(feature = "dioxus")]
    SyncedProperties,
}

/// What enables one member inside `pub mod components` under `Gating::PerFeature`.
#[cfg(any(all(test, feature = "pretty"), feature = "leptos", feature = "dioxus"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ComponentRole {
    /// Prelude imports needed by every component in the module.
    #[cfg(any(feature = "leptos", feature = "dioxus"))]
    Prelude,
    /// A support item needed only by components recording that [`ComponentSupport`].
    Support(ComponentSupport),
    /// The component generated for element `usize`.
    Component(usize),
}

/// One top-level item inside `pub mod components` paired with its role.
#[derive(Debug)]
#[cfg(any(feature = "leptos", feature = "dioxus"))]
pub(crate) struct ComponentItem {
    pub(crate) role: ComponentRole,
    pub(crate) tokens: TokenStream,
}

/// Structured IR for `pub mod components` carrying exact per-element support provenance.
#[cfg(any(feature = "leptos", feature = "dioxus"))]
#[derive(Debug, Default)]
pub(crate) struct ComponentModule {
    /// Doc comment for `pub mod components`.
    pub(crate) doc: &'static str,
    /// Members of `pub mod components`, in emission order.
    pub(crate) members: Vec<ComponentItem>,
    /// Support provenance recorded per element index.
    pub(crate) element_support: Vec<BTreeSet<ComponentSupport>>,
}

/// Send+Sync provenance plan retained until the module is split.
#[cfg(any(all(test, feature = "pretty"), feature = "leptos", feature = "dioxus"))]
#[derive(Debug, Default)]
pub(crate) struct ComponentPlan {
    pub(crate) element_support: Vec<BTreeSet<ComponentSupport>>,
    pub(crate) member_roles: Vec<ComponentRole>,
}

#[cfg(any(feature = "leptos", feature = "dioxus"))]
impl ComponentModule {
    /// Builds `pub mod components` tokens together with its [`ComponentPlan`].
    pub(crate) fn into_tokens_and_plan(self) -> (TokenStream, ComponentPlan) {
        let doc = self.doc;
        let member_tokens = self.members.iter().map(|member| &member.tokens);
        let tokens = quote! {
            #[doc = #doc]
            pub mod components {
                #(#member_tokens)*
            }
        };
        let member_roles = self.members.into_iter().map(|member| member.role).collect();
        (tokens, ComponentPlan { element_support: self.element_support, member_roles })
    }
}

#[derive(Debug, Default)]
pub(crate) struct BackendOutput {
    pub(crate) tokens: TokenStream,
    pub(crate) items: Vec<TokenStream>,
    pub(crate) helpers: BTreeSet<WriterHelper>,
    #[cfg(any(feature = "leptos", feature = "dioxus"))]
    pub(crate) component_module: Option<ComponentModule>,
    pub(crate) bodies: Bodies,
}

/// Output of one generated component together with its direct support provenance.
#[cfg(any(feature = "leptos", feature = "dioxus"))]
#[derive(Debug, Default)]
pub(crate) struct ComponentOutput {
    pub(crate) tokens: TokenStream,
    pub(crate) helpers: BTreeSet<WriterHelper>,
    pub(crate) bodies: Bodies,
    pub(crate) support: BTreeSet<ComponentSupport>,
}

/// All rendered components of a module with accumulated helpers, bodies, and provenance.
#[cfg(any(feature = "leptos", feature = "dioxus"))]
#[derive(Debug, Default)]
pub(crate) struct RenderedComponents {
    pub(crate) members: Vec<ComponentItem>,
    pub(crate) element_support: Vec<BTreeSet<ComponentSupport>>,
    pub(crate) helpers: BTreeSet<WriterHelper>,
    pub(crate) bodies: Bodies,
}

#[cfg(any(feature = "leptos", feature = "dioxus"))]
fn prelude_member(statement: &str) -> Option<ComponentItem> {
    let tokens: TokenStream = statement.parse().ok()?;
    Some(ComponentItem { role: ComponentRole::Prelude, tokens })
}

#[cfg(any(feature = "leptos", feature = "dioxus"))]
impl RenderedComponents {
    pub(crate) fn has_support(&self, support: ComponentSupport) -> bool {
        self.element_support.iter().any(|required| required.contains(&support))
    }

    pub(crate) fn prelude_members<'a>(
        prelude: &'a [&'a str],
    ) -> impl Iterator<Item = ComponentItem> + 'a {
        prelude.iter().filter_map(|stmt| prelude_member(stmt))
    }

    pub(crate) fn support_member(support: ComponentSupport, tokens: TokenStream) -> ComponentItem {
        ComponentItem { role: ComponentRole::Support(support), tokens }
    }
}

#[cfg(any(feature = "leptos", feature = "dioxus"))]
fn collect_components(outputs: impl Iterator<Item = ComponentOutput>) -> RenderedComponents {
    let (members, element_support, shared): (_, _, Vec<_>) = outputs
        .enumerate()
        .map(|(index, output)| {
            let role = ComponentRole::Component(index);
            let member = ComponentItem { role, tokens: output.tokens };
            (member, output.support, (output.helpers, output.bodies))
        })
        .collect();
    let helpers = shared.iter().flat_map(|(called, _)| called.iter().copied()).collect();
    let bodies =
        shared.into_iter().map(|(_, bodies)| bodies).fold(Bodies::default(), Bodies::merge);
    RenderedComponents { members, element_support, helpers, bodies }
}

/// Whether an element has the default slot, which becomes its children.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Children {
    /// The element renders what is put between its tags.
    Default,
    /// The element has no default slot.
    Absent,
}

/// An attribute of an element and the field of the element struct it became.
#[derive(Debug, Clone, Copy)]
pub(crate) struct FieldCode<'a> {
    /// The field name.
    pub(crate) ident: &'a Ident,
    /// The field's Rust type, without `Option`.
    pub(crate) ty: &'a TokenStream,
    /// The attribute the field holds.
    pub(crate) attribute: &'a Attribute,
}

/// An element and the Rust code core generated for it so far.
#[derive(Debug)]
pub(crate) struct ElementCode<'a> {
    /// Global setters excluded from this element's typed Maud schema.
    #[cfg(feature = "maud")]
    pub(crate) global_schema: &'a TokenStream,
    /// The element in the model.
    pub(crate) element: &'a Element,
    /// The name of its struct.
    pub(crate) struct_name: &'a Ident,
    /// Its DOM handle type on a client backend.
    pub(crate) ref_name: Option<&'a Ident>,
    /// Its attribute fields, in attribute order.
    #[cfg(any(feature = "maud", feature = "leptos", feature = "dioxus"))]
    pub(crate) fields: Vec<FieldCode<'a>>,
    /// Whether it has children.
    #[cfg(any(feature = "maud", feature = "leptos", feature = "dioxus"))]
    pub(crate) children: Children,
    /// The field names the struct took before its slots and global
    /// attributes: `children`, the names the backend reserves, then the
    /// attributes. Take a backend's own prop names from a clone, so they never
    /// rename a slot or a global.
    #[cfg(feature = "dioxus")]
    pub(crate) field_names: &'a Names,
}

/// Whether `__sofi_schema` emits `__sofi_import_markup!()` or a generated type owns `Markup`.
#[cfg(feature = "maud")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MarkupImport {
    Emit,
    Shadowed,
}

/// Every element of the module being generated.
#[derive(Debug)]
pub(crate) struct ModuleCode<'a> {
    /// Allocated parent type names, excluding reserved prelude names.
    #[cfg(any(feature = "leptos", feature = "dioxus"))]
    pub(crate) parent_types: BTreeSet<&'a str>,
    /// The elements, in module order.
    pub(crate) elements: &'a [ElementCode<'a>],
    /// Whether `Markup` needs to be imported or a generated type already owns the name.
    #[cfg(feature = "maud")]
    pub(crate) markup_import: MarkupImport,
    /// The tag enum used by Maud script helpers, when generated.
    #[cfg(feature = "maud")]
    pub(crate) tag: Option<&'a Ident>,
    /// The bundled module entry, independent of per-tag import map helpers.
    #[cfg(feature = "maud")]
    pub(crate) bundle_url: Option<&'a str>,
    /// Public stylesheet URLs rendered alongside `bundle_head_markup`.
    #[cfg(feature = "maud")]
    pub(crate) stylesheets: &'a [String],
    #[cfg(feature = "maud")]
    pub(crate) data_attributes: Option<&'a BTreeSet<DataAttributeName>>,
}

#[cfg(any(feature = "leptos", feature = "dioxus"))]
fn needs_parent_import(
    fields: &[FieldCode<'_>],
    helpers: &BTreeSet<WriterHelper>,
    parent_types: &BTreeSet<&str>,
) -> bool {
    !helpers.is_empty()
        || fields
            .iter()
            .flat_map(|field| files::identifiers(field.ty.clone()))
            .any(|name| parent_types.contains(name.as_str()))
}

#[cfg(any(feature = "leptos", feature = "dioxus"))]
fn render_component(
    code: &ElementCode<'_>,
    parent_types: &BTreeSet<&str>,
    accepts: fn(&str) -> bool,
    render: fn(&ElementCode<'_>) -> ComponentOutput,
) -> ComponentOutput {
    let fields: Vec<_> =
        code.fields.iter().filter(|field| accepts(&field.attribute.name)).copied().collect();
    let filtered = ElementCode { fields, ..*code };
    let mut rendered = render(&filtered);
    if needs_parent_import(&filtered.fields, &rendered.helpers, parent_types) {
        rendered.support = &rendered.support | &BTreeSet::from([ComponentSupport::ParentImport]);
    }
    rendered
}

#[cfg(any(feature = "leptos", feature = "dioxus"))]
impl ModuleCode<'_> {
    /// Renders components and records exact support provenance per element.
    pub(crate) fn components(
        &self,
        accepts: fn(&str) -> bool,
        render: fn(&ElementCode<'_>) -> ComponentOutput,
    ) -> RenderedComponents {
        collect_components(
            self.elements
                .iter()
                .map(|code| render_component(code, &self.parent_types, accepts, render)),
        )
    }
}

#[must_use]
#[cfg(any(feature = "leptos", feature = "dioxus"))]
pub(crate) fn accepts_tag(
    tag: &str,
    parse_ident: fn(syn::parse::ParseStream<'_>) -> syn::Result<Ident>,
) -> bool {
    tag.is_ascii() && tag.split('-').all(|part| parse_ident.parse_str(part).is_ok())
}

#[cfg(any(feature = "leptos", feature = "dioxus"))]
pub(crate) fn attribute_value(
    kind: &ValueKind,
    field: Option<&Ident>,
) -> (TokenStream, BTreeSet<WriterHelper>) {
    match (kind.markup_format(), field) {
        (AttributeFormat::Flag, Some(f)) => {
            (quote! { #f.filter(|on| *on).map(|_| "") }, BTreeSet::new())
        }
        (AttributeFormat::Flag, None) => (quote! { value.then(String::new) }, BTreeSet::new()),
        (AttributeFormat::Text, Some(f)) => (quote! { #f }, BTreeSet::new()),
        (AttributeFormat::Text, None) => (quote! { Some(value) }, BTreeSet::new()),
        (AttributeFormat::Number, Some(f)) => {
            (quote! { #f.map(self::js_number) }, BTreeSet::from([WriterHelper::JsNumber]))
        }
        (AttributeFormat::Number, None) => {
            (quote! { Some(self::js_number(value)) }, BTreeSet::from([WriterHelper::JsNumber]))
        }
        (AttributeFormat::Json(shape), Some(f)) => {
            let BackendOutput { tokens: json, helpers, .. } =
                json::expression(shape, &format_ident!("value"));
            (quote! { #f.as_ref().map(|value| #json) }, helpers)
        }
        (AttributeFormat::Json(shape), None) => {
            let BackendOutput { tokens: json, helpers, .. } =
                json::expression(shape, &format_ident!("value"));
            (quote! { let value = &value; Some(#json) }, helpers)
        }
        (AttributeFormat::Open, Some(f)) => {
            (quote! { #f.as_ref().map(ToString::to_string) }, BTreeSet::new())
        }
        (AttributeFormat::Open, None) => (quote! { Some(value.to_string()) }, BTreeSet::new()),
        (AttributeFormat::Literals, Some(f)) => {
            (quote! { #f.as_ref().map(|value| value.as_str().to_owned()) }, BTreeSet::new())
        }
        (AttributeFormat::Literals, None) => {
            (quote! { Some(value.as_str().to_owned()) }, BTreeSet::new())
        }
    }
}

#[cfg(any(feature = "leptos", feature = "dioxus"))]
pub(crate) fn allocate_named_slots(
    element: &Element,
    taken: Names,
    (prop_type, prop_attr): (&TokenStream, Option<&TokenStream>),
    render: fn(&Ident, &str) -> String,
) -> (Names, Vec<TokenStream>, Vec<String>) {
    let (taken, slots) = taken.allocate(element.named_slots(), |taken, (slot, description)| {
        let prop = ident::slot_name(taken, slot);
        let markup = taken.fresh_field(&format!("{prop}_markup"));
        let prop = ident::field(&prop);
        let doc = docs::description(description);
        let note = format!(
            " Wraps the content in a `<span slot={:?} style=\"display:contents\">`.",
            docs::code(slot)
        );
        let decl = quote! {
            #doc
            #[doc = #note]
            #prop_attr
            #prop: Option<#prop_type>,
            #doc
            #[doc = #note]
            #prop_attr
            #markup: Option<#prop_type>,
        };
        (decl, [render(&prop, slot), render(&markup, slot)].join("\n"))
    });
    let (props, renders) = slots.into_iter().unzip();
    (taken, props, renders)
}

#[cfg(feature = "maud")]
pub(crate) fn script_markup_helpers(
    tag: &Ident,
    label: &str,
    (owned_ty, static_ty, wrap): (&TokenStream, &TokenStream, &TokenStream),
    import_map_expr: &TokenStream,
) -> TokenStream {
    let doc = |fn_name| format!(" [`{fn_name}`] {label}.");
    let script_doc = doc("script_tags");
    let import_doc = doc("import_map");
    let preload_doc = doc("preload_tags");
    let head_doc = doc("head_tags");
    let page_doc = format!(" [`render_page`] with its head tags {label}.");
    quote! {
        #[doc = #script_doc]
        #[must_use]
        pub fn script_tags_markup(tags: &[#tag]) -> #owned_ty {
            #wrap(script_tags(tags))
        }

        #[doc = #import_doc]
        #[must_use]
        pub fn import_map_markup() -> #static_ty {
            #wrap(#import_map_expr)
        }

        #[doc = #preload_doc]
        #[must_use]
        pub fn preload_tags_markup(tags: &[#tag]) -> #owned_ty {
            #wrap(preload_tags(tags))
        }

        #[doc = #head_doc]
        #[must_use]
        pub fn head_markup(tags: &[#tag]) -> #owned_ty {
            #wrap(head_tags(tags))
        }

        #[doc = #page_doc]
        #[must_use]
        pub fn render_page_markup<R>(render: impl FnOnce() -> R) -> (R, #owned_ty) {
            let (out, head) = render_page(render);
            (out, #wrap(head))
        }
    }
}

#[cfg(test)]
mod tests {
    #[cfg(any(feature = "leptos", feature = "dioxus"))]
    use std::collections::BTreeSet;

    #[cfg(any(feature = "leptos", feature = "dioxus"))]
    use quote::quote;

    use crate::backend::{Backend, Html};
    #[cfg(any(feature = "leptos", feature = "dioxus"))]
    use crate::backend::{
        ComponentOutput, ComponentRole, ComponentSupport, WriterHelper, collect_components,
    };

    #[cfg(any(feature = "leptos", feature = "dioxus"))]
    #[test]
    fn shared_helpers_do_not_leak_into_unrelated_components() {
        let parent = ComponentSupport::ParentImport;
        let binding = ComponentSupport::ValueBinding;
        let outputs = [
            ComponentOutput {
                tokens: quote!(first),
                helpers: BTreeSet::from([WriterHelper::Escaped]),
                support: BTreeSet::from([parent]),
                ..ComponentOutput::default()
            },
            ComponentOutput { tokens: quote!(second), ..ComponentOutput::default() },
            ComponentOutput {
                tokens: quote!(third),
                helpers: BTreeSet::from([WriterHelper::Escaped, WriterHelper::JsNumber]),
                support: BTreeSet::from([parent, binding]),
                ..ComponentOutput::default()
            },
        ];
        let components = collect_components(outputs.into_iter());
        assert_eq!(
            components.helpers,
            BTreeSet::from([WriterHelper::Escaped, WriterHelper::JsNumber])
        );
        assert!(components.has_support(parent));
        assert!(components.has_support(binding));
        assert_eq!(
            components.element_support,
            [BTreeSet::from([parent]), BTreeSet::new(), BTreeSet::from([parent, binding])]
        );
        let actual =
            components.members.iter().map(|member| (member.role, member.tokens.to_string()));
        let expected = ["first", "second", "third"]
            .into_iter()
            .enumerate()
            .map(|(index, token)| (ComponentRole::Component(index), token.to_owned()));
        assert!(actual.eq(expected));
    }

    fn obeys_name_law<B: Backend>() -> bool {
        let name = B::KIND.0.name();
        !name.is_empty() && name.bytes().all(|byte| byte.is_ascii_lowercase())
    }

    #[test]
    fn built_in_backends_obey_the_name_law() {
        assert!(obeys_name_law::<Html>());
        #[cfg(feature = "maud")]
        assert!(obeys_name_law::<crate::maud::Maud>());
        #[cfg(feature = "maud")]
        assert!(obeys_name_law::<crate::maud::TypedMaud>());
        #[cfg(feature = "leptos")]
        assert!(obeys_name_law::<crate::leptos::Leptos>());
        #[cfg(feature = "dioxus")]
        assert!(obeys_name_law::<crate::dioxus::Dioxus>());
    }
}

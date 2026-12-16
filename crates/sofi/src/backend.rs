//! The sealed backend marker and the generator hooks for built-in backends.

use std::{collections::BTreeSet, fmt};

use proc_macro2::{Ident, TokenStream};

use crate::Diagnostic;
#[cfg(feature = "leptos")]
pub(crate) use crate::codegen::PropertyStorage;
#[cfg(any(test, feature = "leptos", feature = "dioxus"))]
use crate::model::JsonShape;
pub(crate) use crate::{
    Unsupported,
    codegen::{Bodies, Names},
    model::{Attribute, Element},
};
#[cfg(any(feature = "leptos", feature = "dioxus"))]
pub(crate) use crate::{
    codegen::{
        docs as doc_attributes, field_base, field_ident, indent_lines, markup_children,
        markup_expr, property_type_of, slot_base,
    },
    model::{Access, AttributeFormat, JsPropertyType, Nullish, ValueKind},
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
    use quote::quote;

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
    use quote::quote;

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
    use quote::quote;

    let (kind, nullish) = match ty {
        JsPropertyType::Modelled(vt) => (&vt.kind, vt.nullish),
        JsPropertyType::OnlyNullish { allowed, fallback: Some(fb) } => {
            (&fb.kind, allowed.union(fb.nullish))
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
    use quote::quote;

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
        quote::quote! {
            fn changed_value(event: &web_sys::Event, current: &wasm_bindgen::JsValue) -> Option<wasm_bindgen::JsValue> {
                let host = event.current_target()?;
                let value = js_sys::Reflect::get(&host, &wasm_bindgen::JsValue::from_str("value")).ok()?;
                (!js_sys::Object::is(&value, current)).then_some(value)
            }
        },
        quote::quote! {
            fn write_value(host: &web_sys::Element, value: &wasm_bindgen::JsValue) {
                let key = wasm_bindgen::JsValue::from_str("value");
                if js_sys::Reflect::get(host, &key).is_ok_and(|old| !js_sys::Object::is(&old, value)) {
                    let _ = js_sys::Reflect::set(host, &key, value);
                }
            }
        },
    ]
}

/// Selects the output of [`Elements`](crate::Elements).
///
/// This trait is sealed. [`Html`] is always available. The `maud`, `leptos`,
/// and `dioxus` features enable `sofi::maud::Maud`, `sofi::leptos::Leptos`,
/// and `sofi::dioxus::Dioxus`, respectively.
///
/// # Examples
///
/// ```
/// let elements = sofi::Elements::<sofi::Html>::new("custom-elements.json");
/// ```
///
/// A downstream type cannot implement this trait.
///
/// ```compile_fail,E0277
/// #[derive(Debug, Default)]
/// struct Plain;
///
/// impl sofi::Backend for Plain {}
/// ```
///
/// The generator hooks are private.
///
/// ```compile_fail,E0599
/// fn content<B: sofi::Backend>(backend: B) {
///     let _ = backend.content();
/// }
/// ```
pub trait Backend: sealed::Sealed + Send + Sync + fmt::Debug {}

impl<B: Generator + Send + Sync + fmt::Debug> Backend for B {}

mod sealed {
    use super::{
        BackendOutput, Content, Element, ElementCode, Generator, Interop, ModuleCode, Scripts,
        Setters, Unsupported,
    };

    /// Only built-in generators supply the private hooks used by the emitter.
    pub trait Sealed: Sized {
        /// The generator's options and operations, opaque outside this module's parent.
        const HOOKS: Hooks<Self>;
    }

    /// Keeps private generator types out of the public marker's interface.
    #[derive(Debug)]
    pub struct Hooks<B> {
        pub(super) name: &'static str,
        pub(super) note: &'static str,
        pub(super) interop: Interop,
        pub(super) scripts: Scripts,
        pub(super) setters: Setters,
        pub(super) reserved_suffixes: &'static [&'static str],
        pub(super) reserved_fields: &'static [&'static str],
        pub(super) reserved_prelude_types: &'static [&'static str],
        pub(super) reserved_component_types: fn(&B, &[Element]) -> Vec<&'static str>,
        pub(super) content: fn(&B) -> Content,
        pub(super) unsupported: fn(&B, &Element) -> Vec<Unsupported>,
        pub(super) element_items: fn(&B, &ElementCode<'_>) -> BackendOutput,
        pub(super) module_items: fn(&B, &ModuleCode<'_>) -> BackendOutput,
    }

    impl<B: Generator> Sealed for B {
        const HOOKS: Hooks<Self> = Hooks {
            name: B::NAME,
            note: B::NOTE,
            interop: B::INTEROP,
            scripts: B::SCRIPTS,
            setters: B::SETTERS,
            reserved_suffixes: B::RESERVED_SUFFIXES,
            reserved_fields: B::RESERVED_FIELDS,
            reserved_prelude_types: B::RESERVED_PRELUDE_TYPES,
            reserved_component_types: B::reserved_component_types,
            content: B::content,
            unsupported: B::unsupported,
            element_items: B::element_items,
            module_items: B::module_items,
        };
    }
}

/// Supplies the built-in backend's code and options to the emitter.
pub(crate) trait Generator {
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
    /// Prelude statements emitted at the top of `pub mod components`.
    #[cfg(any(feature = "leptos", feature = "dioxus"))]
    const COMPONENT_PRELUDE: &'static [&'static str] = &[];
    /// Type names brought into scope by the component prelude that
    /// shortened element struct names must avoid.
    const RESERVED_PRELUDE_TYPES: &'static [&'static str] = &[];

    /// Helper type names emitted in `pub mod components` for `elements` that
    /// top-level structs must not collide with.
    fn reserved_component_types(&self, _elements: &[Element]) -> Vec<&'static str> {
        Vec::new()
    }

    /// The type of element children and named slots, and how `Display` writes
    /// it.
    fn content(&self) -> Content {
        Content::Html
    }

    /// What this backend's markup cannot express of `element` (a tag or names
    /// it rejects). Core adds the tag and [`Generator::NAME`] to make the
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
    /// [`Generator::NAME`].
    fn name(&self) -> &'static str;
    /// [`Generator::NOTE`].
    fn header_note(&self) -> &'static str;
    /// [`Generator::content`].
    fn content(&self) -> Content;
    /// [`Generator::INTEROP`].
    fn interop(&self) -> Interop;
    /// [`Generator::SCRIPTS`].
    fn scripts(&self) -> Scripts;
    /// [`Generator::SETTERS`].
    fn setters(&self) -> Setters;
    /// `struct_base` followed by each of [`Generator::RESERVED_SUFFIXES`].
    fn reserved_type_names(&self, struct_base: &str) -> Vec<String>;
    /// [`Generator::RESERVED_FIELDS`].
    fn reserved_field_names(&self) -> &'static [&'static str];
    /// [`Generator::RESERVED_PRELUDE_TYPES`].
    fn reserved_prelude_types(&self) -> &'static [&'static str];
    /// [`Generator::reserved_component_types`].
    fn reserved_component_types(&self, elements: &[Element]) -> Vec<&'static str>;
    /// The [`Diagnostic::Unsupported`] of every element, from
    /// [`Generator::unsupported`].
    fn diagnostics(&self, elements: &[Element]) -> Vec<Diagnostic>;
    /// [`Generator::element_items`].
    fn element_items(&self, element: &ElementCode<'_>) -> BackendOutput;
    /// [`Generator::module_items`].
    fn module_items(&self, module: &ModuleCode<'_>) -> BackendOutput;
}

impl<B: Backend> Erased for B {
    fn name(&self) -> &'static str {
        B::HOOKS.name
    }

    fn header_note(&self) -> &'static str {
        B::HOOKS.note
    }

    fn content(&self) -> Content {
        (B::HOOKS.content)(self)
    }

    fn interop(&self) -> Interop {
        B::HOOKS.interop
    }

    fn scripts(&self) -> Scripts {
        B::HOOKS.scripts
    }
    fn setters(&self) -> Setters {
        B::HOOKS.setters
    }

    fn reserved_type_names(&self, struct_base: &str) -> Vec<String> {
        B::HOOKS.reserved_suffixes.iter().map(|suffix| format!("{struct_base}{suffix}")).collect()
    }

    fn reserved_field_names(&self) -> &'static [&'static str] {
        B::HOOKS.reserved_fields
    }

    fn reserved_prelude_types(&self) -> &'static [&'static str] {
        B::HOOKS.reserved_prelude_types
    }

    fn reserved_component_types(&self, elements: &[Element]) -> Vec<&'static str> {
        (B::HOOKS.reserved_component_types)(self, elements)
    }

    fn diagnostics(&self, elements: &[Element]) -> Vec<Diagnostic> {
        let name = B::HOOKS.name;
        let unsupported = B::HOOKS.unsupported;
        elements
            .iter()
            .flat_map(|e| unsupported_diagnostics(name, e, unsupported(self, e)))
            .collect()
    }

    fn element_items(&self, element: &ElementCode<'_>) -> BackendOutput {
        (B::HOOKS.element_items)(self, element)
    }

    fn module_items(&self, module: &ModuleCode<'_>) -> BackendOutput {
        (B::HOOKS.module_items)(self, module)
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
pub(crate) enum Content {
    /// The generated `Html { Text, Raw }` enum; it escapes `Text`.
    Html,
    /// A type of the port's framework.
    #[cfg_attr(
        not(feature = "maud"),
        expect(dead_code, reason = "only Maud supplies a foreign content type")
    )]
    Foreign {
        /// The type, as written in the struct.
        ty: TokenStream,
        /// The parameter type in `children` and `<slot>_markup` setters.
        param: TokenStream,
        /// Statements writing the reference `value` to the formatter `f`.
        write: TokenStream,
        /// Converts a setter parameter identifier into `ty`.
        convert: fn(&Ident) -> TokenStream,
        /// Whether the type has `PartialEq`.
        equality: Equality,
    },
}

/// Whether a [`Content::Foreign`] type has `PartialEq`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Equality {
    /// It does.
    Comparable,
    /// It does not, so element structs with content do not derive it either.
    #[cfg(feature = "maud")]
    NotComparable,
}

/// Whether generated types read themselves from JS.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Interop {
    /// No readers.
    ServerOnly,
    /// `from_js` on types and `from_event` on event details.
    ClientReaders,
}

/// Whether the script helpers are generated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Scripts {
    /// `MODULE`, `DEPENDENCIES`, `module_imports` and `script_tags`.
    Included,
    /// None of them.
    Omitted,
}

/// Whether element structs get `new()` and setters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Setters {
    /// `new()`, one setter per field and the `__sofi_globals!` macro.
    Included,
    /// None of them; the fields are `pub`.
    Omitted,
}

/// Generates elements whose `Display` implementation writes HTML.
///
/// # Examples
///
/// ```
/// let elements = sofi::Elements::<sofi::Html>::new("custom-elements.json");
/// ```
#[derive(Debug, Clone, Copy, Default)]
pub struct Html;

impl Generator for Html {
    const NAME: &'static str = "html";
}

/// A runtime function core generates once, when some emitted code calls it.
/// A port that calls one reports it in [`BackendOutput::helpers`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Helper {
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

/// Module-level runtime helpers a component inside `pub mod components` can require.
#[cfg(feature = "pretty")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum RuntimeHelper {
    /// `use super::*;` importing parent types and root helpers.
    #[cfg(any(test, feature = "leptos", feature = "dioxus"))]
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
#[cfg(feature = "pretty")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ComponentMemberRole {
    /// Prelude imports needed by every component in the module.
    #[cfg_attr(
        not(any(feature = "leptos", feature = "dioxus")),
        expect(dead_code, reason = "only client backends emit a components module")
    )]
    Prelude,
    /// A support item needed only by components recording that [`RuntimeHelper`].
    #[cfg_attr(
        not(any(all(test, feature = "pretty"), feature = "leptos", feature = "dioxus")),
        expect(dead_code, reason = "only client backends emit a components module")
    )]
    Support(RuntimeHelper),
    /// The component generated for element `usize`.
    #[cfg_attr(
        not(any(all(test, feature = "pretty"), feature = "leptos", feature = "dioxus")),
        expect(dead_code, reason = "only client backends emit a components module")
    )]
    Component(usize),
}

/// One top-level item inside `pub mod components` paired with its role.
#[derive(Debug)]
#[cfg(any(feature = "leptos", feature = "dioxus"))]
pub(crate) struct ComponentMemberIr {
    pub(crate) role: ComponentMemberRole,
    pub(crate) tokens: TokenStream,
}

/// Structured IR for `pub mod components` carrying exact per-element support provenance.
#[cfg(feature = "pretty")]
#[derive(Debug, Default)]
pub(crate) struct ComponentModule {
    /// Doc comment for `pub mod components`.
    #[cfg(any(feature = "leptos", feature = "dioxus"))]
    pub(crate) doc: &'static str,
    /// Members of `pub mod components`, in emission order.
    #[cfg(any(feature = "leptos", feature = "dioxus"))]
    pub(crate) members: Vec<ComponentMemberIr>,
    /// Support provenance recorded per element index.
    pub(crate) element_support: Vec<BTreeSet<RuntimeHelper>>,
}

/// Send+Sync provenance plan retained by [`ModuleSource`](crate::codegen::ModuleSource).
#[cfg(feature = "pretty")]
#[derive(Debug, Default)]
pub(crate) struct ComponentModulePlan {
    pub(crate) element_support: Vec<BTreeSet<RuntimeHelper>>,
    pub(crate) member_roles: Vec<ComponentMemberRole>,
}

#[cfg(any(feature = "leptos", feature = "dioxus"))]
impl ComponentModule {
    /// Builds `pub mod components` tokens together with its [`ComponentModulePlan`].
    pub(crate) fn into_tokens_and_plan(self) -> (TokenStream, ComponentModulePlan) {
        let doc = self.doc;
        let member_tokens = self.members.iter().map(|member| &member.tokens);
        let tokens = quote::quote! {
            #[doc = #doc]
            pub mod components {
                #(#member_tokens)*
            }
        };
        let member_roles = self.members.into_iter().map(|member| member.role).collect();
        (tokens, ComponentModulePlan { element_support: self.element_support, member_roles })
    }
}

#[cfg(all(feature = "pretty", not(any(feature = "leptos", feature = "dioxus"))))]
impl ComponentModule {
    pub(crate) fn into_tokens_and_plan(self) -> (TokenStream, ComponentModulePlan) {
        (
            TokenStream::new(),
            ComponentModulePlan { element_support: self.element_support, member_roles: Vec::new() },
        )
    }
}

/// What a port emits: code, items for the file, the helpers the code calls,
/// an optional `components` module IR, and the markup bodies behind placeholders.
#[derive(Debug, Default)]
pub(crate) struct BackendOutput {
    /// The code itself.
    pub(crate) tokens: TokenStream,
    /// Items the code needs next to the generated types.
    pub(crate) items: Vec<TokenStream>,
    /// Helpers `tokens` and `items` call.
    pub(crate) helpers: BTreeSet<Helper>,
    /// The `components` module IR when the backend builds one.
    #[cfg(feature = "pretty")]
    pub(crate) component_module: Option<ComponentModule>,
    /// The `view!` and `rsx!` bodies behind the placeholders in `tokens`.
    pub(crate) bodies: Bodies,
}

/// Output of one generated component together with its direct support provenance.
#[cfg(any(feature = "leptos", feature = "dioxus"))]
#[derive(Debug, Default)]
pub(crate) struct ComponentOutput {
    pub(crate) tokens: TokenStream,
    pub(crate) helpers: BTreeSet<Helper>,
    pub(crate) bodies: Bodies,
    pub(crate) support: BTreeSet<RuntimeHelper>,
}

/// All rendered components of a module with accumulated helpers, bodies, and provenance.
#[cfg(any(feature = "leptos", feature = "dioxus"))]
#[derive(Debug, Default)]
pub(crate) struct RenderedComponents {
    pub(crate) members: Vec<ComponentMemberIr>,
    pub(crate) element_support: Vec<BTreeSet<RuntimeHelper>>,
    pub(crate) helpers: BTreeSet<Helper>,
    pub(crate) bodies: Bodies,
    used_support: BTreeSet<RuntimeHelper>,
}

#[cfg(any(feature = "leptos", feature = "dioxus"))]
fn prelude_member(stmt: &str) -> Option<ComponentMemberIr> {
    let tokens: TokenStream = stmt.parse().ok()?;
    Some(ComponentMemberIr { role: ComponentMemberRole::Prelude, tokens })
}

#[cfg(any(feature = "leptos", feature = "dioxus"))]
impl RenderedComponents {
    pub(crate) fn has_support(&self, support: RuntimeHelper) -> bool {
        self.used_support.contains(&support)
    }

    pub(crate) fn prelude_members<'a>(
        prelude: &'a [&'a str],
    ) -> impl Iterator<Item = ComponentMemberIr> + 'a {
        prelude.iter().filter_map(|stmt| prelude_member(stmt))
    }

    pub(crate) fn support_member(support: RuntimeHelper, tokens: TokenStream) -> ComponentMemberIr {
        ComponentMemberIr { role: ComponentMemberRole::Support(support), tokens }
    }

    fn collect(outputs: impl Iterator<Item = ComponentOutput>) -> Self {
        let mut result = Self::default();
        (result.members, result.element_support) =
            outputs.enumerate().map(|(index, output)| result.absorb(index, output)).unzip();
        result
    }

    fn absorb(
        &mut self,
        index: usize,
        output: ComponentOutput,
    ) -> (ComponentMemberIr, BTreeSet<RuntimeHelper>) {
        claim_all(&mut self.helpers, output.helpers);
        claim_all(&mut self.used_support, output.support.iter().copied());
        self.bodies = std::mem::take(&mut self.bodies).merge(output.bodies);
        let member = ComponentMemberIr {
            role: ComponentMemberRole::Component(index),
            tokens: output.tokens,
        };
        (member, output.support)
    }
}

#[cfg(any(feature = "leptos", feature = "dioxus"))]
fn claim_all<T: Ord>(target: &mut BTreeSet<T>, items: impl IntoIterator<Item = T>) {
    for item in items {
        crate::claim(target, item);
    }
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
#[cfg_attr(
    not(feature = "dioxus"),
    expect(dead_code, reason = "only Dioxus reads every field of the shared attribute view")
)]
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
#[cfg_attr(
    not(feature = "dioxus"),
    expect(dead_code, reason = "only Dioxus reads every field of the shared element view")
)]
pub(crate) struct ElementCode<'a> {
    /// Global setters excluded from this element's typed Maud schema.
    #[cfg_attr(
        not(feature = "maud-macro"),
        expect(dead_code, reason = "only typed Maud consumes the schema")
    )]
    pub(crate) global_schema: &'a TokenStream,
    /// The element in the model.
    pub(crate) element: &'a Element,
    /// The name of its struct.
    pub(crate) struct_name: &'a Ident,
    /// Its DOM handle type on a client backend.
    pub(crate) ref_name: Option<&'a Ident>,
    /// Its attribute fields, in attribute order.
    pub(crate) fields: &'a [FieldCode<'a>],
    /// Whether it has children.
    pub(crate) children: Children,
    /// The field names the struct took before its slots and global
    /// attributes: `children`, the names the backend reserves, then the
    /// attributes. Take a port's own prop names from a clone, so they never
    /// rename a slot or a global.
    pub(crate) field_names: &'a Names,
}

/// Every element of the module being generated.
#[derive(Debug)]
pub(crate) struct ModuleCode<'a> {
    /// Allocated parent type names, excluding reserved prelude names.
    #[cfg(any(feature = "leptos", feature = "dioxus"))]
    pub(crate) parent_types: BTreeSet<&'a str>,
    /// The elements, in module order.
    #[cfg_attr(
        not(any(feature = "maud", feature = "leptos", feature = "dioxus")),
        expect(dead_code, reason = "only Maud and client backends read the shared module view")
    )]
    pub(crate) elements: &'a [ElementCode<'a>],
    /// The tag enum used by Maud/Askama script helpers, when generated.
    #[cfg_attr(
        not(any(feature = "maud", feature = "askama")),
        expect(dead_code, reason = "only Maud and Askama wrap the script helpers")
    )]
    pub(crate) tag: Option<&'a Ident>,
    /// The bundled module entry, independent of per-tag import map helpers.
    #[cfg_attr(not(feature = "maud"), expect(dead_code, reason = "only Maud emits a bundle head"))]
    pub(crate) bundle_url: Option<&'a str>,
    /// The generated `Html` enum, when emitted.
    #[cfg_attr(
        not(feature = "askama"),
        expect(dead_code, reason = "only Askama implements traits for Html")
    )]
    pub(crate) html: Option<&'a Ident>,
}

#[cfg(any(feature = "leptos", feature = "dioxus"))]
fn needs_parent_import(
    fields: &[FieldCode<'_>],
    helpers: &BTreeSet<Helper>,
    parent_types: &BTreeSet<&str>,
) -> bool {
    !helpers.is_empty()
        || fields
            .iter()
            .flat_map(|field| crate::codegen::idents(field.ty.clone()))
            .any(|name| parent_types.contains(name.as_str()))
}

#[cfg(any(feature = "leptos", feature = "dioxus"))]
fn render_element_component(
    code: &ElementCode<'_>,
    parent_types: &BTreeSet<&str>,
    accepts: fn(&str) -> bool,
    render: fn(&ElementCode<'_>) -> ComponentOutput,
) -> ComponentOutput {
    let fields: Vec<_> =
        code.fields.iter().filter(|field| accepts(&field.attribute.name)).copied().collect();
    let mut rendered = render(&ElementCode { fields: &fields, ..*code });
    if needs_parent_import(&fields, &rendered.helpers, parent_types) {
        crate::claim(&mut rendered.support, RuntimeHelper::ParentImport);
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
        RenderedComponents::collect(
            self.elements
                .iter()
                .map(|code| render_element_component(code, &self.parent_types, accepts, render)),
        )
    }
}

/// Checks whether each tag segment survives the markup macro's identifier parser verbatim.
#[must_use]
#[cfg(any(feature = "leptos", feature = "dioxus"))]
pub(crate) fn can_emit_markup_tag(
    tag: &str,
    parse_ident: fn(syn::parse::ParseStream<'_>) -> syn::Result<Ident>,
) -> bool {
    use syn::parse::Parser;

    tag.is_ascii() && tag.split('-').all(|part| parse_ident.parse_str(part).is_ok())
}

/// Statements appending the reference `value` of `shape` as JSON to the
/// `out: &mut String` in scope. The helpers they call are in the result.
#[must_use]
#[cfg(any(test, feature = "leptos", feature = "dioxus"))]
pub(crate) fn json_value_expression(shape: &JsonShape, value: &Ident) -> BackendOutput {
    let (tokens, helpers) = crate::codegen::json_write_statements(shape, value);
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

    #[cfg(any(feature = "leptos", feature = "dioxus"))]
    #[test]
    fn shared_helpers_do_not_leak_into_unrelated_components() {
        let parent = RuntimeHelper::ParentImport;
        let binding = RuntimeHelper::ValueBinding;
        let outputs = [
            ComponentOutput {
                tokens: quote::quote!(first),
                helpers: BTreeSet::from([Helper::WriteEscaped]),
                support: BTreeSet::from([parent]),
                ..ComponentOutput::default()
            },
            ComponentOutput { tokens: quote::quote!(second), ..ComponentOutput::default() },
            ComponentOutput {
                tokens: quote::quote!(third),
                helpers: BTreeSet::from([Helper::WriteEscaped, Helper::JsNumber]),
                support: BTreeSet::from([parent, binding]),
                ..ComponentOutput::default()
            },
        ];
        let components = RenderedComponents::collect(outputs.into_iter());
        assert_eq!(components.helpers, BTreeSet::from([Helper::WriteEscaped, Helper::JsNumber]));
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
            .map(|(index, token)| (ComponentMemberRole::Component(index), token.to_owned()));
        assert!(actual.eq(expected));
    }

    fn obeys_name_law<B: Backend>() -> bool {
        let name = B::HOOKS.name;
        !name.is_empty() && name.bytes().all(|byte| byte.is_ascii_lowercase())
    }

    #[test]
    fn built_in_backends_obey_the_name_law() {
        assert!(obeys_name_law::<Html>());
        #[cfg(feature = "askama")]
        assert!(obeys_name_law::<crate::askama::Askama>());
        #[cfg(feature = "maud")]
        assert!(obeys_name_law::<crate::maud::Maud>());
        #[cfg(feature = "maud-macro")]
        assert!(obeys_name_law::<crate::maud::TypedMaud>());
        #[cfg(feature = "leptos")]
        assert!(obeys_name_law::<crate::leptos::Leptos>());
        #[cfg(feature = "dioxus")]
        assert!(obeys_name_law::<crate::dioxus::Dioxus>());
    }
}

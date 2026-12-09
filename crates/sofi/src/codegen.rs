//! Rust source for the model: one struct per element, one enum per literal
//! union.

use deunicode::deunicode_with_tofu;
use heck::{ToSnakeCase, ToUpperCamelCase};
use proc_macro2::{Ident, Span, TokenStream};
use quote::{format_ident, quote};

use crate::{backend::Scripts, manifest::Deprecated};

mod client_ref;
mod content;
mod css;
mod docs;
mod element;
mod enums;
mod files;
mod global_attributes;
mod idents;
mod json;
mod pretty;
mod scripts;

use content::{
    ElementContent, SlotTypes, element_content, html_enum, html_name, slot_items, slot_types,
    write_escaped,
};
use css::{StyleTypes, style};
use docs::{
    allow_dead_code, allow_deprecated, deprecation, element_docs, prose_text, touches_deprecated,
};
pub(crate) use docs::{code_text, docs};
use element::{
    ElementFields, NamedElement, element, element_codes, event_struct, events, properties,
    property_struct, struct_names,
};
use enums::{other_variant, union_enum, variants};
#[cfg(any(feature = "leptos", feature = "dioxus"))]
pub(crate) use files::idents;
pub(crate) use files::{Gating, Link, ModuleLayout, split_with};
use global_attributes::{Globals, RESERVED_METHODS, globals, globals_macro, write_globals};
pub(crate) use idents::{Names, field_base, field_ident, slot_base};
use idents::{TypeNames, pascal};
#[cfg(any(test, feature = "leptos", feature = "dioxus"))]
pub(crate) use json::json_write_statements;
use json::{
    AliasRef, Json, JsonWriter, Types, alias, js_number, some, typed, write, write_json_str,
};
pub(crate) use pretty::Bodies;
#[cfg(any(feature = "leptos", feature = "dioxus"))]
pub(crate) use pretty::{indent_lines, markup_children, markup_expr};

/// Rendered one-file Rust module (`Send + Sync`) stored inside
/// [`GeneratedModule`](crate::GeneratedModule).
#[derive(Debug)]
pub(crate) struct RenderedSource(pub(crate) String);

impl RenderedSource {
    pub(crate) fn code(&self) -> String {
        self.0.clone()
    }
}

/// A parsed module syntax tree with its `view!` and `rsx!` bodies still placeholders:
/// printing flattens a macro body onto one line, so each file of the module
/// gets its bodies after any split.
pub(crate) struct ModuleSource {
    /// The syntax tree before printing or splitting.
    pub(crate) file: syn::File,
    pub(crate) source: String,
    pub(crate) header_note: &'static str,
    /// The checked bodies behind the placeholders of `file`.
    pub(crate) bodies: Bodies,
    /// Allocated DOM handle names in element order.
    pub(crate) ref_names: Vec<Option<String>>,
    /// Provenance plan for `pub mod components` when emitted.
    pub(crate) components: Option<ComponentModulePlan>,
}

impl std::fmt::Debug for ModuleSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ModuleSource")
            .field("source", &self.source)
            .field("header_note", &self.header_note)
            .field("bodies", &self.bodies)
            .field("ref_names", &self.ref_names)
            .field("components", &self.components)
            .finish_non_exhaustive()
    }
}

impl ModuleSource {
    /// The one-file module.
    pub(crate) fn code(&self) -> String {
        render_module(
            &self.source,
            self.header_note,
            &self.bodies,
            prettyplease::unparse(&self.file),
        )
    }
}

pub(crate) fn render_module(
    source: &str,
    header_note: &'static str,
    bodies: &Bodies,
    text: String,
) -> String {
    let code = bodies.apply(text);
    format!(
        "{GENERATED_HEADER} from {}. Do not edit.{}\n\n{code}",
        source.escape_debug(),
        header_note,
    )
}

/// How a client stores and converts the projected Rust property type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PropertyStorage {
    /// A sendable primitive: `String`, `f64` or `bool`.
    Send,
    /// A typed host object, stored locally and convertible to `JsValue`.
    Host,
    /// An opaque value, stored locally without conversion.
    Raw,
}

pub(super) fn host_property_type(host: &HostValue) -> (TokenStream, PropertyStorage) {
    match host.kind {
        HostKind::Element => (quote! { web_sys::Element }, PropertyStorage::Host),
        HostKind::Date => (quote! { js_sys::Date }, PropertyStorage::Host),
        HostKind::Function => (quote! { js_sys::Function }, PropertyStorage::Host),
        HostKind::Opaque => (quote! { wasm_bindgen::JsValue }, PropertyStorage::Raw),
    }
}

/// The Rust type of a read-write JS property of `kind` and where it may live.
#[must_use]
pub(crate) fn property_type(kind: &ValueKind) -> (TokenStream, PropertyStorage) {
    match kind {
        ValueKind::String => (quote! { String }, PropertyStorage::Send),
        ValueKind::Number => (quote! { f64 }, PropertyStorage::Send),
        ValueKind::Boolean => (quote! { bool }, PropertyStorage::Send),
        ValueKind::JsOnly(host) => host_property_type(host),
        ValueKind::Union(_)
        | ValueKind::Alias { .. }
        | ValueKind::Json(_)
        | ValueKind::Unknown(_) => (quote! { wasm_bindgen::JsValue }, PropertyStorage::Raw),
    }
}

/// The Rust type of a [`JsPropertyType`] and where it may live.
#[must_use]
pub(crate) fn property_type_of(ty: &JsPropertyType) -> (TokenStream, PropertyStorage) {
    match ty {
        JsPropertyType::Modelled(vt) => property_type(&vt.kind),
        JsPropertyType::JsOnly { host, .. } => host_property_type(host),
        JsPropertyType::OnlyNullish { fallback: Some(fb), .. } => property_type(&fb.kind),
        JsPropertyType::OnlyNullish { fallback: None, .. }
        | JsPropertyType::Unmodelled { .. }
        | JsPropertyType::Untyped => (quote! { wasm_bindgen::JsValue }, PropertyStorage::Raw),
    }
}

/// The first line of every file sofi writes starts with this; a non-file layout
/// only removes stale files that do.
pub(crate) const GENERATED_HEADER: &str = "// Generated by sofi";

use crate::{
    Error,
    backend::{
        BackendOutput, Children, ComponentModulePlan, Content, ElementCode, Equality, Erased,
        FieldCode, Helper, Interop, ModuleCode, Setters,
    },
    model::{
        Attribute, Detail, Element, Event, Field, HostKind, HostValue, JsPropertyType, JsonShape,
        Named, Presence, Slot, UnionMember, ValueKind,
    },
};

/// Where a generated module comes from: the `source` its header names and the
/// `imports` its scripts load.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ModuleOptions<'a> {
    /// What the header says the module is generated from.
    pub(crate) source: &'a str,
    /// The import map text the scripts load.
    pub(crate) imports: Option<&'a str>,
    /// The literal manifest tag prefix to omit from Rust element names.
    pub(crate) strip_prefix: Option<&'a str>,
}

impl Setters {
    /// The visibility of an element field: the setters are the one way to set
    /// it, so only a backend without them has `pub` fields.
    fn field_visibility(self) -> TokenStream {
        match self {
            Self::Included => TokenStream::new(),
            Self::Omitted => quote! { pub },
        }
    }

    /// The attribute of the slot and marker traits and of the slot enum. They
    /// stay `pub` because the setters name them, but the docs do not point at
    /// them.
    fn hidden(self) -> TokenStream {
        match self {
            Self::Included => quote! { #[doc(hidden)] },
            Self::Omitted => TokenStream::new(),
        }
    }
}

/// The Rust module for `elements`, with `backend` behind one vtable so this
/// is compiled once and not per backend.
pub(crate) fn generate_module(
    elements: &[Element],
    dependencies: &[&Element],
    backend: &dyn Erased,
    ModuleOptions { source, imports, strip_prefix }: ModuleOptions<'_>,
) -> Result<(ModuleSource, Vec<Ident>, Vec<crate::Diagnostic>), Error> {
    let json = &mut Json::new(backend.interop());
    let property = elements
        .iter()
        .any(|element| !element.properties.is_empty())
        .then(|| json.taken.fresh("Property"));
    let event = elements
        .iter()
        .any(|element| !element.events.is_empty())
        .then(|| json.taken.fresh("Event"));
    let tag = (imports.is_some() && backend.scripts() == Scripts::Included)
        .then(|| json.taken.fresh("Tag"));
    let style_types = StyleTypes::new(elements, &mut json.taken);
    let (structs, diagnostics) = struct_names(elements, backend, &mut json.taken, strip_prefix);
    let refs: Vec<_> = structs
        .iter()
        .map(|name| {
            (backend.interop() == Interop::ClientReaders)
                .then(|| json.taken.fresh(&format!("{name}Ref")))
        })
        .collect();
    let content = backend.content();
    let html = html_name(elements, &content, &mut json.taken);
    let content = element_content(content, html.as_ref());
    let slotted = slot_types(elements, &mut json.taken, backend.setters());
    let (enums, alias_items) = attribute_enums(elements, &structs, json);
    let alias_items: Vec<TokenStream> = alias_items.into_iter().flatten().flatten().collect();
    let tag_variants = tag.as_ref().map(|_| scripts::element_variants(elements));
    let element_ctx = ElementGenContext {
        structs: &structs,
        enums: &enums,
        property: property.as_ref(),
        style_types: &style_types,
        slotted: slotted.as_ref(),
        tag: tag.as_ref(),
        tag_variants: tag_variants.as_deref(),
        backend,
        content: &content,
    };
    let (items, element_fields) = generate_elements(elements, &element_ctx, json);
    let events = all_events(elements, &structs, event.as_ref(), json);
    let property = property.as_ref().map(property_struct);
    let html = html
        .as_ref()
        .map(|name| html_enum(name, &json.taken.fresh("Renders"), &structs, backend.setters()));
    let event = event.as_ref().map(event_struct);
    let slot_code = slotted.as_ref().map(slot_items);
    let style_structs = style_types.structs();
    let fields = element::field_codes(elements, &element_fields);
    let codes = element_codes(elements, structs.iter().zip(&refs), &fields, &element_fields);
    let handles = client_ref::handles(&codes, json);
    let (renders, module, components) = backend_items(&codes, tag.as_ref(), backend, json);
    let import_map = imports.map(scripts::import_map);
    let scripts = tag.as_ref().map(|tag| scripts::items(elements, &structs, dependencies, tag));
    json.helpers = std::mem::take(&mut json.helpers)
        .into_iter()
        .chain(html.as_ref().map(|_| Helper::WriteEscaped))
        .collect();
    let types: Vec<_> = json.items.iter().collect();
    let helpers = json.helpers.iter().map(|helper| helper.item());
    let globals = (!elements.is_empty() && backend.setters() == Setters::Included)
        .then(|| globals_macro(elements.iter().any(touches_deprecated)));
    let tokens = quote! {
        #globals
        #property
        #html
        #slot_code
        #event
        #style_structs
        #(#alias_items)*
        #(#types)*
        #(#items)*
        #(#events)*
        #(#renders)*
        #handles
        #import_map
        #scripts
        #module
        #(#helpers)*
    };
    json.bodies.verify(&tokens)?;
    let file = allow_dead_code(allow_deprecated(syn::parse2(tokens).map_err(crate::error::emit)?));
    Ok((
        ModuleSource {
            file,
            source: source.to_owned(),
            header_note: backend.header_note(),
            components,
            bodies: std::mem::take(&mut json.bodies),
            ref_names: refs.into_iter().map(|name| name.map(|name| name.to_string())).collect(),
        },
        structs,
        diagnostics,
    ))
}

struct ElementGenContext<'a> {
    structs: &'a [Ident],
    enums: &'a [Vec<Option<Ident>>],
    property: Option<&'a Ident>,
    style_types: &'a StyleTypes,
    slotted: Option<&'a SlotTypes>,
    tag: Option<&'a Ident>,
    tag_variants: Option<&'a [Ident]>,
    backend: &'a dyn Erased,
    content: &'a ElementContent,
}

fn generate_elements(
    elements: &[Element],
    ctx: &ElementGenContext<'_>,
    json: &mut Json,
) -> (Vec<TokenStream>, Vec<ElementFields>) {
    elements
        .iter()
        .zip(ctx.structs)
        .zip(ctx.enums)
        .enumerate()
        .map(|(index, ((item, name), enums))| {
            let element_tag =
                ctx.tag.zip(ctx.tag_variants.and_then(|variants| variants.get(index)));
            let named =
                NamedElement { element: item, name, enums, slotted: ctx.slotted, tag: element_tag };
            let (code, element_fields) = element(named, ctx.backend, ctx.content, json);
            let props = ctx.property.map(|p| properties(item, name, p));
            let style = style(item, name, ctx.style_types, &mut json.taken);
            (quote! { #code #props #style }, element_fields)
        })
        .unzip()
}

/// Emits backend items and keeps the component module provenance for a feature-gated split.
fn backend_items(
    codes: &[ElementCode<'_>],
    tag: Option<&Ident>,
    backend: &dyn Erased,
    json: &mut Json,
) -> (Vec<TokenStream>, TokenStream, Option<ComponentModulePlan>) {
    #[cfg(any(feature = "leptos", feature = "dioxus"))]
    let reserved_types = Json::new(backend.interop()).taken.0.taken;
    let renders: Vec<TokenStream> =
        codes.iter().map(|code| json.absorb(backend.element_items(code))).collect();
    let mut module = backend.module_items(&ModuleCode {
        elements: codes,
        tag,
        #[cfg(any(feature = "leptos", feature = "dioxus"))]
        parent_types: json.taken.0.taken.difference(&reserved_types).map(String::as_str).collect(),
    });
    let components = module.component_module.take().map(|ir| {
        let (tokens, plan) = ir.into_tokens_and_plan();
        module.tokens = [module.tokens.clone(), tokens].into_iter().collect();
        plan
    });
    let module = json.absorb(module);
    (renders, module, components)
}

/// The enum name of each attribute of each element, and the enums that
/// declared aliases add.
type AttributeEnums = (Vec<Vec<Option<Ident>>>, Vec<Vec<Option<TokenStream>>>);

fn attribute_enums(elements: &[Element], structs: &[Ident], json: &mut Json) -> AttributeEnums {
    elements
        .iter()
        .zip(structs)
        .map(|(element, name)| {
            element.attributes.iter().map(|attribute| attribute_enum(attribute, name, json)).unzip()
        })
        .unzip()
}

/// The enum name of `attribute` of the element struct `name`, and the enum
/// its declared alias adds the first time it appears.
fn attribute_enum(
    attribute: &Attribute,
    name: &Ident,
    json: &mut Json,
) -> (Option<Ident>, Option<TokenStream>) {
    match &attribute.ty.kind {
        ValueKind::Union(_) => {
            (Some(json.taken.fresh(&format!("{name}{}", pascal(&attribute.name)))), None)
        }
        ValueKind::Alias { name: declared, members } => alias_enum(declared, members, json),
        ValueKind::String
        | ValueKind::Number
        | ValueKind::Boolean
        | ValueKind::Json(_)
        | ValueKind::JsOnly(_)
        | ValueKind::Unknown(_) => (None, None),
    }
}

/// The enum name of the declared alias `declared`, and its enum when new.
fn alias_enum(
    declared: &str,
    members: &[UnionMember],
    json: &mut Json,
) -> (Option<Ident>, Option<TokenStream>) {
    let (id, new) = alias(json, declared, AliasRef::Members(members));
    let item = new.then(|| {
        crate::claim(&mut json.emitted_enums, id.to_string());
        union_enum(&id, None, members, json)
    });
    (Some(id), item)
}

/// The event detail types of every element. They come last and carry no
/// `write_json`: names already taken by attribute types keep theirs.
fn all_events(
    elements: &[Element],
    structs: &[Ident],
    event: Option<&Ident>,
    json: &mut Json,
) -> Vec<TokenStream> {
    event
        .map(|event| {
            elements
                .iter()
                .zip(structs)
                .map(|(item, name)| events(item, name, event, json))
                .collect()
        })
        .unwrap_or_default()
}

/// Reads the event detail of type `ty` out of `event`: `from_event` on a
/// type of the file, a free function named after `base` otherwise. `read`
/// is [`typed`]'s expression for it.
fn from_event(ty: &TokenStream, read: &TokenStream, shape: &JsonShape, base: &str) -> TokenStream {
    if matches!(
        shape,
        JsonShape::Object { .. }
            | JsonShape::Union { .. }
            | JsonShape::Rest { .. }
            | JsonShape::OneOrMany(_)
    ) {
        let example = format!(" `let detail = {ty}::from_event(&event);`");
        return quote! {
            impl #ty {
                /// Reads the `detail` of `event`; `None` when it has another shape.
                ///
                #[doc = #example]
                #[must_use]
                pub fn from_event(event: &web_sys::CustomEvent) -> Option<Self> {
                    Self::from_js(&event.detail())
                }
            }
        };
    }
    let name = format_ident!("{}_from_event", field_base(base));
    let example = format!(" `let detail = {name}(&event);`");
    let read = some(read);
    quote! {
        /// Reads the `detail` of `event`; `None` when it has another shape.
        ///
        #[doc = #example]
        #[must_use]
        pub fn #name(event: &web_sys::CustomEvent) -> Option<#ty> {
            let value = &event.detail();
            #read
        }
    }
}

impl Helper {
    /// The function definition of the helper.
    fn item(self) -> TokenStream {
        match self {
            Self::WriteJsonStr => write_json_str(),
            Self::WriteGlobals => write_globals(),
            Self::WriteEscaped => write_escaped(),
            Self::JsNumber => js_number(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ModuleOptions, UnionMember,
        enums::variants,
        generate_module,
        idents::{field_base, pascal},
    };

    #[test]
    fn manifest_names_stay_on_the_header_line() {
        let module_options = ModuleOptions {
            source: "café\r\nlabels\t2026.json",
            imports: None,
            strip_prefix: None,
        };
        let (module_source, _, _) =
            generate_module(&[], &[], &crate::Html, module_options).unwrap();
        let output = module_source.code();
        let (banner, code) = output.split_once("\n\n").unwrap();
        assert!(super::GENERATED_HEADER.starts_with("//"));
        assert_eq!(banner, r"// Generated by sofi from café\r\nlabels\t2026.json. Do not edit.");
        assert_eq!(code, prettyplease::unparse(&module_source.file));
    }

    #[test]
    fn suffixes_duplicate_variants() {
        let names = variants(&[
            UnionMember::StringLiteral { value: "a-b".to_owned(), label: None },
            UnionMember::StringLiteral { value: "a_b".to_owned(), label: None },
            UnionMember::StringLiteral { value: "string".to_owned(), label: None },
            UnionMember::String,
            UnionMember::NumberLiteral { text: "-1.5".to_owned(), label: None },
            UnionMember::StringLiteral { value: "a b".to_owned(), label: None },
            UnionMember::StringLiteral { value: "sm".to_owned(), label: Some("Small".to_owned()) },
        ]);
        let names: Vec<String> = names.iter().map(ToString::to_string).collect();
        assert_eq!(names, ["AB", "AB2", "String", "String2", "VNeg1_5", "AB3", "Small"]);
    }

    #[test]
    fn transliterates_non_ascii() {
        assert_eq!(pascal("café"), "Cafe");
        assert_eq!(pascal("размер шрифта"), "RazmerShrifta");
        assert_eq!(pascal("Ёлка"), "Iolka");
        assert_eq!(field_base("Größe"), "grosse");
        assert_eq!(pascal("中"), "Zhong");
        assert_eq!(pascal("\u{e000}"), "Empty");
    }
}

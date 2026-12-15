//! Rust source for the model: one struct per element, one enum per literal
//! union.

use deunicode::deunicode_with_tofu;
use heck::{ToSnakeCase, ToUpperCamelCase};
use proc_macro2::{Ident, Span, TokenStream};
use quote::{format_ident, quote};

use crate::{backend::Scripts, manifest::Deprecated};

mod client_ref;
mod content;
#[cfg(feature = "build")]
pub(crate) use css::bundle_tokens;
mod css;
mod docs;
mod element;
mod enums;
#[cfg(feature = "pretty")]
mod files;
mod global_attributes;
mod idents;
mod json;
mod pretty;
pub(crate) mod scripts;

use content::{
    ElementContent, SlotTypes, element_content, html_enum, html_name, slot_items, slot_types,
    write_escaped,
};
use css::{StyleTypes, style, style_types, tokens_module};
#[cfg(not(feature = "pretty"))]
use docs::allow_items;
#[cfg(feature = "pretty")]
use docs::{allow_dead_code, allow_deprecated};
pub(crate) use docs::{code_text, docs};
use docs::{deprecation, element_docs, prose_text, touches_deprecated};
use element::{
    ElementFields, NamedElement, element, element_codes, event_struct, events, properties,
    property_struct, struct_names,
};
use enums::{other_variant, union_enum, variants};
#[cfg(any(feature = "leptos", feature = "dioxus"))]
pub(crate) use files::idents;
#[cfg(feature = "pretty")]
pub(crate) use files::{Gating, Link, ModuleLayout, split_with};
use global_attributes::{
    Globals, RESERVED_METHODS, SSR_RESERVED_METHODS, element_buf, globals, globals_macro,
    opt_traits, ssr_globals_call, write_globals,
};
use idents::TypeNames;
pub(crate) use idents::pascal;
pub(crate) use idents::{Names, field_base, field_ident, slot_base};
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
    #[cfg(feature = "pretty")]
    pub(crate) file: syn::File,
    #[cfg(not(feature = "pretty"))]
    pub(crate) tokens: TokenStream,
    pub(crate) source: String,
    pub(crate) header_note: &'static str,
    /// The checked bodies behind the placeholders of `file`.
    pub(crate) bodies: Bodies,
    /// Allocated DOM handle names in element order.
    #[cfg(feature = "pretty")]
    pub(crate) ref_names: Vec<Option<String>>,
    /// Provenance plan for `pub mod components` when emitted.
    #[cfg(feature = "pretty")]
    pub(crate) components: Option<ComponentModulePlan>,
}

impl std::fmt::Debug for ModuleSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut s = f.debug_struct("ModuleSource");
        s.field("source", &self.source)
            .field("header_note", &self.header_note)
            .field("bodies", &self.bodies);
        #[cfg(feature = "pretty")]
        s.field("ref_names", &self.ref_names).field("components", &self.components);
        s.finish_non_exhaustive()
    }
}

/// Whether a generated file is written as a standalone Rust module (`mod x;`)
/// or an `OUT_DIR` fragment loaded via `include!()`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HeaderFormat {
    /// Emits `#![cfg_attr(rustfmt, rustfmt::skip)]` so `cargo fmt` skips the generated module file.
    Standalone,
    /// Omits inner attributes so `include!()` accepts the file even after other items.
    Included,
}

/// Metadata for the banner and formatting attributes of a generated Rust file.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ModuleHeader<'a> {
    pub(crate) source: &'a str,
    pub(crate) note: &'static str,
    pub(crate) format: HeaderFormat,
}

impl ModuleSource {
    /// The one-file module formatted for `include!()`.
    pub(crate) fn code(&self) -> String {
        self.code_for(HeaderFormat::Included)
    }

    /// The one-file module formatted for `format`.
    pub(crate) fn code_for(&self, format: HeaderFormat) -> String {
        #[cfg(feature = "pretty")]
        let text = prettyplease::unparse(&self.file);
        #[cfg(not(feature = "pretty"))]
        let text = self.tokens.to_string();
        let header = ModuleHeader { source: &self.source, note: self.header_note, format };
        render_module(header, &self.bodies, text)
    }
}

pub(crate) fn render_module(header: ModuleHeader<'_>, bodies: &Bodies, text: String) -> String {
    let code = bodies.apply(text);
    let skip = match header.format {
        HeaderFormat::Standalone => "\n#![cfg_attr(rustfmt, rustfmt::skip)]",
        HeaderFormat::Included => "",
    };
    format!(
        "{GENERATED_HEADER} from {}. Do not edit.{}{skip}\n\n{code}",
        header.source.escape_debug(),
        header.note,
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
#[cfg(any(feature = "leptos", feature = "dioxus", feature = "tooling"))]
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

#[cfg(feature = "pretty")]
use crate::backend::ComponentModulePlan;
#[cfg(any(feature = "leptos", feature = "dioxus", feature = "tooling"))]
use crate::model::JsPropertyType;
use crate::{
    Error,
    backend::{
        BackendOutput, Children, Content, ElementCode, Equality, Erased, FieldCode, Helper,
        Interop, ModuleCode, Setters,
    },
    model::{
        Attribute, Detail, Element, Event, Field, HostKind, HostValue, JsonShape, Named, Presence,
        Slot, UnionMember, ValueKind,
    },
};

/// Where a generated module comes from: the `source` its header names and the
/// `imports` its scripts load.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ModuleOptions<'a> {
    /// What the header says the module is generated from.
    pub(crate) source: &'a str,
    /// The import map JSON text the scripts load.
    pub(crate) imports: Option<&'a str>,
    /// The public entry of a self-contained bundle produced by sync.
    pub(crate) bundle_url: Option<&'a str>,
    /// The resolved import map entries used for `modulepreload` hints.
    pub(crate) import_map: Option<&'a crate::plan::import_map::LibraryImportMap<'a>>,
    /// The literal manifest tag prefix to omit from Rust element names.
    pub(crate) strip_prefix: Option<&'a str>,
    /// Emit reflection metadata (`PROPERTIES`, `EVENTS`, `SLOTS`, `PARTS`, `STATES`, `CSS_PROPERTIES`).
    pub(crate) meta: bool,
    /// Emit manual `serde::Serialize` and `serde::Deserialize` impls on literal-union enums.
    pub(crate) serde: bool,
    /// CSS source files scanned for `pub mod tokens`.
    pub(crate) tokens_css: &'a [String],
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
    options: ModuleOptions<'_>,
) -> Result<(ModuleSource, Vec<Ident>, Vec<crate::Diagnostic>), Error> {
    let ModuleOptions {
        source, imports, import_map, strip_prefix, meta, serde, tokens_css, ..
    } = options;
    let effective_meta = meta || backend.setters() == Setters::Omitted;
    let json = &mut Json::new(backend.interop(), serde);
    let property = (effective_meta && elements.iter().any(|el| !el.properties.is_empty()))
        .then(|| json.taken.fresh("Property"));
    let event = (effective_meta && elements.iter().any(|el| !el.events.is_empty()))
        .then(|| json.taken.fresh("Event"));
    let tag = (imports.is_some() && backend.scripts() == Scripts::Included)
        .then(|| json.taken.fresh("Tag"));
    let style_types = style_types(elements, &mut json.taken, effective_meta);
    let (structs, diagnostics) = struct_names(elements, backend, &mut json.taken, strip_prefix);
    let refs = alloc_refs(&structs, backend, json);
    let content = backend.content();
    let html_ident = html_name(elements, &content, &mut json.taken);
    let content = element_content(content, html_ident.as_ref());
    let slotted = slot_types(elements, &mut json.taken, backend.setters());
    let (buf_name, opt_str, opt_num) = opt_idents(elements, backend.setters(), &mut json.taken);
    let event_enums = event_enum_idents(elements, &structs, &mut json.taken);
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
        buf: buf_name.as_ref(),
        opt_str: opt_str.as_ref(),
        opt_num: opt_num.as_ref(),
        event_enums: &event_enums,
        backend,
        content: &content,
    };
    let (items, element_fields) = generate_elements(elements, &element_ctx, json);
    let events = all_events(elements, &structs, (event.as_ref(), &event_enums), json);
    let fields = element::field_codes(elements, &element_fields);
    let codes = element_codes(elements, structs.iter().zip(&refs), &fields, &element_fields);
    let handles = client_ref::handles(&codes, json);
    let module_settings = (tag.as_ref(), html_ident.as_ref(), options.bundle_url);
    #[cfg(feature = "pretty")]
    let (renders, module, components) = backend_items(&codes, module_settings, backend, json);
    #[cfg(not(feature = "pretty"))]
    let (renders, module) = backend_items(&codes, module_settings, backend, json);
    let html = html_ident
        .as_ref()
        .map(|name| html_enum(name, &json.taken.fresh("Renders"), &structs, backend.setters()));
    if html.is_some()
        || buf_name.is_some()
        || (tag.is_some() && !(elements.is_empty() && dependencies.is_empty()))
    {
        crate::claim(&mut json.helpers, Helper::WriteEscaped);
    }
    let shared = SharedModuleItems {
        elements,
        dependencies,
        structs: &structs,
        property: property.as_ref(),
        html,
        slotted: slotted.as_ref(),
        event: event.as_ref(),
        style_types: &style_types,
        tag: tag.as_ref(),
        buf_name: buf_name.as_ref(),
        opt_str: opt_str.as_ref(),
        opt_num: opt_num.as_ref(),
        imports,
        import_map,
        strip_prefix,
        tokens_css,
        backend,
    };
    let tokens = assemble_module_tokens(
        shared,
        &alias_items,
        &items,
        &events,
        &renders,
        &handles,
        &module,
        json,
    );
    #[cfg(not(feature = "pretty"))]
    let _ = refs;
    build_module_source(
        tokens,
        json,
        (source, backend.header_note()),
        #[cfg(feature = "pretty")]
        (refs, components),
    )
    .map(|module_source| (module_source, structs, diagnostics))
}

/// Computes the Rust struct name (`Ident` string) each element in `elements` would get.
#[cfg(feature = "tooling")]
pub(crate) fn element_struct_names(
    elements: &[Element],
    backend: &dyn Erased,
    (imports, strip_prefix, meta): (bool, Option<&str>, bool),
) -> Vec<String> {
    let effective_meta = meta || backend.setters() == Setters::Omitted;
    let json = &mut Json::new(backend.interop(), false);
    if effective_meta && elements.iter().any(|el| !el.properties.is_empty()) {
        json.taken.fresh("Property");
    }
    if effective_meta && elements.iter().any(|el| !el.events.is_empty()) {
        json.taken.fresh("Event");
    }
    if imports && backend.scripts() == Scripts::Included {
        json.taken.fresh("Tag");
    }
    drop(style_types(elements, &mut json.taken, effective_meta));
    let (structs, _) = struct_names(elements, backend, &mut json.taken, strip_prefix);
    structs.into_iter().map(|id| id.to_string()).collect()
}

fn opt_idents(
    elements: &[Element],
    setters: Setters,
    taken: &mut TypeNames,
) -> (Option<Ident>, Option<Ident>, Option<Ident>) {
    if setters != Setters::Included || elements.is_empty() {
        return (None, None, None);
    }
    let has_num = elements.iter().any(has_number_attr);
    (
        Some(taken.fresh("ElementBuf")),
        Some(taken.fresh("OptStr")),
        has_num.then(|| taken.fresh("OptNum")),
    )
}

fn has_number_attr(element: &Element) -> bool {
    element
        .attributes
        .iter()
        .any(|attr| matches!(attr.ty.kind.markup_format(), crate::model::AttributeFormat::Number))
}

fn event_enum_idents(
    elements: &[Element],
    structs: &[Ident],
    taken: &mut TypeNames,
) -> Vec<Option<Ident>> {
    elements
        .iter()
        .zip(structs)
        .map(|(el, name)| (!el.events.is_empty()).then(|| taken.fresh(&format!("{name}Event"))))
        .collect()
}

struct SharedModuleItems<'a> {
    elements: &'a [Element],
    dependencies: &'a [&'a Element],
    structs: &'a [Ident],
    property: Option<&'a Ident>,
    html: Option<TokenStream>,
    slotted: Option<&'a SlotTypes>,
    event: Option<&'a Ident>,
    style_types: &'a StyleTypes,
    tag: Option<&'a Ident>,
    buf_name: Option<&'a Ident>,
    opt_str: Option<&'a Ident>,
    opt_num: Option<&'a Ident>,
    imports: Option<&'a str>,
    import_map: Option<&'a crate::plan::import_map::LibraryImportMap<'a>>,
    strip_prefix: Option<&'a str>,
    tokens_css: &'a [String],
    backend: &'a dyn Erased,
}

#[expect(clippy::too_many_arguments, reason = "internal assembly of module sections")]
fn assemble_module_tokens(
    shared: SharedModuleItems<'_>,
    alias_items: &[TokenStream],
    items: &[TokenStream],
    events: &[TokenStream],
    renders: &[TokenStream],
    handles: &TokenStream,
    module: &TokenStream,
    json: &Json,
) -> TokenStream {
    let property = shared.property.map(property_struct);
    let slot_code = shared.slotted.map(slot_items);
    let event = shared.event.map(event_struct);
    let style_structs = shared.style_types.structs();
    let import_map = shared.imports.map(scripts::import_map);
    let scripts = shared.tag.map(|tag| {
        scripts::items(
            (shared.elements, shared.structs),
            shared.dependencies,
            tag,
            shared.import_map,
        )
    });
    let tokens_mod = tokens_module(shared.tokens_css, shared.strip_prefix);
    let buf_code =
        shared.buf_name.map(|b| element_buf(b, json.helpers.contains(&Helper::JsNumber)));
    let opt_traits_code = shared.opt_str.map(|s| opt_traits(s, shared.opt_num));
    let types: Vec<_> = json.items.iter().collect();
    let helpers = json.helpers.iter().map(|helper| helper.item());
    let globals = (!shared.elements.is_empty() && shared.backend.setters() == Setters::Included)
        .then(|| globals_macro(shared.elements.iter().any(touches_deprecated)));
    let html = shared.html;
    quote! {
        #globals
        #buf_code
        #opt_traits_code
        #property
        #html
        #slot_code
        #event
        #style_structs
        #tokens_mod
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
    }
}

fn alloc_refs(structs: &[Ident], backend: &dyn Erased, json: &mut Json) -> Vec<Option<Ident>> {
    structs
        .iter()
        .map(|name| {
            (backend.interop() == Interop::ClientReaders)
                .then(|| json.taken.fresh(&format!("{name}Ref")))
        })
        .collect()
}

fn build_module_source(
    tokens: TokenStream,
    json: &mut Json,
    (source, header_note): (&str, &'static str),
    #[cfg(feature = "pretty")] (refs, components): (
        Vec<Option<Ident>>,
        Option<ComponentModulePlan>,
    ),
) -> Result<ModuleSource, Error> {
    json.bodies.verify(&tokens)?;
    #[cfg(feature = "pretty")]
    let file = allow_dead_code(allow_deprecated(syn::parse2(tokens).map_err(crate::error::emit)?));
    #[cfg(not(feature = "pretty"))]
    let tokens = allow_items(tokens);
    Ok(ModuleSource {
        #[cfg(feature = "pretty")]
        file,
        #[cfg(not(feature = "pretty"))]
        tokens,
        source: source.to_owned(),
        header_note,
        bodies: std::mem::take(&mut json.bodies),
        #[cfg(feature = "pretty")]
        ref_names: refs.into_iter().map(|name| name.map(|name| name.to_string())).collect(),
        #[cfg(feature = "pretty")]
        components,
    })
}

struct ElementGenContext<'a> {
    structs: &'a [Ident],
    enums: &'a [Vec<Option<Ident>>],
    property: Option<&'a Ident>,
    style_types: &'a StyleTypes,
    slotted: Option<&'a SlotTypes>,
    tag: Option<&'a Ident>,
    tag_variants: Option<&'a [Ident]>,
    buf: Option<&'a Ident>,
    opt_str: Option<&'a Ident>,
    opt_num: Option<&'a Ident>,
    event_enums: &'a [Option<Ident>],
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
            let event_enum = ctx.event_enums.get(index).and_then(Option::as_ref);
            let named = NamedElement {
                element: item,
                name,
                enums,
                slotted: ctx.slotted,
                tag: element_tag,
                buf: ctx.buf,
                opt_str: ctx.opt_str,
                opt_num: ctx.opt_num,
                event_enum,
            };
            let (code, element_fields) = element(named, ctx.backend, ctx.content, json);
            let props = ctx.property.map(|p| properties(item, name, p));
            let style = style(item, name, ctx.style_types, (&mut json.taken, ctx.opt_str));
            (quote! { #code #props #style }, element_fields)
        })
        .unzip()
}

/// Emits backend items and keeps the component module provenance for a feature-gated split.
#[cfg(feature = "pretty")]
fn backend_items(
    codes: &[ElementCode<'_>],
    (tag, html, bundle_url): (Option<&Ident>, Option<&Ident>, Option<&str>),
    backend: &dyn Erased,
    json: &mut Json,
) -> (Vec<TokenStream>, TokenStream, Option<ComponentModulePlan>) {
    #[cfg(any(feature = "leptos", feature = "dioxus"))]
    let reserved_types = Json::new(backend.interop(), false).taken.0.taken;
    let renders: Vec<TokenStream> =
        codes.iter().map(|code| json.absorb(backend.element_items(code))).collect();
    let mut module = backend.module_items(&ModuleCode {
        elements: codes,
        bundle_url,
        tag,
        html,
        #[cfg(any(feature = "leptos", feature = "dioxus"))]
        parent_types: json.taken.0.taken.difference(&reserved_types).map(String::as_str).collect(),
    });
    let components = module.component_module.take().map(|ir| {
        let (tokens, plan) = ir.into_tokens_and_plan();
        let existing = core::mem::take(&mut module.tokens);
        module.tokens = quote! { #existing #tokens };
        plan
    });
    let module = json.absorb(module);
    (renders, module, components)
}

#[cfg(not(feature = "pretty"))]
fn backend_items(
    codes: &[ElementCode<'_>],
    (tag, html, bundle_url): (Option<&Ident>, Option<&Ident>, Option<&str>),
    backend: &dyn Erased,
    json: &mut Json,
) -> (Vec<TokenStream>, TokenStream) {
    let renders: Vec<TokenStream> =
        codes.iter().map(|code| json.absorb(backend.element_items(code))).collect();
    let mut module = backend.module_items(&ModuleCode { elements: codes, tag, html, bundle_url });
    drop(module.component_module.take());
    let module = json.absorb(module);
    (renders, module)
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
    (event, event_enums): (Option<&Ident>, &[Option<Ident>]),
    json: &mut Json,
) -> Vec<TokenStream> {
    elements
        .iter()
        .zip(structs)
        .zip(event_enums)
        .map(|((item, name), event_enum)| events(item, name, (event, event_enum.as_ref()), json))
        .collect()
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
            import_map: None,
            bundle_url: None,
            strip_prefix: None,
            meta: false,
            serde: false,
            tokens_css: &[],
        };
        let (module_source, _, _) =
            generate_module(&[], &[], &crate::Html, module_options).unwrap();
        let output = module_source.code();
        let (banner, code) = output.split_once("\n\n").unwrap();
        assert!(super::GENERATED_HEADER.starts_with("//"));
        assert_eq!(banner, r"// Generated by sofi from café\r\nlabels\t2026.json. Do not edit.");
        #[cfg(feature = "pretty")]
        assert_eq!(code, prettyplease::unparse(&module_source.file));
        #[cfg(not(feature = "pretty"))]
        assert_eq!(code, module_source.tokens.to_string());
    }

    #[test]
    fn standalone_module_emits_rustfmt_skip_after_header() {
        let module_options = ModuleOptions {
            source: "fixtures/button.json",
            imports: None,
            import_map: None,
            bundle_url: None,
            strip_prefix: None,
            meta: false,
            serde: false,
            tokens_css: &[],
        };
        let (module_source, _, _) =
            generate_module(&[], &[], &crate::Html, module_options).unwrap();
        let standalone = module_source.code_for(super::HeaderFormat::Standalone);
        let (banner, _) = standalone.split_once("\n\n").unwrap();
        assert_eq!(
            banner,
            "// Generated by sofi from fixtures/button.json. Do not edit.\n#![cfg_attr(rustfmt, rustfmt::skip)]"
        );
    }

    #[test]
    fn generates_valid_rust_for_button_fixture() {
        let generated = crate::html::Elements::new("../../tests/fixtures/button.json")
            .generate()
            .unwrap()
            .to_string();
        assert!(generated.contains("pub struct SlButton"), "{generated}");
        assert!(generated.contains("dead_code"), "{generated}");
        syn::parse_file(&generated).unwrap();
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

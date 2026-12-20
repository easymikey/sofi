//! Rust source for the model: one struct per element, one enum per literal
//! union.

use deunicode::deunicode_with_tofu;
use heck::{ToSnakeCase, ToUpperCamelCase};
use proc_macro2::{Ident, Span, TokenStream};
use quote::{format_ident, quote};

use crate::{backend::Scripts, manifest::Deprecated};

#[cfg(feature = "build")]
mod bundle;
#[cfg(feature = "build")]
pub(crate) use bundle::{BundleSource, generate_bundle};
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
#[cfg(feature = "tooling")]
pub(crate) use global_attributes::has_global_attribute;
#[cfg(feature = "maud")]
pub(crate) use global_attributes::ssr_schema;
mod idents;
mod json;
mod pretty;
pub(crate) mod scripts;

use content::{
    ElementContent, SlotTypes, element_content, html_enum, slot_items, slot_types, write_escaped,
};
use css::{StyleTypes, style, style_types, tokens_module};
use docs::{allow_generated, write_raw_items};
pub(crate) use docs::{code_text, docs};
use docs::{deprecation, element_docs, prose_text, touches_deprecated};
use element::{
    ElementFields, NamedElement, element, event_struct, events, properties, property_struct,
    struct_names,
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
use pretty::VerifiedBodies;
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

/// A generated module token stream with its `view!` and `rsx!` bodies still placeholders:
/// printing flattens a macro body onto one line, so each file of the module
/// gets its bodies after any split.
pub(crate) struct ModuleSource {
    /// The token stream before printing or splitting.
    tokens: TokenStream,
    source: String,
    header_note: &'static str,
    /// The checked bodies behind the placeholders of `tokens`.
    bodies: VerifiedBodies,
    /// Allocated DOM handle names in element order.
    #[cfg(feature = "pretty")]
    ref_names: Vec<Option<String>>,
    /// Provenance plan for `pub mod components` when emitted.
    #[cfg(any(all(test, feature = "pretty"), feature = "leptos", feature = "dioxus"))]
    components: Option<ComponentModulePlan>,
}

impl std::fmt::Debug for ModuleSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut s = f.debug_struct("ModuleSource");
        s.field("source", &self.source)
            .field("header_note", &self.header_note)
            .field("bodies", &self.bodies);
        #[cfg(feature = "pretty")]
        s.field("ref_names", &self.ref_names);
        #[cfg(any(all(test, feature = "pretty"), feature = "leptos", feature = "dioxus"))]
        s.field("components", &self.components);
        s.finish_non_exhaustive()
    }
}

/// Whether a generated file is written as a standalone Rust module (`mod x;`)
/// or an `OUT_DIR` fragment loaded via `include!()`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HeaderFormat {
    /// Formats checked-in modules with rustfmt when available.
    Standalone,
    /// Omits inner attributes so `include!()` accepts the file even after other items.
    Included,
}

/// The split files of one manifest share the same verified substitutions.
struct FileContext {
    banner: String,
    bodies: VerifiedBodies,
}

fn banner(source: &str, note: &str) -> String {
    format!("{GENERATED_HEADER} from {}. Do not edit.{note}\n\n", source.escape_debug())
}

pub(crate) struct RustFile {
    context: std::rc::Rc<FileContext>,
    tokens: TokenStream,
}

// Avoid making rustfmt track every span on one enormous line. Only split at
// item boundaries, never inside a literal or a macro body.
fn raw_items(tokens: &TokenStream) -> impl std::fmt::Display + '_ {
    std::fmt::from_fn(|f| write_raw_items(tokens, f))
}

fn render_tokens(tokens: &TokenStream) -> String {
    #[cfg(feature = "pretty")]
    {
        syn::parse2::<syn::File>(tokens.clone())
            .map(|file| prettyplease::unparse(&file))
            .unwrap_or_else(|_| tokens.to_string())
    }
    #[cfg(not(feature = "pretty"))]
    {
        tokens.to_string()
    }
}

impl RustFile {
    pub(crate) fn raw(&self) -> String {
        format!("{}{}", self.context.banner, raw_items(&self.tokens))
    }

    pub(crate) fn formatted(&self, code: &str) -> String {
        // The manifest name in the first line is not part of the verified tokens.
        let (header, items) = code.split_once('\n').unwrap_or((code, ""));
        format!("{header}\n{}", self.context.bodies.apply(items))
    }

    pub(crate) fn included(&self) -> String {
        format!(
            "{}{}",
            self.context.banner,
            self.context.bodies.apply(&render_tokens(&self.tokens))
        )
    }
}

impl ModuleSource {
    #[cfg(feature = "pretty")]
    pub(super) fn parse_file(&self) -> Result<syn::File, Error> {
        syn::parse2(self.tokens.clone()).map_err(crate::error::emit)
    }

    /// The one-file module formatted for `include!()`.
    pub(crate) fn code(&self) -> String {
        format!(
            "{}{}",
            banner(&self.source, self.header_note),
            self.bodies.apply(&render_tokens(&self.tokens))
        )
    }

    pub(crate) fn into_file(self) -> RustFile {
        RustFile {
            context: std::rc::Rc::new(FileContext {
                banner: banner(&self.source, self.header_note),
                bodies: self.bodies,
            }),
            tokens: self.tokens,
        }
    }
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

#[cfg(any(all(test, feature = "pretty"), feature = "leptos", feature = "dioxus"))]
use crate::backend::ComponentModulePlan;
#[cfg(any(feature = "leptos", feature = "dioxus", feature = "tooling"))]
use crate::model::JsPropertyType;
use crate::{
    Error,
    backend::{
        BackendOutput, Children, Content, ElementCode, Erased, Helper, Interop, ModuleCode, Setters,
    },
    model::{
        Attribute, Detail, Element, Event, Field, HostKind, HostValue, JsonShape, Named, Presence,
        Slot, UnionMember, ValueKind,
    },
};

#[cfg(feature = "maud")]
pub(crate) type DataAttributes = std::collections::BTreeSet<sofi_types::codegen::DataAttributeName>;

/// The script data for one module, with URLs already resolved by specifier.
#[derive(Debug)]
pub(crate) struct ModuleImports<'a> {
    pub(crate) json: String,
    pub(crate) preload_urls: std::collections::BTreeMap<&'a str, String>,
}

/// Where a generated module comes from: the `source` its header names and the
/// `imports` its scripts load.
#[derive(Debug)]
pub(crate) struct ModuleOptions<'a> {
    /// What the header says the module is generated from.
    pub(crate) source: &'a str,
    /// The import map and preload hints, omitted for the bundle loader.
    pub(crate) imports: Option<ModuleImports<'a>>,
    /// The public entry of a self-contained bundle produced by sync.
    #[cfg(feature = "maud")]
    pub(crate) bundle_url: Option<&'a str>,
    #[cfg(feature = "maud")]
    pub(crate) data_attributes: Option<&'a DataAttributes>,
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

/// The generated source and the names allocated while emitting it.
pub(crate) struct ModuleOutput {
    pub(crate) source: ModuleSource,
    pub(crate) diagnostics: Vec<crate::Diagnostic>,
    #[cfg(any(feature = "pretty", feature = "build"))]
    pub(crate) structs: Vec<String>,
    #[cfg(feature = "build")]
    tag_variants: Option<Vec<Ident>>,
}

/// The Rust module for `elements`, with `backend` behind one vtable so this
/// is compiled once and not per backend.
pub(crate) fn generate_module(
    elements: &[Element],
    dependencies: &[Element],
    backend: &dyn Erased,
    ModuleOptions {
        source,
        imports,
        #[cfg(feature = "maud")]
        bundle_url,
        #[cfg(feature = "maud")]
        data_attributes,
        strip_prefix,
        meta,
        serde,
        tokens_css,
    }: ModuleOptions<'_>,
) -> Result<ModuleOutput, Error> {
    let mut json = Json::new(backend.interop(), serde);
    let (property, event, tag, style_types) =
        reserve_metadata(elements, backend, (imports.is_some(), meta), &mut json.taken);
    let (structs, diagnostics) = struct_names(elements, backend, &mut json.taken, strip_prefix);
    let refs = alloc_refs(&structs, backend, &mut json);
    let (content, html_ident) = element_content(backend.content(), elements, &mut json.taken);
    let slotted = slot_types(elements, &mut json.taken, backend.setters());
    let (buf_name, opt_str, opt_num) = opt_idents(elements, backend.setters(), &mut json.taken);
    let event_enums = event_enum_idents(elements, &structs, &mut json.taken);
    let (enums, alias_items) = attribute_enums(elements, &structs, &mut json);
    let alias_items = alias_items.into_iter().flatten().flatten();
    let (tag_variants, scripts) = tag
        .as_ref()
        .zip(imports.as_ref())
        .map(|(tag, imports)| scripts::items((elements, &structs), dependencies, tag, imports))
        .unzip();
    let element_ctx = ElementGenContext {
        elements,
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
        #[cfg(feature = "maud")]
        bundle_url,
        #[cfg(feature = "maud")]
        data_attributes,
        #[cfg(feature = "askama")]
        html: html_ident.as_ref(),
    };
    let (items, element_fields) = generate_elements(&element_ctx, &mut json);
    let events = all_events(elements, &structs, (event.as_ref(), &event_enums), &mut json);
    let codes: Vec<_> =
        element_fields.iter().zip(&refs).map(|(fields, name)| fields.code(name.as_ref())).collect();
    let handles = client_ref::handles(&codes, &mut json);
    let (renders, module) = backend_items(
        &element_ctx,
        &codes,
        #[cfg(any(feature = "leptos", feature = "dioxus"))]
        &json,
    );
    #[cfg(any(feature = "leptos", feature = "dioxus"))]
    let (module, components) = with_components(module);
    let html = html_ident
        .as_ref()
        .map(|name| html_enum(name, &json.taken.fresh("Renders"), &structs, backend.setters()));
    if html.is_some()
        || buf_name.is_some()
        || (tag.is_some() && !(elements.is_empty() && dependencies.is_empty()))
    {
        json.require(Helper::WriteEscaped);
    }
    let output = json.finish(module);
    let prelude = module_prelude(&element_ctx, html.as_ref(), event.as_ref(), &output.helpers);
    let import_map_code = imports.as_ref().map(|imports| scripts::import_map(&imports.json));
    let tokens_mod = tokens_module(tokens_css, strip_prefix);
    let types = output.items;
    let module_tokens = output.tokens;
    let helpers = output.helpers.iter().map(|helper| helper.item());
    let tokens = quote! {
        #prelude
        #tokens_mod
        #(#alias_items)*
        #(#types)*
        #(#items)*
        #(#events)*
        #(#renders)*
        #handles
        #import_map_code
        #scripts
        #module_tokens
        #(#helpers)*
    };
    let source = build_module_source(
        (tokens, output.bodies),
        (source, backend.header_note()),
        #[cfg(feature = "pretty")]
        refs,
        #[cfg(any(feature = "leptos", feature = "dioxus"))]
        components,
    )?;
    Ok(ModuleOutput {
        source,
        diagnostics,
        #[cfg(any(feature = "pretty", feature = "build"))]
        structs: structs.iter().map(ToString::to_string).collect(),
        #[cfg(feature = "build")]
        tag_variants,
    })
}

/// Computes the Rust struct name (`Ident` string) each element in `elements` would get.
#[cfg(feature = "tooling")]
pub(crate) fn element_struct_names(
    elements: &[Element],
    backend: &dyn Erased,
    (imports, strip_prefix, meta): (bool, Option<&str>, bool),
) -> Vec<String> {
    let json = &mut Json::new(backend.interop(), false);
    drop(reserve_metadata(elements, backend, (imports, meta), &mut json.taken));
    let (structs, _) = struct_names(elements, backend, &mut json.taken, strip_prefix);
    structs.into_iter().map(|id| id.to_string()).collect()
}

// `--used` must reserve exactly the same names, in the same order, as generation.
fn reserve_metadata(
    elements: &[Element],
    backend: &dyn Erased,
    (imports, meta): (bool, bool),
    taken: &mut TypeNames,
) -> (Option<Ident>, Option<Ident>, Option<Ident>, StyleTypes) {
    let meta = meta || backend.setters() == Setters::Omitted;
    let property = (meta && elements.iter().any(|el| !el.properties.is_empty()))
        .then(|| taken.fresh("Property"));
    let event =
        (meta && elements.iter().any(|el| !el.events.is_empty())).then(|| taken.fresh("Event"));
    let tag = (imports && backend.scripts() == Scripts::Included).then(|| taken.fresh("Tag"));
    (property, event, tag, style_types(elements, taken, meta))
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

fn module_prelude(
    ctx: &ElementGenContext<'_>,
    html: Option<&TokenStream>,
    event: Option<&Ident>,
    helpers: &std::collections::BTreeSet<Helper>,
) -> TokenStream {
    let property = ctx.property.map(property_struct);
    let slot_code = ctx.slotted.map(slot_items);
    let event = event.map(event_struct);
    let style_structs = ctx.style_types.structs();
    let buf_code = ctx.buf.map(|b| element_buf(b, helpers.contains(&Helper::JsNumber)));
    let opt_traits_code = ctx.opt_str.map(|s| opt_traits(s, ctx.opt_num));
    let globals = ctx.buf.map(|_| globals_macro(ctx.elements.iter().any(touches_deprecated)));
    quote! {
        #globals
        #buf_code
        #opt_traits_code
        #property
        #html
        #slot_code
        #event
        #style_structs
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
    (tokens, bodies): (TokenStream, Bodies),
    (source, header_note): (&str, &'static str),
    #[cfg(feature = "pretty")] refs: Vec<Option<Ident>>,
    #[cfg(any(feature = "leptos", feature = "dioxus"))] components: Option<ComponentModulePlan>,
) -> Result<ModuleSource, Error> {
    let bodies = bodies.verify(&tokens)?;
    let tokens = allow_generated(tokens);
    Ok(ModuleSource {
        tokens,
        source: source.to_owned(),
        header_note,
        bodies,
        #[cfg(feature = "pretty")]
        ref_names: refs.into_iter().map(|name| name.map(|name| name.to_string())).collect(),
        #[cfg(any(feature = "leptos", feature = "dioxus"))]
        components,
        #[cfg(all(test, feature = "pretty", not(any(feature = "leptos", feature = "dioxus"))))]
        components: None,
    })
}

struct ElementGenContext<'a> {
    elements: &'a [Element],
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
    #[cfg(feature = "maud")]
    bundle_url: Option<&'a str>,
    #[cfg(feature = "maud")]
    data_attributes: Option<&'a DataAttributes>,
    #[cfg(feature = "askama")]
    html: Option<&'a Ident>,
}

fn generate_elements<'a>(
    ctx: &ElementGenContext<'a>,
    json: &mut Json,
) -> (Vec<TokenStream>, Vec<ElementFields<'a>>) {
    ctx.elements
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

fn backend_items(
    ctx: &ElementGenContext<'_>,
    codes: &[ElementCode<'_>],
    #[cfg(any(feature = "leptos", feature = "dioxus"))] json: &Json,
) -> (Vec<TokenStream>, BackendOutput) {
    let backend = ctx.backend;
    #[cfg(any(feature = "leptos", feature = "dioxus"))]
    let reserved_types = Json::new(backend.interop(), false).taken.0.taken;
    let view = ModuleCode {
        elements: codes,
        #[cfg(feature = "maud")]
        bundle_url: ctx.bundle_url,
        #[cfg(feature = "maud")]
        data_attributes: ctx.data_attributes,
        #[cfg(any(feature = "maud", feature = "askama"))]
        tag: ctx.tag,
        #[cfg(feature = "askama")]
        html: ctx.html,
        #[cfg(any(feature = "leptos", feature = "dioxus"))]
        parent_types: json
            .taken
            .0
            .taken
            .iter()
            .filter(|name| !reserved_types.contains(*name))
            .map(String::as_str)
            .collect(),
    };
    let renders =
        view.elements.iter().map(|code| backend.element_items(code.struct_name)).collect();
    (renders, backend.module_items(&view))
}

#[cfg(any(feature = "leptos", feature = "dioxus"))]
fn with_components(mut module: BackendOutput) -> (BackendOutput, Option<ComponentModulePlan>) {
    let components = module.component_module.take().map(|ir| {
        let (tokens, plan) = ir.into_tokens_and_plan();
        let existing = core::mem::take(&mut module.tokens);
        module.tokens = quote! { #existing #tokens };
        plan
    });
    (module, components)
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
        json.emitted_enums.record(id.to_string());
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
            #[cfg(feature = "maud")]
            bundle_url: None,
            #[cfg(feature = "maud")]
            data_attributes: None,
            strip_prefix: None,
            meta: false,
            serde: false,
            tokens_css: &[],
        };
        let module_source = generate_module(&[], &[], &crate::Html, module_options).unwrap().source;
        let output = module_source.code();
        let (banner, code) = output.split_once("\n\n").unwrap();
        assert!(super::GENERATED_HEADER.starts_with("//"));
        assert_eq!(banner, r"// Generated by sofi from café\r\nlabels\t2026.json. Do not edit.");
        #[cfg(feature = "pretty")]
        assert_eq!(code, prettyplease::unparse(&module_source.parse_file().unwrap()));
        #[cfg(not(feature = "pretty"))]
        assert_eq!(code, module_source.tokens.to_string());
    }

    #[test]
    fn standalone_module_has_no_inner_attributes() {
        let module_options = ModuleOptions {
            source: "fixtures/button.json",
            imports: None,
            #[cfg(feature = "maud")]
            bundle_url: None,
            #[cfg(feature = "maud")]
            data_attributes: None,
            strip_prefix: None,
            meta: false,
            serde: false,
            tokens_css: &[],
        };
        let module_source = generate_module(&[], &[], &crate::Html, module_options).unwrap().source;
        let standalone = module_source.into_file().raw();
        assert!(
            standalone.starts_with("// Generated by sofi from fixtures/button.json. Do not edit.")
        );
        assert!(!standalone.contains("#!["));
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

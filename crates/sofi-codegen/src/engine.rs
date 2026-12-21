//! Emits Rust from selected, resolved custom elements.
//!
//! [`PreparedModule::emit`] takes all inputs in memory. It returns [`Generated`]
//! files that the caller can render immediately or pass through an external
//! formatter. Parsing manifests and placing files are the caller's responsibility.

use deunicode::deunicode_with_tofu;
use heck::{ToSnakeCase, ToUpperCamelCase};
use proc_macro2::{Ident, Span, TokenStream};
use quote::{format_ident, quote};

pub use crate::backend::Scripts;
use crate::ir::Deprecated;
use sofi_types::{
    codegen::{Diagnostic, Member},
    reconcile::GENERATED_HEADER,
};

#[cfg(feature = "build")]
mod bundle;
#[cfg(feature = "build")]
pub use bundle::bundle_source;
mod client_ref;
mod content;
mod css;
mod docs;
mod element;
mod enums;
mod error;
#[cfg(feature = "pretty")]
mod files;
mod global_attributes;
#[cfg(feature = "tooling")]
pub mod tooling;
#[cfg(feature = "maud")]
pub(crate) use global_attributes::ssr_schema;
mod idents;
mod json;
mod pretty;
mod scripts;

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
use error::GenerationError;
#[cfg(any(feature = "leptos", feature = "dioxus"))]
pub(crate) use files::idents;
#[cfg(feature = "pretty")]
pub use files::{Gating, Link, ModuleLayout};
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

// Consecutive ordinals distinguish a first sighting from a repeat without a second lookup.
type Seen<T> = std::collections::BTreeMap<T, usize>;

fn record<T: Ord>(seen: &mut Seen<T>, key: T) -> bool {
    let next = seen.len();
    *seen.entry(key).or_insert(next) == next
}

/// A generated module token stream with its `view!` and `rsx!` bodies still placeholders:
/// printing flattens a macro body onto one line, so each file of the module
/// gets its bodies after any split.
struct ModuleSource {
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

/// The split files of one manifest share the same verified substitutions.
#[derive(Debug)]
struct FileContext {
    banner: String,
    bodies: VerifiedBodies,
}

fn banner(source: &str, note: &str) -> String {
    format!("{GENERATED_HEADER} from {}. Do not edit.{note}\n\n", source.escape_debug())
}

/// Holds one generated file with its checked markup substitutions.
///
/// # Examples
///
/// ```
/// use sofi_codegen::{Html, engine::{PreparedModule, RustFile}};
/// let file: RustFile = PreparedModule::new("kit.json", &[]).emit(&Html)?.root;
/// let code = file.included();
/// # Ok::<(), sofi_types::codegen::Error>(())
/// ```
#[derive(Debug)]
pub struct RustFile {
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
    /// Returns formatter input with opaque placeholders for multiline markup bodies.
    ///
    /// For final source, use [`Self::included`] or pass the formatted result to [`Self::formatted`].
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_codegen::{Html, engine::PreparedModule};
    /// let file = PreparedModule::new("kit.json", &[]).emit(&Html)?.root;
    /// let formatter_input = file.raw();
    /// # Ok::<(), sofi_types::codegen::Error>(())
    /// ```
    #[must_use]
    pub fn raw(&self) -> String {
        format!("{}{}", self.context.banner, raw_items(&self.tokens))
    }

    /// Restores multiline markup bodies in this file's externally formatted [`Self::raw`] source.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_codegen::{Html, engine::PreparedModule};
    /// let file = PreparedModule::new("kit.json", &[]).emit(&Html)?.root;
    /// let source = file.formatted(&file.raw());
    /// # Ok::<(), sofi_types::codegen::Error>(())
    /// ```
    #[must_use]
    pub fn formatted(&self, code: &str) -> String {
        // The manifest name in the first line is not part of the verified tokens.
        let (header, items) = code.split_once('\n').unwrap_or((code, ""));
        format!("{header}\n{}", self.context.bodies.apply(items))
    }

    /// Renders final Rust in memory, using prettyplease when `pretty` is enabled.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_codegen::{Html, engine::PreparedModule};
    /// let file = PreparedModule::new("kit.json", &[]).emit(&Html)?.root;
    /// let source = file.included();
    /// # Ok::<(), sofi_types::codegen::Error>(())
    /// ```
    #[must_use]
    pub fn included(&self) -> String {
        format!(
            "{}{}",
            self.context.banner,
            self.context.bodies.apply(&render_tokens(&self.tokens))
        )
    }
}

impl ModuleSource {
    #[cfg(feature = "pretty")]
    fn parse_file(&self) -> Result<syn::File, GenerationError> {
        syn::parse2(self.tokens.clone()).map_err(GenerationError::Emit)
    }

    fn into_file(self) -> RustFile {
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

pub(crate) fn host_property_type(host: &HostValue) -> (TokenStream, PropertyStorage) {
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

#[cfg(any(all(test, feature = "pretty"), feature = "leptos", feature = "dioxus"))]
use crate::backend::ComponentModulePlan;
use crate::ir::JsPropertyType;
use crate::{
    Error,
    backend::{
        BackendOutput, Children, Content, ElementCode, Erased, Helper, Interop, ModuleCode, Setters,
    },
    ir::{
        Attribute, Detail, Element, Event, Field, HostKind, HostValue, JsonShape, Named, Presence,
        Slot, UnionMember, ValueKind,
    },
};

#[cfg(feature = "maud")]
pub(crate) type DataAttributes = std::collections::BTreeSet<sofi_types::codegen::DataAttributeName>;

/// Supplies an import map and preload URLs resolved by module specifier.
///
/// # Examples
///
/// ```
/// use sofi_codegen::engine::{ModuleImports, PreparedModule};
/// let mut kit = PreparedModule::new("kit.json", &[]);
/// kit.imports = Some(ModuleImports {
///     json: r#"{"imports":{"kit/":"/ui/"}}"#.into(),
///     preload_urls: [("kit/panel.js", "/ui/panel.js".into())].into(),
/// });
/// ```
#[derive(Debug)]
pub struct ModuleImports<'a> {
    /// Serialized import map for the module's script helpers.
    pub json: String,
    /// Public preload URLs keyed by the exact import specifier.
    pub preload_urls: std::collections::BTreeMap<&'a str, String>,
}

/// Describes one module after selection, renaming, type resolution and import planning.
///
/// The order of `elements` determines which builder gets an unsuffixed name.
/// Dependencies supply script registrations only, never additional builders.
///
/// # Examples
///
/// ```
/// use sofi_codegen::{Html, engine::PreparedModule, ir::{Element, Module, ModulePath}};
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let module = Module::Path(ModulePath::new("./panel.js"));
/// let elements = [Element::new("x-panel".parse()?, module)];
/// let kit = PreparedModule {
///     strip_prefix: Some("x-"),
///     ..PreparedModule::new("kit.json", &elements)
/// };
/// let output = kit.emit(&Html)?;
/// syn::parse_file(&output.root.included())?;
/// # Ok(())
/// # }
/// ```
#[derive(Debug)]
pub struct PreparedModule<'a> {
    /// What the header says the module is generated from.
    pub source: &'a str,
    /// Selected elements, in manifest order.
    pub elements: &'a [Element],
    /// Reachable elements outside the selection, in registration order.
    pub dependencies: &'a [Element],
    /// Import map and preload hints, omitted for a bundle loader.
    pub imports: Option<ModuleImports<'a>>,
    /// Public entry point of a self-contained Maud bundle.
    #[cfg(feature = "maud")]
    pub bundle_url: Option<&'a str>,
    /// Explicit `data-*` names accepted by typed Maud templates.
    #[cfg(feature = "maud")]
    pub data_attributes:
        Option<&'a std::collections::BTreeSet<sofi_types::codegen::DataAttributeName>>,
    /// Literal manifest tag prefix to omit from Rust element names.
    pub strip_prefix: Option<&'a str>,
    /// Emit reflection metadata for properties, events, slots, parts, states and CSS properties.
    pub meta: bool,
    /// Emit manual Serde implementations on literal-union enums.
    pub serde: bool,
    /// Contents of stylesheets scanned for `pub mod tokens`.
    pub tokens_css: &'a [String],
    /// Split the module into linked files instead of one self-contained file.
    #[cfg(feature = "pretty")]
    pub split: Option<ModuleLayout<'a>>,
}

impl<'a> PreparedModule<'a> {
    /// Prepares a single file with no import map or optional metadata.
    ///
    /// # Examples
    ///
    /// ```
    /// let kit = sofi_codegen::engine::PreparedModule::new("kit.json", &[]);
    /// assert!(kit.imports.is_none());
    /// ```
    #[must_use]
    pub fn new(source: &'a str, elements: &'a [Element]) -> Self {
        Self {
            source,
            elements,
            dependencies: &[],
            imports: None,
            #[cfg(feature = "maud")]
            bundle_url: None,
            #[cfg(feature = "maud")]
            data_attributes: None,
            strip_prefix: None,
            meta: false,
            serde: false,
            tokens_css: &[],
            #[cfg(feature = "pretty")]
            split: None,
        }
    }

    /// Emits all Rust files for a built-in backend, without formatting them externally.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Internal`] if a markup placeholder cannot be substituted
    /// unambiguously or the generated syntax cannot be split as requested.
    ///
    /// # Examples
    ///
    /// ```
    /// use sofi_codegen::{Html, engine::PreparedModule};
    /// let output = PreparedModule::new("kit.json", &[]).emit(&Html)?;
    /// let module = output.root.included();
    /// # Ok::<(), sofi_types::codegen::Error>(())
    /// ```
    pub fn emit(&self, backend: &impl crate::Backend) -> Result<Generated, Error> {
        emit(self, backend).map_err(|error| error.in_manifest(self.source))
    }
}

/// Holds a generated module and diagnostics in memory, before placement or external formatting.
///
/// # Examples
///
/// ```
/// use sofi_codegen::{Html, engine::{Generated, PreparedModule}};
/// let output: Generated = PreparedModule::new("kit.json", &[]).emit(&Html)?;
/// assert!(output.diagnostics.is_empty());
/// # Ok::<(), sofi_types::codegen::Error>(())
/// ```
#[derive(Debug)]
pub struct Generated {
    /// The entire module, or `mod.rs` for a split module.
    pub root: RustFile,
    /// Nonfatal type, backend and name diagnostics in reporting order.
    pub diagnostics: Vec<Diagnostic>,
    /// Sibling files by name, empty for a single-file module.
    #[cfg(feature = "pretty")]
    pub files: Vec<(String, RustFile)>,
    /// Required Cargo feature dependencies for per-element gating.
    #[cfg(feature = "pretty")]
    pub features: Option<std::collections::BTreeMap<String, Vec<String>>>,
    /// Builder and registration variant names for each selected element in input order.
    #[cfg(feature = "build")]
    pub names: Vec<(String, String)>,
}

fn emit(input: &PreparedModule<'_>, backend: &dyn Erased) -> Result<Generated, GenerationError> {
    let elements = input.elements;
    let output = generate_module(backend, input)?;
    let interop = backend.interop();
    let diagnostics = elements
        .iter()
        .flat_map(|element| unresolved(element, interop))
        .chain(backend.diagnostics(elements))
        .chain(output.diagnostics)
        .collect();
    #[cfg(feature = "pretty")]
    let (root, files, features) = match input.split {
        Some(layout) => {
            let split = files::split_with(output.source, elements, &output.structs, layout)?;
            (split.shared, split.files, split.features)
        }
        None => (output.source.into_file(), Vec::new(), None),
    };
    #[cfg(not(feature = "pretty"))]
    let root = output.source.into_file();
    #[cfg(feature = "build")]
    let names = {
        // The build catalog recognizes variant mentions even for backends without a Tag enum.
        let variants = output.tag_variants.unwrap_or_else(|| scripts::variants(elements.iter()));
        output.structs.into_iter().zip(variants.into_iter().map(|name| name.to_string())).collect()
    };
    Ok(Generated {
        root,
        diagnostics,
        #[cfg(feature = "pretty")]
        files,
        #[cfg(feature = "pretty")]
        features,
        #[cfg(feature = "build")]
        names,
    })
}

fn unmodelled_property_type(ty: &JsPropertyType) -> Option<&str> {
    let JsPropertyType::Unmodelled { text, .. } = ty else { return None };
    Some(text)
}

/// [`Diagnostic::Unresolved`] for each attribute and each writable property
/// of `element` whose type is not modelled. Readonly properties are left out:
/// markup cannot set them. So are all properties when `interop` is
/// [`Interop::ServerOnly`]: the backend does not read them.
fn unresolved(element: &Element, interop: Interop) -> impl Iterator<Item = Diagnostic> {
    let diagnostic = |member, name: &str, ty: &str| {
        // The evaluator substitutes class defaults in the non-nullish type text.
        (!matches!(ty, "" | "unknown" | "any")).then(|| Diagnostic::Unresolved {
            tag: element.tag.clone(),
            member,
            name: name.to_owned(),
            ty: ty.to_owned(),
        })
    };
    let attributes = element.attributes.iter().filter_map(move |attribute| {
        diagnostic(Member::Attribute, &attribute.name, attribute.ty.kind.unmodelled()?)
    });
    let properties = element
        .properties
        .iter()
        .filter(|property| property.access == crate::ir::Access::ReadWrite)
        .filter(move |_| interop == Interop::ClientReaders)
        .filter_map(move |property| {
            diagnostic(Member::Property, &property.name, unmodelled_property_type(&property.ty)?)
        });
    attributes.chain(properties)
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
struct ModuleOutput {
    source: ModuleSource,
    diagnostics: Vec<Diagnostic>,
    #[cfg(any(feature = "pretty", feature = "build"))]
    structs: Vec<String>,
    #[cfg(feature = "build")]
    tag_variants: Option<Vec<Ident>>,
}

/// The Rust module for `elements`, with `backend` behind one vtable so this
/// is compiled once and not per backend.
fn generate_module(
    backend: &dyn Erased,
    input: &PreparedModule<'_>,
) -> Result<ModuleOutput, GenerationError> {
    let elements = input.elements;
    let imports = input.imports.as_ref();
    let strip_prefix = input.strip_prefix;
    let mut json = Json::new(backend.interop(), input.serde);
    let (property, event, tag, style_types) =
        reserve_metadata(elements, backend, (imports.is_some(), input.meta), &mut json.taken);
    let (structs, diagnostics) = struct_names(elements, backend, &mut json.taken, strip_prefix);
    let refs = alloc_refs(&structs, backend, &mut json);
    let (content, html_ident) = element_content(backend.content(), elements, &mut json.taken);
    let slotted = slot_types(elements, &mut json.taken, backend.setters());
    let (buf_name, opt_str, opt_num) = opt_idents(elements, backend.setters(), &mut json.taken);
    let event_enums = event_enum_idents(elements, &structs, &mut json.taken);
    let (enums, alias_items) = attribute_enums(elements, &structs, &mut json);
    let alias_items = alias_items.into_iter().flatten().flatten();
    let (tag_variants, scripts) = scripts::items(input, &structs, tag.as_ref()).unzip();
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
        bundle_url: input.bundle_url,
        #[cfg(feature = "maud")]
        data_attributes: input.data_attributes,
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
        || (tag.is_some() && !(elements.is_empty() && input.dependencies.is_empty()))
    {
        json.require(Helper::WriteEscaped);
    }
    let output = json.finish(module);
    let prelude = module_prelude(&element_ctx, html.as_ref(), event.as_ref(), &output.helpers);
    let import_map_code = imports.map(|imports| crate::import_map(&imports.json));
    let tokens_mod = tokens_module(input.tokens_css, strip_prefix);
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
        (input.source, backend.header_note()),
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
fn element_struct_names(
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
        .any(|attr| matches!(attr.ty.kind.markup_format(), crate::ir::AttributeFormat::Number))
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
) -> Result<ModuleSource, GenerationError> {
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
            .keys()
            .filter(|name| !reserved_types.contains_key(*name))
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
        record(&mut json.emitted_enums, id.to_string());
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
    use crate::engine::{
        PreparedModule, UnionMember,
        enums::variants,
        idents::{field_base, pascal},
    };

    #[test]
    fn manifest_names_stay_on_the_header_line() {
        let input = PreparedModule::new("café\r\nlabels\t2026.json", &[]);
        let file = input.emit(&crate::Html).unwrap().root;
        let output = file.included();
        let (banner, code) = output.split_once("\n\n").unwrap();
        assert!(crate::engine::GENERATED_HEADER.starts_with("//"));
        assert_eq!(banner, r"// Generated by sofi from café\r\nlabels\t2026.json. Do not edit.");
        #[cfg(feature = "pretty")]
        assert_eq!(code, prettyplease::unparse(&syn::parse2(file.tokens).unwrap()));
        #[cfg(not(feature = "pretty"))]
        assert_eq!(code, file.tokens.to_string());
    }

    #[cfg(feature = "leptos")]
    #[test]
    fn emission_failure_names_the_prepared_manifest() {
        use crate::ir::{Element, Module, ModulePath};

        let module = Module::Path(ModulePath::new("./panel.js"));
        let panel = Element {
            summary: Some("__sofi_body_XPanel_view".to_owned()),
            ..Element::new("x-panel".parse().unwrap(), module)
        };
        let error = PreparedModule::new("kit.json", &[panel]).emit(&crate::Leptos).unwrap_err();
        assert_eq!(error.diagnostic_path(), Some(std::path::Path::new("kit.json")));
        assert_eq!(error.diagnostic_code(), "SOFI0512");
    }

    #[test]
    fn standalone_module_has_no_inner_attributes() {
        let input = PreparedModule::new("fixtures/button.json", &[]);
        let standalone = input.emit(&crate::Html).unwrap().root.raw();
        assert!(
            standalone.starts_with("// Generated by sofi from fixtures/button.json. Do not edit.")
        );
        assert!(!standalone.contains("#!["));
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

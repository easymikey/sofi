//! Rust emission for selected, resolved custom elements.
//!
//! [`PreparedModule::emit`] takes all inputs in memory. It returns [`Generated`]
//! files that the caller can render immediately or pass through an external
//! formatter. Parsing manifests and placing files are the caller's responsibility.

#[cfg(feature = "build")]
mod bundle;
mod client_ref;
mod content;
mod css;
pub(crate) mod docs;
mod element;
mod error;
#[cfg(feature = "pretty")]
pub(crate) mod files;
pub(crate) mod global_attributes;
pub(crate) mod ident;
pub(crate) mod json;
mod plan;
pub(crate) mod pretty;
mod scripts;
#[cfg(feature = "tooling")]
pub mod tooling;
mod union;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::rc::Rc;

use proc_macro2::{Ident, TokenStream};
use quote::{format_ident, quote};
#[cfg(feature = "maud")]
use sofi_types::codegen::DataAttributeName;
use sofi_types::{
    codegen::{Diagnostic, Error, Member},
    reconcile::GENERATED_HEADER,
};

#[cfg(any(all(test, feature = "pretty"), feature = "leptos", feature = "dioxus"))]
use crate::backend::ComponentPlan;
use crate::{
    backend::{
        Backend, BackendOutput, ElementCode, Erased, Interop, ModuleCode, Setters, WriterHelper,
    },
    ir::{
        Access, Attribute, Element, HostKind, HostValue, JsPropertyType, JsonShape, UnionMember,
        ValueKind,
    },
};
use element::{ElementFields, NamedElement};
use error::GenerationError;
#[cfg(any(feature = "leptos", feature = "dioxus"))]
use ident::TypeNames;
use json::TypeEmitter;
use plan::ModuleNames;
use pretty::{Bodies, VerifiedBodies};

pub use crate::backend::Scripts;
#[cfg(feature = "build")]
pub use bundle::bundle_source;
#[cfg(feature = "pretty")]
pub use files::{Gating, Link, ModuleLayout};

// Consecutive ordinals distinguish a first sighting from a repeat without a second lookup.
type Seen<T> = BTreeMap<T, usize>;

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
    components: Option<ComponentPlan>,
}

impl fmt::Debug for ModuleSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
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
    context: Rc<FileContext>,
    tokens: TokenStream,
}

// Avoid making rustfmt track every span on one enormous line. Only split at
// item boundaries, never inside a literal or a macro body.
fn raw_items(tokens: &TokenStream) -> impl fmt::Display + '_ {
    fmt::from_fn(|f| docs::write_raw_items(tokens, f))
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
            context: Rc::new(FileContext {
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

fn host_type(host: &HostValue) -> (TokenStream, PropertyStorage) {
    match host.kind {
        HostKind::Element => (quote! { web_sys::Element }, PropertyStorage::Host),
        HostKind::Date => (quote! { js_sys::Date }, PropertyStorage::Host),
        HostKind::Function => (quote! { js_sys::Function }, PropertyStorage::Host),
        HostKind::Opaque => (quote! { wasm_bindgen::JsValue }, PropertyStorage::Raw),
    }
}

/// The Rust type of a read-write JS property of `kind` and where it may live.
#[must_use]
fn value_type(kind: &ValueKind) -> (TokenStream, PropertyStorage) {
    match kind {
        ValueKind::String => (quote! { String }, PropertyStorage::Send),
        ValueKind::Number => (quote! { f64 }, PropertyStorage::Send),
        ValueKind::Boolean => (quote! { bool }, PropertyStorage::Send),
        ValueKind::JsOnly(host) => host_type(host),
        ValueKind::Union(_)
        | ValueKind::Alias { .. }
        | ValueKind::Json(_)
        | ValueKind::Unknown(_) => (quote! { wasm_bindgen::JsValue }, PropertyStorage::Raw),
    }
}

/// The Rust type of a [`JsPropertyType`] and where it may live.
#[cfg(any(feature = "leptos", feature = "dioxus", feature = "tooling"))]
#[must_use]
pub(crate) fn property_type(ty: &JsPropertyType) -> (TokenStream, PropertyStorage) {
    match ty {
        JsPropertyType::Modelled(value) => value_type(&value.kind),
        JsPropertyType::JsOnly { host, .. } => host_type(host),
        JsPropertyType::OnlyNullish { fallback: Some(fallback), .. } => value_type(&fallback.kind),
        JsPropertyType::OnlyNullish { fallback: None, .. }
        | JsPropertyType::Unmodelled { .. }
        | JsPropertyType::Untyped => (quote! { wasm_bindgen::JsValue }, PropertyStorage::Raw),
    }
}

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
    pub preload_urls: BTreeMap<&'a str, String>,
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
    /// Public stylesheet URLs in package declaration order.
    pub stylesheets: &'a [String],
    /// Public entry point of a self-contained Maud bundle.
    #[cfg(feature = "maud")]
    pub bundle_url: Option<&'a str>,
    /// Explicit `data-*` names accepted by typed Maud templates.
    #[cfg(feature = "maud")]
    pub data_attributes: Option<&'a BTreeSet<DataAttributeName>>,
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
            stylesheets: &[],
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
    pub fn emit(&self, backend: &impl Backend) -> Result<Generated, Error> {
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
    pub features: Option<BTreeMap<String, Vec<String>>>,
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
            let split = files::split(output.source, elements, &output.structs, layout)?;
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
        .filter(|property| property.access == Access::ReadWrite)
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
    let (names, type_names) = ModuleNames::plan(input, backend);
    let builders = &names.builders;
    let mut emitter = TypeEmitter::new(backend.interop(), input.serde, type_names);
    let (attribute_enums, alias_items) = attribute_enums(elements, &builders.structs, &mut emitter);
    let alias_items = alias_items.into_iter().flatten().flatten();
    let (tag_variants, scripts) =
        scripts::items(input, &builders.structs, builders.tag.as_ref()).unzip();
    let context = ElementContext {
        input,
        backend,
        names: &names,
        attribute_enums: &attribute_enums,
        tag_variants: tag_variants.as_deref(),
    };
    let (items, element_fields) = generate_elements(&context, &mut emitter);
    let events = all_events(elements, &names, &mut emitter);
    let element_code: Vec<_> = element_fields
        .iter()
        .zip(&names.refs)
        .map(|(fields, name)| fields.code(name.as_ref()))
        .collect();
    let handles = client_ref::handles(&element_code, &mut emitter);
    let (renders, module) = backend_items(
        &context,
        &element_code,
        #[cfg(any(feature = "leptos", feature = "dioxus"))]
        &emitter.names,
    );
    #[cfg(any(feature = "leptos", feature = "dioxus"))]
    let (module, components) = with_components(module);
    // A user-defined type named `Renders` takes precedence over the marker trait.
    let html = names.html.as_ref().map(|name| {
        content::html_enum(
            name,
            &emitter.names.fresh("Renders"),
            &builders.structs,
            backend.setters(),
        )
    });
    if html.is_some()
        || names.setters.is_some()
        || (builders.tag.is_some() && !(elements.is_empty() && input.dependencies.is_empty()))
    {
        emitter.require_writer(WriterHelper::Escaped);
    }
    let output = emitter.finish(module);
    let prelude = module_prelude(&context, html.as_ref(), &output.helpers);
    let import_map_code =
        input.imports.as_ref().map(|imports| crate::scripts::import_map(&imports.json));
    let stylesheets_code = (input.imports.is_some() || !input.stylesheets.is_empty()).then(|| {
        let urls: Vec<&str> = input.stylesheets.iter().map(String::as_str).collect();
        crate::scripts::stylesheets(&urls)
    });
    let tokens_mod = css::tokens_module(input.tokens_css, input.strip_prefix);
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
        #stylesheets_code
        #scripts
        #module_tokens
        #(#helpers)*
    };
    let source = build_module_source(
        (tokens, output.bodies),
        (input.source, backend.header_note()),
        #[cfg(feature = "pretty")]
        names.refs,
        #[cfg(any(feature = "leptos", feature = "dioxus"))]
        components,
    )?;
    Ok(ModuleOutput {
        source,
        diagnostics: names.builders.diagnostics,
        #[cfg(any(feature = "pretty", feature = "build"))]
        structs: names.builders.structs.iter().map(ToString::to_string).collect(),
        #[cfg(feature = "build")]
        tag_variants,
    })
}

fn module_prelude(
    context: &ElementContext<'_>,
    html: Option<&TokenStream>,
    helpers: &BTreeSet<WriterHelper>,
) -> TokenStream {
    let builders = &context.names.builders;
    let property = builders.property.as_ref().map(element::property_struct);
    let slot_code = context.names.slotted.as_ref().map(content::slot_items);
    let event = builders.event.as_ref().map(element::event_struct);
    let style_structs = builders.style_types.structs();
    let setters = context.names.setters.as_ref();
    let buf_code = setters
        .map(|s| global_attributes::element_buf(&s.buf, helpers.contains(&WriterHelper::JsNumber)));
    let opt_traits_code =
        setters.map(|s| global_attributes::opt_traits(&s.opt_str, s.opt_num.as_ref()));
    let globals = setters.map(|_| {
        global_attributes::setter_macro(context.input.elements.iter().any(docs::touches_deprecated))
    });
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

fn build_module_source(
    (tokens, bodies): (TokenStream, Bodies),
    (source, header_note): (&str, &'static str),
    #[cfg(feature = "pretty")] refs: Vec<Option<Ident>>,
    #[cfg(any(feature = "leptos", feature = "dioxus"))] components: Option<ComponentPlan>,
) -> Result<ModuleSource, GenerationError> {
    let bodies = bodies.verify(&tokens)?;
    let tokens = docs::allow_generated(tokens);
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

struct ElementContext<'a> {
    input: &'a PreparedModule<'a>,
    backend: &'a dyn Erased,
    names: &'a ModuleNames,
    attribute_enums: &'a [Vec<Option<Ident>>],
    tag_variants: Option<&'a [Ident]>,
}

fn generate_elements<'a>(
    context: &ElementContext<'a>,
    emitter: &mut TypeEmitter,
) -> (Vec<TokenStream>, Vec<ElementFields<'a>>) {
    let names = context.names;
    let builders = &names.builders;
    let setters = names.setters.as_ref();
    let opt_str = setters.map(|s| &s.opt_str);
    context
        .input
        .elements
        .iter()
        .zip(&builders.structs)
        .zip(context.attribute_enums)
        .enumerate()
        .map(|(index, ((element, name), attribute_enums))| {
            let element_tag = builders
                .tag
                .as_ref()
                .zip(context.tag_variants.and_then(|variants| variants.get(index)));
            let event_enum = names.event_enums.get(index).and_then(Option::as_ref);
            let named_element = NamedElement {
                element,
                name,
                attribute_enums,
                slotted: names.slotted.as_ref(),
                tag: element_tag,
                buf: setters.map(|s| &s.buf),
                opt_str,
                opt_num: setters.and_then(|s| s.opt_num.as_ref()),
                event_enum,
            };
            let (code, element_fields) =
                element::emit(named_element, context.backend, &names.content, emitter);
            let props = builders.property.as_ref().map(|p| element::properties(element, name, p));
            let style =
                css::style(element, name, &builders.style_types, (&mut emitter.names, opt_str));
            (quote! { #code #props #style }, element_fields)
        })
        .unzip()
}

fn backend_items(
    context: &ElementContext<'_>,
    element_code: &[ElementCode<'_>],
    #[cfg(any(feature = "leptos", feature = "dioxus"))] taken: &TypeNames,
) -> (Vec<TokenStream>, BackendOutput) {
    let backend = context.backend;
    let view = ModuleCode {
        elements: element_code,
        #[cfg(feature = "maud")]
        bundle_url: context.input.bundle_url,
        #[cfg(feature = "maud")]
        stylesheets: context.input.stylesheets,
        #[cfg(feature = "maud")]
        data_attributes: context.input.data_attributes,
        #[cfg(any(feature = "maud", feature = "askama"))]
        tag: context.names.builders.tag.as_ref(),
        #[cfg(feature = "askama")]
        html: context.names.html.as_ref(),
        #[cfg(any(feature = "leptos", feature = "dioxus"))]
        parent_types: taken.parent_types(),
    };
    let renders =
        view.elements.iter().map(|code| backend.element_items(code.struct_name)).collect();
    (renders, backend.module_items(&view))
}

#[cfg(any(feature = "leptos", feature = "dioxus"))]
fn with_components(mut module: BackendOutput) -> (BackendOutput, Option<ComponentPlan>) {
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

fn attribute_enums(
    elements: &[Element],
    structs: &[Ident],
    emitter: &mut TypeEmitter,
) -> AttributeEnums {
    elements
        .iter()
        .zip(structs)
        .map(|(element, name)| {
            element
                .attributes
                .iter()
                .map(|attribute| attribute_enum(attribute, name, emitter))
                .unzip()
        })
        .unzip()
}

/// The enum name of `attribute` of the element struct `name`, and the enum
/// its declared alias adds the first time it appears.
fn attribute_enum(
    attribute: &Attribute,
    name: &Ident,
    emitter: &mut TypeEmitter,
) -> (Option<Ident>, Option<TokenStream>) {
    match &attribute.ty.kind {
        ValueKind::Union(_) => {
            (Some(emitter.names.fresh(&format!("{name}{}", ident::pascal(&attribute.name)))), None)
        }
        ValueKind::Alias { name: declared, members } => alias_enum(declared, members, emitter),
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
    emitter: &mut TypeEmitter,
) -> (Option<Ident>, Option<TokenStream>) {
    let (id, is_new) = emitter.union_alias(declared, members);
    let item = is_new.then(|| {
        emitter.claim_enum(&id);
        union::attribute(&id, None, members, emitter)
    });
    (Some(id), item)
}

/// The event detail types of every element. They come last and carry no
/// `write_json`: names already taken by attribute types keep theirs.
fn all_events(
    elements: &[Element],
    names: &ModuleNames,
    emitter: &mut TypeEmitter,
) -> Vec<TokenStream> {
    let event = names.builders.event.as_ref();
    elements
        .iter()
        .zip(&names.builders.structs)
        .zip(&names.event_enums)
        .map(|((item, name), event_enum)| {
            element::events(item, name, (event, event_enum.as_ref()), emitter)
        })
        .collect()
}

/// Reads the event detail of type `ty` out of `event`: `from_event` on a
/// type of the file, a free function named after `base` otherwise. `read`
/// is [`TypeEmitter::type_and_reader`]'s expression for it.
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
    let name = format_ident!("{}_from_event", ident::snake(base));
    let example = format!(" `let detail = {name}(&event);`");
    let read = json::optional_reader(read);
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

impl WriterHelper {
    /// The function definition of the helper.
    fn item(self) -> TokenStream {
        match self {
            Self::JsonString => json::string_writer(),
            Self::Globals => global_attributes::writer(),
            Self::Escaped => content::write_escaped(),
            Self::JsNumber => json::number_writer(),
        }
    }
}

#[cfg(test)]
mod tests {
    use sofi_types::reconcile::GENERATED_HEADER;

    #[cfg(all(feature = "tooling", feature = "build"))]
    use crate::engine::tooling::builder_names;
    use crate::{
        Html,
        engine::{ModuleImports, PreparedModule},
        ir::{
            Attribute, Element, Field, JsonShape, Module, ModulePath, Nullish, Presence, Slot,
            ValueKind, ValueType,
        },
    };
    #[cfg(all(feature = "tooling", feature = "build"))]
    use sofi_types::codegen::Loader;

    #[test]
    fn manifest_names_stay_on_the_header_line() {
        let input = PreparedModule::new("café\r\nlabels\t2026.json", &[]);
        let file = input.emit(&Html).unwrap().root;
        let output = file.included();
        let (banner, code) = output.split_once("\n\n").unwrap();
        assert!(GENERATED_HEADER.starts_with("//"));
        assert_eq!(banner, r"// Generated by sofi from café\r\nlabels\t2026.json. Do not edit.");
        #[cfg(feature = "pretty")]
        assert_eq!(code, prettyplease::unparse(&syn::parse2(file.tokens).unwrap()));
        #[cfg(not(feature = "pretty"))]
        assert_eq!(code, file.tokens.to_string());
    }

    #[cfg(all(feature = "tooling", feature = "build"))]
    #[test]
    fn tooling_predicts_builders_before_content_and_json_types_take_names() {
        let module = Module::Path(ModulePath::new("./kit.js"));
        let element = |tag: &str| Element::new(tag.parse().unwrap(), module.clone());
        let kind = ValueKind::Json(JsonShape::Object {
            name: Some("Html".into()),
            fields: vec![],
            dropped: vec![],
        });
        let panel = Element {
            slots: vec![Slot::Default],
            attributes: vec![Attribute {
                name: "config".parse().unwrap(),
                ty: ValueType { kind, nullish: Nullish::Neither },
                description: None,
                dropped: None,
                default: None,
                deprecated: None,
            }],
            ..element("x-html")
        };
        let elements = [element("x-string"), element("x-tag"), panel];
        let input = PreparedModule {
            strip_prefix: Some("x-"),
            imports: Some(ModuleImports { json: "{}".into(), preload_urls: [].into() }),
            ..PreparedModule::new("kit.json", &elements)
        };
        let predicted =
            builder_names(&Html, &elements, (Loader::ImportMap, input.strip_prefix, false));
        let output = input.emit(&Html).unwrap();
        assert_eq!(predicted, ["XString", "XTag", "Html"]);
        assert!(output.names.iter().map(|(name, _)| name).eq(&predicted));
        let file = syn::parse_file(&output.root.included()).unwrap();
        assert!(
            file.items.iter().any(|item| matches!(item, syn::Item::Enum(e) if e.ident == "Html2"))
        );
        assert!(
            file.items
                .iter()
                .any(|item| matches!(item, syn::Item::Struct(s) if s.ident == "Html3"))
        );
    }

    #[cfg(feature = "leptos")]
    #[test]
    fn emission_failure_names_the_prepared_manifest() {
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
        let standalone = input.emit(&Html).unwrap().root.raw();
        assert!(
            standalone.starts_with("// Generated by sofi from fixtures/button.json. Do not edit.")
        );
        assert!(!standalone.contains("#!["));
    }

    #[test]
    fn non_pretty_output_has_no_consecutive_ifs() {
        let module = Module::Path(ModulePath::new("./panel.js"));
        let config = JsonShape::Object {
            name: Some("PanelConfig".into()),
            fields: vec![
                Field {
                    name: "type".into(),
                    shape: JsonShape::String,
                    presence: Presence::Optional,
                },
                Field {
                    name: "second".into(),
                    shape: JsonShape::Number,
                    presence: Presence::Optional,
                },
            ],
            dropped: vec![],
        };
        let panel = Element {
            slots: vec![Slot::Default],
            attributes: vec![
                Attribute {
                    name: "config".parse().unwrap(),
                    ty: ValueType { kind: ValueKind::Json(config), nullish: Nullish::Neither },
                    description: None,
                    dropped: None,
                    default: None,
                    deprecated: None,
                },
                Attribute {
                    name: "open".parse().unwrap(),
                    ty: ValueType { kind: ValueKind::Boolean, nullish: Nullish::Neither },
                    description: None,
                    dropped: None,
                    default: None,
                    deprecated: None,
                },
            ],
            ..Element::new("x-panel".parse().unwrap(), module)
        };
        let elements = [panel];
        let input = PreparedModule {
            imports: Some(ModuleImports {
                json: r#"{"imports":{"./panel.js":"/assets/panel.js"}}"#.into(),
                preload_urls: [("./panel.js", "/assets/panel.js".into())].into(),
            }),
            ..PreparedModule::new("kit.json", &elements)
        };

        assert_no_missing_else(&input.emit(&Html).unwrap().root);
        #[cfg(feature = "maud")]
        assert_no_missing_else(&input.emit(&crate::Maud).unwrap().root);
        #[cfg(feature = "maud")]
        assert_no_missing_else(&input.emit(&crate::TypedMaud).unwrap().root);
        #[cfg(feature = "askama")]
        assert_no_missing_else(&input.emit(&crate::Askama).unwrap().root);
    }

    fn assert_no_missing_else(file: &crate::engine::RustFile) {
        let unformatted = file.tokens.to_string();
        assert!(!unformatted.contains("} if "), "{unformatted}");
        #[cfg(not(feature = "pretty"))]
        assert!(!file.included().contains("} if "));
    }
}

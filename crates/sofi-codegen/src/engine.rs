//! Emits in-memory Rust modules for selected, resolved custom elements via [`PreparedModule::emit`].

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

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    rc::Rc,
};

#[cfg(feature = "build")]
pub use bundle::{bundle_binding, bundle_source};
use element::{ElementFields, NamedElement};
use error::GenerationError;
#[cfg(feature = "pretty")]
pub use files::{Gating, Link, ModuleLayout};
#[cfg(any(feature = "maud", feature = "leptos", feature = "dioxus"))]
use ident::TypeNames;
use json::{Interned, TypeEmitter};
use plan::ModuleNames;
use pretty::{Bodies, VerifiedBodies};
use proc_macro2::{Ident, TokenStream};
use quote::{format_ident, quote};
#[cfg(feature = "maud")]
use sofi_types::codegen::DataAttributeName;
use sofi_types::{
    codegen::{Diagnostic, Error, Member},
    element::TagName,
    reconcile::GENERATED_HEADER,
};

#[doc(hidden)]
pub use crate::backend::BackendFamily;
#[cfg(any(all(test, feature = "pretty"), feature = "leptos", feature = "dioxus"))]
use crate::backend::ComponentPlan;
pub use crate::backend::Scripts;
use crate::{
    backend::{
        AnyBackend, Backend, BackendOutput, ElementCode, Interop, ModuleCode, Setters, WriterHelper,
    },
    ir::{
        Access, Attribute, Element, HostKind, HostValue, JsPropertyType, JsonShape, UnionMember,
        ValueKind,
    },
};

/// Maps a value parameterized by a sealed [`Backend`] to a concrete variant.
#[doc(hidden)]
pub fn map_backend<B: Backend, F: BackendFamily>(item: F::Item<B>) -> F::Out {
    B::map::<F>(item)
}

#[cfg(any(feature = "maud", feature = "build"))]
pub(crate) fn ui_binding(body: &TokenStream) -> TokenStream {
    quote! {
        #[allow(unused_macros, reason = "explicit kit bindings do not use the default")]
        macro_rules! __sofi_bind_ui {
            ($binder:ident, $sofi:ident $(, $($args:tt)*)?) => { #body };
        }
        #[allow(unused_imports, reason = "explicit kit bindings do not use the default")]
        use __sofi_bind_ui;
    }
}

// Track seen keys in deterministic order.
type Seen<T> = BTreeSet<T>;

fn record<T: Ord>(seen: &mut Seen<T>, key: T) -> bool {
    seen.replace(key).is_none()
}

#[derive(Debug, Clone, Copy)]
enum Role {
    Builder,
    Attached,
}

// A builder and all of its inherent/trait impls have one dependency set.
// Types whose ownership depends on other users stay independent.
type Section = (Option<(Ident, Role)>, TokenStream);

#[derive(Debug)]
struct ModuleSource {
    sections: Vec<Section>,
    source: String,
    header_note: &'static str,
    bodies: VerifiedBodies,
    #[cfg(feature = "pretty")]
    ref_names: Vec<Option<String>>,
    #[cfg(any(all(test, feature = "pretty"), feature = "leptos", feature = "dioxus"))]
    components: Option<ComponentPlan>,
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
    fn into_file(self) -> RustFile {
        RustFile {
            context: Rc::new(FileContext {
                banner: banner(&self.source, self.header_note),
                bodies: self.bodies,
            }),
            tokens: self.sections.into_iter().map(|(_, tokens)| tokens).collect(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PropertyStorage {
    Send,
    Host,
    Raw,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ProjectedPropertyType(pub(crate) &'static str, pub(crate) PropertyStorage);

impl ProjectedPropertyType {
    #[must_use]
    pub(crate) fn tokens(self) -> TokenStream {
        self.0.parse().unwrap_or_default()
    }
}

pub(crate) const fn host_type(host: &HostValue) -> ProjectedPropertyType {
    match host.kind {
        HostKind::Element => ProjectedPropertyType("web_sys::Element", PropertyStorage::Host),
        HostKind::Date => ProjectedPropertyType("js_sys::Date", PropertyStorage::Host),
        HostKind::Function => ProjectedPropertyType("js_sys::Function", PropertyStorage::Host),
        HostKind::Opaque => ProjectedPropertyType("wasm_bindgen::JsValue", PropertyStorage::Raw),
    }
}

#[must_use]
pub(crate) const fn value_type(kind: &ValueKind) -> ProjectedPropertyType {
    match kind {
        ValueKind::String => ProjectedPropertyType("String", PropertyStorage::Send),
        ValueKind::Number => ProjectedPropertyType("f64", PropertyStorage::Send),
        ValueKind::Boolean => ProjectedPropertyType("bool", PropertyStorage::Send),
        ValueKind::JsOnly(host) => host_type(host),
        ValueKind::Union(_)
        | ValueKind::Alias { .. }
        | ValueKind::Json(_)
        | ValueKind::Unknown(_) => {
            ProjectedPropertyType("wasm_bindgen::JsValue", PropertyStorage::Raw)
        }
    }
}

#[cfg(any(feature = "leptos", feature = "dioxus", feature = "tooling"))]
#[must_use]
pub(crate) fn property_type(ty: &JsPropertyType) -> ProjectedPropertyType {
    match ty {
        JsPropertyType::Modelled(value) => value_type(&value.kind),
        JsPropertyType::JsOnly { host, .. } => host_type(host),
        JsPropertyType::OnlyNullish { fallback: Some(fallback), .. } => value_type(&fallback.kind),
        JsPropertyType::OnlyNullish { fallback: None, .. }
        | JsPropertyType::Unmodelled { .. }
        | JsPropertyType::Untyped => {
            ProjectedPropertyType("wasm_bindgen::JsValue", PropertyStorage::Raw)
        }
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

/// Describes one module after selection, renaming, type resolution, and import planning.
///
/// # Examples
///
/// ```
/// # use sofi_codegen::{Html, engine::PreparedModule, ir::{Element, Module, ModulePath}};
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let elements = [Element::new("x-panel".parse()?, Module::Path(ModulePath::new("./panel.js")))];
/// let kit = PreparedModule { strip_prefix: Some("x-"), ..PreparedModule::new("kit.json", &elements) };
/// syn::parse_file(&kit.emit(&Html)?.root.included())?;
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
        emit(self, AnyBackend::of(backend), &[]).map_err(|error| error.in_manifest(self.source))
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

fn emit(
    input: &PreparedModule<'_>,
    backend: AnyBackend,
    context: &[TagName],
) -> Result<Generated, GenerationError> {
    let elements = input.elements;
    let output = generate_module(backend, input, context)?;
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
            let split = files::emit(output.source, elements, &output.structs, layout)?;
            (split.shared, split.files, split.features)
        }
        None => (output.source.into_file(), Vec::new(), None),
    };
    #[cfg(not(feature = "pretty"))]
    let root = output.source.into_file();
    #[cfg(feature = "build")]
    let names = {
        // The build catalog recognizes variant mentions even for backends without a Tag enum.
        let variants =
            output.tag_variants.unwrap_or_else(|| scripts::variants(elements.iter(), context));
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

/// The Rust module for `elements`, with `backend` dispatched over the closed
/// [`AnyBackend`] enum so this is compiled once and not per backend.
fn generate_module(
    backend: AnyBackend,
    input: &PreparedModule<'_>,
    variant_context: &[TagName],
) -> Result<ModuleOutput, GenerationError> {
    let elements = input.elements;
    let (names, type_names) = ModuleNames::plan(input, backend);
    let builders = &names.builders;
    let mut emitter = TypeEmitter::new(backend.interop(), input.serde, type_names);
    let (attribute_enums, alias_items) = attribute_enums(elements, &builders.structs, &mut emitter);
    let alias_items = alias_items.into_iter().flatten().flatten();
    let (tag_variants, scripts) =
        scripts::items(input, &builders.structs, builders.tag.as_ref(), variant_context).unzip();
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
        #[cfg(any(feature = "maud", feature = "leptos", feature = "dioxus"))]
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
    let early = quote! { #prelude #tokens_mod #(#alias_items)* #(#types)* };
    let late = quote! {
        #handles
        #import_map_code
        #stylesheets_code
        #scripts
        #module_tokens
        #(#helpers)*
    };
    let sections: Vec<Section> = std::iter::once((None, early))
        .chain(items.into_iter().flatten())
        .chain(events.into_iter().map(|tokens| (None, tokens)))
        .chain(renders)
        .chain([(None, late)])
        .collect();
    let source = build_module_source(
        (sections, output.bodies),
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
    let js_number = if helpers.contains(&WriterHelper::JsNumber) {
        global_attributes::JsNumberHelper::Included
    } else {
        global_attributes::JsNumberHelper::Absent
    };
    let buf_code = setters.map(|s| global_attributes::element_buf(&s.buf, js_number));
    let opt_traits_code =
        setters.map(|s| global_attributes::opt_traits(&s.opt_str, s.opt_num.as_ref()));
    let deprecation_attrs = if context.input.elements.iter().any(docs::touches_deprecated) {
        global_attributes::DeprecationAttrs::Forward
    } else {
        global_attributes::DeprecationAttrs::Omit
    };
    let globals = setters.map(|_| global_attributes::setter_macro(deprecation_attrs));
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
    (sections, bodies): (Vec<Section>, Bodies),
    (source, header_note): (&str, &'static str),
    #[cfg(feature = "pretty")] refs: Vec<Option<Ident>>,
    #[cfg(any(feature = "leptos", feature = "dioxus"))] components: Option<ComponentPlan>,
) -> Result<ModuleSource, GenerationError> {
    let all_tokens: TokenStream = sections.iter().map(|(_, tokens)| tokens.clone()).collect();
    let bodies = bodies.verify(&all_tokens)?;
    let sections = docs::allow_generated(sections.into_iter());
    Ok(ModuleSource {
        sections,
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
    backend: AnyBackend,
    names: &'a ModuleNames,
    attribute_enums: &'a [Vec<Option<Ident>>],
    tag_variants: Option<&'a [Ident]>,
}

fn generate_elements<'a>(
    context: &ElementContext<'a>,
    emitter: &mut TypeEmitter,
) -> (Vec<[Section; 3]>, Vec<ElementFields<'a>>) {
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
            let (enums, code, element_fields) =
                element::emit(named_element, context.backend, &names.content, emitter);
            let props = builders.property.as_ref().map(|p| element::properties(element, name, p));
            let style =
                css::style(element, name, &builders.style_types, (&mut emitter.names, opt_str));
            let sections = [
                (None, enums.into_iter().collect()),
                (Some((name.clone(), Role::Builder)), quote!(#code #props)),
                (None, style),
            ];
            (sections, element_fields)
        })
        .unzip()
}

fn backend_items(
    context: &ElementContext<'_>,
    element_code: &[ElementCode<'_>],
    #[cfg(any(feature = "maud", feature = "leptos", feature = "dioxus"))] taken: &TypeNames,
) -> (Vec<Section>, BackendOutput) {
    let backend = context.backend;
    let view = ModuleCode {
        elements: element_code,
        #[cfg(feature = "maud")]
        markup_import: if taken.contains("Markup") {
            crate::backend::MarkupImport::Shadowed
        } else {
            crate::backend::MarkupImport::Emit
        },
        #[cfg(feature = "maud")]
        bundle_url: context.input.bundle_url,
        #[cfg(feature = "maud")]
        stylesheets: context.input.stylesheets,
        #[cfg(feature = "maud")]
        data_attributes: context.input.data_attributes,
        #[cfg(feature = "maud")]
        tag: context.names.builders.tag.as_ref(),
        #[cfg(any(feature = "leptos", feature = "dioxus"))]
        parent_types: taken.parent_types(),
    };
    let renders = view
        .elements
        .iter()
        .map(|code| {
            let owner = code.struct_name;
            (Some((owner.clone(), Role::Attached)), backend.element_items(owner))
        })
        .collect();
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
    let (id, item) = match emitter.union_alias(declared, members) {
        Interned::Existing(id) => (id, None),
        Interned::Fresh(id) => {
            emitter.claim_enum(&id);
            let item = union::attribute(&id, None, members, emitter);
            (id, Some(item))
        }
    };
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
            Self::JsonNumber => json::number_check(),
            Self::Globals => global_attributes::writer(),
            Self::Escaped => content::write_escaped(),
            Self::JsNumber => json::number_writer(),
        }
    }
}

#[cfg(test)]
mod tests {
    #[cfg(all(feature = "tooling", feature = "build"))]
    use sofi_types::codegen::Loader;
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
    }

    fn assert_no_missing_else(file: &crate::engine::RustFile) {
        let unformatted = file.tokens.to_string();
        assert!(!unformatted.contains("} if "), "{unformatted}");
        #[cfg(not(feature = "pretty"))]
        assert!(!file.included().contains("} if "));
    }
}

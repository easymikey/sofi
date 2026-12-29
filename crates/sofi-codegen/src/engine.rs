//! Emits in-memory Rust modules for selected, resolved custom elements via [`PreparedModule::emit`].

#[cfg(feature = "build")]
mod bundle;
mod content;
mod css;
pub(crate) mod docs;
mod element;
pub(crate) mod global_attributes;
pub(crate) mod ident;
pub(crate) mod json;
mod plan;
#[cfg(feature = "tooling")]
pub mod tooling;
mod union;

use std::{collections::BTreeSet, fmt};

#[cfg(feature = "build")]
pub use bundle::{BundleSourceError, bundle_binding, bundle_source};
pub(crate) use element::ElementFields;
use element::NamedElement;
use json::{Interned, TypeEmitter};
use plan::ModuleNames;
use proc_macro2::{Ident, TokenStream};
use quote::{TokenStreamExt as _, quote};
use sofi_types::codegen::DataAttributeName;
use sofi_types::{
    codegen::GENERATED_HEADER,
    codegen::{Diagnostic, Member},
    element::TagName,
};

use crate::{
    MaudVersion,
    ir::{Attribute, Element, ValueKind},
    maud,
};

pub(crate) fn union_variants(members: &[crate::ir::UnionMember]) -> Vec<Ident> {
    union::variants(members)
}

pub(crate) fn ui_binding(body: &TokenStream) -> TokenStream {
    quote! {
        #[allow(unused_macros, reason = "explicit kit bindings do not use the default")]
        macro_rules! __sofi_bind_ui {
            ($binder:ident, $sofi:ident, $module:ident $(, $($args:tt)*)?) => { #body };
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

fn banner(source: &str) -> String {
    format!(
        "{GENERATED_HEADER} from {}. Do not edit. Needs the `maud` crate.\n\n",
        source.escape_debug()
    )
}

/// Holds one generated Rust file.
///
/// # Examples
///
/// ```
/// use sofi_codegen::engine::{PreparedModule, RustFile};
/// let file: RustFile = PreparedModule::new("kit.json", &[]).emit().root;
/// let code = file.included();
/// ```
#[derive(Debug)]
pub struct RustFile {
    banner: String,
    tokens: TokenStream,
}

// Split long lines at item boundaries, never inside a literal or a macro body.
fn raw_items(tokens: &TokenStream) -> impl fmt::Display + '_ {
    fmt::from_fn(|f| docs::write_raw_items(tokens, f))
}

impl RustFile {
    /// Renders Rust suitable for `include!` in memory.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_codegen::engine::PreparedModule;
    /// let file = PreparedModule::new("kit.json", &[]).emit().root;
    /// let source = file.included();
    /// ```
    #[must_use]
    pub fn included(&self) -> String {
        format!("{}{}", self.banner, raw_items(&self.tokens))
    }
}

/// Describes one module after selection and type resolution.
///
/// # Examples
///
/// ```
/// # use sofi_codegen::{engine::PreparedModule, ir::{Element, Module, ModulePath}};
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let elements = [Element::new("x-panel".parse()?, Module::Path(ModulePath::new("./panel.js")))];
/// let kit = PreparedModule { strip_prefix: Some("x-"), ..PreparedModule::new("kit.json", &elements) };
/// syn::parse_file(&kit.emit().root.included())?;
/// # Ok(())
/// # }
/// ```
#[derive(Debug)]
pub struct PreparedModule<'a> {
    /// What the header says the module is generated from.
    pub source: &'a str,
    /// Distinguishes identical schemas in different modules. Use a stable module name
    /// or relative output path; the empty default hashes only the schema.
    pub schema_scope: &'a str,
    /// Selected elements, in manifest order.
    pub elements: &'a [Element],
    /// Public stylesheet URLs in package declaration order.
    pub stylesheets: &'a [String],
    /// Public entry point of a self-contained Maud bundle.
    pub bundle_url: Option<&'a str>,
    /// Explicit `data-*` names accepted by typed Maud templates.
    pub data_attributes: Option<&'a BTreeSet<DataAttributeName>>,
    /// Literal manifest tag prefix to omit from Rust element names.
    pub strip_prefix: Option<&'a str>,
    /// Contents of stylesheets scanned for `pub mod tokens`.
    pub tokens_css: &'a [String],
}

impl<'a> PreparedModule<'a> {
    /// Prepares a single file with no optional metadata.
    ///
    /// # Examples
    ///
    /// ```
    /// let kit = sofi_codegen::engine::PreparedModule::new("kit.json", &[]);
    /// assert!(kit.elements.is_empty());
    /// ```
    #[must_use]
    pub fn new(source: &'a str, elements: &'a [Element]) -> Self {
        Self {
            source,
            schema_scope: "",
            elements,
            stylesheets: &[],
            bundle_url: None,
            data_attributes: None,
            strip_prefix: None,
            tokens_css: &[],
        }
    }

    /// Emits builders and typed template bindings for [`MaudVersion::compiled`].
    ///
    /// # Examples
    ///
    /// ```
    /// use sofi_codegen::engine::PreparedModule;
    /// let output = PreparedModule::new("kit.json", &[]).emit();
    /// let module = output.root.included();
    /// ```
    #[must_use]
    pub fn emit(&self) -> Generated {
        self.emit_for(MaudVersion::compiled())
    }

    /// Emits builders and typed template bindings for a consumer's Maud version.
    ///
    /// # Examples
    ///
    /// ```
    /// use sofi_codegen::{MaudVersion, engine::PreparedModule};
    /// let kit = PreparedModule::new("kit.json", &[]);
    /// let output = kit.emit_for(MaudVersion::V028);
    /// assert!(output.diagnostics.is_empty());
    /// ```
    #[must_use]
    pub fn emit_for(&self, version: MaudVersion) -> Generated {
        emit(self, version, &[])
    }
}

/// Holds a generated module and diagnostics in memory.
///
/// # Examples
///
/// ```
/// use sofi_codegen::engine::{Generated, PreparedModule};
/// let output: Generated = PreparedModule::new("kit.json", &[]).emit();
/// assert!(output.diagnostics.is_empty());
/// ```
#[derive(Debug)]
pub struct Generated {
    /// The generated Rust module.
    pub root: RustFile,
    /// Nonfatal type and name diagnostics in reporting order.
    pub diagnostics: Vec<Diagnostic>,
    /// Builder and registration variant names for each selected element in input order.
    #[cfg(feature = "build")]
    pub names: Vec<(String, String)>,
}

#[cfg(feature = "build")]
fn catalog_names(
    elements: &[Element],
    catalog_tags: &[TagName],
    builders: Vec<String>,
) -> Vec<(String, String)> {
    let mut taken = ident::Names::default();
    let mut allocate = |tag: &TagName| taken.fresh(&ident::pascal(tag.as_str()));
    // Keep the variant numbers allocated before usage filtering.
    let mut reserved: std::collections::BTreeMap<_, _> =
        catalog_tags.iter().map(|tag| (tag, allocate(tag))).collect();
    let variants = elements.iter().map(|element| {
        let tag = &element.tag;
        reserved.remove(tag).unwrap_or_else(|| allocate(tag))
    });
    builders.into_iter().zip(variants).collect()
}

fn emit(input: &PreparedModule<'_>, version: MaudVersion, context: &[TagName]) -> Generated {
    let elements = input.elements;
    #[cfg(not(feature = "build"))]
    let _: &[TagName] = context;
    let output = generate_module(version, input);
    let diagnostics = elements.iter().flat_map(unresolved).chain(output.diagnostics).collect();
    #[cfg(feature = "build")]
    let names = catalog_names(elements, context, output.structs);
    Generated {
        root: output.source,
        diagnostics,
        #[cfg(feature = "build")]
        names,
    }
}

fn unresolved(element: &Element) -> impl Iterator<Item = Diagnostic> {
    element.attributes.iter().filter_map(move |attribute| {
        let ty = attribute.ty.kind.unmodelled()?;
        // The evaluator substitutes class defaults in the non-nullish type text.
        (!matches!(ty, "" | "unknown" | "any")).then(|| Diagnostic::Unresolved {
            tag: element.tag.clone(),
            member: Member::Attribute,
            name: attribute.name.as_str().to_owned(),
            ty: ty.to_owned(),
        })
    })
}

/// The generated source and the names allocated while emitting it.
struct ModuleOutput {
    source: RustFile,
    diagnostics: Vec<Diagnostic>,
    #[cfg(feature = "build")]
    structs: Vec<String>,
}

fn generate_module(version: MaudVersion, input: &PreparedModule<'_>) -> ModuleOutput {
    let elements = input.elements;
    let (names, type_names) = ModuleNames::plan(input);
    let builders = &names.builders;
    let mut emitter = TypeEmitter::new(type_names);
    let (attribute_enums, alias_items) = attribute_enums(elements, &builders.structs, &mut emitter);

    let context =
        ElementContext { input, version, names: &names, attribute_enums: &attribute_enums };
    let (items, element_fields) = generate_elements(&context, &mut emitter);
    let events = all_events(elements, &names, &mut emitter);
    // Attribute and event types can claim runtime names after the builders are allocated.
    let imports = maud::runtime_imports(|name| !emitter.names.contains(name));
    let module_tokens = maud::module_items(input, &element_fields, &imports, version);
    if names.setters.is_some() {
        emitter.require_writer(WriterHelper::Escaped);
    }
    let prelude = module_prelude(&context, emitter.writers);
    let stylesheets_code = (!input.stylesheets.is_empty()).then(|| {
        let urls: Vec<_> = input.stylesheets.iter().map(String::as_str).collect();
        let sheets = crate::stylesheets(&urls);
        let (markup, wrap) = crate::static_markup(version);
        quote! {
            #sheets
            #[doc = " Stylesheet links for this module in cascade order."]
            #[must_use]
            pub const fn styles() -> #markup {
                #wrap(STYLESHEET_TAGS)
            }
        }
    });
    let tokens_mod = css::tokens_module(input.tokens_css, input.strip_prefix);
    let types = emitter.items;
    let helpers = emitter.writers.iter().map(WriterHelper::item);
    let early = quote! { #prelude #tokens_mod #(#alias_items)* #types };
    let late = quote! {
        #stylesheets_code
        #module_tokens
        #(#helpers)*
    };
    let mut tokens = early;
    for [enums, code, style] in items {
        tokens.append_all([enums, code, style]);
    }
    tokens.append_all(events);
    tokens.append_all([late]);
    ModuleOutput {
        source: RustFile { banner: banner(input.source), tokens },
        diagnostics: names.builders.diagnostics,
        #[cfg(feature = "build")]
        structs: names.builders.structs.iter().map(ToString::to_string).collect(),
    }
}

fn module_prelude(context: &ElementContext<'_>, helpers: WriterHelpers) -> TokenStream {
    let slot_code = context.names.slotted.as_ref().map(content::slot_items);
    let setters = context.names.setters.as_ref();
    let js_number = if helpers.contains(WriterHelper::JsNumber) {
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
        #slot_code
    }
}

struct ElementContext<'a> {
    input: &'a PreparedModule<'a>,
    version: MaudVersion,
    names: &'a ModuleNames,
    attribute_enums: &'a [Vec<Option<Ident>>],
}

fn generate_elements<'a>(
    context: &ElementContext<'a>,
    emitter: &mut TypeEmitter,
) -> (Vec<[TokenStream; 3]>, Vec<ElementFields<'a>>) {
    let names = context.names;
    let builders = &names.builders;
    let Some(setters) = &names.setters else { return (Vec::new(), Vec::new()) };
    context
        .input
        .elements
        .iter()
        .zip(&builders.structs)
        .zip(context.attribute_enums)
        .enumerate()
        .map(|(index, ((element, name), attribute_enums))| {
            let event_enum = names.event_enums.get(index).and_then(Option::as_ref);
            let named_element = NamedElement {
                element,
                name,
                attribute_enums,
                slotted: names.slotted.as_ref(),
                setters,
                event_enum,
            };
            let (enums, code, element_fields) =
                element::emit(named_element, emitter, context.version);
            let style = css::style(element, name, (&mut emitter.names, &setters.opt_str));
            let sections = [enums.into_iter().collect(), code, style];
            (sections, element_fields)
        })
        .unzip()
}

/// Allocate all union names before nested JSON types can claim the same names.
fn attribute_enums(
    elements: &[Element],
    structs: &[Ident],
    emitter: &mut TypeEmitter,
) -> (Vec<Vec<Option<Ident>>>, Vec<TokenStream>) {
    let mut aliases = Vec::new();
    let enums = elements
        .iter()
        .zip(structs)
        .map(|(element, builder)| {
            element
                .attributes
                .iter()
                .map(|attribute| attribute_enum(attribute, builder, emitter, &mut aliases))
                .collect()
        })
        .collect();
    (enums, aliases)
}

fn attribute_enum(
    attribute: &Attribute,
    builder: &Ident,
    emitter: &mut TypeEmitter,
    aliases: &mut Vec<TokenStream>,
) -> Option<Ident> {
    match &attribute.ty.kind {
        ValueKind::Union(_) => {
            Some(emitter.names.fresh(&format!("{builder}{}", ident::pascal(&attribute.name))))
        }
        ValueKind::Alias { name, members } => Some(alias_enum(name, members, emitter, aliases)),
        ValueKind::String
        | ValueKind::Number
        | ValueKind::Boolean
        | ValueKind::Json(_)
        | ValueKind::JsOnly(_)
        | ValueKind::Unknown(_) => None,
    }
}

fn alias_enum(
    name: &str,
    members: &[crate::ir::UnionMember],
    emitter: &mut TypeEmitter,
    aliases: &mut Vec<TokenStream>,
) -> Ident {
    match emitter.union_alias(name, members) {
        Interned::Existing(id) => id,
        Interned::Fresh(id) => {
            emitter.claim_enum(&id);
            let _item = aliases.push_mut(union::attribute(&id, None, members, emitter));
            id
        }
    }
}

/// The event detail types of every element. They come last and carry no
/// `write_json`: names already taken by attribute types keep theirs.
fn all_events(
    elements: &[Element],
    names: &ModuleNames,
    emitter: &mut TypeEmitter,
) -> Vec<TokenStream> {
    elements
        .iter()
        .zip(&names.builders.structs)
        .zip(&names.event_enums)
        .map(|((item, name), event_enum)| element::events(item, name, event_enum.as_ref(), emitter))
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(in crate::engine) enum WriterHelper {
    JsonString,
    JsonNumber,
    Escaped,
    JsNumber,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(in crate::engine) struct WriterHelpers(u8);

impl WriterHelpers {
    const ALL: [WriterHelper; 4] = [
        WriterHelper::JsonString,
        WriterHelper::JsonNumber,
        WriterHelper::Escaped,
        WriterHelper::JsNumber,
    ];

    const fn bit(helper: WriterHelper) -> u8 {
        match helper {
            WriterHelper::JsonString => 1 << 0,
            WriterHelper::JsonNumber => 1 << 1,
            WriterHelper::Escaped => 1 << 2,
            WriterHelper::JsNumber => 1 << 3,
        }
    }

    pub(in crate::engine) fn insert(&mut self, helper: WriterHelper) {
        self.0 |= Self::bit(helper);
    }

    pub(in crate::engine) const fn contains(self, helper: WriterHelper) -> bool {
        (self.0 & Self::bit(helper)) != 0
    }

    pub(in crate::engine) fn iter(self) -> impl Iterator<Item = WriterHelper> {
        Self::ALL.into_iter().filter(move |&helper| self.contains(helper))
    }
}

impl WriterHelper {
    /// The function definition of the helper.
    fn item(self) -> TokenStream {
        match self {
            Self::JsonString => json::string_writer(),
            Self::JsonNumber => json::number_check(),
            Self::Escaped => crate::escaping(),
            Self::JsNumber => json::number_writer(),
        }
    }
}

#[cfg(test)]
mod tests {
    use sofi_types::codegen::GENERATED_HEADER;

    #[cfg(all(feature = "tooling", feature = "build"))]
    use crate::engine::tooling::builder_names;
    use crate::{
        MaudVersion,
        engine::PreparedModule,
        ir::{
            Attribute, Element, Field, JsonShape, Module, ModulePath, Nullish, Presence, Slot,
            ValueKind, ValueType,
        },
    };

    #[test]
    fn manifest_names_stay_on_the_header_line() {
        let input = PreparedModule::new("café\r\nlabels\t2026.json", &[]);
        let file = input.emit().root;
        let output = file.included();
        let (banner, code) = output.split_once("\n\n").unwrap();
        assert!(GENERATED_HEADER.starts_with("//"));
        assert_eq!(
            banner,
            r"// Generated by sofi from café\r\nlabels\t2026.json. Do not edit. Needs the `maud` crate."
        );
        syn::parse_file(code).unwrap();
    }

    #[cfg(all(feature = "tooling", feature = "build"))]
    #[test]
    fn tooling_predicts_builders_before_json_types_take_names() {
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
            ..PreparedModule::new("kit.json", &elements)
        };
        let predicted = builder_names(&elements, input.strip_prefix);
        let output = input.emit();
        assert_eq!(predicted, ["XString", "Tag", "Html"]);
        assert!(output.names.iter().map(|(name, _)| name).eq(&predicted));
        let file = syn::parse_file(&output.root.included()).unwrap();
        assert!(
            file.items
                .iter()
                .any(|item| matches!(item, syn::Item::Struct(s) if s.ident == "Html2"))
        );
    }

    #[test]
    fn included_module_has_no_inner_attributes() {
        let input = PreparedModule::new("fixtures/button.json", &[]);
        let standalone = input.emit().root.included();
        assert!(
            standalone.starts_with("// Generated by sofi from fixtures/button.json. Do not edit.")
        );
        assert!(!standalone.contains("#!["));
    }

    #[test]
    fn generated_output_has_no_consecutive_ifs() {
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
        let input = PreparedModule::new("kit.json", &elements);

        assert_no_missing_else(&input.emit_for(MaudVersion::V027).root);
        assert_no_missing_else(&input.emit_for(MaudVersion::V028).root);
    }

    fn assert_no_missing_else(file: &crate::engine::RustFile) {
        let unformatted = file.tokens.to_string();
        assert!(!unformatted.contains("} if "), "{unformatted}");
        assert!(!file.included().contains("} if "));
    }
}

//! The leptos backend of sofi: [`Leptos`] adds a `components` module with
//! one `#[component]` per element, wrapping the custom element for client-side
//! rendering. The optional `on_ref` callback receives the mounted element's typed handle.
//! Named slots are `ViewFn` props, so a closure can be passed.
//!
//! Attributes and properties are `Option<Signal<T>>` props: `into` takes a
//! plain value, a signal or a memo, and `None` leaves the element's own
//! default. JS-only property types are `!Send`, so their signals use
//! `LocalStorage`.
//!
//! The generator reserves the unhyphenated `on` prefix in attribute names,
//! regardless of case, because browsers treat inline event attributes as code.
//! This also skips ordinary names such as `once`. Manifest events still
//! produce typed callback props.
//!
//! A build script needs `sofi` with the `leptos` feature as a build-dependency:
//!
//! ```no_run
//! // build.rs: one file, every element
//! fn main() -> Result<(), sofi::leptos::Errors> {
//!     sofi::leptos::build("node_modules/x-kit/custom-elements.json")
//! }
//! ```
//!
//! With settings; a glob or a rename rule that does not parse fails where it
//! is parsed:
//!
//! ```no_run
//! use sofi::leptos::{Elements, Codegen};
//!
//! fn main() -> Result<(), Box<dyn std::error::Error>> {
//!     let elements = Elements::new("node_modules/x-kit/custom-elements.json")
//!         .only(["x-*".parse()?])
//!         .except(["x-icon".parse()?])
//!         .rename(["x-*=acme-*".parse()?]);
//!     Ok(Codegen::file("elements.rs", elements).run()?)
//! }
//! ```
//!
//! Two libraries in one crate; nothing is written when either fails:
//!
//! ```no_run
//! use sofi::leptos::{Elements, Errors, Codegen};
//!
//! fn main() -> Result<(), Errors> {
//!     Codegen::from([
//!         Codegen::file("shoelace.rs", Elements::new("vendor/shoelace.json")),
//!         Codegen::file("material.rs", Elements::new("vendor/material.json")),
//!     ])
//!     .run()
//! }
//! ```
//!
//! The generated code needs these `[dependencies]`:
//!
//! ```toml
//! leptos = { version = "0.8", features = ["csr"] }
//! wasm-bindgen = "0.2"
//! js-sys = "0.3"
//! web-sys = { version = "0.3", features = ["CustomEvent", "Element"] }
//! ```
//!
//! The crate includes the file and uses the components in `view!`:
//!
//! ```ignore
//! include!(concat!(env!("OUT_DIR"), "/elements.rs"));
//! view! { <components::XButton disabled=true>"Go"</components::XButton> }
//! ```

use std::{collections::BTreeSet, path::PathBuf};

use crate::backend::{changed_binding, encode_binding, value_binding, value_binding_helpers};
pub use crate::{Codegen, Errors};
use crate::{
    backend::{
        Access, AttributeFormat, BackendOutput, Bodies, Children, ComponentModuleIr,
        ComponentOutput, ComponentSupport, Element, ElementCode, Generator, Helper, Interop,
        ModuleCode, Names, PropertyStorage, RenderedComponents, Scripts, Setters, Unsupported,
        ValueBinding, ValueKind, can_emit_markup_tag, doc_attributes as docs, field_base,
        field_ident, indent_lines, json_value_expression, markup_children, markup_expr,
        property_type_of, slot_base,
    },
    codegen::code_text,
};
use proc_macro2::{Ident, TokenStream};
use quote::{format_ident, quote};
use syn::ext::IdentExt;

/// The crates the generated file needs, for its header.
const NOTE: &str = " Needs the `leptos` (0.8, `csr`), `wasm-bindgen`, \
                    `js-sys` and `web-sys` (features `CustomEvent`, \
                    `Element`) crates. Event details \
                    read themselves: `SomeDetail::from_event(&event)`.";

/// The elements of a manifest, generated with [`Leptos`].
pub type Elements = crate::Elements<Leptos>;

/// Writes `$OUT_DIR/elements.rs` for the `custom-elements.json` at
/// `manifest` with [`Leptos`], and prints the cargo lines.
///
/// # Errors
///
/// Every failure of reading, generating or writing, together.
pub fn build(manifest: impl Into<PathBuf>) -> Result<(), Errors> {
    Elements::build(manifest)
}

/// Components for client-side rendering with leptos.
#[derive(Debug, Clone, Copy, Default)]
pub struct Leptos;

impl Generator for Leptos {
    const NAME: &'static str = "leptos";
    const NOTE: &'static str = NOTE;
    const INTEROP: Interop = Interop::ClientReaders;
    const SCRIPTS: Scripts = Scripts::Omitted;
    const SETTERS: Setters = Setters::Omitted;
    // `#[component] fn X` defines `XProps` next to the component.
    const RESERVED_SUFFIXES: &'static [&'static str] = &["Props"];

    fn unsupported(&self, element: &Element) -> Vec<Unsupported> {
        skipped_names(element).map(|name| Unsupported::Name(name.to_owned())).collect()
    }

    fn module_items(&self, module: &ModuleCode<'_>) -> BackendOutput {
        components(module)
    }
}

/// `pub mod components` with a component per element.
fn components(module: &ModuleCode<'_>) -> BackendOutput {
    let rendered = module.components(attribute_name, component);
    let has = |kind| rendered.has_support(kind);
    let prelude = RenderedComponents::prelude_members(Leptos::COMPONENT_PRELUDE);
    let parent_import = has(ComponentSupport::ParentImport).then(|| {
        RenderedComponents::support_member(ComponentSupport::ParentImport, quote! { use super::*; })
    });
    let mounted_ref = has(ComponentSupport::MountedRef).then(|| {
        RenderedComponents::support_member(
            ComponentSupport::MountedRef,
            quote! {
                fn mounted_ref<R: From<web_sys::Element> + 'static>(
                    callback: Option<leptos::prelude::UnsyncCallback<(R,)>>,
                ) -> impl leptos::tachys::html::attribute::Attribute {
                    use leptos::prelude::*;
                    let Some(callback) = callback else {
                        return leptos::either::Either::Right(());
                    };
                    let node = NodeRef::<leptos::html::Custom<&'static str>>::new();
                    node.on_load(move |element| callback.run((R::from(element.into()),)));
                    leptos::either::Either::Left(leptos::tachys::html::node_ref::node_ref(node))
                }
            },
        )
    });
    let binding_helpers =
        has(ComponentSupport::ValueBinding).then(value_binding_helpers).into_iter().flatten().map(
            |tokens| RenderedComponents::support_member(ComponentSupport::ValueBinding, tokens),
        );
    let ir = ComponentModuleIr {
        doc: " Leptos components wrapping the elements, for client-side rendering.",
        members: prelude
            .chain(parent_import)
            .chain(mounted_ref)
            .chain(binding_helpers)
            .chain(rendered.members)
            .collect(),
        element_support: rendered.element_support,
    };
    BackendOutput {
        helpers: rendered.helpers,
        bodies: rendered.bodies,
        component_module: Some(ir),
        ..BackendOutput::default()
    }
}

/// Names of `element` that [`component`] skips.
fn skipped_names(element: &Element) -> impl Iterator<Item = &str> {
    let attributes = element
        .attributes
        .iter()
        .map(|attribute| attribute.name.as_str())
        .filter(|name| !attribute_name(name));
    let properties = element
        .properties
        .iter()
        .filter(|property| property.access == Access::ReadWrite)
        .map(|property| property.name.as_str())
        .filter(|name| !markup_name(name, '_'));
    let events = element
        .events
        .iter()
        .map(|event| event.name.as_str())
        .filter(|name| !markup_name(name, '-'));
    attributes.chain(properties).chain(events)
}

/// Whether `name` can be emitted as a Leptos attribute prop.
fn attribute_name(name: &str) -> bool {
    let inline_handler = !name.contains('-')
        && name.get(..2).is_some_and(|prefix| prefix.eq_ignore_ascii_case("on"));
    markup_name(name, '-') && !inline_handler
}

/// Whether the backend supports `name` in its generated props.
fn markup_name(name: &str, extra: char) -> bool {
    name.starts_with(|c: char| c.is_ascii_alphabetic())
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == extra)
}

/// Groups attribute expressions into tuples supported by Tachys.
fn attribute_group(attributes: &[TokenStream]) -> TokenStream {
    const TUPLE_LIMIT: usize = 26;
    if attributes.len() <= TUPLE_LIMIT {
        quote! { (#(#attributes,)*) }
    } else {
        let groups: Vec<_> = attributes.chunks(TUPLE_LIMIT).map(attribute_group).collect();
        attribute_group(&groups)
    }
}

/// Formats the host with one spread containing its grouped attributes.
fn view_body(tag: &str, attributes: &[TokenStream], children: &[String]) -> String {
    let grouped = (!attributes.is_empty()).then(|| markup_expr(&attribute_group(attributes)));
    let content = markup_children(children);
    if can_emit_markup_tag(tag, Ident::parse_any) {
        let spread = grouped.map(|attrs| format!("\n    {{..{}}}\n", indent_lines(&attrs)));
        return format!("<{tag}{}>{content}\n</{tag}>", spread.unwrap_or_default());
    }
    let child = (!children.is_empty())
        .then(|| format!("\n    .child(view! {{{}\n    }})", indent_lines(&content)));
    let attrs = grouped.map(|attrs| format!("\n    .add_any_attr({})", indent_lines(&attrs)));
    let host = format!(
        "leptos::html::custom({tag:?}){}{}",
        child.unwrap_or_default(),
        attrs.unwrap_or_default()
    );
    format!("{{\n    {}\n}}", indent_lines(&host))
}

fn attribute_props(
    fields: &[crate::backend::FieldCode<'_>],
    taken: Names,
) -> (Names, Vec<PropBinding>, BTreeSet<Helper>) {
    let (taken, parts) = taken.thread(fields, |taken, field| {
        let (attribute, ty) = (field.attribute, field.ty);
        let prop = taken.next(&field_base(&attribute.name));
        let doc = docs(attribute.description.as_deref());
        let (value, called) = attribute_value(&attribute.ty.kind);
        let key = &attribute.name;
        (
            quote! {
                #doc
                #[prop(optional, into)]
                #prop: Option<leptos::prelude::Signal<#ty>>,
            },
            quote! {
                leptos::attr::custom::custom_attribute(
                    #key, move || #prop.map(|signal| { let value = signal.get(); #value })
                )
            },
            called,
        )
    });
    let helpers = parts.iter().flat_map(|(_, _, called)| called.iter().copied()).collect();
    let props = parts.into_iter().map(|(prop, entry, _)| (prop, entry)).collect();
    (taken, props, helpers)
}

fn component(code: &ElementCode<'_>) -> ComponentOutput {
    let (element, name) = (code.element, code.struct_name);
    let has_children = code.children == Children::Default;
    let mut taken = Names::default();
    if has_children {
        taken.reserve("children".to_owned());
    }
    let (taken, part_entries, helpers) = attribute_props(code.fields, taken);
    let (part_props, part_attributes): (Vec<_>, Vec<_>) = part_entries.into_iter().unzip();
    let (taken, properties) = properties(element, taken);
    let (property_props, property_attributes): (Vec<_>, Vec<_>) = properties.into_iter().unzip();
    let children = has_children.then(|| {
        (
            quote! {
                /// The default slot.
                #[prop(optional)]
                children: Option<leptos::prelude::Children>,
            },
            "{children.map(|children| children())}".to_owned(),
        )
    });
    let (taken, (slot_props, slot_texts)) = named_slots(element, taken);
    let (taken, events) = events(element, taken);
    let (mut taken, mounted) = taken.thread_opt(code.ref_name, |taken, handle| {
        let prop = taken.next("on_ref");
        (
            quote! {
                /// Receives the typed handle when the element mounts.
                #[prop(optional, into)]
                #prop: Option<leptos::prelude::UnsyncCallback<(super::#handle,)>>,
            },
            quote! { self::mounted_ref(#prop) },
        )
    });
    let binding = value_binding(element).map(|binding| {
        let prop = taken.next("bind_value");
        binding_entries(&prop, &binding)
    });
    let support: BTreeSet<ComponentSupport> = [
        mounted.is_some().then_some(ComponentSupport::MountedRef),
        binding.is_some().then_some(ComponentSupport::ValueBinding),
    ]
    .into_iter()
    .flatten()
    .collect();
    let (binding_prop, binding_attributes) = binding.unzip();
    let (ref_prop, ref_attr) = mounted.unzip();
    let (event_props, event_attributes): (Vec<_>, Vec<_>) = events.into_iter().unzip();
    let (children_prop, children_slot) = children.unzip();
    let props: Vec<TokenStream> = part_props
        .into_iter()
        .chain(property_props)
        .chain(children_prop)
        .chain(slot_props)
        .chain(event_props)
        .chain(ref_prop)
        .chain(binding_prop)
        .collect();
    let attributes: Vec<TokenStream> = part_attributes
        .into_iter()
        .chain(property_attributes)
        .chain(binding_attributes.into_iter().flatten())
        .chain(event_attributes)
        .chain(ref_attr)
        .collect();
    let slots: Vec<String> = children_slot.into_iter().chain(slot_texts).collect();
    let doc = docs(element.description.as_deref());
    let body = Bodies::placeholder(name, "view");
    let tokens = quote! {
        #doc
        #[leptos::component]
        pub fn #name(#(#props)*) -> impl leptos::prelude::IntoView {
            use leptos::prelude::*;
            view! { #body }
        }
    };
    ComponentOutput {
        tokens,
        helpers,
        bodies: Bodies::default().with(
            name,
            "view",
            view_body(element.tag.as_ref(), &attributes, &slots),
        ),
        support,
    }
}

fn binding_entries(prop: &Ident, binding: &ValueBinding<'_>) -> (TokenStream, Vec<TokenStream>) {
    let ty = &binding.ty;
    let tracked = encode_binding(binding, &quote! { signal.get() });
    let changed = changed_binding(binding, &quote! { signal.get_untracked() });
    let storage = binding.js_only.then(|| quote! { , leptos::prelude::LocalStorage });
    let declaration = quote! {
        /// Synchronizes the host's live `value` property with this signal.
        #[prop(optional)]
        #prop: Option<leptos::prelude::RwSignal<#ty #storage>>,
    };
    let write = quote! {{
        #prop.map(|signal| {
            let node = NodeRef::<leptos::html::Custom<&'static str>>::new();
            Effect::new(move |_| {
                if let Some(host) = node.get() {
                    self::write_value(&host, &#tracked);
                }
            });
            leptos::tachys::html::node_ref::node_ref(node)
        }).map_or(leptos::either::Either::Right(()), leptos::either::Either::Left)
    }};
    let listeners = binding.events.iter().map(|event| {
        quote! {
            leptos::ev::on(leptos::ev::Custom::new(#event), move |event: web_sys::Event| {
                let Some(signal) = #prop else { return };
                if let Some(value) = #changed {
                    signal.set(value);
                }
            })
        }
    });
    (declaration, std::iter::once(write).chain(listeners).collect())
}

/// A span keeps the content assigned when a reactive view replaces its root.
fn named_slots(element: &Element, taken: Names) -> (Names, (Vec<TokenStream>, Vec<String>)) {
    let render = |field: &Ident, slot: &str| {
        format!(
            "{{{field}.map(|content| view! {{\n    \
             <span slot={slot:?} style=\"display:contents\">{{content.run()}}</span>\n}})}}"
        )
    };
    let (taken, slots) = taken.thread(element.named_slots(), |taken, (slot, description)| {
        let prop = taken.fresh(&slot_base(taken, slot));
        let markup = taken.next(&format!("{prop}_markup"));
        let prop = field_ident(&prop);
        let doc = docs(description);
        let note = format!(
            " Wraps the content in a `<span slot={:?} style=\"display:contents\">`.",
            code_text(slot)
        );
        (
            quote! {
                #doc
                #[doc = #note]
                #[prop(optional, into)]
                #prop: Option<leptos::prelude::ViewFn>,
                #doc
                #[doc = #note]
                #[prop(optional, into)]
                #markup: Option<leptos::prelude::ViewFn>,
            },
            [render(&prop, slot), render(&markup, slot)].join("\n"),
        )
    });
    (taken, slots.into_iter().unzip())
}

/// Props and attribute expressions for the read-write JS properties of `element`.
fn properties(element: &Element, taken: Names) -> (Names, Vec<PropBinding>) {
    taken.thread(
        element.properties.iter().filter(|property| {
            property.access == Access::ReadWrite && markup_name(&property.name, '_')
        }),
        |taken, property| {
            let prop = taken.next(&field_base(&property.name));
            let (ty, storage) = property_type_of(&property.ty);
            let (storage, value) = property_signal(storage);
            let note = format!(" Sets the JS property `{}`.", code_text(&property.name));
            let key = &property.name;
            (
                quote! {
                    #[doc = #note]
                    #[prop(optional, into)]
                    #prop: Option<leptos::prelude::Signal<#ty #storage>>,
                },
                quote! {
                    leptos::tachys::html::property::prop(#key, move || #prop.map(|signal| #value))
                },
            )
        },
    )
}

/// The storage parameter and value reader for a JS property signal.
fn property_signal(storage: PropertyStorage) -> (Option<TokenStream>, TokenStream) {
    let local = || Some(quote! { , leptos::prelude::LocalStorage });
    let converted = || quote! { wasm_bindgen::JsValue::from(signal.get()) };
    match storage {
        PropertyStorage::Send => (None, converted()),
        PropertyStorage::Host => (local(), converted()),
        PropertyStorage::Raw => (local(), quote! { signal.get() }),
    }
}

/// A prop and the attribute expression that reads it.
type PropBinding = (TokenStream, TokenStream);

/// Callback props and listeners for the events of `element`.
fn events(element: &Element, taken: Names) -> (Names, Vec<PropBinding>) {
    taken.thread(
        element.events.iter().filter(|event| markup_name(&event.name, '-')),
        |taken, event| {
            let prop = taken.next(&format!("on_{}", field_base(&event.name)));
            let note = format!(" Called on `{}`.", code_text(&event.name));
            let descriptor = match event.name.as_str() {
                "change" => quote! { leptos::ev::change },
                name => quote! { leptos::ev::Custom::new(#name) },
            };
            (
                quote! {
                    #[doc = #note]
                    #[prop(optional, into)]
                    #prop: Option<leptos::prelude::Callback<web_sys::CustomEvent>>,
                },
                quote! {
                    leptos::ev::on(
                        #descriptor,
                        move |event: web_sys::Event| {
                            if let Some(callback) = #prop {
                                callback.run(wasm_bindgen::JsCast::unchecked_into(event));
                            }
                        }
                    )
                },
            )
        },
    )
}

/// The expression turning `value: T` into `Option<String>`, `None` for an
/// absent boolean attribute, and the helpers it calls.
fn attribute_value(kind: &ValueKind) -> (TokenStream, BTreeSet<Helper>) {
    match kind.markup_format() {
        AttributeFormat::Flag => (quote! { value.then(String::new) }, BTreeSet::new()),
        AttributeFormat::Text => (quote! { Some(value) }, BTreeSet::new()),
        AttributeFormat::Number => {
            (quote! { Some(self::js_number(value)) }, BTreeSet::from([Helper::JsNumber]))
        }
        AttributeFormat::Json(shape) => {
            let BackendOutput { tokens: write, helpers, .. } =
                json_value_expression(shape, &format_ident!("value"));
            (
                quote! { let value = &value; let out = &mut String::new(); #write Some(out.clone()) },
                helpers,
            )
        }
        AttributeFormat::Open => (quote! { Some(value.to_string()) }, BTreeSet::new()),
        AttributeFormat::Literals => (quote! { Some(value.as_str().to_owned()) }, BTreeSet::new()),
    }
}

use std::collections::BTreeSet;

use proc_macro2::{Ident, TokenStream};
use quote::{format_ident, quote};
use sofi_types::codegen::Unsupported;
use syn::ext::IdentExt;

use crate::{
    backend::{
        BackendOutput, Children, ComponentModule, ComponentOutput, ComponentSupport, ElementCode,
        FieldCode, Generator, Interop, ModuleCode, RenderedComponents, Scripts, Setters,
        ValueBinding, WriterHelper, accepts_tag, changed_binding, encode_binding, value_binding,
        value_binding_helpers,
    },
    engine::{
        PropertyStorage, docs,
        ident::{self, Names},
        json,
        pretty::{self, Bodies},
        property_type,
    },
    ir::{Access, AttributeFormat, Element, ValueKind},
};

/// The crates the generated file needs, for its header.
const NOTE: &str = " Needs the `leptos` (0.8, `csr`), `wasm-bindgen`, \
                    `js-sys` and `web-sys` (features `CustomEvent`, \
                    `Element`) crates. Event details \
                    read themselves: `SomeDetail::from_event(&event)`.";

/// Components for client-side rendering with leptos.
///
/// # Examples
///
/// ```
/// # use sofi_codegen::engine::PreparedModule;
/// let output = PreparedModule::new("kit.json", &[]).emit(&sofi_codegen::Leptos)?;
/// # Ok::<(), sofi_types::codegen::Error>(())
/// ```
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
    let ir = ComponentModule {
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
    let grouped = (!attributes.is_empty()).then(|| pretty::expr(&attribute_group(attributes)));
    let content = pretty::children(children);
    if accepts_tag(tag, Ident::parse_any) {
        let spread = grouped.map(|attrs| format!("\n    {{..{}}}\n", pretty::indent(&attrs)));
        return format!("<{tag}{}>{content}\n</{tag}>", spread.unwrap_or_default());
    }
    let child = (!children.is_empty())
        .then(|| format!("\n    .child(view! {{{}\n    }})", pretty::indent(&content)));
    let attrs = grouped.map(|attrs| format!("\n    .add_any_attr({})", pretty::indent(&attrs)));
    let host = format!(
        "leptos::html::custom({tag:?}){}{}",
        child.unwrap_or_default(),
        attrs.unwrap_or_default()
    );
    format!("{{\n    {}\n}}", pretty::indent(&host))
}

fn attribute_props(
    fields: &[FieldCode<'_>],
    taken: Names,
) -> (Names, Vec<PropBinding>, BTreeSet<WriterHelper>) {
    let (taken, parts) = taken.allocate(fields, |taken, field| {
        let (attribute, ty) = (field.attribute, field.ty);
        let prop = taken.fresh_field(&ident::snake(&attribute.name));
        let doc = docs::description(attribute.description.as_deref());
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
    let (taken, part_entries, helpers) = attribute_props(&code.fields, taken);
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
    let (mut taken, mounted) = taken.allocate_optional(code.ref_name, |taken, handle| {
        let prop = taken.fresh_field("on_ref");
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
        let prop = taken.fresh_field("bind_value");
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
    let doc = docs::description(element.description.as_deref());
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
    let (taken, slots) = taken.allocate(element.named_slots(), |taken, (slot, description)| {
        let prop = ident::slot_name(taken, slot);
        let markup = taken.fresh_field(&format!("{prop}_markup"));
        let prop = ident::field(&prop);
        let doc = docs::description(description);
        let note = format!(
            " Wraps the content in a `<span slot={:?} style=\"display:contents\">`.",
            docs::code(slot)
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
    taken.allocate(
        element.properties.iter().filter(|property| {
            property.access == Access::ReadWrite && markup_name(&property.name, '_')
        }),
        |taken, property| {
            let prop = taken.fresh_field(&ident::snake(&property.name));
            let (ty, storage) = property_type(&property.ty);
            let (storage, value) = property_signal(storage);
            let note = format!(" Sets the JS property `{}`.", docs::code(&property.name));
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
    taken.allocate(
        element.events.iter().filter(|event| markup_name(&event.name, '-')),
        |taken, event| {
            let prop = taken.fresh_field(&format!("on_{}", ident::snake(&event.name)));
            let note = format!(" Called on `{}`.", docs::code(&event.name));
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
fn attribute_value(kind: &ValueKind) -> (TokenStream, BTreeSet<WriterHelper>) {
    match kind.markup_format() {
        AttributeFormat::Flag => (quote! { value.then(String::new) }, BTreeSet::new()),
        AttributeFormat::Text => (quote! { Some(value) }, BTreeSet::new()),
        AttributeFormat::Number => {
            (quote! { Some(self::js_number(value)) }, BTreeSet::from([WriterHelper::JsNumber]))
        }
        AttributeFormat::Json(shape) => {
            let BackendOutput { tokens: json, helpers, .. } =
                json::expression(shape, &format_ident!("value"));
            (quote! { let value = &value; Some(#json) }, helpers)
        }
        AttributeFormat::Open => (quote! { Some(value.to_string()) }, BTreeSet::new()),
        AttributeFormat::Literals => (quote! { Some(value.as_str().to_owned()) }, BTreeSet::new()),
    }
}

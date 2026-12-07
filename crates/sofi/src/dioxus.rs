//! The dioxus backend of sofi: [`Dioxus`] adds Dioxus components
//! wrapping the custom elements (web renderer).
//!
//! `rsx!` in Dioxus 0.7 has no listener for arbitrary custom-element
//! events, so each event is an `on_<event>` prop attached in `onmounted`
//! with `addEventListener`; the closures live until the component unmounts.
//! Read-write JS properties are props set with `Reflect::set` on mount and
//! on every render after it when the value changed (`Object.is`). The optional
//! `on_ref` callback receives the typed handle after initial properties and listeners are set.
//!
//! A build script needs `sofi` with the `dioxus` feature as a build-dependency:
//!
//! ```no_run
//! // build.rs: one file, every element
//! fn main() -> Result<(), sofi::dioxus::Errors> {
//!     sofi::dioxus::build("node_modules/x-kit/custom-elements.json")
//! }
//! ```
//!
//! With settings; a glob or a rename rule that does not parse fails where it
//! is parsed:
//!
//! ```no_run
//! use sofi::dioxus::{Elements, Codegen};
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
//! use sofi::dioxus::{Elements, Errors, Codegen};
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
//! dioxus = { version = "0.7", features = ["web", "mounted"] }
//! wasm-bindgen = "0.2"
//! js-sys = "0.3"
//! web-sys = { version = "0.3", features = ["CustomEvent", "Element", "Event", "EventTarget"] }
//! ```
//!
//! The crate includes the file and uses the components in `rsx!`:
//!
//! ```ignore
//! include!(concat!(env!("OUT_DIR"), "/elements.rs"));
//! rsx! { components::XButton { disabled: true, "Go" } }
//! ```

use std::{collections::BTreeSet, path::PathBuf};

pub use crate::{Codegen, Errors};
use crate::{
    backend::{
        Access, Attribute, AttributeFormat, BackendOutput, Bodies, Children, ComponentModuleIr,
        ComponentOutput, ComponentSupport, Element, ElementCode, Generator, Helper, Interop,
        ModuleCode, Names, RenderedComponents, Scripts, Setters, can_emit_markup_tag,
        doc_attributes as docs, field_base, field_ident, indent_lines, json_value_expression,
        markup_children, markup_expr, property_type_of, slot_base,
    },
    backend::{
        ValueBinding, changed_binding, encode_binding, value_binding, value_binding_helpers,
    },
    codegen::code_text,
};
use proc_macro2::{Ident, TokenStream};
use quote::{format_ident, quote};
use syn::parse::Parse;

/// The crates the generated file needs, for its header.
const NOTE: &str = " Needs the `dioxus` (`web` and `mounted` features), `wasm-bindgen`, \
                    `js-sys` and `web-sys` (features `CustomEvent`, \
                    `Element`, `Event`, `EventTarget`) crates. Event details \
                    read themselves: `SomeDetail::from_event(&event)`.";

/// Field names the element structs take before their own: `rsx!` reads a
/// `key` prop as the list key.
const RESERVED_FIELDS: &[&str] = &["key"];

/// The elements of a manifest, generated with [`Dioxus`].
pub type Elements = crate::Elements<Dioxus>;

/// Writes `$OUT_DIR/elements.rs` for the `custom-elements.json` at
/// `manifest` with [`Dioxus`], and prints the cargo lines.
///
/// # Errors
///
/// Every failure of reading, generating or writing, together.
pub fn build(manifest: impl Into<PathBuf>) -> Result<(), Errors> {
    Elements::build(manifest)
}

/// Components for the web renderer of dioxus.
#[derive(Debug, Clone, Copy, Default)]
pub struct Dioxus;

impl Generator for Dioxus {
    const NAME: &'static str = "dioxus";
    const NOTE: &'static str = NOTE;
    const INTEROP: Interop = Interop::ClientReaders;
    const SCRIPTS: Scripts = Scripts::Omitted;
    const SETTERS: Setters = Setters::Omitted;
    // `#[component] fn X` defines `XProps` next to the component.
    const RESERVED_SUFFIXES: &'static [&'static str] = &["Props"];
    const RESERVED_FIELDS: &'static [&'static str] = RESERVED_FIELDS;
    const COMPONENT_PRELUDE: &'static [&'static str] = &["use dioxus::prelude::*;"];
    const RESERVED_PRELUDE_TYPES: &'static [&'static str] = &["Element", "EventHandler", "Signal"];

    fn reserved_component_types(&self, elements: &[Element]) -> Vec<&'static str> {
        let has_events = elements.iter().any(|el| !el.events.is_empty());
        let has_props = elements
            .iter()
            .flat_map(|el| &el.properties)
            .any(|prop| prop.access == Access::ReadWrite);
        [has_events.then_some("Listeners"), has_props.then_some("SentProperties")]
            .into_iter()
            .flatten()
            .collect()
    }

    fn module_items(&self, module: &ModuleCode<'_>) -> BackendOutput {
        components_module(module)
    }
}

/// The `components` module holding the element components; their props
/// name the element types from the parent module.
fn components_module(module: &ModuleCode<'_>) -> BackendOutput {
    let rendered = module.components(|_| true, component);
    let has = |kind| rendered.has_support(kind);
    let prelude = RenderedComponents::prelude_members(Dioxus::COMPONENT_PRELUDE);
    let parent_import = has(ComponentSupport::ParentImport).then(|| {
        RenderedComponents::support_member(ComponentSupport::ParentImport, quote! { use super::*; })
    });
    let listener_items =
        has(ComponentSupport::EventListeners).then(listeners).into_iter().flatten().map(|tokens| {
            RenderedComponents::support_member(ComponentSupport::EventListeners, tokens)
        });
    let sync_items =
        has(ComponentSupport::SyncedProperties).then(synced_properties).into_iter().flatten().map(
            |tokens| RenderedComponents::support_member(ComponentSupport::SyncedProperties, tokens),
        );
    let binding_items =
        has(ComponentSupport::ValueBinding).then(value_binding_helpers).into_iter().flatten().map(
            |tokens| RenderedComponents::support_member(ComponentSupport::ValueBinding, tokens),
        );
    let ir = ComponentModuleIr {
        doc: " Dioxus components, one per element, named like the element structs.",
        members: prelude
            .chain(parent_import)
            .chain(listener_items)
            .chain(sync_items)
            .chain(binding_items)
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

fn synced_properties() -> [TokenStream; 2] {
    [
        quote! {
            /// The element a component mounted and the property values last
            /// set on it.
            #[derive(Default)]
            struct SentProperties {
                element: Option<web_sys::Element>,
                values: Vec<wasm_bindgen::JsValue>,
            }
        },
        quote! {
            /// Sets the JS properties of the mounted element that have a value
            /// other than the one last set (`Object.is`).
            fn set_properties<const N: usize>(
                sent: &std::cell::RefCell<SentProperties>,
                properties: &impl Fn() -> [(&'static str, Option<wasm_bindgen::JsValue>); N],
            ) {
                let mut sent = sent.borrow_mut();
                let SentProperties { element, values } = &mut *sent;
                let Some(element) = element else {
                    return;
                };
                let properties = properties();
                values.resize(properties.len(), wasm_bindgen::JsValue::UNDEFINED);
                for ((name, value), last) in properties.iter().zip(values.iter_mut()) {
                    let Some(value) = value else {
                        continue;
                    };
                    if js_sys::Object::is(value, last) {
                        continue;
                    }
                    // A frozen or non-writable property keeps its value.
                    let _ = js_sys::Reflect::set(element, &wasm_bindgen::JsValue::from_str(name), value);
                    last.clone_from(value);
                }
            }
        },
    ]
}

/// The listener store and its helpers, for components with events.
fn listeners() -> [TokenStream; 3] {
    [
        quote! {
            /// Event listeners a component added, removed when it unmounts.
            type Listeners = std::rc::Rc<
                std::cell::RefCell<
                    Vec<(
                        web_sys::Element,
                        &'static str,
                        wasm_bindgen::closure::Closure<dyn FnMut(web_sys::Event)>,
                    )>,
                >,
            >;
        },
        quote! {
            /// A listener store whose listeners are removed on unmount.
            fn use_listeners() -> Listeners {
                let listeners = use_hook(Listeners::default);
                let store = listeners.clone();
                use_drop(move || {
                    for (element, name, closure) in store.borrow_mut().drain(..) {
                        // Removing a listener the element no longer has is harmless.
                        let _ = element.remove_event_listener_with_callback(
                            name,
                            wasm_bindgen::JsCast::unchecked_ref(closure.as_ref()),
                        );
                    }
                });
                listeners
            }
        },
        quote! {
            /// Calls `handler` on each `name` event of `element`.
            fn listen(
                listeners: &Listeners,
                element: &web_sys::Element,
                name: &'static str,
                handler: Option<EventHandler<web_sys::CustomEvent>>,
            ) {
                let Some(handler) = handler else {
                    return;
                };
                let closure = wasm_bindgen::closure::Closure::<dyn FnMut(web_sys::Event)>::new(
                    move |event: web_sys::Event| handler.call(wasm_bindgen::JsCast::unchecked_into(event)),
                );
                let target = wasm_bindgen::JsCast::unchecked_ref(closure.as_ref());
                if element.add_event_listener_with_callback(name, target).is_ok() {
                    listeners.borrow_mut().push((element.clone(), name, closure));
                }
            }
        },
    ]
}

fn property_prop_decls(
    properties: &[(Ident, &crate::model::Property)],
) -> (Vec<TokenStream>, Vec<TokenStream>) {
    properties
        .iter()
        .map(|(prop, property)| {
            let (ty, _) = property_type_of(&property.ty);
            let note = format!(" Sets the JS property `{}`.", code_text(&property.name));
            let decl = quote! { #[doc = #note] #prop: Option<#ty>, };
            let key = &property.name;
            let value = quote! { (#key, #prop.clone().map(wasm_bindgen::JsValue::from)) };
            (decl, value)
        })
        .unzip()
}

/// `#[component] fn #name` rendering the element: one optional prop per
/// attribute (as the element struct has them), one per named slot and
/// `children`.
fn component(code: &ElementCode<'_>) -> ComponentOutput {
    let (element, name) = (code.element, code.struct_name);
    let children = code.children == Children::Default;
    // Props are named in a copy of the struct's names, so they never rename a
    // slot or a global.
    let doc = docs(element.description.as_deref());
    let mut names = code.field_names.clone();
    let slot_prop = names.next("slot");
    let (taken, properties) = names.thread(
        element.properties.iter().filter(|property| property.access == Access::ReadWrite),
        |taken, property| (taken.next(&field_base(&property.name)), property),
    );
    let (taken, slots) = slots(element, taken);
    let (slot_props, slot_renders): (Vec<_>, Vec<_>) = slots.into_iter().unzip();
    let (taken, events) = taken.thread(element.events.iter(), |taken, event| {
        (taken.next(&format!("on_{}", field_base(&event.name))), event)
    });
    let (mut taken, mounted_ref) = taken.thread_opt(code.ref_name, mounted_ref);
    let listener_store = taken.next("sofi_listeners");
    let binding = value_binding(element)
        .map(|binding| binding_entries(&mut taken, &binding, &listener_store));
    let (ref_prop, mount_ref) = mounted_ref.unzip();
    let slot_attribute = quote! {
        /// Written as the `slot` attribute of the element: how it goes into a
        /// named slot of its parent.
        #slot_prop: Option<String>,
    };
    let field_props = code.fields.iter().map(|field| {
        let (ident, ty) = (field.ident, field.ty);
        quote! { #ident: Option<#ty>, }
    });
    let (property_props, values) = property_prop_decls(&properties);
    let event_props = events.iter().map(|(prop, event)| {
        let note = format!(" Called on `{}`.", code_text(&event.name));
        quote! { #[doc = #note] #prop: Option<EventHandler<web_sys::CustomEvent>>, }
    });
    let props: Vec<TokenStream> = field_props
        .chain([slot_attribute])
        .chain(property_props)
        .chain(slot_props)
        .chain(event_props)
        .chain(ref_prop)
        .chain(binding.as_ref().map(|(prop, _, _)| prop.clone()))
        .collect();
    let listeners =
        (!events.is_empty()).then(|| quote! { let #listener_store = self::use_listeners(); });
    let (sent, mount_properties) = property_statements(&mut taken, &values).unzip();
    let setup: Vec<TokenStream> = listeners
        .into_iter()
        .chain(sent)
        .chain(binding.as_ref().map(|(_, setup, _)| setup.clone()))
        .collect();
    let mount_events = events.iter().map(|(prop, event)| {
        let key = &event.name;
        quote! { self::listen(&#listener_store, sofi_element, #key, #prop); }
    });
    let support: BTreeSet<ComponentSupport> = [
        (!events.is_empty() || binding.is_some()).then_some(ComponentSupport::EventListeners),
        (!properties.is_empty()).then_some(ComponentSupport::SyncedProperties),
        binding.is_some().then_some(ComponentSupport::ValueBinding),
    ]
    .into_iter()
    .flatten()
    .collect();
    let mounted: Vec<TokenStream> = mount_properties
        .into_iter()
        .chain(binding.map(|(_, _, mount)| mount))
        .chain(mount_events)
        .chain(mount_ref)
        .collect();
    let (attributes, helpers) = attributes(code, &mounted, Some(&slot_prop));
    let children_prop = children.then(|| quote! { children: Element, });
    let children_render: Vec<String> =
        children.then(|| "{children}".to_owned()).into_iter().chain(slot_renders).collect();
    let (rsx_tag, literal_tag) = rsx_tag(element.tag.as_str());
    let markup = rsx_body(rsx_tag, &attributes, &children_render);
    let body = Bodies::placeholder(name, "rsx");
    let tokens = quote! {
        #doc
        #[component]
        pub fn #name(#(#props)* #children_prop) -> Element {
            #literal_tag
            #(#setup)*
            rsx! { #body }
        }
    };
    ComponentOutput {
        tokens,
        helpers,
        bodies: Bodies::default().with(name, "rsx", markup),
        support,
    }
}

fn rsx_tag(tag: &str) -> (&str, Option<TokenStream>) {
    if can_emit_markup_tag(tag, Ident::parse) {
        return (tag, None);
    }
    // Dioxus includes raw keyword prefixes in tag names, so only plain identifiers are safe.
    let metadata = quote! {
        mod dioxus_elements {
            pub(crate) use self::elements::*;
            pub(crate) mod elements {
                pub(crate) use dioxus::prelude::dioxus_elements::*;
                pub(crate) mod sofitag {
                    pub(crate) use super::div::*;
                    pub(crate) const TAG_NAME: &str = #tag;
                }
            }
        }
    };
    ("sofitag", Some(metadata))
}

fn mounted_ref(taken: &mut Names, handle: &Ident) -> (TokenStream, TokenStream) {
    let prop = taken.next("on_ref");
    (
        quote! {
            /// Receives the typed handle when the element mounts.
            #prop: Option<EventHandler<super::#handle>>,
        },
        quote! {
            let Some(callback) = #prop else { return; };
            callback.call(super::#handle::from(sofi_element.clone()));
        },
    )
}

fn binding_entries(
    taken: &mut Names,
    binding: &ValueBinding<'_>,
    listener_store: &Ident,
) -> (TokenStream, TokenStream, TokenStream) {
    let prop = taken.next("bind_value");
    let host = taken.next("sofi_binding_host");
    let read_value = taken.next("sofi_read_value");
    let ty = &binding.ty;
    let tracked = encode_binding(binding, &quote! { signal() });
    let peek = quote! { signal.with_peek(Clone::clone) };
    let untracked = encode_binding(binding, &peek);
    let changed = changed_binding(binding, &peek);
    let events = &binding.events;
    let declaration = quote! {
        /// Synchronizes the host's live `value` property with this signal.
        #prop: Option<Signal<#ty>>,
    };
    let setup = quote! {
        let mut #host = dioxus::prelude::use_signal(|| None::<web_sys::Element>);
        dioxus::prelude::use_effect(dioxus::prelude::use_reactive(&#prop, move |binding| {
            if let (Some(signal), Some(host)) = (binding, #host()) {
                self::write_value(&host, &#tracked);
            }
        }));
        let #read_value = dioxus::prelude::use_callback(move |event: web_sys::CustomEvent| {
            let Some(mut signal) = #prop else { return };
            if let Some(value) = #changed {
                signal.set(value);
            }
        });
    };
    let mount = quote! {
        #host.set(Some(sofi_element.clone()));
        if let Some(signal) = #prop {
            self::write_value(sofi_element, &#untracked);
        }
        #(self::listen(&#listener_store, sofi_element, #events, Some(#read_value));)*
    };
    (declaration, setup, mount)
}

/// A span assigns a slot to opaque component output, fragments and text alike.
fn slots(element: &Element, taken: Names) -> (Names, Vec<(TokenStream, String)>) {
    let render = |field: &Ident, literal: &str| {
        format!(
            "if let Some(content) = {field} {{\n    span {{\n        slot: {literal:?},\n        \
             style: \"display:contents\",\n        {{content}},\n    }}\n}}"
        )
    };
    taken.thread(element.named_slots(), |taken, (slot, description)| {
        let prop = taken.fresh(&slot_base(taken, slot));
        let markup = taken.next(&format!("{prop}_markup"));
        let prop = field_ident(&prop);
        let slot_doc = docs(description);
        // Every string in `rsx!` is a format string: braces are doubled.
        let literal = slot.replace('{', "{{").replace('}', "}}");
        let note = format!(
            " Wraps the content in a `<span slot={:?} style=\"display:contents\">`.",
            code_text(slot)
        );
        (
            quote! {
                #slot_doc
                #[doc = #note]
                #prop: Option<Element>,
                #slot_doc
                #[doc = #note]
                #markup: Option<Element>,
            },
            [render(&prop, &literal), render(&markup, &literal)].join("\n"),
        )
    })
}

/// `tag {` with one `key: value,` per line, the children, `}`: an `rsx!`
/// body.
fn rsx_body(tag: &str, attributes: &[(String, TokenStream)], children: &[String]) -> String {
    let attrs = attributes
        .iter()
        .map(|(key, value)| format!("\n    {key}: {},", indent_lines(&markup_expr(value))))
        .collect::<Vec<_>>()
        .concat();
    format!("{tag} {{{attrs}{}\n}}", markup_children(children))
}

/// The statements that create the sent-property store and set the values (in
/// the component body), and that hand the mounted element to the store; none
/// without `values`.
fn property_statements(
    taken: &mut Names,
    values: &[TokenStream],
) -> Option<(TokenStream, TokenStream)> {
    if values.is_empty() {
        return None;
    }
    let sent = taken.next("sofi_sent");
    let properties = taken.next("sofi_properties");
    let setup = quote! {
        let #sent = dioxus::prelude::use_hook(|| std::rc::Rc::new(std::cell::RefCell::new(SentProperties::default())));
        let #properties = move || [#(#values),*];
        self::set_properties(&#sent, &#properties);
    };
    let mount = quote! {
        *#sent.borrow_mut() = SentProperties {
            element: Some(sofi_element.clone()),
            values: Vec::new(),
        };
        self::set_properties(&#sent, &#properties);
    };
    Some((setup, mount))
}

/// The `rsx!` attributes of the element and the helpers their values call:
/// `onmounted` running `mounted` (none without statements), then one per
/// field, then `slot` from the prop `slot_prop`.
fn attributes(
    code: &ElementCode<'_>,
    mounted: &[TokenStream],
    slot_prop: Option<&Ident>,
) -> (Vec<(String, TokenStream)>, BTreeSet<Helper>) {
    let onmounted = (!mounted.is_empty()).then(|| {
        (
            "onmounted".to_owned(),
            quote! {
                move |sofi_event: dioxus::prelude::MountedEvent| {
                    if let Some(sofi_element) = sofi_event.data().downcast::<web_sys::Element>() {
                        #(#mounted)*
                    }
                }
            },
        )
    });
    let fields: Vec<((String, TokenStream), BTreeSet<Helper>)> = code
        .fields
        .iter()
        .map(|field| {
            let key = &field.attribute.name;
            let (value, called) = attribute_value(field.attribute, field.ident);
            ((quote! { #key }.to_string(), value), called)
        })
        .collect();
    let helpers = fields.iter().flat_map(|(_, called)| called.iter().copied()).collect();
    let slot = slot_prop.map(|prop| ("slot".to_owned(), quote! { #prop }));
    let attributes = onmounted
        .into_iter()
        .chain(fields.into_iter().map(|(attribute, _)| attribute))
        .chain(slot)
        .collect();
    (attributes, helpers)
}

/// The `rsx!` attribute value for the prop `field` and the helpers it calls:
/// `None` leaves the attribute out.
fn attribute_value(attribute: &Attribute, field: &Ident) -> (TokenStream, BTreeSet<Helper>) {
    match attribute.ty.kind.markup_format() {
        AttributeFormat::Flag => (quote! { #field.filter(|on| *on).map(|_| "") }, BTreeSet::new()),
        AttributeFormat::Text => (quote! { #field }, BTreeSet::new()),
        AttributeFormat::Number => {
            (quote! { #field.map(self::js_number) }, BTreeSet::from([Helper::JsNumber]))
        }
        AttributeFormat::Json(shape) => {
            let BackendOutput { tokens: write, helpers, .. } =
                json_value_expression(shape, &format_ident!("value"));
            (
                quote! {
                    #field.as_ref().map(|value| {
                        let mut text = String::new();
                        { let out = &mut text; #write }
                        text
                    })
                },
                helpers,
            )
        }
        AttributeFormat::Open => {
            (quote! { #field.as_ref().map(ToString::to_string) }, BTreeSet::new())
        }
        AttributeFormat::Literals => {
            (quote! { #field.as_ref().map(|value| value.as_str().to_owned()) }, BTreeSet::new())
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        manifest::cem::Manifest,
        model::{Element, Slot, elements},
    };

    use super::{Names, slots};

    #[test]
    fn braces_of_a_slot_name_are_doubled_in_the_rsx_literal() {
        let json = r#"{"modules": [{"path": "x.js", "declarations": [
            {"name": "X", "customElement": true, "tagName": "x-a"}]}]}"#;
        let manifest = serde_json::from_str::<Manifest>(json).ok();
        let rendered: Vec<String> = manifest
            .iter()
            .flat_map(|manifest| elements(manifest, None).0)
            .map(|element| Element {
                slots: vec![Slot::Named {
                    name: "{std::process::abort()}".to_owned(),
                    description: None,
                }],
                ..element
            })
            .flat_map(|element| slots(&element, Names::default()).1)
            .map(|(_, render)| render)
            .collect();
        assert_eq!(rendered.len(), 1);
        assert!(
            rendered.iter().all(|render| render.contains(r#"slot: "{{std::process::abort()}}","#)),
            "{rendered:?}"
        );
    }
}

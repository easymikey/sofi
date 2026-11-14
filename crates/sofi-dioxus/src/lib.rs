//! The dioxus backend of sofi: [`Dioxus`] adds Dioxus components
//! wrapping the custom elements (web renderer).
//!
//! `rsx!` in Dioxus 0.7 has no listener for arbitrary custom-element
//! events, so each event is an `on_<event>` prop attached in `onmounted`
//! with `addEventListener`; the closures live until the component unmounts.
//! Read-write JS properties are props set with `Reflect::set` on mount and
//! on every render after it when the value changed (`Object.is`).
//!
//! A build script needs only `sofi-dioxus` as a build-dependency:
//!
//! ```no_run
//! // build.rs: one file, every element
//! fn main() -> Result<(), sofi_dioxus::Errors> {
//!     sofi_dioxus::build("node_modules/x-kit/custom-elements.json")
//! }
//! ```
//!
//! With settings; a bad glob, a bad rename pattern and a missing manifest
//! arrive together:
//!
//! ```no_run
//! use sofi_dioxus::{Elements, Errors, Plan};
//!
//! fn main() -> Result<(), Errors> {
//!     let elements = Elements::new("node_modules/x-kit/custom-elements.json")
//!         .only(["x-*"])
//!         .except(["x-icon"])
//!         .rename("x-*", "acme-*");
//!     Plan::file("elements.rs", elements).run()
//! }
//! ```
//!
//! Two libraries in one crate; nothing is written when either fails:
//!
//! ```no_run
//! use sofi_dioxus::{Elements, Errors, Plan};
//!
//! fn main() -> Result<(), Errors> {
//!     Plan::from([
//!         Plan::file("shoelace.rs", Elements::new("vendor/shoelace.json")),
//!         Plan::file("material.rs", Elements::new("vendor/material.json")),
//!     ])
//!     .run()
//! }
//! ```
//!
//! The generated code needs these `[dependencies]`:
//!
//! ```toml
//! dioxus = { version = "0.7", features = ["web"] }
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

use proc_macro2::{Ident, TokenStream};
use quote::{format_ident, quote};
use sofi_core::{
    Backend, Interop, Scripts, Setters,
    backend::{
        Access, Attribute, AttributeKind, BackendOutput, Bodies, Children, Element, ElementCode,
        Helper, ModuleCode, Names, Slot, UnionMember, Unsupported, doc_attributes as docs,
        field_base, field_ident, indent_lines, invalid_markup_tag, json_value_expression,
        markup_expr, property_type, slot_base,
    },
};
pub use sofi_core::{Errors, Plan};

/// The crates the generated file needs, for its header.
const NOTE: &str = " Needs the `dioxus` (`web` feature), `wasm-bindgen`, \
                    `js-sys` and `web-sys` (features `CustomEvent`, \
                    `Element`, `Event`, `EventTarget`) crates. Event details \
                    read themselves: `SomeDetail::from_event(&event)`.";

/// Field names the element structs take before their own: `rsx!` reads a
/// `key` prop as the list key.
const RESERVED_FIELDS: &[&str] = &["key"];

/// The elements of a manifest, generated with [`Dioxus`].
pub type Elements = sofi_core::Elements<Dioxus>;

/// Writes `$OUT_DIR/elements.rs` for the `custom-elements.json` at
/// `manifest` with [`Dioxus`], and prints the cargo lines.
///
/// # Errors
///
/// Every failure of reading, generating or writing, together.
pub fn build(manifest: impl Into<PathBuf>) -> Result<(), Errors> {
    Plan::file("elements.rs", Elements::new(manifest)).run()
}

/// Components for the web renderer of dioxus.
#[derive(Debug, Clone, Copy, Default)]
pub struct Dioxus;

impl Backend for Dioxus {
    const NAME: &'static str = "dioxus";
    const NOTE: &'static str = NOTE;
    const INTEROP: Interop = Interop::ClientReaders;
    const SCRIPTS: Scripts = Scripts::Omitted;
    const SETTERS: Setters = Setters::Omitted;
    // `#[component] fn X` defines `XProps` next to the component.
    const RESERVED_SUFFIXES: &'static [&'static str] = &["Props"];
    const RESERVED_FIELDS: &'static [&'static str] = RESERVED_FIELDS;

    fn unsupported(&self, element: &Element) -> Vec<Unsupported> {
        invalid_markup_tag(element).into_iter().collect()
    }

    fn element_items(&self, _element: &ElementCode<'_>) -> BackendOutput {
        BackendOutput::default()
    }

    fn module_items(&self, module: &ModuleCode<'_>) -> BackendOutput {
        let events = module.elements.iter().any(|code| !code.element.events.is_empty());
        let properties = module
            .elements
            .iter()
            .flat_map(|code| &code.element.properties)
            .any(|property| property.access == Access::ReadWrite);
        let items = module
            .elements
            .iter()
            .map(component)
            .fold(BackendOutput::default(), BackendOutput::merge);
        let from_super = module
            .elements
            .iter()
            .flat_map(|code| &code.element.attributes)
            .any(|attribute| names_parent(&attribute.ty.kind));
        let tokens = components_module(&items.tokens, events, properties, from_super);
        BackendOutput { tokens, ..items }
    }
}

/// Whether an attribute of `kind` puts a type or a helper of the parent module in a component.
fn names_parent(kind: &AttributeKind) -> bool {
    !matches!(
        kind,
        AttributeKind::Boolean
            | AttributeKind::String
            | AttributeKind::JsOnly(_)
            | AttributeKind::Unknown(_)
    )
}

/// The `components` module holding the element components; their props
/// name the element types from the parent module.
fn components_module(
    components: &TokenStream,
    events: bool,
    properties: bool,
    from_super: bool,
) -> TokenStream {
    let import = from_super.then(|| quote! { use super::*; });
    let listeners = events.then(listeners);
    let set = properties.then(|| {
        quote! {
            /// The element a component mounted and the property values last
            /// set on it.
            #[derive(Default)]
            struct SentProperties {
                element: Option<web_sys::Element>,
                values: Vec<wasm_bindgen::JsValue>,
            }

            /// Sets the JS properties of the mounted element that have a value
            /// other than the one last set (`Object.is`).
            fn set_properties(
                sent: &std::cell::RefCell<SentProperties>,
                properties: &[(&str, Option<wasm_bindgen::JsValue>)],
            ) {
                let mut sent = sent.borrow_mut();
                let SentProperties { element, values } = &mut *sent;
                let Some(element) = element else {
                    return;
                };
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
        }
    });
    quote! {
        /// Dioxus components, one per element, named like the element structs.
        pub mod components {
            use dioxus::prelude::*;
            #import

            #listeners
            #set
            #components
        }
    }
}

/// The listener store and its helpers, for components with events.
fn listeners() -> TokenStream {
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
    }
}

/// `#[component] fn #name` rendering the element: one optional prop per
/// attribute (as the element struct has them), one per named slot and
/// `children`.
fn component(code: &ElementCode<'_>) -> BackendOutput {
    let (element, name) = (code.element, code.struct_name);
    let children = code.children == Children::Default;
    // Props are named in a copy of the struct's names, so they never rename a
    // slot or a global.
    let doc = docs(element.description.as_deref());
    let (names, slot_idents) =
        code.field_names.clone().thread(["slot"], |taken, base| field_ident(&taken.fresh(base)));
    let (taken, properties) = names.thread(
        element.properties.iter().filter(|property| property.access == Access::ReadWrite),
        |taken, property| (field_ident(&taken.fresh(&field_base(&property.name))), property),
    );
    let (taken, slots) = slots(element, taken);
    let (slot_props, slot_renders): (Vec<_>, Vec<_>) = slots.into_iter().unzip();
    let (_, events) = taken.thread(element.events.iter(), |taken, event| {
        let prop = format!("on_{}", field_base(&event.name));
        (field_ident(&taken.fresh(&prop)), event)
    });
    let slot_prop = slot_idents.first();
    let slot_attribute = quote! {
        /// Written as the `slot` attribute of the element: how it goes into a
        /// named slot of its parent.
        #slot_prop: Option<String>,
    };
    let field_props = code.fields.iter().map(|field| {
        let (ident, ty) = (field.ident, field.ty);
        quote! { #ident: Option<#ty>, }
    });
    let property_props = properties.iter().map(|(prop, property)| {
        let (ty, _) = property_type(&property.kind);
        let note = format!(" Sets the JS property `{}`.", property.name);
        quote! {
            #[doc = #note]
            #prop: Option<#ty>,
        }
    });
    let event_props = events.iter().map(|(prop, event)| {
        let note = format!(" Called on `{}`.", event.name);
        quote! {
            #[doc = #note]
            #prop: Option<EventHandler<web_sys::CustomEvent>>,
        }
    });
    let props: Vec<TokenStream> = field_props
        .chain([slot_attribute])
        .chain(property_props)
        .chain(slot_props)
        .chain(event_props)
        .collect();
    let values: Vec<TokenStream> = properties
        .iter()
        .map(|(prop, property)| {
            let key = &property.name;
            quote! { (#key, #prop.clone().map(wasm_bindgen::JsValue::from)) }
        })
        .collect();
    let listeners = (!events.is_empty()).then(|| quote! { let sofi_listeners = use_listeners(); });
    let (sent, mount_properties) = property_statements(&values);
    let setup: Vec<TokenStream> = listeners.into_iter().chain(sent).collect();
    let mount_events = events.iter().map(|(prop, event)| {
        let key = &event.name;
        quote! { listen(&sofi_listeners, sofi_element, #key, #prop); }
    });
    let mounted: Vec<TokenStream> = mount_properties.into_iter().chain(mount_events).collect();
    let (attributes, helpers) = attributes(code, &mounted, slot_prop);
    let children_prop = children.then(|| quote! { children: Element, });
    let children_render: Vec<String> =
        children.then(|| "{children}".to_owned()).into_iter().chain(slot_renders).collect();
    let body = Bodies::placeholder(name, "rsx");
    let tokens = quote! {
        #doc
        #[component]
        pub fn #name(#(#props)* #children_prop) -> Element {
            #(#setup)*
            rsx! { #body }
        }
    };
    BackendOutput {
        tokens,
        helpers,
        bodies: Bodies::default().with(
            name,
            "rsx",
            rsx_body(element.tag.as_ref(), &attributes, &children_render),
        ),
        ..BackendOutput::default()
    }
}

/// The props and `rsx!` children of each named slot of `element`: a prop
/// rendered as it is, whose element carries `slot` itself, and a `_markup`
/// prop in a `<span>`. A prop named like another one gets `_slot`.
fn slots(element: &Element, taken: Names) -> (Names, Vec<(TokenStream, String)>) {
    taken.thread(
        element.slots.iter().filter_map(|slot| match slot {
            Slot::Named { name, description } => Some((name, description)),
            Slot::Default => None,
        }),
        |taken, (slot, description)| {
            let prop = field_ident(&taken.fresh(&slot_base(taken, slot)));
            let markup = field_ident(&taken.fresh(&format!("{prop}_markup")));
            let slot_doc = docs(description.as_deref());
            let note = format!(
                " Takes a generated element, rendered with no wrapper: give it `slot: \"{slot}\"`. \
                 Free content goes through `{markup}`."
            );
            let markup_note = format!(
                " Takes free content, rendered inside `<span slot=\"{slot}\" \
                 style=\"display:contents\">`. A generated element goes through `{prop}`."
            );
            (
                quote! {
                    #slot_doc
                    #[doc = #note]
                    #prop: Option<Element>,
                    #slot_doc
                    #[doc = #markup_note]
                    #markup: Option<Element>,
                },
                format!(
                    "if let Some({prop}) = {prop} {{\n    {{{prop}}}\n}}\nif let Some({markup}) = \
                     {markup} {{\n    span {{\n        slot: {slot:?},\n        style: \
                     \"display:contents\",\n        {{{markup}}},\n    }}\n}}"
                ),
            )
        },
    )
}

/// `tag {` with one `key: value,` per line, the children, `}`: an `rsx!`
/// body.
fn rsx_body(tag: &str, attributes: &[(String, TokenStream)], children: &[String]) -> String {
    let attrs = attributes
        .iter()
        .map(|(key, value)| format!("\n    {key}: {},", indent_lines(&markup_expr(value))))
        .collect::<Vec<_>>()
        .concat();
    let kids = children
        .iter()
        .map(|child| format!("\n    {}", indent_lines(child)))
        .collect::<Vec<_>>()
        .concat();
    format!("{tag} {{{attrs}{kids}\n}}")
}

/// The statements that create the sent-property store and set the values (in
/// the component body), and that hand the mounted element to the store; none
/// without `values`.
fn property_statements(values: &[TokenStream]) -> (Option<TokenStream>, Option<TokenStream>) {
    let sent = (!values.is_empty()).then(|| {
        quote! {
            let sofi_sent = use_hook(|| std::rc::Rc::new(std::cell::RefCell::new(SentProperties::default())));
            let sofi_properties = [#(#values),*];
            set_properties(&sofi_sent, &sofi_properties);
        }
    });
    let mount = (!values.is_empty()).then(|| {
        quote! {
            *sofi_sent.borrow_mut() = SentProperties {
                element: Some(sofi_element.clone()),
                values: Vec::new(),
            };
            set_properties(&sofi_sent, &sofi_properties);
        }
    });
    (sent, mount)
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
                move |sofi_event: MountedEvent| {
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
            let (value, called) = value(field.attribute, field.ident);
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
fn value(attribute: &Attribute, field: &Ident) -> (TokenStream, BTreeSet<Helper>) {
    match &attribute.ty.kind {
        AttributeKind::Boolean => (quote! { #field.filter(|on| *on).map(|_| "") }, BTreeSet::new()),
        AttributeKind::String | AttributeKind::JsOnly(_) | AttributeKind::Unknown(_) => {
            (quote! { #field }, BTreeSet::new())
        }
        AttributeKind::Number => {
            (quote! { #field.map(js_number) }, BTreeSet::from([Helper::JsNumber]))
        }
        AttributeKind::Json(shape) => {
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
        AttributeKind::Union(members) | AttributeKind::Alias { members, .. }
            if members.iter().any(|member| {
                matches!(member, UnionMember::String | UnionMember::Number | UnionMember::Boolean)
            }) =>
        {
            (quote! { #field.as_ref().map(ToString::to_string) }, BTreeSet::new())
        }
        AttributeKind::Union(_) | AttributeKind::Alias { .. } => {
            (quote! { #field.as_ref().map(|value| value.as_str().to_owned()) }, BTreeSet::new())
        }
    }
}

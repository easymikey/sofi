// style: legacy
//! The dioxus port of sofi: [`DioxusBackend`] adds Dioxus components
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
//! // build.rs
//! fn main() -> Result<(), sofi_dioxus::Error> {
//!     sofi_dioxus::builder("node_modules/x-kit/custom-elements.json")
//!         .tags(["x-*"])
//!         .run()?;
//!     Ok(())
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
pub use sofi_core::{self, Builder, Error};
use sofi_core::{
    Backend,
    Content,
    Interop,
    LayoutSupport,
    Scripts,
    port::{
        Access,
        Attribute,
        Bodies,
        Children,
        Diagnostic,
        Element,
        ElementCode,
        Emitted,
        Helper,
        ModuleCode,
        TypeKind as Kind,
        UnionMember as Member,
        dioxus_markup,
        doc_attributes as docs,
        field_base,
        field_ident,
        invalid_markup_tag,
        json_value_expression,
        property_type,
    },
};

/// The crates the generated file needs, for its header.
const NOTE: &str = " Needs the `dioxus` (`web` feature), `wasm-bindgen`, \
                    `js-sys` and `web-sys` (features `CustomEvent`, \
                    `Element`, `Event`, `EventTarget`) crates. Event details \
                    read themselves: `SomeDetail::from_event(&event)`.";

/// Field names the element structs take before their own: `rsx!` reads a
/// `key` prop as the list key.
const RESERVED_FIELDS: &[&str] = &["key"];

/// A [`Builder`] for the `custom-elements.json` at `manifest`,
/// with [`DioxusBackend`]. The port writes one file: `split(true)` makes `run`
/// return [`Error::SplitBackend`].
pub fn builder(manifest: impl Into<PathBuf>) -> Builder {
    Builder::new(manifest).backend(DioxusBackend)
}

/// Components for the web renderer of dioxus.
#[derive(Debug, Clone, Copy, Default)]
pub struct DioxusBackend;

impl Backend for DioxusBackend {
    fn name(&self) -> &'static str {
        "dioxus"
    }

    fn header_note(&self) -> &'static str {
        NOTE
    }

    fn content(&self) -> Content {
        Content::Html
    }

    fn interop(&self) -> Interop {
        Interop::ClientReaders
    }

    fn scripts(&self) -> Scripts {
        Scripts::Omitted
    }

    fn layouts(&self) -> LayoutSupport {
        LayoutSupport::SingleFileOnly
    }

    fn reserved_type_names(&self, struct_base: &str) -> Vec<String> {
        // `#[component] fn X` defines `XProps` next to the component.
        vec![format!("{struct_base}Props")]
    }

    fn reserved_field_names(&self) -> &'static [&'static str] {
        RESERVED_FIELDS
    }

    fn diagnostics(&self, elements: &[Element]) -> Vec<Diagnostic> {
        elements
            .iter()
            .filter_map(|element| invalid_markup_tag(element, self.name()))
            .collect()
    }

    fn element_items(&self, _element: &ElementCode<'_>) -> Emitted {
        Emitted::default()
    }

    fn module_items(&self, module: &ModuleCode<'_>) -> Emitted {
        let events = module
            .elements
            .iter()
            .any(|code| !code.element.events.is_empty());
        let properties = module.elements.iter().any(|code| {
            code.element
                .properties
                .iter()
                .any(|property| property.access == Access::ReadWrite)
        });
        let items = module
            .elements
            .iter()
            .map(component)
            .fold(Emitted::default(), Emitted::merge);
        let tokens = components_module(&items.tokens, events, properties);
        Emitted { tokens, ..items }
    }
}

/// The `components` module holding the element components; their props
/// name the element types from the parent module.
fn components_module(
    components: &TokenStream,
    events: bool,
    properties: bool,
) -> TokenStream {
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
            #[allow(unused_imports, reason = "not every element has typed props")]
            use super::*;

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
/// attribute (as the element struct has them) and `children`.
fn component(code: &ElementCode<'_>) -> Emitted {
    let (element, name) = (code.element, code.struct_name);
    let children = code.children == Children::Default;
    // Props are named in a copy of the struct's names, so they never rename a
    // slot or a global.
    let mut taken = code.field_names.clone();
    let doc = docs(element.description.as_deref());
    let properties = element
        .properties
        .iter()
        .filter(|property| property.access == Access::ReadWrite)
        .map(|property| {
            (
                field_ident(&taken.fresh(&field_base(&property.name))),
                property,
            )
        })
        .collect::<Vec<_>>();
    let events = element
        .events
        .iter()
        .map(|event| {
            let prop = format!("on_{}", field_base(&event.name));
            (field_ident(&taken.fresh(&prop)), event)
        })
        .collect::<Vec<_>>();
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
        .chain(property_props)
        .chain(event_props)
        .collect();
    let values: Vec<TokenStream> = properties
        .iter()
        .map(|(prop, property)| {
            let key = &property.name;
            quote! { (#key, #prop.clone().map(wasm_bindgen::JsValue::from)) }
        })
        .collect();
    let listeners =
        (!events.is_empty()).then(|| quote! { let sofi_listeners = use_listeners(); });
    let (sent, mount_properties) = property_statements(&values);
    let setup: Vec<TokenStream> = listeners.into_iter().chain(sent).collect();
    let mount_events = events.iter().map(|(prop, event)| {
        let key = &event.name;
        quote! { listen(&sofi_listeners, sofi_element, #key, #prop); }
    });
    let mounted: Vec<TokenStream> =
        mount_properties.into_iter().chain(mount_events).collect();
    let (attributes, helpers) = attributes(code, &mounted);
    let children_prop = children.then(|| quote! { children: Element, });
    let children_render: Vec<String> = children
        .then(|| "{children}".to_owned())
        .into_iter()
        .collect();
    let body = Bodies::placeholder(name, "rsx");
    let tokens = quote! {
        #doc
        #[component]
        pub fn #name(#(#props)* #children_prop) -> Element {
            #(#setup)*
            rsx! { #body }
        }
    };
    Emitted {
        tokens,
        helpers,
        bodies: Bodies::default().with(
            name,
            "rsx",
            dioxus_markup(&element.tag, &attributes, &children_render),
        ),
        ..Emitted::default()
    }
}

/// The statements that create the sent-property store and set the values (in
/// the component body), and that hand the mounted element to the store; none
/// without `values`.
fn property_statements(
    values: &[TokenStream],
) -> (Option<TokenStream>, Option<TokenStream>) {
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
/// field.
fn attributes(
    code: &ElementCode<'_>,
    mounted: &[TokenStream],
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
    let helpers = fields
        .iter()
        .flat_map(|(_, called)| called.iter().copied())
        .collect();
    let attributes = onmounted
        .into_iter()
        .chain(fields.into_iter().map(|(attribute, _)| attribute))
        .collect();
    (attributes, helpers)
}

/// The `rsx!` attribute value for the prop `field` and the helpers it calls:
/// `None` leaves the attribute out.
fn value(attribute: &Attribute, field: &Ident) -> (TokenStream, BTreeSet<Helper>) {
    match &attribute.ty.kind {
        Kind::Boolean => (
            quote! { #field.filter(|on| *on).map(|_| "") },
            BTreeSet::new(),
        ),
        Kind::String | Kind::Host(_) | Kind::Unknown(_) => {
            (quote! { #field }, BTreeSet::new())
        }
        Kind::Number => (quote! { #field.map(js_number) }, BTreeSet::new()),
        Kind::Json(shape) => {
            let Emitted {
                tokens: write,
                helpers,
                ..
            } = json_value_expression(shape, &format_ident!("value"));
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
        Kind::Union(members) | Kind::Named { members, .. }
            if members.iter().any(|member| {
                matches!(member, Member::String | Member::Number | Member::Boolean)
            }) =>
        {
            (
                quote! { #field.as_ref().map(ToString::to_string) },
                BTreeSet::new(),
            )
        }
        Kind::Union(_) | Kind::Named { .. } => (
            quote! { #field.as_ref().map(|value| value.as_str().to_owned()) },
            BTreeSet::new(),
        ),
    }
}

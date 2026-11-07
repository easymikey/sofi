//! Dioxus components wrapping the custom elements (web renderer).
//!
//! `rsx!` in Dioxus 0.7 has no listener for arbitrary custom-element
//! events, so each event is an `on_<event>` prop attached in `onmounted`
//! with `addEventListener`; the closures live until the component unmounts.
//! Read-write JS properties are props set with `Reflect::set` on mount and
//! on every render after it when the value changed (`Object.is`).

use proc_macro2::{Ident, TokenStream};
use quote::{format_ident, quote};

use super::{Json, Names, docs, field_base, field_ident};
use crate::ir::{Access, Attribute, Element, Kind, Member};

/// The crates the generated file needs, for its header.
pub(super) const NOTE: &str = " Needs the `dioxus` (`web` feature), `wasm-bindgen`, \
                                `js-sys` and `web-sys` (features `CustomEvent`, \
                                `Element`, `Event`, `EventTarget`) crates. Event details \
                                read themselves: `SomeDetail::from_event(&event)`.";

/// The `components` module holding the element components; their props
/// name the element types from the parent module.
pub(super) fn module(
    components: &[TokenStream],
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
            #(#components)*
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

/// `#[component] fn #name` rendering `element`: one optional prop per
/// attribute (`fields` and `types` from the element struct) and `children`.
pub(super) fn component(
    element: &Element,
    name: &Ident,
    fields: &[Ident],
    types: &[TokenStream],
    children: bool,
    taken: &mut Names,
    json: &mut Json,
) -> TokenStream {
    let doc = docs(element.description.as_deref());
    let mut props: Vec<TokenStream> = fields
        .iter()
        .zip(types)
        .map(|(field, ty)| quote! { #field: Option<#ty>, })
        .collect();
    let mut setup = Vec::new();
    let mut mounted = Vec::new();
    if !element.events.is_empty() {
        setup.push(quote! { let sofi_listeners = use_listeners(); });
    }
    let mut values = Vec::new();
    for property in &element.properties {
        if property.access != Access::ReadWrite {
            continue;
        }
        let prop = field_ident(&taken.fresh(&field_base(&property.name)));
        let (ty, _) = super::leptos::property_type(&property.kind);
        let note = format!(" Sets the JS property `{}`.", property.name);
        props.push(quote! {
            #[doc = #note]
            #prop: Option<#ty>,
        });
        let key = &property.name;
        values.push(quote! { (#key, #prop.clone().map(wasm_bindgen::JsValue::from)) });
    }
    if !values.is_empty() {
        setup.push(quote! {
            let sofi_sent = use_hook(|| std::rc::Rc::new(std::cell::RefCell::new(SentProperties::default())));
            let sofi_properties = [#(#values),*];
            set_properties(&sofi_sent, &sofi_properties);
        });
        mounted.push(quote! {
            *sofi_sent.borrow_mut() = SentProperties {
                element: Some(sofi_element.clone()),
                values: Vec::new(),
            };
            set_properties(&sofi_sent, &sofi_properties);
        });
    }
    for event in &element.events {
        let prop =
            field_ident(&taken.fresh(&format!("on_{}", field_base(&event.name))));
        let note = format!(" Called on `{}`.", event.name);
        let key = &event.name;
        props.push(quote! {
            #[doc = #note]
            #prop: Option<EventHandler<web_sys::CustomEvent>>,
        });
        mounted.push(quote! { listen(&sofi_listeners, sofi_element, #key, #prop); });
    }
    let mut attributes = Vec::new();
    if !mounted.is_empty() {
        attributes.push((
            "onmounted".to_owned(),
            quote! {
                move |sofi_event: MountedEvent| {
                    if let Some(sofi_element) = sofi_event.data().downcast::<web_sys::Element>() {
                        #(#mounted)*
                    }
                }
            },
        ));
    }
    for (attribute, field) in element.attributes.iter().zip(fields) {
        let key = &attribute.name;
        attributes.push((quote! { #key }.to_string(), value(attribute, field, json)));
    }
    let children_prop = children.then(|| quote! { children: Element, });
    let children_render: Vec<String> = children
        .then(|| "{children}".to_owned())
        .into_iter()
        .collect();
    let body = json.bodies.add(super::markup::dioxus(
        &element.tag,
        &attributes,
        &children_render,
    ));
    quote! {
        #doc
        #[component]
        pub fn #name(#(#props)* #children_prop) -> Element {
            #(#setup)*
            rsx! { #body }
        }
    }
}

/// The `rsx!` attribute value for the prop `field`: `None` leaves the
/// attribute out.
fn value(attribute: &Attribute, field: &Ident, json: &mut Json) -> TokenStream {
    match &attribute.ty.kind {
        Kind::Boolean => quote! { #field.filter(|on| *on).map(|_| "") },
        Kind::String | Kind::Host(_) | Kind::Unknown(_) => quote! { #field },
        Kind::Number => quote! { #field.map(js_number) },
        Kind::Json(shape) => {
            let write = json.write(shape, &format_ident!("value"));
            quote! {
                #field.as_ref().map(|value| {
                    let mut text = String::new();
                    { let out = &mut text; #write }
                    text
                })
            }
        }
        Kind::Union(members) | Kind::Named { members, .. }
            if members.iter().any(|member| {
                matches!(member, Member::String | Member::Number | Member::Boolean)
            }) =>
        {
            quote! { #field.as_ref().map(ToString::to_string) }
        }
        Kind::Union(_) | Kind::Named { .. } => {
            quote! { #field.as_ref().map(|value| value.as_str().to_owned()) }
        }
    }
}

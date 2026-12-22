use std::collections::BTreeSet;

use proc_macro2::{Ident, TokenStream};
use quote::{format_ident, quote};
use syn::parse::Parse;

use crate::{
    backend::{
        BackendOutput, Children, ComponentModule, ComponentOutput, ComponentSupport, ElementCode,
        Generator, Interop, ModuleCode, RenderedComponents, Scripts, Setters, ValueBinding,
        WriterHelper, accepts_tag, changed_binding, encode_binding, value_binding,
        value_binding_helpers,
    },
    engine::{
        docs,
        ident::{self, Names},
        json,
        pretty::{self, Bodies},
        property_type,
    },
    ir::{Access, Attribute, AttributeFormat, Element, Property},
};

/// The crates the generated file needs, for its header.
const NOTE: &str = " Needs the `dioxus` (`web` and `mounted` features), `wasm-bindgen`, \
                    `js-sys` and `web-sys` (features `CustomEvent`, \
                    `Element`, `Event`, `EventTarget`) crates. Event details \
                    read themselves: `SomeDetail::from_event(&event)`.";

/// Field names the element structs take before their own: `rsx!` reads a
/// `key` prop as the list key.
const RESERVED_FIELDS: &[&str] = &["key"];

/// Components for the web renderer of dioxus.
///
/// # Examples
///
/// ```
/// # use sofi_codegen::engine::PreparedModule;
/// let output = PreparedModule::new("kit.json", &[]).emit(&sofi_codegen::Dioxus)?;
/// # Ok::<(), sofi_types::codegen::Error>(())
/// ```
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
        components(module)
    }
}

/// The `components` module holding the element components; their props
/// name the element types from the parent module.
fn components(module: &ModuleCode<'_>) -> BackendOutput {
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
    let ir = ComponentModule {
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

fn property_props(properties: &[(Ident, &Property)]) -> (Vec<TokenStream>, Vec<TokenStream>) {
    properties
        .iter()
        .map(|(prop, property)| {
            let (ty, _) = property_type(&property.ty);
            let note = format!(" Sets the JS property `{}`.", docs::code(&property.name));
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
    let doc = docs::description(element.description.as_deref());
    let mut names = code.field_names.clone();
    let slot_prop = names.fresh_field("slot");
    let (taken, properties) = names.allocate(
        element.properties.iter().filter(|property| property.access == Access::ReadWrite),
        |taken, property| (taken.fresh_field(&ident::snake(&property.name)), property),
    );
    let (taken, slots) = slots(element, taken);
    let (slot_props, slot_renders): (Vec<_>, Vec<_>) = slots.into_iter().unzip();
    let (taken, events) = taken.allocate(element.events.iter(), |taken, event| {
        (taken.fresh_field(&format!("on_{}", ident::snake(&event.name))), event)
    });
    let (mut taken, mounted_ref) = taken.allocate_optional(code.ref_name, mounted_ref);
    let listener_store = taken.fresh_field("sofi_listeners");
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
    let (property_props, values) = property_props(&properties);
    let event_props = events.iter().map(|(prop, event)| {
        let note = format!(" Called on `{}`.", docs::code(&event.name));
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
    if accepts_tag(tag, Ident::parse) {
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
    let prop = taken.fresh_field("on_ref");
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
    let prop = taken.fresh_field("bind_value");
    let host = taken.fresh_field("sofi_binding_host");
    let read_value = taken.fresh_field("sofi_read_value");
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
    taken.allocate(element.named_slots(), |taken, (slot, description)| {
        let prop = ident::slot_name(taken, slot);
        let markup = taken.fresh_field(&format!("{prop}_markup"));
        let prop = ident::field(&prop);
        let slot_doc = docs::description(description);
        // Every string in `rsx!` is a format string: braces are doubled.
        let literal = rsx_literal(slot);
        let note = format!(
            " Wraps the content in a `<span slot={:?} style=\"display:contents\">`.",
            docs::code(slot)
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

/// Escapes braces in a string literal embedded inside `rsx!`.
fn rsx_literal(text: &str) -> String {
    text.replace('{', "{{").replace('}', "}}")
}

/// `tag {` with one `key: value,` per line, the children, `}`: an `rsx!`
/// body.
fn rsx_body(tag: &str, attributes: &[(String, TokenStream)], children: &[String]) -> String {
    let attrs = core::fmt::from_fn(|f| write_attributes(f, attributes));
    format!("{tag} {{{attrs}{}\n}}", pretty::children(children))
}

fn write_attributes(
    f: &mut core::fmt::Formatter<'_>,
    attributes: &[(String, TokenStream)],
) -> core::fmt::Result {
    for (key, value) in attributes {
        write!(f, "\n    {key}: {},", pretty::indent(&pretty::expr(value)))?;
    }
    Ok(())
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
    let sent = taken.fresh_field("sofi_sent");
    let properties = taken.fresh_field("sofi_properties");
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
) -> (Vec<(String, TokenStream)>, BTreeSet<WriterHelper>) {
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
    let fields: Vec<((String, TokenStream), BTreeSet<WriterHelper>)> = code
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
fn attribute_value(attribute: &Attribute, field: &Ident) -> (TokenStream, BTreeSet<WriterHelper>) {
    match attribute.ty.kind.markup_format() {
        AttributeFormat::Flag => (quote! { #field.filter(|on| *on).map(|_| "") }, BTreeSet::new()),
        AttributeFormat::Text => (quote! { #field }, BTreeSet::new()),
        AttributeFormat::Number => {
            (quote! { #field.map(self::js_number) }, BTreeSet::from([WriterHelper::JsNumber]))
        }
        AttributeFormat::Json(shape) => {
            let BackendOutput { tokens: json, helpers, .. } =
                json::expression(shape, &format_ident!("value"));
            (quote! { #field.as_ref().map(|value| #json) }, helpers)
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
    use proc_macro2::TokenStream;
    use quote::quote;
    use rstest::rstest;

    use crate::dioxus::{rsx_body, rsx_literal};

    #[rstest]
    #[case::empty(vec![], vec![], "div {\n}")]
    #[case::attributes_and_children(
        vec![("a".into(), quote!(1)), ("b".into(), quote!(2))],
        vec!["x".into(), "y\nz".into()],
        "div {\n    a: 1,\n    b: 2,\n    x\n    y\n    z\n}"
    )]
    fn renders_rsx_body(
        #[case] attrs: Vec<(String, TokenStream)>,
        #[case] children: Vec<String>,
        #[case] expected: &str,
    ) {
        assert_eq!(rsx_body("div", &attrs, &children), expected);
    }

    #[test]
    fn braces_of_a_slot_name_are_doubled_in_the_rsx_literal() {
        assert_eq!(rsx_literal("{std::process::abort()}"), "{{std::process::abort()}}");
    }
}

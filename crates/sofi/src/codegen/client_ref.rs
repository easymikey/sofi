//! DOM handles for client components.

use proc_macro2::{Ident, TokenStream};
use quote::quote;

use super::{
    Element, Emit, Json, Names, Types, code_text, deprecation, docs, field_base, field_ident,
    pascal, property_type, some, typed,
};
use crate::{
    backend::ElementCode,
    model::{Named, Property},
};

/// Emits one DOM handle per client component and the invocation helper they share.
pub(super) fn handles(codes: &[ElementCode<'_>], json: &mut Json) -> TokenStream {
    let invoke = codes.iter().any(|code| code.ref_name.is_some() && !code.element.methods.is_empty()).then(|| quote! {
        fn __sofi_call_method(
            element: &web_sys::Element,
            name: &str,
            args: &[wasm_bindgen::JsValue],
        ) -> Result<wasm_bindgen::JsValue, wasm_bindgen::JsValue> {
            let value = js_sys::Reflect::get(element, &wasm_bindgen::JsValue::from_str(name))?;
            let function = wasm_bindgen::JsCast::dyn_ref::<js_sys::Function>(&value)
                .ok_or_else(|| js_sys::TypeError::new(&format!("{name} is not a function")))?;
            js_sys::Reflect::apply(function, element, &args.iter().collect())
        }
    });
    let refs =
        codes.iter().filter_map(|code| code.ref_name.map(|name| handle(name, code.element, json)));
    quote! { #invoke #(#refs)* }
}

/// Generates the handle for an element and its manifest members.
fn handle(name: &Ident, element: &Element, json: &mut Json) -> TokenStream {
    let tag = code_text(element.tag.as_str());
    let summary = format!("A handle to a mounted `<{tag}>` element.");
    let example = format!("`let handle = {name}::from(element);`");
    let (names, methods) = Names::taking(["as_ref", "from", "clone", "clone_from"])
        .thread(&element.methods, |names, method| {
            method_item(method, &field_ident(&names.fresh(&field_base(&method.name))))
        });
    let (_, getters) = names.thread(&element.properties, |names, prop| {
        let getter = field_ident(&names.fresh(&field_base(&prop.name)));
        property_item(name, &getter, prop, json)
    });
    let members = (!methods.is_empty() || !getters.is_empty()).then(|| {
        quote! {
            impl #name {
                #(#methods)*
                #(#getters)*
            }
        }
    });
    quote! {
        #[doc = #summary]
        ///
        /// # Examples
        ///
        #[doc = #example]
        #[derive(Debug, Clone, PartialEq, Eq)]
        pub struct #name(web_sys::Element);

        impl ::std::convert::From<web_sys::Element> for #name {
            fn from(element: web_sys::Element) -> Self {
                Self(element)
            }
        }

        impl ::std::convert::AsRef<web_sys::Element> for #name {
            fn as_ref(&self) -> &web_sys::Element {
                &self.0
            }
        }

        #members
    }
}

fn method_item(method: &Named, ident: &Ident) -> TokenStream {
    let key = &method.name;
    let summary = format!("Calls `{}` on the mounted element.", code_text(key));
    let description = docs(Some(&method.description));
    let deprecated = deprecation(method.deprecated.as_ref());
    let example = format!("`let result = handle.{ident}(&args)?;`");
    quote! {
        #[doc = #summary]
        #description
        ///
        /// # Errors
        ///
        /// Returns the JavaScript exception from lookup or invocation, or a
        /// type error when the member is not callable.
        ///
        /// # Examples
        ///
        #[doc = #example]
        #deprecated
        pub fn #ident(&self, args: &[wasm_bindgen::JsValue]) -> Result<wasm_bindgen::JsValue, wasm_bindgen::JsValue> {
            __sofi_call_method(&self.0, #key, args)
        }
    }
}

fn property_item(handle: &Ident, getter: &Ident, prop: &Property, json: &mut Json) -> TokenStream {
    let key = &prop.name;
    let summary = format!("Reads the `{}` property of the mounted element.", code_text(key));
    let example = format!("`let value = handle.{getter}()?;`");
    let value = quote! { js_sys::Reflect::get(&self.0, &wasm_bindgen::JsValue::from_str(#key))? };
    let (ty, body) = if let Some(shape) = prop.kind.clone().into_shape(None) {
        let base = format!("{handle}{}", pascal(key));
        let (ty, read) = typed(&mut Types { json, emit: Emit::PlainType }, &shape, &base);
        let read = some(&read);
        let mismatch = format!("{key} does not match its manifest type");
        let body = quote! {
            fn decode(value: &wasm_bindgen::JsValue) -> Option<#ty> { #read }
            decode(&#value).ok_or_else(|| js_sys::TypeError::new(#mismatch).into())
        };
        (ty, body)
    } else {
        let (ty, _) = property_type(&prop.kind);
        (ty, quote! { wasm_bindgen::JsCast::dyn_into(#value) })
    };
    quote! {
        #[doc = #summary]
        ///
        /// # Errors
        ///
        /// Returns the JavaScript exception when the getter throws, or an
        /// error when the value does not match the declared type.
        ///
        /// # Examples
        ///
        #[doc = #example]
        pub fn #getter(&self) -> Result<#ty, wasm_bindgen::JsValue> {
            #body
        }
    }
}

#[cfg(test)]
#[cfg(feature = "leptos")]
mod tests {
    use crate::{
        codegen::{Origin, file},
        leptos::Leptos,
        model::elements,
    };

    #[test]
    fn colliding_handles_and_members_keep_distinct_names() {
        let manifest = serde_json::from_value(serde_json::json!({
            "modules": [{"path": "widget.js", "declarations": [
                {"customElement": true, "name": "Widget", "tagName": "x-widget", "members": [
                    {"kind": "method", "name": "asRef"}, {"kind": "method", "name": "type"},
                    {"kind": "field", "name": "as-ref", "readonly": true, "type": {"text": "boolean"}}
                ]},
                {"customElement": true, "name": "WidgetRef", "tagName": "x-widget-ref"}
            ]}]
        })).unwrap();
        let (elements, _) = elements(&manifest, None);
        let origin = Origin { source: "widget.json", imports: Some(""), strip_prefix: None };
        let (printed, _, _) = file(&elements, &[], &Leptos, origin).unwrap();
        let text = printed.code();
        assert!(text.contains("pub struct XWidgetRef2(web_sys::Element)"));
        assert!(text.contains("pub fn as_ref_2("));
        assert!(text.contains("pub fn r#type("));
        assert!(text.contains("pub fn as_ref_3(&self) -> Result<bool, wasm_bindgen::JsValue>"));
    }
}

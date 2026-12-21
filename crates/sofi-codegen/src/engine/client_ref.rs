//! DOM handles for client components.

use proc_macro2::{Ident, TokenStream};
use quote::quote;

use crate::engine::{
    Element, JsonWriter, Names, ShapeContext, TypeEmitter, code_text, deprecation, docs,
    field_base, host_property_type, optional_reader, pascal, type_and_reader,
};
use crate::{
    backend::ElementCode,
    ir::{JsPropertyType, Named, Nullish, Property, ValueKind},
};

/// Emits one DOM handle per client component and the invocation helper they share.
pub(in crate::engine) fn handles(
    codes: &[ElementCode<'_>],
    emitter: &mut TypeEmitter,
) -> TokenStream {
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
    let refs = codes
        .iter()
        .filter_map(|code| code.ref_name.map(|name| handle(name, code.element, emitter)));
    quote! { #invoke #(#refs)* }
}

/// Generates the handle for an element and its manifest members.
fn handle(name: &Ident, element: &Element, emitter: &mut TypeEmitter) -> TokenStream {
    let tag = code_text(element.tag.as_str());
    let summary = format!("A handle to a mounted `<{tag}>` element.");
    let example = format!("`let handle = {name}::from(element);`");
    let (names, methods) = Names::taking(["as_ref", "from", "clone", "clone_from"]).thread(
        &element.methods,
        |names, method| {
            let ident = names.next(&field_base(&method.name));
            method_item(method, &ident)
        },
    );
    let (_, getters) = names.thread(element.js_fields(), |names, prop| {
        let getter = names.next(&field_base(&prop.name));
        property_item(name, &getter, prop, emitter)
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

struct ValueDecoder {
    ty: TokenStream,
    decoder: TokenStream,
    body: TokenStream,
}

fn value_decoder(
    base: &str,
    kind: &ValueKind,
    emitter: &mut TypeEmitter,
    mismatch: &str,
) -> ValueDecoder {
    if let Some(shape) = kind.clone().into_shape(None) {
        let (ty, read) = type_and_reader(
            &mut ShapeContext { emitter, writer: JsonWriter::Omitted },
            &shape,
            base,
        );
        let read = optional_reader(&read);
        let decoder = quote! { fn decode(value: &wasm_bindgen::JsValue) -> Option<#ty> { #read } };
        let body =
            quote! { decode(&value).ok_or_else(|| js_sys::TypeError::new(#mismatch).into()) };
        return ValueDecoder { ty, decoder, body };
    }
    let (ty, _) = crate::engine::property_type(kind);
    ValueDecoder {
        ty,
        decoder: TokenStream::new(),
        body: quote! { wasm_bindgen::JsCast::dyn_into(value) },
    }
}

fn nullish_check(nullish: Nullish, mismatch: &str) -> Option<(TokenStream, TokenStream)> {
    let reject = |test: TokenStream| {
        quote! { if #test { return Err(js_sys::TypeError::new(#mismatch).into()); } }
    };
    match nullish {
        Nullish::Neither => None,
        Nullish::Null => {
            Some((quote! { value.is_null() }, reject(quote! { value.is_undefined() })))
        }
        Nullish::Undefined => {
            Some((quote! { value.is_undefined() }, reject(quote! { value.is_null() })))
        }
        Nullish::Both => {
            Some((quote! { value.is_null() || value.is_undefined() }, TokenStream::new()))
        }
    }
}

fn apply_presence(
    nullish: Nullish,
    required_value: bool,
    base: ValueDecoder,
    mismatch: &str,
) -> ValueDecoder {
    let ValueDecoder { ty, decoder, body } = base;
    if let Some((absent, reject)) = nullish_check(nullish, mismatch) {
        return ValueDecoder {
            ty: quote! { Option<#ty> },
            decoder,
            body: quote! {
                if #absent { return Ok(None); }
                #reject
                { #body }.map(Some)
            },
        };
    }
    if required_value {
        let reject = quote! {
            if value.is_null() || value.is_undefined() {
                return Err(js_sys::TypeError::new(#mismatch).into());
            }
        };
        return ValueDecoder { ty, decoder, body: quote! { #reject #body } };
    }
    ValueDecoder { ty, decoder, body }
}

fn property_item(
    handle: &Ident,
    getter: &Ident,
    prop: &Property,
    emitter: &mut TypeEmitter,
) -> TokenStream {
    let key = &prop.name;
    let summary = format!("Reads the `{}` property of the mounted element.", code_text(key));
    let example = format!("`let value = handle.{getter}()?;`");
    let mismatch = format!("{key} does not match its manifest type");
    let js_cast = |ty: TokenStream| ValueDecoder {
        ty,
        decoder: TokenStream::new(),
        body: quote! { wasm_bindgen::JsCast::dyn_into(value) },
    };
    let base = format!("{handle}{}", pascal(key));
    let ValueDecoder { ty, decoder, body } = match &prop.ty {
        JsPropertyType::Modelled(vt) => apply_presence(
            vt.nullish,
            false,
            value_decoder(&base, &vt.kind, emitter, &mismatch),
            &mismatch,
        ),
        JsPropertyType::JsOnly { host, nullish, required_value } => apply_presence(
            *nullish,
            *required_value,
            js_cast(host_property_type(host).0),
            &mismatch,
        ),
        JsPropertyType::Unmodelled { nullish, required_value, .. } => apply_presence(
            *nullish,
            *required_value,
            js_cast(quote! { wasm_bindgen::JsValue }),
            &mismatch,
        ),
        JsPropertyType::Untyped => js_cast(quote! { wasm_bindgen::JsValue }),
        JsPropertyType::OnlyNullish { allowed, fallback } => {
            let ty = fallback
                .as_ref()
                .map(|fb| value_decoder(&base, &fb.kind, emitter, &mismatch).ty)
                .unwrap_or_else(|| quote! { wasm_bindgen::JsValue });
            let reject = quote! { Err(js_sys::TypeError::new(#mismatch).into()) };
            let body = match nullish_check(*allowed, &mismatch) {
                Some((absent, _)) => quote! { if #absent { return Ok(None); } #reject },
                None => reject,
            };
            ValueDecoder { ty: quote! { Option<#ty> }, decoder: TokenStream::new(), body }
        }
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
            #decoder
            let value = js_sys::Reflect::get(&self.0, &wasm_bindgen::JsValue::from_str(#key))?;
            #body
        }
    }
}

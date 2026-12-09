//! DOM handles for client components.

use proc_macro2::{Ident, TokenStream};
use quote::quote;

use super::{
    Element, Json, JsonWriter, Names, Types, code_text, deprecation, docs, field_base,
    host_property_type, pascal, some, typed,
};
use crate::{
    backend::ElementCode,
    model::{JsPropertyType, Named, Nullish, Property, ValueKind},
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
    let (names, methods) = Names::taking(["as_ref", "from", "clone", "clone_from"]).thread(
        &element.methods,
        |names, method| {
            let ident = names.next(&field_base(&method.name));
            method_item(method, &ident)
        },
    );
    let (_, getters) = names.thread(element.js_fields(), |names, prop| {
        let getter = names.next(&field_base(&prop.name));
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

struct ValueDecoder {
    ty: TokenStream,
    decoder: TokenStream,
    body: TokenStream,
}

fn value_decoder(base: &str, kind: &ValueKind, json: &mut Json, mismatch: &str) -> ValueDecoder {
    if let Some(shape) = kind.clone().into_shape(None) {
        let (ty, read) = typed(&mut Types { json, writer: JsonWriter::Omitted }, &shape, base);
        let read = some(&read);
        let decoder = quote! { fn decode(value: &wasm_bindgen::JsValue) -> Option<#ty> { #read } };
        let body =
            quote! { decode(&value).ok_or_else(|| js_sys::TypeError::new(#mismatch).into()) };
        return ValueDecoder { ty, decoder, body };
    }
    let (ty, _) = super::property_type(kind);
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

fn property_item(handle: &Ident, getter: &Ident, prop: &Property, json: &mut Json) -> TokenStream {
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
            value_decoder(&base, &vt.kind, json, &mismatch),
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
                .map(|fb| value_decoder(&base, &fb.kind, json, &mismatch).ty)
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

#[cfg(test)]
#[cfg(feature = "leptos")]
mod tests {
    use crate::{
        codegen::{ModuleOptions, generate_module},
        leptos::Leptos,
        manifest::declarations::{self, Declarations, Resolution},
        model::elements,
    };

    fn getter_body<'a>(code: &'a str, name: &str) -> &'a str {
        let (_, getter) = code.split_once(&format!("pub fn {name}(")).unwrap();
        getter.split_once("\n    }").unwrap().0
    }

    fn assert_only_nullish_getter(code: &str, name: &str, allowed: &str, ty: &str) {
        let body = getter_body(code, name);
        assert!(body.contains(&format!("Result<Option<{ty}>, wasm_bindgen::JsValue>")));
        assert!(body.contains(&format!("if {allowed} {{\n            return Ok(None);")));
        assert!(body.contains("\n        Err(js_sys::TypeError::new("));
        assert!(!body.contains("fn decode("));
    }

    fn decodes_mixed(body: &str) -> bool {
        body.contains("Result<Option<wasm_bindgen::JsValue>, wasm_bindgen::JsValue>")
            && body.contains("if value.is_null() {\n            return Ok(None);")
            && body.contains("dyn_into(value)")
    }

    #[test]
    fn required_host_getters_reject_nullish_values() {
        let manifest = serde_json::from_value(serde_json::json!({
            "modules": [{"path": "widget.js", "declarations": [
                {"customElement": true, "name": "Widget", "tagName": "x-widget", "members": [
                    {"kind": "field", "name": "host", "type": {"text": "HTMLElement"}},
                    {"kind": "field", "name": "raw", "type": {"text": "unknown"}},
                    {"kind": "field", "name": "anything", "type": {"text": "any"}},
                    {"kind": "field", "name": "mixed", "type": {"text": "HTMLElement | unknown"}},
                    {"kind": "field", "name": "unresolved", "type": {"text": "HTMLElement | Missing"}},
                    {"kind": "field", "name": "choice", "type": {"text": "HTMLElement | string"}},
                    {"kind": "field", "name": "closed", "type": {"text": "Choice<Local>"}},
                    {"kind": "field", "name": "open", "type": {"text": "Choice<any>"}},
                    {"kind": "field", "name": "nested", "type": {"text": "Choice<Choice<boolean>>"}}
                ]}
            ]}]
        }))
        .unwrap();
        let caller = declarations::parse(
            "import { Choice } from './identity.js'; type Local = string;",
            resolve_identity,
        );
        let definition = declarations::parse(
            "type Local = unknown; export type Choice<T> = HTMLElement | T;",
            |_| Resolution::Nowhere(None),
        );
        let files = [("widget.d.ts".into(), caller), ("identity.d.ts".into(), definition)];
        let package = Declarations::new("".into(), files.into(), None, None);
        let (elements, _) = elements(&manifest, Some(&package));
        let module_options = ModuleOptions {
            source: "widget.json",
            imports: Some(""),
            import_map: None,
            strip_prefix: None,
            meta: false,
            serde: false,
            tokens_css: &[],
        };
        let (module_source, _, _) =
            generate_module(&elements, &[], &Leptos, module_options).unwrap();
        let code = module_source.code();
        let guard = "if value.is_null() || value.is_undefined()";
        assert!(
            ["host", "choice", "closed", "nested"]
                .iter()
                .all(|name| getter_body(&code, name).contains(guard))
        );
        assert!(
            ["raw", "anything", "mixed", "unresolved", "open"]
                .iter()
                .all(|name| !getter_body(&code, name).contains(guard))
        );
    }

    #[test]
    fn nullable_getters_check_presence_before_decoding() {
        let manifest = serde_json::from_value(serde_json::json!({
            "modules": [{"path": "widget.js", "declarations": [
                {"customElement": true, "name": "Widget", "tagName": "x-widget", "members": [
                    {"kind": "field", "name": "label", "type": {"text": "Missing | null"},
                     "expandedType": {"text": "string"}},
                    {"kind": "field", "name": "node", "type": {"text": "Maybe<Element>"}},
                    {"kind": "field", "name": "raw", "type": {"text": "PartialAlias"}},
                    {"kind": "field", "name": "count", "type": {"text": "number | Empty"}},
                    {"kind": "field", "name": "both", "type": {"text": "PartialAlias"},
                     "parsedType": {"text": "number | undefined"}}
                ]}
            ]}]
        }))
        .unwrap();
        let aliases = declarations::parse(
            "type Maybe<T> = T | undefined; type PartialAlias = Missing | null; type Empty = null;",
            |_| Resolution::Nowhere(None),
        );
        let package =
            Declarations::new("".into(), [("widget.d.ts".into(), aliases)].into(), None, None);
        let (elements, _) = elements(&manifest, Some(&package));
        let module_options = ModuleOptions {
            source: "widget.json",
            imports: Some(""),
            import_map: None,
            strip_prefix: None,
            meta: false,
            serde: false,
            tokens_css: &[],
        };
        let (module_source, _, _) =
            generate_module(&elements, &[], &Leptos, module_options).unwrap();
        let code = module_source.code();
        assert!(
            code.contains("pub fn label(&self) -> Result<Option<String>, wasm_bindgen::JsValue>")
        );
        assert!(code.contains(
            "pub fn node(&self) -> Result<Option<web_sys::Element>, wasm_bindgen::JsValue>"
        ));
        assert!(code.contains("pub fn both(&self) -> Result<Option<f64>, wasm_bindgen::JsValue>"));
        assert!(code.contains("pub fn count(&self) -> Result<Option<f64>, wasm_bindgen::JsValue>"));
        let body = |name: &str| getter_body(&code, name);
        let null = "if value.is_null() {\n            return Ok(None);";
        let undefined = "if value.is_undefined() {\n            return Ok(None);";
        let reject_null = "if value.is_null() {\n            return Err(";
        let reject_undefined = "if value.is_undefined() {\n            return Err(";
        assert!(
            ["label", "raw", "count"]
                .map(body)
                .iter()
                .all(|text| text.contains(null) && text.contains(reject_undefined))
        );
        assert!(body("node").contains(undefined) && body("node").contains(reject_null));
        assert!(body("both").contains("if value.is_null() || value.is_undefined() {"));
    }

    fn resolve_identity(specifier: &str) -> Resolution {
        [("./identity.js", "identity.d.ts")]
            .into_iter()
            .find(|(name, _)| *name == specifier)
            .map(|(_, file)| Resolution::Found(file.into()))
            .unwrap_or(Resolution::Nowhere(None))
    }

    #[test]
    fn exclusively_nullish_getters_reject_every_other_value() {
        let manifest = serde_json::from_value(serde_json::json!({
            "modules": [{"path": "widget.js", "declarations": [
                {"customElement": true, "name": "Widget", "tagName": "x-widget", "members": [
                    {"kind": "field", "name": "nothing", "type": {"text": "null"},
                     "expandedType": {"text": "string | undefined"}},
                    {"kind": "field", "name": "missing", "type": {"text": "undefined"}},
                    {"kind": "field", "name": "either", "type": {"text": "Empty"}},
                    {"kind": "field", "name": "resolved", "type": {"text": "MissingAlias"},
                     "expandedType": {"text": "null | undefined"}},
                    {"kind": "field", "name": "expanded", "type": {"text": ""},
                     "expandedType": {"text": "null"}},
                    {"kind": "field", "name": "indirect", "type": {"text": "Chain<Missing>"},
                     "expandedType": {"text": "null"}},
                    {"kind": "field", "name": "mixed", "type": {"text": "Empty | Unresolved"}},
                    {"kind": "field", "name": "direct", "type": {"text": "string | Missing"},
                     "expandedType": {"text": "null"}},
                    {"kind": "field", "name": "aliased", "type": {"text": "Chain<Partial>"},
                     "parsedType": {"text": "null"}},
                    {"kind": "field", "name": "imported", "type": {"text": "Identity<Partial>"},
                     "expandedType": {"text": "null"}},
                    {"kind": "field", "name": "recursive", "type": {"text": "Loop"},
                     "expandedType": {"text": "null"}},
                    {"kind": "field", "name": "buffer", "type": {"text": "Uint8Array | Missing"},
                     "expandedType": {"text": "null"}},
                    {"kind": "field", "name": "external", "type": {"text": "External"},
                     "expandedType": {"text": "null"}},
                    {"kind": "field", "name": "cyclic", "type": {"text": "Cycle"},
                     "expandedType": {"text": "null"}},
                    {"kind": "field", "name": "record", "type": {"text": "Record<string, Missing> | Missing"},
                     "expandedType": {"text": "null"}},
                    {"kind": "field", "name": "blank", "type": {"text": ""},
                     "expandedType": {"text": "Unresolved | null"}}
                ]}
            ]}]
        }))
        .unwrap();
        let aliases = declarations::parse(
            "type Empty = null | undefined; type Partial = string | Missing;
             type Inner<T> = T; type Chain<T> = Inner<T>; type Cycle = Cycle;
             import { Identity, Loop } from './identity.js'; type External = import('./missing.js').State;",
            resolve_identity,
        );
        let identity = declarations::parse(
            "type Identity<T> = T; type Partial = null; type Loop = import('./identity.js').Loop;",
            |_| Resolution::Found("identity.d.ts".into()),
        );
        let files = [("widget.d.ts".into(), aliases), ("identity.d.ts".into(), identity)];
        let package = Declarations::new("".into(), files.into(), None, None);
        let (elements, _) = elements(&manifest, Some(&package));
        let module_options = ModuleOptions {
            source: "widget.json",
            imports: Some(""),
            import_map: None,
            strip_prefix: None,
            meta: false,
            serde: false,
            tokens_css: &[],
        };
        let (module_source, _, _) =
            generate_module(&elements, &[], &Leptos, module_options).unwrap();
        let code = module_source.code();
        assert_only_nullish_getter(&code, "nothing", "value.is_null()", "String");
        assert_only_nullish_getter(
            &code,
            "missing",
            "value.is_undefined()",
            "wasm_bindgen::JsValue",
        );
        let either = "value.is_null() || value.is_undefined()";
        assert_only_nullish_getter(&code, "either", either, "wasm_bindgen::JsValue");
        assert_only_nullish_getter(&code, "resolved", either, "wasm_bindgen::JsValue");
        assert_only_nullish_getter(&code, "expanded", "value.is_null()", "wasm_bindgen::JsValue");
        assert_only_nullish_getter(&code, "indirect", "value.is_null()", "wasm_bindgen::JsValue");
        assert_only_nullish_getter(&code, "external", "value.is_null()", "wasm_bindgen::JsValue");
        assert!(code.contains("nothing: Option<leptos::prelude::Signal<String>>"));
        assert!(
            ["direct", "aliased", "imported", "buffer", "recursive", "cyclic", "record"]
                .iter()
                .map(|name| getter_body(&code, name))
                .all(decodes_mixed)
        );
        assert!(
            ["mixed", "blank"]
                .iter()
                .all(|name| getter_body(&code, name).contains("dyn_into(value)"))
        );
    }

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
        let module_options = ModuleOptions {
            source: "widget.json",
            imports: Some(""),
            import_map: None,
            strip_prefix: None,
            meta: false,
            serde: false,
            tokens_css: &[],
        };
        let (module_source, _, _) =
            generate_module(&elements, &[], &Leptos, module_options).unwrap();
        let text = module_source.code();
        assert!(text.contains("pub struct XWidgetRef2(web_sys::Element)"));
        assert!(text.contains("pub fn as_ref_2("));
        assert!(text.contains("pub fn r#type("));
        assert!(text.contains("pub fn as_ref_3(&self) -> Result<bool, wasm_bindgen::JsValue>"));
    }
}

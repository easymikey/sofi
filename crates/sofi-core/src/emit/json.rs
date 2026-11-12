// style: legacy
//! JSON read and write code for typed properties.

use super::{
    BackendOutput,
    Bodies,
    Field,
    Helper,
    Ident,
    JsonShape,
    Names,
    Presence,
    TokenStream,
    TypeNames,
    UnionMember,
    field_base,
    field_ident,
    format_ident,
    other_variant,
    pascal,
    quote,
    union_enum,
    variants,
};

/// The number formatter attributes and JSON share: shortest round-trip
/// digits, exponent form outside `1e-6..1e21` with a signed exponent, `-0` as
/// `0`, `NaN` and `Infinity` like JS `String(n)`.
pub(super) fn js_number() -> TokenStream {
    quote! {
        fn js_number(value: f64) -> String {
            let magnitude = value.abs();
            if value.is_nan() {
                "NaN".to_owned()
            } else if value.is_infinite() {
                if value > 0.0 { "Infinity" } else { "-Infinity" }.to_owned()
            } else if magnitude <= 0.0 {
                "0".to_owned()
            } else if !(1e-6..1e21).contains(&magnitude) {
                let text = format!("{value:e}");
                if text.contains("e-") { text } else { text.replacen('e', "e+", 1) }
            } else {
                value.to_string()
            }
        }
    }
}

/// The JSON string writer JSON-valued attributes share.
pub(super) fn write_json_str() -> TokenStream {
    quote! {
        fn write_json_str(out: &mut String, value: &str) {
            out.push('"');
            for c in value.chars() {
                match c {
                    '"' => out.push_str("\\\""),
                    '\\' => out.push_str("\\\\"),
                    '\n' => out.push_str("\\n"),
                    '\r' => out.push_str("\\r"),
                    '\t' => out.push_str("\\t"),
                    c if c < ' ' => {
            out.push_str("\\u00");
            let code = u32::from(c);
            for digit in [code >> 4, code & 15] {
                out.push(char::from_digit(digit, 16).unwrap_or('0'));
            }
        }
                    c => out.push(c),
                }
            }
            out.push('"');
        }
    }
}

/// Statements appending the reference `value` of `shape` as JSON to `out`, as
/// a fresh [`Json`] writes them, and whether they call `write_json_str`.
pub(crate) fn json_written(shape: &JsonShape, value: &Ident) -> (TokenStream, bool) {
    let json = &mut Json::new();
    (json.write(shape, value), json.writes_str)
}

/// A type the TS source declares under a name.
#[derive(Clone, PartialEq)]
pub(super) enum Alias {
    Members(Vec<UnionMember>),
    Object(Vec<Field>),
}

/// Type names in the file and the types JSON-valued attributes need, each
/// emitted once.
pub(super) struct Json {
    pub(super) items: Vec<TokenStream>,
    pub(super) taken: TypeNames,
    /// Declared types by declared name and definition, with their Rust names.
    pub(super) aliases: Vec<(String, Alias, Ident)>,
    /// Named enums already emitted.
    pub(super) emitted: std::collections::HashSet<String>,
    /// Named unions that already have a `write_json`.
    pub(super) written: std::collections::HashSet<String>,
    pub(super) writes_str: bool,
    /// Types without `write_json`, for event details.
    pub(super) plain: bool,
    /// Client backends: types get `from_js` and event details `from_event`.
    pub(super) client: bool,
    /// `view!` and `rsx!` bodies, spliced in after printing.
    pub(super) bodies: Bodies,
}

impl Json {
    pub(super) fn new() -> Self {
        let mut taken = Names::default();
        for reserved in [
            "String",
            "Option",
            "Some",
            "None",
            "Vec",
            "Default",
            "Box",
            "Result",
            "Ok",
            "Err",
            "Copy",
            "Clone",
            "Debug",
            "PartialEq",
            "Eq",
        ] {
            taken.fresh(reserved);
        }
        Self {
            items: Vec::new(),
            taken: TypeNames(taken),
            aliases: Vec::new(),
            emitted: std::collections::HashSet::new(),
            written: std::collections::HashSet::new(),
            writes_str: false,
            plain: false,
            client: false,
            bodies: Bodies::default(),
        }
    }

    /// Takes in what a port emitted: its helpers become flags, its items join
    /// the file and its bodies are spliced in after printing. Returns its
    /// tokens.
    pub(super) fn absorb(&mut self, emitted: BackendOutput) -> TokenStream {
        self.writes_str = self.writes_str
            || emitted.helpers.iter().any(|helper| match helper {
                Helper::WriteJsonStr => true,
            });
        self.items = std::mem::take(&mut self.items)
            .into_iter()
            .chain(emitted.items)
            .collect();
        self.bodies = std::mem::take(&mut self.bodies).merge(emitted.bodies);
        emitted.tokens
    }

    /// The Rust name for the declared type `name` with `definition`, and
    /// whether it is new: identical definitions share one name, different
    /// ones under the same name get `2`, `3`.
    pub(super) fn alias(&mut self, name: &str, definition: &Alias) -> (Ident, bool) {
        if let Some((_, _, id)) = self
            .aliases
            .iter()
            .find(|(known, def, _)| known == name && def == definition)
        {
            return (id.clone(), false);
        }
        let id = self.taken.fresh(&pascal(name));
        self.aliases
            .push((name.to_owned(), definition.clone(), id.clone()));
        (id, true)
    }

    /// The Rust type for `shape`; types it needs are named after `base`.
    pub(super) fn ty(&mut self, shape: &JsonShape, base: &str) -> TokenStream {
        self.typed(shape, base).0
    }

    /// The Rust type for `shape`, as [`Json::ty`], and an expression reading
    /// it from the `&JsValue` `value`, valid in a body returning `Option`
    /// (`?` gives up on another shape).
    #[expect(clippy::too_many_lines, reason = "one arm per shape")]
    pub(super) fn typed(
        &mut self,
        shape: &JsonShape,
        base: &str,
    ) -> (TokenStream, TokenStream) {
        match shape {
            JsonShape::String => (quote! { String }, quote! { value.as_string()? }),
            JsonShape::Number => (quote! { f64 }, quote! { value.as_f64()? }),
            JsonShape::Boolean => (quote! { bool }, quote! { value.as_bool()? }),
            JsonShape::Array(inner) => {
                let (inner, read) = self.typed(inner, base);
                (quote! { Vec<#inner> }, read_array(&quote! { value }, &read))
            }
            JsonShape::Tuple(items) => {
                let (items, reads): (Vec<TokenStream>, Vec<TokenStream>) = items
                    .iter()
                    .enumerate()
                    .map(|(index, (item, presence))| {
                        let (ty, read) =
                            self.typed(item, &format!("{base}{}", index + 1));
                        let at = proc_macro2::Literal::u32_unsuffixed(
                            u32::try_from(index).unwrap_or(u32::MAX),
                        );
                        let source = quote! { array.get(#at) };
                        match presence {
                            Presence::Required => (ty, read_at(&source, &read, false)),
                            Presence::Optional => {
                                (quote! { Option<#ty> }, read_at(&source, &read, true))
                            }
                        }
                    })
                    .unzip();
                let read = quote! {
                    {
                        let array = wasm_bindgen::JsCast::dyn_ref::<js_sys::Array>(value)?;
                        (#(#reads,)*)
                    }
                };
                (quote! { (#(#items,)*) }, read)
            }
            JsonShape::Rest { first, rest } => {
                let id = self.taken.fresh(base);
                let (first_ty, first_read) = self.typed(first, &format!("{base}First"));
                let (rest_ty, rest_read) = self.typed(rest, &format!("{base}Rest"));
                if self.client {
                    let first_read_at =
                        read_at(&quote! { array.get(0) }, &first_read, false);
                    let rest_read =
                        read_array(&quote! { array.iter().skip(1) }, &rest_read);
                    self.items.push(from_js(
                        &id,
                        &quote! {
                            let array = wasm_bindgen::JsCast::dyn_ref::<js_sys::Array>(value)?;
                            Some(Self {
                                first: #first_read_at,
                                rest: #rest_read,
                            })
                        },
                    ));
                }
                self.items.push(quote! {
                    #[derive(Debug, Clone, Default, PartialEq)]
                    pub struct #id {
                        pub first: #first_ty,
                        pub rest: Vec<#rest_ty>,
                    }
                });
                if !self.plain {
                    let write_first = self.write(first, &format_ident!("value"));
                    let write_rest = self.write(rest, &format_ident!("value"));
                    self.items.push(quote! {
                        impl #id {
                            fn write_json(&self, out: &mut String) {
                                out.push('[');
                                {
                                    let value = &self.first;
                                    #write_first
                                }
                                for value in &self.rest {
                                    out.push(',');
                                    #write_rest
                                }
                                out.push(']');
                            }
                        }
                    });
                }
                (quote! { #id }, read_own(&id))
            }
            JsonShape::Union {
                name: Some(name),
                members,
            } => {
                let (id, _) = self.alias(name, &Alias::Members(members.clone()));
                if self.emitted.insert(id.to_string()) {
                    self.items.push(union_enum(&id, None, members));
                }
                if !self.plain && self.written.insert(id.to_string()) {
                    let write = self.union_json(&id, members);
                    self.items.push(write);
                }
                if self.client && self.written.insert(format!("{id} from_js")) {
                    self.items.push(union_from_js(&id, members));
                }
                (quote! { #id }, read_own(&id))
            }
            JsonShape::Union {
                name: None,
                members,
            } => {
                let id = self.taken.fresh(base);
                self.items.push(union_enum(&id, None, members));
                if !self.plain {
                    let write = self.union_json(&id, members);
                    self.items.push(write);
                }
                if self.client {
                    self.items.push(union_from_js(&id, members));
                }
                (quote! { #id }, read_own(&id))
            }
            JsonShape::Object {
                name,
                fields,
                dropped,
            } => {
                let id = match name {
                    Some(name) => {
                        let (id, new) =
                            self.alias(name, &Alias::Object(fields.clone()));
                        if !new {
                            return (quote! { #id }, read_own(&id));
                        }
                        id
                    }
                    None => self.taken.fresh(base),
                };
                let item = self.object(&id, fields, dropped);
                self.items.push(item);
                (quote! { #id }, read_own(&id))
            }
            JsonShape::Map(inner) => {
                let (inner, read) = self.typed(inner, &format!("{base}Value"));
                let read = quote! {
                    js_sys::Object::entries(wasm_bindgen::JsCast::dyn_ref::<js_sys::Object>(value)?)
                        .iter()
                        .map(|entry| {
                            let entry: js_sys::Array = wasm_bindgen::JsCast::unchecked_into(entry);
                            let value = &entry.get(1);
                            Some((entry.get(0).as_string()?, #read))
                        })
                        .collect::<Option<std::collections::BTreeMap<_, _>>>()?
                };
                (quote! { std::collections::BTreeMap<String, #inner> }, read)
            }
            JsonShape::OneOrMany(inner) => {
                let id = self.taken.fresh(base);
                let (item, read) = self.typed(inner, &format!("{base}Item"));
                if self.client {
                    let many = read_array(&quote! { array.iter() }, &read);
                    self.items.push(from_js(
                        &id,
                        &quote! {
                            if let Some(array) = wasm_bindgen::JsCast::dyn_ref::<js_sys::Array>(value) {
                                return Some(Self::Many(#many));
                            }
                            Some(Self::One(#read))
                        },
                    ));
                }
                if self.plain {
                    self.items.push(quote! {
                        #[derive(Debug, Clone, PartialEq)]
                        pub enum #id {
                            One(#item),
                            Many(Vec<#item>),
                        }
                    });
                    return (quote! { #id }, read_own(&id));
                }
                let one = self.write(inner, &format_ident!("value"));
                let many = self
                    .write(&JsonShape::Array(inner.clone()), &format_ident!("value"));
                self.items.push(quote! {
                    #[derive(Debug, Clone, PartialEq)]
                    pub enum #id {
                        One(#item),
                        Many(Vec<#item>),
                    }

                    impl Default for #id {
                        fn default() -> Self {
                            Self::One(<#item>::default())
                        }
                    }

                    impl #id {
                        fn write_json(&self, out: &mut String) {
                            match self {
                                Self::One(value) => { #one }
                                Self::Many(value) => { #many }
                            }
                        }
                    }
                });
                (quote! { #id }, read_own(&id))
            }
        }
    }

    pub(super) fn object(
        &mut self,
        id: &Ident,
        fields: &[Field],
        dropped: &[String],
    ) -> TokenStream {
        let doc = (!dropped.is_empty()).then(|| {
            let names = dropped
                .iter()
                .map(|name| format!("`{name}`"))
                .collect::<Vec<_>>()
                .join(", ");
            let doc = format!(
                " Leaves out the function members {names}: they only exist in JS."
            );
            quote! { #[doc = #doc] }
        });
        let mut defs = Vec::new();
        let mut writes = Vec::new();
        let mut reads = Vec::new();
        let mut taken = Names::default();
        for field in fields {
            let name = field_ident(&taken.fresh(&field_base(&field.name)));
            let (ty, read) =
                self.typed(&field.shape, &format!("{id}{}", pascal(&field.name)));
            let raw = &field.name;
            let source = quote! {
                js_sys::Reflect::get(value, &wasm_bindgen::JsValue::from_str(#raw)).ok()?
            };
            let read = read_at(&source, &read, field.presence == Presence::Optional);
            reads.push(quote! { #name: #read, });
            if self.plain {
                defs.push(match field.presence {
                    Presence::Required => quote! { pub #name: #ty, },
                    Presence::Optional => quote! { pub #name: Option<#ty>, },
                });
                continue;
            }
            let key = format!("{}:", json_string(&field.name));
            let write = self.write(&field.shape, &format_ident!("value"));
            let body = quote! {
                if out.len() > start { out.push(','); }
                out.push_str(#key);
                #write
            };
            match field.presence {
                Presence::Required => {
                    defs.push(quote! { pub #name: #ty, });
                    writes.push(quote! { { let value = &self.#name; #body } });
                }
                Presence::Optional => {
                    defs.push(quote! { pub #name: Option<#ty>, });
                    writes.push(quote! { if let Some(value) = &self.#name { #body } });
                }
            }
        }
        let from_js = self.client.then(|| {
            from_js(
                id,
                &quote! {
                    if !value.is_object() {
                        return None;
                    }
                    Some(Self { #(#reads)* })
                },
            )
        });
        if self.plain {
            return quote! {
                #doc
                #[derive(Debug, Clone, Default, PartialEq)]
                pub struct #id {
                    #(#defs)*
                }

                #from_js
            };
        }
        quote! {

            #doc
            #[derive(Debug, Clone, Default, PartialEq)]
            pub struct #id {
                #(#defs)*
            }

            impl #id {
                fn write_json(&self, out: &mut String) {
                    out.push('{');
                    let start = out.len();
                    #(#writes)*
                    out.push('}');
                }
            }

            #from_js
        }
    }

    /// `write_json` for a union enum made by [`union_enum`].
    pub(super) fn union_json(
        &mut self,
        id: &Ident,
        members: &[UnionMember],
    ) -> TokenStream {
        let variants = variants(members);
        let literal = members.iter().all(|member| {
            matches!(
                member,
                UnionMember::StringLiteral { .. } | UnionMember::NumberLiteral { .. }
            )
        });
        let arms: Vec<TokenStream> = members
            .iter()
            .zip(&variants)
            .map(|(member, v)| match member {
                UnionMember::StringLiteral { value, .. } => {
                    let text = json_string(value);
                    quote! { Self::#v => out.push_str(#text), }
                }
                UnionMember::NumberLiteral { text, .. } => {
                    quote! { Self::#v => out.push_str(#text), }
                }
                UnionMember::String => {
                    let write = self.write(&JsonShape::String, &format_ident!("value"));
                    quote! { Self::#v(value) => { #write } }
                }
                UnionMember::Number => {
                    let write = self.write(&JsonShape::Number, &format_ident!("value"));
                    quote! { Self::#v(value) => { #write } }
                }
                UnionMember::Boolean => {
                    let write =
                        self.write(&JsonShape::Boolean, &format_ident!("value"));
                    quote! { Self::#v(value) => { #write } }
                }
            })
            .collect();
        let other = literal.then(|| {
            let other = other_variant(&variants);
            let string = members
                .iter()
                .any(|member| matches!(member, UnionMember::StringLiteral { .. }));
            let write = if string {
                self.write(&JsonShape::String, &format_ident!("value"))
            } else {
                quote! { out.push_str(value); }
            };
            quote! { Self::#other(value) => { #write } }
        });
        quote! {
            impl #id {
                fn write_json(&self, out: &mut String) {
                    match self {
                        #(#arms)*
                        #other
                    }
                }
            }
        }
    }

    /// Statements appending the reference `value` of `shape` as JSON to `out`.
    pub(super) fn write(&mut self, shape: &JsonShape, value: &Ident) -> TokenStream {
        match shape {
            JsonShape::String => {
                self.writes_str = true;
                quote! { write_json_str(out, #value); }
            }
            JsonShape::Number => quote! {
                let number: f64 = *#value;
                if number.is_finite() {
                    out.push_str(&js_number(number));
                } else {
                    out.push_str("null");
                }
            },
            JsonShape::Boolean => {
                quote! { out.push_str(if *#value { "true" } else { "false" }); }
            }
            JsonShape::Array(inner) => {
                let item = format_ident!("{value}_item");
                let inner = self.write(inner, &item);
                quote! {
                    out.push('[');
                    for (index, #item) in #value.iter().enumerate() {
                        if index > 0 { out.push(','); }
                        #inner
                    }
                    out.push(']');
                }
            }
            JsonShape::Tuple(items) => {
                let parts: Vec<TokenStream> = items
                    .iter()
                    .enumerate()
                    .map(|(index, (item, presence))| {
                        let part = format_ident!("{value}_{index}");
                        let write = self.write(item, &part);
                        let position = syn::Index::from(index);
                        let comma = (index > 0).then(|| quote! { out.push(','); });
                        match presence {
                            Presence::Required => quote! {
                                #comma { let #part = &#value.#position; #write }
                            },
                            // `null` holds the place; trailing ones are cut.
                            Presence::Optional => quote! {
                                #comma
                                if let Some(#part) = &#value.#position {
                                    #write
                                    end = out.len();
                                } else {
                                    out.push_str("null");
                                }
                            },
                        }
                    })
                    .collect();
                let required = items
                    .iter()
                    .take_while(|(_, presence)| *presence == Presence::Required)
                    .count();
                if required == parts.len() {
                    return quote! { out.push('['); #(#parts)* out.push(']'); };
                }
                let (head, tail) = parts.split_at(required);
                quote! {
                    out.push('[');
                    #(#head)*
                    let mut end = out.len();
                    #(#tail)*
                    out.truncate(end);
                    out.push(']');
                }
            }
            JsonShape::Map(inner) => {
                self.writes_str = true;
                let item = format_ident!("{value}_item");
                let inner = self.write(inner, &item);
                quote! {
                    out.push('{');
                    for (index, (key, #item)) in #value.iter().enumerate() {
                        if index > 0 { out.push(','); }
                        write_json_str(out, key);
                        out.push(':');
                        #inner
                    }
                    out.push('}');
                }
            }
            JsonShape::Union { .. }
            | JsonShape::Object { .. }
            | JsonShape::OneOrMany(_)
            | JsonShape::Rest { .. } => {
                quote! { #value.write_json(out); }
            }
        }
    }
}

/// `value` as a JSON string literal.
/// `pub fn from_js` on the type `id`, `body` reading `value`.
pub(super) fn from_js(id: &Ident, body: &TokenStream) -> TokenStream {
    quote! {
        impl #id {
            /// Reads a JS value; `None` when it has another shape.
            #[must_use]
            pub fn from_js(value: &wasm_bindgen::JsValue) -> Option<Self> {
                #body
            }
        }
    }
}

/// [`Json::typed`]'s read of a type of the file.
pub(super) fn read_own(id: &Ident) -> TokenStream {
    quote! { #id::from_js(value)? }
}

/// `read` of the value `source`, or of `Some` of it when `optional`:
/// `None` for undefined or null.
pub(super) fn read_at(
    source: &TokenStream,
    read: &TokenStream,
    optional: bool,
) -> TokenStream {
    if optional {
        let read = some(read);
        quote! {
            {
                let value = &#source;
                if value.is_undefined() || value.is_null() { None } else { #read }
            }
        }
    } else {
        quote! { { let value = &#source; #read } }
    }
}

/// The `Vec` read item by item with `read` from the JS array `value`, or
/// from the iterator `items` when it is not `value`.
pub(super) fn read_array(items: &TokenStream, read: &TokenStream) -> TokenStream {
    let items = if items.to_string() == "value" {
        quote! { wasm_bindgen::JsCast::dyn_ref::<js_sys::Array>(value)?.iter() }
    } else {
        items.clone()
    };
    let read = some(read);
    quote! {
        #items
            .map(|value| {
                let value = &value;
                #read
            })
            .collect::<Option<Vec<_>>>()?
    }
}

/// `read` as an `Option`: its `?` dropped, or wrapped in `Some`.
pub(super) fn some(read: &TokenStream) -> TokenStream {
    let mut tokens: Vec<proc_macro2::TokenTree> = read.clone().into_iter().collect();
    if matches!(tokens.last(), Some(proc_macro2::TokenTree::Punct(p)) if p.as_char() == '?')
    {
        tokens.pop();
        return tokens.into_iter().collect();
    }
    quote! { Some(#read) }
}

/// `from_js` for a union enum made by [`union_enum`]: literals match the raw
/// value, open members take any value of their type.
pub(super) fn union_from_js(id: &Ident, members: &[UnionMember]) -> TokenStream {
    let variants = variants(members);
    let (literals, open): (Vec<_>, Vec<_>) =
        members.iter().zip(&variants).partition(|(member, _)| {
            matches!(
                member,
                UnionMember::StringLiteral { .. } | UnionMember::NumberLiteral { .. }
            )
        });
    let checks = literals
        .into_iter()
        .chain(open)
        .map(|(member, v)| match member {
            UnionMember::StringLiteral { value, .. } => quote! {
                if value.as_string().as_deref() == Some(#value) {
                    return Some(Self::#v);
                }
            },
            UnionMember::NumberLiteral { text, .. } => quote! {
                if value.as_f64().map(js_number).as_deref() == Some(#text) {
                    return Some(Self::#v);
                }
            },
            UnionMember::String => quote! {
                if let Some(text) = value.as_string() {
                    return Some(Self::#v(text));
                }
            },
            UnionMember::Number => quote! {
                if let Some(number) = value.as_f64() {
                    return Some(Self::#v(number));
                }
            },
            UnionMember::Boolean => quote! {
                if let Some(on) = value.as_bool() {
                    return Some(Self::#v(on));
                }
            },
        });
    let literal = members.iter().all(|member| {
        matches!(
            member,
            UnionMember::StringLiteral { .. } | UnionMember::NumberLiteral { .. }
        )
    });
    let other = literal.then(|| {
        let other = other_variant(&variants);
        quote! {
            if let Some(text) = value.as_string().or_else(|| value.as_f64().map(js_number)) {
                return Some(Self::#other(text));
            }
        }
    });
    from_js(id, &quote! { #(#checks)* #other None })
}

/// `value` as a JSON string literal.
pub(super) fn json_string(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

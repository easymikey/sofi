//! JSON read and write code for typed properties.

use core::cell::LazyCell;
use std::collections::BTreeMap;

use proc_macro2::{Ident, Literal, TokenStream, TokenTree};
use quote::{TokenStreamExt as _, format_ident, quote};

use crate::{
    backend::{BackendOutput, Interop, WriterHelper},
    engine::{
        Seen, docs,
        ident::{self, Names, TypeNames},
        record, union,
    },
    ir::{Field, JsonShape, Presence, UnionMember},
};

/// The number formatter attributes and JSON share: shortest round-trip
/// digits, exponent form outside `1e-6..1e21` with a signed exponent, `-0` as
/// `0`, `NaN` and `Infinity` like JS `String(n)`.
pub(in crate::engine) fn number_writer() -> TokenStream {
    // These tokens run in standalone consumers, without Oxc or dragonbox_ecma.
    quote! {
        fn js_number(value: f64) -> String {
            let mut out = String::new();
            let _ = write_js_number(&mut out, value);
            out
        }

        fn write_js_number(f: &mut impl core::fmt::Write, value: f64) -> core::fmt::Result {
            let magnitude = value.abs();
            if value.is_nan() {
                f.write_str("NaN")
            } else if value.is_infinite() {
                f.write_str(if value > 0.0 { "Infinity" } else { "-Infinity" })
            } else if magnitude <= 0.0 {
                f.write_str("0")
            } else if !(1e-6..1e21).contains(&magnitude) {
                let text = format!("{value:e}");
                match text.split_once('e') {
                    Some((mantissa, exp)) if !exp.starts_with('-') => {
                        write!(f, "{mantissa}e+{exp}")
                    }
                    Some(_) | None => f.write_str(&text),
                }
            } else {
                write!(f, "{value}")
            }
        }
    }
}

/// Recognizes one JSON number without rounding, normalizing or limiting its range.
pub(in crate::engine) fn number_check() -> TokenStream {
    quote! {
        fn is_json_number(value: &str) -> bool {
            fn after_digits(mut bytes: &[u8]) -> &[u8] {
                while let [b'0'..=b'9', rest @ ..] = bytes {
                    bytes = rest;
                }
                bytes
            }

            let bytes = value.as_bytes();
            let rest = match bytes.strip_prefix(b"-").unwrap_or(bytes) {
                [b'0', rest @ ..] => rest,
                [b'1'..=b'9', rest @ ..] => after_digits(rest),
                _ => return false,
            };
            let rest = match rest {
                [b'.', b'0'..=b'9', rest @ ..] => after_digits(rest),
                _ => rest,
            };
            match rest {
                [] => true,
                [b'e' | b'E', b'+' | b'-', exponent @ ..] | [b'e' | b'E', exponent @ ..] => {
                    !exponent.is_empty() && exponent.iter().all(u8::is_ascii_digit)
                }
                _ => false,
            }
        }
    }
}

/// The JSON string writer JSON-valued attributes share.
pub(in crate::engine) fn string_writer() -> TokenStream {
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

/// An owned JSON expression for a borrowed property, with its required helpers.
#[must_use]
#[cfg(any(test, feature = "leptos", feature = "dioxus"))]
pub(crate) fn expression(shape: &JsonShape, value: &Ident) -> BackendOutput {
    let mut emitter = TypeEmitter::new(Interop::ServerOnly, false, TypeNames::default());
    let write = write(&mut emitter, shape, value);
    let tokens = quote! {{
        let mut text = String::new();
        { let out = &mut text; #write }
        text
    }};
    BackendOutput {
        tokens,
        helpers: emitter.writers.into_helpers().collect(),
        ..BackendOutput::default()
    }
}

/// Raw declaration name, then exact definition in source order.
type Aliases<T> = BTreeMap<String, BTreeMap<Vec<T>, Ident>>;

/// Methods generated per type, deduplicated by `(type_name, Method)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(in crate::engine) enum Method {
    WriteJson,
    FromJs,
    FromEvent,
}

/// Type names in the file and the types JSON-valued attributes need, each
/// emitted once.
pub(in crate::engine) struct TypeEmitter {
    items: TokenStream,
    pub(in crate::engine) names: TypeNames,
    unions: Aliases<UnionMember>,
    objects: Aliases<Field>,
    /// Named enums already emitted.
    emitted_enums: Seen<String>,
    /// Generated type methods already emitted, including JSON writers and client readers.
    emitted_methods: Seen<(String, Method)>,
    /// The runtime helpers the emitted code calls.
    writers: WriterRequirements,
    /// With client readers, types get `from_js` and event details
    /// `from_event`.
    pub(in crate::engine) interop: Interop,
    /// Emit manual `serde::Serialize` and `serde::Deserialize` impls on literal-union enums.
    pub(in crate::engine) serde: bool,
}

// Global attributes always need escaping, never the other way around.
#[derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
enum Escaping {
    #[default]
    None,
    Text,
    Globals,
}

#[derive(Clone, Copy, Default)]
struct WriterRequirements {
    escaping: Escaping,
    json_strings: bool,
    json_numbers: bool,
    js_numbers: bool,
}

impl WriterRequirements {
    fn with(self, helper: WriterHelper) -> Self {
        match helper {
            WriterHelper::Globals => Self { escaping: Escaping::Globals, ..self },
            WriterHelper::Escaped => Self { escaping: self.escaping.max(Escaping::Text), ..self },
            WriterHelper::JsonString => Self { json_strings: true, ..self },
            WriterHelper::JsonNumber => Self { json_numbers: true, ..self },
            WriterHelper::JsNumber => Self { js_numbers: true, ..self },
        }
    }

    fn into_helpers(self) -> impl Iterator<Item = WriterHelper> {
        [
            self.json_strings.then_some(WriterHelper::JsonString),
            self.json_numbers.then_some(WriterHelper::JsonNumber),
            (self.escaping == Escaping::Globals).then_some(WriterHelper::Globals),
            (self.escaping >= Escaping::Text).then_some(WriterHelper::Escaped),
            self.js_numbers.then_some(WriterHelper::JsNumber),
        ]
        .into_iter()
        .flatten()
    }
}

impl TypeEmitter {
    pub(in crate::engine) fn require_writer(&mut self, helper: WriterHelper) {
        self.writers = self.writers.with(helper);
    }

    pub(in crate::engine) fn new(interop: Interop, serde: bool, names: TypeNames) -> Self {
        Self {
            items: TokenStream::new(),
            names,
            unions: BTreeMap::new(),
            objects: BTreeMap::new(),
            emitted_enums: Seen::default(),
            emitted_methods: Seen::default(),
            writers: WriterRequirements::default(),
            interop,
            serde,
        }
    }

    /// Returns the Rust name and whether this declaration needs a new enum.
    pub(in crate::engine) fn union_alias(
        &mut self,
        name: &str,
        members: &[UnionMember],
    ) -> Interned {
        intern(&mut self.unions, &mut self.names, name, members)
    }

    pub(in crate::engine) fn claim_enum(&mut self, type_name: &Ident) -> bool {
        record(&mut self.emitted_enums, type_name.to_string())
    }

    pub(in crate::engine) fn claim_method(&mut self, type_name: String, method: Method) -> bool {
        record(&mut self.emitted_methods, (type_name, method))
    }

    /// Place generated types before backend items and emit each writer helper once.
    pub(in crate::engine) fn finish(self, backend: BackendOutput) -> BackendOutput {
        let writers = backend.helpers.into_iter().fold(self.writers, WriterRequirements::with);
        BackendOutput {
            items: core::iter::once(self.items).chain(backend.items).collect(),
            helpers: writers.into_helpers().collect(),
            ..backend
        }
    }

    /// Emit directly into the file's type section in discovery order.
    pub(in crate::engine) fn emit_item(&mut self, item: TokenStream) {
        self.items.append_all([item]);
    }

    /// Emits read-only types for a property getter or event detail and returns its type and JS reader.
    pub(in crate::engine) fn type_and_reader(
        &mut self,
        shape: &JsonShape,
        base: &str,
    ) -> (TokenStream, TokenStream) {
        project(&mut ShapeContext { emitter: self, writer: Writer::Omitted }, shape, base)
    }

    /// The Rust type for `shape`; types it needs are named after `base` and
    /// get `write_json`.
    pub(in crate::engine) fn attribute_type(
        &mut self,
        shape: &JsonShape,
        base: &str,
    ) -> TokenStream {
        project(&mut ShapeContext { emitter: self, writer: Writer::Included }, shape, base).0
    }
}

/// Whether the types a shape needs get `write_json`: attribute values are
/// written as JSON, event details are only read.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Writer {
    Included,
    Omitted,
}

/// Type generation for a JSON shape, including a writer when requested.
struct ShapeContext<'a> {
    emitter: &'a mut TypeEmitter,
    writer: Writer,
}

pub(in crate::engine) enum Interned {
    Existing(Ident),
    Fresh(Ident),
}

impl Interned {
    fn into_ident(self) -> Ident {
        match self {
            Self::Existing(ident) | Self::Fresh(ident) => ident,
        }
    }
}

/// The Rust name for the declaration `name` with `definition`, and
/// whether it is new: identical definitions share one name, different
/// ones under the same name get `2`, `3`.
fn intern<T: Ord + Clone>(
    aliases: &mut Aliases<T>,
    taken: &mut TypeNames,
    name: &str,
    definition: &[T],
) -> Interned {
    if let Some(type_name) = aliases.get(name).and_then(|defs| defs.get(definition)) {
        return Interned::Existing(type_name.clone());
    }
    let type_name = taken.fresh(&ident::pascal(name));
    aliases
        .entry(name.to_owned())
        .or_default()
        .entry(definition.to_vec())
        .or_insert(type_name.clone());
    Interned::Fresh(type_name)
}

/// Checks the names that would change if an event used its full base.
pub(in crate::engine) fn detail_name_taken(
    taken: &TypeNames,
    shape: &JsonShape,
    base: &str,
) -> bool {
    let base_taken = || taken.contains(base);
    let child_taken = |inner: &JsonShape, suffix: &str| {
        detail_name_taken(taken, inner, &format!("{base}{suffix}"))
    };
    let field_taken =
        |field: &Field| detail_name_taken(taken, &field.shape, &object_field_base(base, field));
    match shape {
        JsonShape::String
        | JsonShape::Number
        | JsonShape::Boolean
        | JsonShape::Union { name: Some(_), .. }
        | JsonShape::Object { name: Some(_), .. } => false,
        JsonShape::Array(inner) => detail_name_taken(taken, inner, base),
        JsonShape::Tuple(items) => items.iter().enumerate().any(|(index, (inner, _))| {
            detail_name_taken(taken, inner, &tuple_item_base(base, index))
        }),
        JsonShape::Rest { first, rest } => {
            base_taken() || child_taken(first, "First") || child_taken(rest, "Rest")
        }
        JsonShape::Union { name: None, .. } => base_taken(),
        JsonShape::Object { name: None, fields, .. } => {
            base_taken() || fields.iter().any(field_taken)
        }
        JsonShape::Map(inner) => child_taken(inner, "Value"),
        JsonShape::OneOrMany(inner) => base_taken() || child_taken(inner, "Item"),
    }
}

/// The Rust type for `shape`, as [`TypeEmitter::attribute_type`], and an expression reading
/// it from the `&JsValue` `value`, valid in a body returning `Option`
/// (`?` gives up on another shape).
fn project(
    context: &mut ShapeContext<'_>,
    shape: &JsonShape,
    base: &str,
) -> (TokenStream, TokenStream) {
    match shape {
        JsonShape::String => (quote! { String }, quote! { value.as_string()? }),
        JsonShape::Number => (quote! { f64 }, quote! { value.as_f64()? }),
        JsonShape::Boolean => (quote! { bool }, quote! { value.as_bool()? }),
        JsonShape::Array(inner) => {
            let (inner, read) = project(context, inner, base);
            (quote! { Vec<#inner> }, read_array(ArraySource::Value, &read))
        }
        JsonShape::Tuple(items) => tuple_type(context, items, base),
        JsonShape::Rest { first, rest } => rest_type(context, first, rest, base),
        JsonShape::Union { name: Some(name), members } => named_union(context, name, members),
        JsonShape::Union { name: None, members } => anonymous_union(context, base, members),
        JsonShape::Object { name: Some(name), fields, dropped } => {
            named_object(context, name, fields, dropped)
        }
        JsonShape::Object { name: None, fields, dropped } => {
            let type_name = context.emitter.names.fresh(base);
            new_object(context, &type_name, fields, dropped)
        }
        JsonShape::Map(inner) => {
            let (inner, read) = project(context, inner, &format!("{base}Value"));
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
        JsonShape::OneOrMany(inner) => one_or_many_type(context, inner, base),
    }
}

/// The declared union `name`: its enum, `write_json` and `from_js` are
/// added once.
fn named_union(
    context: &mut ShapeContext<'_>,
    name: &str,
    members: &[UnionMember],
) -> (TokenStream, TokenStream) {
    let type_name = context.emitter.union_alias(name, members).into_ident();
    union_items(context, &type_name, members)
}

/// An undeclared union, named after `base`.
fn anonymous_union(
    context: &mut ShapeContext<'_>,
    base: &str,
    members: &[UnionMember],
) -> (TokenStream, TokenStream) {
    let type_name = context.emitter.names.fresh(base);
    union_items(context, &type_name, members)
}

/// The enum `type_name`, its `write_json` and its `from_js`, each added once.
fn union_items(
    context: &mut ShapeContext<'_>,
    type_name: &Ident,
    members: &[UnionMember],
) -> (TokenStream, TokenStream) {
    let variants = LazyCell::new(|| union::variants(members));
    if context.emitter.claim_enum(type_name) {
        let item = union::declaration(type_name, members, &variants, context.emitter);
        context.emitter.emit_item(item);
    }
    if context.writer == Writer::Included
        && context.emitter.claim_method(type_name.to_string(), Method::WriteJson)
    {
        let write = union_writer(context.emitter, type_name, members, &variants);
        context.emitter.emit_item(write);
    }
    if context.emitter.interop == Interop::ClientReaders
        && context.emitter.claim_method(type_name.to_string(), Method::FromJs)
    {
        let reader = union_reader(context.emitter, type_name, members, &variants);
        context.emitter.emit_item(reader);
    }
    (quote! { #type_name }, read_from_js(type_name))
}

/// The declared object type `name`, added the first time it appears.
fn named_object(
    context: &mut ShapeContext<'_>,
    name: &str,
    fields: &[Field],
    dropped: &[String],
) -> (TokenStream, TokenStream) {
    let type_name =
        match intern(&mut context.emitter.objects, &mut context.emitter.names, name, fields) {
            Interned::Existing(type_name) => {
                return (quote! { #type_name }, read_from_js(&type_name));
            }
            Interned::Fresh(type_name) => type_name,
        };
    new_object(context, &type_name, fields, dropped)
}

/// The object type `type_name`, added to the file.
fn new_object(
    context: &mut ShapeContext<'_>,
    type_name: &Ident,
    fields: &[Field],
    dropped: &[String],
) -> (TokenStream, TokenStream) {
    let item = object(context, type_name, fields, dropped);
    context.emitter.emit_item(item);
    (quote! { #type_name }, read_from_js(type_name))
}

fn tuple_item_base(base: &str, index: usize) -> String {
    format!("{base}{}", index + 1)
}

fn tuple_type(
    context: &mut ShapeContext<'_>,
    items: &[(JsonShape, Presence)],
    base: &str,
) -> (TokenStream, TokenStream) {
    let (items, reads): (Vec<TokenStream>, Vec<TokenStream>) = items
        .iter()
        .enumerate()
        .map(|(index, (item, presence))| {
            let (ty, read) = project(context, item, &tuple_item_base(base, index));
            let at = Literal::u32_unsuffixed(u32::try_from(index).unwrap_or(u32::MAX));
            let source = quote! { array.get(#at) };
            let read = read_at(&source, &read, *presence);
            match presence {
                Presence::Required => (ty, read),
                Presence::Optional => (quote! { Option<#ty> }, read),
            }
        })
        .unzip();
    let max_len = Literal::usize_unsuffixed(items.len());
    let read = quote! {
        {
            let array = wasm_bindgen::JsCast::dyn_ref::<js_sys::Array>(value)?;
            if array.length() > #max_len {
                return None;
            }
            (#(#reads,)*)
        }
    };
    (quote! { (#(#items,)*) }, read)
}

fn rest_type(
    context: &mut ShapeContext<'_>,
    first: &JsonShape,
    rest: &JsonShape,
    base: &str,
) -> (TokenStream, TokenStream) {
    let type_name = context.emitter.names.fresh(base);
    let (first_ty, first_read) = project(context, first, &format!("{base}First"));
    let (rest_ty, rest_read) = project(context, rest, &format!("{base}Rest"));
    if context.emitter.interop == Interop::ClientReaders {
        let first_read_at = read_at(&quote! { array.get(0) }, &first_read, Presence::Required);
        let rest_read = read_array(ArraySource::Iter(quote! { array.iter().skip(1) }), &rest_read);
        context.emitter.emit_item(from_js(
            &type_name,
            &quote! {
                let array = wasm_bindgen::JsCast::dyn_ref::<js_sys::Array>(value)?;
                Some(Self {
                    first: #first_read_at,
                    rest: #rest_read,
                })
            },
        ));
    }
    context.emitter.emit_item(quote! {
        #[derive(Debug, Clone, PartialEq)]
        pub struct #type_name {
            pub first: #first_ty,
            pub rest: Vec<#rest_ty>,
        }
    });
    if context.writer == Writer::Included {
        let write_first = write(context.emitter, first, &format_ident!("value"));
        let write_rest = write(context.emitter, rest, &format_ident!("value"));
        context.emitter.emit_item(quote! {
            impl #type_name {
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
    (quote! { #type_name }, read_from_js(&type_name))
}

fn one_or_many_type(
    context: &mut ShapeContext<'_>,
    inner: &JsonShape,
    base: &str,
) -> (TokenStream, TokenStream) {
    let type_name = context.emitter.names.fresh(base);
    let (item, read) = project(context, inner, &format!("{base}Item"));
    if context.emitter.interop == Interop::ClientReaders {
        let many = read_array(ArraySource::Iter(quote! { array.iter() }), &read);
        context.emitter.emit_item(from_js(
            &type_name,
            &quote! {
                if let Some(array) = wasm_bindgen::JsCast::dyn_ref::<js_sys::Array>(value) {
                    return Some(Self::Many(#many));
                }
                Some(Self::One(#read))
            },
        ));
    }
    if context.writer == Writer::Omitted {
        context.emitter.emit_item(quote! {
            #[derive(Debug, Clone, PartialEq)]
            pub enum #type_name {
                One(#item),
                Many(Vec<#item>),
            }
        });
        return (quote! { #type_name }, read_from_js(&type_name));
    }
    let one = write(context.emitter, inner, &format_ident!("value"));
    let many =
        write(context.emitter, &JsonShape::Array(Box::new(inner.clone())), &format_ident!("value"));
    context.emitter.emit_item(quote! {
        #[derive(Debug, Clone, PartialEq)]
        pub enum #type_name {
            One(#item),
            Many(Vec<#item>),
        }

        impl #type_name {
            fn write_json(&self, out: &mut String) {
                match self {
                    Self::One(value) => { #one }
                    Self::Many(value) => { #many }
                }
            }
        }
    });
    (quote! { #type_name }, read_from_js(&type_name))
}

fn object(
    context: &mut ShapeContext<'_>,
    type_name: &Ident,
    fields: &[Field],
    dropped: &[String],
) -> TokenStream {
    let doc = (!dropped.is_empty()).then(|| {
        let names = dropped
            .iter()
            .map(|name| format!("`{}`", docs::code(name)))
            .collect::<Vec<_>>()
            .join(", ");
        let doc = format!(" Leaves out the function members {names}: they only exist in JS.");
        quote! { #[doc = #doc] }
    });
    let mut taken = Names::default();
    let (reads, defs, writes): (Vec<_>, Vec<_>, TokenStream) = fields
        .iter()
        .map(|field| {
            let name = taken.fresh_field(&ident::snake(&field.name));
            let (read, def, write) = object_field(context, type_name, field, &name);
            (read, def, write.unwrap_or_default())
        })
        .collect();
    let from_js = (context.emitter.interop == Interop::ClientReaders).then(|| {
        from_js(
            type_name,
            &quote! {
                if !value.is_object() {
                    return None;
                }
                Some(Self { #(#reads)* })
            },
        )
    });
    if context.writer == Writer::Omitted {
        return quote! {
            #doc
            #[derive(Debug, Clone, PartialEq)]
            pub struct #type_name {
                #(#defs)*
            }

            #from_js
        };
    }
    quote! {

        #doc
        #[derive(Debug, Clone, PartialEq)]
        pub struct #type_name {
            #(#defs)*
        }

        impl #type_name {
            fn write_json(&self, out: &mut String) {
                out.push('{');
                let start = out.len();
                #writes
                out.push('}');
            }
        }

        #from_js
    }
}

fn object_field_base(base: impl std::fmt::Display, field: &Field) -> String {
    format!("{base}{}", ident::pascal(&field.name))
}

/// The read, the declaration and the `write_json` entry of `field` of the
/// object `type_name`, under the field name `name`.
fn object_field(
    context: &mut ShapeContext<'_>,
    type_name: &Ident,
    field: &Field,
    name: &Ident,
) -> (TokenStream, TokenStream, Option<TokenStream>) {
    let (ty, read) = project(context, &field.shape, &object_field_base(type_name, field));
    let raw = &field.name;
    let source = quote! {
        js_sys::Reflect::get(value, &wasm_bindgen::JsValue::from_str(#raw)).ok()?
    };
    let read = read_at(&source, &read, field.presence);
    let read = quote! { #name: #read, };
    let def = match field.presence {
        Presence::Required => quote! { pub #name: #ty, },
        Presence::Optional => quote! { pub #name: Option<#ty>, },
    };
    let entry = (context.writer == Writer::Included).then(|| {
        let key = format!("{}:", string_literal(&field.name));
        let write = write(context.emitter, &field.shape, &format_ident!("value"));
        let body = quote! {
            if out.len() > start { out.push(','); }
            out.push_str(#key);
            #write
        };
        let name_str = name.to_string();
        let opt = format_ident!("value_{}", name_str.strip_prefix("r#").unwrap_or(&name_str));
        let required = quote! { { let value = &self.#name; #body } };
        let optional = quote! { let #opt = &self.#name; if let Some(value) = #opt { #body } };
        match field.presence {
            Presence::Required => required,
            Presence::Optional => optional,
        }
    });
    (read, def, entry)
}

fn literal_arm(variant: &Ident, text: &str) -> TokenStream {
    if let [byte] = text.as_bytes() {
        let digit = char::from(*byte);
        quote! { Self::#variant => out.push(#digit), }
    } else {
        quote! { Self::#variant => out.push_str(#text), }
    }
}

/// `write_json` for a union enum made by [`union::declaration`].
fn union_writer(
    emitter: &mut TypeEmitter,
    type_name: &Ident,
    members: &[UnionMember],
    variants: &[Ident],
) -> TokenStream {
    let all_literals = members.iter().all(|member| member.literal_text().is_some());
    let arms: Vec<TokenStream> = members
        .iter()
        .zip(variants)
        .map(|(member, variant)| match member {
            UnionMember::StringLiteral { value, .. } => {
                literal_arm(variant, &string_literal(value))
            }
            UnionMember::NumberLiteral { text, .. } => literal_arm(variant, text),
            UnionMember::String => {
                let write = write(emitter, &JsonShape::String, &format_ident!("value"));
                quote! { Self::#variant(value) => { #write } }
            }
            UnionMember::Number => {
                let write = write(emitter, &JsonShape::Number, &format_ident!("value"));
                quote! { Self::#variant(value) => { #write } }
            }
            UnionMember::Boolean => {
                let write = write(emitter, &JsonShape::Boolean, &format_ident!("value"));
                quote! { Self::#variant(value) => { #write } }
            }
        })
        .collect();
    let fallback = all_literals.then(|| fallback_arm(emitter, variants, members));
    quote! {
        impl #type_name {
            fn write_json(&self, out: &mut String) {
                match self {
                    #(#arms)*
                    #fallback
                }
            }
        }
    }
}

/// Only numeric unions can pass a complete number through. An arbitrary
/// `Other(String)` must still occupy exactly one JSON value.
fn fallback_arm(
    emitter: &mut TypeEmitter,
    variants: &[Ident],
    members: &[UnionMember],
) -> TokenStream {
    let fallback = union::fallback(variants);
    let numeric = members.iter().all(|member| matches!(member, UnionMember::NumberLiteral { .. }));
    let number = numeric.then(|| {
        emitter.require_writer(WriterHelper::JsonNumber);
        quote! { Self::#fallback(value) if self::is_json_number(value) => out.push_str(value), }
    });
    let string = write(emitter, &JsonShape::String, &format_ident!("value"));
    quote! { #number Self::#fallback(value) => { #string } }
}

/// Statements appending the reference `value` of `shape` as JSON to `out`.
pub(in crate::engine) fn write(
    emitter: &mut TypeEmitter,
    shape: &JsonShape,
    value: &Ident,
) -> TokenStream {
    match shape {
        JsonShape::String => {
            emitter.require_writer(WriterHelper::JsonString);
            quote! { self::write_json_str(out, #value); }
        }
        JsonShape::Number => {
            emitter.require_writer(WriterHelper::JsNumber);
            quote! {
                let number: f64 = *#value;
                if number.is_finite() {
                    out.push_str(&self::js_number(number));
                } else {
                    out.push_str("null");
                }
            }
        }
        JsonShape::Boolean => {
            quote! { out.push_str(if *#value { "true" } else { "false" }); }
        }
        JsonShape::Array(inner) => {
            let item = format_ident!("{value}_item");
            let inner = write(emitter, inner, &item);
            quote! {
                out.push('[');
                for (index, #item) in #value.iter().enumerate() {
                    if index > 0 { out.push(','); }
                    #inner
                }
                out.push(']');
            }
        }
        JsonShape::Tuple(items) => write_tuple(emitter, items, value),
        JsonShape::Map(inner) => {
            emitter.require_writer(WriterHelper::JsonString);
            let item = format_ident!("{value}_item");
            let inner = write(emitter, inner, &item);
            quote! {
                out.push('{');
                for (index, (key, #item)) in #value.iter().enumerate() {
                    if index > 0 { out.push(','); }
                    self::write_json_str(out, key);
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

/// [`write()`] for the tuple `value` of `items`.
fn write_tuple(
    emitter: &mut TypeEmitter,
    items: &[(JsonShape, Presence)],
    value: &Ident,
) -> TokenStream {
    let parts: Vec<TokenStream> = items
        .iter()
        .enumerate()
        .map(|(index, (item, presence))| {
            let part = format_ident!("{value}_{index}");
            let write = write(emitter, item, &part);
            let position = Literal::usize_unsuffixed(index);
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
    let required = items.iter().take_while(|(_, presence)| *presence == Presence::Required).count();
    if required == parts.len() {
        return quote! { out.push('['); #(#parts)* out.push(']'); };
    }
    let (head, tail) = parts.split_at_checked(required).unwrap_or_default();
    quote! {
        out.push('[');
        #(#head)*
        let mut end = out.len();
        #(#tail)*
        out.truncate(end);
        out.push(']');
    }
}

/// `pub fn from_js` on the type `type_name`, `body` reading `value`.
fn from_js(type_name: &Ident, body: &TokenStream) -> TokenStream {
    quote! {
        impl #type_name {
            /// Reads a JS value; `None` when it has another shape.
            #[must_use]
            pub fn from_js(value: &wasm_bindgen::JsValue) -> Option<Self> {
                #body
            }
        }
    }
}

/// [`project`]'s read of a type of the file.
fn read_from_js(type_name: &Ident) -> TokenStream {
    quote! { #type_name::from_js(value)? }
}

/// `read` of the value `source`, or of `Some` of it when optional: `None`
/// for undefined or null.
fn read_at(source: &TokenStream, read: &TokenStream, presence: Presence) -> TokenStream {
    match presence {
        Presence::Optional => quote! {
            {
                let value = &#source;
                if value.is_undefined() || value.is_null() { None } else { Some(#read) }
            }
        },
        Presence::Required => quote! { { let value = &#source; #read } },
    }
}

/// Where an array element iterator comes from when decoding `Vec<_>`.
enum ArraySource {
    Value,
    Iter(TokenStream),
}

/// The `Vec` read item by item with `read` from `source`.
fn read_array(source: ArraySource, read: &TokenStream) -> TokenStream {
    let items = match source {
        ArraySource::Value => {
            quote! { wasm_bindgen::JsCast::dyn_ref::<js_sys::Array>(value)?.iter() }
        }
        ArraySource::Iter(items) => items,
    };
    let read = optional_reader(read);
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
pub(in crate::engine) fn optional_reader(read: &TokenStream) -> TokenStream {
    let tokens: Vec<TokenTree> = read.clone().into_iter().collect();
    match tokens.split_last() {
        Some((TokenTree::Punct(p), init)) if p.as_char() == '?' => init.iter().cloned().collect(),
        _ => quote! { Some(#read) },
    }
}

/// `from_js` for a union enum made by [`union::declaration`]: literals match the raw
/// value, open members take any value of their type.
fn union_reader(
    emitter: &mut TypeEmitter,
    type_name: &Ident,
    members: &[UnionMember],
    variants: &[Ident],
) -> TokenStream {
    let all_literals = members.iter().all(|member| member.literal_text().is_some());
    let has_number_literal =
        members.iter().any(|member| matches!(member, UnionMember::NumberLiteral { .. }));
    if all_literals || has_number_literal {
        emitter.require_writer(WriterHelper::JsNumber);
    }
    let (literals, open): (Vec<_>, Vec<_>) =
        members.iter().zip(variants).partition(|(member, _)| {
            matches!(member, UnionMember::StringLiteral { .. } | UnionMember::NumberLiteral { .. })
        });
    let checks = literals.into_iter().chain(open).map(|(member, variant)| match member {
        UnionMember::StringLiteral { value, .. } => quote! {
            if value.as_string().as_deref() == Some(#value) {
                return Some(Self::#variant);
            }
        },
        UnionMember::NumberLiteral { text, .. } => quote! {
            if value.as_f64().map(js_number).as_deref() == Some(#text) {
                return Some(Self::#variant);
            }
        },
        UnionMember::String => quote! {
            if let Some(text) = value.as_string() {
                return Some(Self::#variant(text));
            }
        },
        UnionMember::Number => quote! {
            if let Some(number) = value.as_f64() {
                return Some(Self::#variant(number));
            }
        },
        UnionMember::Boolean => quote! {
            if let Some(on) = value.as_bool() {
                return Some(Self::#variant(on));
            }
        },
    });
    let fallback = all_literals.then(|| {
        let fallback = union::fallback(variants);
        quote! {
            if let Some(text) = value.as_string().or_else(|| value.as_f64().map(js_number)) {
                return Some(Self::#fallback(text));
            }
        }
    });
    from_js(type_name, &quote! { #(#checks)* #fallback None })
}

/// `value` as a JSON string literal.
fn string_literal(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use proc_macro2::TokenStream;
    use quote::{format_ident, quote};
    use rstest::rstest;

    use crate::{
        backend::{BackendOutput, Interop, WriterHelper},
        engine::{
            ident::TypeNames,
            json::{TypeEmitter, expression},
        },
        ir::{Field, JsonShape, Presence, UnionMember},
    };

    fn helpers(shape: &JsonShape) -> BTreeSet<WriterHelper> {
        expression(shape, &format_ident!("value")).helpers
    }

    #[rstest]
    #[case::string(JsonShape::String, &[WriterHelper::JsonString])]
    #[case::map(JsonShape::Map(Box::new(JsonShape::Boolean)), &[WriterHelper::JsonString])]
    #[case::string_array(JsonShape::Array(Box::new(JsonShape::String)), &[WriterHelper::JsonString])]
    #[case::number(JsonShape::Number, &[WriterHelper::JsNumber])]
    #[case::boolean(JsonShape::Boolean, &[])]
    fn collects_required_writer_helpers(
        #[case] shape: JsonShape,
        #[case] expected: &[WriterHelper],
    ) {
        assert_eq!(helpers(&shape), expected.iter().copied().collect());
    }

    #[rstest]
    #[case::camel("Status", "status", ["Status", "Status2", "Status3", "Status4", "Status5"])]
    #[case::digit("V1", "v1", ["V1", "V1_2", "V1_3", "V1_4", "V1_5"])]
    fn colliding_aliases_emit_once_in_discovery_order(
        #[case] name: &str,
        #[case] other: &str,
        #[case] expected: [&str; 5],
    ) {
        let union = |declared: &str, label: &str| JsonShape::Union {
            name: Some(declared.into()),
            members: vec![
                UnionMember::StringLiteral { value: "ok".into(), label: Some(label.into()) },
                UnionMember::StringLiteral { value: "error".into(), label: None },
            ],
        };
        let object = |presence, dropped| JsonShape::Object {
            name: Some(name.into()),
            fields: vec![Field { name: "message".into(), shape: JsonShape::String, presence }],
            dropped,
        };
        let mut emitter = TypeEmitter::new(Interop::ServerOnly, false, TypeNames::default());
        let mut ty = |shape| emitter.attribute_type(&shape, "Fallback").to_string();
        assert_eq!(ty(union(name, "Success")), expected[0]);
        assert_eq!(ty(object(Presence::Optional, vec![])), expected[1]);
        assert_eq!(ty(union(name, "Accepted")), expected[2]);
        assert_eq!(ty(union(name, "Success")), expected[0]);
        assert_eq!(ty(object(Presence::Required, vec![])), expected[3]);
        assert_eq!(ty(object(Presence::Optional, vec!["reset".into()])), expected[1]);
        assert_eq!(ty(union(other, "Success")), expected[4]);
        assert_eq!(ty(union(name, "Accepted")), expected[2]);

        let file: syn::File = syn::parse2(emitter.items).unwrap();
        let emitted: Vec<_> = file
            .items
            .iter()
            .filter_map(|item| {
                if let syn::Item::Enum(syn::ItemEnum { ident, .. })
                | syn::Item::Struct(syn::ItemStruct { ident, .. }) = item
                {
                    Some(ident.to_string())
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(emitted, expected);
    }

    #[rstest]
    #[case::globals(WriterHelper::Globals, WriterHelper::Escaped)]
    #[case::escaped(WriterHelper::Escaped, WriterHelper::Globals)]
    #[case::repeated(WriterHelper::Globals, WriterHelper::Globals)]
    fn globals_always_include_escaping(#[case] local: WriterHelper, #[case] backend: WriterHelper) {
        let mut emitter = TypeEmitter::new(Interop::ServerOnly, false, TypeNames::default());
        emitter.require_writer(local);
        let output =
            emitter.finish(BackendOutput { helpers: [backend].into(), ..BackendOutput::default() });
        assert_eq!(output.helpers, [WriterHelper::Globals, WriterHelper::Escaped].into());
    }

    #[test]
    fn types_precede_backend_items_and_shared_helpers_are_emitted_once() {
        let mut emitter = TypeEmitter::new(Interop::ServerOnly, false, TypeNames::default());
        emitter.emit_item(quote! { struct First; });
        emitter.emit_item(quote! { struct Second; });
        emitter.require_writer(WriterHelper::JsonString);
        emitter.require_writer(WriterHelper::JsNumber);
        let output = emitter.finish(BackendOutput {
            items: vec![quote! { struct Third; }, quote! { struct Fourth; }],
            helpers: [WriterHelper::JsNumber, WriterHelper::Escaped].into(),
            ..BackendOutput::default()
        });
        let items: TokenStream = output.items.into_iter().collect();
        let expected = quote! { struct First; struct Second; struct Third; struct Fourth; };
        assert_eq!(items.to_string(), expected.to_string());
        assert_eq!(
            output.helpers,
            [WriterHelper::JsonString, WriterHelper::JsNumber, WriterHelper::Escaped].into()
        );
    }

    #[cfg(feature = "pretty")]
    #[test]
    fn client_union_reads_a_literal_before_its_open_type_despite_name_collision() {
        let members = [
            UnionMember::String,
            UnionMember::StringLiteral { value: "exact".into(), label: Some("String".into()) },
        ];
        let mut emitter = TypeEmitter::new(Interop::ClientReaders, false, TypeNames::default());
        let shape = JsonShape::Union { name: Some("Choice".into()), members: members.into() };
        drop(emitter.attribute_type(&shape, "Fallback"));
        let source = prettyplease::unparse(&syn::parse2(emitter.items).unwrap());
        let (_, reader_after_literal) = source.split_once("return Some(Self::String2);").unwrap();
        assert!(reader_after_literal.contains("return Some(Self::String(text));"));
    }
}

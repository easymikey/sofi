//! JSON read and write code for typed properties.

use std::collections::BTreeMap;

use quote::TokenStreamExt as _;

use crate::engine::{
    BackendOutput, Field, Ident, Interop, JsonShape, Names, Presence, TokenStream, TypeNames,
    UnionMember, WriterHelper, code_text, enums::named_union_enum, field_base, field_ident,
    format_ident, other_variant, pascal, quote, variants,
};

/// The number formatter attributes and JSON share: shortest round-trip
/// digits, exponent form outside `1e-6..1e21` with a signed exponent, `-0` as
/// `0`, `NaN` and `Infinity` like JS `String(n)`.
pub(in crate::engine) fn js_number() -> TokenStream {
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

/// The JSON string writer JSON-valued attributes share.
pub(in crate::engine) fn write_json_str() -> TokenStream {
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
/// a fresh [`TypeEmitter`] writes them, and the helpers they call.
#[cfg(any(test, feature = "leptos", feature = "dioxus"))]
pub(crate) fn json_write_statements(
    shape: &JsonShape,
    value: &Ident,
) -> (TokenStream, std::collections::BTreeSet<WriterHelper>) {
    let mut emitter = TypeEmitter::new(Interop::ServerOnly, false, TypeNames::default());
    let tokens = json_write_tokens(&mut emitter, shape, value);
    (tokens, emitter.writers.into_helpers().collect())
}

/// Raw declaration name, then exact definition in source order.
type Aliases<T> = BTreeMap<String, BTreeMap<Vec<T>, Ident>>;

/// Borrowed definition of a named TypeScript type.
#[derive(Clone, Copy)]
pub(in crate::engine) enum AliasRef<'a> {
    Members(&'a [UnionMember]),
    Object(&'a [Field]),
}

/// Methods generated per type, deduplicated by `(type_name, MethodKind)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(in crate::engine) enum MethodKind {
    WriteJson,
    FromJs,
    FromEvent,
}

/// Type names in the file and the types JSON-valued attributes need, each
/// emitted once.
pub(in crate::engine) struct TypeEmitter {
    items: TokenStream,
    pub(in crate::engine) taken: TypeNames,
    unions: Aliases<UnionMember>,
    objects: Aliases<Field>,
    /// Named enums already emitted.
    pub(in crate::engine) emitted_enums: crate::engine::Seen<String>,
    /// Generated type methods already emitted, including JSON writers and client readers.
    pub(in crate::engine) emitted_methods: crate::engine::Seen<(String, MethodKind)>,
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
    js_numbers: bool,
}

impl WriterRequirements {
    fn with(self, helper: WriterHelper) -> Self {
        match helper {
            WriterHelper::Globals => Self { escaping: Escaping::Globals, ..self },
            WriterHelper::Escaped => Self { escaping: self.escaping.max(Escaping::Text), ..self },
            WriterHelper::JsonString => Self { json_strings: true, ..self },
            WriterHelper::JsNumber => Self { js_numbers: true, ..self },
        }
    }

    fn into_helpers(self) -> impl Iterator<Item = WriterHelper> {
        [
            self.json_strings.then_some(WriterHelper::JsonString),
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

    pub(in crate::engine) fn new(interop: Interop, serde: bool, taken: TypeNames) -> Self {
        Self {
            items: TokenStream::new(),
            taken,
            unions: BTreeMap::new(),
            objects: BTreeMap::new(),
            emitted_enums: crate::engine::Seen::default(),
            emitted_methods: crate::engine::Seen::default(),
            writers: WriterRequirements::default(),
            interop,
            serde,
        }
    }

    pub(in crate::engine) fn claim_method(&mut self, name: String, kind: MethodKind) -> bool {
        crate::engine::record(&mut self.emitted_methods, (name, kind))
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

    /// The Rust type for `shape`; types it needs are named after `base` and
    /// get `write_json`.
    pub(in crate::engine) fn attribute_type(
        &mut self,
        shape: &JsonShape,
        base: &str,
    ) -> TokenStream {
        type_and_reader(
            &mut ShapeContext { emitter: self, writer: JsonWriter::Included },
            shape,
            base,
        )
        .0
    }
}

/// Whether the types a shape needs get `write_json`: attribute values are
/// written as JSON, event details are only read.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::engine) enum JsonWriter {
    Included,
    Omitted,
}

/// Type generation for a JSON shape, including a writer when requested.
pub(in crate::engine) struct ShapeContext<'a> {
    pub(in crate::engine) emitter: &'a mut TypeEmitter,
    pub(in crate::engine) writer: JsonWriter,
}

/// The Rust name for the declared type `name` with `definition`, and
/// whether it is new: identical definitions share one name, different
/// ones under the same name get `2`, `3`.
pub(in crate::engine) fn resolve_alias(
    emitter: &mut TypeEmitter,
    name: &str,
    definition: AliasRef<'_>,
) -> (Ident, bool) {
    match definition {
        AliasRef::Members(members) => {
            intern(&mut emitter.unions, &mut emitter.taken, name, members)
        }
        AliasRef::Object(fields) => intern(&mut emitter.objects, &mut emitter.taken, name, fields),
    }
}

fn intern<T: Ord + Clone>(
    aliases: &mut Aliases<T>,
    taken: &mut TypeNames,
    name: &str,
    definition: &[T],
) -> (Ident, bool) {
    if let Some(id) = aliases.get(name).and_then(|defs| defs.get(definition)) {
        return (id.clone(), false);
    }
    let id = taken.fresh(&pascal(name));
    aliases.entry(name.to_owned()).or_default().entry(definition.to_vec()).or_insert(id.clone());
    (id, true)
}

/// Checks the names that would change if an event used its full base.
pub(in crate::engine) fn detail_name_taken(
    taken: &TypeNames,
    shape: &JsonShape,
    base: &str,
) -> bool {
    let base_taken = || taken.0.taken.contains_key(base);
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
pub(in crate::engine) fn type_and_reader(
    context: &mut ShapeContext<'_>,
    shape: &JsonShape,
    base: &str,
) -> (TokenStream, TokenStream) {
    match shape {
        JsonShape::String => (quote! { String }, quote! { value.as_string()? }),
        JsonShape::Number => (quote! { f64 }, quote! { value.as_f64()? }),
        JsonShape::Boolean => (quote! { bool }, quote! { value.as_bool()? }),
        JsonShape::Array(inner) => {
            let (inner, read) = type_and_reader(context, inner, base);
            (quote! { Vec<#inner> }, read_array(ArraySource::DirectValue, &read))
        }
        JsonShape::Tuple(items) => tuple_type(context, items, base),
        JsonShape::Rest { first, rest } => rest_type(context, first, rest, base),
        JsonShape::Union { name: Some(name), members } => named_union(context, name, members),
        JsonShape::Union { name: None, members } => anonymous_union(context, base, members),
        JsonShape::Object { name: Some(name), fields, dropped } => {
            named_object(context, name, fields, dropped)
        }
        JsonShape::Object { name: None, fields, dropped } => {
            let id = context.emitter.taken.fresh(base);
            new_object(context, &id, fields, dropped)
        }
        JsonShape::Map(inner) => {
            let (inner, read) = type_and_reader(context, inner, &format!("{base}Value"));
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
    let (id, _) = resolve_alias(context.emitter, name, AliasRef::Members(members));
    union_items(context, &id, members)
}

/// An undeclared union, named after `base`.
fn anonymous_union(
    context: &mut ShapeContext<'_>,
    base: &str,
    members: &[UnionMember],
) -> (TokenStream, TokenStream) {
    let id = context.emitter.taken.fresh(base);
    union_items(context, &id, members)
}

/// The enum `id`, its `write_json` and its `from_js`, each added once.
fn union_items(
    context: &mut ShapeContext<'_>,
    id: &Ident,
    members: &[UnionMember],
) -> (TokenStream, TokenStream) {
    let names = std::cell::LazyCell::new(|| variants(members));
    if crate::engine::record(&mut context.emitter.emitted_enums, id.to_string()) {
        let item = named_union_enum(id, members, &names, context.emitter);
        context.emitter.emit_item(item);
    }
    if context.writer == JsonWriter::Included
        && context.emitter.claim_method(id.to_string(), MethodKind::WriteJson)
    {
        let write = union_json(context.emitter, id, members, &names);
        context.emitter.emit_item(write);
    }
    if context.emitter.interop == Interop::ClientReaders
        && context.emitter.claim_method(id.to_string(), MethodKind::FromJs)
    {
        let from_js = union_from_js(context.emitter, id, members, &names);
        context.emitter.emit_item(from_js);
    }
    (quote! { #id }, read_own(id))
}

/// The declared object type `name`, added the first time it appears.
fn named_object(
    context: &mut ShapeContext<'_>,
    name: &str,
    fields: &[Field],
    dropped: &[String],
) -> (TokenStream, TokenStream) {
    let (id, new) = resolve_alias(context.emitter, name, AliasRef::Object(fields));
    if !new {
        return (quote! { #id }, read_own(&id));
    }
    new_object(context, &id, fields, dropped)
}

/// The object type `id`, added to the file.
fn new_object(
    context: &mut ShapeContext<'_>,
    id: &Ident,
    fields: &[Field],
    dropped: &[String],
) -> (TokenStream, TokenStream) {
    let item = object(context, id, fields, dropped);
    context.emitter.emit_item(item);
    (quote! { #id }, read_own(id))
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
            let (ty, read) = type_and_reader(context, item, &tuple_item_base(base, index));
            let at = proc_macro2::Literal::u32_unsuffixed(u32::try_from(index).unwrap_or(u32::MAX));
            let source = quote! { array.get(#at) };
            let read = read_at(&source, &read, *presence);
            match presence {
                Presence::Required => (ty, read),
                Presence::Optional => (quote! { Option<#ty> }, read),
            }
        })
        .unzip();
    let max_len = proc_macro2::Literal::usize_unsuffixed(items.len());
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
    let id = context.emitter.taken.fresh(base);
    let (first_ty, first_read) = type_and_reader(context, first, &format!("{base}First"));
    let (rest_ty, rest_read) = type_and_reader(context, rest, &format!("{base}Rest"));
    if context.emitter.interop == Interop::ClientReaders {
        let first_read_at = read_at(&quote! { array.get(0) }, &first_read, Presence::Required);
        let rest_read = read_array(ArraySource::Iter(quote! { array.iter().skip(1) }), &rest_read);
        context.emitter.emit_item(from_js(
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
    context.emitter.emit_item(quote! {
        #[derive(Debug, Clone, PartialEq)]
        pub struct #id {
            pub first: #first_ty,
            pub rest: Vec<#rest_ty>,
        }
    });
    if context.writer == JsonWriter::Included {
        let write_first = json_write_tokens(context.emitter, first, &format_ident!("value"));
        let write_rest = json_write_tokens(context.emitter, rest, &format_ident!("value"));
        context.emitter.emit_item(quote! {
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

fn one_or_many_type(
    context: &mut ShapeContext<'_>,
    inner: &JsonShape,
    base: &str,
) -> (TokenStream, TokenStream) {
    let id = context.emitter.taken.fresh(base);
    let (item, read) = type_and_reader(context, inner, &format!("{base}Item"));
    if context.emitter.interop == Interop::ClientReaders {
        let many = read_array(ArraySource::Iter(quote! { array.iter() }), &read);
        context.emitter.emit_item(from_js(
            &id,
            &quote! {
                if let Some(array) = wasm_bindgen::JsCast::dyn_ref::<js_sys::Array>(value) {
                    return Some(Self::Many(#many));
                }
                Some(Self::One(#read))
            },
        ));
    }
    if context.writer == JsonWriter::Omitted {
        context.emitter.emit_item(quote! {
            #[derive(Debug, Clone, PartialEq)]
            pub enum #id {
                One(#item),
                Many(Vec<#item>),
            }
        });
        return (quote! { #id }, read_own(&id));
    }
    let one = json_write_tokens(context.emitter, inner, &format_ident!("value"));
    let many = json_write_tokens(
        context.emitter,
        &JsonShape::Array(Box::new(inner.clone())),
        &format_ident!("value"),
    );
    context.emitter.emit_item(quote! {
        #[derive(Debug, Clone, PartialEq)]
        pub enum #id {
            One(#item),
            Many(Vec<#item>),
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

fn object(
    context: &mut ShapeContext<'_>,
    id: &Ident,
    fields: &[Field],
    dropped: &[String],
) -> TokenStream {
    let doc = (!dropped.is_empty()).then(|| {
        let names = dropped
            .iter()
            .map(|name| format!("`{}`", code_text(name)))
            .collect::<Vec<_>>()
            .join(", ");
        let doc = format!(" Leaves out the function members {names}: they only exist in JS.");
        quote! { #[doc = #doc] }
    });
    let mut taken = Names::default();
    let (reads, defs, writes): (Vec<_>, Vec<_>, TokenStream) = fields
        .iter()
        .map(|field| {
            let name = field_ident(&taken.fresh(&field_base(&field.name)));
            let (read, def, write) = object_field(context, id, field, &name);
            (read, def, write.unwrap_or_default())
        })
        .collect();
    let from_js = (context.emitter.interop == Interop::ClientReaders).then(|| {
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
    if context.writer == JsonWriter::Omitted {
        return quote! {
            #doc
            #[derive(Debug, Clone, PartialEq)]
            pub struct #id {
                #(#defs)*
            }

            #from_js
        };
    }
    quote! {

        #doc
        #[derive(Debug, Clone, PartialEq)]
        pub struct #id {
            #(#defs)*
        }

        impl #id {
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
    format!("{base}{}", pascal(&field.name))
}

/// The read, the declaration and the `write_json` entry of `field` of the
/// object `id`, under the field name `name`.
fn object_field(
    context: &mut ShapeContext<'_>,
    id: &Ident,
    field: &Field,
    name: &Ident,
) -> (TokenStream, TokenStream, Option<TokenStream>) {
    let (ty, read) = type_and_reader(context, &field.shape, &object_field_base(id, field));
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
    let entry = (context.writer == JsonWriter::Included).then(|| {
        let key = format!("{}:", json_string(&field.name));
        let write = json_write_tokens(context.emitter, &field.shape, &format_ident!("value"));
        let body = quote! {
            if out.len() > start { out.push(','); }
            out.push_str(#key);
            #write
        };
        match field.presence {
            Presence::Required => quote! { { let value = &self.#name; #body } },
            Presence::Optional => quote! { if let Some(value) = &self.#name { #body } },
        }
    });
    (read, def, entry)
}

/// `write_json` for a union enum made by [`named_union_enum`].
fn union_json(
    emitter: &mut TypeEmitter,
    id: &Ident,
    members: &[UnionMember],
    variants: &[Ident],
) -> TokenStream {
    let literal = members.iter().all(|member| member.literal_text().is_some());
    let arms: Vec<TokenStream> = members
        .iter()
        .zip(variants)
        .map(|(member, v)| match member {
            UnionMember::StringLiteral { value, .. } => {
                let text = json_string(value);
                quote! { Self::#v => out.push_str(#text), }
            }
            UnionMember::NumberLiteral { text, .. } => {
                quote! { Self::#v => out.push_str(#text), }
            }
            UnionMember::String => {
                let write = json_write_tokens(emitter, &JsonShape::String, &format_ident!("value"));
                quote! { Self::#v(value) => { #write } }
            }
            UnionMember::Number => {
                let write = json_write_tokens(emitter, &JsonShape::Number, &format_ident!("value"));
                quote! { Self::#v(value) => { #write } }
            }
            UnionMember::Boolean => {
                let write =
                    json_write_tokens(emitter, &JsonShape::Boolean, &format_ident!("value"));
                quote! { Self::#v(value) => { #write } }
            }
        })
        .collect();
    let other = literal.then(|| other_arm(emitter, variants, members));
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

/// The `write_json` arm of the open variant of a literal union.
fn other_arm(
    emitter: &mut TypeEmitter,
    variants: &[Ident],
    members: &[UnionMember],
) -> TokenStream {
    let other = other_variant(variants);
    let string = members.iter().any(|member| matches!(member, UnionMember::StringLiteral { .. }));
    let write = if string {
        json_write_tokens(emitter, &JsonShape::String, &format_ident!("value"))
    } else {
        quote! { out.push_str(value); }
    };
    quote! { Self::#other(value) => { #write } }
}

/// Statements appending the reference `value` of `shape` as JSON to `out`.
pub(in crate::engine) fn json_write_tokens(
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
            let inner = json_write_tokens(emitter, inner, &item);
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
            let inner = json_write_tokens(emitter, inner, &item);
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

/// [`json_write_tokens`] for the tuple `value` of `items`.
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
            let write = json_write_tokens(emitter, item, &part);
            let position = proc_macro2::Literal::usize_unsuffixed(index);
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

/// `value` as a JSON string literal.
/// `pub fn from_js` on the type `id`, `body` reading `value`.
pub(in crate::engine) fn from_js(id: &Ident, body: &TokenStream) -> TokenStream {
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

/// [`type_and_reader`]'s read of a type of the file.
pub(in crate::engine) fn read_own(id: &Ident) -> TokenStream {
    quote! { #id::from_js(value)? }
}

/// `read` of the value `source`, or of `Some` of it when optional: `None`
/// for undefined or null.
pub(in crate::engine) fn read_at(
    source: &TokenStream,
    read: &TokenStream,
    presence: Presence,
) -> TokenStream {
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
pub(in crate::engine) enum ArraySource {
    DirectValue,
    Iter(TokenStream),
}

/// The `Vec` read item by item with `read` from `source`.
pub(in crate::engine) fn read_array(source: ArraySource, read: &TokenStream) -> TokenStream {
    let items = match source {
        ArraySource::DirectValue => {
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
    let tokens: Vec<proc_macro2::TokenTree> = read.clone().into_iter().collect();
    match tokens.split_last() {
        Some((proc_macro2::TokenTree::Punct(p), init)) if p.as_char() == '?' => {
            init.iter().cloned().collect()
        }
        _ => quote! { Some(#read) },
    }
}

/// `from_js` for a union enum made by [`named_union_enum`]: literals match the raw
/// value, open members take any value of their type.
fn union_from_js(
    emitter: &mut TypeEmitter,
    id: &Ident,
    members: &[UnionMember],
    variants: &[Ident],
) -> TokenStream {
    let literal = members.iter().all(|member| member.literal_text().is_some());
    let number_literal =
        members.iter().any(|member| matches!(member, UnionMember::NumberLiteral { .. }));
    if literal || number_literal {
        emitter.require_writer(WriterHelper::JsNumber);
    }
    let (literals, open): (Vec<_>, Vec<_>) =
        members.iter().zip(variants).partition(|(member, _)| {
            matches!(member, UnionMember::StringLiteral { .. } | UnionMember::NumberLiteral { .. })
        });
    let checks = literals.into_iter().chain(open).map(|(member, v)| match member {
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
    let other = literal.then(|| {
        let other = other_variant(variants);
        quote! {
            if let Some(text) = value.as_string().or_else(|| value.as_f64().map(js_number)) {
                return Some(Self::#other(text));
            }
        }
    });
    from_js(id, &quote! { #(#checks)* #other None })
}

/// `value` as a JSON string literal.
pub(in crate::engine) fn json_string(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

#[cfg(test)]
#[cfg(feature = "pretty")]
mod tests {
    use rstest::rstest;

    use crate::engine::json::{
        BackendOutput, Field, Interop, JsonShape, JsonWriter, Presence, ShapeContext, TokenStream,
        TypeEmitter, TypeNames, UnionMember, WriterHelper, named_union, quote,
    };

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
        let mut context = ShapeContext { emitter: &mut emitter, writer: JsonWriter::Included };
        drop(named_union(&mut context, "Choice", &members));
        let source = prettyplease::unparse(&syn::parse2(emitter.items).unwrap());
        let (_, reader_after_literal) = source.split_once("return Some(Self::String2);").unwrap();
        assert!(reader_after_literal.contains("return Some(Self::String(text));"));
    }
}

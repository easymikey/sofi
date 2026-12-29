//! Rust types for event details and JSON writers for typed attributes.

use core::cell::LazyCell;
use std::collections::BTreeMap;

use proc_macro2::{Ident, Literal, TokenStream};
use quote::{TokenStreamExt as _, format_ident, quote};

use crate::{
    engine::{
        Seen, WriterHelper, WriterHelpers, docs,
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
        #[allow(dead_code)]
        fn js_number(value: f64) -> String {
            let mut out = String::new();
            let _ = write_js_number(&mut out, value);
            out
        }

        #[allow(dead_code)]
        fn write_js_number(f: &mut impl core::fmt::Write, value: f64) -> core::fmt::Result {
            let magnitude = value.abs();
            if value.is_nan() {
                f.write_str("NaN")
            } else if value.is_infinite() {
                f.write_str(if value > 0.0 { "Infinity" } else { "-Infinity" })
            } else if magnitude <= 0.0 {
                f.write_str("0")
            } else if magnitude < 1e-6 {
                write!(f, "{value:e}")
            } else if magnitude >= 1e21 {
                // Rust omits the plus sign on positive exponents.
                struct SignedExponent<'a, W>(&'a mut W);
                impl<W: core::fmt::Write> core::fmt::Write for SignedExponent<'_, W> {
                    fn write_str(&mut self, text: &str) -> core::fmt::Result {
                        if let Some((mantissa, exponent)) = text.split_once('e') {
                            self.0.write_str(mantissa)?;
                            self.0.write_str("e+")?;
                            self.0.write_str(exponent)
                        } else {
                            self.0.write_str(text)
                        }
                    }
                }
                core::fmt::Write::write_fmt(&mut SignedExponent(f), format_args!("{value:e}"))
            } else {
                write!(f, "{value}")
            }
        }
    }
}

/// Recognizes one JSON number without rounding, normalizing or limiting its range.
pub(in crate::engine) fn number_check() -> TokenStream {
    quote! {
        #[allow(dead_code)]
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

/// Raw declaration name, then exact definition in source order.
type Aliases<T> = BTreeMap<String, BTreeMap<Vec<T>, Ident>>;

/// Type names in the file and the types JSON-valued attributes need, each
/// emitted once.
pub(in crate::engine) struct TypeEmitter {
    pub(in crate::engine) items: TokenStream,
    pub(in crate::engine) names: TypeNames,
    unions: Aliases<UnionMember>,
    objects: Aliases<Field>,
    /// Named enums already emitted.
    emitted_enums: Seen<String>,
    emitted_writers: Seen<String>,
    pub(in crate::engine) writers: WriterHelpers,
}

impl TypeEmitter {
    pub(in crate::engine) fn require_writer(&mut self, helper: WriterHelper) {
        self.writers.insert(helper);
    }

    pub(in crate::engine) fn new(names: TypeNames) -> Self {
        Self {
            items: TokenStream::new(),
            names,
            unions: BTreeMap::new(),
            objects: BTreeMap::new(),
            emitted_enums: Seen::default(),
            emitted_writers: Seen::default(),
            writers: WriterHelpers::default(),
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

    /// Emit directly into the file's type section in discovery order.
    pub(in crate::engine) fn emit_item(&mut self, item: TokenStream) {
        self.items.append_all([item]);
    }

    /// Emits the event detail type without an attribute writer.
    pub(in crate::engine) fn detail_type(&mut self, shape: &JsonShape, base: &str) -> TokenStream {
        project(&mut ShapeContext { emitter: self, writer: Writer::Omitted }, shape, base)
    }

    /// The Rust type for `shape`; types it needs are named after `base` and
    /// get `write_json`.
    pub(in crate::engine) fn attribute_type(
        &mut self,
        shape: &JsonShape,
        base: &str,
    ) -> TokenStream {
        project(&mut ShapeContext { emitter: self, writer: Writer::Included }, shape, base)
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
        |field: &Field| detail_name_taken(taken, &field.shape, &object_field_base(&base, field));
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

fn project(context: &mut ShapeContext<'_>, shape: &JsonShape, base: &str) -> TokenStream {
    match shape {
        JsonShape::String => quote! { String },
        JsonShape::Number => quote! { f64 },
        JsonShape::Boolean => quote! { bool },
        JsonShape::Array(inner) => {
            let inner = project(context, inner, base);
            quote! { Vec<#inner> }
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
            let inner = project(context, inner, &format!("{base}Value"));
            quote! { std::collections::BTreeMap<String, #inner> }
        }
        JsonShape::OneOrMany(inner) => one_or_many_type(context, inner, base),
    }
}

fn named_union(context: &mut ShapeContext<'_>, name: &str, members: &[UnionMember]) -> TokenStream {
    let type_name = context.emitter.union_alias(name, members).into_ident();
    union_items(context, &type_name, members)
}

/// An undeclared union, named after `base`.
fn anonymous_union(
    context: &mut ShapeContext<'_>,
    base: &str,
    members: &[UnionMember],
) -> TokenStream {
    let type_name = context.emitter.names.fresh(base);
    union_items(context, &type_name, members)
}

/// Adds the union and its JSON writer at most once each.
fn union_items(
    context: &mut ShapeContext<'_>,
    type_name: &Ident,
    members: &[UnionMember],
) -> TokenStream {
    let variants = LazyCell::new(|| union::variants(members));
    if context.emitter.claim_enum(type_name) {
        let item = union::declaration(type_name, members, &variants, context.emitter);
        context.emitter.emit_item(item);
    }
    if context.writer == Writer::Included
        && record(&mut context.emitter.emitted_writers, type_name.to_string())
    {
        let write = union_writer(context.emitter, type_name, members, &variants);
        context.emitter.emit_item(write);
    }
    quote! { #type_name }
}

/// The declared object type `name`, added the first time it appears.
fn named_object(
    context: &mut ShapeContext<'_>,
    name: &str,
    fields: &[Field],
    dropped: &[String],
) -> TokenStream {
    let type_name =
        match intern(&mut context.emitter.objects, &mut context.emitter.names, name, fields) {
            Interned::Existing(type_name) => {
                return quote! { #type_name };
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
) -> TokenStream {
    let item = object(context, type_name, fields, dropped);
    context.emitter.emit_item(item);
    quote! { #type_name }
}

fn tuple_item_base(base: &str, index: usize) -> String {
    format!("{base}{}", index + 1)
}

fn tuple_type(
    context: &mut ShapeContext<'_>,
    items: &[(JsonShape, Presence)],
    base: &str,
) -> TokenStream {
    let items = items.iter().enumerate().map(|(index, (item, presence))| {
        let ty = project(context, item, &tuple_item_base(base, index));
        match presence {
            Presence::Required => ty,
            Presence::Optional => quote! { Option<#ty> },
        }
    });
    quote! { (#(#items,)*) }
}

fn rest_type(
    context: &mut ShapeContext<'_>,
    first: &JsonShape,
    rest: &JsonShape,
    base: &str,
) -> TokenStream {
    let type_name = context.emitter.names.fresh(base);
    let first_ty = project(context, first, &format!("{base}First"));
    let rest_ty = project(context, rest, &format!("{base}Rest"));
    context.emitter.emit_item(quote! {
        #[derive(Debug, Clone, PartialEq)]
        #[allow(dead_code)]
        pub struct #type_name {
            pub first: #first_ty,
            pub rest: Vec<#rest_ty>,
        }
    });
    if context.writer == Writer::Included {
        let write_first = write(context.emitter, first, &format_ident!("value"));
        let write_rest = write(context.emitter, rest, &format_ident!("value"));
        context.emitter.emit_item(quote! {
            #[allow(dead_code)]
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
    quote! { #type_name }
}

fn one_or_many_type(context: &mut ShapeContext<'_>, inner: &JsonShape, base: &str) -> TokenStream {
    let type_name = context.emitter.names.fresh(base);
    let item = project(context, inner, &format!("{base}Item"));
    if context.writer == Writer::Omitted {
        context.emitter.emit_item(quote! {
            #[derive(Debug, Clone, PartialEq)]
            #[allow(dead_code)]
            pub enum #type_name {
                One(#item),
                Many(Vec<#item>),
            }
        });
        return quote! { #type_name };
    }
    let one = write(context.emitter, inner, &format_ident!("value"));
    let many =
        write(context.emitter, &JsonShape::Array(Box::new(inner.clone())), &format_ident!("value"));
    context.emitter.emit_item(quote! {
        #[derive(Debug, Clone, PartialEq)]
        #[allow(dead_code)]
        pub enum #type_name {
            One(#item),
            Many(Vec<#item>),
        }

        #[allow(dead_code)]
        impl #type_name {
            fn write_json(&self, out: &mut String) {
                match self {
                    Self::One(value) => { #one }
                    Self::Many(value) => { #many }
                }
            }
        }
    });
    quote! { #type_name }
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
    let (defs, writes): (Vec<_>, TokenStream) = fields
        .iter()
        .map(|field| {
            let name = taken.fresh_field(&ident::snake(&field.name));
            let (def, write) = object_field(context, type_name, field, &name);
            (def, write.unwrap_or_default())
        })
        .collect();
    if context.writer == Writer::Omitted {
        return quote! {
            #doc
            #[derive(Debug, Clone, PartialEq)]
            #[allow(dead_code)]
            pub struct #type_name {
                #(#defs)*
            }
        };
    }
    quote! {

        #doc
        #[derive(Debug, Clone, PartialEq)]
        #[allow(dead_code)]
        pub struct #type_name {
            #(#defs)*
        }

        #[allow(dead_code)]
        impl #type_name {
            fn write_json(&self, out: &mut String) {
                out.push('{');
                let start = out.len();
                #writes
                out.push('}');
            }
        }
    }
}

fn object_field_base(base: &dyn std::fmt::Display, field: &Field) -> String {
    format!("{base}{}", ident::pascal(&field.name))
}

/// Declares a field and emits its optional `write_json` entry.
fn object_field(
    context: &mut ShapeContext<'_>,
    type_name: &Ident,
    field: &Field,
    name: &Ident,
) -> (TokenStream, Option<TokenStream>) {
    let ty = project(context, &field.shape, &object_field_base(type_name, field));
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
    (def, entry)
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
        #[allow(dead_code)]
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
                    let _ = self::write_js_number(out, number);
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

/// `value` as a JSON string literal.
fn string_literal(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use quote::format_ident;
    use rstest::rstest;

    use crate::{
        engine::{
            WriterHelper,
            ident::TypeNames,
            json::{TypeEmitter, write},
        },
        ir::{Field, JsonShape, Presence, UnionMember},
    };

    fn helpers(shape: &JsonShape) -> BTreeSet<WriterHelper> {
        let mut emitter = TypeEmitter::new(TypeNames::default());
        let _tokens = write(&mut emitter, shape, &format_ident!("value"));
        emitter.writers.iter().collect()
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
        let mut emitter = TypeEmitter::new(TypeNames::default());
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
}

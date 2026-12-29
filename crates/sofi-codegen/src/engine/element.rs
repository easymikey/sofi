//! Element codes, the element struct, its properties, events and setters.

use std::collections::BTreeMap;

use proc_macro2::{Ident, TokenStream};
use quote::{format_ident, quote};
use sofi_types::codegen::Diagnostic;

use crate::{
    MaudVersion,
    engine::{
        WriterHelper,
        content::SlotTypes,
        css, docs,
        global_attributes::{self, SSR_RESERVED_METHODS},
        ident::{self, Names, TypeNames},
        json::{self, TypeEmitter},
        plan::SetterNames,
        union,
    },
    ir::{Attribute, AttributeFormat, Detail, Element, Event, JsonShape, Slot, ValueKind},
};

struct FieldCode<'a> {
    ident: &'a Ident,
    ty: &'a TokenStream,
    attribute: &'a Attribute,
}

/// Dispatch names remain available even for untyped event details.
pub(in crate::engine) fn events(
    element: &Element,
    name: &Ident,
    enum_name: Option<&Ident>,
    emitter: &mut TypeEmitter,
) -> TokenStream {
    let Some(enum_name) = enum_name else { return TokenStream::new() };
    let prefix = element.tag.as_str().split_inclusive('-').next().unwrap_or_default();
    let mut constants = Names::default();
    let (items, definitions): (Vec<_>, Vec<_>) = element
        .events
        .iter()
        .map(|event| {
            let value = event.name.as_str();
            let base = format!("EVENT_{}", ident::snake(value).to_ascii_uppercase());
            let key = format_ident!("{}", constants.fresh(&base));
            let description = docs::description(event.description.as_deref());
            let detail = detail_doc(event, name, prefix, emitter);
            let definition = quote! {
                #description
                #detail
                pub const #key: &'static str = #value;
            };
            ((value, Some(detail)), definition)
        })
        .unzip();
    let doc = format!(" Events of [`{name}`].");
    let enum_code = css::name_enum(enum_name, &doc, " The event name as dispatched.", &items);
    quote! {
        #[allow(dead_code, deprecated)]
        impl #name { #(#definitions)* }
        #enum_code
    }
}

fn detail_doc(
    event: &Event,
    builder: &Ident,
    prefix: &str,
    emitter: &mut TypeEmitter,
) -> TokenStream {
    let Detail::Mapped(shape) = &event.detail else {
        return TokenStream::new();
    };
    let base = format!("{builder}{}Detail", ident::pascal(&event.name));
    let short = event
        .name
        .strip_prefix(prefix)
        .map(|suffix| format!("{builder}{}Detail", ident::pascal(suffix)))
        .filter(|name| {
            !emitter.names.contains(name) && !json::detail_name_taken(&emitter.names, shape, name)
        });
    let ty = emitter.detail_type(shape, short.as_deref().unwrap_or(&base));
    let ty = ty.to_string().replace(' ', "");
    let doc = if matches!(shape, JsonShape::Tuple(_)) {
        format!(" Detail: `{ty}`.")
    } else {
        format!(" Detail: [`{ty}`].")
    };
    quote! { #[doc = #doc] }
}

/// An element with its Rust names: its struct and the enum of each
/// attribute that has one; `slotted` is set when named slots take elements.
#[derive(Clone, Copy)]
pub(in crate::engine) struct NamedElement<'a> {
    pub(in crate::engine) element: &'a Element,
    pub(in crate::engine) name: &'a Ident,
    pub(in crate::engine) attribute_enums: &'a [Option<Ident>],
    pub(in crate::engine) slotted: Option<&'a SlotTypes>,
    pub(in crate::engine) setters: &'a SetterNames,
    pub(in crate::engine) event_enum: Option<&'a Ident>,
}

pub(in crate::engine) fn emit<'a>(
    NamedElement {
        element,
        name,
        attribute_enums,
        slotted,
        setters: setter_names,
        event_enum,
    }: NamedElement<'a>,
    emitter: &mut TypeEmitter,
    version: MaudVersion,
) -> (Vec<TokenStream>, TokenStream, ElementFields<'a>) {
    let has_default = element.slots.iter().any(|slot| matches!(slot, Slot::Default));
    let event_reserved: &[&str] =
        if element.events.is_empty() { &[] } else { &["hx_trigger", "hx_trigger_with"] };
    let mut reserved = Names::default();
    if has_default {
        reserved.fresh("children");
    }
    reserved.reserve_bases(&SSR_RESERVED_METHODS);
    reserved.reserve_bases(event_reserved);
    let (reserved_names, field_idents) = reserved
        .allocate(&element.attributes, |names, attribute| {
            names.fresh_field(&ident::snake(&attribute.name))
        });
    let enum_items = attribute_unions(element, attribute_enums, emitter);
    let attribute_types: Vec<TokenStream> = element
        .attributes
        .iter()
        .zip(attribute_enums)
        .map(|(attribute, id)| attribute_type(name, attribute, id.as_ref(), emitter))
        .collect();
    let (taken, slot_setters) = ssr_slot_setters(element, reserved_names, slotted, version);
    let hx_triggers = event_enum.filter(|_| !element.events.is_empty()).map(hx_trigger_methods);
    let globals = global_attributes::ssr_setters(element, name, &setter_names.opt_str, &taken);
    let view = ElementFields {
        element,
        struct_name: name,
        field_idents,
        attribute_enums,
        has_default,
        global_schema: globals.schema,
    };
    let setters = element.attributes.iter().zip(&view.field_idents).zip(&attribute_types).map(
        |((attribute, ident), ty)| {
            ssr_setter(FieldCode { ident, ty, attribute }, setter_names, emitter)
        },
    );
    let children_setters = has_default.then(|| ssr_children_setter(version));
    let global_setters = globals.setters;
    let (open, close) = (format!("<{}", element.tag), format!("</{}>", element.tag));
    let render = crate::maud::element_items(name, &close, version);
    let slottable = slotted.map(|kit| ssr_slottable(kit, name, open.len()));
    let (doc, deprecated) =
        (docs::element(element), docs::deprecation(element.deprecated.as_ref()));
    let buf_ty = &setter_names.buf;
    let item = quote! {
        #doc #deprecated
        #[derive(Debug, Clone, Default, PartialEq, Eq)]
        #[must_use]
        #[allow(dead_code)]
        pub struct #name(#buf_ty);
        #[allow(dead_code, deprecated)]
        impl #name {
            #[doc = " An element with no attribute set; equals `Default`."]
            pub fn new() -> Self { <Self as Default>::default() }
            fn write_open(&self, f: &mut (impl ::core::fmt::Write + ?Sized)) -> ::core::fmt::Result {
                self.0.write_open(f, #open)
            }
            fn write_html(&self, f: &mut (impl ::core::fmt::Write + ?Sized)) -> ::core::fmt::Result {
                self.write_open(f)?;
                f.write_str(&self.0.children)?;
                f.write_str(<Self as __SofiElement>::__SOFI_CLOSE)
            }
            #(#setters)*
            #hx_triggers
            #children_setters
            #(#slot_setters)*
        }
        #global_setters
        #slottable
        #render
        #[allow(deprecated)]
        impl core::fmt::Display for #name {
            fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
                self.write_html(f)
            }
        }
    };
    (enum_items, item, view)
}

fn hx_trigger_methods(event_enum: &Ident) -> TokenStream {
    quote! {
        #[doc = " Sets `hx-trigger` to `event`."]
        pub fn hx_trigger(self, event: #event_enum) -> Self {
            let mut this = self;
            this.0.set_text("hx-trigger", event.as_str().to_owned());
            this
        }

        #[doc = " Sets `hx-trigger` to `event` with HTMX modifiers (e.g. `\"changed delay:300ms\"`)."]
        pub fn hx_trigger_with(self, event: #event_enum, modifiers: &str) -> Self {
            let mut this = self;
            let modifiers = modifiers.trim();
            let value = if modifiers.is_empty() {
                event.as_str().to_owned()
            } else {
                format!("{} {modifiers}", event.as_str())
            };
            this.0.set_text("hx-trigger", value);
            this
        }
    }
}

// A setter named `this` must not shadow its argument with the mutable receiver.
fn ssr_parameter(method: &Ident) -> Ident {
    if method == "this" { format_ident!("value") } else { method.clone() }
}

fn ssr_setter(
    FieldCode { ident: method, ty: base, attribute }: FieldCode<'_>,
    names: &SetterNames,
    emitter: &mut TypeEmitter,
) -> TokenStream {
    let field = ssr_parameter(method);
    let doc = docs::description(attribute.description.as_deref());
    let deprecated = docs::deprecation(attribute.deprecated.as_ref());
    let attr_name = &attribute.name;
    let opt_str_ty = &names.opt_str;
    let opt_num_ty = &names.opt_num;
    let (ty, body) = match attribute.ty.kind.markup_format() {
        AttributeFormat::Flag => (
            quote! { impl Into<Option<bool>> },
            quote! {
                if let Some(value) = #field.into() {
                    this.0.set_flag(#attr_name, value);
                }
            },
        ),
        AttributeFormat::Text if attr_name == "class" => (
            quote! { impl #opt_str_ty },
            quote! {
                if let Some(value) = #field.as_opt_cow() {
                    this.0.add_class(&value);
                }
            },
        ),
        AttributeFormat::Text => (
            quote! { impl #opt_str_ty },
            quote! {
                if let Some(value) = #field.into_opt_string() {
                    this.0.set_text(#attr_name, value);
                }
            },
        ),
        AttributeFormat::Number => {
            emitter.require_writer(WriterHelper::JsNumber);
            (
                quote! { impl #opt_num_ty },
                quote! {
                    if let Some(value) = #field.into_opt_f64() {
                        this.0.set_num(#attr_name, value);
                    }
                },
            )
        }
        AttributeFormat::Json(shape) => {
            let write = json::write(emitter, shape, &format_ident!("value"));
            (
                quote! { impl Into<Option<#base>> },
                quote! {
                    if let Some(raw) = #field.into() {
                        let value = &raw;
                        let mut buf = String::new();
                        {
                            let out = &mut buf;
                            #write
                        }
                        this.0.set_text(#attr_name, buf);
                    }
                },
            )
        }
        AttributeFormat::Open => (
            quote! { impl Into<Option<#base>> },
            quote! {
                if let Some(value) = #field.into() {
                    this.0.set_display(#attr_name, &value);
                }
            },
        ),
        AttributeFormat::Literals => (
            quote! { impl Into<Option<#base>> },
            quote! {
                if let Some(value) = #field.into() {
                    this.0.set_text(#attr_name, value.as_str().to_owned());
                }
            },
        ),
    };
    quote! {
        #doc
        #deprecated
        pub fn #method(self, #field: #ty) -> Self {
            let mut this = self;
            #body
            this
        }
    }
}

fn ssr_children_setter(version: MaudVersion) -> TokenStream {
    let (bound, render) = match version {
        MaudVersion::V028 => (
            quote!(::maud::ToHtml),
            quote! { this.0.children = ::maud::ToHtml::to_html(&children).into_string(); },
        ),
        MaudVersion::V027 => (
            quote!(::maud::Render),
            quote! {
                this.0.children.clear();
                ::maud::Render::render_to(&children, &mut this.0.children);
            },
        ),
    };
    quote! {
        #[doc = " Sets the default slot."]
        pub fn children(self, children: impl #bound) -> Self {
            let mut this = self;
            #render
            this
        }
    }
}

// A validated MarkupName excludes quotes and angle brackets, but `&` can
// still start a character reference. Keep the unescaped name for slot keys.
fn slot_markup(slot: &str) -> (String, String) {
    let attribute = format!(r#"slot="{}""#, slot.replace('&', "&amp;"));
    let span = format!(r#"<span {attribute} style="display:contents">"#);
    (attribute, span)
}

fn slot_renderer(markup_id: &Ident, version: MaudVersion) -> (TokenStream, TokenStream) {
    match version {
        MaudVersion::V028 => (
            quote!(::maud::ToHtml),
            quote! { html.push_str(&::maud::ToHtml::to_html(&#markup_id).into_string()); },
        ),
        MaudVersion::V027 => {
            (quote!(::maud::Render), quote! { ::maud::Render::render_to(&#markup_id, &mut html); })
        }
    }
}

fn ssr_slot_setters(
    element: &Element,
    names: Names,
    slotted: Option<&SlotTypes>,
    version: MaudVersion,
) -> (Names, Vec<TokenStream>) {
    let slots = element.named_slots().collect::<Vec<_>>();
    let (names, idents) = names.allocate(&slots, |taken, (slot, _)| ident::slot_name(taken, slot));
    let Some(kit) = slotted else {
        return (names, Vec::new());
    };
    let (names, markups) =
        names.allocate(&idents, |taken, field| taken.fresh(&format!("{field}_markup")));
    let SlotTypes { slotted: slotted_ty, into, .. } = kit;
    let setters = slots
        .iter()
        .zip(idents.iter().zip(&markups))
        .map(|((slot, description), (field, markup))| {
            let (field_id, markup_id) = (ident::field(field), ident::field(markup));
            let argument = ssr_parameter(&field_id);
            let (bound, render) = slot_renderer(&markup_id, version);
            let slot_doc = docs::description(*description);
            let (attribute, span) = slot_markup(slot);
            let element_note = format!(
                " Takes a generated element, or an array or a `Vec` of them, each written with \
                 `{attribute}` on its root tag and no wrapper. An empty array or `Vec` leaves \
                 the slot unset. Free content goes through `{markup}`."
            );
            let markup_note = format!(
                " Takes free content, written inside `{span}`. A generated element goes through \
                 `{field}` and carries the slot itself."
            );
            quote! {
                #slot_doc
                #[doc = #element_note]
                pub fn #field_id(self, #argument: impl #into) -> Self {
                    let mut this = self;
                    let html = match #argument.into_slotted::<()>(#slot) {
                        Some(#slotted_ty::Element(html)) => Some(html),
                        Some(#slotted_ty::Markup(())) | None => None,
                    };
                    this.0.set_slot(#slot, html);
                    this
                }

                #slot_doc
                #[doc = #markup_note]
                pub fn #markup_id(self, #markup_id: impl #bound) -> Self {
                    let mut this = self;
                    let mut html = #span.to_owned();
                    #render
                    let _ = core::fmt::Write::write_str(&mut html, "</span>");
                    this.0.set_slot(#slot, Some(html));
                    this
                }
            }
        })
        .collect();
    (names, setters)
}

fn ssr_slottable(
    SlotTypes { element: marker, .. }: &SlotTypes,
    name: &Ident,
    open: usize,
) -> TokenStream {
    quote! {
        #[allow(deprecated)]
        impl #marker for #name {
            const OPEN: usize = #open;

            fn clear_slot(&mut self) {
                self.0.remove("slot");
            }
        }
    }
}

/// The enums of the union attributes of `element`; `enums` names them.
fn attribute_unions(
    element: &Element,
    enums: &[Option<Ident>],
    emitter: &mut TypeEmitter,
) -> Vec<TokenStream> {
    element
        .attributes
        .iter()
        .zip(enums)
        .filter_map(|(attribute, id)| match (&attribute.ty.kind, id) {
            (ValueKind::Union(members), Some(id)) => {
                Some(union::attribute(id, attribute.description.as_deref(), members, emitter))
            }
            _ => None,
        })
        .collect()
}

pub(crate) struct ElementFields<'a> {
    pub(crate) element: &'a Element,
    pub(crate) struct_name: &'a Ident,
    pub(crate) field_idents: Vec<Ident>,
    pub(crate) attribute_enums: &'a [Option<Ident>],
    pub(crate) has_default: bool,
    pub(crate) global_schema: TokenStream,
}

/// The Rust type of `attribute` of the struct `element` without `Option`;
/// `ty` is its enum when it has one.
fn attribute_type(
    element: &Ident,
    attribute: &Attribute,
    ty: Option<&Ident>,
    emitter: &mut TypeEmitter,
) -> TokenStream {
    match (&attribute.ty.kind, ty) {
        (ValueKind::Union(_) | ValueKind::Alias { .. }, Some(ty)) => {
            quote! { #ty }
        }
        (ValueKind::Json(shape), _) => {
            emitter.attribute_type(shape, &format!("{element}{}", ident::pascal(&attribute.name)))
        }
        (ValueKind::Number, _) => quote! { f64 },
        (ValueKind::Boolean, _) => quote! { bool },
        (
            ValueKind::String
            | ValueKind::JsOnly(_)
            | ValueKind::Unknown(_)
            | ValueKind::Union(_)
            | ValueKind::Alias { .. },
            _,
        ) => {
            quote! { String }
        }
    }
}

pub(in crate::engine) fn struct_names(
    elements: &[Element],
    taken: &mut TypeNames,
    prefix: Option<&str>,
) -> (Vec<Ident>, Vec<Diagnostic>) {
    if elements.iter().flat_map(|el| &el.slots).any(|slot| matches!(slot, Slot::Named { .. })) {
        taken.fresh("Sized");
    }
    let full: Vec<_> =
        elements.iter().map(|el| taken.fresh(&ident::pascal(el.tag.as_str()))).collect();
    let Some(prefix) = prefix.filter(|prefix| !prefix.is_empty()) else {
        return (full, Vec::new());
    };
    let short: Vec<_> =
        elements.iter().map(|el| el.tag.as_str().strip_prefix(prefix).map(short_name)).collect();
    // Count every candidate first so normalized spellings collide independent of manifest order.
    let counts = short.iter().flatten().fold(BTreeMap::new(), |mut counts, name| {
        *counts.entry(name.clone()).or_insert(0_usize) += 1;
        counts
    });
    let scope = &mut PrefixNames { counts, taken };
    let (names, diagnostics): (Vec<_>, Vec<_>) = full
        .into_iter()
        .zip(short)
        .zip(elements)
        .map(|((full, short), element)| allocate(scope, element, full, short))
        .unzip();
    (names, diagnostics.into_iter().flatten().collect())
}

/// The short names requested by this manifest and the types already in scope.
struct PrefixNames<'a> {
    counts: BTreeMap<String, usize>,
    taken: &'a mut TypeNames,
}

fn allocate(
    scope: &mut PrefixNames<'_>,
    element: &Element,
    full: Ident,
    short: Option<String>,
) -> (Ident, Option<Diagnostic>) {
    let Some(short) = short else { return (full, None) };
    if reserved_short(&short)
        || scope.counts.get(&short) != Some(&1)
        || scope.taken.contains(&short)
    {
        let diagnostic =
            Diagnostic::PrefixConflict { tag: element.tag.clone(), short, kept: full.to_string() };
        return (full, Some(diagnostic));
    }
    let ident = format_ident!("{short}");
    scope.taken.reserve(short);
    (ident, None)
}

fn short_name(suffix: &str) -> String {
    match suffix {
        "" => String::new(),
        _ if ident::snake(suffix) == "self_" => "Self".to_owned(),
        _ => ident::pascal(suffix),
    }
}

fn reserved_short(name: &str) -> bool {
    matches!(name, "" | "Self" | "From" | "Into" | "FromIterator" | "IntoIterator" | "ToString")
}

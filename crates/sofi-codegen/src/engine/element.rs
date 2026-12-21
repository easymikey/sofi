//! Element codes, the element struct, its properties, events and setters.

use crate::engine::{
    Attribute, Children, Detail, Element, ElementCode, ElementContent, Erased, Event, Globals,
    Ident, Interop, JsonWriter, Names, RESERVED_METHODS, SSR_RESERVED_METHODS, Setters,
    ShapeContext, Slot, SlotTypes, TokenStream, TypeEmitter, TypeNames, ValueKind, WriterHelper,
    code_text, deprecation, docs, element_docs, field_base, field_ident, format_ident, from_event,
    globals, json_write_tokens, pascal, prose_text, quote, slot_base, ssr_globals_call,
    type_and_reader, union_enum,
};
use crate::engine::{
    css::name_enum,
    json::{MethodKind, detail_name_taken},
};
use crate::{
    Diagnostic,
    backend::FieldCode,
    ir::{Access, AttributeFormat},
};
use std::collections::BTreeMap;

impl ElementFields<'_> {
    fn fields(&self) -> impl Iterator<Item = FieldCode<'_>> {
        self.element
            .attributes
            .iter()
            .zip(&self.field_idents)
            .zip(&self.attribute_types)
            .map(|((attribute, ident), ty)| FieldCode { ident, ty, attribute })
    }

    pub(in crate::engine) fn code<'a>(&'a self, ref_name: Option<&'a Ident>) -> ElementCode<'a> {
        ElementCode {
            element: self.element,
            struct_name: self.struct_name,
            ref_name,
            #[cfg(any(feature = "maud", feature = "leptos", feature = "dioxus"))]
            fields: self.fields().collect(),
            #[cfg(feature = "maud")]
            global_schema: &self.global_schema,
            #[cfg(feature = "dioxus")]
            field_names: &self.reserved_names,
            #[cfg(any(feature = "maud", feature = "leptos", feature = "dioxus"))]
            children: self.children,
        }
    }
}

/// The `Property` type, named `name`.
pub(in crate::engine) fn property_struct(name: &Ident) -> TokenStream {
    quote! {
        /// A public JS property without an attribute; server render does
        /// not set it.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub struct #name {
            pub name: &'static str,
            /// The TS type text from the manifest, empty when absent.
            pub ty: &'static str,
            pub readonly: bool,
        }
    }
}

/// `PROPERTIES` of `element`, nothing when it has none.
pub(in crate::engine) fn properties(
    element: &Element,
    name: &Ident,
    property: &Ident,
) -> TokenStream {
    if element.properties.is_empty() {
        return TokenStream::new();
    }
    let entries = element.properties.iter().map(|item| {
        let (field, ty) = (&item.name, &item.text);
        let readonly = item.access == Access::ReadOnly;
        quote! { #property { name: #field, ty: #ty, readonly: #readonly } }
    });
    quote! {
        impl #name {
            /// JS properties without an attribute.
            pub const PROPERTIES: &[#property] = &[#(#entries),*];
        }
    }
}

/// The `Event` type, named `name`.
pub(in crate::engine) fn event_struct(name: &Ident) -> TokenStream {
    quote! {
        /// An event the element fires.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub struct #name {
            pub name: &'static str,
            /// The TS type text from the manifest, empty when absent.
            pub ty: &'static str,
            /// The first line of the description, empty when absent.
            pub description: &'static str,
        }
    }
}

/// `EVENTS` (when `event` is `Some`), the event name enum and the detail types
/// of `element`, nothing when it has no events.
pub(in crate::engine) fn events(
    element: &Element,
    name: &Ident,
    targets: (Option<&Ident>, Option<&Ident>),
    emitter: &mut TypeEmitter,
) -> TokenStream {
    let (event, enum_name) = targets;
    let Some(enum_name) = enum_name.filter(|_| !element.events.is_empty()) else {
        return TokenStream::new();
    };
    let prefix = element.tag.as_str().split_inclusive('-').next().unwrap_or_default();
    let items: Vec<_> = element
        .events
        .iter()
        .map(|item| (item.name.as_str(), Some(detail_doc(item, name, prefix, emitter))))
        .collect();
    let doc = format!(" Events of [`{name}`].");
    let enum_code = name_enum(enum_name, &doc, " The event name as dispatched.", &items);
    let const_events = event.map(|ev| event_const_impl(element, name, ev));
    quote! {
        #const_events
        #enum_code
    }
}

fn event_const_impl(element: &Element, name: &Ident, event: &Ident) -> TokenStream {
    let entries = element.events.iter().map(|item| {
        let (event_name, ty) = (&item.name, &item.text);
        let description =
            item.description.as_deref().and_then(|text| text.lines().next()).unwrap_or("").trim();
        quote! { #event { name: #event_name, ty: #ty, description: #description } }
    });
    quote! {
        impl #name {
            /// Events the element fires, own and inherited.
            pub const EVENTS: &[#event] = &[#(#entries),*];
        }
    }
}

/// The doc naming the detail type of `item`, an event of the struct `name`;
/// the type and its reader go to `emitter`.
fn detail_doc(item: &Event, name: &Ident, prefix: &str, emitter: &mut TypeEmitter) -> TokenStream {
    let Detail::Mapped(shape) = &item.detail else {
        return TokenStream::new();
    };
    let base = format!("{name}{}Detail", pascal(&item.name));
    let short = item
        .name
        .strip_prefix(prefix)
        .map(|event| format!("{name}{}Detail", pascal(event)))
        .filter(|name| {
            !emitter.taken.0.taken.contains_key(name)
                && !detail_name_taken(&emitter.taken, shape, name)
        });
    let (ty, read) = type_and_reader(
        &mut ShapeContext { emitter, writer: JsonWriter::Omitted },
        shape,
        short.as_deref().unwrap_or(&base),
    );
    if emitter.interop == Interop::ClientReaders
        && emitter.claim_method(ty.to_string(), MethodKind::FromEvent)
    {
        emitter.emit_item(from_event(&ty, &read, shape, &base));
    }
    let ty = ty.to_string().replace(' ', "");
    let doc = if matches!(shape, crate::engine::JsonShape::Tuple(_)) {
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
    pub(in crate::engine) enums: &'a [Option<Ident>],
    pub(in crate::engine) slotted: Option<&'a SlotTypes>,
    pub(in crate::engine) tag: Option<(&'a Ident, &'a Ident)>,
    pub(in crate::engine) buf: Option<&'a Ident>,
    pub(in crate::engine) opt_str: Option<&'a Ident>,
    pub(in crate::engine) opt_num: Option<&'a Ident>,
    pub(in crate::engine) event_enum: Option<&'a Ident>,
}

pub(in crate::engine) fn element<'a>(
    input: NamedElement<'a>,
    backend: &dyn Erased,
    content: &ElementContent,
    emitter: &mut TypeEmitter,
) -> (TokenStream, ElementFields<'a>) {
    match backend.setters() {
        Setters::Included => element_ssr(input, backend, content, emitter),
        Setters::Omitted => element_client(input, backend, content, emitter),
    }
}

fn element_ssr<'a>(
    NamedElement { element, name, enums, slotted, tag, buf, opt_str, opt_num, event_enum }: NamedElement<'a>,
    backend: &dyn Erased,
    content: &ElementContent,
    emitter: &mut TypeEmitter,
) -> (TokenStream, ElementFields<'a>) {
    let children = element_children(element);
    let event_reserved: &[&str] =
        if element.events.is_empty() { &[] } else { &["hx_trigger", "hx_trigger_with"] };
    let (reserved_names, names) = Names::taking(
        (children == Children::Default)
            .then_some("children")
            .into_iter()
            .chain(SSR_RESERVED_METHODS)
            .chain(event_reserved.iter().copied())
            .chain(backend.reserved_field_names().iter().copied()),
    )
    .thread(&element.attributes, |taken, attribute| taken.fresh(&field_base(&attribute.name)));
    let field_idents: Vec<Ident> = names.iter().map(|ident| field_ident(ident)).collect();
    let enum_items = enum_items(element, enums, emitter);
    let attribute_types: Vec<TokenStream> = element
        .attributes
        .iter()
        .zip(enums)
        .map(|(attribute, id)| attribute_type(name, attribute, id.as_ref(), emitter))
        .collect();
    #[cfg(feature = "dioxus")]
    let field_names = reserved_names.clone();
    let (taken, slot_setters) = ssr_slots_code(element, reserved_names, content, slotted);
    let hx_triggers = event_enum.filter(|_| !element.events.is_empty()).map(hx_trigger_methods);
    let opt_str_ident = opt_str.cloned().unwrap_or_else(|| format_ident!("OptStr"));
    let globals = ssr_globals_call(element, name, &opt_str_ident, &taken);
    let view = ElementFields {
        element,
        struct_name: name,
        field_idents,
        attribute_types,
        #[cfg(feature = "dioxus")]
        reserved_names: field_names,
        children,
        #[cfg(feature = "maud")]
        global_schema: globals.schema,
    };
    let setters: Vec<TokenStream> =
        view.fields().map(|field| ssr_setter(field, (opt_str, opt_num), emitter)).collect();
    let children_setters = ssr_children_setters(view.children, content);
    let global_setters = globals.setters;
    let (open, close) = (format!("<{}", element.tag), format!("</{}>", element.tag));
    let slottable = slotted.map(|kit| ssr_slottable(kit, name, open.len()));
    let (doc, deprecated) = (element_docs(element), deprecation(element.deprecated.as_ref()));
    let record_tag = tag.map(|(tag_enum, variant)| quote! { #tag_enum::#variant.record(); });
    let buf_ty = buf.cloned().unwrap_or_else(|| format_ident!("ElementBuf"));
    let item = quote! {
        #(#enum_items)* #doc #deprecated
        #[derive(Debug, Clone, Default, PartialEq, Eq)]
        #[must_use]
        pub struct #name(#buf_ty);
        impl #name {
            /// An element with no attribute set; equals `Default`.
            pub fn new() -> Self { Self::default() }
            fn write_html<W: core::fmt::Write + ?Sized>(&self, f: &mut W) -> core::fmt::Result {
                #record_tag
                self.0.write_to(f, #open, #close)
            }
            #(#setters)*
            #hx_triggers
            #children_setters
            #(#slot_setters)*
        }
        #global_setters
        #slottable
        impl core::fmt::Display for #name {
            fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
                self.write_html(f)
            }
        }
    };
    (item, view)
}

fn element_client<'a>(
    input: NamedElement<'a>,
    backend: &dyn Erased,
    content: &ElementContent,
    emitter: &mut TypeEmitter,
) -> (TokenStream, ElementFields<'a>) {
    let NamedElement { element, name, enums, slotted, tag, .. } = input;
    let setters_mode = backend.setters();
    let vis = setters_mode.field_visibility();
    let children = element_children(element);
    let (reserved_names, field_idents) = client_names(element, children, backend);
    let enum_items = enum_items(element, enums, emitter);
    let (fields, attribute_types) = client_fields(&input, &field_idents, setters_mode, emitter);
    #[cfg(feature = "dioxus")]
    let field_names = reserved_names.clone();
    let view = ElementFields {
        element,
        struct_name: name,
        field_idents,
        attribute_types,
        #[cfg(feature = "dioxus")]
        reserved_names: field_names,
        children,
        #[cfg(feature = "maud")]
        global_schema: TokenStream::new(),
    };
    let renders: Vec<TokenStream> = view
        .fields()
        .map(|field| render_attribute(field.attribute, field.ident, emitter))
        .collect();
    let [children_field, children_render, children_setter] =
        children_parts(view.children, content, &vis);
    let (taken, (slot_fields, slot_renders, slot_setters)) =
        slots_code(element, reserved_names, content, slotted);
    let globals_input = crate::engine::global_attributes::GlobalsInput {
        element,
        owner: name,
        taken,
        setters: setters_mode,
        own_class: own_class_field(element, &view.field_idents),
    };
    let Globals {
        fields: global_fields,
        renders: global_renders,
        setters: global_setters,
        slot: global_slot,
        writer,
    } = globals(globals_input);
    if let Some(helper) = writer {
        emitter.require_writer(helper);
    }
    let members = quote! { #(#fields)* #children_field #(#slot_fields)* #(#global_fields)* };
    let body = if members.is_empty() {
        quote! { ; }
    } else {
        quote! { { #members } }
    };
    let partial_eq =
        (content.comparable || element.slots.is_empty()).then(|| quote! { , PartialEq });
    let (open, close) = (format!("<{}", element.tag), format!("</{}>", element.tag));
    let with_setters = setters_mode == Setters::Included;
    let must_use = with_setters.then(|| quote! { #[must_use] });
    let inherent = with_setters.then(|| {
        let setters = view.fields().map(|field| setter(field.attribute, field.ident, field.ty));
        quote! {
            impl #name {
                /// An element with no attribute set; equals `Default`.
                pub fn new() -> Self { Self::default() }
                #(#setters)*
                #children_setter
                #(#slot_setters)*
            }
        }
    });
    let global_setters = with_setters.then_some(global_setters);
    let clear = clear_slot(element, &view.field_idents, global_slot);
    let slottable = slotted.map(|kit| slottable(kit, name, open.len(), clear.as_ref()));
    let (doc, deprecated) = (element_docs(element), deprecation(element.deprecated.as_ref()));
    let record_tag = tag.map(|(tag_enum, variant)| quote! { #tag_enum::#variant.record(); });
    let item = quote! {
        #(#enum_items)* #doc #deprecated
        #[derive(Debug, Clone, Default #partial_eq)]
        #must_use
        pub struct #name #body
        #inherent
        #global_setters
        #slottable
        impl core::fmt::Display for #name {
            fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
                #record_tag f.write_str(#open)?; #(#renders)* #global_renders f.write_str(">")?;
                #children_render #(#slot_renders)* f.write_str(#close)
            }
        }
    };
    (item, view)
}

fn client_names(
    element: &Element,
    children: Children,
    backend: &dyn Erased,
) -> (Names, Vec<Ident>) {
    let (reserved_names, names) = Names::taking(
        (children == Children::Default)
            .then_some("children")
            .into_iter()
            .chain(RESERVED_METHODS)
            .chain(backend.reserved_field_names().iter().copied()),
    )
    .thread(&element.attributes, |taken, attribute| taken.fresh(&field_base(&attribute.name)));
    let field_idents: Vec<Ident> = names.iter().map(|ident| field_ident(ident)).collect();
    (reserved_names, field_idents)
}

fn client_fields(
    named: &NamedElement<'_>,
    field_idents: &[Ident],
    setters_mode: Setters,
    emitter: &mut TypeEmitter,
) -> (Vec<TokenStream>, Vec<TokenStream>) {
    named
        .element
        .attributes
        .iter()
        .zip(field_idents)
        .zip(named.enums)
        .map(|((attribute, field_name), id)| {
            field(
                attribute,
                field_name,
                attribute_type(named.name, attribute, id.as_ref(), emitter),
                setters_mode,
            )
        })
        .unzip()
}

fn hx_trigger_methods(event_enum: &Ident) -> TokenStream {
    quote! {
        /// Sets `hx-trigger` to `event`.
        pub fn hx_trigger(self, event: #event_enum) -> Self {
            let mut this = self;
            this.0.set_text("hx-trigger", event.as_str().to_owned());
            this
        }

        /// Sets `hx-trigger` to `event` with HTMX modifiers (e.g. `"changed delay:300ms"`).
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
    (opt_str, opt_num): (Option<&Ident>, Option<&Ident>),
    emitter: &mut TypeEmitter,
) -> TokenStream {
    let field = ssr_parameter(method);
    let doc = docs(attribute.description.as_deref());
    let deprecated = deprecation(attribute.deprecated.as_ref());
    let attr_name = &attribute.name;
    let opt_str_ty = opt_str.cloned().unwrap_or_else(|| format_ident!("OptStr"));
    let opt_num_ty = opt_num.cloned().unwrap_or_else(|| format_ident!("OptNum"));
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
                if let Some(value) = #field.as_opt_cow() {
                    this.0.set_text(#attr_name, value.into_owned());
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
            let write = json_write_tokens(emitter, shape, &format_ident!("value"));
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

fn ssr_children_setters(children: Children, content: &ElementContent) -> TokenStream {
    if children != Children::Default {
        return TokenStream::new();
    }
    let ElementContent { ty, param, to_html, .. } = content;
    let arg = format_ident!("children");
    let html_expr = to_html(&arg, ty, &quote! { &mut this.0.children });
    quote! {
        /// Sets the default slot.
        pub fn children(self, #arg: #param) -> Self {
            let mut this = self;
            this.0.children.clear();
            #html_expr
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

fn ssr_slots_code(
    element: &Element,
    names: Names,
    content: &ElementContent,
    slotted: Option<&SlotTypes>,
) -> (Names, Vec<TokenStream>) {
    let slots = element.named_slots().collect::<Vec<_>>();
    let (names, idents) =
        names.thread(&slots, |taken, (slot, _)| taken.fresh(&slot_base(taken, slot)));
    let Some(kit) = slotted else {
        return (names, Vec::new());
    };
    let (names, markups) =
        names.thread(&idents, |taken, field| taken.fresh(&format!("{field}_markup")));
    let ElementContent { ty, param, to_html, .. } = content;
    let SlotTypes { slotted: slotted_ty, into, .. } = kit;
    let setters = slots
        .iter()
        .zip(idents.iter().zip(&markups))
        .map(|((slot, description), (field, markup))| {
            let (field_id, markup_id) = (field_ident(field), field_ident(markup));
            let argument = ssr_parameter(&field_id);
            let slot_doc = docs(*description);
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
            let markup_html = to_html(&markup_id, ty, &quote! { &mut html });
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
                pub fn #markup_id(self, #markup_id: #param) -> Self {
                    let mut this = self;
                    let mut html = #span.to_owned();
                    #markup_html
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
        impl #marker for #name {
            const OPEN: usize = #open;

            fn clear_slot(&mut self) {
                self.0.remove("slot");
            }
        }
    }
}

fn element_children(element: &Element) -> Children {
    if element.slots.iter().any(|slot| matches!(slot, Slot::Default)) {
        Children::Default
    } else {
        Children::Absent
    }
}

fn own_class_field(element: &Element, field_idents: &[Ident]) -> Option<Ident> {
    element
        .attributes
        .iter()
        .zip(field_idents)
        .find(|(attribute, _)| {
            attribute.name == "class"
                && matches!(
                    attribute.ty.kind,
                    ValueKind::String | ValueKind::JsOnly(_) | ValueKind::Unknown(_)
                )
        })
        .map(|(_, field_name)| field_name.clone())
}

/// The `children` field, its `Display` write and its setter when the element
/// has `children` of type `content.ty`, which `content.write` writes.
fn children_parts(
    children: Children,
    content: &ElementContent,
    vis: &TokenStream,
) -> [Option<TokenStream>; 3] {
    let ElementContent { ty, param, write, convert, .. } = content;
    let arg = format_ident!("children");
    let value = convert(&arg);
    match children {
        Children::Absent => [None, None, None],
        Children::Default => [
            Some(quote! { #vis children: #ty, }),
            Some(quote! { { let value = &self.children; #write } }),
            Some(quote! {
                /// Sets the default slot.
                pub fn children(self, #arg: #param) -> Self {
                    Self { children: #value, ..self }
                }
            }),
        ],
    }
}

/// The enums of the union attributes of `element`; `enums` names them.
fn enum_items(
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
                Some(union_enum(id, attribute.description.as_deref(), members, emitter))
            }
            _ => None,
        })
        .collect()
}

/// The statement that unsets the `slot` attribute of `element`: its own one
/// (`fields` are the attribute fields) or else the global one in `global`.
fn clear_slot(element: &Element, fields: &[Ident], global: Option<Ident>) -> Option<TokenStream> {
    let own = element.attributes.iter().zip(fields).find(|(attribute, _)| attribute.name == "slot");
    match (own, global) {
        (Some((attribute, field)), _) if attribute.ty.kind == ValueKind::Boolean => {
            Some(quote! { self.#field = false; })
        }
        (Some((_, field)), _) => Some(quote! { self.#field = None; }),
        (None, Some(field)) => Some(quote! { self.#field = None; }),
        (None, None) => None,
    }
}

/// `impl` of the slot trait for the struct `name` whose start tag up to its
/// name is `open` bytes; `clear` unsets the element's own `slot` attribute.
fn slottable(
    SlotTypes { element: marker, .. }: &SlotTypes,
    name: &Ident,
    open: usize,
    clear: Option<&TokenStream>,
) -> TokenStream {
    quote! {
        impl #marker for #name {
            const OPEN: usize = #open;

            fn clear_slot(&mut self) {
                #clear
            }
        }
    }
}

/// The fields, `Display` writes and setters of the named slots.
type SlotCode = (Vec<TokenStream>, Vec<TokenStream>, Vec<TokenStream>);

/// [`SlotCode`] of `slots`, and `names` with the field and setter names of
/// the slots taken (before the globals, so these keep their names).
fn slots_code(
    element: &Element,
    names: Names,
    content: &ElementContent,
    slotted: Option<&SlotTypes>,
) -> (Names, SlotCode) {
    let slots = element.named_slots().collect::<Vec<_>>();
    let (names, idents) =
        names.thread(&slots, |taken, (slot, _)| taken.fresh(&slot_base(taken, slot)));
    // Only an element without named slots has no slot types.
    let Some(kit) = slotted else {
        return (names, SlotCode::default());
    };
    let (names, markups) =
        names.thread(&idents, |taken, field| taken.fresh(&format!("{field}_markup")));
    let pairs: Vec<(String, String)> = idents.into_iter().zip(markups).collect();
    (names, slotted_parts(&slots, &pairs, content, kit))
}

/// The fields, `Display` writes and setters of the named slots: each slot holds generated
/// elements (setter `field`) or free content (setter `markup`).
fn slotted_parts(
    slots: &[(&str, Option<&str>)],
    names: &[(String, String)],
    ElementContent { ty: content, param, write, convert, .. }: &ElementContent,
    SlotTypes { slotted, into, setters: of_backend, .. }: &SlotTypes,
) -> SlotCode {
    let vis = of_backend.field_visibility();
    let parts = slots.iter().zip(names).map(|((slot, description), (field, markup))| {
        let (field, markup) = (field_ident(field), field_ident(markup));
        let slot_doc = docs(*description);
        let (attribute, span) = slot_markup(slot);
        let field_note = format!(
            " Holds generated elements, written with `{attribute}` on its root tag, or free \
             content inside `{span}`."
        );
        let element_note = format!(
            " Takes a generated element, or an array or a `Vec` of them, each written with \
             `{attribute}` on its root tag and no wrapper. An empty array or `Vec` leaves \
             the slot unset. Free content goes through `{markup}`."
        );
        let markup_note = format!(
            " Takes free content, written inside `{span}`. A generated element goes through \
             `{field}` and carries the slot itself."
        );
        let slot_field_doc =
            (*of_backend == Setters::Omitted).then(|| quote! { #slot_doc #[doc = #field_note] });
        let slot_field = quote! { #slot_field_doc #vis #field: Option<#slotted<#content>>, };
        let render = quote! {
            match &self.#field {
                Some(#slotted::Element(html)) => f.write_str(html)?,
                Some(#slotted::Markup(value)) => {
                    f.write_str(#span)?;
                    #write
                    f.write_str("</span>")?;
                }
                None => {}
            }
        };
        let value = convert(&markup);
        let setters = quote! {
            #slot_doc
            #[doc = #element_note]
            pub fn #field(self, #field: impl #into) -> Self {
                Self { #field: #field.into_slotted(#slot), ..self }
            }

            #slot_doc
            #[doc = #markup_note]
            pub fn #markup(self, #markup: #param) -> Self {
                Self { #field: Some(#slotted::Markup(#value)), ..self }
            }
        };
        (slot_field, (render, setters))
    });
    let (fields, rest): (Vec<TokenStream>, Vec<_>) = parts.unzip();
    let (renders, setters) = rest.into_iter().unzip();
    (fields, renders, setters)
}

/// What [`element`] leaves for backends: the field names and Rust types of the
/// attributes, the names taken before the slots and whether it has children.
pub(in crate::engine) struct ElementFields<'a> {
    element: &'a Element,
    struct_name: &'a Ident,
    field_idents: Vec<Ident>,
    attribute_types: Vec<TokenStream>,
    #[cfg(feature = "dioxus")]
    reserved_names: Names,
    children: Children,
    #[cfg(feature = "maud")]
    global_schema: TokenStream,
}

/// The setter of `attribute`, whose field is `field` and whose type without
/// `Option` is `base`: a `bool` flag takes its value, anything else is set
/// through `Into`.
pub(in crate::engine) fn setter(
    attribute: &Attribute,
    field: &Ident,
    base: &TokenStream,
) -> TokenStream {
    let doc = docs(attribute.description.as_deref());
    let deprecated = deprecation(attribute.deprecated.as_ref());
    let (ty, init) = if attribute.ty.kind == ValueKind::Boolean {
        (quote! { bool }, quote! { #field })
    } else {
        (quote! { impl Into<#base> }, quote! { #field: Some(#field.into()) })
    };
    quote! {
        #doc
        #deprecated
        pub fn #field(self, #field: #ty) -> Self {
            Self { #init, ..self }
        }
    }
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
            emitter.attribute_type(shape, &format!("{element}{}", pascal(&attribute.name)))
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

/// The field `name` for `attribute` of type `base` (without `Option`) with
/// setter visibility `setters`, and `base`.
pub(in crate::engine) fn field(
    attribute: &Attribute,
    name: &Ident,
    base: TokenStream,
    setters: Setters,
) -> (TokenStream, TokenStream) {
    let vis = setters.field_visibility();
    let doc = docs(attribute.description.as_deref());
    let deprecated = deprecation(attribute.deprecated.as_ref());
    let unknown = match &attribute.ty.kind {
        ValueKind::JsOnly(crate::ir::HostValue { text, .. }) | ValueKind::Unknown(text) => {
            let note = format!(" Manifest type: `{}`.", code_text(text));
            Some(quote! { #[doc = #note] })
        }
        ValueKind::String
        | ValueKind::Number
        | ValueKind::Boolean
        | ValueKind::Union(_)
        | ValueKind::Alias { .. }
        | ValueKind::Json(_) => None,
    };
    // `None` writes nothing, so the element applies its own default.
    let full = if attribute.ty.kind == ValueKind::Boolean {
        base.clone()
    } else {
        quote! { Option<#base> }
    };
    let default = attribute.default.as_deref().map(|text| {
        let text = text
            .strip_prefix('\'')
            .and_then(|rest| rest.strip_suffix('\''))
            .map(|inner| format!("\"{inner}\""))
            .unwrap_or_else(|| text.to_owned());
        let note = format!(" Default: {}.", prose_text(&text));
        let gap = attribute.description.is_some().then(|| quote! { #[doc = ""] });
        quote! { #gap #[doc = #note] }
    });
    let dropped = attribute.dropped.as_ref().map(|host| {
        let note = format!(" Not rendered: `{}` exists only in JS.", code_text(host));
        quote! { #[doc = #note] }
    });
    let field_docs =
        (setters == Setters::Omitted).then(|| quote! { #doc #unknown #default #dropped });
    (quote! { #field_docs #deprecated #vis #name: #full, }, base)
}

pub(in crate::engine) fn render_attribute(
    attribute: &Attribute,
    field: &Ident,
    emitter: &mut TypeEmitter,
) -> TokenStream {
    let bare = format!(" {}", attribute.name);
    let open = format!(" {}=\"", attribute.name);
    let (write, helper) = match attribute.ty.kind.markup_format() {
        AttributeFormat::Flag => {
            return quote! { if self.#field { f.write_str(#bare)?; } };
        }
        AttributeFormat::Text => (quote! { write_escaped(f, value)?; }, WriterHelper::Escaped),
        AttributeFormat::Number => {
            (quote! { write_js_number(f, *value)?; }, WriterHelper::JsNumber)
        }
        AttributeFormat::Json(shape) => {
            let write = json_write_tokens(emitter, shape, &format_ident!("value"));
            (
                quote! { let out = &mut String::new(); #write write_escaped(f, out)?; },
                WriterHelper::Escaped,
            )
        }
        AttributeFormat::Open => {
            (quote! { write_escaped_display(f, value)?; }, WriterHelper::Escaped)
        }
        AttributeFormat::Literals => {
            (quote! { write_escaped(f, value.as_str())?; }, WriterHelper::Escaped)
        }
    };
    emitter.require_writer(helper);
    let body = quote! { f.write_str(#open)?; #write f.write_str("\"")?; };
    quote! { if let Some(value) = &self.#field { #body } }
}

/// The element struct names; a backend first takes the names it reserves for
/// each element (client backends: `XProps`, which `#[component] fn X` defines
/// next to the component).
pub(in crate::engine) fn struct_names(
    elements: &[Element],
    backend: &dyn Erased,
    taken: &mut TypeNames,
    prefix: Option<&str>,
) -> (Vec<Ident>, Vec<Diagnostic>) {
    if elements.iter().flat_map(|el| &el.slots).any(|slot| matches!(slot, Slot::Named { .. })) {
        taken.fresh("Sized");
    }
    backend.reserved_component_types(elements).into_iter().for_each(|reserved| {
        taken.fresh(reserved);
    });
    elements
        .iter()
        .flat_map(|element| backend.reserved_type_names(&pascal(element.manifest_tag.as_str())))
        .for_each(|reserved| {
            taken.fresh(&reserved);
        });
    let full: Vec<_> =
        elements.iter().map(|el| taken.fresh(&pascal(el.manifest_tag.as_str()))).collect();
    let Some(prefix) = prefix.filter(|prefix| !prefix.is_empty()) else {
        return (full, Vec::new());
    };
    let short: Vec<_> = elements
        .iter()
        .map(|el| el.manifest_tag.as_str().strip_prefix(prefix).map(short_name))
        .collect();
    // Count every candidate first so normalized spellings collide independent of manifest order.
    let counts = short
        .iter()
        .flatten()
        .flat_map(|name| std::iter::once(name.clone()).chain(backend.reserved_type_names(name)))
        .fold(BTreeMap::new(), |mut counts, name| {
            *counts.entry(name).or_insert(0_usize) += 1;
            counts
        });
    let scope = &mut PrefixNames { counts, taken, backend };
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
    backend: &'a dyn Erased,
}

fn allocate(
    scope: &mut PrefixNames<'_>,
    element: &Element,
    full: Ident,
    short: Option<String>,
) -> (Ident, Option<Diagnostic>) {
    let Some(short) = short else { return (full, None) };
    let helpers = scope.backend.reserved_type_names(&short);
    let unavailable = reserved_short(&short, scope.backend)
        || std::iter::once(&short).chain(&helpers).any(|name| {
            scope.counts.get(name) != Some(&1) || scope.taken.0.taken.contains_key(name)
        });
    if unavailable {
        let diagnostic = Diagnostic::PrefixConflict {
            tag: element.manifest_tag.clone(),
            short,
            kept: full.to_string(),
        };
        return (full, Some(diagnostic));
    }
    let ident = format_ident!("{short}");
    std::iter::once(short).chain(helpers).for_each(|helper| {
        scope.taken.0.reserve(helper);
    });
    (ident, None)
}

fn short_name(suffix: &str) -> String {
    match suffix {
        "" => String::new(),
        _ if field_base(suffix) == "self_" => "Self".to_owned(),
        _ => pascal(suffix),
    }
}

fn reserved_short(name: &str, backend: &dyn Erased) -> bool {
    matches!(name, "" | "Self" | "From" | "Into" | "FromIterator" | "IntoIterator" | "ToString")
        || backend.reserved_prelude_types().contains(&name)
}

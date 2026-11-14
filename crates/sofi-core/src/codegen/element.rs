//! Element codes, the element struct, its properties, events and setters.

use super::{
    Access, Attribute, AttributeKind, Children, Detail, Element, ElementCode, ElementContent, Emit,
    Erased, Event, FieldCode, Globals, Helper, Ident, Interop, Json, Names, RESERVED_METHODS,
    Setters, Slot, SlotTypes, TokenStream, TypeNames, Types, UnionMember, deprecation, docs,
    element_docs, field_base, field_ident, format_ident, from_event, globals, pascal, quote,
    slot_base, typed, union_enum, write,
};

/// The element views ports build on: `fields` holds the field names and Rust
/// types of each element's attributes, `built` what [`element`] left of it.
pub(super) fn element_codes<'a>(
    elements: &'a [Element],
    structs: &'a [Ident],
    fields: &'a [Vec<FieldCode<'a>>],
    built: &'a [Built],
) -> Vec<ElementCode<'a>> {
    elements
        .iter()
        .zip(structs)
        .zip(fields)
        .zip(built)
        .map(|(((element, struct_name), fields), built)| ElementCode {
            element,
            struct_name,
            fields,
            field_names: &built.taken,
            children: built.children,
        })
        .collect()
}

/// The `Property` type, named `name`.
pub(super) fn property_struct(name: &Ident) -> TokenStream {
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
pub(super) fn properties(element: &Element, name: &Ident, property: &Ident) -> TokenStream {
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
pub(super) fn event_struct(name: &Ident) -> TokenStream {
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

/// `EVENTS`, the event name enum and the detail types of `element`, nothing
/// when it has no events.
pub(super) fn events(
    element: &Element,
    name: &Ident,
    event: &Ident,
    json: &mut Json,
) -> TokenStream {
    if element.events.is_empty() {
        return TokenStream::new();
    }
    let entries = element.events.iter().map(|item: &Event| {
        let (event_name, ty) = (&item.name, &item.text);
        let description =
            item.description.as_deref().and_then(|text| text.lines().next()).unwrap_or("").trim();
        quote! { #event { name: #event_name, ty: #ty, description: #description } }
    });
    let enum_name = json.taken.fresh(&format!("{name}Event"));
    let variants: Vec<Ident> = element
        .events
        .iter()
        .scan(Names::default(), |taken, item| {
            Some(format_ident!("{}", taken.fresh(&pascal(&item.name))))
        })
        .collect();
    let names = element.events.iter().map(|item| &item.name);
    let details: Vec<TokenStream> =
        element.events.iter().map(|item| detail_doc(item, name, json)).collect();
    let doc = format!(" Events of [`{name}`].");
    quote! {
        impl #name {
            /// Events the element fires, own and inherited.
            pub const EVENTS: &[#event] = &[#(#entries),*];
        }

        #[doc = #doc]
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum #enum_name {
            #(#details #variants,)*
        }

        impl #enum_name {
            /// The event name as dispatched.
            #[must_use]
            pub const fn as_str(self) -> &'static str {
                match self {
                    #(Self::#variants => #names,)*
                }
            }
        }
    }
}

/// The doc naming the detail type of `item`, an event of the struct `name`;
/// the type and its reader go to `json`.
fn detail_doc(item: &Event, name: &Ident, json: &mut Json) -> TokenStream {
    let Detail::Mapped(shape) = &item.detail else {
        return TokenStream::new();
    };
    let base = format!("{name}{}Detail", pascal(&item.name));
    let (ty, read) = typed(&mut Types { json, emit: Emit::PlainType }, shape, &base);
    if json.interop == Interop::ClientReaders && json.written.insert(format!("{ty} from_event")) {
        json.add(from_event(&ty, &read, shape, &base));
    }
    let doc = format!(" Detail: [`{}`].", ty.to_string().replace(' ', ""));
    quote! { #[doc = #doc] }
}

/// An element with its Rust names: its struct and the enum of each
/// attribute that has one; `slotted` is set when named slots take elements.
pub(super) struct NamedElement<'a> {
    pub(super) element: &'a Element,
    pub(super) name: &'a Ident,
    pub(super) enums: &'a [Option<Ident>],
    pub(super) slotted: Option<&'a SlotTypes>,
}

pub(super) fn element(
    NamedElement { element, name, enums, slotted }: NamedElement<'_>,
    backend: &dyn Erased,
    content: &ElementContent,
    json: &mut Json,
) -> (TokenStream, Built) {
    let doc = element_docs(element);
    let deprecated = deprecation(element.deprecated.as_ref());
    let children = if element.slots.iter().any(|slot| matches!(slot, Slot::Default)) {
        Children::Default
    } else {
        Children::Absent
    };
    let (attribute_names, attribute_idents) = Names::taking(
        (children == Children::Default)
            .then_some("children")
            .into_iter()
            .chain(RESERVED_METHODS)
            .chain(backend.reserved_field_names().iter().copied()),
    )
    .thread(&element.attributes, |taken, attribute| taken.fresh(&field_base(&attribute.name)));
    let field_names: Vec<Ident> = attribute_idents.iter().map(|ident| field_ident(ident)).collect();
    let enum_items = enum_items(element, enums, json);
    let (fields, types): (Vec<TokenStream>, Vec<TokenStream>) = element
        .attributes
        .iter()
        .zip(&field_names)
        .zip(enums)
        .map(|((attribute, field_name), id)| {
            field(attribute, field_name, attribute_type(name, attribute, id.as_ref(), json))
        })
        .unzip();
    let renders: Vec<TokenStream> = element
        .attributes
        .iter()
        .zip(&field_names)
        .map(|(attribute, field_name)| render_attribute(attribute, field_name, json))
        .collect();
    let [children_field, children_render, children_setter] =
        children_parts(children, &content.ty, &content.write);
    let (taken, (slot_fields, slot_renders, slot_setters)) =
        slots_code(&named_slots(element), attribute_names.clone(), content, slotted);
    let attribute_setters = element
        .attributes
        .iter()
        .zip(&field_names)
        .zip(&types)
        .map(|((attribute, field_name), base)| setter(attribute, field_name, base));
    let Globals {
        fields: global_fields,
        renders: global_renders,
        setters: global_setters,
        helpers: global_helpers,
    } = globals(element, name, taken);
    json.helpers.extend(global_helpers);
    let members = quote! { #(#fields)* #children_field #(#slot_fields)* #(#global_fields)* };
    let body = if members.is_empty() {
        quote! { ; }
    } else {
        quote! { { #members } }
    };
    let partial_eq =
        (content.comparable || element.slots.is_empty()).then(|| quote! { , PartialEq });
    let open = format!("<{}", element.tag);
    let close = format!("</{}>", element.tag);
    let with_setters = backend.setters() == Setters::Included;
    let must_use = with_setters.then(|| quote! { #[must_use] });
    let inherent = with_setters.then(|| {
        quote! {
            impl #name {
                /// An element with no attribute set; equals `Default`.
                pub fn new() -> Self {
                    Self::default()
                }
                #(#attribute_setters)*
                #children_setter
                #(#slot_setters)*
            }
        }
    });
    let global_setters = with_setters.then_some(global_setters);
    let slottable = slotted.map(|kit| slottable(kit, name, open.len()));
    let item = quote! {
        #(#enum_items)*

        #doc
        #deprecated
        #[derive(Debug, Clone, Default #partial_eq)]
        #must_use
        pub struct #name #body

        #inherent
        #global_setters
        #slottable

        impl core::fmt::Display for #name {
            fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
                f.write_str(#open)?;
                #(#renders)*
                #global_renders
                f.write_str(">")?;
                #children_render
                #(#slot_renders)*
                f.write_str(#close)
            }
        }
    };
    (item, Built { idents: field_names, types, taken: attribute_names, children })
}

/// The `children` field, its `Display` write and its setter when the element
/// has `children` of type `content`, which `write` writes.
fn children_parts(
    children: Children,
    content: &TokenStream,
    write: &TokenStream,
) -> [Option<TokenStream>; 3] {
    match children {
        Children::Absent => [None, None, None],
        Children::Default => [
            Some(quote! { pub children: #content, }),
            Some(quote! { { let value = &self.children; #write } }),
            Some(quote! {
                /// Sets the default slot.
                pub fn children(self, children: impl Into<#content>) -> Self {
                    Self { children: children.into(), ..self }
                }
            }),
        ],
    }
}

/// The enums of the union attributes of `element`; `enums` names them.
fn enum_items(element: &Element, enums: &[Option<Ident>], json: &mut Json) -> Vec<TokenStream> {
    element
        .attributes
        .iter()
        .zip(enums)
        .filter_map(|(attribute, id)| match (&attribute.ty.kind, id) {
            (AttributeKind::Union(members), Some(id)) => {
                Some(union_enum(id, attribute.description.as_deref(), members, json))
            }
            _ => None,
        })
        .collect()
}

/// The named slots of `element` with their descriptions.
fn named_slots(element: &Element) -> Vec<(&str, Option<&str>)> {
    element
        .slots
        .iter()
        .filter_map(|slot| match slot {
            Slot::Named { name, description } => Some((name.as_str(), description.as_deref())),
            Slot::Default => None,
        })
        .collect()
}

/// `impl` of the slot trait for the struct `name` whose start tag up to its
/// name is `open` bytes.
fn slottable(
    SlotTypes { element: marker, .. }: &SlotTypes,
    name: &Ident,
    open: usize,
) -> TokenStream {
    quote! { impl #marker for #name { const OPEN: usize = #open; } }
}

/// The fields, `Display` writes and setters of the named slots.
type SlotCode = (Vec<TokenStream>, Vec<TokenStream>, Vec<TokenStream>);

/// [`SlotCode`] of `slots`, and `names` with the field and setter names of
/// the slots taken (before the globals, so these keep their names).
fn slots_code(
    slots: &[(&str, Option<&str>)],
    names: Names,
    content: &ElementContent,
    slotted: Option<&SlotTypes>,
) -> (Names, SlotCode) {
    let (names, idents) =
        names.thread(slots, |taken, (slot, _)| taken.fresh(&slot_base(taken, slot)));
    // Only an element without named slots has no slot types.
    let Some(kit) = slotted else {
        return (names, SlotCode::default());
    };
    let (names, markups) =
        names.thread(&idents, |taken, field| taken.fresh(&format!("{field}_markup")));
    let pairs: Vec<(String, String)> = idents.into_iter().zip(markups).collect();
    (names, slotted_parts(slots, &pairs, content, kit))
}

/// The fields, `Display` writes and setters of the named slots: each slot holds a generated
/// element (setter `field`) or free content (setter `markup`).
fn slotted_parts(
    slots: &[(&str, Option<&str>)],
    names: &[(String, String)],
    ElementContent { ty: content, write, .. }: &ElementContent,
    SlotTypes { slotted, element }: &SlotTypes,
) -> SlotCode {
    let parts = slots.iter().zip(names).map(|((slot, description), (field, markup))| {
        let (field, markup) = (field_ident(field), field_ident(markup));
        let slot_doc = docs(*description);
        let span = format!("<span slot=\"{slot}\" style=\"display:contents\">");
        let field_note = format!(
            " Holds a generated element, written with `slot=\"{slot}\"` on its root tag, or free \
             content inside `{span}`."
        );
        let element_note = format!(
            " Takes a generated element, written with `slot=\"{slot}\"` on its root tag and no \
             wrapper. Free content goes through `{markup}`."
        );
        let markup_note = format!(
            " Takes free content, written inside `{span}`. A generated element goes through \
             `{field}` and carries the slot itself."
        );
        let slot_field =
            quote! { #slot_doc #[doc = #field_note] pub #field: Option<#slotted<#content>>, };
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
        let setters = quote! {
            #slot_doc
            #[doc = #element_note]
            pub fn #field(self, #field: impl #element) -> Self {
                Self { #field: Some(#field.in_slot(#slot)), ..self }
            }

            #slot_doc
            #[doc = #markup_note]
            pub fn #markup(self, #markup: impl Into<#content>) -> Self {
                Self { #field: Some(#slotted::Markup(#markup.into())), ..self }
            }
        };
        (slot_field, (render, setters))
    });
    let (fields, rest): (Vec<TokenStream>, Vec<_>) = parts.unzip();
    let (renders, setters) = rest.into_iter().unzip();
    (fields, renders, setters)
}

/// What [`element`] leaves for ports: the field names and Rust types of the
/// attributes, the names taken before the slots and whether it has children.
pub(super) struct Built {
    pub(super) idents: Vec<Ident>,
    pub(super) types: Vec<TokenStream>,
    pub(super) taken: Names,
    pub(super) children: Children,
}

/// The setter of `attribute`, whose field is `field` and whose type without
/// `Option` is `base`: a `bool` flag takes its value, anything else is set
/// through `Into`.
pub(super) fn setter(attribute: &Attribute, field: &Ident, base: &TokenStream) -> TokenStream {
    let doc = docs(attribute.description.as_deref());
    let deprecated = deprecation(attribute.deprecated.as_ref());
    let (ty, init) = if attribute.ty.kind == AttributeKind::Boolean {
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
    json: &mut Json,
) -> TokenStream {
    match (&attribute.ty.kind, ty) {
        (AttributeKind::Union(_) | AttributeKind::Alias { .. }, Some(ty)) => {
            quote! { #ty }
        }
        (AttributeKind::Json(shape), _) => {
            json.ty(shape, &format!("{element}{}", pascal(&attribute.name)))
        }
        (AttributeKind::Number, _) => quote! { f64 },
        (AttributeKind::Boolean, _) => quote! { bool },
        (
            AttributeKind::String
            | AttributeKind::JsOnly(_)
            | AttributeKind::Unknown(_)
            | AttributeKind::Union(_)
            | AttributeKind::Alias { .. },
            _,
        ) => {
            quote! { String }
        }
    }
}

/// The field `name` for `attribute` of type `base` (without `Option`), and
/// `base`.
pub(super) fn field(
    attribute: &Attribute,
    name: &Ident,
    base: TokenStream,
) -> (TokenStream, TokenStream) {
    let doc = docs(attribute.description.as_deref());
    let deprecated = deprecation(attribute.deprecated.as_ref());
    let unknown = match &attribute.ty.kind {
        AttributeKind::JsOnly(text) | AttributeKind::Unknown(text) => {
            let note = format!(" Manifest type: `{text}`.");
            Some(quote! { #[doc = #note] })
        }
        AttributeKind::String
        | AttributeKind::Number
        | AttributeKind::Boolean
        | AttributeKind::Union(_)
        | AttributeKind::Alias { .. }
        | AttributeKind::Json(_) => None,
    };
    // `None` writes nothing, so the element applies its own default.
    let full = if attribute.ty.kind == AttributeKind::Boolean {
        base.clone()
    } else {
        quote! { Option<#base> }
    };
    let default = attribute.default.as_deref().map(|text| {
        let text = text
            .strip_prefix('\'')
            .and_then(|rest| rest.strip_suffix('\''))
            .map_or_else(|| text.to_owned(), |inner| format!("\"{inner}\""));
        let note = format!(" Default: {text}.");
        let gap = attribute.description.is_some().then(|| quote! { #[doc = ""] });
        quote! { #gap #[doc = #note] }
    });
    let dropped = attribute.dropped.as_ref().map(|host| {
        let note = format!(" Not rendered: `{host}` exists only in JS.");
        quote! { #[doc = #note] }
    });
    (quote! { #doc #unknown #default #dropped #deprecated pub #name: #full, }, base)
}

pub(super) fn render_attribute(
    attribute: &Attribute,
    field: &Ident,
    json: &mut Json,
) -> TokenStream {
    let bare = format!(" {}", attribute.name);
    let open = format!(" {}=\"", attribute.name);
    let (write, helper) = match &attribute.ty.kind {
        AttributeKind::Boolean => {
            return quote! { if self.#field { f.write_str(#bare)?; } };
        }
        AttributeKind::String | AttributeKind::JsOnly(_) | AttributeKind::Unknown(_) => {
            (quote! { write_escaped(f, value)?; }, Helper::WriteEscaped)
        }
        AttributeKind::Number => (quote! { f.write_str(&js_number(*value))?; }, Helper::JsNumber),
        AttributeKind::Json(shape) => {
            let write = write(json, shape, &format_ident!("value"));
            (
                quote! { let out = &mut String::new(); #write write_escaped(f, out)?; },
                Helper::WriteEscaped,
            )
        }
        AttributeKind::Union(members) | AttributeKind::Alias { members, .. }
            if members.iter().any(|member| {
                matches!(member, UnionMember::String | UnionMember::Number | UnionMember::Boolean)
            }) =>
        {
            (quote! { write_escaped(f, &value.to_string())?; }, Helper::WriteEscaped)
        }
        AttributeKind::Union(_) | AttributeKind::Alias { .. } => {
            (quote! { write_escaped(f, value.as_str())?; }, Helper::WriteEscaped)
        }
    };
    json.helpers.insert(helper);
    let body = quote! { f.write_str(#open)?; #write f.write_str("\"")?; };
    quote! { if let Some(value) = &self.#field { #body } }
}

/// The element struct names; a backend first takes the names it reserves for
/// each element (client backends: `XProps`, which `#[component] fn X` defines
/// next to the component).
pub(super) fn struct_names(
    elements: &[Element],
    backend: &dyn Erased,
    taken: &mut TypeNames,
) -> Vec<Ident> {
    elements
        .iter()
        .flat_map(|element| backend.reserved_type_names(&pascal(element.manifest_tag.as_str())))
        .for_each(|reserved| {
            taken.fresh(&reserved);
        });
    elements.iter().map(|element| taken.fresh(&pascal(element.manifest_tag.as_str()))).collect()
}

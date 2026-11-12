// style: legacy
//! Element codes, the element struct, its properties, events and setters.

use super::{
    Access,
    Attribute,
    AttributeKind,
    Children,
    Detail,
    Element,
    ElementCode,
    ElementContent,
    Erased,
    Event,
    FieldCode,
    Globals,
    Ident,
    Json,
    Names,
    RESERVED_METHODS,
    Setters,
    Slot,
    TokenStream,
    TypeNames,
    UnionMember,
    deprecation,
    docs,
    element_docs,
    expect_deprecated,
    field_base,
    field_ident,
    format_ident,
    from_event,
    globals,
    pascal,
    quote,
    slot_base,
    union_enum,
};

/// The element views ports build on: `fields` holds the field names and Rust
/// types of each element's attributes, `taken` the names the struct took
/// before its slots.
pub(super) fn element_codes<'a>(
    elements: &'a [Element],
    structs: &'a [Ident],
    fields: &'a [Vec<FieldCode<'a>>],
    taken: &'a [Names],
) -> Vec<ElementCode<'a>> {
    elements
        .iter()
        .zip(structs)
        .zip(fields)
        .zip(taken)
        .map(
            |(((element, struct_name), fields), field_names)| ElementCode {
                element,
                struct_name,
                fields,
                field_names,
                children: if element
                    .slots
                    .iter()
                    .any(|slot| matches!(slot, Slot::Default))
                {
                    Children::Default
                } else {
                    Children::Absent
                },
            },
        )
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
pub(super) fn properties(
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
    let allow = expect_deprecated(element.deprecated.as_ref());
    quote! {
        #allow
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
        let description = item
            .description
            .as_deref()
            .and_then(|text| text.lines().next())
            .unwrap_or("")
            .trim();
        quote! { #event { name: #event_name, ty: #ty, description: #description } }
    });
    let enum_name = json.taken.fresh(&format!("{name}Event"));
    let mut taken = Names::default();
    let variants: Vec<Ident> = element
        .events
        .iter()
        .map(|item| format_ident!("{}", taken.fresh(&pascal(&item.name))))
        .collect();
    let names = element.events.iter().map(|item| &item.name);
    let details: Vec<TokenStream> = element
        .events
        .iter()
        .map(|item| {
            let Detail::Mapped(shape) = &item.detail else {
                return TokenStream::new();
            };
            let base = format!("{name}{}Detail", pascal(&item.name));
            let (ty, read) = json.typed(shape, &base);
            if json.client && json.written.insert(format!("{ty} from_event")) {
                json.items.push(from_event(&ty, &read, shape, &base));
            }
            let doc = format!(" Detail: [`{}`].", ty.to_string().replace(' ', ""));
            quote! { #[doc = #doc] }
        })
        .collect();
    let doc = format!(" Events of [`{name}`].");
    let allow = expect_deprecated(element.deprecated.as_ref());
    quote! {
        #allow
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

#[expect(
    clippy::too_many_lines,
    reason = "struct, enums, renders and component of one element"
)]
pub(super) fn element(
    element: &Element,
    name: &Ident,
    enums: &[Option<Ident>],
    backend: &dyn Erased,
    ElementContent {
        ty: content,
        write,
        comparable,
    }: &ElementContent,
    json: &mut Json,
) -> (TokenStream, Built) {
    let doc = element_docs(element);
    let deprecated = deprecation(element.deprecated.as_ref());
    let allow = (deprecated.is_some()
        || element
            .attributes
            .iter()
            .any(|attribute| deprecation(attribute.deprecated.as_ref()).is_some()))
    .then(|| quote! { #[expect(deprecated, reason = "the manifest deprecates it")] });
    let has_children = element
        .slots
        .iter()
        .any(|slot| matches!(slot, Slot::Default));
    let mut taken = Names::taking(
        has_children
            .then_some("children")
            .into_iter()
            .chain(RESERVED_METHODS)
            .chain(backend.reserved_field_names().iter().copied()),
    );
    let field_names: Vec<Ident> = element
        .attributes
        .iter()
        .map(|attribute| field_ident(&taken.fresh(&field_base(&attribute.name))))
        .collect();
    let attribute_names = taken.clone();
    let enum_items =
        element
            .attributes
            .iter()
            .zip(enums)
            .filter_map(|(attribute, id)| match (&attribute.ty.kind, id) {
                (AttributeKind::Union(members), Some(id)) => {
                    Some(union_enum(id, attribute.description.as_deref(), members))
                }
                _ => None,
            });
    let enum_items: Vec<TokenStream> = enum_items.collect();
    let (fields, types): (Vec<TokenStream>, Vec<TokenStream>) = element
        .attributes
        .iter()
        .zip(&field_names)
        .zip(enums)
        .map(|((attribute, field_name), id)| {
            field(name, attribute, field_name, id.as_ref(), json)
        })
        .unzip();
    let renders: Vec<TokenStream> = element
        .attributes
        .iter()
        .zip(&field_names)
        .map(|(attribute, field_name)| render_attribute(attribute, field_name, json))
        .collect();
    let children_field = has_children.then(|| quote! { pub children: #content, });
    let children_render =
        has_children.then(|| quote! { { let value = &self.children; #write } });
    let named: Vec<(Ident, Option<&str>, &str)> = element
        .slots
        .iter()
        .filter_map(|slot| match slot {
            Slot::Named {
                name: slot_name,
                description,
            } => Some((
                field_ident(&taken.fresh(&slot_base(&taken, slot_name))),
                description.as_deref(),
                slot_name.as_str(),
            )),
            Slot::Default => None,
        })
        .collect();
    let slot_fields = named.iter().map(|(field, description, slot)| {
        let slot_doc = docs(*description);
        let note = format!(
            " Rendered inside `<span slot=\"{slot}\" style=\"display:contents\">`."
        );
        quote! { #slot_doc #[doc = #note] pub #field: Option<#content>, }
    });
    let slot_renders = named.iter().map(|(field, _, slot)| {
        let open = format!("<span slot=\"{slot}\" style=\"display:contents\">");
        quote! {
            if let Some(value) = &self.#field {
                f.write_str(#open)?;
                #write
                f.write_str("</span>")?;
            }
        }
    });
    let slot_setters = named.iter().map(|(field, description, slot)| {
        let slot_doc = docs(*description);
        let note = format!(
            " Rendered inside `<span slot=\"{slot}\" style=\"display:contents\">`."
        );
        quote! {
            #slot_doc
            #[doc = #note]
            pub fn #field(self, #field: impl Into<#content>) -> Self {
                Self { #field: Some(#field.into()), ..self }
            }
        }
    });
    let attribute_setters = element
        .attributes
        .iter()
        .zip(&field_names)
        .zip(&types)
        .map(|((attribute, field_name), base)| setter(attribute, field_name, base));
    let children_setter = has_children.then(|| {
        quote! {
            /// Sets the default slot.
            pub fn children(self, children: impl Into<#content>) -> Self {
                Self { children: children.into(), ..self }
            }
        }
    });
    // The `__sofi_globals!` impl only names the struct, not a deprecated field.
    let struct_allow = expect_deprecated(element.deprecated.as_ref());
    let Globals {
        fields: global_fields,
        renders: global_renders,
        setters: global_setters,
    } = globals(element, name, struct_allow.as_ref(), &mut taken);
    let members =
        quote! { #(#fields)* #children_field #(#slot_fields)* #(#global_fields)* };
    let body = if members.is_empty() {
        quote! { ; }
    } else {
        quote! { { #members } }
    };
    let partial_eq =
        (*comparable || element.slots.is_empty()).then(|| quote! { , PartialEq });
    let open = format!("<{}", element.tag);
    let close = format!("</{}>", element.tag);
    let with_setters = backend.setters() == Setters::Included;
    let must_use = with_setters.then(|| quote! { #[must_use] });
    let inherent = with_setters.then(|| {
        quote! {
            #allow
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
    let item = quote! {
        #(#enum_items)*

        #doc
        #deprecated
        #[derive(Debug, Clone, Default #partial_eq)]
        #must_use
        pub struct #name #body

        #inherent
        #global_setters

        #allow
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
    (
        item,
        Built {
            idents: field_names,
            types,
            taken: attribute_names,
        },
    )
}

/// What [`element`] leaves for ports: the field names and Rust types of the
/// attributes and the names taken before the slots.
pub(super) struct Built {
    pub(super) idents: Vec<Ident>,
    pub(super) types: Vec<TokenStream>,
    pub(super) taken: Names,
}

/// The setter of `attribute`, whose field is `field` and whose type without
/// `Option` is `base`: a `bool` flag takes its value, anything else is set
/// through `Into`.
pub(super) fn setter(
    attribute: &Attribute,
    field: &Ident,
    base: &TokenStream,
) -> TokenStream {
    let doc = docs(attribute.description.as_deref());
    let deprecated = deprecation(attribute.deprecated.as_ref());
    let (ty, init) = if attribute.ty.kind == AttributeKind::Boolean {
        (quote! { bool }, quote! { #field })
    } else {
        (
            quote! { impl Into<#base> },
            quote! { #field: Some(#field.into()) },
        )
    };
    quote! {
        #doc
        #deprecated
        pub fn #field(self, #field: #ty) -> Self {
            Self { #init, ..self }
        }
    }
}

/// The field for `attribute` and its type without `Option`; `ty` is its enum
/// when it has one.
pub(super) fn field(
    element: &Ident,
    attribute: &Attribute,
    name: &Ident,
    ty: Option<&Ident>,
    json: &mut Json,
) -> (TokenStream, TokenStream) {
    let doc = docs(attribute.description.as_deref());
    let deprecated = deprecation(attribute.deprecated.as_ref());
    let base = match (&attribute.ty.kind, ty) {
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
    };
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
        let gap = attribute
            .description
            .is_some()
            .then(|| quote! { #[doc = ""] });
        quote! { #gap #[doc = #note] }
    });
    let dropped = attribute.dropped.as_ref().map(|host| {
        let note = format!(" Not rendered: `{host}` exists only in JS.");
        quote! { #[doc = #note] }
    });
    (
        quote! { #doc #unknown #default #dropped #deprecated pub #name: #full, },
        base,
    )
}

pub(super) fn render_attribute(
    attribute: &Attribute,
    field: &Ident,
    json: &mut Json,
) -> TokenStream {
    let bare = format!(" {}", attribute.name);
    let open = format!(" {}=\"", attribute.name);
    let write = match &attribute.ty.kind {
        AttributeKind::Boolean => {
            return quote! { if self.#field { f.write_str(#bare)?; } };
        }
        AttributeKind::String
        | AttributeKind::JsOnly(_)
        | AttributeKind::Unknown(_) => {
            quote! { write_escaped(f, value)?; }
        }
        AttributeKind::Number => quote! { f.write_str(&js_number(*value))?; },
        AttributeKind::Json(shape) => {
            let write = json.write(shape, &format_ident!("value"));
            quote! { let out = &mut String::new(); #write write_escaped(f, out)?; }
        }
        AttributeKind::Union(members) | AttributeKind::Alias { members, .. }
            if members.iter().any(|member| {
                matches!(
                    member,
                    UnionMember::String | UnionMember::Number | UnionMember::Boolean
                )
            }) =>
        {
            quote! { write_escaped(f, &value.to_string())?; }
        }
        AttributeKind::Union(_) | AttributeKind::Alias { .. } => {
            quote! { write_escaped(f, value.as_str())?; }
        }
    };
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
        .flat_map(|element| backend.reserved_type_names(&pascal(&element.name)))
        .for_each(|reserved| {
            taken.fresh(&reserved);
        });
    elements
        .iter()
        .map(|element| taken.fresh(&pascal(&element.name)))
        .collect()
}

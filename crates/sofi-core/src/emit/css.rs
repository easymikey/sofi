// style: legacy
//! CSS helpers: typed custom property builders and part/state selectors.

use crate::model::CssProperty;

/// `XxxStyle`: one setter per custom property of `element`, collecting
/// `--name: value;` declarations for the `style` attribute.
pub(super) fn style_builder(
    tag: &str,
    element: &Ident,
    properties: &[CssProperty],
    taken: &mut TypeNames,
) -> TokenStream {
    let id = taken.fresh(&format!("{element}Style"));
    let mut names = Names::default();
    for reserved in ["new", "fmt", "into", "from"] {
        names.fresh(reserved);
    }
    let prefix = format!("--{tag}-");
    let setters = properties.iter().map(|item| {
        let short = item
            .name
            .strip_prefix(&prefix)
            .or_else(|| item.name.strip_prefix("--"))
            .unwrap_or(&item.name);
        let setter = field_ident(&names.fresh(&field_base(short)));
        let mut doc = vec![format!(" Sets `{}`.", item.name)];
        if !item.description.is_empty() {
            doc.extend([String::new(), format!(" {}", item.description)]);
        }
        if let Some(syntax) = &item.syntax {
            doc.extend([String::new(), format!(" Syntax: `{syntax}`.")]);
        }
        if let Some(default) = &item.default {
            doc.extend([String::new(), format!(" Default: `{default}`.")]);
        }
        doc.extend([
            String::new(),
            " A value holding `;`, `{`, `}` or a line break is dropped, so it"
                .to_owned(),
            " cannot add declarations of its own.".to_owned(),
        ]);
        let declaration = format!("{}: ", item.name);
        quote! {
            #(#[doc = #doc])*
            #[must_use]
            pub fn #setter(mut self, value: impl ::core::fmt::Display) -> Self {
                let value = value.to_string();
                if value.contains([';', '{', '}', '\n', '\r']) {
                    return self;
                }
                if !self.0.is_empty() {
                    self.0.push(' ');
                }
                self.0.push_str(#declaration);
                self.0.push_str(&value);
                self.0.push(';');
                self
            }
        }
    });
    let doc = format!(
        " CSS custom properties of [`{element}`] for its `style` attribute, in call order."
    );
    quote! {
        #[doc = #doc]
        #[derive(Debug, Clone, Default, PartialEq, Eq)]
        pub struct #id(String);

        impl #id {
            /// No declarations.
            #[must_use]
            pub fn new() -> Self {
                Self::default()
            }
            #(#setters)*
        }

        impl ::core::fmt::Display for #id {
            fn fmt(&self, f: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
                f.write_str(&self.0)
            }
        }

        impl From<#id> for Option<String> {
            fn from(style: #id) -> Self {
                Some(style.0)
            }
        }
    }
}

/// `selector(host)` for a part or state name enum; nothing for other kinds.
pub(super) fn selector(enum_name: &Ident, suffix: &str) -> Option<TokenStream> {
    let (pattern, doc) = match suffix {
        "Part" => ("{host}::part({})", " `host::part(name)`."),
        "State" => ("{host}:state({})", " `host:state(name)`."),
        _ => return None,
    };
    Some(quote! {
        impl #enum_name {
            #[doc = #doc]
            #[must_use]
            pub fn selector(self, host: &str) -> String {
                format!(#pattern, self.as_str())
            }
        }
    })
}

use super::{
    Deprecated,
    Element,
    Ident,
    Named,
    Names,
    TokenStream,
    TypeNames,
    deprecation,
    expect_deprecated,
    field_base,
    field_ident,
    format_ident,
    pascal,
    quote,
};

/// Generated type names for the style lists, `None` when no element has
/// entries of that kind.
pub(super) struct StyleTypes {
    pub(super) slot: Option<Ident>,
    pub(super) part: Option<Ident>,
    pub(super) css_property: Option<Ident>,
    pub(super) state: Option<Ident>,
}

impl StyleTypes {
    pub(super) fn new(elements: &[Element], taken: &mut TypeNames) -> Self {
        let mut any = |list: fn(&Element) -> bool, base: &str| {
            elements.iter().any(list).then(|| taken.fresh(base))
        };
        Self {
            slot: any(|e| !e.style.slots.is_empty(), "Slot"),
            part: any(|e| !e.style.parts.is_empty(), "Part"),
            css_property: any(|e| !e.style.css_properties.is_empty(), "CssProperty"),
            state: any(|e| !e.style.states.is_empty(), "State"),
        }
    }

    pub(super) fn structs(&self) -> TokenStream {
        let named = |id: Option<&Ident>, doc: &str| {
            id.map(|id| {
                quote! {
                    #[doc = #doc]
                    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
                    pub struct #id {
                        pub name: &'static str,
                        /// The first line of the description, empty when absent.
                        pub description: &'static str,
                    }
                }
            })
        };
        let slot = named(self.slot.as_ref(), " A slot; `\"\"` is the default one.");
        let part = named(self.part.as_ref(), " A CSS shadow part.");
        let state = named(self.state.as_ref(), " A CSS custom state.");
        let css_property = self.css_property.as_ref().map(|id| {
            quote! {
                /// A CSS custom property the element reads.
                #[derive(Debug, Clone, Copy, PartialEq, Eq)]
                pub struct #id {
                    pub name: &'static str,
                    /// The first line of the description, empty when absent.
                    pub description: &'static str,
                    pub syntax: Option<&'static str>,
                    pub default: Option<&'static str>,
                }
            }
        });
        quote! { #slot #part #css_property #state }
    }
}

/// `SLOTS`, `PARTS`, `CSS_PROPERTIES`, `STATES` of `element` and the enums of
/// the last three; nothing for an empty list.
pub(super) fn style(
    element: &Element,
    name: &Ident,
    types: &StyleTypes,
    taken: &mut TypeNames,
) -> TokenStream {
    let style = &element.style;
    let named = |id: Option<&Ident>, list: &[Named]| {
        let entries = list.iter().map(|item| {
            let (item_name, description) = (&item.name, &item.description);
            quote! { #id { name: #item_name, description: #description } }
        });
        quote! { &[#(#entries),*] }
    };
    let mut consts = Vec::new();
    let mut enums = Vec::new();
    let mut push = |id: Option<&Ident>,
                    entries: TokenStream,
                    constant: &str,
                    doc: &str,
                    variant: Option<(&str, StyleNames<'_>)>| {
        let Some(id) = id else {
            return;
        };
        let constant = format_ident!("{constant}");
        consts.push(quote! { #[doc = #doc] pub const #constant: &[#id] = #entries; });
        if let Some((suffix, names)) = variant {
            let enum_name = taken.fresh(&format!("{name}{suffix}"));
            enums.push(name_enum(&enum_name, name, &names));
            enums.extend(selector(&enum_name, suffix));
        }
    };
    if !style.slots.is_empty() {
        push(
            types.slot.as_ref(),
            named(types.slot.as_ref(), &style.slots),
            "SLOTS",
            " Slots, own and inherited.",
            None,
        );
    }
    if !style.parts.is_empty() {
        push(
            types.part.as_ref(),
            named(types.part.as_ref(), &style.parts),
            "PARTS",
            " CSS shadow parts, own and inherited.",
            Some(("Part", names(&style.parts))),
        );
    }
    if !style.css_properties.is_empty() {
        let id = types.css_property.as_ref();
        let entries = style.css_properties.iter().map(|item| {
            let (item_name, description) = (&item.name, &item.description);
            let syntax = optional(item.syntax.as_deref());
            let default = optional(item.default.as_deref());
            quote! {
                #id { name: #item_name, description: #description, syntax: #syntax, default: #default }
            }
        });
        let property_names = style
            .css_properties
            .iter()
            .map(|item| (item.name.as_str(), None))
            .collect();
        push(
            id,
            quote! { &[#(#entries),*] },
            "CSS_PROPERTIES",
            " CSS custom properties, own and inherited.",
            Some(("CssVar", property_names)),
        );
    }
    if !style.states.is_empty() {
        push(
            types.state.as_ref(),
            named(types.state.as_ref(), &style.states),
            "STATES",
            " CSS custom states, own and inherited.",
            Some(("State", names(&style.states))),
        );
    }
    if !style.css_properties.is_empty() {
        enums.push(style_builder(
            element.tag.as_str(),
            name,
            &style.css_properties,
            taken,
        ));
    }
    if consts.is_empty() {
        return TokenStream::new();
    }
    let allow = expect_deprecated(element.deprecated.as_ref());
    quote! {
        #allow
        impl #name { #(#consts)* }
        #(#enums)*
    }
}

/// Style names and their deprecations, in manifest order.
pub(super) type StyleNames<'a> = Vec<(&'a str, Option<&'a Deprecated>)>;

pub(super) fn names(list: &[Named]) -> StyleNames<'_> {
    list.iter()
        .map(|item| (item.name.as_str(), item.deprecated.as_ref()))
        .collect()
}

pub(super) fn optional(value: Option<&str>) -> TokenStream {
    value.map_or_else(|| quote! { None }, |value| quote! { Some(#value) })
}

/// An enum of `names` with `as_str`, one variant per name.
pub(super) fn name_enum(
    enum_name: &Ident,
    element: &Ident,
    names: &[(&str, Option<&Deprecated>)],
) -> TokenStream {
    let mut taken = Names::default();
    let variants: Vec<Ident> = names
        .iter()
        .map(|(item, _)| format_ident!("{}", taken.fresh(&pascal(item))))
        .collect();
    let marks: Vec<Option<TokenStream>> = names
        .iter()
        .map(|(_, deprecated)| deprecation(*deprecated))
        .collect();
    let allow = marks.iter().any(Option::is_some).then(
        || quote! { #[expect(deprecated, reason = "the manifest deprecates it")] },
    );
    let names = names.iter().map(|(item, _)| item);
    let doc = format!(" Names of [`{element}`].");
    quote! {
        #[doc = #doc]
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum #enum_name {
            #(#marks #variants,)*
        }

        #allow
        impl #enum_name {
            /// The name as CSS spells it.
            #[must_use]
            pub const fn as_str(self) -> &'static str {
                match self {
                    #(Self::#variants => #names,)*
                }
            }
        }
    }
}

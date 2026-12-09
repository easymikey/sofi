//! CSS helpers: typed custom property builders and part/state selectors.

use crate::model::CssCustomProperty;

/// `XxxStyle`: one setter per custom property of `element`, collecting
/// `--name: value;` declarations for the `style` attribute. A repeated setter
/// replaces its declaration; `From<XxxStyle> for String` feeds `.style(..)`.
pub(super) fn style_builder(
    tag: &str,
    element: &Ident,
    properties: &[CssCustomProperty],
    (taken, opt_str): (&mut TypeNames, Option<&Ident>),
) -> TokenStream {
    if properties.is_empty() {
        return TokenStream::new();
    }
    let id = taken.fresh(&format!("{element}Style"));
    let prefix = format!("--{tag}-");
    let setters = properties.iter().scan(
        Names::taking(["new", "set", "fmt", "into", "from"]),
        |names, item| {
            let short = item
                .name
                .strip_prefix(&prefix)
                .or_else(|| item.name.strip_prefix("--"))
                .unwrap_or(&item.name);
            let setter = field_ident(&names.fresh(&field_base(short)));
            let paragraphs: Vec<String> = [
                Some(format!("Sets `{}`.", code_text(&item.name))),
                (!item.description.is_empty()).then(|| item.description.clone()),
                item.syntax.as_ref().map(|syntax| format!("Syntax: `{}`.", code_text(syntax))),
                item.default.as_ref().map(|default| format!("Default: `{}`.", code_text(default))),
                Some(
                    "A value holding `;`, `{`, `}` or a line break is dropped, so it\n\
                     cannot add declarations of its own."
                        .to_owned(),
                ),
            ]
            .into_iter()
            .flatten()
            .collect();
            let doc = docs(Some(&paragraphs.join("\n\n")));
            let name = &item.name;
            Some(quote! {
                #doc
                #[must_use]
                pub fn #setter(self, value: impl ::core::fmt::Display) -> Self {
                    self.set(#name, value)
                }
            })
        },
    );
    let doc = format!(
        " CSS custom properties of [`{element}`] for its `style` attribute, in call order."
    );
    let opt_str_impl = opt_str.map(|opt_str| {
        quote! {
            impl #opt_str for #id {
                fn as_opt_cow(&self) -> Option<std::borrow::Cow<'_, str>> {
                    Some(std::borrow::Cow::Owned(self.to_string()))
                }
            }
        }
    });
    quote! {
        #[doc = #doc]
        #[derive(Debug, Clone, Default, PartialEq, Eq)]
        pub struct #id(Vec<(&'static str, String)>);

        impl #id {
            /// No declarations.
            #[must_use]
            pub fn new() -> Self {
                Self::default()
            }

            #[must_use]
            fn set(mut self, name: &'static str, value: impl ::core::fmt::Display) -> Self {
                let value = value.to_string();
                if !value.contains([';', '{', '}', '\n', '\r']) {
                    self.0.retain(|(existing, _)| *existing != name);
                    self.0.push((name, value));
                }
                self
            }
            #(#setters)*
        }

        impl ::core::fmt::Display for #id {
            fn fmt(&self, f: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
                self.0.iter().enumerate().try_for_each(|(index, (name, value))| {
                    if index > 0 {
                        f.write_str(" ")?;
                    }
                    write!(f, "{name}: {value};")
                })
            }
        }

        impl ::core::convert::From<#id> for String {
            fn from(style: #id) -> Self {
                style.to_string()
            }
        }
        #opt_str_impl
    }
}

/// `selector(host)` for a part or state name enum; nothing when `selector` is `None`.
fn selector(enum_name: &Ident, selector: Option<(&str, &str)>) -> Option<TokenStream> {
    let (pattern, doc) = selector?;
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
    Deprecated, Element, Ident, Named, Names, TokenStream, TypeNames, code_text, deprecation, docs,
    field_base, field_ident, format_ident, pascal, quote,
};

/// Generated type names for the style lists, `None` when no element has
/// entries of that kind.
pub(super) struct StyleTypes {
    pub(super) slot: Option<Ident>,
    pub(super) part: Option<Ident>,
    pub(super) css_property: Option<Ident>,
    pub(super) state: Option<Ident>,
    pub(super) meta: bool,
}

impl StyleTypes {
    pub(super) fn new(elements: &[Element], taken: &mut TypeNames, meta: bool) -> Self {
        style_types(elements, taken, meta)
    }

    pub(super) fn structs(&self) -> TokenStream {
        let none = quote! {};
        let slot = named_struct(self.slot.as_ref(), " A slot; `\"\"` is the default one.", &none);
        let part = named_struct(self.part.as_ref(), " A CSS shadow part.", &none);
        let state = named_struct(self.state.as_ref(), " A CSS custom state.", &none);
        let css_property = named_struct(
            self.css_property.as_ref(),
            " A CSS custom property the element reads.",
            &quote! {
                pub syntax: Option<&'static str>,
                pub default: Option<&'static str>,
            },
        );
        quote! { #slot #part #css_property #state }
    }
}

/// A fresh type name from `base` when any of `elements` has entries of the
/// kind `list` checks.
fn style_type(
    elements: &[Element],
    names: &mut TypeNames,
    list: fn(&Element) -> bool,
    base: &str,
) -> Option<Ident> {
    elements.iter().any(list).then(|| names.fresh(base))
}

/// The struct `id` of a name and description entry, documented by `doc`.
/// `extra` fields follow the name and description.
fn style_types(elements: &[Element], taken: &mut TypeNames, meta: bool) -> StyleTypes {
    if !meta {
        return StyleTypes { slot: None, part: None, css_property: None, state: None, meta: false };
    }
    StyleTypes {
        slot: style_type(elements, taken, |e| !e.style.slots.is_empty(), "Slot"),
        part: style_type(elements, taken, |e| !e.style.parts.is_empty(), "Part"),
        css_property: style_type(
            elements,
            taken,
            |e| !e.style.css_custom_properties.is_empty(),
            "CssProperty",
        ),
        state: style_type(elements, taken, |e| !e.style.states.is_empty(), "State"),
        meta: true,
    }
}

fn named_struct(id: Option<&Ident>, doc: &str, extra: &TokenStream) -> Option<TokenStream> {
    id.map(|id| {
        quote! {
            #[doc = #doc]
            #[derive(Debug, Clone, Copy, PartialEq, Eq)]
            pub struct #id {
                pub name: &'static str,
                /// The first line of the description, empty when absent.
                pub description: &'static str,
                #extra
            }
        }
    })
}

/// The `&[id { .. }]` slice of the entries of `list`.
fn named_entries(id: Option<&Ident>, list: &[Named]) -> TokenStream {
    let entries = list.iter().map(|item| {
        let (item_name, description) = (&item.name, &item.description);
        quote! { #id { name: #item_name, description: #description } }
    });
    quote! { &[#(#entries),*] }
}

#[derive(Clone, Copy)]
enum StyleNameKind {
    Part,
    CssCustomProperty,
    State,
}

struct StyleNameSpec {
    suffix: &'static str,
    what: &'static str,
    selector: Option<(&'static str, &'static str)>,
}

impl StyleNameKind {
    const fn spec(self) -> StyleNameSpec {
        match self {
            Self::Part => StyleNameSpec {
                suffix: "Part",
                what: "CSS shadow parts",
                selector: Some(("{host}::part({})", " `host::part(name)`.")),
            },
            Self::CssCustomProperty => StyleNameSpec {
                suffix: "CssProperty",
                what: "CSS custom properties",
                selector: None,
            },
            Self::State => StyleNameSpec {
                suffix: "State",
                what: "Names",
                selector: Some(("{host}:state({})", " `host:state(name)`.")),
            },
        }
    }
}

/// The name enum of `names` and its `selector`, if any.
fn style_enums(
    name: &Ident,
    kind: StyleNameKind,
    names: &[(&str, Option<&Deprecated>)],
    taken: &mut TypeNames,
) -> Vec<TokenStream> {
    let StyleNameSpec { suffix, what, selector: sel } = kind.spec();
    let enum_name = taken.fresh(&format!("{name}{suffix}"));
    let items: Vec<_> =
        names.iter().map(|(item, deprecated)| (*item, deprecation(*deprecated))).collect();
    let doc = format!(" {what} of [`{name}`].");
    std::iter::once(name_enum(&enum_name, &doc, " The name as CSS spells it.", &items))
        .chain(selector(&enum_name, sel))
        .collect()
}

/// `SLOTS`, `PARTS`, `CSS_PROPERTIES`, `STATES` of `element` and the enums of
/// the last three (when `meta` is enabled), plus the `*Style` CSS builder;
/// nothing for an empty list.
pub(super) fn style(
    element: &Element,
    name: &Ident,
    types: &StyleTypes,
    (taken, opt_str): (&mut TypeNames, Option<&Ident>),
) -> TokenStream {
    let style = &element.style;
    if !types.meta {
        return style_builder(
            element.tag.as_str(),
            name,
            &style.css_custom_properties,
            (taken, opt_str),
        );
    }
    let css_id = types.css_property.as_ref();
    let css_entries = style.css_custom_properties.iter().map(|item| {
        let (item_name, description) = (&item.name, &item.description);
        let syntax = optional(item.syntax.as_deref());
        let default = optional(item.default.as_deref());
        quote! {
            #css_id { name: #item_name, description: #description, syntax: #syntax, default: #default }
        }
    });
    let css_entries = quote! { &[#(#css_entries),*] };
    let property_names =
        style.css_custom_properties.iter().map(|item| (item.name.as_str(), None)).collect();
    let (consts, groups): (Vec<TokenStream>, Vec<Vec<TokenStream>>) = [
        (!style.slots.is_empty()).then(|| {
            (
                types.slot.as_ref(),
                named_entries(types.slot.as_ref(), &style.slots),
                "SLOTS",
                " Slots, own and inherited.",
                None,
            )
        }),
        (!style.parts.is_empty()).then(|| {
            (
                types.part.as_ref(),
                named_entries(types.part.as_ref(), &style.parts),
                "PARTS",
                " CSS shadow parts, own and inherited.",
                Some((StyleNameKind::Part, names(&style.parts))),
            )
        }),
        (!style.css_custom_properties.is_empty()).then_some((
            css_id,
            css_entries,
            "CSS_PROPERTIES",
            " CSS custom properties, own and inherited.",
            Some((StyleNameKind::CssCustomProperty, property_names)),
        )),
        (!style.states.is_empty()).then(|| {
            (
                types.state.as_ref(),
                named_entries(types.state.as_ref(), &style.states),
                "STATES",
                " CSS custom states, own and inherited.",
                Some((StyleNameKind::State, names(&style.states))),
            )
        }),
    ]
    .into_iter()
    .flatten()
    .filter_map(
        |(id, entries, constant, doc, variant): (
            Option<&Ident>,
            _,
            &str,
            &str,
            Option<(StyleNameKind, StyleNames<'_>)>,
        )| {
            let id = id?;
            let constant = format_ident!("{constant}");
            let item = quote! { #[doc = #doc] pub const #constant: &[#id] = #entries; };
            let enums: Vec<TokenStream> = variant
                .into_iter()
                .flat_map(|(kind, names)| style_enums(name, kind, &names, taken))
                .collect();
            Some((item, enums))
        },
    )
    .unzip();
    let enums: Vec<TokenStream> = groups
        .into_iter()
        .flatten()
        .chain((!style.css_custom_properties.is_empty()).then(|| {
            style_builder(
                element.tag.as_str(),
                name,
                &style.css_custom_properties,
                (taken, opt_str),
            )
        }))
        .collect();
    if consts.is_empty() {
        return quote! { #(#enums)* };
    }
    quote! {
        impl #name { #(#consts)* }
        #(#enums)*
    }
}

/// Scans `--<token-name>:` custom property declarations from `css_files` and
/// emits `pub mod tokens { pub const ...: &str = "var(--...)"; }`.
pub(super) fn tokens_module(css_files: &[String], strip_prefix: Option<&str>) -> TokenStream {
    let tokens: std::collections::BTreeSet<String> =
        css_files.iter().flat_map(|css| scan_css_tokens(css)).collect();
    if tokens.is_empty() {
        return TokenStream::new();
    }
    let (_, names) = Names::default().thread(&tokens.iter().collect::<Vec<_>>(), |taken, token| {
        taken.fresh(&token_const_name(token, strip_prefix))
    });
    let consts = tokens.iter().zip(names).map(|(token, const_name)| {
        let ident = format_ident!("{const_name}");
        let doc = format!(" CSS custom property `{token}`.");
        let value = format!("var({token})");
        quote! {
            #[doc = #doc]
            pub const #ident: &str = #value;
        }
    });
    quote! {
        /// CSS custom property design tokens.
        pub mod tokens {
            #(#consts)*
        }
    }
}

fn next_css_chunk<'a>(rest: &mut &'a str) -> Option<&'a str> {
    if rest.is_empty() {
        return None;
    }
    let Some((before, after)) = rest.split_once("/*") else {
        return Some(core::mem::take(rest));
    };
    *rest = after.split_once("*/").map(|(_, tail)| tail).unwrap_or("");
    Some(before)
}

fn strip_css_comments(mut rest: &str) -> String {
    core::iter::from_fn(|| next_css_chunk(&mut rest)).collect()
}

fn is_css_ident_char(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')
}

fn is_token_boundary(prev: Option<u8>) -> bool {
    prev.is_none_or(|b| b.is_ascii_whitespace() || matches!(b, b'{' | b';'))
}

fn scan_css_tokens(css: &str) -> std::collections::BTreeSet<String> {
    let cleaned = strip_css_comments(css);
    let bytes = cleaned.as_bytes();
    let mut tokens = std::collections::BTreeSet::new();
    let mut pos = 0;
    while let Some(rel) = cleaned.get(pos..).and_then(|s| s.find("--")) {
        pos = step_css_token(&cleaned, bytes, pos + rel, &mut tokens);
    }
    tokens
}

fn step_css_token(
    cleaned: &str,
    bytes: &[u8],
    start: usize,
    tokens: &mut std::collections::BTreeSet<String>,
) -> usize {
    let prev = start.checked_sub(1).and_then(|idx| bytes.get(idx).copied());
    match parse_token_at(cleaned, bytes, start, prev) {
        Some((name, next)) => {
            crate::claim(tokens, name);
            next
        }
        None => start + 2,
    }
}

fn parse_token_at(
    cleaned: &str,
    bytes: &[u8],
    start: usize,
    prev: Option<u8>,
) -> Option<(String, usize)> {
    if !is_token_boundary(prev) {
        return None;
    }
    let after_dashes = start + 2;
    let len = bytes.get(after_dashes..)?.iter().take_while(|&&b| is_css_ident_char(b)).count();
    if len == 0 {
        return None;
    }
    let end = after_dashes + len;
    let tail = cleaned.get(end..)?.trim_start();
    if !tail.starts_with(':') {
        return None;
    }
    Some((cleaned.get(start..end)?.to_owned(), end))
}

fn token_const_name(token: &str, strip_prefix: Option<&str>) -> String {
    use heck::ToShoutySnakeCase;

    let raw = token.strip_prefix("--").unwrap_or(token);
    let prefix = strip_prefix.map(|p| p.strip_prefix("--").unwrap_or(p)).filter(|p| !p.is_empty());
    let trimmed =
        prefix.and_then(|p| raw.strip_prefix(p)).filter(|rest| !rest.is_empty()).unwrap_or(raw);
    let ascii = deunicode::deunicode_with_tofu(trimmed, "_");
    let shouty = ascii.to_shouty_snake_case();
    if shouty.is_empty() {
        "TOKEN".to_owned()
    } else if shouty.bytes().next().is_some_and(|b| b.is_ascii_digit()) {
        format!("_{shouty}")
    } else {
        shouty
    }
}

/// Style names and their deprecations, in manifest order.
pub(super) type StyleNames<'a> = Vec<(&'a str, Option<&'a Deprecated>)>;

pub(super) fn names(list: &[Named]) -> StyleNames<'_> {
    list.iter().map(|item| (item.name.as_str(), item.deprecated.as_ref())).collect()
}

pub(super) fn optional(value: Option<&str>) -> TokenStream {
    value.map(|value| quote! { Some(#value) }).unwrap_or_else(|| quote! { None })
}

/// An enum documented by `doc`, one variant per name, each with its attribute
/// (a deprecation or a doc); `as_str`, documented by `as_str_doc`, gives the
/// name back.
pub(super) fn name_enum(
    enum_name: &Ident,
    doc: &str,
    as_str_doc: &str,
    items: &[(&str, Option<TokenStream>)],
) -> TokenStream {
    let variants: Vec<Ident> = items
        .iter()
        .scan(Names::default(), |taken, (item, _)| {
            Some(format_ident!("{}", taken.fresh(&pascal(item))))
        })
        .collect();
    let names = items.iter().map(|(item, _)| item);
    let marks = items.iter().map(|(_, mark)| mark);
    quote! {
        #[doc = #doc]
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum #enum_name {
            #(#marks #variants,)*
        }

        impl #enum_name {
            #[doc = #as_str_doc]
            #[must_use]
            pub const fn as_str(self) -> &'static str {
                match self {
                    #(Self::#variants => #names,)*
                }
            }
        }

        impl ::core::fmt::Display for #enum_name {
            fn fmt(&self, f: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
                f.write_str(self.as_str())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn style_builder_reserves_private_set_helper_and_delegates_setters() {
        let props = [
            CssCustomProperty {
                name: "--x-set".to_owned(),
                description: String::new(),
                syntax: None,
                default: None,
            },
            CssCustomProperty {
                name: "--x-color".to_owned(),
                description: String::new(),
                syntax: None,
                default: None,
            },
        ];
        let mut taken = TypeNames(Names::default());
        let code =
            style_builder("x", &format_ident!("XWidget"), &props, (&mut taken, None)).to_string();
        assert!(code.contains("fn set (mut self"), "{code}");
        assert!(code.contains("pub fn set_2 (self"), "{code}");
        assert!(code.contains("self . set (\"--x-set\" , value)"), "{code}");
        assert!(code.contains("pub fn color (self"), "{code}");
        assert!(code.contains("self . set (\"--x-color\" , value)"), "{code}");
    }
}

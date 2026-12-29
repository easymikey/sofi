//! CSS helpers: typed custom property builders and part/state selectors.

mod sheet;

use heck::ToShoutySnakeCase;
use proc_macro2::{Ident, TokenStream};
use quote::{format_ident, quote};

use crate::{
    engine::{
        Seen, docs,
        ident::{self, Names, TypeNames},
    },
    ir::{CssCustomProperty, Deprecated, Element, Named},
};

/// `XxxStyle`: one setter per custom property of `element`, collecting
/// `--name: value;` declarations for the `style` attribute. A repeated setter
/// replaces its declaration; `From<XxxStyle> for String` feeds `.style(..)`.
fn style_builder(
    tag: &str,
    element: &Ident,
    properties: &[CssCustomProperty],
    (taken, opt_str): (&mut TypeNames, &Ident),
) -> TokenStream {
    if properties.is_empty() {
        return TokenStream::new();
    }
    let id = taken.fresh(&format!("{element}Style"));
    let prefix = format!("--{tag}-");
    let setters = properties.iter().scan(
        Names::from_bases(&["new", "set", "fmt", "into", "from"]),
        |names, item| {
            let short = item
                .name
                .strip_prefix(&prefix)
                .or_else(|| item.name.strip_prefix("--"))
                .unwrap_or(&item.name);
            let setter = names.fresh_field(&ident::snake(short));
            let paragraphs: Vec<String> = [
                Some(format!("Sets `{}`.", docs::code(&item.name))),
                (!item.description.is_empty()).then(|| item.description.clone()),
                item.syntax.as_ref().map(|syntax| format!("Syntax: `{}`.", docs::code(syntax))),
                item.default.as_ref().map(|default| format!("Default: `{}`.", docs::code(default))),
                Some(
                    "A value holding `;`, `{`, `}`, a line break or a trailing backslash is dropped, so it\n\
                     cannot add declarations of its own."
                        .to_owned(),
                ),
            ]
            .into_iter()
            .flatten()
            .collect();
            let doc = docs::description(Some(&paragraphs.join("\n\n")));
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
    quote! {
        #[doc = #doc]
        #[derive(Debug, Clone, Default, PartialEq, Eq)]
        #[allow(dead_code)]
        pub struct #id(Vec<(&'static str, String)>);

        #[allow(dead_code)]
        impl #id {
            #[doc = " No declarations."]
            #[must_use]
            pub fn new() -> Self {
                <Self as Default>::default()
            }

            #[must_use]
            fn set(mut self, name: &'static str, value: impl ::core::fmt::Display) -> Self {
                let value = value.to_string();
                if value.contains([';', '{', '}', '\n', '\r']) || value.ends_with('\\') {
                    return self;
                }
                self.0.retain(|(existing, _)| *existing != name);
                self.0.push((name, value));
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

        impl From<#id> for String {
            fn from(style: #id) -> Self {
                style.to_string()
            }
        }
        impl #opt_str for #id {
            fn as_opt_cow(&self) -> Option<std::borrow::Cow<'_, str>> {
                Some(std::borrow::Cow::Owned(self.to_string()))
            }
        }
    }
}

/// `selector(host)` for a part or state name enum; nothing when `selector` is `None`.
fn selector_method(enum_name: &Ident, selector: Option<(&str, &str)>) -> Option<TokenStream> {
    let (pattern, doc) = selector?;
    Some(quote! {
        #[allow(dead_code, deprecated)]
        impl #enum_name {
            #[doc = #doc]
            #[must_use]
            pub fn selector(self, host: &str) -> String {
                format!(#pattern, self.as_str())
            }
        }
    })
}

#[derive(Clone, Copy)]
enum NameKind {
    Part,
    CssCustomProperty,
    State,
}

struct NameSpec {
    enum_suffix: &'static str,
    description: &'static str,
    selector: Option<(&'static str, &'static str)>,
}

impl NameKind {
    const fn spec(self) -> NameSpec {
        match self {
            Self::Part => NameSpec {
                enum_suffix: "Part",
                description: "CSS shadow parts",
                selector: Some(("{host}::part({})", " `host::part(name)`.")),
            },
            Self::CssCustomProperty => NameSpec {
                enum_suffix: "CssProperty",
                description: "CSS custom properties",
                selector: None,
            },
            Self::State => NameSpec {
                enum_suffix: "State",
                description: "Names",
                selector: Some(("{host}:state({})", " `host:state(name)`.")),
            },
        }
    }
}

/// The name enum of `names` and its `selector`, if any.
fn style_enums(
    name: &Ident,
    kind: NameKind,
    names: &[(&str, Option<&Deprecated>)],
    taken: &mut TypeNames,
) -> TokenStream {
    if names.is_empty() {
        return TokenStream::new();
    }
    let NameSpec { enum_suffix, description, selector } = kind.spec();
    let enum_name = taken.fresh(&format!("{name}{enum_suffix}"));
    let items: Vec<_> =
        names.iter().map(|(item, deprecated)| (*item, docs::deprecation(*deprecated))).collect();
    let doc = format!(" {description} of [`{name}`].");
    let enum_code = name_enum(&enum_name, &doc, " The name as CSS spells it.", &items);
    let selector_code = selector_method(&enum_name, selector);
    quote! { #enum_code #selector_code }
}

/// Generate typed selectors and setters without embedding reflection tables.
pub(in crate::engine) fn style(
    element: &Element,
    name: &Ident,
    (taken, opt_str): (&mut TypeNames, &Ident),
) -> TokenStream {
    let style = &element.style;
    let properties = &style.css_custom_properties;
    let parts = style_enums(name, NameKind::Part, &names(&style.parts), taken);
    let prop_names: Vec<_> = properties.iter().map(|item| (item.name.as_str(), None)).collect();
    let props = style_enums(name, NameKind::CssCustomProperty, &prop_names, taken);
    let states = style_enums(name, NameKind::State, &names(&style.states), taken);
    let builder = style_builder(element.tag.as_str(), name, properties, (taken, opt_str));
    quote! { #parts #props #states #builder }
}

/// Scans `--<token-name>:` custom property declarations from `css_files` and
/// emits `pub mod tokens { pub const ...: &str = "var(--...)"; }`.
pub(in crate::engine) fn tokens_module(
    css_files: &[String],
    strip_prefix: Option<&str>,
) -> TokenStream {
    token_declarations(&sheet::parse(css_files).tokens, &|token| {
        token_const_name(token, strip_prefix)
    })
}

fn token_declarations(tokens: &Seen<String>, name: &dyn Fn(&str) -> String) -> TokenStream {
    if tokens.is_empty() {
        return TokenStream::new();
    }
    let mut taken = Names::default();
    let consts = tokens.iter().map(|token| {
        let ident = format_ident!("{}", taken.fresh(&name(token)));
        let doc = format!(" CSS custom property `{}`.", docs::code(token));
        let css_ident = sheet::css_identifier(token);
        let value = format!("var({css_ident})");
        quote! {
            #[doc = #doc]
            pub const #ident: &str = #value;
        }
    });
    quote! {
        #[doc = " CSS custom property design tokens."]
        #[allow(dead_code)]
        pub mod tokens {
            #(#consts)*
        }
    }
}

/// Emits the shared vocabulary of the stylesheets served by a Cargo bundle.
#[cfg(feature = "build")]
pub(in crate::engine) fn bundle_tokens(css: &[String]) -> TokenStream {
    let sheet::Vocabulary { tokens, themes } = sheet::parse(css);
    let tokens = token_declarations(&tokens, &|token| {
        let short = token.split_once("__").map(|(_, local)| local).unwrap_or(token);
        token_const_name(short, None)
    });
    if themes.is_empty() {
        return tokens;
    }
    let theme = enum_values(
        &format_ident!("Theme"),
        "Theme classes declared by the bundled CSS.",
        "The class name to put on a theme container.",
        &mut themes.iter().map(|(name, class)| (name.as_str(), class.as_str(), None)),
    );
    quote! { #tokens #theme }
}

fn token_const_name(token: &str, strip_prefix: Option<&str>) -> String {
    let raw = token.strip_prefix("--").unwrap_or(token);
    let prefix = strip_prefix.map(|p| p.strip_prefix("--").unwrap_or(p)).filter(|p| !p.is_empty());
    let trimmed =
        prefix.and_then(|p| raw.strip_prefix(p)).filter(|rest| !rest.is_empty()).unwrap_or(raw);
    let ascii = deunicode::deunicode_with_tofu(trimmed, "_");
    let shouty = ascii.to_shouty_snake_case();
    match shouty.as_bytes().first() {
        None => "TOKEN".to_owned(),
        Some(b'0'..=b'9') => format!("_{shouty}"),
        Some(_) => shouty,
    }
}

/// Style names and their deprecations, in manifest order.
type StyleNames<'a> = Vec<(&'a str, Option<&'a Deprecated>)>;

fn names(list: &[Named]) -> StyleNames<'_> {
    list.iter().map(|item| (item.name.as_str(), item.deprecated.as_ref())).collect()
}

/// An enum documented by `doc`, one variant per name, each with its attribute
/// (a deprecation or a doc); `as_str`, documented by `as_str_doc`, gives the
/// name back.
pub(in crate::engine) fn name_enum(
    enum_name: &Ident,
    doc: &str,
    as_str_doc: &str,
    items: &[(&str, Option<TokenStream>)],
) -> TokenStream {
    enum_values(
        enum_name,
        doc,
        as_str_doc,
        &mut items.iter().map(|(item, mark)| (*item, *item, mark.as_ref())),
    )
}

fn enum_values<'a>(
    enum_name: &Ident,
    doc: &str,
    as_str_doc: &str,
    items: &mut dyn Iterator<Item = (&'a str, &'a str, Option<&'a TokenStream>)>,
) -> TokenStream {
    let mut taken = Names::default();
    let (variants, (names, marks)): (Vec<_>, (Vec<_>, Vec<_>)) = items
        .map(|(name, value, mark)| {
            (format_ident!("{}", taken.fresh(&ident::pascal(name))), (value, mark))
        })
        .unzip();
    quote! {
        #[doc = #doc]
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        #[allow(dead_code)]
        pub enum #enum_name {
            #(#marks #variants,)*
        }

        #[allow(dead_code, deprecated)]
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
fn inherent(item: &syn::Item) -> Option<&[syn::ImplItem]> {
    let syn::Item::Impl(block) = item else { return None };
    block.trait_.is_none().then_some(&block.items)
}

#[cfg(test)]
fn method(item: &syn::ImplItem) -> Option<(String, bool)> {
    let syn::ImplItem::Fn(method) = item else { return None };
    Some((method.sig.ident.to_string(), matches!(method.vis, syn::Visibility::Public(_))))
}

#[cfg(test)]
mod tests {
    use quote::format_ident;

    use crate::{
        engine::{
            css::{inherent, method, style_builder},
            ident::TypeNames,
        },
        ir::CssCustomProperty,
    };

    #[test]
    fn style_builder_reserves_private_set_helper_and_delegates_setters() {
        let props = ["--x-set", "--x-color"].map(|name| CssCustomProperty {
            name: name.to_owned(),
            description: String::new(),
            syntax: None,
            default: None,
        });
        let mut taken = TypeNames::default();
        let tokens = style_builder(
            "x",
            &format_ident!("XWidget"),
            &props,
            (&mut taken, &format_ident!("OptStr")),
        );
        let file = syn::parse2::<syn::File>(tokens).unwrap();
        let methods: Vec<_> =
            file.items.iter().filter_map(inherent).flatten().filter_map(method).collect();
        assert_eq!(
            methods,
            [
                ("new".into(), true),
                ("set".into(), false),
                ("set_2".into(), true),
                ("color".into(), true)
            ]
        );
    }
}

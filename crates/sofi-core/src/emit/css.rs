// style: legacy
//! CSS helpers: typed custom property builders and part/state selectors.

use proc_macro2::{Ident, TokenStream};
use quote::quote;

use super::{Names, TypeNames, field_base, field_ident};
use crate::ir::CssProperty;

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

// style: legacy
//! Enums for literal unions and their variant names.

use super::{
    Ident,
    Names,
    TokenStream,
    UnionMember,
    docs,
    format_ident,
    pascal,
    quote,
};

pub(super) fn union_enum(
    name: &Ident,
    description: Option<&str>,
    members: &[UnionMember],
) -> TokenStream {
    let doc = docs(description);
    let variants = variants(members);
    let literals: Option<Vec<String>> = members
        .iter()
        .map(|member| match member {
            UnionMember::StringLiteral { value, .. } => Some(value.clone()),
            UnionMember::NumberLiteral { text, .. } => Some(text.clone()),
            UnionMember::String | UnionMember::Number | UnionMember::Boolean => None,
        })
        .collect();
    if let Some(literals) = literals {
        let first = variants.first().map(|v| quote! { #[default] #v, });
        let rest = variants.iter().skip(1);
        let other = other_variant(&variants);
        return quote! {
            #doc
            #[derive(Debug, Clone, Default, PartialEq, Eq)]
            #[non_exhaustive]
            pub enum #name {
                #first
                #(#rest,)*
                /// A value this version does not know, kept verbatim.
                #other(String),
            }

            impl #name {
                /// The raw attribute value; HTML output escapes it.
                #[must_use]
                pub fn as_str(&self) -> &str {
                    match self {
                        #(Self::#variants => #literals,)*
                        Self::#other(value) => value,
                    }
                }
            }
        };
    }
    // `#[default]` marks a unit first variant; a data first variant gets a
    // hand-written `Default`.
    let default_value = match members.first() {
        Some(UnionMember::String) => Some(quote! { String::new() }),
        Some(UnionMember::Number) => Some(quote! { 0.0 }),
        Some(UnionMember::Boolean) => Some(quote! { false }),
        Some(UnionMember::StringLiteral { .. } | UnionMember::NumberLiteral { .. })
        | None => None,
    };
    let derive_default = default_value.is_none().then(|| quote! { Default, });
    let defs = members
        .iter()
        .zip(&variants)
        .enumerate()
        .map(|(index, (member, v))| match member {
            UnionMember::StringLiteral { .. } | UnionMember::NumberLiteral { .. }
                if index == 0 =>
            {
                quote! { #[default] #v }
            }
            UnionMember::StringLiteral { .. } | UnionMember::NumberLiteral { .. } => {
                quote! { #v }
            }
            UnionMember::String => quote! { #v(String) },
            UnionMember::Number => quote! { #v(f64) },
            UnionMember::Boolean => quote! { #v(bool) },
        });
    let arms = members
        .iter()
        .zip(&variants)
        .map(|(member, v)| match member {
            UnionMember::StringLiteral { value, .. } => {
                quote! { Self::#v => f.write_str(#value), }
            }
            UnionMember::NumberLiteral { text, .. } => {
                quote! { Self::#v => f.write_str(#text), }
            }
            UnionMember::String => quote! { Self::#v(value) => f.write_str(value), },
            UnionMember::Number => {
                quote! { Self::#v(value) => f.write_str(&js_number(*value)), }
            }
            UnionMember::Boolean => quote! { Self::#v(value) => write!(f, "{value}"), },
        });
    let default = default_value.zip(variants.first()).map(|(value, v)| {
        quote! {
            impl Default for #name {
                fn default() -> Self {
                    Self::#v(#value)
                }
            }
        }
    });
    quote! {
        #doc
        #[derive(Debug, Clone, #derive_default PartialEq)]
        pub enum #name {
            #(#defs,)*
        }

        #default

        /// Writes the raw attribute value; HTML output escapes it.
        impl core::fmt::Display for #name {
            fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
                match self {
                    #(#arms)*
                }
            }
        }
    }
}

/// The catch-all variant of an all-literal union enum: `Other`, or
/// `OtherValue` when a literal already took `Other`.
pub(super) fn other_variant(variants: &[Ident]) -> Ident {
    if variants.iter().any(|v| v == "Other") {
        format_ident!("OtherValue")
    } else {
        format_ident!("Other")
    }
}

/// Variant names in member order; repeats numbered by [`Names`].
pub(super) fn variants(members: &[UnionMember]) -> Vec<Ident> {
    let mut taken = Names::default();
    members
        .iter()
        .map(|member| {
            let base = match member {
                UnionMember::StringLiteral {
                    label: Some(value), ..
                }
                | UnionMember::StringLiteral { value, label: None }
                | UnionMember::NumberLiteral {
                    label: Some(value), ..
                } => pascal(value),
                UnionMember::NumberLiteral { text, label: None } => {
                    let text: String = text
                        .replace('.', "_")
                        .replace('-', "Neg")
                        .chars()
                        .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
                        .collect();
                    format!("V{text}")
                }
                UnionMember::String => "String".to_owned(),
                UnionMember::Number => "Number".to_owned(),
                UnionMember::Boolean => "Boolean".to_owned(),
            };
            format_ident!("{}", taken.fresh(&base))
        })
        .collect()
}

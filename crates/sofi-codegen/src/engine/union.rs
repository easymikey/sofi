//! Emits Rust enums for TypeScript unions, including a fallback for unknown literals.

use proc_macro2::{Ident, TokenStream};
use quote::{format_ident, quote};

use crate::{
    backend::WriterHelper,
    engine::{
        Seen, docs,
        ident::{self, Names},
        json::TypeEmitter,
        record,
    },
    ir::UnionMember,
};

/// The enum `name` of `members`; `Display` of a number member calls
/// `js_number`, which goes to `emitter`.
pub(in crate::engine) fn attribute(
    name: &Ident,
    description: Option<&str>,
    members: &[UnionMember],
    emitter: &mut TypeEmitter,
) -> TokenStream {
    let doc = docs::description(description);
    let item = declaration(name, members, &variants(members), emitter);
    quote! { #doc #item }
}

/// The enum body using the variant names shared by its readers and writers.
pub(in crate::engine) fn declaration(
    name: &Ident,
    members: &[UnionMember],
    variants: &[Ident],
    emitter: &mut TypeEmitter,
) -> TokenStream {
    if members.iter().any(|member| matches!(member, UnionMember::Number)) {
        emitter.require_writer(WriterHelper::JsNumber);
    }
    let literals = members.iter().map(UnionMember::literal_text).collect::<Option<Vec<_>>>();
    if let Some(literals) = literals {
        let fallback = fallback(variants);
        let mut seen = Seen::default();
        let parse_arms = literals
            .iter()
            .zip(variants)
            .filter(|&(text, _)| record(&mut seen, *text))
            .map(|(text, variant)| quote! { #text => Self::#variant, });
        let serde_impls = emitter.serde.then(|| serde_impls(name));
        return quote! {
            #[derive(Debug, Clone, PartialEq, Eq)]
            #[non_exhaustive]
            pub enum #name {
                #(#variants,)*
                /// A value this version does not know, kept verbatim.
                #fallback(String),
            }

            impl #name {
                /// The raw attribute value; HTML output escapes it.
                #[must_use]
                pub fn as_str(&self) -> &str {
                    match self {
                        #(Self::#variants => #literals,)*
                        Self::#fallback(value) => value,
                    }
                }
            }

            impl core::fmt::Display for #name {
                fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
                    f.write_str(self.as_str())
                }
            }

            impl core::str::FromStr for #name {
                type Err = core::convert::Infallible;

                fn from_str(value: &str) -> Result<Self, <Self as core::str::FromStr>::Err> {
                    Ok(match value {
                        #(#parse_arms)*
                        other => Self::#fallback(other.to_owned()),
                    })
                }
            }

            #serde_impls
        };
    }
    let declarations = members.iter().zip(variants).map(|(member, variant)| match member {
        UnionMember::StringLiteral { .. } | UnionMember::NumberLiteral { .. } => {
            quote! { #variant }
        }
        UnionMember::String => quote! { #variant(String) },
        UnionMember::Number => quote! { #variant(f64) },
        UnionMember::Boolean => quote! { #variant(bool) },
    });
    let display_arms = members.iter().zip(variants).map(|(member, variant)| match member {
        UnionMember::StringLiteral { value, .. } => {
            quote! { Self::#variant => f.write_str(#value), }
        }
        UnionMember::NumberLiteral { text, .. } => {
            quote! { Self::#variant => f.write_str(#text), }
        }
        UnionMember::String => quote! { Self::#variant(value) => f.write_str(value), },
        UnionMember::Number => {
            quote! { Self::#variant(value) => write_js_number(f, *value), }
        }
        UnionMember::Boolean => quote! { Self::#variant(value) => write!(f, "{value}"), },
    });
    quote! {
        #[derive(Debug, Clone, PartialEq)]
        pub enum #name {
            #(#declarations,)*
        }

        /// Writes the raw attribute value; HTML output escapes it.
        impl core::fmt::Display for #name {
            fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
                match self {
                    #(#display_arms)*
                }
            }
        }
    }
}

/// Manual `Serialize` and `Deserialize` for a literal-union attribute enum
/// without `serde_derive` proc-macro overhead.
fn serde_impls(name: &Ident) -> TokenStream {
    quote! {
        impl ::serde::Serialize for #name {
            fn serialize<S: ::serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.serialize_str(self.as_str())
            }
        }

        impl<'de> ::serde::Deserialize<'de> for #name {
            fn deserialize<D: ::serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                struct Visitor;

                impl ::serde::de::Visitor<'_> for Visitor {
                    type Value = self::#name;

                    fn expecting(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
                        formatter.write_str("a string")
                    }

                    fn visit_str<E: ::serde::de::Error>(self, value: &str) -> Result<Self::Value, E> {
                        let Ok(parsed) = core::str::FromStr::from_str(value);
                        Ok(parsed)
                    }
                }

                deserializer.deserialize_str(Visitor)
            }
        }
    }
}

/// The catch-all variant prefers `Other`, then `OtherValue` with a suffix if needed.
pub(in crate::engine) fn fallback(variants: &[Ident]) -> Ident {
    if !variants.iter().any(|variant| variant == "Other") {
        return format_ident!("Other");
    }
    let name = variants
        .iter()
        .fold(Names::default(), |mut names, variant| {
            names.reserve(variant.to_string());
            names
        })
        .fresh("OtherValue");
    format_ident!("{name}")
}

/// Variant names in member order; repeats numbered by [`Names`].
pub(in crate::engine) fn variants(members: &[UnionMember]) -> Vec<Ident> {
    members
        .iter()
        .scan(Names::default(), |taken, member| {
            Some(format_ident!("{}", taken.fresh(&variant_base(member))))
        })
        .collect()
}

/// The variant name of `member` before [`Names`] numbers repeats.
fn variant_base(member: &UnionMember) -> String {
    match member {
        UnionMember::StringLiteral { label: Some(value), .. }
        | UnionMember::StringLiteral { value, label: None }
        | UnionMember::NumberLiteral { label: Some(value), .. } => ident::pascal(value),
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
    }
}

#[cfg(test)]
mod tests {
    use quote::format_ident;

    use crate::{
        engine::union::{fallback, variants},
        ir::UnionMember,
    };

    #[test]
    fn suffixes_duplicate_variants() {
        let names = variants(&[
            UnionMember::StringLiteral { value: "a-b".to_owned(), label: None },
            UnionMember::StringLiteral { value: "a_b".to_owned(), label: None },
            UnionMember::StringLiteral { value: "string".to_owned(), label: None },
            UnionMember::String,
            UnionMember::NumberLiteral { text: "-1.5".to_owned(), label: None },
            UnionMember::StringLiteral { value: "a b".to_owned(), label: None },
            UnionMember::StringLiteral { value: "sm".to_owned(), label: Some("Small".to_owned()) },
        ]);
        let names: Vec<String> = names.iter().map(ToString::to_string).collect();
        assert_eq!(names, ["AB", "AB2", "String", "String2", "VNeg1_5", "AB3", "Small"]);
    }

    #[test]
    fn catch_all_uses_the_first_free_suffix_regardless_of_variant_order() {
        let variants = ["Other", "OtherValue3", "OtherValue"].map(|name| format_ident!("{name}"));
        assert_eq!(fallback(&variants), "OtherValue2");
    }
}

//! Enums for literal unions and their variant names.

use crate::engine::{
    Ident, Names, TokenStream, TypeEmitter, UnionMember, WriterHelper, docs, format_ident, pascal,
    quote,
};

/// The enum `name` of `members`; `Display` of a number member calls
/// `js_number`, which goes to `emitter`.
pub(in crate::engine) fn union_enum(
    name: &Ident,
    description: Option<&str>,
    members: &[UnionMember],
    emitter: &mut TypeEmitter,
) -> TokenStream {
    let doc = docs(description);
    let item = named_union_enum(name, members, &variants(members), emitter);
    quote! { #doc #item }
}

/// The enum body using the variant names shared by its readers and writers.
pub(in crate::engine) fn named_union_enum(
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
        let other = other_variant(variants);
        let mut seen = crate::engine::Seen::default();
        let parse_arms = literals
            .iter()
            .zip(variants)
            .filter(|&(lit, _)| crate::engine::record(&mut seen, *lit))
            .map(|(lit, variant)| quote! { #lit => Self::#variant, });
        let serde_impls = emitter.serde.then(|| literal_serde_impls(name));
        return quote! {
            #[derive(Debug, Clone, PartialEq, Eq)]
            #[non_exhaustive]
            pub enum #name {
                #(#variants,)*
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

            impl core::fmt::Display for #name {
                fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
                    f.write_str(self.as_str())
                }
            }

            impl core::str::FromStr for #name {
                type Err = core::convert::Infallible;

                fn from_str(value: &str) -> Result<Self, Self::Err> {
                    Ok(match value {
                        #(#parse_arms)*
                        other => Self::#other(other.to_owned()),
                    })
                }
            }

            #serde_impls
        };
    }
    let defs = members.iter().zip(variants).map(|(member, v)| match member {
        UnionMember::StringLiteral { .. } | UnionMember::NumberLiteral { .. } => quote! { #v },
        UnionMember::String => quote! { #v(String) },
        UnionMember::Number => quote! { #v(f64) },
        UnionMember::Boolean => quote! { #v(bool) },
    });
    let arms = members.iter().zip(variants).map(|(member, v)| match member {
        UnionMember::StringLiteral { value, .. } => {
            quote! { Self::#v => f.write_str(#value), }
        }
        UnionMember::NumberLiteral { text, .. } => {
            quote! { Self::#v => f.write_str(#text), }
        }
        UnionMember::String => quote! { Self::#v(value) => f.write_str(value), },
        UnionMember::Number => {
            quote! { Self::#v(value) => write_js_number(f, *value), }
        }
        UnionMember::Boolean => quote! { Self::#v(value) => write!(f, "{value}"), },
    });
    quote! {
        #[derive(Debug, Clone, PartialEq)]
        pub enum #name {
            #(#defs,)*
        }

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

/// Manual `Serialize` and `Deserialize` for a literal-union attribute enum
/// without `serde_derive` proc-macro overhead.
fn literal_serde_impls(name: &Ident) -> TokenStream {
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
                    type Value = #name;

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
pub(in crate::engine) fn other_variant(variants: &[Ident]) -> Ident {
    if !variants.iter().any(|v| v == "Other") {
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
        | UnionMember::NumberLiteral { label: Some(value), .. } => pascal(value),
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
    use crate::engine::enums::other_variant;
    use quote::format_ident;

    #[test]
    fn catch_all_uses_the_first_free_suffix_regardless_of_variant_order() {
        let variants = ["Other", "OtherValue3", "OtherValue"].map(|name| format_ident!("{name}"));
        assert_eq!(other_variant(&variants), "OtherValue2");
    }
}

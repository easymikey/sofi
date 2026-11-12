// style: legacy
//! The global attributes table and the `Globals` helper code.

use super::{Element, Ident, Names, TokenStream, field_ident, quote, unused};

/// HTML global attributes, in output order after the element's own ones.
pub(super) const GLOBALS: [(&str, Global); 11] = [
    ("id", Global::Text),
    ("class", Global::Text),
    ("style", Global::Text),
    ("slot", Global::Text),
    ("role", Global::Text),
    ("title", Global::Text),
    ("hidden", Global::Flag),
    ("inert", Global::Flag),
    ("aria", Global::Pairs("aria-")),
    ("data", Global::Pairs("data-")),
    ("extra", Global::Pairs("")),
];

#[derive(Clone, Copy)]
pub(super) enum Global {
    Text,
    Flag,
    /// Name and value pairs; the name gets this prefix.
    Pairs(&'static str),
}

/// Names an inherent setter would shadow as a trait method (`new` is the
/// constructor); no field takes them, so no setter does.
pub(super) const RESERVED_METHODS: [&str; 5] =
    ["new", "default", "clone", "into", "to_string"];

/// What [`globals`] gives an element struct.
pub(super) struct Globals {
    /// The `pub` fields.
    pub(super) fields: Vec<TokenStream>,
    /// `Display` writes.
    pub(super) renders: TokenStream,
    /// The `__sofi_globals!` invocation that adds the setters.
    pub(super) setters: TokenStream,
}

/// Fields, `Display` writes and setters for the global attributes `element`
/// does not already have as its own; `owner` is its struct and `allow` the
/// lint attribute its uses of deprecated items need.
pub(super) fn globals(
    element: &Element,
    owner: &Ident,
    allow: Option<&TokenStream>,
    taken: &mut Names,
) -> Globals {
    let mut idents: Vec<(Ident, Global)> = Vec::new();
    let mut fields = Vec::new();
    let (mut texts, mut flags, mut pairs) = (Vec::new(), Vec::new(), Vec::new());
    for &(name, kind) in GLOBALS
        .iter()
        .filter(|(name, _)| element.attributes.iter().all(|own| own.name != *name))
    {
        let field = field_ident(&taken.fresh(name));
        idents.push((field.clone(), kind));
        let doc = match kind {
            Global::Pairs("") => {
                " Other attributes, written as given after all the rest.".to_owned()
            }
            Global::Pairs(prefix) => {
                format!(" `{prefix}*` attributes: names without the prefix.")
            }
            Global::Text | Global::Flag => format!(" The global `{name}` attribute."),
        };
        let ty = match kind {
            Global::Text => {
                texts.push(quote! { (#name, self.#field.as_deref()) });
                quote! { Option<String> }
            }
            Global::Flag => {
                let bare = format!(" {name}");
                flags.push(quote! { if self.#field { f.write_str(#bare)?; } });
                quote! { bool }
            }
            Global::Pairs(prefix) => {
                let start = format!(" {prefix}");
                pairs.push(quote! { write_pairs(f, #start, &self.#field)?; });
                quote! { Vec<(String, String)> }
            }
        };
        fields.push(quote! { #[doc = #doc] pub #field: #ty, });
    }
    let texts =
        (!texts.is_empty()).then(|| quote! { write_texts(f, &[#(#texts),*])?; });
    let of = |wanted: fn(Global) -> bool| -> Vec<&Ident> {
        idents
            .iter()
            .filter(|&&(_, kind)| wanted(kind))
            .map(|(field, _)| field)
            .collect()
    };
    let text = of(|kind| matches!(kind, Global::Text));
    let flag = of(|kind| matches!(kind, Global::Flag));
    let pair = of(|kind| matches!(kind, Global::Pairs(_)));
    Globals {
        fields,
        renders: quote! { #texts #(#flags)* #(#pairs)* },
        setters: quote! {
            __sofi_globals!(#allow #owner; text: #(#text),*; flag: #(#flag),*; pairs: #(#pair),*);
        },
    }
}

/// `__sofi_globals!`, which the element structs call for the setters of their
/// global attributes: one `macro_rules!` instead of a copy of each setter per
/// element.
pub(super) fn globals_macro() -> TokenStream {
    let unused = unused();
    quote! {
        /// Setters for the HTML global attributes an element struct has.
        macro_rules! __sofi_globals {
            ($(#[$allow:meta])* $ty:ident; text: $($text:ident),*; flag: $($flag:ident),*; pairs: $($pairs:ident),*) => {
                $(#[$allow])*
                #unused
                impl $ty {
                    $(
                        #[doc = concat!("Sets the global `", stringify!($text), "` attribute.")]
                        pub fn $text(self, value: impl Into<String>) -> Self {
                            Self { $text: Some(value.into()), ..self }
                        }
                    )*
                    $(
                        #[doc = concat!("Sets the global `", stringify!($flag), "` attribute.")]
                        pub fn $flag(self, value: bool) -> Self {
                            Self { $flag: value, ..self }
                        }
                    )*
                    $(
                        #[doc = concat!("Adds one `", stringify!($pairs), "` attribute.")]
                        pub fn $pairs(self, name: impl Into<String>, value: impl Into<String>) -> Self {
                            Self {
                                $pairs: self.$pairs.into_iter().chain(core::iter::once((name.into(), value.into()))).collect(),
                                ..self
                            }
                        }
                    )*
                }
            };
        }
    }
}

/// `write_texts` and `write_pairs`, which element `Display` impls call for
/// global attributes.
pub(super) fn write_globals() -> TokenStream {
    quote! {
        /// Writes ` name="value"` for each set value, the value escaped.
        fn write_texts(
            f: &mut core::fmt::Formatter<'_>,
            attributes: &[(&str, Option<&str>)],
        ) -> core::fmt::Result {
            for (name, value) in attributes {
                if let Some(value) = value {
                    f.write_str(" ")?;
                    f.write_str(name)?;
                    f.write_str("=\"")?;
                    write_escaped(f, value)?;
                    f.write_str("\"")?;
                }
            }
            Ok(())
        }

        /// Whether `name` can sit in markup as an attribute name: not empty, no
        /// whitespace or control character, none of `"'<>/=`.
        fn is_name(name: &str) -> bool {
            !name.is_empty()
                && !name.chars().any(|c| {
                    c.is_whitespace() || c.is_control() || "\"'<>/=".contains(c)
                })
        }

        /// Writes `{start}name="value"` for each pair with a valid name, both
        /// escaped.
        fn write_pairs(
            f: &mut core::fmt::Formatter<'_>,
            start: &str,
            pairs: &[(String, String)],
        ) -> core::fmt::Result {
            for (name, value) in pairs.iter().filter(|(name, _)| is_name(name)) {
                f.write_str(start)?;
                write_escaped(f, name)?;
                f.write_str("=\"")?;
                write_escaped(f, value)?;
                f.write_str("\"")?;
            }
            Ok(())
        }
    }
}

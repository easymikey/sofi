//! The global attributes table and the `Globals` helper code.

use super::{
    Element, Helper, Ident, Names, Setters, TokenStream, field_ident, quote, touches_deprecated,
};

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

/// Names an inherent setter would shadow as a trait method or builder helper;
/// no field takes them, so no setter does.
pub(super) const RESERVED_METHODS: [&str; 8] =
    ["new", "default", "clone", "into", "to_string", "add_class", "when", "when_some"];

/// What [`globals`] gives an element struct.
pub(super) struct Globals {
    /// The fields.
    pub(super) fields: Vec<TokenStream>,
    /// `Display` writes.
    pub(super) renders: TokenStream,
    /// The `__sofi_globals!` invocation that adds the setters.
    pub(super) setters: TokenStream,
    /// The helpers `renders` call.
    pub(super) helpers: Vec<Helper>,
    /// The field of the global `slot` attribute, when the element has no own one.
    pub(super) slot: Option<Ident>,
}

/// The field doc of the global attribute `name` of `kind`.
fn global_doc(kind: Global, name: &str) -> String {
    match kind {
        Global::Pairs("") => " Other attributes, written as given after all the rest.".to_owned(),
        Global::Pairs(prefix) => format!(" `{prefix}*` attributes: names without the prefix."),
        Global::Text | Global::Flag => format!(" The global `{name}` attribute."),
    }
}

/// Inputs to [`globals`].
pub(super) struct GlobalsInput<'a> {
    pub(super) element: &'a Element,
    pub(super) owner: &'a Ident,
    pub(super) taken: Names,
    pub(super) setters: Setters,
    pub(super) own_class: Option<Ident>,
}

fn global_field_doc(setters: Setters, kind: Global, name: &str) -> Option<TokenStream> {
    (setters == Setters::Omitted).then(|| {
        let text = global_doc(kind, name);
        quote! { #[doc = #text] }
    })
}

/// Fields (of visibility `vis`), `Display` writes and setters for the global
/// attributes `element` does not already have as its own; `owner` is its struct.
pub(super) fn globals(
    GlobalsInput { element, owner, taken, setters, own_class }: GlobalsInput<'_>,
) -> Globals {
    let vis = setters.field_visibility();
    let picked: Vec<(Ident, Global, &str)> = GLOBALS
        .iter()
        .filter(|(name, _)| element.attributes.iter().all(|own| own.name != *name))
        .scan(taken, |taken, &(name, kind)| Some((field_ident(&taken.fresh(name)), kind, name)))
        .collect();
    let fields: Vec<TokenStream> = picked
        .iter()
        .map(|(field, kind, name)| {
            let doc = global_field_doc(setters, *kind, name);
            let (allow, ty) = match kind {
                Global::Text => (None, quote! { Option<String> }),
                Global::Flag => (None, quote! { bool }),
                Global::Pairs(_) => (
                    Some(quote! { #[allow(clippy::box_collection)] }),
                    quote! { Option<Box<Vec<(String, String)>>> },
                ),
            };
            quote! { #doc #allow #vis #field: #ty, }
        })
        .collect();
    let texts: Vec<TokenStream> = picked
        .iter()
        .filter(|(_, kind, _)| matches!(kind, Global::Text))
        .map(|(field, _, name)| quote! { (#name, self.#field.as_deref()) })
        .collect();
    let flags: Vec<TokenStream> = picked
        .iter()
        .filter(|(_, kind, _)| matches!(kind, Global::Flag))
        .map(|(field, _, name)| {
            let bare = format!(" {name}");
            quote! { if self.#field { f.write_str(#bare)?; } }
        })
        .collect();
    let pairs: Vec<TokenStream> = picked
        .iter()
        .filter_map(|(field, kind, _)| match kind {
            Global::Pairs(prefix) => {
                let start = format!(" {prefix}");
                Some(quote! {
                    if let Some(pairs) = &self.#field {
                        write_pairs(f, #start, pairs)?;
                    }
                })
            }
            Global::Text | Global::Flag => None,
        })
        .collect();
    let texts = (!texts.is_empty()).then(|| quote! { write_texts(f, &[#(#texts),*])?; });
    let of = |wanted: fn(Global) -> bool| -> Vec<&Ident> {
        picked.iter().filter(|&&(_, kind, _)| wanted(kind)).map(|(field, _, _)| field).collect()
    };
    let text = of(|kind| matches!(kind, Global::Text));
    let flag = of(|kind| matches!(kind, Global::Flag));
    let pair = of(|kind| matches!(kind, Global::Pairs(_)));
    let helpers = if texts.is_some() || !pairs.is_empty() {
        vec![Helper::WriteGlobals, Helper::WriteEscaped]
    } else {
        Vec::new()
    };
    // An attribute on a macro call is unused, so the call hands it to the impl.
    let allow = touches_deprecated(element).then(|| quote! { #[allow(deprecated)] });
    let slot =
        picked.iter().find(|(_, _, name)| *name == "slot").map(|(field, _, _)| field.clone());
    let class_field = picked
        .iter()
        .find(|(_, _, name)| *name == "class")
        .map(|(field, _, _)| field.clone())
        .or(own_class);
    Globals {
        helpers,
        slot,
        fields,
        renders: quote! { #texts #(#flags)* #(#pairs)* },
        setters: quote! {
            __sofi_globals!(#allow #owner; class: #class_field; text: #(#text),*; flag: #(#flag),*; pairs: #(#pair),*);
        },
    }
}

/// `__sofi_globals!`, which the element structs call for the setters of their
/// global attributes: one `macro_rules!` instead of a copy of each setter per
/// element.
///
/// With `deprecated`, a call may lead with attributes for its `impl`.
pub(super) fn globals_macro(deprecated: bool) -> TokenStream {
    let (lead, attrs) = if deprecated {
        (Some(quote! { $(#[$attr:meta])* }), Some(quote! { $(#[$attr])* }))
    } else {
        (None, None)
    };
    quote! {
        /// Setters for the HTML global attributes an element struct has.
        #[allow(unused_macros)]
        macro_rules! __sofi_globals {
            (#lead $ty:ident; class: $($class:ident)?; text: $($text:ident),*; flag: $($flag:ident),*; pairs: $($pairs:ident),*) => {
                #[allow(dead_code)]
                #attrs
                impl $ty {
                    $(
                        #[doc = "Appends a CSS class to the `class` attribute, separated by a space when one is already set; ignores empty input."]
                        pub fn add_class(mut self, class: impl AsRef<str>) -> Self {
                            let class = class.as_ref().trim();
                            if class.is_empty() {
                                return self;
                            }
                            match &mut self.$class {
                                Some(existing) if !existing.trim().is_empty() => {
                                    let _ = core::fmt::Write::write_char(existing, ' ');
                                    let _ = core::fmt::Write::write_str(existing, class);
                                }
                                slot => *slot = Some(class.to_owned()),
                            }
                            self
                        }
                    )?
                    #[doc = "Applies `f` to `self` when `condition` is `true`."]
                    pub fn when(self, condition: bool, f: impl FnOnce(Self) -> Self) -> Self {
                        if condition { f(self) } else { self }
                    }
                    #[doc = "Applies `f` to `self` and the inner value when `value` is `Some`."]
                    pub fn when_some<T>(
                        self,
                        value: Option<T>,
                        f: impl FnOnce(Self, T) -> Self,
                    ) -> Self {
                        match value {
                            Some(value) => f(self, value),
                            None => self,
                        }
                    }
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
                        pub fn $pairs(
                            mut self,
                            name: impl Into<String>,
                            value: impl Into<String>,
                        ) -> Self {
                            self.$pairs
                                .get_or_insert_with(Box::default)
                                .push((name.into(), value.into()));
                            self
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

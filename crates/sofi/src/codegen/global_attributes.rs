//! The global attributes table and the `Globals` helper code.

use super::{
    Element, Helper, Ident, Names, Setters, TokenStream, field_ident, quote, touches_deprecated,
};

/// HTML global attributes for client backends, in output order after the element's own ones.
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

/// HTML global attributes for SSR `ElementBuf` backends.
const SSR_GLOBALS: [(&str, Global); 22] = [
    ("id", Global::Text),
    ("class", Global::Text),
    ("style", Global::Text),
    ("slot", Global::Text),
    ("role", Global::Text),
    ("title", Global::Text),
    ("lang", Global::Text),
    ("dir", Global::Text),
    ("tabindex", Global::Int),
    ("draggable", Global::Text),
    ("contenteditable", Global::Text),
    ("spellcheck", Global::Text),
    ("translate", Global::Text),
    ("popover", Global::Text),
    ("part", Global::Text),
    ("exportparts", Global::Text),
    ("hidden", Global::Flag),
    ("inert", Global::Flag),
    ("autofocus", Global::Flag),
    ("aria", Global::Pairs("aria-")),
    ("data", Global::Pairs("data-")),
    ("extra", Global::Pairs("")),
];

#[derive(Clone, Copy)]
pub(super) enum Global {
    Text,
    Int,
    Flag,
    /// Name and value pairs; the name gets this prefix.
    Pairs(&'static str),
}

/// Names an inherent setter would shadow as a trait method or builder helper;
/// no field takes them, so no setter does.
pub(super) const RESERVED_METHODS: [&str; 7] =
    ["new", "default", "clone", "into", "to_string", "add_class", "map_if"];

/// Names reserved on SSR element structs for streaming and global attributes.
pub(super) const SSR_RESERVED_METHODS: [&str; 8] =
    ["new", "default", "clone", "into", "to_string", "add_class", "map_if", "attr"];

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
        Global::Text | Global::Int | Global::Flag => format!(" The global `{name}` attribute."),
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
                Global::Text | Global::Int => (None, quote! { Option<String> }),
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
            Global::Text | Global::Int | Global::Flag => None,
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

/// `__sofi_globals!` invocation for SSR `ElementBuf` elements.
pub(super) fn ssr_globals_call(
    element: &Element,
    owner: &Ident,
    opt_str: &Ident,
    taken: &Names,
) -> (TokenStream, TokenStream) {
    let picked: Vec<(Ident, Global, &str)> = SSR_GLOBALS
        .iter()
        .filter(|(name, _)| {
            !taken.contains(name) && element.attributes.iter().all(|own| own.name != *name)
        })
        .map(|&(name, kind)| (field_ident(name), kind, name))
        .collect();
    let text: Vec<&Ident> = picked
        .iter()
        .filter(|(_, kind, _)| matches!(kind, Global::Text))
        .map(|(field, _, _)| field)
        .collect();
    let int: Vec<&Ident> = picked
        .iter()
        .filter(|(_, kind, _)| matches!(kind, Global::Int))
        .map(|(field, _, _)| field)
        .collect();
    let flag: Vec<&Ident> = picked
        .iter()
        .filter(|(_, kind, _)| matches!(kind, Global::Flag))
        .map(|(field, _, _)| field)
        .collect();
    let pair: Vec<TokenStream> = picked
        .iter()
        .filter_map(|(field, kind, _)| match kind {
            Global::Pairs(prefix) => Some(quote! { #field => #prefix }),
            Global::Text | Global::Int | Global::Flag => None,
        })
        .collect();
    let allow = touches_deprecated(element).then(|| quote! { #[allow(deprecated)] });
    let schema = ssr_schema(&picked);
    (
        quote! {
            __sofi_globals!(#allow #owner; opt_str: #opt_str; text: #(#text),*; int: #(#int),*; flag: #(#flag),*; pairs: #(#pair),*);
        },
        schema,
    )
}

/// Keep the template lookup table in lockstep with the actual setter allocation.
fn ssr_schema(picked: &[(Ident, Global, &str)]) -> TokenStream {
    if !cfg!(feature = "maud-macro") {
        return TokenStream::new();
    }
    picked
        .iter()
        .filter(|(_, kind, _)| !matches!(kind, Global::Pairs(_)))
        .map(ssr_schema_field)
        .collect()
}

fn ssr_schema_field((field, kind, name): &(Ident, Global, &str)) -> TokenStream {
    let flag = matches!(kind, Global::Flag);
    let setter = if *name == "class" { field_ident("add_class") } else { field.clone() };
    quote! { #name #setter #flag }
}

/// `__sofi_globals!`, which the SSR element structs call for the setters of their
/// global attributes, delegating to `self.0` (`ElementBuf`).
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
            (#lead $ty:ident; opt_str: $opt_str:ident; text: $($text:ident),*; int: $($int:ident),*; flag: $($flag:ident),*; pairs: $($pairs:ident => $prefix:literal),*) => {
                #[allow(dead_code)]
                #attrs
                impl $ty {
                    #[doc = "Appends a CSS class to the `class` attribute, separated by a space when one is already set; ignores empty input."]
                    pub fn add_class(mut self, class: impl $opt_str) -> Self {
                        if let Some(class) = class.as_opt_cow() {
                            self.0.add_class(&class);
                        }
                        self
                    }
                    #[doc = "Applies `apply` when `condition` is `true`, otherwise returns `self` unchanged."]
                    pub fn map_if(self, condition: bool, apply: impl FnOnce(Self) -> Self) -> Self {
                        if condition { apply(self) } else { self }
                    }
                    #[doc = "Sets any HTML attribute by name, overwriting any previous value."]
                    pub fn attr(
                        mut self,
                        name: impl Into<String>,
                        value: impl core::fmt::Display,
                    ) -> Self {
                        self.0.set_pair("", &name.into(), &value);
                        self
                    }
                    $(
                        #[doc = concat!("Sets the global `", stringify!($text), "` attribute.")]
                        pub fn $text(mut self, value: impl $opt_str) -> Self {
                            if let Some(value) = value.as_opt_cow() {
                                self.0.set_text(stringify!($text), value.into_owned());
                            }
                            self
                        }
                    )*
                    $(
                        #[doc = concat!("Sets the global `", stringify!($int), "` attribute.")]
                        pub fn $int(mut self, value: impl Into<Option<i32>>) -> Self {
                            if let Some(value) = value.into() {
                                self.0.set_text(stringify!($int), value.to_string());
                            }
                            self
                        }
                    )*
                    $(
                        #[doc = concat!("Sets the global `", stringify!($flag), "` attribute.")]
                        pub fn $flag(mut self, value: impl Into<Option<bool>>) -> Self {
                            if let Some(value) = value.into() {
                                self.0.set_flag(stringify!($flag), value);
                            }
                            self
                        }
                    )*
                    $(
                        #[doc = concat!("Adds one `", stringify!($pairs), "` attribute.")]
                        pub fn $pairs(
                            mut self,
                            name: impl Into<String>,
                            value: impl Into<String>,
                        ) -> Self {
                            self.0.set_pair($prefix, &name.into(), &value.into());
                            self
                        }
                    )*
                }
            };
        }
    }
}

/// Optional-friendly string and numeric adapter traits emitted once per SSR module.
pub(super) fn opt_traits(opt_str: &Ident, opt_num: Option<&Ident>) -> TokenStream {
    let num = opt_num.map(opt_num_tokens);
    quote! {
        #[doc(hidden)]
        pub trait #opt_str {
            fn as_opt_cow(&self) -> Option<std::borrow::Cow<'_, str>>;
        }
        impl #opt_str for str {
            fn as_opt_cow(&self) -> Option<std::borrow::Cow<'_, str>> {
                Some(std::borrow::Cow::Borrowed(self))
            }
        }
        impl<T: #opt_str + ?Sized> #opt_str for &T {
            fn as_opt_cow(&self) -> Option<std::borrow::Cow<'_, str>> {
                (**self).as_opt_cow()
            }
        }
        impl #opt_str for String {
            fn as_opt_cow(&self) -> Option<std::borrow::Cow<'_, str>> {
                Some(std::borrow::Cow::Borrowed(self.as_str()))
            }
        }
        impl #opt_str for std::borrow::Cow<'_, str> {
            fn as_opt_cow(&self) -> Option<std::borrow::Cow<'_, str>> {
                Some(std::borrow::Cow::Borrowed(self.as_ref()))
            }
        }
        impl #opt_str for Box<str> {
            fn as_opt_cow(&self) -> Option<std::borrow::Cow<'_, str>> {
                Some(std::borrow::Cow::Borrowed(self.as_ref()))
            }
        }
        impl<T: #opt_str> #opt_str for Option<T> {
            fn as_opt_cow(&self) -> Option<std::borrow::Cow<'_, str>> {
                self.as_ref().and_then(#opt_str::as_opt_cow)
            }
        }
        #num
    }
}

fn opt_num_tokens(opt_num: &Ident) -> TokenStream {
    let impls = [
        ("f64", false),
        ("f32", false),
        ("i8", false),
        ("i16", false),
        ("i32", false),
        ("u8", false),
        ("u16", false),
        ("u32", false),
        ("i64", true),
        ("isize", true),
        ("u64", true),
        ("usize", true),
    ]
    .into_iter()
    .map(|(name, cast)| num_impl(opt_num, name, cast));
    quote! {
        #[doc(hidden)]
        pub trait #opt_num: Copy {
            fn into_opt_f64(self) -> Option<f64>;
        }
        #(#impls)*
        impl<T: #opt_num> #opt_num for Option<T> {
            fn into_opt_f64(self) -> Option<f64> {
                self.and_then(#opt_num::into_opt_f64)
            }
        }
    }
}

fn num_impl(opt_num: &Ident, name: &str, cast: bool) -> TokenStream {
    let ty = quote::format_ident!("{name}");
    let (allow, expr) = if cast {
        (
            Some(quote! { #[allow(clippy::as_conversions, clippy::cast_precision_loss)] }),
            quote! { Some(self as f64) },
        )
    } else {
        (None, quote! { Some(f64::from(self)) })
    };
    quote! {
        impl #opt_num for #ty {
            #allow
            fn into_opt_f64(self) -> Option<f64> {
                #expr
            }
        }
    }
}

/// Standalone `ElementBuf` helper emitted once per generated SSR module.
pub(super) fn element_buf(buf_name: &Ident, has_js_number: bool) -> TokenStream {
    let set_num = has_js_number.then(|| {
        quote! {
            fn set_num(&mut self, name: &'static str, val: f64) {
                let mut out = String::new();
                let _ = write_js_number(&mut out, val);
                self.set_entry(std::borrow::Cow::Borrowed(name), Some(out));
            }
        }
    });
    let slots_and_write = element_buf_slots_and_write();
    quote! {
        /// Whether `name` can sit in markup as an attribute name: not empty, no
        /// whitespace or control character, none of `"'<>/=`.
        fn is_name(name: &str) -> bool {
            !name.is_empty()
                && !name.chars().any(|c| {
                    c.is_whitespace() || c.is_control() || "\"'<>/=".contains(c)
                })
        }

        #[derive(Debug, Clone, Default, PartialEq, Eq)]
        struct #buf_name {
            attrs: Vec<(std::borrow::Cow<'static, str>, Option<String>)>,
            children: String,
            slots: Vec<(&'static str, String)>,
        }

        impl #buf_name {
            #[allow(clippy::disallowed_methods)]
            fn set_entry(&mut self, name: std::borrow::Cow<'static, str>, val: Option<String>) {
                if let Some(entry) = self.attrs.iter_mut().find(|(k, _)| *k == name) {
                    entry.1 = val;
                } else {
                    self.attrs.push((name, val));
                }
            }

            fn set_text(&mut self, name: &'static str, val: String) {
                self.set_entry(std::borrow::Cow::Borrowed(name), Some(val));
            }

            fn set_flag(&mut self, name: &'static str, on: bool) {
                if on {
                    self.set_entry(std::borrow::Cow::Borrowed(name), None);
                } else {
                    self.remove(name);
                }
            }

            fn remove(&mut self, name: &str) {
                self.attrs.retain(|(k, _)| k != name);
            }

            #set_num

            fn set_display(&mut self, name: &'static str, val: &dyn core::fmt::Display) {
                self.set_entry(std::borrow::Cow::Borrowed(name), Some(val.to_string()));
            }

            fn add_class(&mut self, class: &str) {
                let class = class.trim();
                if class.is_empty() {
                    return;
                }
                match self.attrs.iter_mut().find(|(k, _)| k == "class") {
                    Some((_, Some(existing))) if !existing.trim().is_empty() => {
                        let _ = core::fmt::Write::write_char(existing, ' ');
                        let _ = core::fmt::Write::write_str(existing, class);
                    }
                    Some((_, slot)) => *slot = Some(class.to_owned()),
                    None => self.set_text("class", class.to_owned()),
                }
            }

            fn set_pair(&mut self, prefix: &str, name: &str, value: &dyn core::fmt::Display) {
                if !is_name(name) {
                    return;
                }
                let key = if prefix.is_empty() {
                    name.to_owned()
                } else {
                    format!("{prefix}{name}")
                };
                self.set_entry(std::borrow::Cow::Owned(key), Some(value.to_string()));
            }

            #slots_and_write
        }

        fn write_attr<W: core::fmt::Write + ?Sized>(
            f: &mut W,
            name: &str,
            val: Option<&str>,
        ) -> core::fmt::Result {
            f.write_str(" ")?;
            f.write_str(name)?;
            if let Some(val) = val {
                f.write_str("=\"")?;
                write_escaped(f, val)?;
                f.write_str("\"")?;
            }
            Ok(())
        }
    }
}

fn element_buf_slots_and_write() -> TokenStream {
    quote! {
        fn set_children(&mut self, html: String) {
            self.children = html;
        }

        #[allow(clippy::disallowed_methods)]
        fn set_slot(&mut self, slot: &'static str, html: Option<String>) {
            let Some(val) = html else {
                self.slots.retain(|(k, _)| *k != slot);
                return;
            };
            if let Some(entry) = self.slots.iter_mut().find(|(k, _)| *k == slot) {
                entry.1 = val;
            } else {
                self.slots.push((slot, val));
            }
        }

        fn set_slot_markup(&mut self, slot: &'static str, html: &str) {
            self.set_slot(
                slot,
                Some(format!("<span slot=\"{slot}\" style=\"display:contents\">{html}</span>")),
            );
        }

        fn write_to<W: core::fmt::Write + ?Sized>(
            &self,
            f: &mut W,
            open: &str,
            close: &str,
        ) -> core::fmt::Result {
            f.write_str(open)?;
            for (name, val) in &self.attrs {
                write_attr(f, name, val.as_deref())?;
            }
            f.write_str(">")?;
            f.write_str(&self.children)?;
            for (_, slot_html) in &self.slots {
                f.write_str(slot_html)?;
            }
            f.write_str(close)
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

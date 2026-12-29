//! Global attributes for generated Maud builders.

use proc_macro2::{Ident, TokenStream};
use quote::{TokenStreamExt as _, format_ident, quote};

use crate::{
    engine::{
        docs,
        ident::{self, Names},
    },
    ir::Element,
};

/// HTML global attributes for `ElementBuf`.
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
enum Global {
    Text,
    Int,
    Flag,
    /// Name and value pairs; the name gets this prefix.
    Pairs(&'static str),
}

/// Pair setters are builder methods, not literal HTML attribute names.
#[cfg(feature = "tooling")]
pub(in crate::engine) fn contains(name: &str) -> bool {
    SSR_GLOBALS.iter().any(|(key, kind)| *key == name && !matches!(kind, Global::Pairs(_)))
}

fn setter_names<'a>(
    picked: &'a [(Ident, Global, &str)],
    wanted: fn(Global) -> bool,
) -> impl Iterator<Item = &'a Ident> {
    picked.iter().filter(move |&&(_, kind, _)| wanted(kind)).map(|(field, _, _)| field)
}

/// Names reserved on SSR element structs for streaming and global attributes.
pub(in crate::engine) const SSR_RESERVED_METHODS: [&str; 10] = [
    "new",
    "default",
    "clone",
    "into",
    "to_string",
    "add_class",
    "map_if",
    "attr",
    "write_html",
    "write_open",
];

pub(in crate::engine) struct SsrGlobals {
    pub(in crate::engine) setters: TokenStream,
    pub(in crate::engine) schema: TokenStream,
}

/// `__sofi_globals!` invocation for SSR `ElementBuf` elements.
pub(in crate::engine) fn ssr_setters(
    element: &Element,
    owner: &Ident,
    opt_str: &Ident,
    taken: &Names,
) -> SsrGlobals {
    let picked: Vec<(Ident, Global, &str)> = SSR_GLOBALS
        .iter()
        .filter(|(name, _)| {
            !taken.contains(name) && element.attributes.iter().all(|own| own.name != *name)
        })
        .map(|&(name, kind)| (ident::field(name), kind, name))
        .collect();
    let text = setter_names(&picked, |kind| matches!(kind, Global::Text));
    let int = setter_names(&picked, |kind| matches!(kind, Global::Int));
    let flag = setter_names(&picked, |kind| matches!(kind, Global::Flag));
    let pair = picked.iter().filter_map(|(field, kind, _)| match kind {
        Global::Pairs(prefix) => Some(quote! { #field => #prefix }),
        Global::Text | Global::Int | Global::Flag => None,
    });
    let allow = docs::touches_deprecated(element).then(|| quote! { #[allow(deprecated)] });
    let mut schema = TokenStream::new();
    let excluded = SSR_GLOBALS.iter().filter(|(name, kind)| {
        !matches!(kind, Global::Pairs(_)) && picked.iter().all(|(_, _, global)| global != name)
    });
    for (name, _) in excluded {
        schema.append_all([quote! { #name }]);
    }
    SsrGlobals {
        setters: quote! {
            __sofi_globals!(#allow #owner; opt_str: #opt_str; text: #(#text),*; int: #(#int),*; flag: #(#flag),*; pairs: #(#pair),*);
        },
        schema,
    }
}

pub(crate) fn ssr_schema() -> TokenStream {
    let mut schema = TokenStream::new();
    for item in SSR_GLOBALS.into_iter().filter(|(_, kind)| !matches!(kind, Global::Pairs(_))) {
        schema.append_all([ssr_schema_field(item)]);
    }
    schema
}

fn ssr_schema_field((name, kind): (&str, Global)) -> TokenStream {
    let flag = matches!(kind, Global::Flag);
    let setter = ident::field(if name == "class" { "add_class" } else { name });
    quote! { #name #setter #flag }
}

#[derive(Clone, Copy)]
pub(in crate::engine) enum DeprecationAttrs {
    Omit,
    Forward,
}

/// `__sofi_globals!`, which the SSR element structs call for the setters of their
/// global attributes, delegating to `self.0` (`ElementBuf`).
///
/// With [`DeprecationAttrs::Forward`], a call may lead with attributes for its `impl`.
pub(in crate::engine) fn setter_macro(deprecated: DeprecationAttrs) -> TokenStream {
    let (lead, attrs) = match deprecated {
        DeprecationAttrs::Forward => {
            (Some(quote! { $(#[$attr:meta])* }), Some(quote! { $(#[$attr])* }))
        }
        DeprecationAttrs::Omit => (None, None),
    };
    quote! {
        #[doc = " Setters for the HTML global attributes an element struct has."]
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
                        self.0.set_pair("", name.into(), || value.to_string());
                        self
                    }
                    $(
                        #[doc = concat!("Sets the global `", stringify!($text), "` attribute.")]
                        pub fn $text(mut self, value: impl $opt_str) -> Self {
                            if let Some(value) = value.into_opt_string() {
                                self.0.set_text(stringify!($text), value);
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
                            let name = name.into();
                            let value = value.into();
                            self.0.set_pair($prefix, name, || value);
                            self
                        }
                    )*
                }
            };
        }
    }
}

/// Optional-friendly string and numeric adapter traits emitted once per SSR module.
pub(in crate::engine) fn opt_traits(opt_str: &Ident, opt_num: Option<&Ident>) -> TokenStream {
    let num = opt_num.map(opt_num_tokens);
    quote! {
        #[doc(hidden)]
        #[allow(dead_code)]
        pub trait #opt_str {
            fn as_opt_cow(&self) -> Option<std::borrow::Cow<'_, str>>;
            fn into_opt_string(self) -> Option<String> where Self: Sized {
                self.as_opt_cow().map(std::borrow::Cow::into_owned)
            }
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
            fn into_opt_string(self) -> Option<String> { Some(self) }
        }
        impl #opt_str for std::borrow::Cow<'_, str> {
            fn as_opt_cow(&self) -> Option<std::borrow::Cow<'_, str>> {
                Some(std::borrow::Cow::Borrowed(self.as_ref()))
            }
            fn into_opt_string(self) -> Option<String> { Some(self.into_owned()) }
        }
        impl #opt_str for Box<str> {
            fn as_opt_cow(&self) -> Option<std::borrow::Cow<'_, str>> {
                Some(std::borrow::Cow::Borrowed(self.as_ref()))
            }
            fn into_opt_string(self) -> Option<String> { Some(self.into_string()) }
        }
        impl<T: #opt_str> #opt_str for Option<T> {
            fn as_opt_cow(&self) -> Option<std::borrow::Cow<'_, str>> {
                self.as_ref().and_then(#opt_str::as_opt_cow)
            }
            fn into_opt_string(self) -> Option<String> {
                self.and_then(#opt_str::into_opt_string)
            }
        }
        #num
    }
}

#[derive(Clone, Copy)]
enum NumConversion {
    Identity,
    Widen,
    LossyCast,
}

fn opt_num_tokens(opt_num: &Ident) -> TokenStream {
    let impls = [
        ("f64", NumConversion::Identity),
        ("f32", NumConversion::Widen),
        ("i8", NumConversion::Widen),
        ("i16", NumConversion::Widen),
        ("i32", NumConversion::Widen),
        ("u8", NumConversion::Widen),
        ("u16", NumConversion::Widen),
        ("u32", NumConversion::Widen),
        ("i64", NumConversion::LossyCast),
        ("isize", NumConversion::LossyCast),
        ("u64", NumConversion::LossyCast),
        ("usize", NumConversion::LossyCast),
    ]
    .into_iter()
    .map(|(name, conversion)| num_impl(opt_num, name, conversion));
    quote! {
        #[doc(hidden)]
        #[allow(dead_code)]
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

fn num_impl(opt_num: &Ident, name: &str, conversion: NumConversion) -> TokenStream {
    let ty = format_ident!("{name}");
    let (allow, expr) = match conversion {
        NumConversion::LossyCast => (
            Some(quote! { #[allow(clippy::as_conversions, clippy::cast_precision_loss)] }),
            quote! { Some(self as f64) },
        ),
        NumConversion::Identity => (None, quote! { Some(self) }),
        NumConversion::Widen => (None, quote! { Some(f64::from(self)) }),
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

#[derive(Clone, Copy)]
pub(in crate::engine) enum JsNumberHelper {
    Absent,
    Included,
}

/// Standalone `ElementBuf` helper emitted once per generated SSR module.
pub(in crate::engine) fn element_buf(buf_name: &Ident, js_number: JsNumberHelper) -> TokenStream {
    let set_num = match js_number {
        JsNumberHelper::Included => Some(quote! {
            fn set_num(&mut self, name: &'static str, val: f64) {
                let mut out = String::new();
                let _ = write_js_number(&mut out, val);
                self.set_entry(std::borrow::Cow::Borrowed(name), Some(out));
            }
        }),
        JsNumberHelper::Absent => None,
    };
    let slots_and_write = element_buf_slots_and_write();
    let name_guard = sofi_types::attribute_name_guard!(quote);
    quote! {
        #name_guard

        #[derive(Debug, Clone, Default, PartialEq, Eq)]
        #[allow(dead_code)]
        struct #buf_name {
            attrs: Vec<(std::borrow::Cow<'static, str>, Option<String>)>,
            extra_raw: String,
            children: String,
            slots: Vec<(&'static str, String)>,
        }

        #[allow(dead_code)]
        impl #buf_name {
            #[allow(clippy::disallowed_methods)]
            fn set_entry(&mut self, name: std::borrow::Cow<'static, str>, val: Option<String>) {
                if let Some(entry) = self.attrs.iter_mut().find(|(k, _)| k.eq_ignore_ascii_case(&name)) {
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
                self.attrs.retain(|(k, _)| !k.eq_ignore_ascii_case(name));
            }

            #set_num

            fn set_display(&mut self, name: &'static str, val: &dyn core::fmt::Display) {
                self.set_entry(std::borrow::Cow::Borrowed(name), Some(val.to_string()));
            }

            fn add_class(&mut self, class: &str) {
                self.join_attr("class", " ", class);
            }

            fn add_forwarded(&mut self, raw: &str, class: Option<&str>, style: Option<&str>) {
                for (key, sep, opt) in [("class", " ", class), ("style", "; ", style)] {
                    if let Some(value) = opt {
                        self.join_attr(key, sep, value);
                    }
                }
                self.extra_raw.push_str(raw);
            }

            fn set_pair(&mut self, prefix: &str, mut name: String, value: impl FnOnce() -> String) {
                if is_name(&name) {
                    name.insert_str(0, prefix);
                    self.set_entry(std::borrow::Cow::Owned(name), Some(value()));
                }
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
        fn join_attr(&mut self, key: &'static str, sep: &str, text: &str) {
            let text = text.trim();
            if text.is_empty() {
                return;
            }
            match self.attrs.iter_mut().find(|(k, _)| k.eq_ignore_ascii_case(key)) {
                Some((_, Some(existing))) if !existing.trim().is_empty() => {
                    let _ = core::fmt::Write::write_str(existing, sep);
                    let _ = core::fmt::Write::write_str(existing, text);
                }
                Some((_, slot)) => *slot = Some(text.to_owned()),
                None => self.set_text(key, text.to_owned()),
            }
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

        fn write_open<W: core::fmt::Write + ?Sized>(
            &self,
            f: &mut W,
            open: &str,
        ) -> core::fmt::Result {
            f.write_str(open)?;
            for (name, val) in &self.attrs {
                write_attr(f, name, val.as_deref())?;
            }
            f.write_str(&self.extra_raw)?;
            f.write_str(">")?;
            for (_, slot_html) in &self.slots {
                f.write_str(slot_html)?;
            }
            Ok(())
        }
    }
}

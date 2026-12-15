//! The maud backend of sofi: [`Maud`] adds `maud::Render` for each
//! generated element and `script_tags_markup`.
//!
//! A build script needs `sofi` with the `maud` feature as a build-dependency:
//!
//! ```no_run
//! // build.rs: one file, every element
//! fn main() -> Result<(), sofi::maud::Errors> {
//!     sofi::maud::build("node_modules/x-kit/custom-elements.json")
//! }
//! ```
//!
//! With settings; a glob or a rename rule that does not parse fails where it
//! is parsed:
//!
//! ```no_run
//! use sofi::maud::{Elements, Codegen};
//!
//! fn main() -> Result<(), Box<dyn std::error::Error>> {
//!     let elements = Elements::new("node_modules/x-kit/custom-elements.json")
//!         .only(["x-*".parse()?])
//!         .except(["x-icon".parse()?])
//!         .rename(["x-*=acme-*".parse()?]);
//!     Ok(Codegen::file("elements.rs", elements).run()?)
//! }
//! ```
//!
//! Two libraries in one crate; nothing is written when either fails:
//!
//! ```no_run
//! use sofi::maud::{Elements, Errors, Codegen};
//!
//! fn main() -> Result<(), Errors> {
//!     Codegen::from([
//!         Codegen::file("shoelace.rs", Elements::new("vendor/shoelace.json")),
//!         Codegen::file("material.rs", Elements::new("vendor/material.json")),
//!     ])
//!     .run()
//! }
//! ```
//!
//! The generated code needs `maud = "0.27"` in `[dependencies]`. The crate
//! includes the file:
//!
//! ```ignore
//! include!(concat!(env!("OUT_DIR"), "/elements.rs"));
//! ```
//!
//! Each generated element struct has `new()` and one setter per attribute:
//!
//! ```
//! # use sofi_compile_tests::for_maud::button::{SlButton, SlButtonVariant};
//! let markup = maud::html! { form { (SlButton::new().variant(SlButtonVariant::Danger).children(maud::html! { "Delete" })) } };
//! assert_eq!(markup.into_string(), r#"<form><sl-button variant="danger">Delete</sl-button></form>"#);
//! ```

use std::path::PathBuf;

use crate::backend::{self, Content, Equality};
pub use crate::{Codegen, Errors};
use quote::quote;

/// The elements of a manifest, generated with [`Maud`].
pub type Elements = crate::Elements<Maud>;

/// Writes `$OUT_DIR/elements.rs` for the `custom-elements.json` at
/// `manifest` with [`Maud`], and prints the cargo lines.
///
/// # Errors
///
/// Every failure of reading, generating or writing, together.
pub fn build(manifest: impl Into<PathBuf>) -> Result<(), Errors> {
    #[cfg(feature = "maud-macro")]
    type BuildElements = crate::Elements<TypedMaud>;
    #[cfg(not(feature = "maud-macro"))]
    type BuildElements = Elements;
    BuildElements::build(manifest)
}

/// `maud::Render` for each element, and `script_tags_markup`.
#[derive(Debug, Clone, Copy, Default)]
pub struct Maud;

impl backend::Generator for Maud {
    const NAME: &'static str = "maud";
    const NOTE: &'static str = " Needs the `maud` crate.";

    fn content(&self) -> Content {
        // `maud::Markup` is already escaped.
        Content::Foreign {
            ty: quote! { maud::Markup },
            param: quote! { impl maud::Render },
            write: quote! { f.write_str(&value.0)?; },
            convert: |arg| quote! { maud::Render::render(&#arg) },
            equality: Equality::NotComparable,
        }
    }

    fn element_items(&self, element: &backend::ElementCode<'_>) -> backend::BackendOutput {
        let name = element.struct_name;
        // The element's `Display` output is already HTML: write it unescaped.
        backend::BackendOutput {
            tokens: quote! {
                impl maud::Render for #name {
                    fn render_to(&self, buf: &mut String) {
                        let _ = self.write_html(buf);
                    }
                }
            },
            ..backend::BackendOutput::default()
        }
    }

    fn module_items(&self, module: &backend::ModuleCode<'_>) -> backend::BackendOutput {
        let scripts = module.tag.map(script_markup);
        let bundle = module.bundle_url.map(|url| bundle_head(url, module.elements));
        backend::BackendOutput {
            tokens: quote! { #scripts #bundle },
            ..backend::BackendOutput::default()
        }
    }
}

/// Maud bindings with the lookup table for `sofi::maud_html!`.
/// Select this marker instead of [`Maud`] for a typed kit; plain generation is unchanged.
#[cfg(feature = "maud-macro")]
#[derive(Debug, Clone, Copy, Default)]
pub struct TypedMaud;

#[cfg(feature = "maud-macro")]
impl backend::Generator for TypedMaud {
    const NAME: &'static str = Maud::NAME;
    const NOTE: &'static str = Maud::NOTE;
    fn content(&self) -> Content {
        Maud.content()
    }
    fn element_items(&self, element: &backend::ElementCode<'_>) -> backend::BackendOutput {
        let output = Maud.element_items(element);
        let render = &output.tokens;
        let ty = element.struct_name;
        let tokens = quote! {
            #render
            impl #ty {
                #[doc(hidden)]
                pub fn __sofi_raw_flag(mut self, name: &'static str, flag: bool) -> Self {
                    if is_name(name) { self.0.set_flag(name, flag); }
                    self
                }
                #[doc(hidden)]
                pub fn __sofi_raw_optional(self, name: &'static str, value: Option<impl core::fmt::Display>) -> Self {
                    match value { Some(value) => self.attr(name, value), None => self }
                }
                #[doc(hidden)]
                pub fn __sofi_children(mut self, children: impl maud::Render) -> Self {
                    self.0.set_children(maud::Render::render(&children).0);
                    self
                }
            }
        };
        backend::BackendOutput { tokens, ..output }
    }
    fn module_items(&self, module: &backend::ModuleCode<'_>) -> backend::BackendOutput {
        let output = Maud.module_items(module);
        let tokens = &output.tokens;
        let schema = schema(module.elements);
        backend::BackendOutput { tokens: quote! { #tokens #schema }, ..output }
    }
}

/// Returns `(fouc_css, when_defined_guard_js)` for the given custom element tags,
/// or `None` when `tags` is empty.
#[cfg(any(feature = "maud", feature = "build"))]
pub(crate) fn fouc_guard_parts<'a>(
    tags: impl IntoIterator<Item = &'a str>,
) -> Option<(String, String)> {
    let tags: Vec<&str> = tags.into_iter().collect();
    if tags.is_empty() {
        return None;
    }
    let css = tags
        .iter()
        .map(|tag| {
            let selector = tag.replace('.', "\\.");
            format!(
                "html:not([data-sofi-ready]) {selector}:is(:not(:defined),[defer-hydration]){{visibility:hidden}}"
            )
        })
        .collect::<Vec<_>>()
        .concat();
    let quoted_tags = tags.iter().map(|tag| format!("\"{tag}\"")).collect::<Vec<_>>().join(",");
    let js = format!(
        "(()=>{{const r=document.documentElement,d=()=>r.setAttribute(\"data-sofi-ready\",\"\"),t=setTimeout(d,120);if(!window.customElements){{d();return}}Promise.all([{quoted_tags}].map(n=>customElements.whenDefined(n))).then(()=>{{clearTimeout(t);d()}})}})()"
    );
    Some((css, js))
}

fn bundle_head(url: &str, elements: &[backend::ElementCode<'_>]) -> proc_macro2::TokenStream {
    let guard = fouc_guard_parts(elements.iter().map(|code| code.element.tag.as_str())).map(
        |(fouc_css, guard_js)| {
            quote! {
                style { (maud::PreEscaped(#fouc_css)) }
                script { (maud::PreEscaped(#guard_js)) }
            }
        },
    );
    quote! {
        /// Loads the self-contained module produced by `sofi sync --bundle`.
        /// Call once in the document head, not in individual fragments.
        ///
        /// # Examples
        ///
        /// In a Maud layout: `maud::html! { head { (ui::bundle_head_markup()) } }`
        /// (where `ui` is this generated module).
        #[must_use]
        pub fn bundle_head_markup() -> maud::Markup {
            maud::html! {
                link rel="modulepreload" href=(#url);
                #guard
                script type="module" src=(#url) {}
            }
        }
    }
}

/// Maud markup for a page that registers tags through import maps.
fn script_markup(tag: &proc_macro2::Ident) -> proc_macro2::TokenStream {
    quote! {
        /// [`script_tags`] as maud markup.
        #[must_use]
        pub fn script_tags_markup(tags: &[#tag]) -> maud::Markup {
            maud::PreEscaped(script_tags(tags))
        }

        /// [`import_map`] as maud markup.
        #[must_use]
        pub fn import_map_markup() -> maud::Markup {
            maud::PreEscaped(import_map())
        }

        /// [`preload_tags`] as maud markup.
        #[must_use]
        pub fn preload_tags_markup(tags: &[#tag]) -> maud::Markup {
            maud::PreEscaped(preload_tags(tags))
        }

        /// [`head_tags`] as maud markup.
        #[must_use]
        pub fn head_markup(tags: &[#tag]) -> maud::Markup {
            maud::PreEscaped(head_tags(tags))
        }

        /// [`render_page`] with its head tags wrapped as maud markup.
        #[must_use]
        pub fn render_page_markup<R>(render: impl FnOnce() -> R) -> (R, maud::Markup) {
            let (out, head) = render_page(render);
            (out, maud::PreEscaped(head))
        }
    }
}

#[cfg(feature = "maud-macro")]
fn schema(elements: &[backend::ElementCode<'_>]) -> proc_macro2::TokenStream {
    let rows: Vec<_> = elements.iter().map(schema_row).collect();
    let hash = rows.iter().fold(0xcbf2_9ce4_8422_2325_u64, |acc, row| {
        row.to_string().bytes().fold(acc, |h, b| (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3))
    });
    let export_name = quote::format_ident!("__sofi_schema_{hash:016x}");
    quote! {
        #[doc(hidden)]
        #[macro_export]
        #[allow(unused_macros, reason = "templates are optional")]
        macro_rules! #export_name {
            ($sofi:ident, $kit:path; $($markup:tt)*) => {
                $sofi::lower_maud! { $kit; [#(#rows)*] $($markup)* }
            };
        }
        #[doc(hidden)]
        #[allow(unused_imports, reason = "templates are optional")]
        pub use #export_name as __sofi_schema;
    }
}

#[cfg(feature = "maud-macro")]
fn schema_row(code: &backend::ElementCode<'_>) -> proc_macro2::TokenStream {
    let tag = code.element.tag.as_str();
    let ty = code.struct_name;
    let attrs = code.fields.iter().map(|field| {
        let attr = &field.attribute.name;
        let setter = field.ident;
        let flag = field.attribute.ty.kind == crate::model::ValueKind::Boolean;
        quote! { #attr #setter #flag }
    });
    let globals = code.global_schema;
    let children =
        code.children == backend::Children::Default || code.element.named_slots().next().is_some();
    quote! { #tag #ty #children { #globals #(#attrs)* } }
}

#[cfg(test)]
mod tests {
    #[cfg(feature = "tooling")]
    #[test]
    #[expect(clippy::disallowed_methods, reason = "test writes a temporary fixture manifest")]
    fn bundle_head_markup_emits_modulepreload_and_fouc_css() {
        let dir = tempfile::tempdir().unwrap();
        let manifest = dir.path().join("custom-elements.json");
        std::fs::write(
            &manifest,
            r#"{"modules":[{"path":"kit.js","declarations":[
                {"name":"XButton","customElement":true,"tagName":"x-button"},
                {"name":"XDotV1","customElement":true,"tagName":"x.dot-v1"}
            ]}]}"#,
        )
        .unwrap();
        let generated = crate::Elements::<super::Maud>::new(&manifest)
            .bundle_url(Some("/assets/bundle.abc.js".to_owned()))
            .generate()
            .unwrap()
            .to_string();
        assert!(
            generated.contains(r#"link rel = "modulepreload" href = ("/assets/bundle.abc.js")"#),
            "{generated}"
        );
        assert!(
            generated.contains("x-button:is(:not(:defined),[defer-hydration]){visibility:hidden}"),
            "{generated}"
        );
        assert!(
            generated
                .contains(r"x\\.dot-v1:is(:not(:defined),[defer-hydration]){visibility:hidden}"),
            "{generated}"
        );
        assert!(
            generated.contains(r#"script type = "module" src = ("/assets/bundle.abc.js")"#),
            "{generated}"
        );
        assert!(generated.contains("customElements.whenDefined"), "{generated}");
        assert!(generated.contains("setTimeout(d,120)"), "{generated}");
        assert!(generated.contains("data-sofi-ready"), "{generated}");
    }

    #[cfg(feature = "tooling")]
    #[test]
    fn bundle_head_markup_omits_style_when_no_elements() {
        let generated = super::bundle_head("/assets/bundle.abc.js", &[]).to_string();
        assert!(generated.contains("modulepreload"));
        assert!(!generated.contains("style"));
        assert!(!generated.contains("whenDefined"));
    }
}

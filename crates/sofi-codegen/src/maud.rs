mod completions;

use proc_macro2::{Ident, TokenStream};
use quote::{format_ident, quote};
use sofi_types::codegen::DataAttributeName;

use crate::{
    backend::{
        BackendOutput, Children, Content, ElementCode, Equality, Generator, ModuleCode,
        script_markup_helpers,
    },
    engine::global_attributes,
    guard,
    ir::ValueKind,
};

fn render_markup(arg: &Ident) -> TokenStream {
    quote! {{
        let mut buf = String::new();
        maud::Render::render_to(&#arg, &mut buf);
        maud::PreEscaped(buf)
    }}
}

/// `maud::Render` for each element, and `script_tags_markup`.
///
/// # Examples
///
/// ```
/// # use sofi_codegen::engine::PreparedModule;
/// let output = PreparedModule::new("kit.json", &[]).emit(&sofi_codegen::Maud)?;
/// # Ok::<(), sofi_types::codegen::Error>(())
/// ```
#[derive(Debug, Clone, Copy, Default)]
pub struct Maud;

impl Generator for Maud {
    const NAME: &'static str = "maud";
    const NOTE: &'static str = " Needs the `maud` crate.";

    fn content(&self) -> Content {
        // `maud::Markup` is already escaped.
        Content::Foreign {
            ty: quote! { maud::Markup },
            param: quote! { impl maud::Render },
            write: quote! { f.write_str(&value.0)?; },
            convert: render_markup,
            equality: Equality::NotComparable,
        }
    }

    fn element_items(&self, name: &Ident) -> TokenStream {
        // The element's `Display` output is already HTML: write it unescaped.
        quote! {
            impl maud::Render for #name {
                fn render_to(&self, buf: &mut String) {
                    let _ = self.write_html(buf);
                }
            }
        }
    }

    fn module_items(&self, module: &ModuleCode<'_>) -> BackendOutput {
        let scripts = module.tag.map(script_markup);
        let bundle =
            module.bundle_url.map(|url| bundle_head(url, module.stylesheets, module.elements));
        BackendOutput { tokens: quote! { #scripts #bundle }, ..BackendOutput::default() }
    }
}

/// Maud bindings with the lookup table for `sofi::maud_html!`.
/// Select this marker instead of [`Maud`] for a typed kit; plain generation is unchanged.
///
/// # Examples
///
/// ```
/// # use sofi_codegen::engine::PreparedModule;
/// let output = PreparedModule::new("kit.json", &[]).emit(&sofi_codegen::TypedMaud)?;
/// # Ok::<(), sofi_types::codegen::Error>(())
/// ```
#[derive(Debug, Clone, Copy, Default)]
pub struct TypedMaud;

impl Generator for TypedMaud {
    const NAME: &'static str = Maud::NAME;
    const NOTE: &'static str = Maud::NOTE;
    fn content(&self) -> Content {
        Maud.content()
    }
    fn element_items(&self, ty: &Ident) -> TokenStream {
        let render = Maud.element_items(ty);
        quote! {
            #render
            impl __SofiElement for #ty {
                fn __sofi_raw_flag(mut self, name: &'static str, flag: bool) -> Self {
                    if is_name(name) { self.0.set_flag(name, flag); }
                    self
                }
                fn __sofi_raw_optional(self, name: &'static str, value: Option<impl core::fmt::Display>) -> Self {
                    match value { Some(value) => self.attr(name, value), None => self }
                }
                fn __sofi_children(mut self, children: impl maud::Render) -> Self {
                    self.0.children.clear();
                    maud::Render::render_to(&children, &mut self.0.children);
                    self
                }
            }
        }
    }
    fn module_items(&self, module: &ModuleCode<'_>) -> BackendOutput {
        let output = Maud.module_items(module);
        let tokens = &output.tokens;
        let schema = schema(module);
        let binding = crate::engine::ui_binding(&quote! {
            $sofi::$binder!(crate::ui $(, $($args)*)?);
            self::__sofi_schema!(@imports);
        });
        let completions = completions::emit(module);
        BackendOutput { tokens: quote! { #tokens #schema #binding #completions }, ..output }
    }
}

fn bundle_head(url: &str, stylesheets: &[String], elements: &[ElementCode<'_>]) -> TokenStream {
    let tags: Vec<_> = elements.iter().map(|code| &code.element.tag).collect();
    let style_links: String =
        stylesheets.iter().map(|href| crate::scripts::stylesheet_link(href)).collect();
    let head = format!("{style_links}{}", guard::bundle_head(url, &tags));
    quote! {
        /// Loads the self-contained module produced by `sofi sync --bundle`.
        /// Call once in the document head, not in individual fragments.
        ///
        /// # Examples
        ///
        /// In a Maud layout: `maud::html! { head { (ui::bundle_head_markup()) } }`
        /// (where `ui` is this generated module).
        #[must_use]
        pub fn bundle_head_markup() -> maud::PreEscaped<&'static str> {
            const HEAD: &str = #head;
            maud::PreEscaped(HEAD)
        }
    }
}

fn script_markup(tag: &Ident) -> TokenStream {
    script_markup_helpers(
        tag,
        "as maud markup",
        (&quote!(maud::Markup), &quote!(maud::PreEscaped<&'static str>), &quote!(maud::PreEscaped)),
        &quote!(IMPORT_MAP_TAG),
    )
}

fn schema(module: &ModuleCode<'_>) -> TokenStream {
    const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const FNV_PRIME: u64 = 0x100_0000_01b3;
    let globals = global_attributes::ssr_schema();
    let data = module.data_attributes.map(|names| {
        let names = names.iter().map(DataAttributeName::as_str);
        quote! { [#(#names)*] }
    });
    let rows: Vec<_> = module.elements.iter().map(schema_row).collect();
    let hash = core::iter::once(&globals).chain(&data).chain(&rows).fold(FNV_OFFSET, |acc, row| {
        row.to_string().bytes().fold(acc, |h, b| (h ^ u64::from(b)).wrapping_mul(FNV_PRIME))
    });
    let export_name = format_ident!("__sofi_schema_{hash:016x}");
    // An explicit import would also shadow a builder re-exported by a single-kit bundle.
    let markup = match module.markup_import {
        crate::backend::MarkupImport::Emit => Some(quote! { __sofi_import_markup!(); }),
        crate::backend::MarkupImport::Shadowed => None,
    };
    quote! {
        #[doc(hidden)]
        pub trait __SofiElement: core::marker::Sized {
            #[must_use]
            fn __sofi_raw_flag(self, name: &'static str, flag: bool) -> Self;
            #[must_use]
            fn __sofi_raw_optional(self, name: &'static str, value: Option<impl core::fmt::Display>) -> Self;
            #[must_use]
            fn __sofi_children(self, children: impl maud::Render) -> Self;
        }
        #[doc(hidden)]
        #[macro_export]
        #[allow(unused_macros, reason = "templates are optional")]
        macro_rules! #export_name {
            ($sofi:ident, $kit:path; $($markup:tt)*) => {
                $sofi::lower_maud! { $kit; $sofi; [{ #globals }; #data #(#rows)*] $($markup)* }
            };
            (@imports) => { #markup };
        }
        #[doc(hidden)]
        #[allow(unused_imports, reason = "templates are optional")]
        pub use #export_name as __sofi_schema;
    }
}

fn schema_row(code: &ElementCode<'_>) -> TokenStream {
    let tag = code.element.tag.as_str();
    let ty = code.struct_name;
    let attrs = code.fields.iter().map(|field| {
        let attr = &field.attribute.name;
        let setter = field.ident;
        let flag = field.attribute.ty.kind == ValueKind::Boolean;
        quote! { #attr #setter #flag }
    });
    let excluded = code.global_schema;
    let mut names = code.element.named_slots().map(|(slot, _)| slot).peekable();
    let has_named = names.peek().is_some();
    let has_default = code.children == Children::Default;
    // Empty lists disable slot checking for kits without declared named slots.
    let slots = names.chain((has_default && has_named).then_some(""));
    let children = has_default || has_named;
    quote! { #tag #ty #children [#excluded] [#(#slots)*] { #(#attrs)* } }
}

#[cfg(test)]
mod tests {
    use crate::{
        TypedMaud,
        engine::PreparedModule,
        ir::{Element, Module, ModulePath, Slot},
    };

    #[test]
    fn bundle_head_markup_omits_style_when_no_elements() {
        let generated = crate::maud::bundle_head("/assets/bundle.abc.js", &[], &[]).to_string();
        assert!(generated.contains("modulepreload"));
        assert!(!generated.contains("style"));
        assert!(!generated.contains("whenDefined"));
    }

    #[test]
    fn bundle_head_markup_prepends_configured_stylesheets() {
        let styles = vec!["/assets/bundle.1234567890ab.css".to_owned()];
        let generated = crate::maud::bundle_head("/assets/bundle.abc.js", &styles, &[]).to_string();
        assert!(generated.contains(
            r#"<link rel=\"stylesheet\" href=\"/assets/bundle.1234567890ab.css\"><link rel=\"modulepreload\" href=\"/assets/bundle.abc.js\">"#
        ));
    }

    #[test]
    fn schema_forwards_runtime_and_emits_mixed_slots_per_element() {
        let module = Module::Path(ModulePath::new("./card.js"));
        let slotted = Element {
            slots: vec![
                Slot::Default,
                Slot::Named { name: "header".parse().unwrap(), description: None },
                Slot::Named { name: "footer".parse().unwrap(), description: None },
            ],
            ..Element::new("x-card".parse().unwrap(), module.clone())
        };
        let plain = Element {
            slots: vec![Slot::Default],
            ..Element::new("x-badge".parse().unwrap(), module)
        };
        let generated = PreparedModule::new("kit.json", &[slotted, plain])
            .emit(&TypedMaud)
            .unwrap()
            .root
            .included();
        assert!(generated.contains(r#"["header" "footer" ""]"#), "{generated}");
        let tokens = generated.parse::<proc_macro2::TokenStream>().unwrap().to_string();
        let header = quote::quote! { $kit; $sofi; }.to_string();
        assert!(tokens.contains(&header), "{generated}");
        assert!(tokens.contains(r#""x-badge" XBadge true [] []"#), "{generated}");
    }
}

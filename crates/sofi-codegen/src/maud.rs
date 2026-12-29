mod completions;

use std::collections::BTreeSet;

use proc_macro2::{Ident, TokenStream};
use quote::{format_ident, quote};
use sofi_types::codegen::DataAttributeName;

use crate::{
    MaudVersion,
    engine::{ElementFields, PreparedModule, global_attributes, ident},
    guard,
    ir::{Element, ValueKind},
};

fn markup_type(version: MaudVersion) -> TokenStream {
    match version {
        MaudVersion::V027 => quote!(::maud::Markup),
        MaudVersion::V028 => quote!(::maud::Html),
    }
}

pub(crate) fn element_items(name: &Ident, close: &str, version: MaudVersion) -> TokenStream {
    let render = match version {
        MaudVersion::V027 => quote! {
            #[allow(deprecated)]
            impl ::maud::Render for #name {
                fn render_to(&self, output: &mut ::std::string::String) {
                    let _ = self.write_html(output);
                }
            }
        },
        MaudVersion::V028 => quote! {
            #[allow(deprecated)]
            impl ::maud::ToHtml for #name {
                fn append_html_to(&self, output: &mut ::maud::Output) {
                    let _ = self.write_html(&mut __SofiEscaped(output));
                }
            }
        },
    };
    let markup_ty = markup_type(version);
    quote! {
        #render
        #[allow(deprecated)]
        impl __SofiElement for #name {
            const __SOFI_CLOSE: &'static str = #close;
            fn __sofi_write_open(&self, f: &mut (impl ::core::fmt::Write + ?Sized)) -> ::core::fmt::Result {
                self.write_open(f)
            }
            fn __sofi_raw_flag(mut self, name: &'static str, flag: bool) -> Self {
                if is_name(name) { self.0.set_flag(name, flag); }
                self
            }
            fn __sofi_raw_optional(self, name: &'static str, value: Option<impl ::core::fmt::Display>) -> Self {
                match value { Some(value) => self.attr(name, value), None => self }
            }
            fn __sofi_attrs(mut self, raw: &str, class: Option<&str>, style: Option<&str>) -> Self {
                self.0.add_forwarded(raw, class, style);
                self
            }
            fn __sofi_children(mut self, children: #markup_ty) -> Self {
                self.0.children = children.into_string();
                self
            }
        }
    }
}

pub(crate) fn runtime_imports(available: impl Fn(&str) -> bool) -> TokenStream {
    let select = |name: &str| available(name).then(|| ident::field(name));
    let common: Vec<_> = [
        "Attrs",
        "DOCTYPE",
        "Html",
        "Markup",
        "Output",
        "Props",
        "Render",
        "Slot",
        "ToHtml",
        "component",
        "display",
        "json_script",
        "render_fn",
    ]
    .into_iter()
    .filter_map(select)
    .collect();
    let common_imports = (!common.is_empty()).then(|| {
        quote! {
            #[allow(unused_imports, reason = "crate-local bindings may use only some helpers")]
            $vis use $sofi::prelude::{#(#common),*};
        }
    });
    let pre_escaped = available("PreEscaped").then(|| quote! { $sofi::__sofi_pre_escaped!($vis); });
    let htmx: Vec<_> = ["HxSwap", "HxTriggers", "hx_swap"].into_iter().filter_map(select).collect();
    let htmx_imports =
        (!htmx.is_empty()).then(|| quote! { $sofi::__sofi_htmx!(imports $vis #(#htmx),*); });
    // The exported schema's `$crate` names the kit, so the binder supplies Sofi's path.
    quote! {
        (@imports $vis:vis, $sofi:ident) => {
            #common_imports
            #pre_escaped
        };
        (@htmx_imports $vis:vis, $sofi:ident) => {
            #htmx_imports
        };
    }
}

pub(crate) fn module_items(
    input: &PreparedModule<'_>,
    elements: &[ElementFields<'_>],
    imports: &TokenStream,
    version: MaudVersion,
) -> TokenStream {
    let bundle =
        input.bundle_url.map(|url| bundle_head(url, input.stylesheets, input.elements, version));
    let schema = schema(input, elements, imports, version);
    let binding = crate::engine::ui_binding(&quote! {
        $sofi::$binder!(crate::$module $(, $($args)*)?);
    });
    let completions = completions::emit(input.elements);
    quote! { #bundle #schema #binding #completions }
}

fn streaming(version: MaudVersion) -> (TokenStream, TokenStream) {
    match version {
        MaudVersion::V027 => (
            TokenStream::new(),
            quote! {
                fn __sofi_append_open(&self, output: &mut ::std::string::String) {
                    let _ = self.__sofi_write_open(output);
                }
                fn __sofi_append_close(output: &mut ::std::string::String) {
                    output.push_str(Self::__SOFI_CLOSE);
                }
            },
        ),
        // Maud's own fmt::Write would escape values twice.
        MaudVersion::V028 => (
            quote! {
                struct __SofiEscaped<'a>(&'a mut ::maud::Output);
                impl ::core::fmt::Write for __SofiEscaped<'_> {
                    fn write_str(&mut self, text: &str) -> ::core::fmt::Result {
                        self.0.push_already_escaped(text);
                        Ok(())
                    }
                }
            },
            quote! {
                fn __sofi_append_open(&self, output: &mut ::maud::Output) {
                    let _ = self.__sofi_write_open(&mut __SofiEscaped(output));
                }
                fn __sofi_append_close(output: &mut ::maud::Output) {
                    output.push_already_escaped(Self::__SOFI_CLOSE);
                }
            },
        ),
    }
}

fn bundle_head(
    url: &str,
    stylesheets: &[String],
    elements: &[Element],
    version: MaudVersion,
) -> TokenStream {
    let tags: Vec<_> = elements.iter().map(|element| &element.tag).collect();
    let (markup, wrap) = crate::static_markup(version);
    let style_links = guard::stylesheet_links(&mut stylesheets.iter().map(String::as_str));
    let head = format!("{style_links}{}", guard::bundle_head(url, &tags));
    quote! {
        #[doc = " Loads the self-contained module produced by `sofi build`."]
        #[doc = " Call once in the document head, not in individual fragments."]
        #[doc = ""]
        #[doc = " # Examples"]
        #[doc = ""]
        #[doc = " In a Maud layout: `::maud::html! { head { (slay::head()) } }`"]
        #[doc = " (where `slay` is this generated module)."]
        #[must_use]
        pub const fn head() -> #markup {
            const HEAD: &str = #head;
            #wrap(HEAD)
        }
    }
}

fn schema(
    module: &PreparedModule<'_>,
    elements: &[ElementFields<'_>],
    imports: &TokenStream,
    version: MaudVersion,
) -> TokenStream {
    const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const FNV_PRIME: u64 = 0x100_0000_01b3;
    let globals = global_attributes::ssr_schema();
    let data = module.data_attributes.map(|names| {
        let names = names.iter().map(DataAttributeName::as_str);
        quote! { [#(#names)*] }
    });
    let rows: Vec<_> = elements.iter().map(schema_row).collect();
    let seed = module
        .schema_scope
        .bytes()
        .fold(FNV_OFFSET, |h, b| (h ^ u64::from(b)).wrapping_mul(FNV_PRIME));
    let hash = core::iter::once(&globals).chain(&data).chain(&rows).fold(seed, |acc, row| {
        row.to_string().bytes().fold(acc, |h, b| (h ^ u64::from(b)).wrapping_mul(FNV_PRIME))
    });
    let export_name = format_ident!("__sofi_schema_{hash:016x}");
    let markup_ty = markup_type(version);
    let (adapter, append) = streaming(version);
    quote! {
        #adapter
        #[doc(hidden)]
        #[allow(dead_code)]
        pub trait __SofiElement: Sized {
            const __SOFI_CLOSE: &'static str;
            fn __sofi_write_open(&self, f: &mut (impl ::core::fmt::Write + ?Sized)) -> ::core::fmt::Result;
            #append
            #[must_use]
            fn __sofi_raw_flag(self, name: &'static str, flag: bool) -> Self;
            #[must_use]
            fn __sofi_raw_optional(self, name: &'static str, value: Option<impl ::core::fmt::Display>) -> Self;
            #[must_use]
            fn __sofi_attrs(self, raw: &str, class: Option<&str>, style: Option<&str>) -> Self;
            #[must_use]
            fn __sofi_children(self, children: #markup_ty) -> Self;
        }
        #[doc(hidden)]
        #[macro_export]
        #[allow(unused_macros, reason = "templates are optional")]
        macro_rules! #export_name {
            ($sofi:ident, $kit:path; $($markup:tt)*) => {
                $sofi::lower_maud! { $kit; $sofi; [{ #globals }; #data #(#rows)*] $($markup)* }
            };
            #imports
        }
        #[doc(hidden)]
        #[allow(unused_imports, reason = "templates are optional")]
        pub use #export_name as __sofi_schema;
    }
}

fn schema_row(code: &ElementFields<'_>) -> TokenStream {
    let tag = code.element.tag.as_str();
    let ty = code.struct_name;
    let attrs = code
        .element
        .attributes
        .iter()
        .zip(&code.field_idents)
        .zip(code.attribute_enums)
        .map(|((field, setter), enum_ident)| schema_attr(field, setter, enum_ident.as_ref()));
    let excluded = &code.global_schema;
    let mut names = code.element.named_slots().map(|(slot, _)| slot).peekable();
    let has_named = names.peek().is_some();
    let has_default = code.has_default;
    // Empty lists disable slot checking for kits without declared named slots.
    let slots = names.chain((has_default && has_named).then_some(""));
    let children = has_default || has_named;
    let events = code.element.events.iter().map(|event| event.name.as_str());
    quote! { #tag #ty #children [#excluded] [#(#slots)*] [#(#events)*] { #(#attrs)* } }
}

fn schema_attr(
    field: &crate::ir::Attribute,
    setter: &Ident,
    enum_ident: Option<&Ident>,
) -> TokenStream {
    let attr = &field.name;
    let flag = field.ty.kind == ValueKind::Boolean;
    let enum_spec = match (enum_ident, &field.ty.kind) {
        (Some(enum_ty), ValueKind::Union(members) | ValueKind::Alias { members, .. }) => {
            schema_enum_spec(enum_ty, members)
        }
        _ => TokenStream::new(),
    };
    quote! { #attr #setter #flag #enum_spec }
}

fn schema_enum_spec(enum_ty: &Ident, members: &[crate::ir::UnionMember]) -> TokenStream {
    let variants = crate::engine::union_variants(members);
    let open_str = members
        .iter()
        .zip(&variants)
        .find_map(|(m, v)| matches!(m, crate::ir::UnionMember::String).then_some(v));
    let open_marker = open_str.map(|v| quote!(@ #v));
    let mut seen = BTreeSet::new();
    let (literals, variant_idents): (Vec<_>, Vec<_>) = members
        .iter()
        .zip(&variants)
        .filter_map(|(member, variant)| {
            let lit = member.literal_text()?;
            seen.replace(lit).is_none().then_some((lit, variant))
        })
        .unzip();
    quote! { [#enum_ty #open_marker #(#literals #variant_idents)*] }
}

#[cfg(test)]
mod tests {
    use crate::{
        MaudVersion,
        engine::PreparedModule,
        ir::{
            Attribute, Detail, Element, Event, Module, ModulePath, Nullish, Slot, UnionMember,
            ValueKind, ValueType,
        },
    };

    #[test]
    fn head_omits_style_when_no_elements() {
        let generated =
            crate::maud::bundle_head("/assets/bundle.abc.js", &[], &[], MaudVersion::compiled())
                .to_string();
        assert!(generated.contains("pub const fn head ()"));
        assert!(generated.contains("modulepreload"));
        assert!(!generated.contains("style"));
        assert!(!generated.contains("whenDefined"));
    }

    #[test]
    fn head_prepends_configured_stylesheets() {
        let styles = vec!["/assets/bundle.1234567890ab.css".to_owned()];
        let generated = crate::maud::bundle_head(
            "/assets/bundle.abc.js",
            &styles,
            &[],
            MaudVersion::compiled(),
        )
        .to_string();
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
            events: vec![Event {
                name: "x-picked".to_owned(),
                text: String::new(),
                description: None,
                detail: Detail::JsOnly,
            }],
            slots: vec![Slot::Default],
            ..Element::new("x-badge".parse().unwrap(), module)
        };
        let generated = PreparedModule::new("kit.json", &[slotted, plain]).emit().root.included();
        assert!(generated.contains(r#"["header" "footer" ""]"#), "{generated}");
        let tokens = generated.parse::<proc_macro2::TokenStream>().unwrap().to_string();
        let header = quote::quote! { $kit; $sofi; }.to_string();
        assert!(tokens.contains(&header), "{generated}");
        assert!(tokens.contains(r#""x-badge" XBadge true [] [] ["x-picked"]"#), "{generated}");
    }

    #[test]
    fn schema_emits_enum_specs_for_closed_and_open_string_unions() {
        let module = Module::Path(ModulePath::new("./button.js"));
        let attr = |name: &str, members: Vec<UnionMember>| Attribute {
            name: name.parse().unwrap(),
            ty: ValueType { kind: ValueKind::Union(members), nullish: Nullish::Neither },
            description: None,
            dropped: None,
            default: None,
            deprecated: None,
        };
        let button = Element {
            attributes: vec![
                attr(
                    "variant",
                    vec![
                        UnionMember::StringLiteral { value: "primary".into(), label: None },
                        UnionMember::StringLiteral { value: "danger".into(), label: None },
                    ],
                ),
                attr(
                    "size",
                    vec![
                        UnionMember::StringLiteral { value: "sm".into(), label: None },
                        UnionMember::String,
                    ],
                ),
            ],
            ..Element::new("sl-button".parse().unwrap(), module)
        };
        let generated = PreparedModule::new("kit.json", &[button]).emit().root.included();
        let tokens = generated.parse::<proc_macro2::TokenStream>().unwrap().to_string();
        assert!(
            tokens.contains(
                r#""variant" variant false [SlButtonVariant "primary" Primary "danger" Danger]"#
            ),
            "{generated}"
        );
        assert!(
            tokens.contains(r#""size" size false [SlButtonSize @ String "sm" Sm]"#),
            "{generated}"
        );
    }

    #[test]
    fn runtime_imports_omit_empty_groups_when_names_collide() {
        let none_available = crate::maud::runtime_imports(|_| false).to_string();
        assert!(!none_available.contains("use"));
        assert!(!none_available.contains("__sofi_pre_escaped"));
        assert!(!none_available.contains("__sofi_htmx"));

        let allow_non_htmx = |name: &str| !matches!(name, "HxSwap" | "HxTriggers" | "hx_swap");
        let no_htmx = crate::maud::runtime_imports(allow_non_htmx).to_string();
        assert!(no_htmx.contains("__sofi_pre_escaped"));
        assert!(!no_htmx.contains("__sofi_htmx"));
    }
}

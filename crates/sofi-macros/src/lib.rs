//! Implementation detail of `sofi::maud_html!`.
mod attribute;
mod completion;
mod component;
#[cfg(feature = "htmx")]
mod htmx;
mod local;
mod lower;
mod parse;
mod schema;

const MAUD_028: bool = cfg!(all(feature = "maud-0-28", not(feature = "maud-0-27")));

/// Lowers markup using the name table supplied by generated bindings.
#[proc_macro]
pub fn lower_maud(input: proc_macro::TokenStream) -> proc_macro::TokenStream {
    parse::expand(input.into()).into()
}

/// Turns a function into a local Maud component; see `sofi::component`.
#[proc_macro_attribute]
pub fn component(
    args: proc_macro::TokenStream,
    input: proc_macro::TokenStream,
) -> proc_macro::TokenStream {
    component::expand(&args.into(), input.into())
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// Derives a compile-time checked prop builder for a component; see `sofi::Props`.
#[proc_macro_derive(Props, attributes(prop, props))]
pub fn derive_props(input: proc_macro::TokenStream) -> proc_macro::TokenStream {
    component::expand_props_derive(input.into())
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// Checks the literal passed to `sofi::hx_swap!` before constructing the typed value.
#[cfg(feature = "htmx")]
#[proc_macro]
pub fn checked_swap(input: proc_macro::TokenStream) -> proc_macro::TokenStream {
    syn::parse2::<htmx::SwapLiteral>(input.into())
        .map(quote::ToTokens::into_token_stream)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// Emits a `#[macro_export]` `html!` wrapper whose `$crate` resolves to the defining UI crate.
#[doc(hidden)]
#[proc_macro]
pub fn export_ui_html(input: proc_macro::TokenStream) -> proc_macro::TokenStream {
    expand_export_ui_html(input.into()).unwrap_or_else(syn::Error::into_compile_error).into()
}

struct ExportUiHtml {
    sofi: proc_macro2::TokenTree,
    root: syn::Ident,
    tail: syn::punctuated::Punctuated<syn::Ident, syn::Token![::]>,
    mode: Option<syn::Ident>,
}

fn parse_export_ui_html(stream: syn::parse::ParseStream<'_>) -> syn::Result<ExportUiHtml> {
    use syn::{Ident, Token, bracketed, ext::IdentExt, punctuated::Punctuated};

    let sofi = stream.parse()?;
    stream.parse::<Token![;]>()?;
    let root = stream.call(Ident::parse_any)?;
    stream.parse::<Token![;]>()?;
    let tail_inner;
    bracketed!(tail_inner in stream);
    let tail = Punctuated::<Ident, Token![::]>::parse_terminated(&tail_inner)?;
    stream.parse::<Token![;]>()?;
    let mode_inner;
    bracketed!(mode_inner in stream);
    let mode = mode_inner.parse()?;
    Ok(ExportUiHtml { sofi, root, tail, mode })
}

fn expand_export_ui_html(input: proc_macro2::TokenStream) -> syn::Result<proc_macro2::TokenStream> {
    use proc_macro2::{Punct, Spacing};
    use quote::quote;
    use syn::{Ident, parse::Parser};

    let ExportUiHtml { sofi, root, tail, mode } = parse_export_ui_html.parse2(input)?;
    let call_site = root.span();
    let mut dollar = Punct::new('$', Spacing::Alone);
    dollar.set_span(call_site);
    let crate_ident = Ident::new("crate", call_site);
    let tail_segments = tail.iter();
    let mode_prefix = mode.map(|m| quote! { #m; });
    let options = quote! { #mode_prefix #dollar #crate_ident #(:: #tail_segments)*; };
    let wrapper = |name: &str, marker: proc_macro2::TokenStream| {
        let export_ident = Ident::new(&format!("__sofi_exported_ui_{name}"), call_site);
        let html_ident = Ident::new(name, call_site);
        quote! {
            #[doc(hidden)]
            #[macro_export]
            macro_rules! #export_ident {
                (#dollar(#dollar markup:tt)*) => {
                    #sofi::maud_html!(#options #marker #dollar(#dollar markup)*)
                };
            }
            #[doc(inline)]
            pub use #export_ident as #html_ident;
        }
    };
    let eager = wrapper("html", quote!());
    let lazy = wrapper("html_lazy", quote!(@__sofi_lazy));
    Ok(quote! { #eager #lazy })
}

#[cfg(test)]
mod tests {
    #[rstest::rstest]
    #[case("class")]
    #[case("class_if")]
    #[case("class_opt")]
    fn class_setters_point_to_the_declared_prop(#[case] name: &str) {
        let input = "pub struct CardProps<'a> { class: Option<&'a str> }";
        let items = crate::component::expand_props_derive(input.parse().unwrap()).unwrap();
        let file = syn::parse2::<syn::File>(items).unwrap();
        let span = file.items.iter().find_map(|item| {
            let syn::Item::Impl(block) = item else { return None };
            block.items.iter().find_map(|member| {
                let syn::ImplItem::Fn(method) = member else { return None };
                let ident = &method.sig.ident;
                (ident == name).then(|| ident.span().source_text())
            })
        });
        assert_eq!(span.flatten().as_deref(), Some("class"));
    }

    #[test]
    fn component_and_setter_hover_docs_survive_expansion() {
        use quote::quote;
        let component = crate::component::expand(&quote!(), quote! {
            /// Filter results.
            pub fn search_bar(#[doc = "User query."] query: &str) -> Markup { maud::html!{(query)} }
        }).unwrap().to_string();
        let props = crate::component::expand_props_derive(quote! {
            pub struct SearchProps {
                #[doc = "Filter by tag."]
                pub tag: String,
            }
        })
        .unwrap()
        .to_string();
        assert!(component.contains("Filter results."));
        assert!(component.contains(&quote!(#[doc = "User query."] pub fn query).to_string()));
        assert!(props.contains(&quote!(#[doc = "Filter by tag."] pub fn tag).to_string()));
    }

    #[test]
    fn emits_snake_case_constructors_and_infers_destructured_props() {
        use quote::quote;
        let positional = crate::component::expand(
            &quote!(),
            quote! {
                pub fn page_layout(title: &str) -> Markup { maud::html! { (title) } }
            },
        )
        .unwrap()
        .to_string();
        assert!(positional.contains("fn __sofi_render_page_layout"), "{positional}");
        assert!(positional.contains("pub fn page_layout < 'a > () -> PageLayout"), "{positional}");
        assert!(positional.contains("pub struct PageLayout"), "{positional}");

        let destructured = crate::component::expand(&quote!(), quote! {
            pub fn card_row(CardProps { title }: CardProps<'_>) -> Markup { maud::html! { (title) } }
        })
        .unwrap()
        .to_string();
        assert!(destructured.contains("fn __sofi_render_card_row"), "{destructured}");
        assert!(destructured.contains("pub fn card_row < 'a > ()"), "{destructured}");
        assert!(destructured.contains("pub struct CardRow ;"), "{destructured}");

        let named = crate::component::expand(
            &quote!(),
            quote! {
                pub fn summary_box(p: SummaryProps) -> Markup { maud::html! { (p.text) } }
            },
        )
        .unwrap()
        .to_string();
        assert!(named.contains("fn __sofi_render_summary_box"), "{named}");
        assert!(named.contains("pub fn summary_box ()"), "{named}");
    }
}

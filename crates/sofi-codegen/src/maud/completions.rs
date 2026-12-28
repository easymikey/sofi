//! Qualified paths for completing one Maud name segment at a time.

use std::collections::{BTreeMap, BTreeSet};

use proc_macro2::TokenStream;
use quote::{format_ident, quote};

use crate::{backend::ModuleCode, engine::ident};

pub(in crate::maud) fn emit(module: &ModuleCode<'_>) -> TokenStream {
    let elements: BTreeMap<_, _> = module
        .elements
        .iter()
        .map(|code| (code.element.tag.as_str(), &code.fields))
        .filter(|(tag, _)| supported(tag))
        .collect();
    let tags = groups(elements.keys().copied());
    let attrs = elements.into_iter().map(|(tag, fields)| {
        let scope = format_ident!("t_{}", tag.replace('-', "_"));
        let attrs = groups(
            fields.iter().map(|field| field.attribute.name.as_str()).filter(|name| supported(name)),
        );
        quote! { pub mod #scope { #attrs } }
    });
    quote! {
        #[doc(hidden)]
        #[allow(non_upper_case_globals, reason = "completion paths preserve web spellings")]
        pub mod __sofi_completions {
            pub mod tags { #tags }
            pub mod attrs { #(#attrs)* }
        }
    }
}

// Only '-' may become '_': accepting literal underscores would merge distinct scopes.
// These segments are valid Rust identifiers, including raw keywords except path roots.
fn supported(name: &str) -> bool {
    name.split('-').all(|part| {
        !matches!(part, "self" | "super" | "crate")
            && part.starts_with(|c: char| c.is_ascii_lowercase())
            && part.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
    })
}

fn segments(name: &str) -> impl Iterator<Item = (String, &str)> {
    name.split('-').scan(String::from("p"), |prefix, part| {
        let scope = match prefix.as_str() {
            "p" => String::from("root"),
            _ => prefix.clone(),
        };
        *prefix = format!("{prefix}_{part}");
        Some((scope, part))
    })
}

// Statics insert the bare segment, unlike child modules which can append `::`.
fn groups<'a>(names: impl IntoIterator<Item = &'a str>) -> TokenStream {
    let unique: BTreeSet<_> = names.into_iter().flat_map(segments).collect();
    let sorted: Vec<_> = unique.into_iter().collect();
    sorted
        .chunk_by(|a, b| a.0 == b.0)
        .filter_map(|group| {
            let module = format_ident!("{}", group.first()?.0);
            let items = group.iter().map(|(_, part)| ident::field(part));
            Some(quote! { pub mod #module { #(pub static #items: () = ();)* } })
        })
        .collect()
}

#[cfg(test)]
fn paths(item: &syn::Item, prefix: &str) -> Vec<String> {
    if let syn::Item::Static(value) = item {
        return vec![format!("{prefix}{}", value.ident)];
    }
    let syn::Item::Mod(scope) = item else { panic!("expected a completion module") };
    let (_, children) = scope.content.as_ref().unwrap();
    let next = format!("{prefix}{}::", scope.ident);
    children.iter().flat_map(|child| paths(child, &next)).collect()
}

#[cfg(test)]
mod tests {
    use crate::{
        TypedMaud,
        engine::PreparedModule,
        ir::{Attribute, Element, Module, ModulePath, Nullish, ValueKind, ValueType},
    };

    #[test]
    fn completion_paths_use_web_segments_without_ambiguous_aliases() {
        let module = Module::Path(ModulePath::new("./button.js"));
        let mut button = Element::new("ui-button".parse().unwrap(), module.clone());
        button.attributes =
            ["aria-label", "aria_label", "label", "type", "gen", "bad-", "self", "v-2"]
                .into_iter()
                .map(|name| Attribute {
                    name: name.parse().unwrap(),
                    ty: ValueType { kind: ValueKind::Boolean, nullish: Nullish::Neither },
                    description: None,
                    dropped: None,
                    default: None,
                    deprecated: None,
                })
                .collect();
        let icon = Element::new("ui-icon-button".parse().unwrap(), module);
        let generated = PreparedModule::new("kit.json", &[icon, button]).emit(&TypedMaud).unwrap();
        let file = syn::parse_file(&generated.root.included()).unwrap();
        let completions = file
            .items
            .iter()
            .find(
                |item| matches!(item, syn::Item::Mod(scope) if scope.ident == "__sofi_completions"),
            )
            .unwrap();
        let mut found = crate::maud::completions::paths(completions, "");
        found.sort();
        assert_eq!(
            found,
            [
                "__sofi_completions::attrs::t_ui_button::p_aria::label",
                "__sofi_completions::attrs::t_ui_button::root::aria",
                "__sofi_completions::attrs::t_ui_button::root::label",
                "__sofi_completions::attrs::t_ui_button::root::r#gen",
                "__sofi_completions::attrs::t_ui_button::root::r#type",
                "__sofi_completions::tags::p_ui::button",
                "__sofi_completions::tags::p_ui::icon",
                "__sofi_completions::tags::p_ui_icon::button",
                "__sofi_completions::tags::root::ui",
            ]
        );
    }
}

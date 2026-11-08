// style: legacy
//! One file per element plus `mod.rs` for what several elements share.
use std::collections::{HashMap, HashSet};

use heck::ToSnakeCase;
use proc_macro2::{Ident, TokenStream, TokenTree};
use quote::{ToTokens, format_ident};
use syn::parse_quote;

use super::{Bodies, Printed};
use crate::{Error, ir::Element};

/// The files of a split module.
pub(crate) struct Split {
    /// `mod.rs`: shared items and the element modules.
    pub(crate) shared: String,
    /// File name and text of each element module.
    pub(crate) files: Vec<(String, String)>,
}

/// How `mod.rs` reaches the file of an element module.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Link<'a> {
    /// `pub mod sl_button;`, which a module directory on disk resolves.
    Mod,
    /// `pub mod sl_button { include!(..) }` naming the file under `OUT_DIR`,
    /// in the directory given, with `/` between its components. A `pub mod x;`
    /// inside an `include!`d file would look for `x.rs` next to the including
    /// source file. An included file holds no inner attribute or `//!`, so
    /// `mod.rs` drops them.
    Include(&'a str),
}

impl Link<'_> {
    /// The declaration of the module `name`.
    fn module(self, name: &Ident) -> TokenStream {
        match self {
            Self::Mod => quote::quote!(pub mod #name;),
            Self::Include(dir) => {
                let file = format!("/{dir}/{name}.rs");
                quote::quote!(pub mod #name { include!(concat!(env!("OUT_DIR"), #file)); })
            }
        }
    }

    /// The inner attributes `mod.rs` keeps.
    fn inner(self, attrs: Vec<syn::Attribute>) -> Vec<syn::Attribute> {
        match self {
            Self::Mod => attrs,
            Self::Include(_) => Vec::new(),
        }
    }
}

/// [`split_with`] for a module directory on disk.
pub(crate) fn split(
    printed: &Printed,
    elements: &[Element],
    structs: &[Ident],
    features: bool,
) -> Result<Split, Error> {
    split_with(printed, elements, structs, features, Link::Mod)
}

/// Splits the `printed` module of `elements`, whose structs are `structs`:
/// each element file holds its struct and the items only it reaches; with
/// `features`, each element module is behind the feature named after its tag;
/// `mod.rs` reaches the files as `link` says. Each file gets the macro bodies
/// of its own placeholders, so they keep their formatting.
pub(crate) fn split_with(
    printed: &Printed,
    elements: &[Element],
    structs: &[Ident],
    features: bool,
    link: Link<'_>,
) -> Result<Split, Error> {
    let header = printed.text.lines().next().unwrap_or_default();
    let file = syn::parse_file(&printed.text)?;
    let roots: HashMap<String, usize> = structs
        .iter()
        .enumerate()
        .map(|(index, name)| (name.to_string(), index))
        .collect();
    let mut items: Vec<(Option<String>, HashSet<String>, syn::Item)> = file
        .items
        .into_iter()
        .map(|item| (key(&item), refs(&item, &printed.bodies), item))
        .collect();
    // An impl for a foreign type (`From<SlButtonStyle> for Option<String>`)
    // goes with the type of the file it names.
    let defined: HashSet<String> = items
        .iter()
        .filter(|(.., item)| !attached(item))
        .filter_map(|(key, ..)| key.clone())
        .collect();
    for (key, names, item) in &mut items {
        if attached(item) && key.as_ref().is_none_or(|key| !defined.contains(key)) {
            *key = names
                .iter()
                .filter(|name| defined.contains(*name))
                .min()
                .cloned();
        }
    }
    let homes = homes(&items, structs, &roots);
    // Explicit imports both ways: glob imports between 100+ modules make
    // `cargo check` several times slower.
    let mut home_of: HashMap<String, Option<usize>> = HashMap::new();
    let mut exports: Vec<Vec<Ident>> = structs.iter().map(|_| Vec::new()).collect();
    let mut needs: Vec<HashSet<String>> =
        structs.iter().map(|_| HashSet::new()).collect();
    for ((key, names, item), &home) in items.iter().zip(&homes) {
        if let Some(need) = home.and_then(|index| needs.get_mut(index)) {
            need.extend(names.iter().cloned());
        }
        let Some(key) = key.as_ref().filter(|_| !attached(item)) else {
            continue;
        };
        home_of.insert(key.clone(), home);
        if let Some(export) = home.and_then(|index| exports.get_mut(index))
            && public(item)
        {
            export.push(format_ident!("{key}"));
        }
    }
    let mut shared = Vec::new();
    let mut parts: Vec<Vec<syn::Item>> = structs.iter().map(|_| Vec::new()).collect();
    for ((_, names, mut item), home) in items.into_iter().zip(homes) {
        if let Some(part) = home.and_then(|index| parts.get_mut(index)) {
            part.push(item);
            continue;
        }
        if features && names.iter().any(|name| roots.contains_key(name)) {
            gate(&mut item, &roots, elements)?;
        }
        shared.push(item);
    }
    let mut files = Vec::new();
    let mut decls: Vec<syn::Item> = Vec::new();
    for (index, (((name, element), part), (exported, needed))) in structs
        .iter()
        .zip(elements)
        .zip(parts)
        .zip(exports.iter().zip(&needs))
        .enumerate()
    {
        let module = format_ident!("{}", name.to_string().to_snake_case());
        let tag = &element.tag;
        let cfg = features.then(|| quote::quote!(#[cfg(feature = #tag)]));
        let declaration = link.module(&module);
        decls.push(parse_quote!(#cfg #declaration));
        decls.push(parse_quote!(#cfg #[allow(unused_imports, reason = "a crate may use only some of the elements")] pub use #module::{#(#exported),*};));
        let mut imports: Vec<&String> = needed
            .iter()
            .filter(|need| home_of.get(*need).is_some_and(|home| *home != Some(index)))
            .collect();
        imports.sort();
        let imports = imports.into_iter().map(|need| format_ident!("{need}"));
        let mut body: Vec<syn::Item> = vec![parse_quote!(use super::{#(#imports),*};)];
        body.extend(part);
        files.push((
            format!("{module}.rs"),
            text(header, Vec::new(), body, &printed.bodies),
        ));
    }
    // A `macro_rules!` is in scope only for the modules declared after it.
    // With no feature enabled no element calls it.
    let (macros, shared): (Vec<syn::Item>, Vec<syn::Item>) =
        shared.into_iter().partition(defines_macro);
    let macros = macros.into_iter().map(|mut item| {
        if let syn::Item::Macro(rules) = &mut item {
            rules.attrs.push(parse_quote!(#[allow(unused_macros)]));
        }
        item
    });
    let decls: Vec<syn::Item> = macros.into_iter().chain(decls).chain(shared).collect();
    Ok(Split {
        shared: text(header, link.inner(file.attrs), decls, &printed.bodies),
        files,
    })
}

/// The cargo features of `elements` behind `--features`: each tag with the
/// tags it depends on, in the manifest's `dependencies` or by naming another
/// element's struct.
pub(crate) fn features(
    printed: &Printed,
    elements: &[Element],
    structs: &[Ident],
) -> Result<Vec<(String, Vec<String>)>, Error> {
    let file = syn::parse_file(&printed.text)?;
    let mut names: Vec<HashSet<String>> = vec![HashSet::new(); structs.len()];
    let index: HashMap<String, usize> = structs
        .iter()
        .enumerate()
        .map(|(index, name)| (name.to_string(), index))
        .collect();
    for item in &file.items {
        if let Some(own) = key(item)
            .and_then(|key| index.get(&key))
            .and_then(|&at| names.get_mut(at))
        {
            own.extend(refs(item, &printed.bodies));
        }
    }
    Ok(elements
        .iter()
        .zip(&names)
        .zip(structs)
        .map(|((element, names), own)| {
            let mut needs: Vec<String> = elements
                .iter()
                .zip(structs)
                .filter(|(other, name)| {
                    *name != own
                        && (element
                            .dependencies
                            .iter()
                            .any(|d| d.as_str() == other.tag.as_str())
                            || names.contains(&name.to_string()))
                })
                .map(|(other, _)| other.tag.to_string())
                .collect();
            needs.sort();
            (element.tag.to_string(), needs)
        })
        .collect())
}

/// Where each item goes: `Some(index)` for the file of element `index`,
/// `None` for `mod.rs`. A type goes with the one element that reaches it,
/// or when none does with the element its name starts with (`SlButtonPart`),
/// unless a shared item names it too.
fn homes(
    items: &[(Option<String>, HashSet<String>, syn::Item)],
    structs: &[Ident],
    roots: &HashMap<String, usize>,
) -> Vec<Option<usize>> {
    let keys: HashSet<&str> = items
        .iter()
        .filter_map(|(key, ..)| key.as_deref())
        .collect();
    let mut deps: HashMap<&str, HashSet<&str>> = HashMap::new();
    for (key, names, _) in items {
        if let Some(key) = key.as_deref() {
            deps.entry(key).or_default().extend(
                names
                    .iter()
                    .map(String::as_str)
                    .filter(|name| *name != key && keys.contains(name)),
            );
        }
    }
    let mut reached: HashMap<&str, Vec<usize>> = HashMap::new();
    for (index, name) in structs.iter().enumerate() {
        let Some(&start) = keys.get(name.to_string().as_str()) else {
            continue;
        };
        let mut seen = HashSet::from([start]);
        let mut stack = vec![start];
        while let Some(key) = stack.pop() {
            for &dep in deps.get(key).into_iter().flatten() {
                if !roots.contains_key(dep) && seen.insert(dep) {
                    reached.entry(dep).or_default().push(index);
                    stack.push(dep);
                }
            }
        }
    }
    let mut owner: HashMap<&str, Option<usize>> = keys
        .iter()
        .map(|&key| {
            let only = match reached.get(key).map(Vec::as_slice) {
                Some(&[only]) => Some(only),
                Some(_) => None,
                None => roots
                    .iter()
                    .filter(|(root, _)| key.starts_with(root.as_str()))
                    .max_by_key(|(root, _)| root.len())
                    .map(|(_, &index)| index),
            };
            (key, roots.get(key).copied().or(only))
        })
        .collect();
    let mut stack: Vec<&str> = items
        .iter()
        .filter(|(key, ..)| {
            key.as_deref()
                .is_none_or(|key| owner.get(key).copied().flatten().is_none())
        })
        .flat_map(|(_, names, _)| names.iter().map(String::as_str))
        .collect();
    while let Some(name) = stack.pop() {
        if roots.contains_key(name) {
            continue;
        }
        if let Some(slot) = owner.get_mut(name)
            && slot.take().is_some()
        {
            stack.extend(deps.get(name).into_iter().flatten().copied());
        }
    }
    items
        .iter()
        .map(|(key, ..)| {
            key.as_deref()
                .and_then(|key| owner.get(key).copied().flatten())
        })
        .collect()
}

/// Puts each entry of a shared array that names an element struct behind
/// that element's feature; any other shared item naming one is an error.
fn gate(
    item: &mut syn::Item,
    roots: &HashMap<String, usize>,
    elements: &[Element],
) -> Result<(), Error> {
    if let syn::Item::Const(constant) = item
        && let syn::Expr::Reference(reference) = &mut *constant.expr
        && let syn::Expr::Array(array) = &mut *reference.expr
    {
        for entry in &mut array.elems {
            let mut names = HashSet::new();
            idents(entry.to_token_stream(), &mut names);
            let Some(&index) = names.iter().find_map(|name| roots.get(name)) else {
                continue;
            };
            if let (syn::Expr::Tuple(tuple), Some(Element { tag, .. })) =
                (entry, elements.get(index))
            {
                tuple.attrs.push(parse_quote!(#[cfg(feature = #tag)]));
            }
        }
        return Ok(());
    }
    Err(Error::SharedNamesElement(
        key(item).unwrap_or_else(|| "an item".to_owned()),
    ))
}

/// Whether `item` adds to a type defined elsewhere: an `impl`, or a macro call
/// whose first identifier is the type (`__sofi_globals!(SlButton; ..)`), which
/// goes with that type.
fn attached(item: &syn::Item) -> bool {
    matches!(item, syn::Item::Impl(_))
        || matches!(item, syn::Item::Macro(item) if item.ident.is_none())
}

/// Whether `item` is a `macro_rules!` definition.
fn defines_macro(item: &syn::Item) -> bool {
    matches!(item, syn::Item::Macro(item) if item.ident.is_some())
}

/// Whether `item` is `pub`.
#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "syn items and types are non-exhaustive; the rest have no name"
)]
const fn public(item: &syn::Item) -> bool {
    let vis = match item {
        syn::Item::Struct(item) => &item.vis,
        syn::Item::Enum(item) => &item.vis,
        syn::Item::Fn(item) => &item.vis,
        syn::Item::Const(item) => &item.vis,
        syn::Item::Static(item) => &item.vis,
        syn::Item::Type(item) => &item.vis,
        syn::Item::Trait(item) => &item.vis,
        _ => return false,
    };
    matches!(vis, syn::Visibility::Public(_))
}

/// The name an item defines, or for an impl or a macro call the type it is
/// for.
#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "syn items and types are non-exhaustive; the rest have no name"
)]
fn key(item: &syn::Item) -> Option<String> {
    if let syn::Item::Macro(item) = item {
        return item
            .mac
            .tokens
            .clone()
            .into_iter()
            .find_map(|tree| match tree {
                TokenTree::Ident(ident) => Some(ident.to_string()),
                TokenTree::Group(_) | TokenTree::Punct(_) | TokenTree::Literal(_) => {
                    None
                }
            })
            .filter(|_| item.ident.is_none());
    }
    let ident = match item {
        syn::Item::Struct(item) => &item.ident,
        syn::Item::Enum(item) => &item.ident,
        syn::Item::Fn(item) => &item.sig.ident,
        syn::Item::Const(item) => &item.ident,
        syn::Item::Static(item) => &item.ident,
        syn::Item::Type(item) => &item.ident,
        syn::Item::Trait(item) => &item.ident,
        syn::Item::Impl(item) => match &*item.self_ty {
            syn::Type::Path(path) => &path.path.segments.last()?.ident,
            _ => return None,
        },
        _ => return None,
    };
    Some(ident.to_string())
}

/// The names `item` refers to: identifiers not after `::`, and for an enum
/// only those of its variants' fields, so a variant named like an element
/// struct does not tie the two. A macro body behind a placeholder in `item`
/// counts as part of it.
fn refs(item: &syn::Item, bodies: &Bodies) -> HashSet<String> {
    let mut names = HashSet::new();
    if let syn::Item::Enum(item) = item {
        for variant in &item.variants {
            idents(variant.fields.to_token_stream(), &mut names);
        }
    } else {
        idents(item.to_token_stream(), &mut names);
    }
    let in_bodies: Vec<TokenStream> =
        names.iter().map(|name| bodies.tokens(name)).collect();
    in_bodies.into_iter().fold(names, |mut names, tokens| {
        idents(tokens, &mut names);
        names
    })
}

/// Every identifier in `tokens` not right after `::` into `names`.
fn idents(tokens: TokenStream, names: &mut HashSet<String>) {
    let mut colons = 0;
    for tree in tokens {
        match tree {
            TokenTree::Ident(ident) => {
                if colons < 2 {
                    names.insert(ident.to_string());
                }
                colons = 0;
            }
            TokenTree::Group(group) => {
                idents(group.stream(), names);
                colons = 0;
            }
            TokenTree::Punct(punct) if punct.as_char() == ':' => colons += 1,
            TokenTree::Punct(_) | TokenTree::Literal(_) => colons = 0,
        }
    }
}

/// `items` printed under `header`, with the `bodies` of their placeholders.
fn text(
    header: &str,
    attrs: Vec<syn::Attribute>,
    items: Vec<syn::Item>,
    bodies: &Bodies,
) -> String {
    let file = syn::File {
        shebang: None,
        attrs,
        items,
    };
    bodies.apply(format!("{header}\n\n{}", prettyplease::unparse(&file)))
}

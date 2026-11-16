//! One file per element plus `mod.rs` for what several elements share.
use std::collections::{BTreeMap, BTreeSet};

use heck::ToSnakeCase;
use proc_macro2::{Ident, TokenStream, TokenTree};
use quote::{ToTokens, format_ident};
use syn::parse_quote;

use super::{Bodies, Printed};
use crate::{Error, model::Element};

/// The files of a split module.
pub(crate) struct Split {
    /// `mod.rs`: shared items and the element modules.
    pub(crate) shared: String,
    /// File name and text of each element module.
    pub(crate) files: Vec<(String, String)>,
}

/// How `mod.rs` reaches the element modules: through `link`, gated as
/// `gating` says.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Wiring<'a> {
    /// How `mod.rs` closures each element file.
    pub(crate) link: Link<'a>,
    /// Whether each element module is behind its feature.
    pub(crate) gating: Gating,
}

/// Whether `mod.rs` puts each element module behind a cargo feature.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Gating {
    /// Every module is always compiled.
    Ungated,
    /// Each module is behind the feature named after its tag.
    PerFeature,
}

/// How `mod.rs` closures the file of an element module.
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
            Self::Include(dir) => included(name, dir),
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

/// The module `name` that includes its file from `dir` under `OUT_DIR`.
fn included(name: &Ident, dir: &str) -> TokenStream {
    let file = format!("/{dir}/{name}.rs");
    quote::quote!(pub mod #name { include!(concat!(env!("OUT_DIR"), #file)); })
}

/// The key of an item: an attached item whose own key names no type of the
/// file goes under the first type of the file it `names`.
fn home_key(
    key: Option<String>,
    names: &BTreeSet<String>,
    item: &syn::Item,
    defined: &BTreeSet<String>,
) -> Option<String> {
    if attached(item) && key.as_ref().is_none_or(|key| !defined.contains(key)) {
        names.iter().filter(|name| defined.contains(*name)).min().cloned()
    } else {
        key
    }
}

/// `item` behind its element's feature when `roots` (given only with
/// features) holds a struct it `names`.
fn gated(
    item: syn::Item,
    names: &BTreeSet<String>,
    roots: Option<&BTreeMap<String, usize>>,
    elements: &[Element],
) -> Result<syn::Item, Error> {
    match roots {
        Some(roots) if names.iter().any(|name| roots.contains_key(name)) => {
            gate(item, roots, elements)
        }
        Some(_) | None => Ok(item),
    }
}

/// Splits the `printed` module of `elements`, whose structs are `structs`:
/// each element file holds its struct and the items only it closures; `mod.rs`
/// reaches the files as `wiring` says. Each file gets the macro bodies of its
/// own placeholders, so they keep their formatting.
pub(crate) fn split_with(
    printed: &Printed,
    elements: &[Element],
    structs: &[String],
    Wiring { link, gating }: Wiring<'_>,
) -> Result<Split, Error> {
    let header = printed.text.lines().next().unwrap_or_default();
    let file = syn::parse_file(&printed.text)?;
    let roots: BTreeMap<String, usize> =
        structs.iter().enumerate().map(|(index, name)| (name.clone(), index)).collect();
    let gate_by = match gating {
        Gating::PerFeature => Some(&roots),
        Gating::Ungated => None,
    };
    let parsed: Vec<(Option<String>, BTreeSet<String>, syn::Item)> = file
        .items
        .into_iter()
        .map(|item| (key(&item), refs(&item, &printed.bodies), item))
        .collect();
    // An impl for a foreign type (`From<SlButtonStyle> for Option<String>`)
    // goes with the type of the file it names.
    let defined: BTreeSet<String> = parsed
        .iter()
        .filter(|(.., item)| !attached(item))
        .filter_map(|(key, ..)| key.clone())
        .collect();
    let items: Vec<(Option<String>, BTreeSet<String>, syn::Item)> = parsed
        .into_iter()
        .map(|(key, names, item)| (home_key(key, &names, &item, &defined), names, item))
        .collect();
    let homes = homes(&items, structs, &roots);
    // Explicit imports both ways: glob imports between 100+ modules make
    // `cargo check` several times slower.
    let home_of: BTreeMap<String, Option<usize>> = items
        .iter()
        .zip(&homes)
        .filter_map(|((key, _, item), &home)| {
            key.as_ref().filter(|_| !attached(item)).map(|key| (key.clone(), home))
        })
        .collect();
    let exports = exports(&items, &homes, structs.len());
    let needs = needs(&items, &homes, structs.len());
    // `syn::Item` is not `Clone`: peel off one element's items at a time.
    let (parts, rest) = (0..structs.len()).fold(
        (Vec::<Vec<syn::Item>>::new(), items.into_iter().zip(homes).collect::<Vec<_>>()),
        |(parts, rest), index| {
            let (mine, rest): (Vec<_>, Vec<_>) =
                rest.into_iter().partition(|(_, home)| *home == Some(index));
            let mine = mine.into_iter().map(|((_, _, item), _)| item).collect();
            (parts.into_iter().chain([mine]).collect(), rest)
        },
    );
    let shared = rest
        .into_iter()
        .map(|((_, names, item), _)| gated(item, &names, gate_by, elements))
        .collect::<Result<Vec<syn::Item>, Error>>()?;
    let (files, decls): (Vec<(String, String)>, Vec<[syn::Item; 2]>) = structs
        .iter()
        .zip(elements)
        .zip(parts)
        .zip(exports.iter().zip(&needs))
        .enumerate()
        .map(|(index, (((name, element), part), (exported, needed)))| {
            let module = format_ident!("{}", name.to_snake_case());
            let tag = &element.tag;
            let cfg = gate_by.map(|_| quote::quote!(#[cfg(feature = #tag)]));
            let declaration = link.module(&module);
            let decl = parse_quote!(#cfg #declaration);
            let export = parse_quote!(#cfg pub use #module::{#(#exported),*};);
            // `needed` is a set: already sorted.
            let imports = needed
                .iter()
                .filter(|need| home_of.get(*need).is_some_and(|home| *home != Some(index)))
                .map(|need| format_ident!("{need}"));
            let body: Vec<syn::Item> =
                std::iter::once(parse_quote!(use super::{#(#imports),*};)).chain(part).collect();
            (
                (format!("{module}.rs"), text(header, Vec::new(), body, &printed.bodies)),
                [decl, export],
            )
        })
        .unzip();
    let decls = decls.into_iter().flatten();
    // A `macro_rules!` is in scope only for the modules declared after it.
    // With no feature enabled no element calls it.
    let (macros, shared): (Vec<syn::Item>, Vec<syn::Item>) =
        shared.into_iter().partition(defines_macro);
    let decls: Vec<syn::Item> = macros.into_iter().chain(decls).chain(shared).collect();
    Ok(Split { shared: text(header, link.inner(file.attrs), decls, &printed.bodies), files })
}

/// The cargo features of `elements` behind `--features`: each tag with the
/// tags it depends on, in the manifest's `dependencies` or by naming another
/// element's struct.
pub(crate) fn features(
    printed: &Printed,
    elements: &[Element],
    structs: &[String],
) -> Result<Vec<(String, Vec<String>)>, Error> {
    let file = syn::parse_file(&printed.text)?;
    let names: Vec<BTreeSet<String>> = structs
        .iter()
        .map(|name| {
            file.items
                .iter()
                .filter(|item| key(item).is_some_and(|key| key == *name))
                .flat_map(|item| refs(item, &printed.bodies))
                .collect()
        })
        .collect();
    Ok(elements
        .iter()
        .zip(&names)
        .zip(structs)
        .map(|((element, names), own)| {
            let needs: BTreeSet<String> = elements
                .iter()
                .zip(structs)
                .filter(|(other, name)| *name != own && needs_element(element, names, other, name))
                .map(|(other, _)| other.tag.to_string())
                .collect();
            (element.tag.to_string(), needs.into_iter().collect())
        })
        .collect())
}

/// Whether `element`, whose items name `names`, needs `other` with the
/// struct `name`: a manifest dependency or a named struct.
fn needs_element(element: &Element, names: &BTreeSet<String>, other: &Element, name: &str) -> bool {
    element.dependencies.iter().any(|d| d.as_str() == other.tag.as_str()) || names.contains(name)
}

/// The public items each element file exports.
fn exports(
    items: &[(Option<String>, BTreeSet<String>, syn::Item)],
    homes: &[Option<usize>],
    count: usize,
) -> Vec<Vec<Ident>> {
    (0..count)
        .map(|index| {
            items
                .iter()
                .zip(homes)
                .filter(|((_, _, item), home)| **home == Some(index) && exportable(item))
                .filter_map(|((key, ..), _)| key.as_ref().map(|key| format_ident!("{key}")))
                .collect()
        })
        .collect()
}

/// Whether an element file exports `item`: public and not attached to a
/// type.
fn exportable(item: &syn::Item) -> bool {
    !attached(item) && public(item)
}

/// The names the items of each element file refer to.
fn needs(
    items: &[(Option<String>, BTreeSet<String>, syn::Item)],
    homes: &[Option<usize>],
    count: usize,
) -> Vec<BTreeSet<String>> {
    (0..count)
        .map(|index| {
            items
                .iter()
                .zip(homes)
                .filter(|(_, home)| **home == Some(index))
                .flat_map(|((_, names, _), _)| names.iter().cloned())
                .collect()
        })
        .collect()
}

/// Where each item goes: `Some(index)` for the file of element `index`,
/// `None` for `mod.rs`. A type goes with the one element that closures it,
/// or when none does with the element its name starts with (`SlButtonPart`),
/// unless a shared item names it too.
fn homes(
    items: &[(Option<String>, BTreeSet<String>, syn::Item)],
    structs: &[String],
    roots: &BTreeMap<String, usize>,
) -> Vec<Option<usize>> {
    let keys: BTreeSet<&str> = items.iter().filter_map(|(key, ..)| key.as_deref()).collect();
    let deps: BTreeMap<&str, BTreeSet<&str>> = keys
        .iter()
        .map(|&key| {
            let names = items
                .iter()
                .filter(|(own, ..)| own.as_deref() == Some(key))
                .flat_map(|(_, names, _)| names.iter().map(String::as_str))
                .filter(|name| *name != key && keys.contains(name))
                .collect();
            (key, names)
        })
        .collect();
    let closures: Vec<(usize, BTreeSet<&str>)> = structs
        .iter()
        .enumerate()
        .filter_map(|(index, name)| {
            let &start = keys.get(name.as_str())?;
            let first = deps.get(start).into_iter().flatten().copied().collect();
            let seen = grow(&deps, &|dep| !roots.contains_key(dep), BTreeSet::from([start]), first);
            Some((index, seen))
        })
        .collect();
    let owner: BTreeMap<&str, Option<usize>> = keys
        .iter()
        .map(|&key| {
            let reached: Vec<usize> = closures
                .iter()
                .filter(|(_, reach)| reach.contains(key))
                .map(|&(index, _)| index)
                .collect();
            let only = match reached.as_slice() {
                &[only] => Some(only),
                [] => roots
                    .iter()
                    .filter(|(root, _)| key.starts_with(root.as_str()))
                    .max_by_key(|(root, _)| root.len())
                    .map(|(_, &index)| index),
                _ => None,
            };
            (key, roots.get(key).copied().or(only))
        })
        .collect();
    let shared: Vec<&str> = items
        .iter()
        .filter(|(key, ..)| {
            key.as_deref().is_none_or(|key| owner.get(key).copied().flatten().is_none())
        })
        .flat_map(|(_, names, _)| names.iter().map(String::as_str))
        .collect();
    let dropped = grow(
        &deps,
        &|name| !roots.contains_key(name) && owner.get(name).copied().flatten().is_some(),
        BTreeSet::new(),
        shared,
    );
    items
        .iter()
        .map(|(key, ..)| {
            key.as_deref()
                .filter(|key| !dropped.contains(key))
                .and_then(|key| owner.get(key).copied().flatten())
        })
        .collect()
}

/// `seen` and every name reached from `frontier` through `deps`, passing only
/// names `allowed` accepts.
fn grow<'a>(
    deps: &BTreeMap<&'a str, BTreeSet<&'a str>>,
    allowed: &dyn Fn(&str) -> bool,
    seen: BTreeSet<&'a str>,
    frontier: Vec<&'a str>,
) -> BTreeSet<&'a str> {
    let fresh: BTreeSet<&str> =
        frontier.into_iter().filter(|name| allowed(name) && !seen.contains(name)).collect();
    if fresh.is_empty() {
        return seen;
    }
    let next =
        fresh.iter().flat_map(|name| deps.get(name).into_iter().flatten().copied()).collect();
    grow(deps, allowed, seen.union(&fresh).copied().collect(), next)
}

/// Puts each entry of a shared array that names an element struct behind
/// that element's feature; any other shared item naming one is an error.
fn gate(
    item: syn::Item,
    roots: &BTreeMap<String, usize>,
    elements: &[Element],
) -> Result<syn::Item, Error> {
    let shown = key(&item).unwrap_or_else(|| "an item".to_owned());
    if let syn::Item::Const(mut constant) = item
        && let syn::Expr::Reference(reference) = &mut *constant.expr
        && let syn::Expr::Array(array) = &mut *reference.expr
    {
        array.elems = std::mem::take(&mut array.elems)
            .into_iter()
            .map(|entry| gate_entry(entry, roots, elements))
            .collect();
        return Ok(syn::Item::Const(constant));
    }
    Err(Error::SharedNamesElement(shown))
}

/// The array `entry` behind the feature of the element struct it names, if
/// any.
fn gate_entry(
    entry: syn::Expr,
    roots: &BTreeMap<String, usize>,
    elements: &[Element],
) -> syn::Expr {
    let names = idents(entry.to_token_stream());
    let element =
        names.iter().find_map(|name| roots.get(name)).and_then(|&index| elements.get(index));
    match (entry, element) {
        (syn::Expr::Tuple(tuple), Some(Element { tag, .. })) => syn::Expr::Tuple(syn::ExprTuple {
            attrs: tuple.attrs.into_iter().chain([parse_quote!(#[cfg(feature = #tag)])]).collect(),
            ..tuple
        }),
        (entry, _) => entry,
    }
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
fn public(item: &syn::Item) -> bool {
    // `syn::Item` is non-exhaustive, so the kinds with a name are tried one by one.
    let vis = if let syn::Item::Struct(item) = item {
        &item.vis
    } else if let syn::Item::Enum(item) = item {
        &item.vis
    } else if let syn::Item::Fn(item) = item {
        &item.vis
    } else if let syn::Item::Const(item) = item {
        &item.vis
    } else if let syn::Item::Static(item) = item {
        &item.vis
    } else if let syn::Item::Type(item) = item {
        &item.vis
    } else if let syn::Item::Trait(item) = item {
        &item.vis
    } else {
        return false;
    };
    matches!(vis, syn::Visibility::Public(_))
}

/// The name an item defines, or for an impl or a macro call the type it is
/// for.
fn key(item: &syn::Item) -> Option<String> {
    if let syn::Item::Macro(item) = item {
        return item
            .mac
            .tokens
            .clone()
            .into_iter()
            .find_map(|tree| match tree {
                TokenTree::Ident(ident) => Some(ident.to_string()),
                TokenTree::Group(_) | TokenTree::Punct(_) | TokenTree::Literal(_) => None,
            })
            .filter(|_| item.ident.is_none());
    }
    let ident = if let syn::Item::Struct(item) = item {
        &item.ident
    } else if let syn::Item::Enum(item) = item {
        &item.ident
    } else if let syn::Item::Fn(item) = item {
        &item.sig.ident
    } else if let syn::Item::Const(item) = item {
        &item.ident
    } else if let syn::Item::Static(item) = item {
        &item.ident
    } else if let syn::Item::Type(item) = item {
        &item.ident
    } else if let syn::Item::Trait(item) = item {
        &item.ident
    } else if let syn::Item::Impl(item) = item
        && let syn::Type::Path(path) = &*item.self_ty
    {
        &path.path.segments.last()?.ident
    } else {
        return None;
    };
    Some(ident.to_string())
}

/// The names `item` refers to: identifiers not after `::`, and for an enum
/// only those of its variants' fields, so a variant named like an element
/// struct does not tie the two. A macro body behind a placeholder in `item`
/// counts as part of it.
fn refs(item: &syn::Item, bodies: &Bodies) -> BTreeSet<String> {
    let names: BTreeSet<String> = if let syn::Item::Enum(item) = item {
        item.variants.iter().flat_map(|variant| idents(variant.fields.to_token_stream())).collect()
    } else {
        idents(item.to_token_stream())
    };
    let in_bodies: BTreeSet<String> =
        names.iter().flat_map(|name| idents(bodies.tokens(name))).collect();
    names.union(&in_bodies).cloned().collect()
}

/// Every identifier in `tokens` not right after `::`.
fn idents(tokens: TokenStream) -> BTreeSet<String> {
    tokens
        .into_iter()
        .scan(0_u8, |colons, tree| Some(tree_idents(colons, tree)))
        .flatten()
        .collect()
}

/// The identifiers of `tree` not right after `::`; `colons` counts the `:`
/// right before it and is updated for the next tree.
fn tree_idents(colons: &mut u8, tree: TokenTree) -> BTreeSet<String> {
    let before = std::mem::take(colons);
    match tree {
        TokenTree::Ident(ident) if before < 2 => BTreeSet::from([ident.to_string()]),
        TokenTree::Group(group) => idents(group.stream()),
        TokenTree::Punct(punct) if punct.as_char() == ':' => {
            *colons = before + 1;
            BTreeSet::new()
        }
        TokenTree::Ident(_) | TokenTree::Punct(_) | TokenTree::Literal(_) => BTreeSet::new(),
    }
}

/// `items` printed under `header`, with the `bodies` of their placeholders.
fn text(
    header: &str,
    attrs: Vec<syn::Attribute>,
    items: Vec<syn::Item>,
    bodies: &Bodies,
) -> String {
    let file = syn::File { shebang: None, attrs, items };
    bodies.apply(format!("{header}\n\n{}", prettyplease::unparse(&file)))
}

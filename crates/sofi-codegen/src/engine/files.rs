//! One file per element plus `mod.rs` for what several elements share.
use std::collections::{BTreeMap, BTreeSet};

use proc_macro2::{Ident, TokenStream, TokenTree};
use quote::{ToTokens, format_ident};
use sofi_types::element::TagName;
use syn::parse_quote;

#[cfg(any(test, feature = "leptos", feature = "dioxus"))]
use crate::backend::{ComponentMemberRole, ComponentModulePlan};
use crate::engine::error::GenerationError;
use crate::engine::{
    FileContext, ModuleSource, Names, RustFile, VerifiedBodies, banner, field_base, field_ident,
};
use crate::ir::Element;

/// The files of a split module.
pub(in crate::engine) struct ModuleFiles {
    /// `mod.rs`: shared items and the element modules.
    pub(in crate::engine) shared: RustFile,
    /// File name and text of each element module.
    pub(in crate::engine) files: Vec<(String, RustFile)>,
    /// The Cargo feature dependencies when the modules are individually gated.
    pub(in crate::engine) features: Option<BTreeMap<String, Vec<String>>>,
}

/// Describes how `mod.rs` links and gates each element's file.
///
/// # Examples
///
/// ```
/// use sofi_codegen::engine::{Gating, Link, ModuleLayout, PreparedModule};
/// let mut kit = PreparedModule::new("kit.json", &[]);
/// kit.split = Some(ModuleLayout { link: Link::Mod, gating: Gating::PerFeature });
/// let files = kit.emit(&sofi_codegen::Html)?;
/// assert!(files.features.is_some());
/// # Ok::<(), sofi_types::codegen::Error>(())
/// ```
#[derive(Debug, Clone, Copy)]
pub struct ModuleLayout<'a> {
    /// How `mod.rs` loads each element file.
    pub link: Link<'a>,
    /// Whether each element module is behind its feature.
    pub gating: Gating,
}

/// Selects whether each element module requires its own Cargo feature.
///
/// # Examples
///
/// ```
/// use sofi_codegen::engine::{Gating, Link, ModuleLayout};
/// let layout = ModuleLayout { link: Link::Mod, gating: Gating::Ungated };
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gating {
    /// Every module is always compiled.
    Ungated,
    /// Each module is behind the feature named after its tag.
    PerFeature,
}

/// Selects how `mod.rs` loads an element file.
///
/// # Examples
///
/// ```
/// use sofi_codegen::engine::{Gating, Link, ModuleLayout};
/// let layout = ModuleLayout { link: Link::Include("kit"), gating: Gating::Ungated };
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Link<'a> {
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
    fn module(self, name: &str) -> TokenStream {
        let ident = field_ident(name);
        match self {
            Self::Mod => quote::quote!(pub mod #ident;),
            Self::Include(dir) => included(name, &ident, dir),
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

/// The module `name`, as the identifier `ident`, that includes its file from
/// `dir` under `OUT_DIR`.
fn included(name: &str, ident: &Ident, dir: &str) -> TokenStream {
    let file = format!("/{dir}/{name}.rs");
    quote::quote!(pub mod #ident { include!(concat!(env!("OUT_DIR"), #file)); })
}

/// The module name for the struct `name`: its field name, but never `mod`,
/// whose file would be the `mod.rs` of the directory.
fn module_base(name: &str) -> String {
    let base = field_base(name);
    if base == "mod" { "mod_".to_owned() } else { base }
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

struct FeatureGates<'a> {
    roots: &'a BTreeMap<String, usize>,
    elements: &'a [Element],
    #[cfg(any(test, feature = "leptos", feature = "dioxus"))]
    components: Option<&'a ComponentModulePlan>,
}

#[cfg(any(test, feature = "leptos", feature = "dioxus"))]
fn is_component_module(item: &syn::Item, components: Option<&ComponentModulePlan>) -> bool {
    components.is_some() && matches!(item, syn::Item::Mod(module) if module.ident == "components")
}

/// `item` behind its element's feature when `roots` (given only with
/// features) holds a struct it `names`, or when it is the `components` module.
fn gated(
    (key, names, item): NamedItem,
    gates: Option<&FeatureGates<'_>>,
    helper_users: &BTreeMap<String, Vec<usize>>,
) -> Result<syn::Item, GenerationError> {
    let Some(gates) = gates else { return Ok(item) };
    #[cfg(any(test, feature = "leptos", feature = "dioxus"))]
    if is_component_module(&item, gates.components) {
        return gate(item, gates);
    }
    if names.iter().any(|name| gates.roots.contains_key(name)) {
        return gate(item, gates);
    }
    if let Some(users) = key.as_ref().and_then(|key| helper_users.get(key)) {
        let tags = users
            .iter()
            .filter_map(|&index| gates.elements.get(index))
            .map(|element| element.tag.as_str());
        return Ok(parse_quote!(#[cfg(any(#(feature = #tags),*))] #item));
    }
    Ok(item)
}

/// An element file: its items, the names it exports and the names its items
/// refer to.
type FilePart = (Vec<syn::Item>, Vec<Ident>, BTreeSet<String>);

type NamedItem = (Option<String>, BTreeSet<String>, syn::Item);

fn part_of(mut mine: Vec<NamedItem>) -> FilePart {
    let exported = mine
        .iter()
        .filter(|(_, _, item)| !attached(item) && public(item))
        .filter_map(|(key, ..)| key.as_ref())
        .map(|key| format_ident!("{key}"))
        .collect();
    let needed = mine.iter_mut().flat_map(|(_, names, _)| std::mem::take(names)).collect();
    let mine = mine.into_iter().map(|(_, _, item)| item).collect();
    (mine, exported, needed)
}

fn partition_items<T>(
    items: Vec<T>,
    homes: Vec<Option<usize>>,
    elem_count: usize,
) -> (Vec<T>, Vec<Vec<T>>) {
    let mut buckets: BTreeMap<Option<usize>, BTreeMap<usize, T>> = items
        .into_iter()
        .zip(homes)
        .enumerate()
        .fold(BTreeMap::new(), |mut buckets, (seq, (item, home))| {
            buckets.entry(home).or_default().entry(seq).or_insert(item);
            buckets
        });
    let rest =
        buckets.remove(&None).map(|bucket| bucket.into_values().collect()).unwrap_or_default();
    let per_elem = (0..elem_count)
        .map(|index| {
            buckets
                .remove(&Some(index))
                .map(|bucket| bucket.into_values().collect())
                .unwrap_or_default()
        })
        .collect();
    (rest, per_elem)
}

/// Splits `module_source` of `elements`, whose structs are `structs`:
/// each element file holds its struct and the items only it references; `mod.rs`
/// reaches the files as `layout` says. Each file gets the macro bodies of its
/// own placeholders, so they keep their formatting.
pub(in crate::engine) fn split_with(
    module_source: ModuleSource,
    elements: &[Element],
    structs: &[String],
    ModuleLayout { link, gating }: ModuleLayout<'_>,
) -> Result<ModuleFiles, GenerationError> {
    let file = module_source.parse_file()?;
    let ModuleSource {
        source,
        header_note,
        bodies,
        ref_names,
        #[cfg(any(test, feature = "leptos", feature = "dioxus"))]
        components,
        ..
    } = module_source;
    let roots: BTreeMap<String, usize> = structs
        .iter()
        .zip(&ref_names)
        .enumerate()
        .flat_map(|(index, (name, handle))| {
            std::iter::once(name).chain(handle).map(move |name| (name.clone(), index))
        })
        .collect();
    let gate_by = match gating {
        Gating::PerFeature => Some(&roots),
        Gating::Ungated => None,
    };
    let parsed: Vec<NamedItem> =
        file.items.into_iter().map(|item| (key(&item), refs(&item, &bodies), item)).collect();
    let features = gate_by.map(|_| feature_table(&parsed, elements, structs));
    // An impl for a foreign type (`From<SlButtonStyle> for Option<String>`)
    // goes with the type of the file it names.
    let defined: BTreeSet<String> = parsed
        .iter()
        .filter(|(.., item)| !attached(item))
        .filter_map(|(key, ..)| key.clone())
        .collect();
    let items: Vec<NamedItem> = parsed
        .into_iter()
        .map(|(key, names, item)| (home_key(key, &names, &item, &defined), names, item))
        .collect();
    let homes = homes(&items, &roots);
    // Explicit imports both ways: glob imports between 100+ modules make
    // `cargo check` several times slower.
    let home_of: BTreeMap<String, Option<usize>> = items
        .iter()
        .zip(&homes)
        .filter_map(|((key, _, item), &home)| {
            key.as_ref().filter(|_| !attached(item)).map(|key| (key.clone(), home))
        })
        .collect();
    let (rest, per_elem) = partition_items(items, homes, structs.len());
    let parts: Vec<FilePart> = per_elem.into_iter().map(part_of).collect();
    let helper_users = gate_by
        .map(|_| {
            helper_users(
                &rest,
                &parts,
                #[cfg(any(test, feature = "leptos", feature = "dioxus"))]
                (&bodies, components.as_ref()),
            )
        })
        .unwrap_or_default();
    let gates = gate_by.map(|feature_roots| FeatureGates {
        roots: feature_roots,
        elements,
        #[cfg(any(test, feature = "leptos", feature = "dioxus"))]
        components: components.as_ref(),
    });
    let shared = rest
        .into_iter()
        .map(|item| gated(item, gates.as_ref(), &helper_users))
        .collect::<Result<Vec<syn::Item>, GenerationError>>()?;
    // Own scope, in the order of the structs: the file names stay unique too.
    let (_, modules) =
        Names::default().thread(structs, |names, name| names.fresh(&module_base(name)));
    let context = std::rc::Rc::new(FileContext { banner: banner(&source, header_note), bodies });
    let render = |attrs, members| RustFile {
        context: std::rc::Rc::clone(&context),
        tokens: syn::File { shebang: None, frontmatter: None, attrs, items: members }
            .into_token_stream(),
    };
    let (files, decls): (Vec<_>, Vec<_>) = modules
        .iter()
        .zip(elements)
        .zip(parts)
        .enumerate()
        .map(|(index, ((module, element), (part, exported, needed)))| {
            let tag = element.tag.as_str();
            let cfg = gate_by.map(|_| quote::quote!(#[cfg(feature = #tag)]));
            let declaration = link.module(module);
            let decl = parse_quote!(#cfg #[allow(dead_code)] #declaration);
            let module_ident = field_ident(module);
            let export =
                parse_quote!(#cfg #[allow(unused_imports)] pub use #module_ident::{#(#exported),*};);
            // `needed` is a set: already sorted.
            let imports = needed
                .iter()
                .filter(|need| home_of.get(*need).is_some_and(|home| *home != Some(index)))
                .map(|need| format_ident!("{need}"));
            let body: Vec<syn::Item> =
                std::iter::once(parse_quote!(use super::{#(#imports),*};)).chain(part).collect();
            ((format!("{module}.rs"), render(Vec::new(), body)), [decl, export])
        })
        .unzip();
    let decls = decls.into_iter().flatten();
    // A `macro_rules!` is in scope only for the modules declared after it.
    // With no feature enabled no element calls it.
    let (macros, shared): (Vec<syn::Item>, Vec<syn::Item>) =
        shared.into_iter().partition(defines_macro);
    let decls: Vec<syn::Item> = macros.into_iter().chain(decls).chain(shared).collect();
    Ok(ModuleFiles { shared: render(link.inner(file.attrs), decls), files, features })
}

/// The cargo features of `elements` behind `--features`: each tag with the
/// tags it depends on, in the manifest's `dependencies` or by naming another
/// element's struct.
fn feature_table(
    items: &[NamedItem],
    elements: &[Element],
    structs: &[String],
) -> BTreeMap<String, Vec<String>> {
    let tags: BTreeMap<&str, &str> = structs
        .iter()
        .zip(elements)
        .map(|(name, element)| (name.as_str(), element.tag.as_str()))
        .collect();
    let selected: BTreeSet<&str> = tags.values().copied().collect();
    let deps = dependencies(items, |name| tags.contains_key(name));
    elements
        .iter()
        .zip(structs)
        .map(|(element, own)| {
            let tag = element.tag.as_str();
            let manifest = element
                .dependency_tags
                .iter()
                .map(TagName::as_str)
                .filter(|&dep| dep != tag && selected.contains(dep));
            let referenced = deps
                .get(own.as_str())
                .into_iter()
                .flatten()
                .filter_map(|&name| tags.get(name).copied());
            let needs: BTreeSet<_> = manifest.chain(referenced).collect();
            (tag.to_owned(), needs.into_iter().map(str::to_owned).collect())
        })
        .collect()
}

/// Merge references from a definition and all its attached items in one pass.
fn dependencies(
    items: &[NamedItem],
    included: impl Fn(&str) -> bool,
) -> BTreeMap<&str, BTreeSet<&str>> {
    items
        .iter()
        .filter_map(|(key, names, _)| Some((key.as_deref()?, names)))
        .filter(|(key, _)| included(key))
        .fold(BTreeMap::<_, crate::engine::Seen<_>>::new(), |mut deps, (key, names)| {
            let refs = deps.entry(key).or_default();
            let local =
                names.iter().map(String::as_str).filter(|&name| name != key && included(name));
            add_references(refs, local);
            deps
        })
        .into_iter()
        .map(|(key, refs)| (key, refs.into_keys().collect()))
        .collect()
}

fn add_references<'a>(
    refs: &mut crate::engine::Seen<&'a str>,
    names: impl Iterator<Item = &'a str>,
) {
    names.for_each(|name| {
        crate::engine::record(refs, name);
    });
}

/// A second distinct element reaching a helper makes it shared. Several roots
/// (the element and its handle) can belong to the same element.
fn reached_by<'a>(
    deps: &BTreeMap<&'a str, BTreeSet<&'a str>>,
    roots: &BTreeMap<String, usize>,
) -> BTreeMap<&'a str, Option<usize>> {
    roots
        .iter()
        .filter_map(|(name, &index)| {
            let (&start, direct) = deps.get_key_value(name.as_str())?;
            let seen = closure(
                deps,
                |dep| !roots.contains_key(dep),
                BTreeSet::from([start]),
                direct.iter().copied(),
            );
            Some((index, seen))
        })
        .flat_map(|(index, seen)| seen.into_iter().map(move |name| (index, name)))
        .fold(BTreeMap::new(), |mut owners, (index, name)| {
            let owner = owners.entry(name).or_insert(Some(index));
            *owner = owner.filter(|&current| current == index);
            owners
        })
}

fn prefix_owner(key: &str, roots: &BTreeMap<String, usize>) -> Option<usize> {
    key.char_indices().rev().find_map(|(end, _)| roots.get(key.get(..end)?).copied())
}

/// Where each item goes: `Some(index)` for the file of element `index`,
/// `None` for `mod.rs`. A type goes with the one element that references it,
/// or when none does with the element its name starts with (`SlButtonPart`),
/// unless a shared item names it too.
fn homes(items: &[NamedItem], roots: &BTreeMap<String, usize>) -> Vec<Option<usize>> {
    let keys: BTreeSet<&str> = items.iter().filter_map(|(key, ..)| key.as_deref()).collect();
    let deps = dependencies(items, |name| keys.contains(name));
    let owner = keys.into_iter().fold(reached_by(&deps, roots), |mut owner, key| {
        owner.entry(key).or_insert_with(|| prefix_owner(key, roots));
        owner
    });
    let shared = items
        .iter()
        .filter(|(key, ..)| {
            key.as_deref().is_none_or(|key| owner.get(key).copied().flatten().is_none())
        })
        .flat_map(|(_, names, _)| names.iter().map(String::as_str));
    let dropped = closure(
        &deps,
        |name| !roots.contains_key(name) && owner.get(name).copied().flatten().is_some(),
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

#[cfg(any(test, feature = "leptos", feature = "dioxus"))]
fn role_used_by(
    role: ComponentMemberRole,
    index: usize,
    components: Option<&ComponentModulePlan>,
) -> bool {
    match role {
        #[cfg(any(feature = "leptos", feature = "dioxus"))]
        ComponentMemberRole::Prelude => true,
        ComponentMemberRole::Component(owner) => owner == index,
        ComponentMemberRole::Support(support) => components
            .and_then(|plan| plan.element_support.get(index))
            .is_some_and(|used| used.contains(&support)),
    }
}

/// A private shared function must exist whenever an enabled caller can reach it.
fn helper_users(
    shared: &[NamedItem],
    parts: &[FilePart],
    #[cfg(any(test, feature = "leptos", feature = "dioxus"))] (bodies, components): (
        &VerifiedBodies,
        Option<&ComponentModulePlan>,
    ),
) -> BTreeMap<String, Vec<usize>> {
    let helpers: BTreeMap<&str, BTreeSet<&str>> = shared
        .iter()
        .filter(|(_, _, item)| {
            matches!(item, syn::Item::Fn(syn::ItemFn { vis: syn::Visibility::Inherited, .. }))
        })
        .filter_map(|(key, names, _)| {
            Some((key.as_deref()?, names.iter().map(String::as_str).collect()))
        })
        .collect();
    let shared_callers = shared
        .iter()
        .filter(|(key, _, _)| !key.as_deref().is_some_and(|key| helpers.contains_key(key)));
    #[cfg(any(test, feature = "leptos", feature = "dioxus"))]
    let (modules, shared_callers): (Vec<_>, Vec<_>) =
        shared_callers.partition(|(_, _, item)| is_component_module(item, components));
    #[cfg(any(test, feature = "leptos", feature = "dioxus"))]
    let members: Vec<(ComponentMemberRole, BTreeSet<String>)> = modules
        .into_iter()
        .flat_map(|(_, _, item)| module_members(item))
        .zip(components.into_iter().flat_map(|plan| plan.member_roles.iter().copied()))
        .map(|(member, role)| (role, refs(member, bodies)))
        .collect();
    let always = closure(
        &helpers,
        |name| helpers.contains_key(name),
        BTreeSet::new(),
        shared_callers.into_iter().flat_map(|(_, names, _)| names.iter().map(String::as_str)),
    );
    let callers = parts.iter().map(|(_, _, names)| names.iter().map(String::as_str));
    #[cfg(any(test, feature = "leptos", feature = "dioxus"))]
    let callers = callers.enumerate().map(|(index, names)| {
        let member_refs = members
            .iter()
            .filter(move |(role, _)| role_used_by(*role, index, components))
            .flat_map(|(_, refs)| refs.iter().map(String::as_str));
        names.chain(member_refs)
    });
    let enabled: Vec<_> = callers
        .map(|names| closure(&helpers, |name| helpers.contains_key(name), BTreeSet::new(), names))
        .collect();
    helpers
        .keys()
        .filter(|name| !always.contains(**name))
        .map(|&name| {
            let users = enabled
                .iter()
                .enumerate()
                .filter(|(_, used)| used.contains(name))
                .map(|(index, _)| index)
                .collect();
            (name.to_owned(), users)
        })
        .collect()
}

/// `seen` and every name reached from `frontier` through `deps`, passing only
/// names `allowed` accepts.
fn closure<'a>(
    deps: &BTreeMap<&'a str, BTreeSet<&'a str>>,
    allowed: impl Fn(&str) -> bool,
    seen: BTreeSet<&'a str>,
    frontier: impl IntoIterator<Item = &'a str>,
) -> BTreeSet<&'a str> {
    let mut visited: crate::engine::Seen<_> =
        seen.into_iter().enumerate().map(|(index, key)| (key, index)).collect();
    let first: BTreeSet<&'a str> = frontier
        .into_iter()
        .filter(|name| allowed(name) && crate::engine::record(&mut visited, *name))
        .collect();
    drop(
        core::iter::successors(Some(first).filter(|f| !f.is_empty()), |current| {
            let next: BTreeSet<&'a str> = current
                .iter()
                .flat_map(|name| deps.get(name).into_iter().flatten().copied())
                .filter(|name| allowed(name) && crate::engine::record(&mut visited, *name))
                .collect();
            (!next.is_empty()).then_some(next)
        })
        .last(),
    );
    visited.into_keys().collect()
}

/// Puts each entry of a shared array that names an element struct behind
/// that element's feature, and each function of a shared module (the
/// components) behind the feature of the element it is named after; any other
/// shared item naming one is an error.
fn gate(item: syn::Item, gates: &FeatureGates<'_>) -> Result<syn::Item, GenerationError> {
    let shown = key(&item).unwrap_or_else(|| "an item".to_owned());
    if let syn::Item::Mod(module) = item {
        #[cfg(any(test, feature = "leptos", feature = "dioxus"))]
        return gate_module(module, gates);
        #[cfg(not(any(test, feature = "leptos", feature = "dioxus")))]
        return Err(GenerationError::SharedNamesElement(module.ident.to_string()));
    }
    if let syn::Item::Const(mut constant) = item
        && let syn::Expr::Reference(reference) = &mut *constant.expr
        && let syn::Expr::Array(array) = &mut *reference.expr
    {
        array.elems = std::mem::take(&mut array.elems)
            .into_iter()
            .map(|entry| gate_entry(entry, gates.roots, gates.elements))
            .collect();
        return Ok(syn::Item::Const(constant));
    }
    Err(GenerationError::SharedNamesElement(shown))
}

/// `module` with each member put behind a feature by [`gate_member`].
#[cfg(any(test, feature = "leptos", feature = "dioxus"))]
fn gate_module(
    module: syn::ItemMod,
    gates: &FeatureGates<'_>,
) -> Result<syn::Item, GenerationError> {
    let Some(components) = gates.components else {
        return Err(GenerationError::SharedNamesElement(module.ident.to_string()));
    };
    let Some((brace, members)) = module.content else {
        return Err(GenerationError::SharedNamesElement(module.ident.to_string()));
    };
    if members.len() != components.member_roles.len() {
        return Err(GenerationError::SharedNamesElement(module.ident.to_string()));
    }
    let members = members
        .iter()
        .zip(&components.member_roles)
        .map(|(member, &role)| gate_member(member, role, gates.elements, components))
        .collect();
    Ok(syn::Item::Mod(syn::ItemMod { content: Some((brace, members)), ..module }))
}

/// A member of `components` gated directly from its provenance role.
#[cfg(any(test, feature = "leptos", feature = "dioxus"))]
fn gate_member(
    member: &syn::Item,
    role: ComponentMemberRole,
    elements: &[Element],
    components: &ComponentModulePlan,
) -> syn::Item {
    match role {
        ComponentMemberRole::Component(owner) => {
            let tag = elements.get(owner).map(|element| element.tag.as_str()).unwrap_or_default();
            parse_quote!(#[cfg(feature = #tag)] #member)
        }
        #[cfg(any(feature = "leptos", feature = "dioxus"))]
        ComponentMemberRole::Prelude => {
            let tags = elements.iter().map(|element| element.tag.as_str());
            parse_quote!(#[cfg(any(#(feature = #tags),*))] #member)
        }
        ComponentMemberRole::Support(_) => {
            let tags = elements
                .iter()
                .enumerate()
                .filter(|(index, _)| role_used_by(role, *index, Some(components)))
                .map(|(_, element)| element.tag.as_str());
            parse_quote!(#[cfg(any(#(feature = #tags),*))] #member)
        }
    }
}

#[cfg(any(test, feature = "leptos", feature = "dioxus"))]
fn module_members(item: &syn::Item) -> &[syn::Item] {
    let syn::Item::Mod(module) = item else { return &[] };
    module.content.as_ref().map(|(_, members)| members.as_slice()).unwrap_or_default()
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
        (syn::Expr::Tuple(tuple), Some(element)) => {
            let tag = element.tag.as_str();
            syn::Expr::Tuple(syn::ExprTuple {
                attrs: tuple
                    .attrs
                    .into_iter()
                    .chain([parse_quote!(#[cfg(feature = #tag)])])
                    .collect(),
                ..tuple
            })
        }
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

/// The name and visibility of an item that has both.
fn named(item: &syn::Item) -> Option<(&Ident, &syn::Visibility)> {
    if let syn::Item::Struct(syn::ItemStruct { ident, vis, .. })
    | syn::Item::Enum(syn::ItemEnum { ident, vis, .. })
    | syn::Item::Fn(syn::ItemFn { sig: syn::Signature { ident, .. }, vis, .. })
    | syn::Item::Const(syn::ItemConst { ident, vis, .. })
    | syn::Item::Static(syn::ItemStatic { ident, vis, .. })
    | syn::Item::Type(syn::ItemType { ident, vis, .. })
    | syn::Item::Trait(syn::ItemTrait { ident, vis, .. }) = item
    {
        Some((ident, vis))
    } else {
        None
    }
}

/// Whether `item` is `pub`.
fn public(item: &syn::Item) -> bool {
    named(item).is_some_and(|(_, vis)| matches!(vis, syn::Visibility::Public(_)))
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
    if let syn::Item::Impl(item) = item
        && let syn::Type::Path(path) = &*item.self_ty
    {
        return Some(path.path.segments.last()?.ident.to_string());
    }
    named(item).map(|(ident, _)| ident.to_string())
}

/// The local names `item` refers to, and for an enum
/// only those of its variants' fields, so a variant named like an element
/// struct does not tie the two. A macro body behind a placeholder in `item`
/// counts as part of it.
fn refs(item: &syn::Item, bodies: &VerifiedBodies) -> BTreeSet<String> {
    let mut names = crate::engine::Seen::default();
    if let syn::Item::Enum(item) = item {
        item.variants
            .iter()
            .for_each(|variant| collect_idents(variant.fields.to_token_stream(), &mut names));
    } else {
        collect_idents(item.to_token_stream(), &mut names);
    }
    let in_bodies = names.keys().fold(crate::engine::Seen::default(), |mut refs, name| {
        collect_idents(bodies.tokens(name), &mut refs);
        refs
    });
    names.into_keys().chain(in_bodies.into_keys()).collect()
}

/// Identifiers that are unqualified or follow `self::`.
pub(crate) fn idents(tokens: TokenStream) -> BTreeSet<String> {
    let mut names = crate::engine::Seen::default();
    collect_idents(tokens, &mut names);
    names.into_keys().collect()
}

fn collect_idents(tokens: TokenStream, names: &mut crate::engine::Seen<String>) {
    tokens.into_iter().fold((0, false), |prefix, tree| tree_idents(prefix, tree, names));
}

/// Tracks path separators so only local names contribute dependencies.
fn tree_idents(
    (colons, after_self): (usize, bool),
    tree: TokenTree,
    names: &mut crate::engine::Seen<String>,
) -> (usize, bool) {
    match tree {
        TokenTree::Ident(ident) if colons < 2 || after_self => {
            crate::engine::record(names, ident.to_string());
            (0, ident == "self")
        }
        TokenTree::Group(group) => {
            collect_idents(group.stream(), names);
            (0, false)
        }
        TokenTree::Punct(punct) if punct.as_char() == ':' => (colons + 1, after_self),
        TokenTree::Ident(_) | TokenTree::Punct(_) | TokenTree::Literal(_) => (0, false),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use quote::ToTokens as _;
    use syn::parse_quote;

    use crate::engine::files::{Gating, Link, ModuleLayout, closure, partition_items, split_with};
    use crate::{
        backend::{ComponentMemberRole, ComponentModulePlan, ComponentSupport},
        engine::{Bodies, ModuleSource},
        ir::{Element, Module, ModuleSpecifier, Style},
    };

    fn synthetic_element(tag: &str) -> Element {
        let tag: sofi_types::element::TagName = tag.parse().unwrap();
        Element {
            tag: tag.clone(),
            manifest_tag: tag,
            summary: None,
            description: None,
            deprecated: None,
            methods: Vec::new(),
            attributes: Vec::new(),
            properties: Vec::new(),
            reflected_properties: Vec::new(),
            events: Vec::new(),
            slots: Vec::new(),
            style: Style::default(),
            module: Module::Specifier(ModuleSpecifier::new("pkg", "el.js")),
            dependency_tags: Vec::new(),
        }
    }

    #[rstest::rstest]
    #[case::cycle_and_blocked(
        vec![("a", vec!["b"]), ("b", vec!["a", "c"]), ("c", vec!["d"])],
        "d",
        vec!["a", "b", "c"],
    )]
    #[case::stops_at_blocked_neighbor(
        vec![("a", vec!["x"]), ("x", vec!["b"])],
        "x",
        vec!["a"],
    )]
    fn closure_handles_cycles_and_blocked_nodes(
        #[case] edges: Vec<(&'static str, Vec<&'static str>)>,
        #[case] blocked: &'static str,
        #[case] expected: Vec<&'static str>,
    ) {
        let deps: BTreeMap<&str, BTreeSet<&str>> =
            edges.into_iter().map(|(from, tos)| (from, tos.into_iter().collect())).collect();
        let reached = closure(&deps, |name| name != blocked, BTreeSet::new(), ["a"]);
        assert_eq!(reached, expected.into_iter().collect());
    }

    #[test]
    fn closure_handles_deep_chain_without_stack_overflow() {
        let nodes: Vec<String> = (0..5_000).map(|index| format!("n{index}")).collect();
        let deps: BTreeMap<&str, BTreeSet<&str>> = nodes
            .windows(2)
            .map(|pair| (pair[0].as_str(), BTreeSet::from([pair[1].as_str()])))
            .collect();
        let reached = closure(&deps, |_| true, BTreeSet::new(), ["n0"]);
        assert_eq!(reached.len(), 5_000);
        assert!(reached.contains("n4999"));
    }

    #[rstest::rstest]
    #[case::interleaved(
        vec![("shared_0", None), ("b_0", Some(2)), ("a_0", Some(0)), ("shared_1", None), ("a_1", Some(0))],
        3,
        (vec!["shared_0", "shared_1"], vec![vec!["a_0", "a_1"], vec![], vec!["b_0"]]),
    )]
    #[case::all_shared(
        vec![("s0", None), ("s1", None)],
        2,
        (vec!["s0", "s1"], vec![vec![], vec![]]),
    )]
    fn single_pass_partition_preserves_item_order(
        #[case] assigned: Vec<(&'static str, Option<usize>)>,
        #[case] elem_count: usize,
        #[case] expected: (Vec<&'static str>, Vec<Vec<&'static str>>),
    ) {
        let (items, homes): (Vec<_>, Vec<_>) = assigned.into_iter().unzip();
        let (shared, per_elem) = partition_items(items, homes, elem_count);
        assert_eq!((shared, per_elem), expected);
    }

    #[test]
    fn features_merge_local_impl_references_with_selected_manifest_dependencies() {
        let file: syn::File = parse_quote! {
            pub struct XOne;
            impl XOne {
                fn convert(_: external::XFour, _: self::XThree) {}
            }
            pub struct XTwo;
            pub struct XThree;
            pub struct XFour;
        };
        let tokens = file.to_token_stream();
        let source = ModuleSource {
            bodies: Bodies::default().verify(&tokens).unwrap(),
            tokens,
            source: "custom-elements.json".into(),
            header_note: "",
            ref_names: vec![None; 4],
            components: None,
        };
        let mut elements = ["x-one", "x-two", "x-three", "x-four"].map(synthetic_element);
        elements[0].dependency_tags =
            ["x-two", "x-one", "x-missing", "x-two"].map(|tag| tag.parse().unwrap()).into();
        let structs = ["XOne", "XTwo", "XThree", "XFour"].map(str::to_owned);
        let layout = ModuleLayout { link: Link::Mod, gating: Gating::PerFeature };
        let output = split_with(source, &elements, &structs, layout).unwrap();
        assert_eq!(output.features.unwrap()["x-one"], ["x-three", "x-two"]);
    }

    #[rstest::rstest]
    #[case::only_first_uses_ref(
        true,
        Some("#[cfg(any(feature = \"x-one\"))]\n    fn mounted_ref(")
    )]
    #[case::neither_uses_ref(false, None)]
    fn mounted_ref_gating_follows_provenance(
        #[case] first_has_ref: bool,
        #[case] expected_gate: Option<&'static str>,
    ) {
        let (file, element_support, member_roles): (syn::File, _, _) = if first_has_ref {
            (
                parse_quote! {
                    pub struct XOne;
                    pub struct XTwo;
                    pub mod components {
                        use super::*;
                        fn mounted_ref() {}
                        pub fn x_one() {}
                        pub fn x_two() {}
                    }
                },
                vec![
                    BTreeSet::from([ComponentSupport::ParentImport, ComponentSupport::MountedRef]),
                    BTreeSet::from([ComponentSupport::ParentImport]),
                ],
                vec![
                    ComponentMemberRole::Support(ComponentSupport::ParentImport),
                    ComponentMemberRole::Support(ComponentSupport::MountedRef),
                    ComponentMemberRole::Component(0),
                    ComponentMemberRole::Component(1),
                ],
            )
        } else {
            (
                parse_quote! {
                    pub struct XOne;
                    pub struct XTwo;
                    pub mod components {
                        use super::*;
                        pub fn x_one() {}
                        pub fn x_two() {}
                    }
                },
                vec![
                    BTreeSet::from([ComponentSupport::ParentImport]),
                    BTreeSet::from([ComponentSupport::ParentImport]),
                ],
                vec![
                    ComponentMemberRole::Support(ComponentSupport::ParentImport),
                    ComponentMemberRole::Component(0),
                    ComponentMemberRole::Component(1),
                ],
            )
        };
        let tokens = file.to_token_stream();
        let module_source = ModuleSource {
            bodies: Bodies::default().verify(&tokens).unwrap(),
            tokens,
            source: "custom-elements.json".into(),
            header_note: "",
            ref_names: vec![None, None],
            components: Some(ComponentModulePlan { element_support, member_roles }),
        };
        let elements = [synthetic_element("x-one"), synthetic_element("x-two")];
        let structs = ["XOne".to_owned(), "XTwo".to_owned()];
        let layout = ModuleLayout { link: Link::Mod, gating: Gating::PerFeature };
        let output = split_with(module_source, &elements, &structs, layout).unwrap();
        match expected_gate {
            Some(gate) => assert!(output.shared.included().contains(gate)),
            None => assert!(!output.shared.included().contains("mounted_ref")),
        }
    }
}

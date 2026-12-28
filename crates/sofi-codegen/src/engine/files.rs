//! One file per element plus `mod.rs` for what several elements share.
use std::collections::{BTreeMap, BTreeSet};

use proc_macro2::{Ident, TokenStream, TokenTree};
use quote::{ToTokens, format_ident, quote};
use sofi_types::element::TagName;
use syn::parse_quote;

#[cfg(any(test, feature = "leptos", feature = "dioxus"))]
use crate::backend::{ComponentPlan, ComponentRole};
use crate::{
    engine::{
        FileContext, ModuleSource, Role, RustFile, Section, Seen, banner,
        error::GenerationError,
        ident::{self, Names},
        pretty::VerifiedBodies,
        record,
    },
    ir::Element,
};

/// Test-only backend that emits syntactically invalid items.
#[cfg(test)]
#[doc(hidden)]
#[derive(Debug, Clone, Copy)]
pub struct InvalidRender;

#[cfg(test)]
impl crate::backend::Generator for InvalidRender {
    const NAME: &'static str = "invalid";

    fn element_items(&self, name: &Ident) -> TokenStream {
        quote!(impl #name { fn bad() { let x = ; } })
    }
}

pub(in crate::engine) struct ModuleFiles {
    pub(in crate::engine) shared: RustFile,
    pub(in crate::engine) files: Vec<(String, RustFile)>,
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
    /// `pub mod sl_button;` resolved from a module directory on disk.
    Mod,
    /// `pub mod sl_button { include!(..) }` loading files from the given `OUT_DIR` subdirectory.
    Include(&'a str),
}

impl Link<'_> {
    fn module(self, name: &str) -> TokenStream {
        let ident = ident::field(name);
        match self {
            Self::Mod => quote!(pub mod #ident;),
            Self::Include(dir) => included(name, &ident, dir),
        }
    }
}

fn included(name: &str, ident: &Ident, dir: &str) -> TokenStream {
    let file = format!("/{dir}/{name}.rs");
    quote!(pub mod #ident { include!(concat!(env!("OUT_DIR"), #file)); })
}

fn module_base(name: &str) -> String {
    let base = ident::snake(name);
    if base == "mod" { "mod_".to_owned() } else { base }
}

fn home_key(
    key: Option<String>,
    names: &BTreeSet<String>,
    item: &Fragment,
    defined: &BTreeSet<String>,
) -> Option<String> {
    if item.kind == Kind::Attached && key.as_ref().is_none_or(|key| !defined.contains(key)) {
        names.iter().filter(|name| defined.contains(*name)).min().cloned()
    } else {
        key
    }
}

struct FeatureGates<'a> {
    roots: &'a BTreeMap<String, usize>,
    elements: &'a [Element],
    #[cfg(any(test, feature = "leptos", feature = "dioxus"))]
    components: Option<&'a ComponentPlan>,
}

fn gated(
    (key, names, item): NamedItem,
    gates: Option<&FeatureGates<'_>>,
    helper_users: &BTreeMap<String, Vec<usize>>,
) -> Result<TokenStream, GenerationError> {
    let Some(gates) = gates else { return Ok(item.tokens) };
    #[cfg(any(test, feature = "leptos", feature = "dioxus"))]
    if gates.components.is_some()
        && item.kind == Kind::Module
        && key.as_deref() == Some("components")
    {
        return gate(syn::parse2(item.tokens).map_err(GenerationError::Emit)?, gates)
            .map(ToTokens::into_token_stream);
    }
    if names.iter().any(|name| gates.roots.contains_key(name)) {
        return gate(syn::parse2(item.tokens).map_err(GenerationError::Emit)?, gates)
            .map(ToTokens::into_token_stream);
    }
    let tokens = item.tokens;
    if let Some(users) = key.as_ref().and_then(|key| helper_users.get(key)) {
        let tags = users
            .iter()
            .filter_map(|&index| gates.elements.get(index))
            .map(|element| element.tag.as_str());
        return Ok(quote!(#[cfg(any(#(feature = #tags),*))] #tokens));
    }
    Ok(tokens)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Export,
    Attached,
    Helper,
    Macro,
    Module,
    Other,
}

struct Fragment {
    kind: Kind,
    tokens: TokenStream,
}

type NamedItem = (Option<String>, BTreeSet<String>, Fragment);

#[derive(Clone, Copy, PartialEq, Eq)]
enum HeaderPosition {
    BeforeItems,
    AfterItems,
}

// Keep only one section's syntax tree alive, but validate every section before splitting.
fn fragments(
    (owner, tokens): Section,
    header: &mut HeaderPosition,
    declared: &mut Seen<String>,
    bodies: &VerifiedBodies,
) -> syn::Result<(TokenStream, Vec<NamedItem>)> {
    let syn::File { attrs, items, .. } = syn::parse2::<syn::File>(tokens)?;
    if *header == HeaderPosition::AfterItems
        && let Some(attr) = attrs.first()
    {
        return Err(syn::Error::new_spanned(attr, "inner attribute after a module item"));
    }
    if !items.is_empty() {
        *header = HeaderPosition::AfterItems;
    }
    let parts = match owner {
        Some((name, role)) => vec![owned((&name, role), &items, declared, bodies)?],
        None => items.iter().map(|item| support(item, bodies)).collect(),
    };
    Ok((quote!(#(#attrs)*), parts))
}

// A grouped fragment has exactly one public builder or only implementations of it.
fn owned(
    (name, role): (&Ident, Role),
    items: &[syn::Item],
    declared: &mut Seen<String>,
    bodies: &VerifiedBodies,
) -> syn::Result<NamedItem> {
    let id = name.to_string();
    let (kind, attached) = match (role, items) {
        (Role::Builder, [syn::Item::Struct(def), rest @ ..])
            if def.ident == *name
                && matches!(def.vis, syn::Visibility::Public(_))
                && record(declared, id.clone()) =>
        {
            (Kind::Export, rest)
        }
        (Role::Builder, _) => {
            return Err(syn::Error::new(
                name.span(),
                format!("expected a single public builder {name}"),
            ));
        }
        (Role::Attached, _) if declared.contains(&id) => (Kind::Attached, items),
        (Role::Attached, _) => {
            return Err(syn::Error::new(name.span(), format!("undeclared builder {name}")));
        }
    };
    if let Some(item) = attached.iter().find(|item| !belongs_to(item, name, role)) {
        return Err(syn::Error::new_spanned(item, format!("expected implementation of {name}")));
    }
    let tokens = quote!(#(#items)*);
    let names = with_body_refs(identifiers(tokens.clone()), bodies);
    Ok((Some(id), names, Fragment { kind, tokens }))
}

fn belongs_to(item: &syn::Item, name: &Ident, role: Role) -> bool {
    if let syn::Item::Impl(block) = item
        && let syn::Type::Path(target) = block.self_ty.as_ref()
    {
        return target.qself.is_none() && target.path.is_ident(name);
    }
    // The global setter macro names its builder after optional deprecation attributes.
    let syn::Item::Macro(call) = item else { return false };
    if !matches!(role, Role::Builder)
        || call.ident.is_some()
        || !call.mac.path.is_ident("__sofi_globals")
    {
        return false;
    }
    let mut args =
        call.mac.tokens.clone().into_iter().skip_while(|tree| !matches!(tree, TokenTree::Ident(_)));
    matches!((args.next(), args.next()),
        (Some(TokenTree::Ident(id)), Some(TokenTree::Punct(semi))) if id == *name && semi.as_char() == ';')
}

fn support(item: &syn::Item, bodies: &VerifiedBodies) -> NamedItem {
    let kind = if attached(item) {
        Kind::Attached
    } else if defines_macro(item) {
        Kind::Macro
    } else if matches!(item, syn::Item::Mod(_)) {
        Kind::Module
    } else if public(item) {
        Kind::Export
    } else if matches!(item, syn::Item::Fn(f) if matches!(f.vis, syn::Visibility::Inherited)) {
        Kind::Helper
    } else {
        Kind::Other
    };
    let key = key(item);
    let tokens = item.to_token_stream();
    let names = refs(item, &tokens, bodies);
    (key, names, Fragment { kind, tokens })
}

/// The element's tokens, public names and references in emission order.
type FilePart = (TokenStream, Vec<Ident>, BTreeSet<String>);

fn part_of(mut mine: Vec<NamedItem>) -> FilePart {
    let exported = mine
        .iter()
        .filter(|(_, _, item)| item.kind == Kind::Export)
        .filter_map(|(key, ..)| key.as_ref())
        .map(|key| format_ident!("{key}"))
        .collect();
    let needed = mine.iter_mut().flat_map(|(_, names, _)| std::mem::take(names)).collect();
    let mine = mine.into_iter().map(|(_, _, item)| item.tokens).collect();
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

struct Emission {
    inner: TokenStream,
    context: std::rc::Rc<FileContext>,
    modules: Vec<(String, Option<TokenStream>, TokenStream)>,
    items: Vec<NamedItem>,
    ref_names: Vec<Option<String>>,
    #[cfg(any(test, feature = "leptos", feature = "dioxus"))]
    components: Option<ComponentPlan>,
}

// Resolve the link and cfg once per element, independently of helper ownership.
pub(in crate::engine) fn emit(
    module_source: ModuleSource,
    elements: &[Element],
    structs: &[String],
    ModuleLayout { link, gating }: ModuleLayout<'_>,
) -> Result<ModuleFiles, GenerationError> {
    let ModuleSource {
        source,
        header_note,
        sections,
        bodies,
        ref_names,
        #[cfg(any(test, feature = "leptos", feature = "dioxus"))]
        components,
    } = module_source;
    let mut header = HeaderPosition::BeforeItems;
    let mut declared = Seen::new();
    let (attrs, groups): (TokenStream, Vec<_>) = sections
        .into_iter()
        .map(|section| fragments(section, &mut header, &mut declared, &bodies))
        .collect::<syn::Result<_>>()
        .map_err(GenerationError::Emit)?;
    if declared.len() != structs.len() || !structs.iter().all(|name| declared.contains(name)) {
        return Err(GenerationError::Emit(syn::Error::new(
            proc_macro2::Span::call_site(),
            "expected one builder per element",
        )));
    }
    let inner = match link {
        Link::Mod => attrs,
        Link::Include(_) => TokenStream::new(),
    };
    let items = groups.into_iter().flatten().collect();
    let (_, modules) =
        Names::default().allocate(structs.iter().zip(elements), |names, (name, element)| {
            let module = names.fresh(&module_base(name));
            let declaration = link.module(&module);
            let tag = element.tag.as_str();
            let cfg = (gating == Gating::PerFeature).then(|| quote!(#[cfg(feature = #tag)]));
            (module, cfg, declaration)
        });
    let context = std::rc::Rc::new(FileContext { banner: banner(&source, header_note), bodies });
    split(
        Emission {
            inner,
            context,
            modules,
            items,
            ref_names,
            #[cfg(any(test, feature = "leptos", feature = "dioxus"))]
            components,
        },
        elements,
        structs,
        gating,
    )
}

// Partition the emitted fragments without assembling or parsing a common module.
fn split(
    Emission {
        inner,
        context,
        modules,
        items: parsed,
        ref_names,
        #[cfg(any(test, feature = "leptos", feature = "dioxus"))]
        components,
    }: Emission,
    elements: &[Element],
    structs: &[String],
    gating: Gating,
) -> Result<ModuleFiles, GenerationError> {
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
    let features = gate_by.map(|_| feature_table(&parsed, elements, structs));
    // An impl for a foreign type (`From<SlButtonStyle> for Option<String>`)
    // goes with the type of the file it names.
    let defined: BTreeSet<String> = parsed
        .iter()
        .filter(|(.., item)| item.kind != Kind::Attached)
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
            key.as_ref().filter(|_| item.kind != Kind::Attached).map(|key| (key.clone(), home))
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
                (&context.bodies, components.as_ref()),
            )
        })
        .unwrap_or_default();
    let gates = gate_by.map(|feature_roots| FeatureGates {
        roots: feature_roots,
        elements,
        #[cfg(any(test, feature = "leptos", feature = "dioxus"))]
        components: components.as_ref(),
    });
    // Check in emission order, even though macro declarations must print first.
    let checked = rest
        .into_iter()
        .map(|item| {
            let kind = item.2.kind;
            gated(item, gates.as_ref(), &helper_users).map(|tokens| Fragment { kind, tokens })
        })
        .collect::<Result<Vec<_>, _>>()?;
    let (macros, shared): (Vec<_>, Vec<_>) =
        checked.into_iter().partition(|item| item.kind == Kind::Macro);
    let macros = macros.into_iter().map(|item| item.tokens);
    let shared = shared.into_iter().map(|item| item.tokens);
    let render = |tokens| RustFile { context: std::rc::Rc::clone(&context), tokens };
    let (files, decls): (Vec<_>, Vec<_>) = modules
        .iter()
        .zip(parts)
        .enumerate()
        .map(|(index, ((module, cfg, declaration), (part, exported, needed)))| {
            let decl = quote!(#cfg #[allow(dead_code)] #declaration);
            let module_ident = ident::field(module);
            let export =
                quote!(#cfg #[allow(unused_imports)] pub use #module_ident::{#(#exported),*};);
            // `needed` is a set: already sorted.
            let imports = needed
                .iter()
                .filter(|need| home_of.get(*need).is_some_and(|home| *home != Some(index)))
                .map(|need| format_ident!("{need}"));
            let body = quote!(use super::{#(#imports),*}; #part);
            ((format!("{module}.rs"), render(body)), [decl, export])
        })
        .unzip();
    // Macros must precede all module declarations that use them.
    let decls = decls.into_iter().flatten();
    let shared = render(quote!(#inner #(#macros)* #(#decls)* #(#shared)*));
    Ok(ModuleFiles { shared, files, features })
}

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
        .fold(BTreeMap::<_, Seen<_>>::new(), |mut deps, (key, names)| {
            let refs = deps.entry(key).or_default();
            let local =
                names.iter().map(String::as_str).filter(|&name| name != key && included(name));
            add_references(refs, local);
            deps
        })
}

fn add_references<'a>(refs: &mut Seen<&'a str>, names: impl Iterator<Item = &'a str>) {
    names.for_each(|name| {
        record(refs, name);
    });
}

// A second distinct element reaching a helper makes it shared.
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

// Assign each item to `Some(element_index)` or `None` (`mod.rs`).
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
fn role_used_by(role: ComponentRole, index: usize, components: Option<&ComponentPlan>) -> bool {
    match role {
        #[cfg(any(feature = "leptos", feature = "dioxus"))]
        ComponentRole::Prelude => true,
        ComponentRole::Component(owner) => owner == index,
        ComponentRole::Support(support) => components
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
        Option<&ComponentPlan>,
    ),
) -> BTreeMap<String, Vec<usize>> {
    let helpers: BTreeMap<&str, BTreeSet<&str>> = shared
        .iter()
        .filter(|(_, _, item)| item.kind == Kind::Helper)
        .filter_map(|(key, names, _)| {
            Some((key.as_deref()?, names.iter().map(String::as_str).collect()))
        })
        .collect();
    let shared_callers = shared
        .iter()
        .filter(|(key, _, _)| !key.as_deref().is_some_and(|key| helpers.contains_key(key)));
    #[cfg(any(test, feature = "leptos", feature = "dioxus"))]
    let (modules, shared_callers): (Vec<_>, Vec<_>) = shared_callers.partition(|(key, _, item)| {
        components.is_some() && item.kind == Kind::Module && key.as_deref() == Some("components")
    });
    #[cfg(any(test, feature = "leptos", feature = "dioxus"))]
    let members: Vec<(ComponentRole, BTreeSet<String>)> = modules
        .into_iter()
        .filter_map(|(_, _, fragment)| syn::parse2::<syn::Item>(fragment.tokens.clone()).ok())
        .flat_map(module_into_members)
        .zip(components.into_iter().flat_map(|plan| plan.member_roles.iter().copied()))
        .map(|(member, role)| {
            let tokens = member.to_token_stream();
            (role, refs(&member, &tokens, bodies))
        })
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

fn closure<'a>(
    deps: &BTreeMap<&'a str, BTreeSet<&'a str>>,
    allowed: impl Fn(&str) -> bool,
    seen: BTreeSet<&'a str>,
    frontier: impl IntoIterator<Item = &'a str>,
) -> BTreeSet<&'a str> {
    let mut visited = seen;
    let mut discover = |name: &&'a str| allowed(name) && record(&mut visited, *name);
    let mut pending: Vec<_> = frontier.into_iter().filter(&mut discover).collect();
    while !pending.is_empty() {
        pending = pending
            .into_iter()
            .flat_map(|name| deps.get(name).into_iter().flatten().copied())
            .filter(&mut discover)
            .collect();
    }
    visited
}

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
    role: ComponentRole,
    elements: &[Element],
    components: &ComponentPlan,
) -> syn::Item {
    match role {
        ComponentRole::Component(owner) => {
            let tag = elements.get(owner).map(|element| element.tag.as_str()).unwrap_or_default();
            parse_quote!(#[cfg(feature = #tag)] #member)
        }
        #[cfg(any(feature = "leptos", feature = "dioxus"))]
        ComponentRole::Prelude => {
            let tags = elements.iter().map(|element| element.tag.as_str());
            parse_quote!(#[cfg(any(#(feature = #tags),*))] #member)
        }
        ComponentRole::Support(_) => {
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
fn module_into_members(item: syn::Item) -> Vec<syn::Item> {
    let syn::Item::Mod(module) = item else { return Vec::new() };
    module.content.map(|(_, members)| members).unwrap_or_default()
}

fn gate_entry(
    entry: syn::Expr,
    roots: &BTreeMap<String, usize>,
    elements: &[Element],
) -> syn::Expr {
    let names = identifiers(entry.to_token_stream());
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

fn attached(item: &syn::Item) -> bool {
    matches!(item, syn::Item::Impl(_))
        || matches!(item, syn::Item::Macro(item) if item.ident.is_none())
}

fn defines_macro(item: &syn::Item) -> bool {
    matches!(item, syn::Item::Macro(item) if item.ident.is_some())
}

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

fn public(item: &syn::Item) -> bool {
    named(item).is_some_and(|(_, vis)| matches!(vis, syn::Visibility::Public(_)))
}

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
    if let syn::Item::Mod(item) = item {
        return Some(item.ident.to_string());
    }
    named(item).map(|(ident, _)| ident.to_string())
}

fn with_body_refs(names: BTreeSet<String>, bodies: &VerifiedBodies) -> BTreeSet<String> {
    let in_bodies: BTreeSet<String> =
        names.iter().flat_map(|name| identifiers(bodies.tokens(name))).collect();
    names.into_iter().chain(in_bodies).collect()
}

// For enums, inspect only variant fields so variant names matching element structs do not couple them.
fn refs(item: &syn::Item, tokens: &TokenStream, bodies: &VerifiedBodies) -> BTreeSet<String> {
    let mut names = Seen::default();
    if let syn::Item::Enum(item) = item {
        item.variants
            .iter()
            .for_each(|variant| collect_idents(variant.fields.to_token_stream(), &mut names));
    } else {
        collect_idents(tokens.clone(), &mut names);
    }
    with_body_refs(names, bodies)
}

/// Identifiers that are unqualified or follow `self::`.
pub(crate) fn identifiers(tokens: TokenStream) -> BTreeSet<String> {
    let mut names = Seen::default();
    collect_idents(tokens, &mut names);
    names
}

#[derive(Clone, Copy)]
enum PathCursor {
    Leading(usize),
    AfterSelf,
}

impl Default for PathCursor {
    fn default() -> Self {
        Self::Leading(0)
    }
}

impl PathCursor {
    const fn accepts_ident(self) -> bool {
        match self {
            Self::Leading(colons) => colons < 2,
            Self::AfterSelf => true,
        }
    }

    const fn on_colon(self) -> Self {
        match self {
            Self::Leading(colons) => Self::Leading(colons + 1),
            Self::AfterSelf => Self::AfterSelf,
        }
    }
}

fn collect_idents(tokens: TokenStream, names: &mut Seen<String>) {
    tokens
        .into_iter()
        .fold(PathCursor::Leading(0), |cursor, tree| tree_idents(cursor, tree, names));
}

/// Tracks path separators so only local names contribute dependencies.
fn tree_idents(cursor: PathCursor, tree: TokenTree, names: &mut Seen<String>) -> PathCursor {
    match tree {
        TokenTree::Ident(ident) if cursor.accepts_ident() && ident == "self" => {
            record(names, ident.to_string());
            PathCursor::AfterSelf
        }
        TokenTree::Ident(ident) if cursor.accepts_ident() => {
            record(names, ident.to_string());
            PathCursor::Leading(0)
        }
        TokenTree::Group(group) => {
            collect_idents(group.stream(), names);
            PathCursor::Leading(0)
        }
        TokenTree::Punct(punct) if punct.as_char() == ':' => cursor.on_colon(),
        TokenTree::Ident(_) | TokenTree::Punct(_) | TokenTree::Literal(_) => PathCursor::Leading(0),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use proc_macro2::TokenStream;
    use quote::quote;
    use syn::parse_quote;

    use crate::{
        backend::{ComponentPlan, ComponentRole, ComponentSupport},
        engine::{
            ModuleSource, PreparedModule, Role, Section,
            error::GenerationError,
            files::{Gating, Link, ModuleFiles, ModuleLayout, closure, emit, partition_items},
            pretty::Bodies,
        },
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
            .array_windows()
            .map(|[node, next]| (node.as_str(), BTreeSet::from([next.as_str()])))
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

    fn one_element(sections: Vec<Section>, link: Link<'_>) -> Result<ModuleFiles, GenerationError> {
        let tokens: TokenStream = sections.iter().map(|(_, tokens)| tokens.clone()).collect();
        let bodies = Bodies::default().verify(&tokens)?;
        let source = ModuleSource {
            sections,
            source: "custom-elements.json".into(),
            header_note: "",
            bodies,
            ref_names: vec![None],
            components: None,
        };
        let layout = ModuleLayout { link, gating: Gating::Ungated };
        emit(source, &[synthetic_element("x-one")], &["X".to_owned()], layout)
    }

    #[rstest::rstest]
    #[case::builder_syntax(quote!(pub struct X; impl X { fn bad() { let x = ; } }), quote!())]
    #[case::render_syntax(quote!(pub struct X;), quote!(impl X { fn bad() { let x = ; } }))]
    #[case::wrong_builder(quote!(pub struct Y;), quote!())]
    #[case::private_builder(quote!(struct X;), quote!())]
    #[case::no_builder(quote!(impl X {}), quote!())]
    #[case::extra_export(quote!(pub struct X; pub struct Y;), quote!())]
    #[case::wrong_impl(quote!(pub struct X; impl Y {}), quote!())]
    #[case::wrong_macro(quote!(pub struct X; __sofi_globals!(Y;);), quote!())]
    #[case::foreign_render(quote!(pub struct X;), quote!(impl Render for other::X {}))]
    #[case::extra_render_export(quote!(pub struct X;), quote!(impl X {} pub fn extra() {}))]
    #[case::late_inner(quote!(pub struct X;), quote!(#![doc = "late"] impl X {}))]
    fn rejects_invalid_sections_before_rendering(
        #[case] builder: TokenStream,
        #[case] render: TokenStream,
    ) {
        let sections = vec![
            (Some((parse_quote!(X), Role::Builder)), builder),
            (Some((parse_quote!(X), Role::Attached)), render),
        ];
        assert!(matches!(
            one_element(sections, Link::Include("ui")),
            Err(GenerationError::Emit(_))
        ));
    }

    fn builder(name: &str) -> Section {
        let id: proc_macro2::Ident = syn::parse_str(name).unwrap();
        (Some((id.clone(), Role::Builder)), quote!(pub struct #id;))
    }

    #[rstest::rstest]
    #[case::missing(vec![])]
    #[case::duplicate(vec![builder("X"), builder("X")])]
    #[case::orphan(vec![builder("X"), (Some((parse_quote!(Y), Role::Attached)), quote!(impl Y {}))])]
    fn requires_unique_declared_owners(#[case] sections: Vec<Section>) {
        assert!(matches!(one_element(sections, Link::Mod), Err(GenerationError::Emit(_))));
    }

    #[rstest::rstest]
    #[case(Link::Mod, quote!(#![doc = "kit"] #![allow(dead_code)]))]
    #[case(Link::Include("ui"), quote!())]
    fn only_a_standalone_module_keeps_leading_inner_attributes(
        #[case] link: Link<'_>,
        #[case] expected: TokenStream,
    ) {
        let sections = vec![
            (None, quote!(#![doc = "kit"])),
            (Some((parse_quote!(X), Role::Builder)), quote!(#![allow(dead_code)] pub struct X;)),
            (Some((parse_quote!(X), Role::Attached)), quote!(impl Render for X {})),
        ];
        let sections = crate::engine::docs::allow_generated(sections.into_iter());
        let out = one_element(sections, link).unwrap();
        for root in [out.shared.raw(), out.shared.included()] {
            let attrs = syn::parse_file(&root).unwrap().attrs;
            assert_eq!(quote!(#(#attrs)*).to_string(), expected.to_string());
        }
        let child = &out.files[0].1;
        for code in [child.raw(), child.included()] {
            assert_eq!(syn::parse_file(&code).unwrap().attrs.len(), 0);
        }
    }

    #[cfg(feature = "maud")]
    #[rstest::rstest]
    #[case("Legacy", true)]
    #[case("Current", false)]
    fn deprecated_builder_and_later_render_impl_share_the_warning_policy(
        #[case] name: &str,
        #[case] marked: bool,
    ) {
        let legacy = Element {
            deprecated: Some(crate::ir::Deprecated::Flag(true)),
            ..synthetic_element("x-legacy")
        };
        let elements = [legacy, synthetic_element("x-current")];
        let input = PreparedModule {
            strip_prefix: Some("x-"),
            split: Some(ModuleLayout { link: Link::Include("ui"), gating: Gating::Ungated }),
            ..PreparedModule::new("kit.json", &elements)
        };
        let output = input.emit(&crate::Maud).unwrap();
        let filename = format!("{}.rs", name.to_lowercase());
        let (_, file) = output.files.iter().find(|(file, _)| file == &filename).unwrap();
        let file = syn::parse_file(&file.included()).unwrap();
        let builder = file
            .items
            .iter()
            .find_map(|item| {
                let syn::Item::Struct(def) = item else { return None };
                (def.ident == name).then_some(def)
            })
            .unwrap();
        assert_eq!(builder.attrs.iter().any(|a| a.path().is_ident("deprecated")), marked);
        let mut impls = file.items.iter().filter_map(|item| {
            let syn::Item::Impl(block) = item else { return None };
            let syn::Type::Path(ty) = block.self_ty.as_ref() else { return None };
            ty.path.is_ident(name).then_some(block)
        });
        let inherent = impls.clone().find(|block| block.trait_.is_none()).unwrap();
        let render = impls
            .find(|block| {
                let Some((path, _)) = &block.trait_ else { return false };
                path.segments.last().is_some_and(|segment| segment.ident == "Render")
            })
            .unwrap();
        let expected = if marked { vec!["deprecated", "dead_code"] } else { vec!["dead_code"] };
        for block in [inherent, render] {
            let allowed: Vec<_> = block
                .attrs
                .iter()
                .filter(|attr| attr.path().is_ident("allow"))
                .map(|attr| attr.parse_args::<proc_macro2::Ident>().unwrap().to_string())
                .collect();
            assert_eq!(allowed, expected, "{name}");
        }
    }

    #[rstest::rstest]
    #[case(Gating::Ungated)]
    #[case(Gating::PerFeature)]
    fn emit_reports_invalid_backend_syntax_before_returning_files(#[case] gating: Gating) {
        use std::error::Error as _;

        let elements = [synthetic_element("x-one")];
        let input = PreparedModule {
            split: Some(ModuleLayout { link: Link::Include("ui"), gating }),
            ..PreparedModule::new("kit.json", &elements)
        };
        let error = input.emit(&crate::engine::files::InvalidRender).unwrap_err();
        assert_eq!(error.diagnostic_code(), "SOFI0512");
        let source = error.source().unwrap();
        assert!(matches!(source.downcast_ref(), Some(GenerationError::Emit(_))));
        assert_eq!(source.source().unwrap().to_string(), "expected an expression");
    }

    #[test]
    fn features_merge_local_impl_references_with_selected_manifest_dependencies() {
        let structs = ["XOne", "XTwo", "XThree", "XFour"].map(str::to_owned);
        let builders = structs.iter().map(|name| builder(name));
        let attached = quote! {
            impl XOne { fn convert(_: external::XFour, _: self::XThree) {} }
        };
        let sections: Vec<Section> =
            builders.chain([(Some((parse_quote!(XOne), Role::Attached)), attached)]).collect();
        let tokens: TokenStream = sections.iter().map(|(_, tokens)| tokens.clone()).collect();
        let source = ModuleSource {
            bodies: Bodies::default().verify(&tokens).unwrap(),
            sections,
            source: "custom-elements.json".into(),
            header_note: "",
            ref_names: vec![None; 4],
            components: None,
        };
        let mut elements = ["x-one", "x-two", "x-three", "x-four"].map(synthetic_element);
        elements[0].dependency_tags =
            ["x-two", "x-one", "x-missing", "x-two"].map(|tag| tag.parse().unwrap()).into();
        let layout = ModuleLayout { link: Link::Mod, gating: Gating::PerFeature };
        let output = emit(source, &elements, &structs, layout).unwrap();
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
        let (components_item, element_support, member_roles): (TokenStream, _, _) = if first_has_ref
        {
            (
                quote! {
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
                    ComponentRole::Support(ComponentSupport::ParentImport),
                    ComponentRole::Support(ComponentSupport::MountedRef),
                    ComponentRole::Component(0),
                    ComponentRole::Component(1),
                ],
            )
        } else {
            (
                quote! {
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
                    ComponentRole::Support(ComponentSupport::ParentImport),
                    ComponentRole::Component(0),
                    ComponentRole::Component(1),
                ],
            )
        };
        let sections = vec![builder("XOne"), builder("XTwo"), (None, components_item)];
        let tokens: TokenStream = sections.iter().map(|(_, tokens)| tokens.clone()).collect();
        let module_source = ModuleSource {
            bodies: Bodies::default().verify(&tokens).unwrap(),
            sections,
            source: "custom-elements.json".into(),
            header_note: "",
            ref_names: vec![None, None],
            components: Some(ComponentPlan { element_support, member_roles }),
        };
        let elements = [synthetic_element("x-one"), synthetic_element("x-two")];
        let structs = ["XOne".to_owned(), "XTwo".to_owned()];
        let layout = ModuleLayout { link: Link::Mod, gating: Gating::PerFeature };
        let output = emit(module_source, &elements, &structs, layout).unwrap();
        match expected_gate {
            Some(gate) => assert!(output.shared.included().contains(gate)),
            None => assert!(!output.shared.included().contains("mounted_ref")),
        }
    }
}

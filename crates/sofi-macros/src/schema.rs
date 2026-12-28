//! The emitted schema is immutable. Decode only entries referenced by the template.
use std::{
    cell::OnceCell,
    collections::{BTreeMap, BTreeSet},
};

use proc_macro2::TokenStream;
use syn::{
    Ident, LitBool, LitStr, Path, Result, Token, braced, bracketed,
    ext::IdentExt,
    parenthesized,
    parse::{ParseStream, Parser},
    token,
};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum SetterKind {
    Flag,
    #[default]
    Value,
}

pub(crate) struct Setter {
    pub method: Ident,
    pub kind: SetterKind,
}

type Setters = BTreeMap<String, Setter>;
pub(crate) type Names = BTreeSet<String>;

#[derive(Clone, Copy)]
pub(crate) struct ParentSlots<'a> {
    pub tag: &'a str,
    pub names: &'a Names,
}

struct Deferred<T> {
    tokens: TokenStream,
    parsed: OnceCell<Result<T>>,
}

impl<T> Deferred<T> {
    fn read(input: ParseStream<'_>) -> Result<Self> {
        Ok(Self { tokens: input.parse()?, parsed: OnceCell::new() })
    }

    fn get(&self, parser: impl Parser<Output = T>) -> Result<&T> {
        self.parsed
            .get_or_init(|| parser.parse2(self.tokens.clone()))
            .as_ref()
            .map_err(Clone::clone)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ChildrenPolicy {
    Allowed,
    Disallowed,
}

struct Entry {
    builder: Ident,
    children: ChildrenPolicy,
    excluded: Deferred<Names>,
    slots: Deferred<Names>,
    attrs: Deferred<Setters>,
}

pub(crate) struct Element<'a> {
    pub builder: &'a Ident,
    pub children: ChildrenPolicy,
    globals: &'a Setters,
    attrs: &'a Setters,
    excluded: &'a Names,
    pub slots: &'a Names,
}

impl Element<'_> {
    pub(crate) fn setter(&self, key: &str) -> Option<&Setter> {
        self.attrs
            .get(key)
            .or_else(|| self.globals.get(key).filter(|_| !self.excluded.contains(key)))
    }

    pub(crate) fn names(&self) -> impl Iterator<Item = &str> {
        let globals = self.globals.keys().filter(|key| self.inherits(key));
        self.attrs.keys().chain(globals).map(String::as_str)
    }

    fn inherits(&self, key: &str) -> bool {
        !self.excluded.contains(key) && !self.attrs.contains_key(key)
    }
}

#[cfg(feature = "htmx")]
syn::custom_keyword!(__sofi_htmx);

syn::custom_keyword!(__sofi_local);
syn::custom_keyword!(__sofi_local_prefix);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SchemaScope {
    Bound,
    LocalOnly,
}

#[cfg(feature = "htmx")]
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum HtmxChecking {
    Lenient,
    Strict,
}

pub(crate) struct Kit {
    pub scope: SchemaScope,
    #[cfg(feature = "htmx")]
    pub htmx: HtmxChecking,
    pub local_prefix: Option<crate::local::LocalPrefix>,
    pub path: Path,
    pub runtime: Ident,
    globals: Deferred<Setters>,
    tags: BTreeMap<String, Entry>,
    #[cfg(feature = "htmx")]
    data: Option<Deferred<Names>>,
}

impl Kit {
    pub(crate) fn tag_names(&self) -> impl Iterator<Item = &str> {
        self.tags.keys().map(String::as_str)
    }

    pub(crate) fn element(&self, tag: &str) -> Result<Option<Element<'_>>> {
        self.tags.get(tag).map(|entry| self.resolve(entry)).transpose()
    }

    fn resolve<'a>(&'a self, entry: &'a Entry) -> Result<Element<'a>> {
        Ok(Element {
            builder: &entry.builder,
            children: entry.children,
            globals: self.globals.get(attributes)?,
            attrs: entry.attrs.get(attributes)?,
            excluded: entry.excluded.get(names)?,
            slots: entry.slots.get(names)?,
        })
    }

    #[cfg(feature = "htmx")]
    pub(crate) fn data_names(&self) -> Result<Option<&Names>> {
        self.data.as_ref().map(|data| data.get(names)).transpose()
    }
}

pub(crate) fn sequence<T, C: FromIterator<T>>(
    input: ParseStream<'_>,
    mut next: impl FnMut() -> Result<T>,
) -> Result<C> {
    std::iter::from_fn(|| (!input.is_empty()).then(&mut next)).collect()
}

fn attributes(input: ParseStream<'_>) -> Result<Setters> {
    sequence(input, || parse_attribute(input))
}

fn parse_attribute(input: ParseStream<'_>) -> Result<(String, Setter)> {
    let key = input.parse::<LitStr>()?.value();
    let method = input.call(Ident::parse_any)?;
    let kind = if input.parse::<LitBool>()?.value { SetterKind::Flag } else { SetterKind::Value };
    Ok((key, Setter { method, kind }))
}
fn names(input: ParseStream<'_>) -> Result<Names> {
    sequence(input, || input.parse::<LitStr>().map(|s| s.value()))
}
fn entry(input: ParseStream<'_>) -> Result<(String, Entry)> {
    let name = input.parse::<LitStr>()?.value();
    let builder = input.call(Ident::parse_any)?;
    let children = if input.parse::<LitBool>()?.value {
        ChildrenPolicy::Allowed
    } else {
        ChildrenPolicy::Disallowed
    };
    let excluded;
    bracketed!(excluded in input);
    let slots;
    bracketed!(slots in input);
    let attrs;
    braced!(attrs in input);
    Ok((
        name,
        Entry {
            builder,
            children,
            excluded: Deferred::read(&excluded)?,
            slots: Deferred::read(&slots)?,
            attrs: Deferred::read(&attrs)?,
        },
    ))
}

#[derive(Default)]
struct Directives {
    #[cfg(feature = "htmx")]
    htmx: Option<HtmxChecking>,
    scope: Option<SchemaScope>,
    local_prefix: Option<crate::local::LocalPrefix>,
}

fn parse_directive(input: ParseStream<'_>, directives: &mut Directives) -> Result<bool> {
    if !input.peek(Token![@]) {
        return Ok(false);
    }
    #[cfg(feature = "htmx")]
    if input.peek2(__sofi_htmx) {
        input.parse::<Token![@]>()?;
        input.parse::<__sofi_htmx>()?;
        directives.htmx = Some(HtmxChecking::Strict);
        return Ok(true);
    }
    if input.peek2(__sofi_local) {
        input.parse::<Token![@]>()?;
        input.parse::<__sofi_local>()?;
        directives.scope = Some(SchemaScope::LocalOnly);
        return Ok(true);
    }
    if input.peek2(__sofi_local_prefix) {
        input.parse::<Token![@]>()?;
        input.parse::<__sofi_local_prefix>()?;
        let inner;
        parenthesized!(inner in input);
        directives.local_prefix = Some(crate::local::parse_binding(&inner)?);
        return Ok(true);
    }
    Ok(false)
}

pub(crate) fn parse(input: ParseStream<'_>) -> Result<Kit> {
    let path = input.parse()?;
    input.parse::<Token![;]>()?;
    let runtime = input.call(Ident::parse_any)?;
    input.parse::<Token![;]>()?;
    let rows;
    bracketed!(rows in input);
    let globals;
    braced!(globals in rows);
    rows.parse::<Token![;]>()?;
    let data = rows
        .peek(token::Bracket)
        .then(|| {
            let names;
            bracketed!(names in rows);
            Deferred::<Names>::read(&names)
        })
        .transpose()?;
    #[cfg(not(feature = "htmx"))]
    drop(data);
    // Markers travel through the markup so existing generated schemas work unchanged.
    let mut directives = Directives::default();
    while parse_directive(input, &mut directives)? {}
    Ok(Kit {
        scope: directives.scope.unwrap_or(SchemaScope::Bound),
        #[cfg(feature = "htmx")]
        htmx: directives.htmx.unwrap_or(HtmxChecking::Lenient),
        local_prefix: directives.local_prefix,
        path,
        runtime,
        globals: Deferred::read(&globals)?,
        tags: sequence(&rows, || entry(&rows))?,
        #[cfg(feature = "htmx")]
        data,
    })
}

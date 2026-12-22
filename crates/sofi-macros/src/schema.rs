//! The emitted schema is immutable. Decode only entries referenced by the template.
use std::{
    cell::OnceCell,
    collections::{BTreeMap, BTreeSet},
};

use proc_macro2::TokenStream;
use syn::{
    Ident, LitBool, LitStr, Path, Result, Token, braced, bracketed,
    ext::IdentExt,
    parse::{ParseStream, Parser},
    token,
};

pub(crate) struct Setter {
    pub method: Ident,
    pub flag: bool,
}

type Setters = BTreeMap<String, Setter>;
pub(crate) type Names = BTreeSet<String>;

#[derive(Clone, Copy)]
pub(crate) struct ParentSlots<'a> {
    pub tag: &'a str,
    pub names: &'a Names,
}

static EMPTY_NAMES: Names = BTreeSet::new();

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

struct Entry {
    builder: Ident,
    children: bool,
    excluded: Deferred<Names>,
    slots: Option<Deferred<Names>>,
    attrs: Deferred<Setters>,
}

pub(crate) struct Element<'a> {
    pub builder: &'a Ident,
    pub children: bool,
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

pub(crate) struct Kit {
    pub path: Path,
    globals: Deferred<Setters>,
    tags: BTreeMap<String, Entry>,
    #[cfg(feature = "experimental-htmx")]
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
            slots: entry.slots.as_ref().map(|s| s.get(names)).transpose()?.unwrap_or(&EMPTY_NAMES),
        })
    }

    #[cfg(feature = "experimental-htmx")]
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
    sequence(input, || {
        let key = input.parse::<LitStr>()?.value();
        let method = input.call(Ident::parse_any)?;
        let flag = input.parse::<LitBool>()?.value;
        Ok((key, Setter { method, flag }))
    })
}
fn names(input: ParseStream<'_>) -> Result<Names> {
    sequence(input, || input.parse::<LitStr>().map(|s| s.value()))
}
fn entry(input: ParseStream<'_>) -> Result<(String, Entry)> {
    let name = input.parse::<LitStr>()?.value();
    let builder = input.call(Ident::parse_any)?;
    let children = input.parse::<LitBool>()?.value;
    let excluded;
    bracketed!(excluded in input);
    let slots = input
        .peek(token::Bracket)
        .then(|| {
            let inner;
            bracketed!(inner in input);
            Deferred::<Names>::read(&inner)
        })
        .transpose()?;
    let attrs;
    braced!(attrs in input);
    Ok((
        name,
        Entry {
            builder,
            children,
            excluded: Deferred::read(&excluded)?,
            slots,
            attrs: Deferred::read(&attrs)?,
        },
    ))
}

pub(crate) fn parse(input: ParseStream<'_>) -> Result<Kit> {
    let path = input.parse()?;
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
    #[cfg(not(feature = "experimental-htmx"))]
    drop(data);
    Ok(Kit {
        path,
        globals: Deferred::read(&globals)?,
        tags: sequence(&rows, || entry(&rows))?,
        #[cfg(feature = "experimental-htmx")]
        data,
    })
}

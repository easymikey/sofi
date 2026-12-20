//! The emitted schema is immutable. Decode only entries referenced by the template.
use proc_macro2::TokenStream;
use std::{
    cell::OnceCell,
    collections::{BTreeMap, BTreeSet},
};
use syn::{
    Ident, LitBool, LitStr, Path, Result, Token, braced, bracketed,
    ext::IdentExt,
    parse::{ParseStream, Parser},
    token,
};

pub(super) struct Attr {
    pub method: Ident,
    pub flag: bool,
}

type Attributes = BTreeMap<String, Attr>;
type Names = BTreeSet<String>;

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

struct Element {
    ty: Ident,
    children: bool,
    excluded: Deferred<Names>,
    attrs: Deferred<Attributes>,
}

pub(super) struct Resolved<'a> {
    pub ty: &'a Ident,
    pub children: bool,
    globals: &'a Attributes,
    attrs: &'a Attributes,
    excluded: &'a Names,
}

impl Resolved<'_> {
    pub(super) fn setter(&self, key: &str) -> Option<&Attr> {
        self.attrs
            .get(key)
            .or_else(|| self.globals.get(key).filter(|_| !self.excluded.contains(key)))
    }

    pub(super) fn names(&self) -> impl Iterator<Item = &str> {
        let globals = self.globals.keys().filter(|key| self.inherits(key));
        self.attrs.keys().chain(globals).map(String::as_str)
    }

    fn inherits(&self, key: &str) -> bool {
        !self.excluded.contains(key) && !self.attrs.contains_key(key)
    }
}

pub(super) struct Kit {
    pub path: Path,
    globals: Deferred<Attributes>,
    tags: BTreeMap<String, Element>,
    #[cfg(feature = "experimental-htmx")]
    data: Option<Deferred<Names>>,
}

impl Kit {
    pub(super) fn tag_names(&self) -> impl Iterator<Item = &str> {
        self.tags.keys().map(String::as_str)
    }

    pub(super) fn resolve_element(&self, tag: &str) -> Result<Option<Resolved<'_>>> {
        self.tags.get(tag).map(|element| self.resolve(element)).transpose()
    }

    fn resolve<'a>(&'a self, element: &'a Element) -> Result<Resolved<'a>> {
        Ok(Resolved {
            ty: &element.ty,
            children: element.children,
            globals: self.globals.get(attributes)?,
            attrs: element.attrs.get(attributes)?,
            excluded: element.excluded.get(names)?,
        })
    }

    #[cfg(feature = "experimental-htmx")]
    pub(super) fn data_names(&self) -> Result<Option<&Names>> {
        self.data.as_ref().map(|data| data.get(names)).transpose()
    }
}

pub(super) fn sequence<T, C: FromIterator<T>>(
    input: ParseStream<'_>,
    mut next: impl FnMut() -> Result<T>,
) -> Result<C> {
    std::iter::from_fn(|| (!input.is_empty()).then(&mut next)).collect()
}

fn attributes(input: ParseStream<'_>) -> Result<Attributes> {
    sequence(input, || {
        let key = input.parse::<LitStr>()?.value();
        let method = input.call(Ident::parse_any)?;
        let flag = input.parse::<LitBool>()?.value;
        Ok((key, Attr { method, flag }))
    })
}
fn names(input: ParseStream<'_>) -> Result<Names> {
    sequence(input, || input.parse::<LitStr>().map(|s| s.value()))
}
fn row(input: ParseStream<'_>) -> Result<(String, Element)> {
    let name = input.parse::<LitStr>()?.value();
    let ty = input.call(Ident::parse_any)?;
    let children = input.parse::<LitBool>()?.value;
    let excluded;
    bracketed!(excluded in input);
    let attrs;
    braced!(attrs in input);
    Ok((
        name,
        Element {
            ty,
            children,
            excluded: Deferred::read(&excluded)?,
            attrs: Deferred::read(&attrs)?,
        },
    ))
}

pub(super) fn parse_kit(input: ParseStream<'_>) -> Result<Kit> {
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
        tags: sequence(&rows, || row(&rows))?,
        #[cfg(feature = "experimental-htmx")]
        data,
    })
}

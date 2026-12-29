//! The emitted schema is immutable. Decode only entries referenced by the template.
use std::{
    cell::OnceCell,
    collections::{BTreeMap, BTreeSet},
};

use syn::{
    Ident, LitBool, LitStr, Path, Result, Token, braced, bracketed,
    buffer::Cursor,
    ext::IdentExt,
    parse::{ParseBuffer, ParseStream, Parser},
    token,
};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum SetterKind {
    Flag,
    #[default]
    Value,
}

pub(crate) struct EnumSpec {
    pub ty: Ident,
    pub open_string: Option<Ident>,
    pub literals: BTreeMap<String, Ident>,
}

pub(crate) struct Setter {
    pub method: Ident,
    pub kind: SetterKind,
    pub enum_spec: Option<EnumSpec>,
}

type Setters = BTreeMap<String, Setter>;
pub(crate) type Names = BTreeSet<String>;

#[derive(Clone, Copy)]
pub(crate) struct ParentSlots<'a> {
    pub tag: &'a str,
    pub names: &'a Names,
}

struct Deferred<'a, T> {
    tokens: Cursor<'a>,
    parsed: OnceCell<Result<T>>,
}

impl<'a, T> Deferred<'a, T> {
    fn read(input: &ParseBuffer<'a>) -> Result<Self> {
        // Consume the delimited group without copying its tokens until first use.
        let tokens = input.cursor();
        input.step(|_| Ok(((), Cursor::empty())))?;
        Ok(Self { tokens, parsed: OnceCell::new() })
    }

    fn get(&self, parser: impl Parser<Output = T>) -> Result<&T> {
        self.parsed
            .get_or_init(|| parser.parse2(self.tokens.token_stream()))
            .as_ref()
            .map_err(Clone::clone)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ChildrenPolicy {
    Allowed,
    Disallowed,
}

struct Entry<'a> {
    builder: Ident,
    children: ChildrenPolicy,
    excluded: Deferred<'a, Names>,
    slots: Deferred<'a, Names>,
    #[cfg(feature = "htmx")]
    events: Option<Deferred<'a, Names>>,
    attrs: Deferred<'a, Setters>,
}

pub(crate) struct Element<'a> {
    pub builder: &'a Ident,
    pub children: ChildrenPolicy,
    globals: &'a Setters,
    attrs: &'a Setters,
    excluded: &'a Names,
    pub slots: &'a Names,
    #[cfg(feature = "htmx")]
    pub events: Option<&'a Names>,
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

pub(crate) struct Kit<'a> {
    pub scope: SchemaScope,
    #[cfg(feature = "htmx")]
    pub htmx: HtmxChecking,
    pub path: Path,
    pub runtime: Ident,
    globals: Deferred<'a, Setters>,
    tags: BTreeMap<String, Entry<'a>>,
    #[cfg(feature = "htmx")]
    data: Option<Deferred<'a, Names>>,
}

impl Kit<'_> {
    pub(crate) fn tag_names(&self) -> impl Iterator<Item = &str> {
        self.tags.keys().map(String::as_str)
    }

    pub(crate) fn element(&self, tag: &str) -> Result<Option<Element<'_>>> {
        self.tags.get(tag).map(|entry| self.resolve(entry)).transpose()
    }

    fn resolve<'a>(&'a self, entry: &'a Entry<'_>) -> Result<Element<'a>> {
        Ok(Element {
            builder: &entry.builder,
            children: entry.children,
            globals: self.globals.get(attributes)?,
            attrs: entry.attrs.get(attributes)?,
            excluded: entry.excluded.get(names)?,
            slots: entry.slots.get(names)?,
            #[cfg(feature = "htmx")]
            events: entry.events.as_ref().map(|e| e.get(names)).transpose()?,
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
    let enum_spec = input.peek(token::Bracket).then(|| parse_enum_spec(input)).transpose()?;
    Ok((key, Setter { method, kind, enum_spec }))
}

fn parse_enum_spec(input: ParseStream<'_>) -> Result<EnumSpec> {
    let inner;
    bracketed!(inner in input);
    let ty = inner.call(Ident::parse_any)?;
    let open_string =
        inner.parse::<Option<Token![@]>>()?.map(|_| inner.call(Ident::parse_any)).transpose()?;
    let literals = sequence(&inner, || {
        let lit = inner.parse::<LitStr>()?.value();
        let variant = inner.call(Ident::parse_any)?;
        Ok((lit, variant))
    })?;
    Ok(EnumSpec { ty, open_string, literals })
}
fn names(input: ParseStream<'_>) -> Result<Names> {
    sequence(input, || {
        let name = input.parse::<LitStr>()?.value();
        input.parse::<Option<Token![,]>>()?;
        Ok(name)
    })
}
fn entry<'a>(input: &ParseBuffer<'a>) -> Result<(String, Entry<'a>)> {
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
    let events = if input.peek(token::Bracket) {
        let inner;
        bracketed!(inner in input);
        Some(Deferred::<Names>::read(&inner)?)
    } else {
        None
    };
    #[cfg(not(feature = "htmx"))]
    drop(events);
    let attrs;
    braced!(attrs in input);
    Ok((
        name,
        Entry {
            builder,
            children,
            excluded: Deferred::read(&excluded)?,
            slots: Deferred::read(&slots)?,
            #[cfg(feature = "htmx")]
            events,
            attrs: Deferred::read(&attrs)?,
        },
    ))
}

#[cfg(feature = "htmx")]
fn parse_htmx(input: ParseStream<'_>) -> Result<HtmxChecking> {
    let mut checking = HtmxChecking::Lenient;
    while input.peek(Token![@]) && input.peek2(__sofi_htmx) {
        input.parse::<Token![@]>()?;
        input.parse::<__sofi_htmx>()?;
        checking = HtmxChecking::Strict;
    }
    Ok(checking)
}

pub(crate) fn parse(input: ParseStream<'_>) -> Result<Kit<'_>> {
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
    #[cfg(feature = "htmx")]
    let htmx = parse_htmx(input)?;
    let tags: BTreeMap<String, Entry<'_>> = sequence(&rows, || entry(&rows))?;
    let scope = if tags.is_empty() { SchemaScope::LocalOnly } else { SchemaScope::Bound };
    Ok(Kit {
        scope,
        #[cfg(feature = "htmx")]
        htmx,
        path,
        runtime,
        globals: Deferred::read(&globals)?,
        tags,
        #[cfg(feature = "htmx")]
        data,
    })
}

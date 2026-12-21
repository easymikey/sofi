//! Parse component parameters once, keeping setter and initialization rules together.
use proc_macro2::{Span, TokenStream};
use quote::{format_ident, quote};
use syn::{
    Attribute, Error, FnArg, GenericArgument, Ident, Lifetime, Meta, Pat, PatType, PathArguments,
    Result, Token, Type, TypeReference,
    punctuated::Punctuated,
    spanned::Spanned,
    visit_mut::{self, VisitMut},
};

#[derive(Default)]
pub(in crate::component) struct Parameters {
    pub props: Vec<Prop>,
    pub markers: Vec<Ident>,
    pub borrows: bool,
}

impl VisitMut for Parameters {
    fn visit_type_reference_mut(&mut self, i: &mut TypeReference) {
        self.borrows |= i.lifetime.is_none();
        i.lifetime.get_or_insert_with(|| Lifetime::new("'a", Span::call_site()));
        visit_mut::visit_type_reference_mut(self, i);
    }
}

fn option_inner(ty: &Type) -> Option<&Type> {
    let Type::Path(path) = ty else { return None };
    let segment = path.path.segments.last().filter(|segment| segment.ident == "Option")?;
    let PathArguments::AngleBracketed(args) = &segment.arguments else { return None };
    let GenericArgument::Type(inner) = args.args.first()? else { return None };
    Some(inner)
}

pub(in crate::component) fn named(ty: &Type, name: &str) -> bool {
    matches!(ty, Type::Path(path) if path.path.segments.last().is_some_and(|segment| segment.ident == name))
}

fn is_str_ref(ty: &Type) -> bool {
    matches!(ty, Type::Reference(reference) if reference.mutability.is_none() && named(&reference.elem, "str"))
}

pub(in crate::component) enum Kind {
    Required { marker: Ident, setter: Setter },
    Defaulted { initial: TokenStream, setter: Setter },
}

pub(in crate::component) struct Prop {
    pub name: Ident,
    pub field: TokenStream,
    pub kind: Kind,
}

pub(in crate::component) enum Setter {
    Children,
    Flag,
    Class,
    Attrs,
    Value { arg: TokenStream, conversion: Option<TokenStream> },
}

#[derive(Default)]
struct Options {
    default: Option<TokenStream>,
    into: bool,
}

impl Options {
    fn parse(self, attr: &Attribute) -> Result<Self> {
        attr.parse_args_with(Punctuated::<Meta, Token![,]>::parse_terminated)?
            .into_iter()
            .try_fold(self, parse_key)
    }
}

fn parse_key(options: Options, meta: Meta) -> Result<Options> {
    let span = meta.span();
    let default = match meta {
        Meta::Path(path) if path.is_ident("into") && options.into => {
            return Err(Error::new(span, "duplicate `into`"));
        }
        Meta::Path(path) if path.is_ident("into") => return Ok(Options { into: true, ..options }),
        Meta::Path(path) if path.is_ident("default") => {
            quote!(::core::default::Default::default())
        }
        Meta::NameValue(pair) if pair.path.is_ident("default") => {
            let value = pair.value;
            quote!(#value)
        }
        Meta::Path(_) | Meta::List(_) | Meta::NameValue(_) => {
            return Err(Error::new(
                span,
                "unknown `#[prop(..)]` key; expected `default`, `default = <expr>` or `into`",
            ));
        }
    };
    if options.default.is_some() {
        return Err(Error::new(span, "duplicate `default`"));
    }
    Ok(Options { default: Some(default), ..options })
}

fn arg_name(arg: &PatType) -> Result<Ident> {
    let message = "#[component] arguments must be plain identifiers, not patterns";
    let Pat::Ident(pat) = &*arg.pat else { return Err(Error::new(arg.pat.span(), message)) };
    if pat.by_ref.is_some() || pat.subpat.is_some() {
        return Err(Error::new(pat.span(), message));
    }
    let name = &pat.ident;
    match name.to_string().trim_start_matches("r#") {
        "new" | "attr" | "attr_optional" | "attr_flag" | "__lifetime" => {
            Err(Error::new(name.span(), "prop conflicts with a generated builder member"))
        }
        _ => Ok(name.clone()),
    }
}

fn special(name: &Ident, ty: &Type) -> Result<Option<Setter>> {
    match name.to_string().trim_start_matches("r#") {
        "children" if named(ty, "Markup") => Ok(Some(Setter::Children)),
        "children" => Err(Error::new(ty.span(), "`children` must have type `maud::Markup`")),
        "attrs" if named(ty, "Attrs") => Ok(Some(Setter::Attrs)),
        "attrs" => Err(Error::new(ty.span(), "`attrs` must have type `Attrs`")),
        "class" if option_inner(ty).is_some_and(is_str_ref) => Ok(Some(Setter::Class)),
        _ if named(ty, "bool") => Ok(Some(Setter::Flag)),
        _ => Ok(None),
    }
}

fn value_setter(name: &Ident, ty: &Type, into: bool) -> Setter {
    let inner = option_inner(ty);
    let arg = inner.unwrap_or(ty);
    let arg = if into { quote!(impl ::core::convert::Into<#arg>) } else { quote!(#arg) };
    let conversion = into.then(|| quote!(::core::convert::Into::into(#name)));
    let conversion = match inner {
        Some(_) => {
            let value = conversion.unwrap_or_else(|| quote!(#name));
            Some(quote!(::core::option::Option::Some(#value)))
        }
        None => conversion,
    };
    Setter::Value { arg, conversion }
}

pub(in crate::component) fn parse(
    params: &mut Parameters,
    index: usize,
    arg: &mut FnArg,
) -> Result<Prop> {
    let FnArg::Typed(typed) = arg else {
        return Err(Error::new(arg.span(), "#[component] functions cannot take `self`"));
    };
    let name = arg_name(typed)?;
    let options = typed
        .attrs
        .iter()
        .filter(|attr| attr.path().is_ident("prop"))
        .try_fold(Options::default(), Options::parse)?;
    let special = special(&name, &typed.ty)?;
    if special.is_some() && options.into {
        return Err(Error::new(
            typed.span(),
            "`#[prop(into)]` applies to plain and `Option<_>` props",
        ));
    }
    let mut ty = (*typed.ty).clone();
    if !matches!(special, Some(Setter::Class)) {
        params.visit_type_mut(&mut ty);
    }
    let setter = special.unwrap_or_else(|| value_setter(&name, &ty, options.into));
    let (field, kind) = storage(index, &ty, setter, options.default);
    typed.attrs.retain(|attr| !attr.path().is_ident("prop"));
    Ok(Prop { name, field, kind })
}

fn storage(
    index: usize,
    ty: &Type,
    setter: Setter,
    default: Option<TokenStream>,
) -> (TokenStream, Kind) {
    let (field, initial) = match (&setter, default) {
        (Setter::Class, Some(expr)) => (
            quote!(::std::string::String),
            quote!({
                let class: ::core::option::Option<&str> = #expr;
                ::std::string::String::from(class.unwrap_or_default())
            }),
        ),
        (Setter::Class, None) => {
            (quote!(::std::string::String), quote!(::std::string::String::new()))
        }
        (Setter::Children, None) => {
            (quote!(#ty), quote!(::maud::PreEscaped(::std::string::String::new())))
        }
        (Setter::Value { .. }, None) if option_inner(ty).is_none() => {
            let marker = format_ident!("__S{index}");
            return (quote!(#ty), Kind::Required { marker, setter });
        }
        (_, explicit) => {
            (quote!(#ty), explicit.unwrap_or_else(|| quote!(::core::default::Default::default())))
        }
    };
    (field, Kind::Defaulted { initial, setter })
}

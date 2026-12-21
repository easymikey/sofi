//! Parse component parameters and `#[derive(Props)]` fields once, keeping setter and initialization rules together.
use proc_macro2::{Span, TokenStream};
use quote::{format_ident, quote};
use syn::{
    Attribute, Error, Field, FnArg, GenericArgument, Ident, Lifetime, Meta, Pat, PatType,
    PathArguments, Result, Token, Type, TypeReference,
    punctuated::Punctuated,
    spanned::Spanned,
    visit_mut::{self, VisitMut},
};

#[derive(Default)]
pub(in crate::component) struct Parameters {
    pub props: Vec<Prop>,
    pub state_params: Vec<Ident>,
    pub needs_lifetime: bool,
    pub lifetime: Option<Lifetime>,
}

impl Parameters {
    pub(in crate::component) fn lifetime_tokens(&self) -> Option<TokenStream> {
        self.lifetime
            .as_ref()
            .map(|lt| quote!(#lt))
            .or_else(|| self.needs_lifetime.then(|| quote!('a)))
    }

    fn default_lifetime(&self) -> Lifetime {
        self.lifetime.clone().unwrap_or_else(|| Lifetime::new("'a", Span::call_site()))
    }
}

impl VisitMut for Parameters {
    fn visit_type_reference_mut(&mut self, i: &mut TypeReference) {
        self.needs_lifetime |= i.lifetime.is_none();
        i.lifetime.get_or_insert_with(|| self.default_lifetime());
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

pub(in crate::component) fn is_named_type(ty: &Type, name: &str) -> bool {
    matches!(ty, Type::Path(path) if path.path.segments.last().is_some_and(|segment| segment.ident == name))
}

fn is_str_ref(ty: &Type) -> bool {
    matches!(ty, Type::Reference(reference) if reference.mutability.is_none() && is_named_type(&reference.elem, "str"))
}

pub(in crate::component) enum Storage {
    Required { state: Ident, setter: Setter },
    Defaulted { initial: TokenStream, setter: Setter },
}

pub(in crate::component) struct Prop {
    pub name: Ident,
    pub value_type: TokenStream,
    pub storage: Storage,
}

pub(in crate::component) struct ValueSpec {
    pub arg_ty: TokenStream,
    pub convert: Option<TokenStream>,
    pub is_optional: bool,
    pub into: bool,
}

pub(in crate::component) enum Setter {
    Children,
    Flag,
    Class { borrowed: bool },
    ForwardAttrs,
    Value(ValueSpec),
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
            .try_fold(self, parse_option)
    }
}

fn parse_option(options: Options, meta: Meta) -> Result<Options> {
    let span = meta.span();
    let default = match meta {
        Meta::Path(path) if path.is_ident("into") && options.into => {
            return Err(Error::new(span, "duplicate `into`"));
        }
        Meta::Path(path) if path.is_ident("into") => {
            return Ok(Options { into: true, ..options });
        }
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

fn check_reserved_name(name: &Ident) -> Result<()> {
    match name.to_string().trim_start_matches("r#") {
        "new" | "__new" | "attr" | "attr_optional" | "attr_flag" | "__lifetime" | "__render" => {
            Err(Error::new(name.span(), "prop conflicts with a generated builder member"))
        }
        _ => Ok(()),
    }
}

fn parameter_name(arg: &PatType) -> Result<Ident> {
    let message = "#[component] arguments must be plain identifiers, not patterns";
    let Pat::Ident(pat) = &*arg.pat else { return Err(Error::new(arg.pat.span(), message)) };
    if pat.by_ref.is_some() || pat.subpat.is_some() {
        return Err(Error::new(pat.span(), message));
    }
    check_reserved_name(&pat.ident)?;
    Ok(pat.ident.clone())
}

fn special_setter(name: &Ident, ty: &Type) -> Result<Option<Setter>> {
    match name.to_string().trim_start_matches("r#") {
        "children" if is_named_type(ty, "Markup") => Ok(Some(Setter::Children)),
        "children" => Err(Error::new(ty.span(), "`children` must have type `maud::Markup`")),
        "attrs" if is_named_type(ty, "Attrs") => Ok(Some(Setter::ForwardAttrs)),
        "attrs" => Err(Error::new(ty.span(), "`attrs` must have type `Attrs`")),
        "class" if option_inner(ty).is_some_and(is_str_ref) => {
            Ok(Some(Setter::Class { borrowed: true }))
        }
        "class" if option_inner(ty).is_some_and(|inner| is_named_type(inner, "String")) => {
            Ok(Some(Setter::Class { borrowed: false }))
        }
        _ if is_named_type(ty, "bool") => Ok(Some(Setter::Flag)),
        _ => Ok(None),
    }
}

fn value_setter(name: &Ident, ty: &Type, into: bool) -> Setter {
    let optional_inner = option_inner(ty);
    let value_type = optional_inner.unwrap_or(ty);
    let arg_ty =
        if into { quote!(impl ::core::convert::Into<#value_type>) } else { quote!(#value_type) };
    let into_value = into.then(|| quote!(::core::convert::Into::into(#name)));
    let convert = match optional_inner {
        Some(_) => {
            let value = into_value.unwrap_or_else(|| quote!(#name));
            Some(quote!(::core::option::Option::Some(#value)))
        }
        None => into_value,
    };
    Setter::Value(ValueSpec { arg_ty, convert, is_optional: optional_inner.is_some(), into })
}

struct RawField<'a> {
    name: Ident,
    attrs: &'a mut Vec<Attribute>,
    ty: &'a Type,
    rewrite_lifetimes: bool,
}

fn build_prop(params: &mut Parameters, index: usize, field: RawField<'_>) -> Result<Prop> {
    let RawField { name, attrs, ty, rewrite_lifetimes } = field;
    let options = attrs
        .iter()
        .filter(|attr| attr.path().is_ident("prop"))
        .try_fold(Options::default(), Options::parse)?;
    let special = special_setter(&name, ty)?;
    if special.is_some() && options.into {
        return Err(Error::new(
            ty.span(),
            "`#[prop(into)]` applies to plain and `Option<_>` props",
        ));
    }
    let mut prop_type = ty.clone();
    if rewrite_lifetimes && !matches!(special, Some(Setter::Class { .. })) {
        params.visit_type_mut(&mut prop_type);
    }
    let setter = special.unwrap_or_else(|| value_setter(&name, &prop_type, options.into));
    let (value_type, storage) = storage(index, &prop_type, setter, options.default);
    attrs.retain(|attr| !attr.path().is_ident("prop"));
    Ok(Prop { name, value_type, storage })
}

pub(in crate::component) fn parse(
    params: &mut Parameters,
    index: usize,
    arg: &mut FnArg,
) -> Result<Prop> {
    let FnArg::Typed(typed) = arg else {
        return Err(Error::new(arg.span(), "#[component] functions cannot take `self`"));
    };
    let name = parameter_name(typed)?;
    let field = RawField { name, attrs: &mut typed.attrs, ty: &typed.ty, rewrite_lifetimes: true };
    build_prop(params, index, field)
}

pub(in crate::component) fn parse_field(
    params: &mut Parameters,
    index: usize,
    field: &mut Field,
) -> Result<Prop> {
    let Some(name) = field.ident.clone() else {
        return Err(Error::new(field.span(), "#[derive(Props)] requires named fields"));
    };
    check_reserved_name(&name)?;
    let raw = RawField { name, attrs: &mut field.attrs, ty: &field.ty, rewrite_lifetimes: false };
    build_prop(params, index, raw)
}

fn storage(
    index: usize,
    ty: &Type,
    setter: Setter,
    default: Option<TokenStream>,
) -> (TokenStream, Storage) {
    let (value_type, initial) = match (&setter, default) {
        (Setter::Class { .. }, Some(expr)) => (
            quote!(::std::string::String),
            quote!({
                let class: ::core::option::Option<&str> = #expr;
                ::std::string::String::from(class.unwrap_or_default())
            }),
        ),
        (Setter::Class { .. }, None) => {
            (quote!(::std::string::String), quote!(::std::string::String::new()))
        }
        (Setter::Children, None) => {
            (quote!(#ty), quote!(::maud::PreEscaped(::std::string::String::new())))
        }
        (Setter::Value(_), None) if option_inner(ty).is_none() => {
            let state = format_ident!("__S{index}");
            return (quote!(#ty), Storage::Required { state, setter });
        }
        (_, explicit) => {
            (quote!(#ty), explicit.unwrap_or_else(|| quote!(::core::default::Default::default())))
        }
    };
    (value_type, Storage::Defaulted { initial, setter })
}

fn generated_helpers(prop: &Prop) -> Vec<String> {
    let base = prop.name.to_string();
    let raw = base.trim_start_matches("r#");
    match prop.setter() {
        Setter::Class { .. } => vec![String::from("class_if"), String::from("class_opt")],
        Setter::Flag => vec![format!("{raw}_if")],
        Setter::Value(ValueSpec { is_optional: true, .. }) => vec![format!("{raw}_opt")],
        Setter::Children | Setter::ForwardAttrs | Setter::Value(_) => Vec::new(),
    }
}

fn check_conflict(props: &[Prop], helper: &str) -> Result<()> {
    let Some(conflict) =
        props.iter().find(|other| other.name.to_string().trim_start_matches("r#") == helper)
    else {
        return Ok(());
    };
    Err(Error::new(conflict.name.span(), format!("prop conflicts with generated `{helper}`")))
}

pub(in crate::component) fn validate_collisions(props: &[Prop]) -> Result<()> {
    props.iter().flat_map(generated_helpers).try_for_each(|helper| check_conflict(props, &helper))
}

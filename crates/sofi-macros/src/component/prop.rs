//! Parse component parameters and `#[derive(Props)]` fields once, keeping setter and initialization rules together.
use std::collections::BTreeSet;

use proc_macro2::{Span, TokenStream};
use quote::{format_ident, quote};
use syn::{
    Attribute, Error, Field, FnArg, GenericArgument, Ident, Lifetime, Meta,
    ParenthesizedGenericArguments, Pat, PatType, PathArguments, Result, Token, Type, TypeReference,
    punctuated::Punctuated,
    spanned::Spanned,
    visit_mut::{self, VisitMut},
};

use crate::local;

#[derive(Default)]
pub(in crate::component) struct Parameters {
    pub props: Vec<Prop>,
    pub state_params: Vec<Ident>,
    pub lifetime: Option<Lifetime>,
    bound: BoundNames,
}

// A later callback can bind the name of an earlier reference prop's lifetime.
#[derive(Default)]
struct BoundNames(BTreeSet<Ident>);

impl VisitMut for BoundNames {
    fn visit_lifetime_param_mut(&mut self, i: &mut syn::LifetimeParam) {
        drop(self.0.replace(i.lifetime.ident.clone()));
    }
}

fn fresh_lifetime(bound: &BoundNames) -> Lifetime {
    let mut lifetime = Lifetime::new("'a", Span::call_site());
    while bound.0.contains(&lifetime.ident) {
        lifetime.ident = format_ident!("{}_", lifetime.ident);
    }
    lifetime
}

impl Parameters {
    pub(in crate::component) fn positional(signature: &mut syn::Signature) -> Self {
        let mut bound = BoundNames::default();
        bound.visit_signature_mut(signature);
        Self { bound, ..Self::grouped(&signature.generics) }
    }

    pub(in crate::component) fn grouped(generics: &syn::Generics) -> Self {
        let lifetime = generics.lifetimes().next().map(|lt| lt.lifetime.clone());
        Self { lifetime, ..Self::default() }
    }

    fn shared_lifetime(&mut self) -> Lifetime {
        self.lifetime.get_or_insert_with(|| fresh_lifetime(&self.bound)).clone()
    }
}

fn rewrite_elided_lifetime(params: &mut Parameters, lifetime: &mut Lifetime) {
    if lifetime.ident == "_" {
        *lifetime = params.shared_lifetime();
    }
}

impl VisitMut for Parameters {
    // Function pointers and `Fn(...)` signatures bind their own elided lifetimes.
    fn visit_type_fn_ptr_mut(&mut self, _: &mut syn::TypeFnPtr) {}

    fn visit_parenthesized_generic_arguments_mut(&mut self, _: &mut ParenthesizedGenericArguments) {
    }

    fn visit_type_reference_mut(&mut self, i: &mut TypeReference) {
        i.lifetime.get_or_insert_with(|| self.shared_lifetime());
        visit_mut::visit_type_reference_mut(self, i);
    }

    fn visit_lifetime_mut(&mut self, i: &mut Lifetime) {
        rewrite_elided_lifetime(self, i);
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

pub(in crate::component) fn is_markup(ty: &Type) -> bool {
    is_named_type(ty, "Markup") || is_named_type(ty, "Html")
}

fn is_shared_ref(ty: &Type, name: &str) -> bool {
    matches!(ty, Type::Reference(reference) if reference.mutability.is_none() && is_named_type(&reference.elem, name))
}

pub(in crate::component) enum Storage {
    Required(Ident),
    Defaulted(Ident, TokenStream),
}

pub(in crate::component) struct Prop {
    pub name: Ident,
    pub docs: Vec<Attribute>,
    pub value_type: TokenStream,
    pub setter: Setter,
    pub storage: Storage,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::component) enum Cardinality {
    Required,
    Optional,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(in crate::component) enum Conversion {
    #[default]
    Direct,
    Into,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::component) enum ClassBorrow {
    Borrowed,
    Owned,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LifetimePolicy {
    Rewrite,
    Keep,
}

pub(in crate::component) struct ValueSpec {
    pub arg_ty: TokenStream,
    pub cardinality: Cardinality,
    pub conversion: Conversion,
}

impl ValueSpec {
    pub(in crate::component) fn convert_expr(&self, name: &Ident) -> Option<TokenStream> {
        let converted = match self.conversion {
            Conversion::Direct => None,
            Conversion::Into => Some(quote!(::core::convert::Into::into(#name))),
        };
        match (self.cardinality, converted) {
            (Cardinality::Required, expr) => expr,
            (Cardinality::Optional, None) => Some(quote!(::core::option::Option::Some(#name))),
            (Cardinality::Optional, Some(e)) => Some(quote!(::core::option::Option::Some(#e))),
        }
    }
}

pub(in crate::component) enum Setter {
    Children,
    Flag,
    Class(ClassBorrow),
    ForwardAttrs,
    BorrowedAttrs,
    Value(ValueSpec),
}

#[derive(Default)]
struct Options {
    default: Option<TokenStream>,
    into: Conversion,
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
        Meta::Path(path) if path.is_ident("into") => match options.into {
            Conversion::Into => return Err(Error::new(span, "duplicate `into`")),
            Conversion::Direct => return Ok(Options { into: Conversion::Into, ..options }),
        },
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
        "new"
        | "__new"
        | "attr"
        | "attr_optional"
        | "attr_flag"
        | "__lifetime"
        | "__render"
        | "__sofi_into_render"
        | "__sofi_owned_children" => {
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

fn special_setter(name: &Ident, ty: &Type, policy: LifetimePolicy) -> Result<Option<Setter>> {
    match name.to_string().trim_start_matches("r#") {
        "children" if is_markup(ty) => Ok(Some(Setter::Children)),
        "children" => Err(Error::new(ty.span(), "`children` must have type `Html` or `Markup`")),
        "attrs" if is_named_type(ty, "Attrs") => Ok(Some(Setter::ForwardAttrs)),
        "attrs" if policy == LifetimePolicy::Keep => {
            Err(Error::new(ty.span(), "`attrs` must have type `Attrs`"))
        }
        "attrs" if is_shared_ref(ty, "Attrs") => Ok(Some(Setter::BorrowedAttrs)),
        "attrs" => Err(Error::new(ty.span(), "`attrs` must have type `Attrs` or `&Attrs`")),
        "class" if option_inner(ty).is_some_and(|inner| is_shared_ref(inner, "str")) => {
            Ok(Some(Setter::Class(ClassBorrow::Borrowed)))
        }
        "class" if option_inner(ty).is_some_and(|inner| is_named_type(inner, "String")) => {
            Ok(Some(Setter::Class(ClassBorrow::Owned)))
        }
        _ if is_named_type(ty, "bool") => Ok(Some(Setter::Flag)),
        _ => Ok(None),
    }
}

fn automatic_into(ty: &Type) -> bool {
    let Type::Path(path) = ty else { return false };
    let Some(segment) = path.path.segments.last() else { return false };
    let PathArguments::AngleBracketed(args) = &segment.arguments else {
        return segment.ident == "String" && segment.arguments.is_none();
    };
    if !matches!(args.args.first(), Some(GenericArgument::Lifetime(_))) {
        return false;
    }
    match (args.args.len(), args.args.last()) {
        (1, _) => segment.ident == "Slot",
        (2, Some(GenericArgument::Type(inner))) => {
            segment.ident == "Cow" && is_named_type(inner, "str")
        }
        _ => false,
    }
}

fn value_setter(ty: &Type, explicit: Conversion) -> Setter {
    let (cardinality, value_type) = match option_inner(ty) {
        Some(inner) => (Cardinality::Optional, inner),
        None => (Cardinality::Required, ty),
    };
    let conversion = if automatic_into(value_type) { Conversion::Into } else { explicit };
    let arg_ty = match conversion {
        Conversion::Into => quote!(impl ::core::convert::Into<#value_type>),
        Conversion::Direct => quote!(#value_type),
    };
    Setter::Value(ValueSpec { arg_ty, cardinality, conversion })
}

struct RawField<'a> {
    name: Ident,
    attrs: &'a mut Vec<Attribute>,
    ty: &'a Type,
    lifetime_policy: LifetimePolicy,
}

fn build_prop(params: &mut Parameters, index: usize, field: RawField<'_>) -> Result<Prop> {
    let RawField { name, attrs, ty, lifetime_policy } = field;
    let options = attrs
        .iter()
        .filter(|attr| attr.path().is_ident("prop"))
        .try_fold(Options::default(), Options::parse)?;
    let special = special_setter(&name, ty, lifetime_policy)?;
    if special.is_some() && options.into == Conversion::Into {
        return Err(Error::new(
            ty.span(),
            "`#[prop(into)]` applies to plain and `Option<_>` props",
        ));
    }
    let mut prop_type = std::borrow::Cow::Borrowed(ty);
    if let (Some(Setter::BorrowedAttrs), Type::Reference(reference)) = (&special, ty) {
        // The builder owns the collection until the render call.
        prop_type = std::borrow::Cow::Borrowed(reference.elem.as_ref());
    } else if lifetime_policy == LifetimePolicy::Rewrite
        && !matches!(special, Some(Setter::Class(ClassBorrow::Borrowed | ClassBorrow::Owned)))
    {
        params.visit_type_mut(prop_type.to_mut());
    }
    let setter = special.unwrap_or_else(|| value_setter(&prop_type, options.into));
    let (value_type, storage) = storage(index, &prop_type, &setter, options.default);
    let docs = attrs.extract_if(.., |attr| attr.path().is_ident("doc")).collect();
    attrs.retain(|attr| !attr.path().is_ident("prop"));
    Ok(Prop { name, docs, value_type, setter, storage })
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
    let field = RawField {
        name,
        attrs: &mut typed.attrs,
        ty: &typed.ty,
        lifetime_policy: LifetimePolicy::Rewrite,
    };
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
    let raw = RawField {
        name,
        attrs: &mut field.attrs,
        ty: &field.ty,
        lifetime_policy: LifetimePolicy::Keep,
    };
    build_prop(params, index, raw)
}

fn storage(
    index: usize,
    ty: &Type,
    setter: &Setter,
    default: Option<TokenStream>,
) -> (TokenStream, Storage) {
    let (value_type, initial) = match (setter, default) {
        // Value dispatch infers `Option<String>` for `None` and `Default::default()`.
        // Autoref keeps existing defaults of type `Option<&str>` without accepting arbitrary `Into<String>`.
        (Setter::Class(ClassBorrow::Owned), Some(expr)) => (
            quote!(::std::string::String),
            quote!({
                let class: ::core::option::Option<_> = #expr;
                {
                    use ::std::{option::Option, string::String};
                    trait __SofiClassDefault {
                        fn __sofi_class_default(self) -> String;
                    }
                    impl __SofiClassDefault for Option<String> {
                        fn __sofi_class_default(self) -> String {
                            self.unwrap_or_default()
                        }
                    }
                    impl __SofiClassDefault for &Option<&str> {
                        fn __sofi_class_default(self) -> String {
                            String::from(self.unwrap_or_default())
                        }
                    }
                    impl<T: ::core::ops::Deref<Target = str>> __SofiClassDefault for &Option<&T> {
                        fn __sofi_class_default(self) -> String {
                            self.map(|text| String::from(&**text)).unwrap_or_default()
                        }
                    }
                    class.__sofi_class_default()
                }
            }),
        ),
        (Setter::Class(ClassBorrow::Borrowed), Some(expr)) => (
            quote!(::std::string::String),
            quote!({
                let class: ::core::option::Option<&str> = #expr;
                ::std::string::String::from(class.unwrap_or_default())
            }),
        ),
        (Setter::Class(ClassBorrow::Borrowed | ClassBorrow::Owned), None) => {
            (quote!(::std::string::String), quote!(::std::string::String::new()))
        }
        (Setter::Value(ValueSpec { cardinality: Cardinality::Required, .. }), None) => {
            let state = format_ident!("__S{index}");
            return (quote!(#ty), Storage::Required(state));
        }
        (_, explicit) => {
            (quote!(#ty), explicit.unwrap_or_else(|| quote!(::core::default::Default::default())))
        }
    };
    (value_type, Storage::Defaulted(format_ident!("__D{index}"), initial))
}

fn generated_helpers(prop: &Prop) -> Vec<String> {
    match &prop.setter {
        Setter::Class(ClassBorrow::Borrowed | ClassBorrow::Owned) => {
            vec![String::from("class_if"), String::from("class_opt")]
        }
        Setter::Flag => vec![local::flag_helper(&prop.name).to_string()],
        Setter::Value(ValueSpec { cardinality: Cardinality::Optional, .. }) => {
            vec![local::optional_helper(&prop.name).to_string()]
        }
        Setter::Children
        | Setter::ForwardAttrs
        | Setter::BorrowedAttrs
        | Setter::Value(ValueSpec { cardinality: Cardinality::Required, .. }) => Vec::new(),
    }
}

pub(in crate::component) fn collisions(props: &[Prop]) -> impl Iterator<Item = Error> {
    props.iter().flat_map(generated_helpers).filter_map(|helper| {
        let conflict =
            props.iter().find(|other| other.name.to_string().trim_start_matches("r#") == helper)?;
        Some(Error::new(conflict.name.span(), format!("prop conflicts with generated `{helper}`")))
    })
}

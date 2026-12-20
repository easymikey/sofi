//! `#[component]`: turn a plain function into a local `maud::Render` builder.
//!
//! The builder is a typestate: every required prop adds a marker parameter that
//! starts `Unset` and becomes `Set` once the prop is given, and `Render` is only
//! implemented when every marker is `Set`.
use proc_macro2::{Span, TokenStream};
use quote::{format_ident, quote};
use syn::{
    Attribute, Error, FnArg, GenericArgument, Ident, ItemFn, Lifetime, Meta, Pat, PatType,
    PathArguments, Result, ReturnType, Token, Type, TypeReference, Visibility, parse_quote, parse2,
    punctuated::Punctuated,
    spanned::Spanned,
    visit_mut::{self, VisitMut},
};

/// `notice_box` -> `NoticeBox`.
fn pascal_case(name: &str) -> String {
    super::local::pascal_case(name.trim_start_matches("r#"), '_')
}

/// Gives every elided reference the struct's single `'a` lifetime.
struct Lifetimes {
    found: bool,
}

impl VisitMut for Lifetimes {
    fn visit_type_reference_mut(&mut self, i: &mut TypeReference) {
        self.found |= i.lifetime.is_none();
        i.lifetime.get_or_insert_with(|| Lifetime::new("'a", Span::call_site()));
        visit_mut::visit_type_reference_mut(self, i);
    }
}

/// `Option<T>` -> `T`.
fn option_inner(ty: &Type) -> Option<&Type> {
    let Type::Path(path) = ty else { return None };
    let segment = path.path.segments.last().filter(|segment| segment.ident == "Option")?;
    let PathArguments::AngleBracketed(args) = &segment.arguments else { return None };
    let GenericArgument::Type(inner) = args.args.first()? else { return None };
    Some(inner)
}

fn is_last_segment(ty: &Type, name: &str) -> bool {
    matches!(ty, Type::Path(path) if path.path.segments.last().is_some_and(|segment| segment.ident == name))
}

fn is_str_ref(ty: &Type) -> bool {
    matches!(ty, Type::Reference(reference) if reference.mutability.is_none() && is_last_segment(&reference.elem, "str"))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Children,
    Flag,
    /// `class: Option<&str>`: appended, space-joined.
    Class,
    /// `attrs: Attrs`: collects the forwarded raw attributes.
    Attrs,
    /// `Option<T>`: the setter takes `T`.
    Optional,
    Plain,
}

struct Prop {
    name: Ident,
    kind: Kind,
    /// The struct field type, with `'a` filled in.
    field: Type,
    /// What the setter takes.
    arg: Type,
    /// Must be set before the component renders; stored as `Option<field>`.
    required: bool,
    /// Initial value of an optional prop.
    default: TokenStream,
    /// The setter takes `impl Into<arg>`.
    into: bool,
}

/// What `#[prop(..)]` says about one argument.
#[derive(Default)]
struct PropAttrs {
    default: Option<TokenStream>,
    into: bool,
}

/// `#[prop(default)]`, `#[prop(default = expr)]` and `#[prop(into)]`.
fn prop_attrs(attrs: &[Attribute]) -> Result<PropAttrs> {
    attrs.iter().filter(|attr| attr.path().is_ident("prop")).try_fold(
        PropAttrs::default(),
        |props, attr| {
            attr.parse_args_with(Punctuated::<Meta, Token![,]>::parse_terminated)?
                .into_iter()
                .try_fold(props, parse_key)
        },
    )
}

fn parse_key(props: PropAttrs, meta: Meta) -> Result<PropAttrs> {
    let default = match meta {
        Meta::Path(path) if path.is_ident("into") => return Ok(PropAttrs { into: true, ..props }),
        Meta::Path(path) if path.is_ident("default") => quote!(::core::default::Default::default()),
        Meta::NameValue(pair) if pair.path.is_ident("default") => {
            let value = pair.value;
            quote!(#value)
        }
        other @ (Meta::Path(_) | Meta::List(_) | Meta::NameValue(_)) => {
            return Err(Error::new_spanned(
                other,
                "unknown `#[prop(..)]` key; expected `default`, `default = <expr>` or `into`",
            ));
        }
    };
    Ok(PropAttrs { default: Some(default), ..props })
}

fn arg_name(arg: &PatType) -> Result<Ident> {
    let message = "#[component] arguments must be plain identifiers, not patterns";
    let Pat::Ident(pat) = &*arg.pat else {
        return Err(Error::new(arg.pat.span(), message));
    };
    if pat.by_ref.is_some() || pat.subpat.is_some() {
        return Err(Error::new(pat.span(), message));
    }
    Ok(pat.ident.clone())
}

fn children_kind(written: &Type) -> Result<Kind> {
    if is_last_segment(written, "Markup") {
        return Ok(Kind::Children);
    }
    Err(Error::new(written.span(), "`children` must have type `maud::Markup`"))
}

fn classify(name: &Ident, written: &Type) -> Result<Kind> {
    if name == "children" {
        return children_kind(written);
    }
    if name == "attrs" {
        return Ok(Kind::Attrs);
    }
    if is_last_segment(written, "bool") {
        return Ok(Kind::Flag);
    }
    if name == "class" && option_inner(written).is_some_and(is_str_ref) {
        return Ok(Kind::Class);
    }
    Ok(if option_inner(written).is_some() { Kind::Optional } else { Kind::Plain })
}

fn initial_value(kind: Kind, explicit: Option<TokenStream>) -> TokenStream {
    match kind {
        Kind::Children => quote!(::maud::PreEscaped(::std::string::String::new())),
        Kind::Class => quote!(::std::string::String::new()),
        Kind::Attrs | Kind::Flag | Kind::Optional | Kind::Plain => {
            explicit.unwrap_or_else(|| quote!(::core::default::Default::default()))
        }
    }
}

/// The type a setter takes: `T` of `Option<T>`, wrapped in `impl Into<_>` for `#[prop(into)]`.
fn setter_type(field: &Type, kind: Kind, into: bool) -> Type {
    let arg = option_inner(field).filter(|_| kind == Kind::Optional).unwrap_or(field);
    if into { parse_quote!(impl ::core::convert::Into<#arg>) } else { arg.clone() }
}

fn prop(arg: &FnArg, lifetimes: &mut Lifetimes) -> Result<Prop> {
    let FnArg::Typed(typed) = arg else {
        return Err(Error::new(arg.span(), "#[component] functions cannot take `self`"));
    };
    let name = arg_name(typed)?;
    let written = (*typed.ty).clone();
    let kind = classify(&name, &written)?;
    let PropAttrs { default: explicit, into } = prop_attrs(&typed.attrs)?;
    if into && !matches!(kind, Kind::Optional | Kind::Plain) {
        return Err(Error::new(
            typed.span(),
            "`#[prop(into)]` applies to plain and `Option<_>` props",
        ));
    }
    let mut field = written;
    // `class` is stored as an owned `String`, so its reference needs no lifetime.
    if kind != Kind::Class {
        lifetimes.visit_type_mut(&mut field);
    }
    let setter_arg = setter_type(&field, kind, into);
    let required = kind == Kind::Plain && explicit.is_none();
    Ok(Prop {
        name,
        kind,
        field,
        arg: setter_arg,
        required,
        default: initial_value(kind, explicit),
        into,
    })
}

fn clone_field(name: &Ident) -> TokenStream {
    quote!(::core::clone::Clone::clone(&self.#name))
}

/// `<items..>`, or nothing without items.
fn angle(items: &[TokenStream]) -> TokenStream {
    if items.is_empty() { quote!() } else { quote!(<#(#items),*>) }
}

/// The tokens when the condition holds, nothing otherwise.
fn pick(condition: bool, yes: TokenStream, no: TokenStream) -> TokenStream {
    if condition { yes } else { no }
}

/// The tokens when the condition holds, nothing otherwise.
fn when(condition: bool, tokens: TokenStream) -> TokenStream {
    if condition { tokens } else { quote!() }
}

fn moved_field(other: &Prop) -> TokenStream {
    let field = &other.name;
    quote!(#field: self.#field)
}

fn check(item: &ItemFn) -> Result<()> {
    let sig = &item.sig;
    if sig.asyncness.is_some() {
        return Err(Error::new(sig.asyncness.span(), "#[component] functions cannot be `async`"));
    }
    if sig.constness.is_some() {
        return Err(Error::new(sig.constness.span(), "#[component] functions cannot be `const`"));
    }
    if !sig.generics.params.is_empty() || sig.generics.where_clause.is_some() {
        return Err(Error::new(
            sig.generics.span(),
            "#[component] functions cannot be generic; reference props share one generated lifetime",
        ));
    }
    if let ReturnType::Type(_, ty) = &sig.output
        && is_last_segment(ty, "Markup")
    {
        return Ok(());
    }
    let span = match &sig.output {
        ReturnType::Type(_, ty) => ty.span(),
        ReturnType::Default => sig.ident.span(),
    };
    Err(Error::new(span, "#[component] functions must return `maud::Markup`"))
}

/// Everything the generated items are built from.
struct Plan {
    vis: Visibility,
    fn_name: Ident,
    name: Ident,
    props: Vec<Prop>,
    borrows: bool,
}

impl Plan {
    fn new(item: &ItemFn) -> Result<Self> {
        let mut lifetimes = Lifetimes { found: false };
        let props = item
            .sig
            .inputs
            .iter()
            .map(|arg| prop(arg, &mut lifetimes))
            .collect::<Result<Vec<_>>>()?;
        let fn_name = item.sig.ident.clone();
        let name = format_ident!("{}", pascal_case(&fn_name.to_string()), span = fn_name.span());
        Ok(Self { vis: item.vis.clone(), fn_name, name, props, borrows: lifetimes.found })
    }

    fn required(&self) -> Vec<&Prop> {
        self.props.iter().filter(|prop| prop.required).collect()
    }

    fn markers(&self) -> Vec<Ident> {
        (0..self.required().len()).map(|index| format_ident!("__S{index}")).collect()
    }

    fn unset(&self) -> Ident {
        format_ident!("__{}Unset", self.name)
    }

    fn set(&self) -> Ident {
        format_ident!("__{}Set", self.name)
    }

    fn has(&self, prop: &Prop) -> Ident {
        format_ident!("__{}Has{}", self.name, pascal_case(&prop.name.to_string()))
    }

    /// `<'a, args..>`, or nothing when there is neither a lifetime nor an argument.
    fn generics(&self, args: &[TokenStream]) -> TokenStream {
        let lifetime = self.borrows.then(|| quote!('a));
        let items: Vec<TokenStream> = lifetime.into_iter().chain(args.iter().cloned()).collect();
        angle(&items)
    }

    fn marker_args(&self) -> Vec<TokenStream> {
        self.markers().iter().map(|marker| quote!(#marker)).collect()
    }

    fn state_field(&self) -> TokenStream {
        let markers = self.markers();
        when(!markers.is_empty(), quote!(__state: ::core::marker::PhantomData<(#(#markers,)*)>,))
    }

    fn state_init(&self) -> TokenStream {
        when(!self.required().is_empty(), quote!(__state: ::core::marker::PhantomData,))
    }

    fn declared_generics(&self) -> TokenStream {
        let unset = self.unset();
        let defaults: Vec<TokenStream> =
            self.markers().iter().map(|marker| quote!(#marker = #unset)).collect();
        self.generics(&defaults)
    }

    fn field(prop: &Prop) -> TokenStream {
        let (name, field) = (&prop.name, &prop.field);
        let wrapped = quote!(#name: ::core::option::Option<#field>);
        let plain = quote!(#name: #field);
        match (prop.kind, prop.required) {
            (Kind::Children, _) => quote!(#name: ::maud::Markup),
            (Kind::Class, _) => quote!(#name: ::std::string::String),
            (Kind::Attrs | Kind::Flag | Kind::Optional | Kind::Plain, true) => wrapped,
            (Kind::Attrs | Kind::Flag | Kind::Optional | Kind::Plain, false) => plain,
        }
    }

    fn initial(prop: &Prop) -> TokenStream {
        let (name, default) = (&prop.name, &prop.default);
        pick(prop.required, quote!(#name: ::core::option::Option::None), quote!(#name: #default))
    }

    fn setter(&self, prop: &Prop) -> TokenStream {
        pick(prop.required, self.required_setter(prop), self.optional_setter(prop))
    }

    /// Moves every field into the type with this prop's marker switched to `Set`.
    fn required_setter(&self, prop: &Prop) -> TokenStream {
        let (vis, name, arg, structure, set) =
            (&self.vis, &prop.name, &prop.arg, &self.name, self.set());
        let value = Self::value(prop);
        let position = self.required().iter().position(|other| other.name == prop.name);
        let result: Vec<TokenStream> = self
            .markers()
            .iter()
            .enumerate()
            .map(|(index, marker)| pick(Some(index) == position, quote!(#set), quote!(#marker)))
            .collect();
        let result = self.generics(&result);
        let moved = self.props.iter().filter(|other| other.name != prop.name).map(moved_field);
        quote! {
            #vis fn #name(self, #name: #arg) -> #structure #result {
                #structure {
                    #(#moved,)*
                    #name: ::core::option::Option::Some(#value),
                    __state: ::core::marker::PhantomData,
                }
            }
        }
    }

    /// The setter argument, converted for `#[prop(into)]`.
    fn value(prop: &Prop) -> TokenStream {
        let name = &prop.name;
        pick(prop.into, quote!(::core::convert::Into::into(#name)), quote!(#name))
    }

    fn remaining_fields(&self) -> TokenStream {
        when(self.props.len() > 1, quote!(..self))
    }

    fn optional_setter(&self, prop: &Prop) -> TokenStream {
        let (vis, name) = (&self.vis, &prop.name);
        let rest = self.remaining_fields();
        match prop.kind {
            Kind::Children => quote! {
                #vis fn #name(self, #name: impl ::maud::Render) -> Self {
                    Self { #name: ::maud::Render::render(&#name), #rest }
                }
            },
            Kind::Flag => quote! {
                #vis fn #name(self) -> Self {
                    Self { #name: true, #rest }
                }
            },
            Kind::Attrs => quote!(),
            Kind::Class => Self::class_setters(vis, prop, &rest),
            Kind::Optional | Kind::Plain => Self::value_setter(vis, prop, &rest),
        }
    }

    fn class_setters(vis: &Visibility, prop: &Prop, rest: &TokenStream) -> TokenStream {
        let name = &prop.name;
        let class_if = format_ident!("{}_if", name);
        quote! {
            #vis fn #name(self, #name: &str) -> Self {
                let separator = if self.#name.is_empty() { "" } else { " " };
                Self { #name: self.#name + separator + #name, #rest }
            }
            #vis fn #class_if(self, #name: &str, enabled: bool) -> Self {
                if enabled { self.#name(#name) } else { self }
            }
        }
    }

    /// The setter of a plain or `Option<_>` prop, wrapping the value in `Some` for the latter.
    fn value_setter(vis: &Visibility, prop: &Prop, rest: &TokenStream) -> TokenStream {
        let (name, arg, value) = (&prop.name, &prop.arg, Self::value(prop));
        let field = match (prop.kind, prop.into) {
            (Kind::Optional, _) => quote!(#name: ::core::option::Option::Some(#value)),
            (_, true) => quote!(#name: #value),
            (_, false) => quote!(#name),
        };
        quote! {
            #vis fn #name(self, #name: #arg) -> Self {
                Self { #field, #rest }
            }
        }
    }

    fn call_arg(prop: &Prop) -> TokenStream {
        let name = &prop.name;
        let class = quote! {
            if self.#name.is_empty() {
                ::core::option::Option::None
            } else {
                ::core::option::Option::Some(self.#name.as_str())
            }
        };
        let optional = pick(prop.kind == Kind::Class, class, clone_field(name));
        pick(prop.required, quote!(#name), optional)
    }

    /// Required props are `Some` whenever the marker bounds hold; the `else` is unreachable.
    fn unwrap_required(prop: &Prop) -> TokenStream {
        let name = &prop.name;
        quote! {
            let ::core::option::Option::Some(#name) = ::core::clone::Clone::clone(&self.#name) else {
                return ::maud::PreEscaped(::std::string::String::new());
            };
        }
    }

    /// The hidden trait per required prop that carries the diagnostic.
    fn marker_trait(&self, prop: &Prop) -> TokenStream {
        let (vis, set, has) = (&self.vis, self.set(), self.has(prop));
        let tag = self.fn_name.to_string().replace('_', "-");
        let message = format!("`kit-{tag}` is missing required prop `{}`", prop.name);
        let label = format!("set it with `{}=...`", prop.name);
        quote! {
            #[doc(hidden)]
            #[diagnostic::on_unimplemented(message = #message, label = #label)]
            #vis trait #has {}
            impl #has for #set {}
        }
    }

    /// Marker types, only when some prop is required.
    fn marker_items(&self) -> TokenStream {
        let (vis, unset, set) = (&self.vis, self.unset(), self.set());
        let traits = self.required().into_iter().map(|prop| self.marker_trait(prop));
        quote! {
            #[doc(hidden)]
            #vis struct #unset;
            #[doc(hidden)]
            #vis struct #set;
            #(#traits)*
        }
    }

    fn bound(&self, marker: &Ident, prop: &Prop) -> TokenStream {
        let has = self.has(prop);
        quote!(#marker: #has)
    }

    fn attrs_prop(&self) -> Option<&Prop> {
        self.props.iter().find(|prop| prop.kind == Kind::Attrs)
    }

    fn forwards(&self) -> Ident {
        format_ident!("__{}ForwardsAttrs", self.name)
    }

    /// Without an `attrs` argument, a hidden trait no name satisfies carries the diagnostic.
    fn forwards_trait(&self) -> TokenStream {
        let (vis, forwards) = (&self.vis, self.forwards());
        let tag = self.fn_name.to_string().replace('_', "-");
        let message = format!("`kit-{tag}` does not forward attributes; declare `attrs: Attrs`");
        quote! {
            #[doc(hidden)]
            #[diagnostic::on_unimplemented(message = #message, label = "declare `attrs: Attrs` on the component")]
            #vis trait #forwards {}
        }
    }

    /// `attr`, `attr_optional` and `attr_flag`, real or failing with the diagnostic.
    fn attr_methods(&self) -> TokenStream {
        match self.attrs_prop() {
            Some(prop) => self.real_attr_methods(prop),
            None => self.trap_attr_methods(),
        }
    }

    fn trap_attr_methods(&self) -> TokenStream {
        let (vis, forwards) = (&self.vis, self.forwards());
        quote! {
            #vis fn attr(self, _name: impl #forwards, _value: impl ::core::fmt::Display) -> Self { self }
            #vis fn attr_optional(self, _name: impl #forwards, _value: ::core::option::Option<impl ::core::fmt::Display>) -> Self { self }
            #vis fn attr_flag(self, _name: impl #forwards, _enabled: bool) -> Self { self }
        }
    }

    fn real_attr_methods(&self, prop: &Prop) -> TokenStream {
        let (vis, attrs) = (&self.vis, &prop.name);
        let rest = self.remaining_fields();
        quote! {
            #vis fn attr(self, name: &str, value: impl ::core::fmt::Display) -> Self {
                let value = ::core::option::Option::Some(::std::string::ToString::to_string(&value));
                Self { #attrs: self.#attrs.with(name, value), #rest }
            }
            #vis fn attr_optional(self, name: &str, value: ::core::option::Option<impl ::core::fmt::Display>) -> Self {
                match value {
                    ::core::option::Option::Some(value) => self.attr(name, value),
                    ::core::option::Option::None => self,
                }
            }
            #vis fn attr_flag(self, name: &str, enabled: bool) -> Self {
                if !enabled { return self; }
                Self { #attrs: self.#attrs.with(name, ::core::option::Option::None), #rest }
            }
        }
    }

    fn render_generics(&self) -> TokenStream {
        let markers = self.markers();
        let bounds: Vec<TokenStream> = markers
            .iter()
            .zip(self.required())
            .map(|(marker, prop)| self.bound(marker, prop))
            .collect();
        self.generics(&bounds)
    }

    fn expand(&self, inner: &ItemFn, attrs: &[Attribute]) -> TokenStream {
        let (vis, name, fn_name) = (&self.vis, &self.name, &self.fn_name);
        let args = self.marker_args();
        let (impl_generics, self_args) = (self.generics(&args), self.generics(&args));
        let unset = self.unset();
        let new_args: Vec<TokenStream> = args.iter().map(|_| quote!(#unset)).collect();
        let new_generics = self.generics(&new_args);
        let new_impl = when(self.borrows, quote!(<'a>));
        let render_generics = self.render_generics();
        let render_args = self.generics(&args);
        let doc = format!(
            "Local component built from `{fn_name}`. Required props are checked at build time: it renders only once each is set."
        );
        let marker_items = when(!self.required().is_empty(), self.marker_items());
        let declared = self.declared_generics();
        let fields = self.props.iter().map(Self::field);
        let state = self.state_field();
        let initial = self.props.iter().map(Self::initial);
        let state_init = self.state_init();
        let setters = self.props.iter().map(|prop| self.setter(prop));
        let attr_methods = self.attr_methods();
        let forwards_trait = when(self.attrs_prop().is_none(), self.forwards_trait());
        let unwrap = self.required().into_iter().map(Self::unwrap_required);
        let call_args = self.props.iter().map(Self::call_arg);
        quote! {
            #inner

            #marker_items

            #forwards_trait

            #[doc = #doc]
            #(#attrs)*
            #vis struct #name #declared {
                #(#fields,)*
                #state
            }

            #[allow(dead_code, reason = "generated builder methods may go unused")]
            impl #new_impl #name #new_generics {
                /// A component with every optional prop at its default and every required prop unset.
                #vis fn new() -> Self {
                    Self { #(#initial,)* #state_init }
                }
            }

            #[allow(dead_code, reason = "generated builder methods may go unused")]
            impl #impl_generics #name #self_args {
                #(#setters)*
                #attr_methods
            }

            impl #render_generics ::maud::Render for #name #render_args {
                fn render(&self) -> ::maud::Markup {
                    #(#unwrap)*
                    #fn_name(#(#call_args),*)
                }
            }
        }
    }
}

pub(crate) fn expand(args: &TokenStream, input: TokenStream) -> Result<TokenStream> {
    if !args.is_empty() {
        return Err(Error::new(args.span(), "#[component] takes no arguments"));
    }
    let item: ItemFn = parse2(input)?;
    check(&item)?;
    let plan = Plan::new(&item)?;
    let inputs = item.sig.inputs.into_iter().map(without_prop_attrs).collect();
    let inner = ItemFn {
        attrs: Vec::new(),
        vis: Visibility::Inherited,
        sig: syn::Signature { inputs, ..item.sig },
        ..item
    };
    Ok(plan.expand(&inner, &item.attrs))
}

fn without_prop_attrs(arg: FnArg) -> FnArg {
    let FnArg::Typed(typed) = arg else { return arg };
    let attrs = typed.attrs.into_iter().filter(|attr| !attr.path().is_ident("prop")).collect();
    FnArg::Typed(PatType { attrs, ..typed })
}

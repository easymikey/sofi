//! Local component builders. Each required field starts as `Unset` and stores
//! `Set<T>` after its setter runs. Only a complete builder implements `Render`.
mod prop;

use super::local::{ident, pascal_case};
use proc_macro2::TokenStream;
use prop::{Kind, Parameters, Prop, Setter, named};
use quote::{ToTokens, format_ident, quote};
use syn::{
    Error, FnArg, Ident, ItemFn, PatType, Result, ReturnType, Visibility, parse2, spanned::Spanned,
};

fn check(item: &ItemFn) -> Result<()> {
    let sig = &item.sig;
    if sig.asyncness.is_some() {
        return Err(Error::new(sig.asyncness.span(), "#[component] functions cannot be `async`"));
    }
    if sig.constness.is_some() {
        return Err(Error::new(sig.constness.span(), "#[component] functions cannot be `const`"));
    }
    if !matches!(sig.safety, syn::Safety::Default) || sig.abi.is_some() || sig.variadic.is_some() {
        return Err(Error::new(sig.span(), "#[component] requires a safe Rust function"));
    }
    if !sig.generics.params.is_empty() || sig.generics.where_clause.is_some() {
        return Err(Error::new(
            sig.generics.span(),
            "#[component] functions cannot be generic; reference props share one generated lifetime",
        ));
    }
    if let ReturnType::Type(_, ty) = &sig.output
        && named(ty, "Markup")
    {
        return Ok(());
    }
    Err(Error::new(sig.output.span(), "#[component] functions must return `maud::Markup`"))
}

struct Plan {
    vis: Visibility,
    name: Ident,
    params: Parameters,
    unset: Ident,
    set: Ident,
}

fn plan(item: &ItemFn) -> Result<Plan> {
    let function = &item.sig.ident;
    let name =
        ident(&pascal_case(function.to_string().trim_start_matches("r#"), '_'), function.span())?;
    let mut params = Parameters::default();
    params.props = item
        .sig
        .inputs
        .iter()
        .enumerate()
        .map(|(index, arg)| prop::parse(&mut params, index, arg))
        .collect::<Result<_>>()?;
    params.markers = params.props.iter().filter_map(Prop::marker).cloned().collect();
    if params.props.iter().any(Prop::is_class)
        && let Some(other) = params.props.iter().find(|p| p.name == "class_if")
    {
        return Err(Error::new(other.name.span(), "prop conflicts with generated `class_if`"));
    }
    Ok(Plan {
        vis: item.vis.clone(),
        unset: format_ident!("__{name}Unset"),
        set: format_ident!("__{name}Set"),
        name,
        params,
    })
}

impl Plan {
    fn generics(&self, args: impl Iterator<Item = TokenStream>) -> Option<TokenStream> {
        let lifetime = self.params.borrows.then(|| quote!('a));
        let items: Vec<_> = lifetime.into_iter().chain(args).collect();
        (!items.is_empty()).then(|| quote!(<#(#items),*>))
    }

    fn required_setter(
        &self,
        prop: &Prop,
        marker: &Ident,
        (arg, value): (&TokenStream, &dyn ToTokens),
    ) -> TokenStream {
        let (vis, name, structure, set, field) =
            (&self.vis, &prop.name, &self.name, &self.set, &prop.field);
        let result = self.generics(
            self.params.markers.iter().map(|other| next_state(other, marker, set, field)),
        );
        let moved = self.params.props.iter().map(|p| &p.name).filter(|other| *other != name);
        let lifetime = self.lifetime_init();
        quote! {
            #vis fn #name(self, #name: #arg) -> #structure #result {
                #structure { #(#moved: self.#moved,)* #name: #set(#value), #lifetime }
            }
        }
    }

    fn lifetime_init(&self) -> Option<TokenStream> {
        self.params.borrows.then(|| quote!(__lifetime: ::core::marker::PhantomData,))
    }

    fn remaining(&self) -> Option<TokenStream> {
        (self.params.props.len() > 1 || self.params.borrows).then(|| quote!(..self))
    }

    fn setter(&self, prop: &Prop) -> TokenStream {
        let (vis, name) = (&self.vis, &prop.name);
        let rest = self.remaining();
        match prop.setter() {
            Setter::Children => quote! {
                #vis fn #name(self, #name: impl ::maud::Render) -> Self {
                    Self { #name: ::maud::Render::render(&#name), #rest }
                }
            },
            Setter::Flag => quote! {
                #vis fn #name(self) -> Self { Self { #name: true, #rest } }
            },
            Setter::Attrs => TokenStream::new(),
            Setter::Class => quote! {
                #vis fn class(self, class: &str) -> Self {
                    let separator = if self.class.is_empty() { "" } else { " " };
                    Self { class: self.class + separator + class, #rest }
                }
                #vis fn class_if(self, class: &str, enabled: bool) -> Self {
                    if enabled { self.class(class) } else { self }
                }
            },
            Setter::Value { arg, conversion } => self.value_setter(prop, arg, conversion.as_ref()),
        }
    }

    fn value_setter(
        &self,
        prop: &Prop,
        arg: &TokenStream,
        conversion: Option<&TokenStream>,
    ) -> TokenStream {
        let (vis, name) = (&self.vis, &prop.name);
        let value: &dyn ToTokens = match conversion {
            Some(expr) => expr,
            None => name,
        };
        let initializer = conversion.map(|expr| quote!(: #expr));
        let rest = self.remaining();
        match &prop.kind {
            Kind::Required { marker, .. } => self.required_setter(prop, marker, (arg, value)),
            Kind::Defaulted { .. } => quote! {
                #vis fn #name(self, #name: #arg) -> Self { Self { #name #initializer, #rest } }
            },
        }
    }

    fn required(&self) -> impl Iterator<Item = (&Prop, &Ident)> {
        self.params.props.iter().filter_map(|prop| prop.marker().map(|marker| (prop, marker)))
    }

    fn constraint(&self, marker: &Ident) -> Ident {
        format_ident!("__{}Has{}", self.name, marker.to_string().trim_start_matches('_'))
    }

    fn marker_trait(&self, prop: &Prop, marker: &Ident) -> TokenStream {
        let (vis, set) = (&self.vis, &self.set);
        let has = self.constraint(marker);
        let message = format!("`{}` is missing required prop `{}`", self.name, prop.name);
        let label = format!("set it with `{}=...`", prop.name);
        quote! {
            #[doc(hidden)]
            #[diagnostic::on_unimplemented(message = #message, label = #label)]
            #vis trait #has<T> { fn get(&self) -> &T; }
            impl<T> #has<T> for #set<T> { fn get(&self) -> &T { &self.0 } }
        }
    }

    fn marker_items(&self) -> TokenStream {
        let (vis, unset, set) = (&self.vis, &self.unset, &self.set);
        let traits = self.required().map(|(prop, marker)| self.marker_trait(prop, marker));
        quote! {
            #[doc(hidden)] #vis struct #unset;
            #[doc(hidden)] #vis struct #set<T>(T);
            #(#traits)*
        }
    }

    fn no_forwarding(&self) -> (TokenStream, TokenStream) {
        let vis = &self.vis;
        let forwards = format_ident!("__{}ForwardsAttrs", self.name);
        let message =
            format!("`{}` does not forward attributes; declare `attrs: Attrs`", self.name);
        let diagnostic = quote! {
            #[doc(hidden)]
            #[diagnostic::on_unimplemented(message = #message, label = "declare `attrs: Attrs` on the component")]
            #vis trait #forwards {}
        };
        let methods = quote! {
            #vis fn attr(self, _name: impl #forwards, _value: impl ::core::fmt::Display) -> Self { self }
            #vis fn attr_optional(self, _name: impl #forwards, _value: ::core::option::Option<impl ::core::fmt::Display>) -> Self { self }
            #vis fn attr_flag(self, _name: impl #forwards, _enabled: bool) -> Self { self }
        };
        (diagnostic, methods)
    }

    fn forwarding(&self) -> TokenStream {
        let vis = &self.vis;
        let rest = self.remaining();
        quote! {
            #vis fn attr(self, name: &str, value: impl ::core::fmt::Display) -> Self {
                let value = ::core::option::Option::Some(::std::string::ToString::to_string(&value));
                Self { attrs: self.attrs.with(name, value), #rest }
            }
            #vis fn attr_optional(self, name: &str, value: ::core::option::Option<impl ::core::fmt::Display>) -> Self {
                match value {
                    ::core::option::Option::Some(value) => self.attr(name, value),
                    ::core::option::Option::None => self,
                }
            }
            #vis fn attr_flag(self, name: &str, enabled: bool) -> Self {
                if !enabled { return self; }
                Self { attrs: self.attrs.with(name, ::core::option::Option::None), #rest }
            }
        }
    }

    fn bound(&self, prop: &Prop, marker: &Ident) -> TokenStream {
        let has = self.constraint(marker);
        let field = &prop.field;
        quote!(#marker: #has<#field>)
    }

    fn expand(&self, inner: &ItemFn) -> TokenStream {
        let (vis, name, fn_name, unset) = (&self.vis, &self.name, &inner.sig.ident, &self.unset);
        let Parameters { props, markers, borrows } = &self.params;
        let declared = self.generics(markers.iter().map(|m| quote!(#m = #unset)));
        let args = self.generics(markers.iter().map(|m| quote!(#m)));
        let new_impl = borrows.then(|| quote!(<'a>));
        let new_args = self.generics(markers.iter().map(|_| quote!(#unset)));
        let render = self.generics(self.required().map(|(prop, marker)| self.bound(prop, marker)));
        let doc = format!(
            "Local component built from `{fn_name}`. Rendering requires every mandatory prop."
        );
        let docs = inner.attrs.iter().filter(|attr| attr.path().is_ident("doc"));
        let marker_items = (!markers.is_empty()).then(|| self.marker_items());
        let fields = props.iter().map(Prop::declaration);
        let lifetime = borrows.then(|| quote!(__lifetime: ::core::marker::PhantomData<&'a ()>,));
        let initial = props.iter().map(|prop| prop.initial(unset));
        let lifetime_init = self.lifetime_init();
        let setters = props.iter().map(|prop| self.setter(prop));
        let (diagnostic, methods) = attr_methods(self);
        let call_args = props.iter().map(|prop| call_arg(self, prop));
        quote! {
            #inner
            #marker_items
            #diagnostic
            #[doc = #doc]
            #(#docs)*
            #vis struct #name #declared { #(#fields,)* #lifetime }
            #[allow(dead_code, reason = "generated builder methods may go unused")]
            impl #new_impl #name #new_args {
                /// A component with every optional prop at its default and every required prop unset.
                #vis fn new() -> Self { Self { #(#initial,)* #lifetime_init } }
            }
            #[allow(dead_code, reason = "generated builder methods may go unused")]
            impl #args #name #args { #(#setters)* #methods }
            impl #render ::maud::Render for #name #args {
                fn render(&self) -> ::maud::Markup { #fn_name(#(#call_args),*) }
            }
        }
    }
}

fn attr_methods(plan: &Plan) -> (TokenStream, TokenStream) {
    if plan.params.props.iter().any(|prop| matches!(prop.setter(), Setter::Attrs)) {
        (TokenStream::new(), plan.forwarding())
    } else {
        plan.no_forwarding()
    }
}

fn next_state(other: &Ident, marker: &Ident, set: &Ident, field: &TokenStream) -> TokenStream {
    if other == marker { quote!(#set<#field>) } else { quote!(#other) }
}

fn call_arg(plan: &Plan, prop: &Prop) -> TokenStream {
    let name = &prop.name;
    match &prop.kind {
        Kind::Required { marker, .. } => {
            let has = plan.constraint(marker);
            quote!(::core::clone::Clone::clone(#has::get(&self.#name)))
        }
        Kind::Defaulted { setter: Setter::Class, .. } => {
            quote!((!self.#name.is_empty()).then_some(self.#name.as_str()))
        }
        Kind::Defaulted { .. } => quote!(::core::clone::Clone::clone(&self.#name)),
    }
}

impl Prop {
    fn marker(&self) -> Option<&Ident> {
        match &self.kind {
            Kind::Required { marker, .. } => Some(marker),
            Kind::Defaulted { .. } => None,
        }
    }

    fn setter(&self) -> &Setter {
        match &self.kind {
            Kind::Required { setter, .. } | Kind::Defaulted { setter, .. } => setter,
        }
    }

    fn is_class(&self) -> bool {
        matches!(self.setter(), Setter::Class)
    }

    fn declaration(&self) -> TokenStream {
        let (name, field) = (&self.name, &self.field);
        match &self.kind {
            Kind::Required { marker, .. } => quote!(#name: #marker),
            Kind::Defaulted { .. } => quote!(#name: #field),
        }
    }

    fn initial(&self, unset: &Ident) -> TokenStream {
        let name = &self.name;
        match &self.kind {
            Kind::Required { .. } => quote!(#name: #unset),
            Kind::Defaulted { initial, .. } => quote!(#name: #initial),
        }
    }
}

pub(crate) fn expand(args: &TokenStream, input: TokenStream) -> Result<TokenStream> {
    if !args.is_empty() {
        return Err(Error::new(args.span(), "#[component] takes no arguments"));
    }
    let item: ItemFn = parse2(input)?;
    check(&item)?;
    let plan = plan(&item)?;
    let inputs = item.sig.inputs.into_iter().map(without_prop_attrs).collect();
    let inner =
        ItemFn { vis: Visibility::Inherited, sig: syn::Signature { inputs, ..item.sig }, ..item };
    Ok(plan.expand(&inner))
}

fn without_prop_attrs(arg: FnArg) -> FnArg {
    let FnArg::Typed(typed) = arg else { return arg };
    let attrs = typed.attrs.into_iter().filter(|attr| !attr.path().is_ident("prop")).collect();
    FnArg::Typed(PatType { attrs, ..typed })
}

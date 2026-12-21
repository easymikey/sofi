//! Local component builders. Each required field starts as `Unset` and stores
//! `Set<T>` after its setter runs. Only a complete builder implements `Render`.
mod prop;

use crate::local::{ident, pascal_case};
use proc_macro2::TokenStream;
use prop::{ComponentProps, Prop, PropStorage, Setter, is_named_type};
use quote::{ToTokens, format_ident, quote};
use syn::{Error, Ident, ItemFn, Result, ReturnType, Visibility, parse2, spanned::Spanned};

fn validate_signature(render_fn: &ItemFn) -> Result<()> {
    let sig = &render_fn.sig;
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
        && is_named_type(ty, "Markup")
    {
        return Ok(());
    }
    Err(Error::new(sig.output.span(), "#[component] functions must return `maud::Markup`"))
}

struct ComponentExpansion {
    vis: Visibility,
    builder: Ident,
    params: ComponentProps,
    unset: Ident,
    set: Ident,
}

fn prepare_expansion(render_fn: &mut ItemFn) -> Result<ComponentExpansion> {
    let fn_name = &render_fn.sig.ident;
    let builder =
        ident(&pascal_case(fn_name.to_string().trim_start_matches("r#"), '_'), fn_name.span())?;
    let mut params = ComponentProps::default();
    params.props = render_fn
        .sig
        .inputs
        .iter_mut()
        .enumerate()
        .map(|(index, arg)| prop::parse(&mut params, index, arg))
        .collect::<Result<_>>()?;
    params.state_params = params.props.iter().filter_map(Prop::state_param).cloned().collect();
    if params.props.iter().any(Prop::is_class)
        && let Some(conflict) = params.props.iter().find(|prop| prop.name == "class_if")
    {
        return Err(Error::new(conflict.name.span(), "prop conflicts with generated `class_if`"));
    }
    Ok(ComponentExpansion {
        vis: core::mem::replace(&mut render_fn.vis, Visibility::Inherited),
        unset: format_ident!("__{builder}Unset"),
        set: format_ident!("__{builder}Set"),
        builder,
        params,
    })
}

impl ComponentExpansion {
    fn generics(&self, states: impl Iterator<Item = TokenStream>) -> Option<TokenStream> {
        let lifetime = self.params.needs_lifetime.then(|| quote!('a));
        let mut items = lifetime.into_iter().chain(states).peekable();
        items.peek()?;
        Some(quote!(<#(#items),*>))
    }

    fn required_setter(
        &self,
        prop: &Prop,
        state_param: &Ident,
        (arg_ty, value): (&TokenStream, &dyn ToTokens),
    ) -> TokenStream {
        let (vis, name, builder, set) = (&self.vis, &prop.name, &self.builder, &self.set);
        let return_args = self.generics(
            self.params
                .state_params
                .iter()
                .map(|param| state_after_setter(param, state_param, set, &prop.value_type)),
        );
        let other_fields =
            self.params.props.iter().map(|other| &other.name).filter(|field| *field != name);
        let lifetime = self.lifetime_init();
        quote! {
            #vis fn #name(self, #name: #arg_ty) -> #builder #return_args {
                #builder { #(#other_fields: self.#other_fields,)* #name: #set(#value), #lifetime }
            }
        }
    }

    fn lifetime_init(&self) -> Option<TokenStream> {
        self.params.needs_lifetime.then(|| quote!(__lifetime: ::core::marker::PhantomData,))
    }

    fn struct_update(&self) -> Option<TokenStream> {
        (self.params.props.len() > 1 || self.params.needs_lifetime).then(|| quote!(..self))
    }

    fn setter(&self, prop: &Prop) -> TokenStream {
        let (vis, name) = (&self.vis, &prop.name);
        let rest = self.struct_update();
        match prop.setter() {
            Setter::Children => quote! {
                #vis fn #name(self, #name: impl ::maud::Render) -> Self {
                    Self { #name: ::maud::Render::render(&#name), #rest }
                }
            },
            Setter::Flag => quote! {
                #vis fn #name(self) -> Self { Self { #name: true, #rest } }
            },
            Setter::ForwardAttrs => TokenStream::new(),
            Setter::Class => quote! {
                #vis fn class(self, class: &str) -> Self {
                    let separator = if self.class.is_empty() { "" } else { " " };
                    Self { class: self.class + separator + class, #rest }
                }
                #vis fn class_if(self, class: &str, enabled: bool) -> Self {
                    if enabled { self.class(class) } else { self }
                }
            },
            Setter::Value { arg_ty, convert } => self.value_setter(prop, arg_ty, convert.as_ref()),
        }
    }

    fn value_setter(
        &self,
        prop: &Prop,
        arg_ty: &TokenStream,
        conversion: Option<&TokenStream>,
    ) -> TokenStream {
        let (vis, name) = (&self.vis, &prop.name);
        let value: &dyn ToTokens = match conversion {
            Some(expr) => expr,
            None => name,
        };
        let assignment = (arg_ty, value);
        let initializer = conversion.map(|expr| quote!(: #expr));
        let rest = self.struct_update();
        match &prop.storage {
            PropStorage::Required { state, .. } => self.required_setter(prop, state, assignment),
            PropStorage::Defaulted { .. } => quote! {
                #vis fn #name(self, #name: #arg_ty) -> Self { Self { #name #initializer, #rest } }
            },
        }
    }

    fn required_props(&self) -> impl Iterator<Item = (&Prop, &Ident)> {
        self.params.props.iter().filter_map(|prop| prop.state_param().map(|param| (prop, param)))
    }

    fn presence_trait_name(&self, state_param: &Ident) -> Ident {
        format_ident!("__{}Has{}", self.builder, state_param.to_string().trim_start_matches('_'))
    }

    fn presence_trait(&self, prop: &Prop, state_param: &Ident) -> TokenStream {
        let (vis, set) = (&self.vis, &self.set);
        let has = self.presence_trait_name(state_param);
        let message = format!("`{}` is missing required prop `{}`", self.builder, prop.name);
        let label = format!("set it with `{}=...`", prop.name);
        quote! {
            #[doc(hidden)]
            #[diagnostic::on_unimplemented(message = #message, label = #label)]
            #vis trait #has<T> { fn get(&self) -> &T; }
            impl<T> #has<T> for #set<T> { fn get(&self) -> &T { &self.0 } }
        }
    }

    fn prop_state_items(&self) -> TokenStream {
        let (vis, unset, set) = (&self.vis, &self.unset, &self.set);
        let traits = self.required_props().map(|(prop, param)| self.presence_trait(prop, param));
        quote! {
            #[doc(hidden)] #vis struct #unset;
            #[doc(hidden)] #vis struct #set<T>(T);
            #(#traits)*
        }
    }

    fn unsupported_forwarding(&self) -> (TokenStream, TokenStream) {
        let vis = &self.vis;
        let forwards = format_ident!("__{}ForwardsAttrs", self.builder);
        let message =
            format!("`{}` does not forward attributes; declare `attrs: Attrs`", self.builder);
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

    fn forwarding_methods(&self) -> TokenStream {
        let vis = &self.vis;
        let rest = self.struct_update();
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

    fn render_bound(&self, prop: &Prop, state_param: &Ident) -> TokenStream {
        let has = self.presence_trait_name(state_param);
        let value_type = &prop.value_type;
        quote!(#state_param: #has<#value_type>)
    }

    fn expand(&self, render_fn: &ItemFn) -> TokenStream {
        let (vis, builder, fn_name, unset) =
            (&self.vis, &self.builder, &render_fn.sig.ident, &self.unset);
        let ComponentProps { props, state_params, needs_lifetime } = &self.params;
        let builder_params =
            self.generics(state_params.iter().map(|param| quote!(#param = #unset)));
        let builder_args = self.generics(state_params.iter().map(|param| quote!(#param)));
        let constructor_params = needs_lifetime.then(|| quote!(<'a>));
        let unset_args = self.generics(state_params.iter().map(|_| quote!(#unset)));
        let render_bounds = self
            .generics(self.required_props().map(|(prop, param)| self.render_bound(prop, param)));
        let doc = format!(
            "Local component built from `{fn_name}`. Rendering requires every mandatory prop."
        );
        let docs = render_fn.attrs.iter().filter(|attr| attr.path().is_ident("doc"));
        let state_items = (!state_params.is_empty()).then(|| self.prop_state_items());
        let fields = props.iter().map(Prop::declaration);
        let lifetime =
            needs_lifetime.then(|| quote!(__lifetime: ::core::marker::PhantomData<&'a ()>,));
        let initial = props.iter().map(|prop| prop.initial(unset));
        let lifetime_init = self.lifetime_init();
        let setters = props.iter().map(|prop| self.setter(prop));
        let (forwarding_diagnostic, attr_methods) = attribute_forwarding(self);
        let render_args = props.iter().map(|prop| render_argument(self, prop));
        quote! {
            #render_fn
            #state_items
            #forwarding_diagnostic
            #[doc = #doc]
            #(#docs)*
            #[must_use = "render the component to produce markup"]
            #vis struct #builder #builder_params { #(#fields,)* #lifetime }
            #[allow(dead_code, reason = "generated builder methods may go unused")]
            impl #constructor_params #builder #unset_args {
                /// A component with every optional prop at its default and every required prop unset.
                #vis fn new() -> Self { Self { #(#initial,)* #lifetime_init } }
            }
            #[allow(dead_code, reason = "generated builder methods may go unused")]
            impl #builder_args #builder #builder_args { #(#setters)* #attr_methods }
            impl #render_bounds ::maud::Render for #builder #builder_args {
                fn render(&self) -> ::maud::Markup { #fn_name(#(#render_args),*) }
            }
        }
    }
}

fn attribute_forwarding(expansion: &ComponentExpansion) -> (TokenStream, TokenStream) {
    if expansion.params.props.iter().any(|prop| matches!(prop.setter(), Setter::ForwardAttrs)) {
        (TokenStream::new(), expansion.forwarding_methods())
    } else {
        expansion.unsupported_forwarding()
    }
}

fn state_after_setter(
    param: &Ident,
    updated: &Ident,
    set: &Ident,
    value_type: &TokenStream,
) -> TokenStream {
    if param == updated { quote!(#set<#value_type>) } else { quote!(#param) }
}

fn render_argument(expansion: &ComponentExpansion, prop: &Prop) -> TokenStream {
    let name = &prop.name;
    match &prop.storage {
        PropStorage::Required { state, .. } => {
            let has = expansion.presence_trait_name(state);
            quote!(::core::clone::Clone::clone(#has::get(&self.#name)))
        }
        PropStorage::Defaulted { setter: Setter::Class, .. } => {
            quote!((!self.#name.is_empty()).then_some(self.#name.as_str()))
        }
        PropStorage::Defaulted { .. } => quote!(::core::clone::Clone::clone(&self.#name)),
    }
}

impl Prop {
    fn state_param(&self) -> Option<&Ident> {
        match &self.storage {
            PropStorage::Required { state, .. } => Some(state),
            PropStorage::Defaulted { .. } => None,
        }
    }

    fn setter(&self) -> &Setter {
        match &self.storage {
            PropStorage::Required { setter, .. } | PropStorage::Defaulted { setter, .. } => setter,
        }
    }

    fn is_class(&self) -> bool {
        matches!(self.setter(), Setter::Class)
    }

    fn declaration(&self) -> TokenStream {
        let (name, value_type) = (&self.name, &self.value_type);
        match &self.storage {
            PropStorage::Required { state, .. } => quote!(#name: #state),
            PropStorage::Defaulted { .. } => quote!(#name: #value_type),
        }
    }

    fn initial(&self, unset: &Ident) -> TokenStream {
        let name = &self.name;
        match &self.storage {
            PropStorage::Required { .. } => quote!(#name: #unset),
            PropStorage::Defaulted { initial, .. } => quote!(#name: #initial),
        }
    }
}

pub(crate) fn expand(args: &TokenStream, input: TokenStream) -> Result<TokenStream> {
    if !args.is_empty() {
        return Err(Error::new(args.span(), "#[component] takes no arguments"));
    }
    let mut render_fn: ItemFn = parse2(input)?;
    validate_signature(&render_fn)?;
    let expansion = prepare_expansion(&mut render_fn)?;
    Ok(expansion.expand(&render_fn))
}

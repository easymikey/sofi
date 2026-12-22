//! Local component builders and `#[derive(Props)]`. Each required field starts as `Unset` and
//! stores `Set<T>` after its setter runs. Only a complete builder implements `Render`.
mod prop;

use proc_macro2::TokenStream;
use prop::{Parameters, Prop, Setter, Storage, ValueSpec};
use quote::{ToTokens, format_ident, quote};
use syn::{
    Data, DeriveInput, Error, Fields, FnArg, GenericArgument, GenericParam, Ident, ItemFn,
    PathArguments, Result, ReturnType, Type, TypeReference, Visibility, spanned::Spanned,
};

use crate::local;

fn validate_common_signature(render_fn: &ItemFn, allow_single_lifetime: bool) -> Result<()> {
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
    let invalid_generics = sig.generics.where_clause.is_some()
        || sig.generics.params.iter().any(|p| !matches!(p, GenericParam::Lifetime(_)))
        || (!allow_single_lifetime && !sig.generics.params.is_empty())
        || sig.generics.lifetimes().count() > 1;
    if invalid_generics {
        return Err(Error::new(
            sig.generics.span(),
            "#[component] functions cannot be generic; reference props share one generated lifetime",
        ));
    }
    if let ReturnType::Type(_, ty) = &sig.output
        && prop::is_named_type(ty, "Markup")
    {
        return Ok(());
    }
    Err(Error::new(sig.output.span(), "#[component] functions must return `maud::Markup`"))
}

struct Builder {
    vis: Visibility,
    name: Ident,
    display_name: String,
    has_render_fn_field: bool,
    params: Parameters,
    unset: Ident,
    set: Ident,
}

fn prepare_builder(render_fn: &mut ItemFn) -> Result<Builder> {
    let fn_name = &render_fn.sig.ident;
    let builder =
        local::builder_name(fn_name.to_string().trim_start_matches("r#"), '_', fn_name.span())?;
    let mut params = Parameters::default();
    params.props = render_fn
        .sig
        .inputs
        .iter_mut()
        .enumerate()
        .map(|(index, arg)| prop::parse(&mut params, index, arg))
        .collect::<Result<_>>()?;
    params.state_params = params.props.iter().filter_map(Prop::state_param).cloned().collect();
    prop::validate_collisions(&params.props)?;
    let display_name = builder.to_string();
    Ok(Builder {
        vis: core::mem::replace(&mut render_fn.vis, Visibility::Inherited),
        unset: format_ident!("__{builder}Unset"),
        set: format_ident!("__{builder}Set"),
        name: builder,
        display_name,
        has_render_fn_field: false,
        params,
    })
}

impl Builder {
    fn generics(
        &self,
        extra: impl Iterator<Item = TokenStream>,
        states: impl Iterator<Item = TokenStream>,
    ) -> Option<TokenStream> {
        let lifetime = self.params.lifetime_tokens();
        let mut items = lifetime.into_iter().chain(extra).chain(states).peekable();
        items.peek()?;
        Some(quote!(<#(#items),*>))
    }

    fn render_param(&self) -> Option<TokenStream> {
        self.has_render_fn_field.then(|| quote!(__Render))
    }

    fn required_setter(
        &self,
        prop: &Prop,
        state_param: &Ident,
        (arg_ty, value): (&TokenStream, &dyn ToTokens),
    ) -> TokenStream {
        let (vis, name, builder, set) = (&self.vis, &prop.name, &self.name, &self.set);
        let return_args = self.generics(
            self.render_param().into_iter(),
            self.params
                .state_params
                .iter()
                .map(|param| state_after_setter(param, state_param, set, &prop.value_type)),
        );
        let other_fields =
            self.params.props.iter().map(|other| &other.name).filter(|field| *field != name);
        let render_copy = self.has_render_fn_field.then(|| quote!(__render: self.__render,));
        let lifetime = self.lifetime_init();
        quote! {
            #vis fn #name(self, #name: #arg_ty) -> #builder #return_args {
                #builder { #render_copy #(#other_fields: self.#other_fields,)* #name: #set(#value), #lifetime }
            }
        }
    }

    fn lifetime_init(&self) -> Option<TokenStream> {
        self.params.lifetime_tokens().map(|_| quote!(__lifetime: ::core::marker::PhantomData,))
    }

    fn struct_update(&self) -> Option<TokenStream> {
        (self.params.props.len() > 1
            || self.params.lifetime_tokens().is_some()
            || self.has_render_fn_field)
            .then(|| quote!(..self))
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
            Setter::Flag => flag_setter(vis, name, rest.as_ref()),
            Setter::ForwardAttrs => TokenStream::new(),
            Setter::Class { .. } => class_setters(vis, rest.as_ref()),
            Setter::Value(spec) => self.value_setter(prop, spec),
        }
    }

    fn value_setter(&self, prop: &Prop, spec: &ValueSpec) -> TokenStream {
        let (vis, name, arg_ty) = (&self.vis, &prop.name, &spec.arg_ty);
        let value: &dyn ToTokens = match &spec.convert {
            Some(expr) => expr,
            None => name,
        };
        let assignment = (arg_ty, value);
        let initializer = spec.convert.as_ref().map(|expr| quote!(: #expr));
        let rest = self.struct_update();
        let primary = match &prop.storage {
            Storage::Required { state, .. } => self.required_setter(prop, state, assignment),
            Storage::Defaulted { .. } => quote! {
                #vis fn #name(self, #name: #arg_ty) -> Self { Self { #name #initializer, #rest } }
            },
        };
        let opt_setter = self.opt_value_setter(name, spec);
        quote! { #primary #opt_setter }
    }

    fn opt_value_setter(&self, name: &Ident, spec: &ValueSpec) -> Option<TokenStream> {
        spec.is_optional.then_some(())?;
        let (vis, arg_ty) = (&self.vis, &spec.arg_ty);
        let rest = self.struct_update();
        let initializer = spec.into.then(|| quote!(: #name.map(::core::convert::Into::into)));
        let raw = name.to_string();
        let opt_name = format_ident!("{}_opt", raw.trim_start_matches("r#"), span = name.span());
        Some(quote! {
            #vis fn #opt_name(self, #name: ::core::option::Option<#arg_ty>) -> Self {
                Self { #name #initializer, #rest }
            }
        })
    }

    fn required_props(&self) -> impl Iterator<Item = (&Prop, &Ident)> {
        self.params.props.iter().filter_map(|prop| prop.state_param().map(|param| (prop, param)))
    }

    fn presence_trait_name(&self, state_param: &Ident) -> Ident {
        format_ident!("__{}Has{}", self.name, state_param.to_string().trim_start_matches('_'))
    }

    fn presence_trait(&self, prop: &Prop, state_param: &Ident) -> TokenStream {
        let (vis, set) = (&self.vis, &self.set);
        let has = self.presence_trait_name(state_param);
        let message = format!("`{}` is missing required prop `{}`", self.display_name, prop.name);
        let label = format!("set it with `{}=...`", prop.name);
        quote! {
            #[doc(hidden)]
            #[diagnostic::on_unimplemented(message = #message, label = #label)]
            #vis trait #has<T> { fn get(&self) -> &T; }
            impl<T> #has<T> for #set<T> { fn get(&self) -> &T { &self.0 } }
        }
    }

    fn state_items(&self) -> TokenStream {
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
        let forwards = format_ident!("__{}ForwardsAttrs", self.name);
        let message =
            format!("`{}` does not forward attributes; declare `attrs: Attrs`", self.display_name);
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

    fn emit_positional(&self, render_fn: &ItemFn) -> TokenStream {
        let (vis, builder, fn_name, unset) =
            (&self.vis, &self.name, &render_fn.sig.ident, &self.unset);
        let Parameters { props, state_params, .. } = &self.params;
        let lt = self.params.lifetime_tokens();
        let builder_params = self.generics(
            core::iter::empty(),
            state_params.iter().map(|param| quote!(#param = #unset)),
        );
        let builder_args =
            self.generics(core::iter::empty(), state_params.iter().map(|param| quote!(#param)));
        let constructor_params = lt.as_ref().map(|lt| quote!(<#lt>));
        let unset_args =
            self.generics(core::iter::empty(), state_params.iter().map(|_| quote!(#unset)));
        let render_bounds = self.generics(
            core::iter::empty(),
            self.required_props().map(|(prop, param)| self.render_bound(prop, param)),
        );
        let doc = format!(
            "Local component built from `{fn_name}`. Rendering requires every mandatory prop."
        );
        let docs = render_fn.attrs.iter().filter(|attr| attr.path().is_ident("doc"));
        let fn_attrs = render_fn.attrs.iter().filter(|attr| !attr.path().is_ident("doc"));
        let fn_sig = &render_fn.sig;
        let fn_block = &render_fn.block;
        let state_items = (!state_params.is_empty()).then(|| self.state_items());
        let fields = props.iter().map(Prop::declaration);
        let lifetime =
            lt.as_ref().map(|lt| quote!(__lifetime: ::core::marker::PhantomData<&#lt ()>,));
        let initial = props.iter().map(|prop| prop.initial(unset));
        let lifetime_init = self.lifetime_init();
        let setters = props.iter().map(|prop| self.setter(prop));
        let (forwarding_diagnostic, attr_methods) = attribute_forwarding(self);
        let render_args = props.iter().map(|prop| render_argument(self, prop));

        quote! {
            #(#fn_attrs)*
            #[allow(
                clippy::too_many_arguments,
                reason = "component props expand to named builder setters"
            )]
            #fn_sig #fn_block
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

    fn emit_props_derive(&self, struct_ident: &Ident) -> TokenStream {
        let (vis, builder, unset) = (&self.vis, &self.name, &self.unset);
        let Parameters { props, state_params, .. } = &self.params;
        let lt = self.params.lifetime_tokens();
        let builder_params = self.generics(
            core::iter::once(quote!(__Render)),
            state_params.iter().map(|param| quote!(#param = #unset)),
        );
        let builder_args = self.generics(
            core::iter::once(quote!(__Render)),
            state_params.iter().map(|param| quote!(#param)),
        );
        let new_impl_params =
            self.generics(core::iter::once(quote!(__Render)), core::iter::empty());
        let unset_args = self.generics(
            core::iter::once(quote!(__Render)),
            state_params.iter().map(|_| quote!(#unset)),
        );
        let render_bounds = self.generics(
            core::iter::once(quote!(__Render)),
            self.required_props().map(|(prop, param)| self.render_bound(prop, param)),
        );
        let state_items = (!state_params.is_empty()).then(|| self.state_items());
        let fields = props.iter().map(Prop::declaration);
        let lifetime =
            lt.as_ref().map(|lt| quote!(__lifetime: ::core::marker::PhantomData<&#lt ()>,));
        let initial = props.iter().map(|prop| prop.initial(unset));
        let lifetime_init = self.lifetime_init();
        let setters = props.iter().map(|prop| self.setter(prop));
        let (forwarding_diagnostic, attr_methods) = attribute_forwarding(self);

        let has_borrowed_class =
            props.iter().any(|p| matches!(p.setter(), Setter::Class { borrowed: true }));
        let fn_bound = props_fn_bound(struct_ident, lt.as_ref(), has_borrowed_class);
        let render_field_inits = props.iter().map(|prop| render_field_init(self, prop));

        quote! {
            #state_items
            #forwarding_diagnostic
            #[doc(hidden)]
            #[must_use = "render the component to produce markup"]
            #vis struct #builder #builder_params {
                __render: __Render,
                #(#fields,)*
                #lifetime
            }
            #[doc(hidden)]
            #[allow(dead_code, reason = "generated builder methods may go unused")]
            impl #new_impl_params #builder #unset_args {
                #vis fn __new(__render: __Render) -> Self {
                    Self { __render, #(#initial,)* #lifetime_init }
                }
            }
            #[allow(dead_code, reason = "generated builder methods may go unused")]
            impl #builder_args #builder #builder_args { #(#setters)* #attr_methods }
            impl #render_bounds ::maud::Render for #builder #builder_args
            where
                __Render: #fn_bound,
            {
                fn render(&self) -> ::maud::Markup {
                    (self.__render)(#struct_ident { #(#render_field_inits),* })
                }
            }
        }
    }
}

fn flag_setter(vis: &Visibility, name: &Ident, rest: Option<&TokenStream>) -> TokenStream {
    let raw = name.to_string();
    let flag_if = format_ident!("{}_if", raw.trim_start_matches("r#"), span = name.span());
    quote! {
        #vis fn #name(self) -> Self { Self { #name: true, #rest } }
        #vis fn #flag_if(self, enabled: bool) -> Self { Self { #name: enabled, #rest } }
    }
}

fn class_setters(vis: &Visibility, rest: Option<&TokenStream>) -> TokenStream {
    quote! {
        #vis fn class(self, class: &str) -> Self {
            let separator = if self.class.is_empty() { "" } else { " " };
            Self { class: self.class + separator + class, #rest }
        }
        #vis fn class_if(self, class: &str, enabled: bool) -> Self {
            if enabled { self.class(class) } else { self }
        }
        #vis fn class_opt(self, class: ::core::option::Option<&str>) -> Self {
            match class {
                ::core::option::Option::Some(class) => self.class(class),
                ::core::option::Option::None => self,
            }
        }
    }
}

fn props_fn_bound(
    struct_ident: &Ident,
    lt: Option<&TokenStream>,
    borrowed_class: bool,
) -> TokenStream {
    match (lt, borrowed_class) {
        (Some(_), true) => {
            quote!(for<'__sofi> ::core::ops::Fn(#struct_ident<'__sofi>) -> ::maud::Markup)
        }
        (Some(lt), false) => quote!(::core::ops::Fn(#struct_ident<#lt>) -> ::maud::Markup),
        (None, _) => quote!(::core::ops::Fn(#struct_ident) -> ::maud::Markup),
    }
}

fn render_field_init(builder: &Builder, prop: &Prop) -> TokenStream {
    let name = &prop.name;
    let val = render_argument(builder, prop);
    quote!(#name: #val)
}

fn attribute_forwarding(builder: &Builder) -> (TokenStream, TokenStream) {
    if builder.params.props.iter().any(|prop| matches!(prop.setter(), Setter::ForwardAttrs)) {
        (TokenStream::new(), builder.forwarding_methods())
    } else {
        builder.unsupported_forwarding()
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

fn render_argument(builder: &Builder, prop: &Prop) -> TokenStream {
    let name = &prop.name;
    match &prop.storage {
        Storage::Required { state, .. } => {
            let has = builder.presence_trait_name(state);
            quote!(::core::clone::Clone::clone(#has::get(&self.#name)))
        }
        Storage::Defaulted { setter: Setter::Class { borrowed: true }, .. } => {
            quote!((!self.#name.is_empty()).then_some(self.#name.as_str()))
        }
        Storage::Defaulted { setter: Setter::Class { borrowed: false }, .. } => {
            quote!((!self.#name.is_empty()).then_some(::core::clone::Clone::clone(&self.#name)))
        }
        Storage::Defaulted { .. } => quote!(::core::clone::Clone::clone(&self.#name)),
    }
}

impl Prop {
    fn state_param(&self) -> Option<&Ident> {
        match &self.storage {
            Storage::Required { state, .. } => Some(state),
            Storage::Defaulted { .. } => None,
        }
    }

    fn setter(&self) -> &Setter {
        match &self.storage {
            Storage::Required { setter, .. } | Storage::Defaulted { setter, .. } => setter,
        }
    }

    fn declaration(&self) -> TokenStream {
        let (name, value_type) = (&self.name, &self.value_type);
        match &self.storage {
            Storage::Required { state, .. } => quote!(#name: #state),
            Storage::Defaulted { .. } => quote!(#name: #value_type),
        }
    }

    fn initial(&self, unset: &Ident) -> TokenStream {
        let name = &self.name;
        match &self.storage {
            Storage::Required { .. } => quote!(#name: #unset),
            Storage::Defaulted { initial, .. } => quote!(#name: #initial),
        }
    }
}

fn strip_props_attr(input: &mut FnArg) -> bool {
    let FnArg::Typed(typed) = input else { return false };
    let before = typed.attrs.len();
    typed.attrs.retain(|attr| !attr.path().is_ident("props"));
    typed.attrs.len() < before
}

fn uses_props_mode(args: &TokenStream, render_fn: &mut ItemFn) -> Result<bool> {
    let attr_mode = if args.is_empty() {
        false
    } else if let Ok(ident) = syn::parse2::<Ident>(args.clone())
        && ident == "props"
    {
        true
    } else {
        return Err(Error::new(args.span(), "expected `#[component]` or `#[component(props)]`"));
    };
    let param_mode =
        render_fn.sig.inputs.iter_mut().fold(false, |acc, arg| acc | strip_props_attr(arg));
    Ok(attr_mode || param_mode)
}

fn expand_props_component(mut render_fn: ItemFn) -> Result<TokenStream> {
    validate_common_signature(&render_fn, true)?;
    if render_fn.sig.inputs.len() != 1 {
        return Err(Error::new(
            render_fn.sig.inputs.span(),
            "`#[component(props)]` functions must take exactly one `Props` argument",
        ));
    }
    let Some(FnArg::Typed(typed)) = render_fn.sig.inputs.first() else {
        return Err(Error::new(render_fn.sig.span(), "#[component] functions cannot take `self`"));
    };
    if matches!(&*typed.ty, Type::Reference(TypeReference { .. })) {
        return Err(Error::new(
            typed.ty.span(),
            "pass the `Props` struct by value, e.g. `props: MyProps<'_>`",
        ));
    }
    let Type::Path(type_path) = &*typed.ty else {
        return Err(Error::new(typed.ty.span(), "expected a `#[derive(Props)]` struct path"));
    };
    if type_path.qself.is_some() {
        return Err(Error::new(typed.ty.span(), "expected a plain `Props` struct path"));
    }
    let Some(last_seg) = type_path.path.segments.last() else {
        return Err(Error::new(typed.ty.span(), "expected a `Props` struct path"));
    };
    let has_lifetime = match &last_seg.arguments {
        PathArguments::None => false,
        PathArguments::AngleBracketed(angle)
            if angle.args.len() == 1
                && matches!(angle.args.first(), Some(GenericArgument::Lifetime(_))) =>
        {
            true
        }
        PathArguments::AngleBracketed(_) | PathArguments::Parenthesized(_) => {
            return Err(Error::new(
                last_seg.arguments.span(),
                "`Props` struct may take at most one lifetime argument",
            ));
        }
    };

    let mut clean_props_path = type_path.path.clone();
    if let Some(last) = clean_props_path.segments.last_mut() {
        last.arguments = PathArguments::None;
    }
    let mut builder_path = clean_props_path.clone();
    if let Some(last) = builder_path.segments.last_mut() {
        last.ident = format_ident!("__SofiPropsBuilder{}", last.ident, span = last.ident.span());
    }

    let vis = core::mem::replace(&mut render_fn.vis, Visibility::Inherited);
    let fn_name = &render_fn.sig.ident;
    let component_ident =
        local::builder_name(fn_name.to_string().trim_start_matches("r#"), '_', fn_name.span())?;
    let doc =
        format!("Local component built from `{fn_name}`. Rendering requires every mandatory prop.");
    let docs: Vec<_> =
        render_fn.attrs.iter().filter(|attr| attr.path().is_ident("doc")).cloned().collect();
    render_fn.attrs.retain(|attr| !attr.path().is_ident("doc"));

    let fn_has_explicit_lt = render_fn.sig.generics.lifetimes().next().is_some();
    let new_method = match (has_lifetime, fn_has_explicit_lt) {
        (true, false) => quote! {
            /// A component with every optional prop at its default and every required prop unset.
            #vis fn new<'a>() -> #builder_path<'a, for<'__sofi> fn(#clean_props_path<'__sofi>) -> ::maud::Markup> {
                #builder_path::__new(#fn_name)
            }
        },
        (true, true) => quote! {
            /// A component with every optional prop at its default and every required prop unset.
            #vis fn new<'a>() -> #builder_path<'a, fn(#clean_props_path<'a>) -> ::maud::Markup> {
                #builder_path::__new(#fn_name)
            }
        },
        (false, _) => quote! {
            /// A component with every optional prop at its default and every required prop unset.
            #vis fn new() -> #builder_path<fn(#clean_props_path) -> ::maud::Markup> {
                #builder_path::__new(#fn_name)
            }
        },
    };

    Ok(quote! {
        #render_fn
        #[doc = #doc]
        #(#docs)*
        #vis struct #component_ident;
        #[allow(dead_code, reason = "generated builder constructor may go unused")]
        impl #component_ident {
            #new_method
        }
    })
}

pub(crate) fn expand(args: &TokenStream, input: TokenStream) -> Result<TokenStream> {
    let mut render_fn: ItemFn = syn::parse2(input)?;
    if uses_props_mode(args, &mut render_fn)? {
        return expand_props_component(render_fn);
    }
    validate_common_signature(&render_fn, false)?;
    let builder = prepare_builder(&mut render_fn)?;
    Ok(builder.emit_positional(&render_fn))
}

pub(crate) fn expand_props_derive(input: TokenStream) -> Result<TokenStream> {
    let mut derive_input: DeriveInput = syn::parse2(input)?;
    let invalid_generics = derive_input.generics.where_clause.is_some()
        || derive_input.generics.params.iter().any(|p| !matches!(p, GenericParam::Lifetime(_)))
        || derive_input.generics.lifetimes().count() > 1;
    if invalid_generics {
        return Err(Error::new(
            derive_input.generics.span(),
            "#[derive(Props)] supports at most one lifetime parameter and no type or const generics",
        ));
    }
    let Data::Struct(data_struct) = &mut derive_input.data else {
        return Err(Error::new(
            derive_input.ident.span(),
            "#[derive(Props)] requires a struct with named fields",
        ));
    };
    let Fields::Named(named) = &mut data_struct.fields else {
        return Err(Error::new(
            data_struct.fields.span(),
            "#[derive(Props)] requires a struct with named fields",
        ));
    };

    let struct_ident = &derive_input.ident;
    let builder_ident =
        format_ident!("__SofiPropsBuilder{struct_ident}", span = struct_ident.span());
    let raw_name = struct_ident.to_string();
    let display_name =
        raw_name.strip_suffix("Props").filter(|s| !s.is_empty()).unwrap_or(&raw_name).to_owned();

    let mut params = Parameters {
        lifetime: derive_input.generics.lifetimes().next().map(|lt| lt.lifetime.clone()),
        ..Parameters::default()
    };
    params.needs_lifetime = params.lifetime.is_some();
    params.props = named
        .named
        .iter_mut()
        .enumerate()
        .map(|(index, field)| prop::parse_field(&mut params, index, field))
        .collect::<Result<_>>()?;
    params.state_params = params.props.iter().filter_map(Prop::state_param).cloned().collect();
    prop::validate_collisions(&params.props)?;

    let builder = Builder {
        vis: derive_input.vis.clone(),
        unset: format_ident!("__{builder_ident}Unset"),
        set: format_ident!("__{builder_ident}Set"),
        name: builder_ident,
        display_name,
        has_render_fn_field: true,
        params,
    };
    Ok(builder.emit_props_derive(struct_ident))
}

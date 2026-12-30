//! Local component builders and `#[derive(Props)]`. Each required field starts as `Unset` and
//! stores `Set<T>` after its setter runs. Only a complete builder can render.
mod prop;

use proc_macro2::TokenStream;
use prop::{Cardinality, ClassBorrow, Conversion, Parameters, Prop, Setter, Storage, ValueSpec};
use quote::{ToTokens, format_ident, quote};
use syn::{
    Data, DeriveInput, Error, Fields, FnArg, GenericArgument, GenericParam, Ident, ItemFn,
    PathArguments, Result, ReturnType, Type, TypeReference, Visibility, spanned::Spanned,
};

use crate::local;

fn markup_type() -> TokenStream {
    if crate::MAUD_028 { quote!(::maud::Html) } else { quote!(::maud::Markup) }
}

fn render_trait() -> TokenStream {
    if crate::MAUD_028 { quote!(::maud::ToHtml) } else { quote!(::maud::Render) }
}

fn lazy_output(ty: &Type) -> bool {
    let Type::ImplTrait(output) = ty else { return false };
    output.bounds.iter().any(|bound| {
        matches!(bound, syn::TypeParamBound::Trait(t) if t.path.segments.last()
            .is_some_and(|s| s.ident == "ToHtml" || s.ident == "Render"))
    })
}

fn components_path(crate_path: Option<&syn::Path>) -> TokenStream {
    if let Some(path) = crate_path { quote!(#path::components) } else { quote!(::sofi::components) }
}

fn parse_crate_path(pair: &syn::MetaNameValue) -> Result<syn::Path> {
    if let syn::Expr::Path(expr) = &pair.value
        && expr.qself.is_none()
    {
        return Ok(expr.path.clone());
    }
    if let syn::Expr::Lit(syn::ExprLit { lit: syn::Lit::Str(lit), .. }) = &pair.value {
        return lit.parse_with(syn::Path::parse_mod_style);
    }
    Err(Error::new_spanned(&pair.value, "expected a crate path, e.g. `crate = my_sofi`"))
}

fn invalid_generics(generics: &syn::Generics) -> bool {
    generics.where_clause.is_some()
        || generics.params.len() > 1
        || generics.params.iter().any(|p| !matches!(p, GenericParam::Lifetime(_)))
}

fn validate_common_signature(render_fn: &ItemFn) -> Result<()> {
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
    if invalid_generics(&sig.generics) {
        return Err(Error::new(
            sig.generics.span(),
            "#[component] supports at most one lifetime and no type or const generics",
        ));
    }
    if let ReturnType::Type(_, ty) = &sig.output
        && (prop::is_markup(ty) || lazy_output(ty))
    {
        return Ok(());
    }
    Err(Error::new(
        sig.output.span(),
        "#[component] functions must return `Html`, `Markup`, `impl ToHtml` or `impl Render`",
    ))
}

enum Renderer<'a> {
    Function { function: &'a ItemFn, public_name: Ident, components: Option<TokenStream> },
    Props { ident: &'a Ident, components: TokenStream },
}

struct Builder<'a> {
    vis: Visibility,
    name: Ident,
    display_name: String,
    renderer: Renderer<'a>,
    params: Parameters,
    unset: Ident,
    set: Ident,
}

fn collect_props(parsed: impl Iterator<Item = Result<Prop>>) -> Result<Vec<Prop>> {
    let mut errors = None;
    let props = parsed
        .filter_map(|result| match result {
            Ok(prop) => Some(prop),
            Err(error) => {
                combine(&mut errors, error);
                None
            }
        })
        .collect::<Vec<_>>();
    for error in prop::collisions(&props) {
        combine(&mut errors, error);
    }
    match errors {
        Some(error) => Err(error),
        None => Ok(props),
    }
}

fn combine(errors: &mut Option<Error>, error: Error) {
    match errors {
        Some(previous) => previous.combine(error),
        None => *errors = Some(error),
    }
}

fn prepare_builder(render_fn: &mut ItemFn, crate_path: Option<syn::Path>) -> Result<Builder<'_>> {
    let public_name = render_fn.sig.ident.clone();
    let raw_name = public_name.to_string();
    let clean_name = raw_name.trim_start_matches("r#");
    let builder = local::builder_name(clean_name, '_', public_name.span())?;
    render_fn.sig.ident = format_ident!("__sofi_render_{clean_name}", span = public_name.span());
    let mut params = Parameters::positional(&mut render_fn.sig);
    params.props = collect_props(
        render_fn
            .sig
            .inputs
            .iter_mut()
            .enumerate()
            .map(|(index, arg)| prop::parse(&mut params, index, arg)),
    )?;
    params.state_params = params.props.iter().filter_map(Prop::state_param).cloned().collect();
    let display_name = builder.to_string();
    Ok(Builder {
        vis: core::mem::replace(&mut render_fn.vis, Visibility::Inherited),
        unset: format_ident!("__{builder}Unset"),
        set: format_ident!("__{builder}Set"),
        name: builder,
        display_name,
        renderer: Renderer::Function {
            function: render_fn,
            public_name,
            components: crate_path.map(|path| quote!(#path::components)),
        },
        params,
    })
}

impl Builder<'_> {
    fn generics(&self, states: impl Iterator<Item = TokenStream>) -> Option<TokenStream> {
        let lifetime = self.params.lifetime.as_ref().map(|lt| quote!(#lt));
        let mut items = lifetime.into_iter().chain(self.render_param()).chain(states).peekable();
        items.peek()?;
        Some(quote!(<#(#items),*>))
    }

    fn render_param(&self) -> Option<TokenStream> {
        matches!(self.renderer, Renderer::Props { .. }).then(|| quote!(__Render))
    }

    fn required_setter(
        &self,
        prop: &Prop,
        state_param: &Ident,
        (arg_ty, value): (&TokenStream, &dyn ToTokens),
    ) -> TokenStream {
        let (vis, name, builder, set) = (&self.vis, &prop.name, &self.name, &self.set);
        let return_args = self.generics(
            self.params
                .state_params
                .iter()
                .map(|param| state_after_setter(param, state_param, set, &prop.value_type)),
        );
        let other_fields =
            self.params.props.iter().map(|other| &other.name).filter(|field| *field != name);
        let render_copy = matches!(self.renderer, Renderer::Props { .. })
            .then(|| quote!(__render: self.__render,));
        let lifetime = self.lifetime_init();
        quote! {
            #vis fn #name(self, #name: #arg_ty) -> #builder #return_args {
                #builder { #render_copy #(#other_fields: self.#other_fields,)* #name: #set(#value), #lifetime }
            }
        }
    }

    fn lifetime_init(&self) -> Option<TokenStream> {
        self.params.lifetime.as_ref().map(|_| quote!(__lifetime: ::core::marker::PhantomData,))
    }

    fn struct_update(&self) -> Option<TokenStream> {
        (self.params.props.len() > 1
            || self.params.lifetime.is_some()
            || matches!(self.renderer, Renderer::Props { .. }))
        .then(|| quote!(..self))
    }

    fn value_setter(&self, prop: &Prop, spec: &ValueSpec) -> TokenStream {
        let (vis, name, arg_ty) = (&self.vis, &prop.name, &spec.arg_ty);
        let convert = spec.convert_expr(name);
        let value: &dyn ToTokens = match &convert {
            Some(expr) => expr,
            None => name,
        };
        let rest = self.struct_update();
        let primary = match &prop.storage {
            Storage::Required(state) => self.required_setter(prop, state, (arg_ty, value)),
            Storage::Defaulted(..) => quote! {
                #vis fn #name(self, #name: #arg_ty) -> Self {
                    Self { #name: ::core::option::Option::Some(#value), #rest }
                }
            },
        };
        let opt_init = (spec.conversion == Conversion::Into)
            .then(|| quote!(.map(::core::convert::Into::into)));
        let opt_name = local::optional_helper(name);
        let docs = &prop.docs;
        let opt_setter = (spec.cardinality == Cardinality::Optional).then_some(quote! {
            #(#docs)*
            #vis fn #opt_name(self, #name: ::core::option::Option<#arg_ty>) -> Self {
                Self { #name: ::core::option::Option::Some(#name #opt_init), #rest }
            }
        });
        quote! { #primary #opt_setter }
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
            #vis trait #has<T> { fn take(self) -> T; }
            #[allow(clippy::missing_const_for_fn, reason = "trait method forwards inner prop")]
            impl<T> #has<T> for #set<T> { fn take(self) -> T { self.0 } }
        }
    }

    fn state_items(&self) -> TokenStream {
        let (vis, unset, set) = (&self.vis, &self.unset, &self.set);
        let traits = self.required_props().map(|(prop, param)| self.presence_trait(prop, param));
        quote! {
            #[doc(hidden)] #[derive(Clone)] #vis struct #unset;
            #[doc(hidden)] #[derive(Clone)] #vis struct #set<T>(T);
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
                let attrs = self.attrs.unwrap_or_default().with(name, value);
                Self { attrs: ::core::option::Option::Some(attrs), #rest }
            }
            #vis fn attr_optional(self, name: &str, value: ::core::option::Option<impl ::core::fmt::Display>) -> Self {
                match value {
                    ::core::option::Option::Some(value) => self.attr(name, value),
                    ::core::option::Option::None => self,
                }
            }
            #vis fn attr_flag(self, name: &str, enabled: bool) -> Self {
                if !enabled { return self; }
                let attrs = self.attrs.unwrap_or_default().with(name, ::core::option::Option::None);
                Self { attrs: ::core::option::Option::Some(attrs), #rest }
            }
        }
    }

    fn defaulted(&self) -> impl Iterator<Item = (&Ident, &TokenStream)> {
        self.params.props.iter().filter_map(|prop| match &prop.storage {
            Storage::Required(_) => None,
            Storage::Defaulted(state, _) => Some((state, &prop.value_type)),
        })
    }

    fn required_bound(&self, prop: &Prop, param: &Ident) -> TokenStream {
        let has = self.presence_trait_name(param);
        let ty = &prop.value_type;
        quote!(#param: #has<#ty>,)
    }

    fn render_impls(&self, parts: &RenderParts) -> TokenStream {
        let (vis, builder) = (&self.vis, &self.name);
        let states =
            self.params.state_params.iter().chain(self.defaulted().map(|(state, _)| state));
        let args = self.generics(states.map(|state| quote!(#state)));
        let required = self.required_props().map(|(prop, param)| self.required_bound(prop, param));
        let defaulted = self
            .defaulted()
            .map(|(state, ty)| quote!(#state: ::core::convert::Into<::core::option::Option<#ty>>,));
        let RenderParts { bound, output, render, .. } = parts;
        let bounds = quote!(#(#required)* #(#defaulted)* #bound);
        let render_trait = render_trait();
        let method = render_method();
        let defaults = self.params.props.iter().filter_map(resolve_default);
        quote! {
            impl #args #builder #args {
                #[doc(hidden)]
                #vis fn __sofi_into_render<'__sofi_render>(self, __sofi_class: &'__sofi_render mut ::std::string::String)
                    -> #output where Self: '__sofi_render, #bounds {
                    #(#defaults)*
                    #render
                }
            }
            impl #args #render_trait for #builder #args
            where Self: ::core::clone::Clone, #bounds {
                #method
            }
        }
    }

    fn emit(&self) -> TokenStream {
        let (vis, builder, unset) = (&self.vis, &self.name, &self.unset);
        let Parameters { props, state_params, .. } = &self.params;
        let lt = self.params.lifetime.as_ref();
        // Keep defaulted storage generic too: a concrete `NonClone: Clone` bound
        // would reject the component definition even when it is only consumed.
        let defaults =
            self.defaulted().map(|(param, ty)| quote!(#param = ::core::option::Option<#ty>));
        let builder_params =
            self.generics(state_params.iter().map(|param| quote!(#param = #unset)).chain(defaults));
        let builder_args = self.generics(state_params.iter().map(|param| quote!(#param)));
        let state_items = (!state_params.is_empty()).then(|| self.state_items());
        let fields = props.iter().map(Prop::declaration);
        let lifetime = lt.map(|lt| quote!(__lifetime: ::core::marker::PhantomData<&#lt ()>,));
        let setters = props.iter().map(|prop| builder_setter(self, prop));
        let (forwarding, attr_methods) = attribute_forwarding(self, builder_args.as_ref());
        let render_field = self.render_param().map(|ty| quote!(__render: #ty,));
        let parts = render_parts(self);
        let renders = self.render_impls(&parts);
        let RenderParts { header, constructor, .. } = parts;
        quote! {
            #state_items
            #forwarding
            #header
            #[must_use = "render the component to produce markup"]
            #[derive(Clone)]
            #vis struct #builder #builder_params { #render_field #(#fields,)* #lifetime }
            #constructor
            #[allow(
                dead_code,
                clippy::missing_const_for_fn,
                reason = "generated builder methods may go unused"
            )]
            impl #builder_args #builder #builder_args { #(#setters)* #attr_methods }
            #renders
        }
    }
}

fn render_method() -> TokenStream {
    let render = quote!(
        ::core::clone::Clone::clone(self).__sofi_into_render(&mut ::std::string::String::new())
    );
    if crate::MAUD_028 {
        quote! {
            fn append_html_to(&self, __sofi_output: &mut ::maud::Output) { __sofi_output.push(#render); }
        }
    } else {
        quote! {
            fn render_to(&self, __sofi_output: &mut ::std::string::String) {
                ::maud::Render::render_to(&#render, __sofi_output);
            }
        }
    }
}

struct RenderParts {
    header: TokenStream,
    constructor: TokenStream,
    bound: TokenStream,
    output: TokenStream,
    render: TokenStream,
}

fn render_parts(source: &Builder<'_>) -> RenderParts {
    let (vis, builder, unset) = (&source.vis, &source.name, &source.unset);
    let Parameters { props, state_params, .. } = &source.params;
    let lt = source.params.lifetime.as_ref();
    let lifetime_args = lt.map(|lt| quote!(<#lt>));
    let unset_args = source.generics(state_params.iter().map(|_| quote!(#unset)));
    let initial = props.iter().map(|prop| prop.initial(unset));
    let lifetime_init = source.lifetime_init();
    match &source.renderer {
        Renderer::Function { function, public_name, .. } => {
            let fn_name = &function.sig.ident;
            let docs: Vec<_> =
                function.attrs.iter().filter(|attr| attr.path().is_ident("doc")).collect();
            let fn_attrs = function.attrs.iter().filter(|attr| !attr.path().is_ident("doc"));
            let fn_sig = &function.sig;
            let fn_block = &function.block;
            let doc = format!(
                "Local component built from `{public_name}`. Rendering requires every mandatory prop."
            );
            let header = quote! {
                #(#fn_attrs)*
                #[allow(clippy::too_many_arguments, reason = "component props expand to named builder setters")]
                #fn_sig #fn_block
                #[doc = #doc]
                #(#docs)*
            };
            let constructor = quote! {
                #[allow(
                    dead_code,
                    clippy::missing_const_for_fn,
                    reason = "generated builder methods may go unused"
                )]
                impl #lifetime_args #builder #unset_args {
                    /// A component with every optional prop at its default and every required prop unset.
                    #vis fn new() -> Self { Self { #(#initial,)* #lifetime_init } }
                }
                #(#docs)*
                #[must_use = "render the component to produce markup"]
                #[allow(
                    dead_code,
                    clippy::missing_const_for_fn,
                    reason = "component constructor may go unused"
                )]
                #vis fn #public_name #lifetime_args () -> #builder #unset_args {
                    #builder::new()
                }
            };
            let args = props.iter().map(|prop| render_argument(source, prop));
            let (output, render) =
                function_output(&function.sig.output, props, quote!(#fn_name(#(#args),*)));
            RenderParts { header, constructor, bound: TokenStream::new(), output, render }
        }
        Renderer::Props { ident, components } => {
            let constructor = quote! {
                #[allow(clippy::missing_const_for_fn, reason = "trait method initializes builder")]
                impl #lifetime_args #components::PropsBuilder for #ident #lifetime_args {
                    type Builder<__Render> = #builder #unset_args;
                    fn builder<__Render>(__render: __Render) -> Self::Builder<__Render> {
                        #builder { __render, #(#initial,)* #lifetime_init }
                    }
                }
            };
            let (bound, renderer) =
                props_renderer(components, ident, lifetime_args.as_ref(), props);
            let args = props.iter().map(|prop| render_field_init(source, prop));
            let render = quote! {
                <__Render as #renderer>::__sofi_render(self.__render, #ident { #(#args),* })
            };
            RenderParts {
                header: quote!(#[doc(hidden)]),
                constructor,
                bound: quote!(__Render: #bound),
                output: quote!(<__Render as #renderer>::Output),
                render,
            }
        }
    }
}

fn props_renderer(
    components: &TokenStream,
    ident: &Ident,
    lifetime: Option<&TokenStream>,
    props: &[Prop],
) -> (TokenStream, TokenStream) {
    let path = quote!(#components::RenderProps);
    // Only a joined class borrows the splice's temporary buffer. Other props
    // keep their declared lifetime, which may be invariant (e.g. Cell<&str>).
    if lifetime.is_some()
        && props.iter().any(|p| matches!(p.setter, Setter::Class(ClassBorrow::Borrowed)))
    {
        return (
            quote!(for<'__sofi> #path<#ident<'__sofi>>),
            quote!(#path<#ident<'__sofi_render>>),
        );
    }
    let renderer = quote!(#path<#ident #lifetime>);
    (renderer.clone(), renderer)
}

fn function_output(
    output: &ReturnType,
    props: &[Prop],
    call: TokenStream,
) -> (TokenStream, TokenStream) {
    if !matches!(output, ReturnType::Type(_, ty) if lazy_output(ty)) {
        return (markup_type(), call);
    }
    let render_trait = render_trait();
    if !props.iter().any(|prop| matches!(prop.setter, Setter::BorrowedAttrs)) {
        return (quote!(impl #render_trait + '__sofi_render), call);
    }
    // Finish a lazy result before its borrowed attribute collection goes out of scope.
    let render = if crate::MAUD_028 { quote!(to_html) } else { quote!(render) };
    (markup_type(), quote!(#render_trait::#render(&#call)))
}

fn children_setter(vis: &Visibility, name: &Ident, rest: Option<&TokenStream>) -> TokenStream {
    let markup = markup_type();
    let (bound, render) = if crate::MAUD_028 {
        (quote!(::maud::ToHtml), quote!(::maud::ToHtml::to_html(&#name)))
    } else {
        (quote!(::maud::Render), quote!(::maud::Render::render(&#name)))
    };
    quote! {
        #vis fn #name(self, #name: impl #bound) -> Self {
            Self { #name: ::core::option::Option::Some(#render), #rest }
        }
        #[doc(hidden)]
        #vis fn __sofi_owned_children<__Child>(
            self,
            #name: __Child,
            into_markup: impl ::core::ops::FnOnce(__Child) -> #markup,
            _: impl ::core::ops::FnOnce(Self, #markup) -> Self,
        ) -> Self {
            Self { #name: ::core::option::Option::Some(into_markup(#name)), #rest }
        }
    }
}

fn flag_setter(vis: &Visibility, prop: &Prop, rest: Option<&TokenStream>) -> TokenStream {
    let (name, docs) = (&prop.name, &prop.docs);
    let flag_if = local::flag_helper(name);
    quote! {
        #vis fn #name(self) -> Self { self.#flag_if(true) }
        #(#docs)*
        #vis fn #flag_if(self, enabled: bool) -> Self {
            Self { #name: ::core::option::Option::Some(enabled), #rest }
        }
    }
}

fn class_setters(vis: &Visibility, prop: &Prop, rest: Option<&TokenStream>) -> TokenStream {
    let (name, docs) = (&prop.name, &prop.docs);
    let class_if = format_ident!("class_if", span = name.span());
    let class_opt = format_ident!("class_opt", span = name.span());
    quote! {
        #vis fn #name(self, class: &str) -> Self {
            let previous = self.#name.unwrap_or_default();
            let separator = if previous.is_empty() { "" } else { " " };
            Self { #name: ::core::option::Option::Some(previous + separator + class), #rest }
        }
        #(#docs)*
        #vis fn #class_if(self, class: &str, enabled: bool) -> Self {
            if enabled { self.#name(class) } else { self }
        }
        #(#docs)*
        #vis fn #class_opt(self, class: ::core::option::Option<&str>) -> Self {
            match class {
                ::core::option::Option::Some(class) => self.#name(class),
                ::core::option::Option::None => self,
            }
        }
    }
}

fn builder_setter(builder: &Builder<'_>, prop: &Prop) -> TokenStream {
    let (vis, name) = (&builder.vis, &prop.name);
    let rest = builder.struct_update();
    let docs = &prop.docs;
    let setter = match &prop.setter {
        Setter::Children => children_setter(vis, name, rest.as_ref()),
        Setter::Flag => flag_setter(vis, prop, rest.as_ref()),
        Setter::ForwardAttrs | Setter::BorrowedAttrs => return TokenStream::new(),
        Setter::Class(ClassBorrow::Borrowed | ClassBorrow::Owned) => {
            class_setters(vis, prop, rest.as_ref())
        }
        Setter::Value(spec) => builder.value_setter(prop, spec),
    };
    quote!(#(#docs)* #setter)
}

fn render_field_init(builder: &Builder<'_>, prop: &Prop) -> TokenStream {
    let name = &prop.name;
    let val = render_argument(builder, prop);
    quote!(#name: #val)
}

fn attribute_forwarding(
    builder: &Builder<'_>,
    args: Option<&TokenStream>,
) -> (TokenStream, TokenStream) {
    let Some(prop) = builder
        .params
        .props
        .iter()
        .find(|prop| matches!(prop.setter, Setter::ForwardAttrs | Setter::BorrowedAttrs))
    else {
        return builder.unsupported_forwarding();
    };
    let name = &builder.name;
    // Prefer the runtime path, which also works for a local `type Attrs = ...` alias.
    // Plain positional components can instead reach the macro through their `Attrs` import.
    let attrs = match &builder.renderer {
        Renderer::Function { components: None, .. } => prop.value_type.clone(),
        Renderer::Function { components: Some(components), .. }
        | Renderer::Props { components, .. } => quote!(#components::Attrs),
    };
    (quote!(#attrs! { #name #args }), builder.forwarding_methods())
}

fn state_after_setter(
    param: &Ident,
    updated: &Ident,
    set: &Ident,
    value_type: &TokenStream,
) -> TokenStream {
    if param == updated { quote!(#set<#value_type>) } else { quote!(#param) }
}

fn render_argument(builder: &Builder<'_>, prop: &Prop) -> TokenStream {
    let name = &prop.name;
    match (&prop.storage, &prop.setter) {
        (Storage::Required(state), _) => {
            let has = builder.presence_trait_name(state);
            quote!(#has::take(self.#name))
        }
        (Storage::Defaulted(_, _), Setter::Class(ClassBorrow::Borrowed)) => {
            quote!((!__sofi_class.is_empty()).then_some(__sofi_class.as_str()))
        }
        (Storage::Defaulted(state, _), Setter::Class(ClassBorrow::Owned)) => {
            quote!((!#state.is_empty()).then_some(#state))
        }
        (Storage::Defaulted(state, _), Setter::BorrowedAttrs) => quote!(&#state),
        (
            Storage::Defaulted(state, _),
            Setter::Children | Setter::Flag | Setter::ForwardAttrs | Setter::Value(_),
        ) => quote!(#state),
    }
}

fn resolve_default(prop: &Prop) -> Option<TokenStream> {
    let Storage::Defaulted(state, default) = &prop.storage else { return None };
    let (name, ty) = (&prop.name, &prop.value_type);
    // A lazy ToHtml result can borrow the joined class until Maud finishes the splice.
    let binding = if matches!(prop.setter, Setter::Class(ClassBorrow::Borrowed)) {
        quote!(*__sofi_class)
    } else {
        quote!(let #state: #ty)
    };
    Some(quote! {
        #binding = ::core::convert::Into::<::core::option::Option<#ty>>::into(self.#name)
            .unwrap_or_else(|| #default);
    })
}

impl Prop {
    fn state_param(&self) -> Option<&Ident> {
        match &self.storage {
            Storage::Required(state) => Some(state),
            Storage::Defaulted(..) => None,
        }
    }

    fn declaration(&self) -> TokenStream {
        let name = &self.name;
        match &self.storage {
            Storage::Required(state) | Storage::Defaulted(state, _) => quote!(#name: #state),
        }
    }

    fn initial(&self, unset: &Ident) -> TokenStream {
        let name = &self.name;
        match &self.storage {
            Storage::Required(_) => quote!(#name: #unset),
            Storage::Defaulted(..) => quote!(#name: ::core::option::Option::None),
        }
    }
}

#[derive(Clone, Copy)]
enum Mode {
    Positional,
    Grouped,
}

fn strip_props_marker(input: &mut FnArg, errors: &mut Option<Error>) -> bool {
    let FnArg::Typed(typed) = input else { return false };
    let mut seen = false;
    for attr in typed.attrs.iter().filter(|attr| attr.path().is_ident("props")) {
        let message = match &attr.meta {
            syn::Meta::Path(_) if core::mem::replace(&mut seen, true) => "duplicate `#[props]`",
            syn::Meta::Path(_) => continue,
            syn::Meta::List(_) | syn::Meta::NameValue(_) => "expected bare `#[props]`",
        };
        combine(errors, Error::new_spanned(attr, message));
    }
    typed.attrs.retain(|attr| !attr.path().is_ident("props"));
    seen
}

#[derive(Default)]
struct ComponentArgs {
    props: bool,
    crate_path: Option<syn::Path>,
}

fn apply_component_arg(parsed: &mut ComponentArgs, meta: syn::Meta) -> Result<()> {
    if let syn::Meta::Path(path) = &meta
        && path.is_ident("props")
    {
        return (!core::mem::replace(&mut parsed.props, true))
            .then_some(())
            .ok_or_else(|| Error::new_spanned(path, "duplicate `props`"));
    }
    if let syn::Meta::NameValue(pair) = &meta
        && pair.path.is_ident("crate")
    {
        let path = parse_crate_path(pair)?;
        return parsed
            .crate_path
            .replace(path)
            .is_none()
            .then_some(())
            .ok_or_else(|| Error::new_spanned(pair, "duplicate `crate`"));
    }
    Err(Error::new_spanned(
        meta,
        "expected `#[component]`, `#[component(props)]`, or `#[component(crate = <path>)]`",
    ))
}

fn parse_component_args(args: &TokenStream) -> Result<ComponentArgs> {
    if args.is_empty() {
        return Ok(ComponentArgs::default());
    }
    let items = syn::parse::Parser::parse2(
        syn::punctuated::Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated,
        args.clone(),
    )?;
    let mut parsed = ComponentArgs::default();
    items.into_iter().try_for_each(|meta| apply_component_arg(&mut parsed, meta))?;
    Ok(parsed)
}

fn apply_props_meta(crate_path: &mut Option<syn::Path>, meta: &syn::Meta) -> Result<()> {
    let syn::Meta::NameValue(pair) = meta else {
        return Err(Error::new_spanned(meta, "expected `#[props(crate = <path>)]`"));
    };
    if !pair.path.is_ident("crate") {
        return Err(Error::new_spanned(meta, "expected `#[props(crate = <path>)]`"));
    }
    let path = parse_crate_path(pair)?;
    if crate_path.replace(path).is_some() {
        return Err(Error::new_spanned(pair, "duplicate `crate`"));
    }
    Ok(())
}

fn apply_props_attr(crate_path: &mut Option<syn::Path>, attr: &syn::Attribute) -> Result<()> {
    let items = attr
        .parse_args_with(syn::punctuated::Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated)
        .map_err(|_| Error::new_spanned(attr, "expected `#[props(crate = <path>)]`"))?;
    if items.is_empty() {
        return Err(Error::new_spanned(attr, "expected `#[props(crate = <path>)]`"));
    }
    items.iter().try_for_each(|meta| apply_props_meta(crate_path, meta))
}

fn parse_props_crate_path(attrs: &[syn::Attribute]) -> Result<Option<syn::Path>> {
    let mut crate_path = None;
    attrs
        .iter()
        .filter(|attr| attr.path().is_ident("props"))
        .try_for_each(|attr| apply_props_attr(&mut crate_path, attr))?;
    Ok(crate_path)
}

fn component_mode(args: &TokenStream, render_fn: &mut ItemFn) -> Result<(Mode, Option<syn::Path>)> {
    let mut errors = None;
    let parsed = match parse_component_args(args) {
        Ok(parsed) => parsed,
        Err(error) => {
            errors = Some(error);
            ComponentArgs::default()
        }
    };
    let mut grouped = parsed.props;
    for input in &mut render_fn.sig.inputs {
        grouped |= strip_props_marker(input, &mut errors);
    }
    if let Some(error) = errors {
        return Err(error);
    }
    let mode = if grouped || infers_props(render_fn) { Mode::Grouped } else { Mode::Positional };
    Ok((mode, parsed.crate_path))
}

fn props_target(ty: &Type) -> (&Type, Option<&TypeReference>) {
    if let Type::Reference(reference) = ty {
        (&reference.elem, Some(reference))
    } else {
        (ty, None)
    }
}

// A borrowed `item: &ItemProps` can already be a positional prop. Only infer
// grouping for references named `props` or destructured as a struct.
fn infers_props(render_fn: &ItemFn) -> bool {
    let inputs = &render_fn.sig.inputs;
    let Some(FnArg::Typed(arg)) = inputs.first() else { return false };
    let (ty, reference) = props_target(&arg.ty);
    let Type::Path(ty) = ty else { return false };
    let destructured = matches!(&*arg.pat, syn::Pat::Struct(_));
    let named_props = matches!(&*arg.pat, syn::Pat::Ident(pat) if pat.ident == "props");
    inputs.len() == 1
        && arg.attrs.is_empty()
        && (reference.is_none() || named_props || destructured)
        && ty.qself.is_none()
        && ty.path.segments.last().is_some_and(|segment| {
            props_lifetime(&segment.arguments).is_ok()
                && (destructured || segment.ident.to_string().ends_with("Props"))
        })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PropsLifetime {
    None,
    Borrowed,
}

fn props_lifetime(arguments: &PathArguments) -> Result<PropsLifetime> {
    match arguments {
        PathArguments::None => Ok(PropsLifetime::None),
        PathArguments::AngleBracketed(angle)
            if angle.args.len() == 1
                && matches!(angle.args.first(), Some(GenericArgument::Lifetime(_))) =>
        {
            Ok(PropsLifetime::Borrowed)
        }
        PathArguments::AngleBracketed(_) | PathArguments::Parenthesized(_) => Err(Error::new(
            arguments.span(),
            "`Props` struct may take at most one lifetime argument",
        )),
    }
}

struct PropsInput {
    path: syn::Path,
    lifetime: PropsLifetime,
    borrowed: bool,
}

fn props_input(render_fn: &ItemFn) -> Result<PropsInput> {
    if render_fn.sig.inputs.len() != 1 {
        return Err(Error::new(
            render_fn.sig.inputs.span(),
            "`#[component(props)]` functions must take exactly one `Props` argument",
        ));
    }
    let Some(FnArg::Typed(typed)) = render_fn.sig.inputs.first() else {
        return Err(Error::new(render_fn.sig.span(), "#[component] functions cannot take `self`"));
    };
    let (ty, reference) = props_target(&typed.ty);
    if reference.is_some_and(|r| r.mutability.is_some()) {
        return Err(Error::new(
            typed.ty.span(),
            "pass `Props` by value or by shared reference, e.g. `props: &MyProps<'_>`",
        ));
    }
    let Type::Path(type_path) = ty else {
        return Err(Error::new(typed.ty.span(), "expected a `#[derive(Props)]` struct path"));
    };
    if type_path.qself.is_some() {
        return Err(Error::new(typed.ty.span(), "expected a plain `Props` struct path"));
    }
    let Some(last_seg) = type_path.path.segments.last() else {
        return Err(Error::new(typed.ty.span(), "expected a `Props` struct path"));
    };
    let lifetime = props_lifetime(&last_seg.arguments)?;
    let mut path = type_path.path.clone();
    if let Some(last) = path.segments.last_mut() {
        last.arguments = PathArguments::None;
    }
    Ok(PropsInput { path, lifetime, borrowed: reference.is_some() })
}

// Keep the assembled props in the fragment. The user's result may borrow
// those props, so create and write it within the same call to the fragment.
fn borrowed_lazy_renderer(
    function: &Ident,
    components: &TokenStream,
    path: &syn::Path,
    input: Option<&TokenStream>,
) -> TokenStream {
    let render = render_trait();
    let write = if crate::MAUD_028 { quote!(append_html_to) } else { quote!(render_to) };
    let bound = input.map(|_| quote!(+ '__sofi));
    quote!({
        fn __sofi_borrowed #input (__sofi_props: #path #input) -> impl #render #bound {
            #components::render_fn(move |__sofi_output| {
                #render::#write(&#function(&__sofi_props), __sofi_output);
            })
        }
        __sofi_borrowed
    })
}

fn expand_props_component(
    mut render_fn: ItemFn,
    crate_path: Option<&syn::Path>,
) -> Result<TokenStream> {
    let PropsInput { path, lifetime, borrowed } = props_input(&render_fn)?;
    let vis = core::mem::replace(&mut render_fn.vis, Visibility::Inherited);
    let public_fn_name = render_fn.sig.ident.clone();
    let raw_name = public_fn_name.to_string();
    let clean_name = raw_name.trim_start_matches("r#");
    let component_ident = local::builder_name(clean_name, '_', public_fn_name.span())?;
    render_fn.sig.ident = format_ident!("__sofi_render_{clean_name}", span = public_fn_name.span());
    let fn_name = &render_fn.sig.ident;
    let doc = format!(
        "Local component built from `{public_fn_name}`. Rendering requires every mandatory prop."
    );
    let docs: Vec<_> = render_fn.attrs.extract_if(.., |attr| attr.path().is_ident("doc")).collect();

    let components = components_path(crate_path);
    let lifetime = (lifetime == PropsLifetime::Borrowed).then(|| quote!(<'a>));
    let props = quote!(#path #lifetime);
    let input = lifetime.as_ref().map(|_| quote!(<'__sofi>));
    let binder = input.as_ref().map(|scope| quote!(for #scope));
    let lazy = matches!(&render_fn.sig.output, ReturnType::Type(_, ty) if lazy_output(ty));
    let renderer = if lazy {
        quote!(impl #binder #components::RenderProps<#path #input> + ::core::clone::Clone)
    } else {
        let markup = markup_type();
        quote!(#binder fn(#path #input) -> #markup)
    };
    let callback = match (borrowed, lazy) {
        (false, _) => quote!(#fn_name),
        (true, false) => quote!(|__sofi_props| #fn_name(&__sofi_props)),
        (true, true) => borrowed_lazy_renderer(fn_name, &components, &path, input.as_ref()),
    };

    Ok(quote! {
        #render_fn
        #[doc = #doc]
        #(#docs)*
        #vis struct #component_ident;
        #[allow(
            dead_code,
            clippy::missing_const_for_fn,
            reason = "generated builder constructor may go unused"
        )]
        impl #component_ident {
            /// A component with every optional prop at its default and every required prop unset.
            #vis fn new #lifetime () -> <#props as #components::PropsBuilder>::Builder<#renderer> {
                <#props as #components::PropsBuilder>::builder(#callback)
            }
        }
        #(#docs)*
        #[must_use = "render the component to produce markup"]
        #[allow(
            dead_code,
            clippy::missing_const_for_fn,
            reason = "component constructor may go unused"
        )]
        #vis fn #public_fn_name #lifetime () -> <#props as #components::PropsBuilder>::Builder<#renderer> {
            #component_ident::new()
        }
    })
}

pub(crate) fn expand(args: &TokenStream, input: TokenStream) -> Result<TokenStream> {
    let mut render_fn: ItemFn = syn::parse2(input)?;
    let (mode, crate_path) = component_mode(args, &mut render_fn)?;
    validate_common_signature(&render_fn)?;
    match mode {
        Mode::Grouped => expand_props_component(render_fn, crate_path.as_ref()),
        Mode::Positional => Ok(prepare_builder(&mut render_fn, crate_path)?.emit()),
    }
}

pub(crate) fn expand_props_derive(input: TokenStream) -> Result<TokenStream> {
    let mut derive_input: DeriveInput = syn::parse2(input)?;
    let crate_path = parse_props_crate_path(&derive_input.attrs)?;
    if invalid_generics(&derive_input.generics) {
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

    let mut params = Parameters::grouped(&derive_input.generics);
    params.props = collect_props(
        named
            .named
            .iter_mut()
            .enumerate()
            .map(|(index, field)| prop::parse_field(&mut params, index, field)),
    )?;
    params.state_params = params.props.iter().filter_map(Prop::state_param).cloned().collect();

    let builder = Builder {
        vis: derive_input.vis,
        unset: format_ident!("__{builder_ident}Unset"),
        set: format_ident!("__{builder_ident}Set"),
        name: builder_ident,
        display_name,
        renderer: Renderer::Props {
            ident: struct_ident,
            components: components_path(crate_path.as_ref()),
        },
        params,
    };
    Ok(builder.emit())
}

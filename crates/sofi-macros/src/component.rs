//! Local component builders and `#[derive(Props)]`. Each required field starts as `Unset` and
//! stores `Set<T>` after its setter runs. Only a complete builder implements `Render`.
mod prop;

use proc_macro2::TokenStream;
use prop::{Cardinality, ClassBorrow, Conversion, Parameters, Prop, Setter, Storage, ValueSpec};
use quote::{ToTokens, format_ident, quote};
use syn::{
    Data, DeriveInput, Error, Fields, FnArg, GenericArgument, GenericParam, Ident, ItemFn,
    PathArguments, Result, ReturnType, Type, TypeReference, Visibility, spanned::Spanned,
};

use crate::local;

fn facade_trait(crate_path: Option<&syn::Path>) -> TokenStream {
    if let Some(path) = crate_path {
        quote!(#path::components::PropsBuilder)
    } else {
        quote!(::sofi::components::PropsBuilder)
    }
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

fn validate_common_signature(render_fn: &ItemFn, mode: Mode) -> Result<()> {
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
    if invalid_generics(&sig.generics)
        || (matches!(mode, Mode::Positional) && !sig.generics.params.is_empty())
    {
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

enum Renderer<'a> {
    Function(&'a ItemFn),
    Props { ident: &'a Ident, factory: TokenStream },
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

fn prepare_builder(render_fn: &mut ItemFn) -> Result<Builder<'_>> {
    let fn_name = &render_fn.sig.ident;
    let builder =
        local::builder_name(fn_name.to_string().trim_start_matches("r#"), '_', fn_name.span())?;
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
        renderer: Renderer::Function(render_fn),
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
        let initializer = convert.as_ref().map(|expr| quote!(: #expr));
        let rest = self.struct_update();
        let primary = match &prop.storage {
            Storage::Required(state) => self.required_setter(prop, state, (arg_ty, value)),
            Storage::Defaulted(_) => quote! {
                #vis fn #name(self, #name: #arg_ty) -> Self { Self { #name #initializer, #rest } }
            },
        };
        let opt_init = (spec.conversion == Conversion::Into)
            .then(|| quote!(: #name.map(::core::convert::Into::into)));
        let opt_name =
            format_ident!("{}_opt", name.to_string().trim_start_matches("r#"), span = name.span());
        let opt_setter = (spec.cardinality == Cardinality::Optional).then_some(quote! {
            #vis fn #opt_name(self, #name: ::core::option::Option<#arg_ty>) -> Self {
                Self { #name #opt_init, #rest }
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

    fn emit(&self) -> TokenStream {
        let (vis, builder, unset) = (&self.vis, &self.name, &self.unset);
        let Parameters { props, state_params, .. } = &self.params;
        let lt = self.params.lifetime.as_ref();
        let builder_params =
            self.generics(state_params.iter().map(|param| quote!(#param = #unset)));
        let builder_args = self.generics(state_params.iter().map(|param| quote!(#param)));
        let render_bounds = self
            .generics(self.required_props().map(|(prop, param)| self.render_bound(prop, param)));
        let state_items = (!state_params.is_empty()).then(|| self.state_items());
        let fields = props.iter().map(Prop::declaration);
        let lifetime = lt.map(|lt| quote!(__lifetime: ::core::marker::PhantomData<&#lt ()>,));
        let setters = props.iter().map(|prop| builder_setter(self, prop));
        let (forwarding_diagnostic, attr_methods) = attribute_forwarding(self);
        let render_field = self.render_param().map(|ty| quote!(__render: #ty,));
        let RenderParts { header, constructor, bound, render } = render_parts(self);
        quote! {
            #state_items
            #forwarding_diagnostic
            #header
            #[must_use = "render the component to produce markup"]
            #vis struct #builder #builder_params { #render_field #(#fields,)* #lifetime }
            #constructor
            #[allow(dead_code, reason = "generated builder methods may go unused")]
            impl #builder_args #builder #builder_args { #(#setters)* #attr_methods }
            impl #render_bounds ::maud::Render for #builder #builder_args #bound {
                fn render(&self) -> ::maud::Markup { #render }
            }
        }
    }
}

struct RenderParts {
    header: TokenStream,
    constructor: TokenStream,
    bound: TokenStream,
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
    match source.renderer {
        Renderer::Function(function) => {
            let fn_name = &function.sig.ident;
            let docs = function.attrs.iter().filter(|attr| attr.path().is_ident("doc"));
            let fn_attrs = function.attrs.iter().filter(|attr| !attr.path().is_ident("doc"));
            let fn_sig = &function.sig;
            let fn_block = &function.block;
            let doc = format!(
                "Local component built from `{fn_name}`. Rendering requires every mandatory prop."
            );
            let header = quote! {
                #(#fn_attrs)*
                #[allow(clippy::too_many_arguments, reason = "component props expand to named builder setters")]
                #fn_sig #fn_block
                #[doc = #doc]
                #(#docs)*
            };
            let constructor = quote! {
                #[allow(dead_code, reason = "generated builder methods may go unused")]
                impl #lifetime_args #builder #unset_args {
                    /// A component with every optional prop at its default and every required prop unset.
                    #vis fn new() -> Self { Self { #(#initial,)* #lifetime_init } }
                }
            };
            let args = props.iter().map(|prop| render_argument(source, prop));
            RenderParts {
                header,
                constructor,
                bound: TokenStream::new(),
                render: quote!(#fn_name(#(#args),*)),
            }
        }
        Renderer::Props { ident, ref factory } => {
            let constructor = quote! {
                impl #lifetime_args #factory for #ident #lifetime_args {
                    type Builder<__Render> = #builder #unset_args;
                    fn builder<__Render>(__render: __Render) -> Self::Builder<__Render> {
                        #builder { __render, #(#initial,)* #lifetime_init }
                    }
                }
            };
            let bound = props_fn_bound(ident, props_receiver(lt, props));
            let args = props.iter().map(|prop| render_field_init(source, prop));
            let render = quote!((self.__render)(#ident { #(#args),* }));
            RenderParts {
                header: quote!(#[doc(hidden)]),
                constructor,
                bound: quote!(where __Render: #bound),
                render,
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

fn builder_setter(builder: &Builder<'_>, prop: &Prop) -> TokenStream {
    let (vis, name) = (&builder.vis, &prop.name);
    let rest = builder.struct_update();
    match &prop.setter {
        Setter::Children => quote! {
            #vis fn #name(self, #name: impl ::maud::Render) -> Self {
                Self { #name: ::maud::Render::render(&#name), #rest }
            }
        },
        Setter::Flag => flag_setter(vis, name, rest.as_ref()),
        Setter::ForwardAttrs => TokenStream::new(),
        Setter::Class(ClassBorrow::Borrowed | ClassBorrow::Owned) => {
            class_setters(vis, rest.as_ref())
        }
        Setter::Value(spec) => builder.value_setter(prop, spec),
    }
}

fn props_receiver<'a>(lt: Option<&'a syn::Lifetime>, props: &[Prop]) -> PropsReceiver<'a> {
    match lt {
        None => PropsReceiver::Plain,
        Some(_)
            if props.iter().any(|p| matches!(p.setter, Setter::Class(ClassBorrow::Borrowed))) =>
        {
            PropsReceiver::HigherRankedClass
        }
        Some(lt) => PropsReceiver::Lifetime(lt),
    }
}

#[derive(Clone, Copy)]
enum PropsReceiver<'a> {
    Plain,
    Lifetime(&'a syn::Lifetime),
    HigherRankedClass,
}

fn props_fn_bound(struct_ident: &Ident, receiver: PropsReceiver<'_>) -> TokenStream {
    match receiver {
        PropsReceiver::HigherRankedClass => {
            quote!(for<'__sofi> ::core::ops::Fn(#struct_ident<'__sofi>) -> ::maud::Markup)
        }
        PropsReceiver::Lifetime(lt) => {
            quote!(::core::ops::Fn(#struct_ident<#lt>) -> ::maud::Markup)
        }
        PropsReceiver::Plain => quote!(::core::ops::Fn(#struct_ident) -> ::maud::Markup),
    }
}

fn render_field_init(builder: &Builder<'_>, prop: &Prop) -> TokenStream {
    let name = &prop.name;
    let val = render_argument(builder, prop);
    quote!(#name: #val)
}

fn attribute_forwarding(builder: &Builder<'_>) -> (TokenStream, TokenStream) {
    if builder.params.props.iter().any(|prop| matches!(prop.setter, Setter::ForwardAttrs)) {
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

fn render_argument(builder: &Builder<'_>, prop: &Prop) -> TokenStream {
    let name = &prop.name;
    match (&prop.storage, &prop.setter) {
        (Storage::Required(state), _) => {
            let has = builder.presence_trait_name(state);
            quote!(::core::clone::Clone::clone(#has::get(&self.#name)))
        }
        (Storage::Defaulted(_), Setter::Class(ClassBorrow::Borrowed)) => {
            quote!((!self.#name.is_empty()).then_some(self.#name.as_str()))
        }
        (Storage::Defaulted(_), Setter::Class(ClassBorrow::Owned)) => {
            quote!((!self.#name.is_empty()).then_some(::core::clone::Clone::clone(&self.#name)))
        }
        (
            Storage::Defaulted(_),
            Setter::Children | Setter::Flag | Setter::ForwardAttrs | Setter::Value(_),
        ) => quote!(::core::clone::Clone::clone(&self.#name)),
    }
}

impl Prop {
    fn state_param(&self) -> Option<&Ident> {
        match &self.storage {
            Storage::Required(state) => Some(state),
            Storage::Defaulted(_) => None,
        }
    }

    fn declaration(&self) -> TokenStream {
        let (name, value_type) = (&self.name, &self.value_type);
        match &self.storage {
            Storage::Required(state) => quote!(#name: #state),
            Storage::Defaulted(_) => quote!(#name: #value_type),
        }
    }

    fn initial(&self, unset: &Ident) -> TokenStream {
        let name = &self.name;
        match &self.storage {
            Storage::Required(_) => quote!(#name: #unset),
            Storage::Defaulted(initial) => quote!(#name: #initial),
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

// The macro cannot inspect derives. Infer grouped props only for one unannotated
// `props` binding whose by-value type path ends in `Props` with at most one lifetime.
fn infers_props(render_fn: &ItemFn) -> bool {
    let inputs = &render_fn.sig.inputs;
    let Some(FnArg::Typed(arg)) = inputs.first() else { return false };
    let syn::Pat::Ident(binding) = &*arg.pat else { return false };
    let Type::Path(ty) = &*arg.ty else { return false };
    inputs.len() == 1
        && arg.attrs.is_empty()
        && binding.ident == "props"
        && binding.by_ref.is_none()
        && binding.subpat.is_none()
        && ty.qself.is_none()
        && ty.path.segments.last().is_some_and(|segment| {
            segment.ident.to_string().ends_with("Props")
                && props_lifetime(&segment.arguments).is_ok()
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

fn expand_props_component(
    mut render_fn: ItemFn,
    crate_path: Option<&syn::Path>,
) -> Result<TokenStream> {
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
    let props_lifetime = props_lifetime(&last_seg.arguments)?;

    let mut clean_props_path = type_path.path.clone();
    if let Some(last) = clean_props_path.segments.last_mut() {
        last.arguments = PathArguments::None;
    }
    let vis = core::mem::replace(&mut render_fn.vis, Visibility::Inherited);
    let fn_name = &render_fn.sig.ident;
    let component_ident =
        local::builder_name(fn_name.to_string().trim_start_matches("r#"), '_', fn_name.span())?;
    let doc =
        format!("Local component built from `{fn_name}`. Rendering requires every mandatory prop.");
    let docs: Vec<_> = render_fn.attrs.extract_if(.., |attr| attr.path().is_ident("doc")).collect();

    let factory = facade_trait(crate_path);
    // A borrowed class lives only for the render call, even for an explicitly named lifetime.
    let (lifetime, renderer) = match props_lifetime {
        PropsLifetime::Borrowed => (
            Some(quote!(<'a>)),
            quote!(for<'__sofi> fn(#clean_props_path<'__sofi>) -> ::maud::Markup),
        ),
        PropsLifetime::None => (None, quote!(fn(#clean_props_path) -> ::maud::Markup)),
    };
    let props = quote!(#clean_props_path #lifetime);

    Ok(quote! {
        #render_fn
        #[doc = #doc]
        #(#docs)*
        #vis struct #component_ident;
        #[allow(dead_code, reason = "generated builder constructor may go unused")]
        impl #component_ident {
            /// A component with every optional prop at its default and every required prop unset.
            #vis fn new #lifetime () -> <#props as #factory>::Builder<#renderer> {
                <#props as #factory>::builder::<#renderer>(#fn_name)
            }
        }
    })
}

pub(crate) fn expand(args: &TokenStream, input: TokenStream) -> Result<TokenStream> {
    let mut render_fn: ItemFn = syn::parse2(input)?;
    let (mode, crate_path) = component_mode(args, &mut render_fn)?;
    validate_common_signature(&render_fn, mode)?;
    match mode {
        Mode::Grouped => expand_props_component(render_fn, crate_path.as_ref()),
        Mode::Positional => Ok(prepare_builder(&mut render_fn)?.emit()),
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
            factory: facade_trait(crate_path.as_ref()),
        },
        params,
    };
    Ok(builder.emit())
}

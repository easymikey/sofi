//! Resolve names, imports and type queries, binding and caching alias instances.

use std::{collections::BTreeSet, path::Path, rc::Rc};

#[cfg(test)]
use oxc_allocator::Allocator;
use oxc_ast::ast::{
    Expression, TSImportType, TSImportTypeQualifier, TSInterfaceHeritage, TSSignature, TSType,
    TSTypeName, TSTypeParameter, TSTypeQuery, TSTypeQueryExprName, TSTypeReference,
};
use oxc_span::{GetSpan, Span};
use sofi_codegen::ir::HostValue;
#[cfg(test)]
use sofi_codegen::ir::{Nullish, ValueKind, ValueType};

#[cfg(test)]
use crate::manifest::declarations::{Chain, LookupOutcome, ResolvedType};
#[cfg(test)]
use crate::model::eval::lower::to_type_analysis;
#[cfg(test)]
use crate::model::eval::root_eval_ctx;
#[cfg(test)]
use crate::model::{TypeCertainty, typescript::TypeAnalysis};
use crate::{
    manifest::declarations::{
        ArenaDeclarations, ArenaTarget, Declarations, Namespace, TargetQuery,
    },
    model::{
        eval::{
            BoundParam, EnvFrame, EvalCtx, EvalScope, EvalState, MAX_EVAL_DEPTH,
            builtin::eval_builtin_type,
            env_lookup,
            expression::{enum_object, eval_array, eval_const_expr, eval_ts_type},
            index::index_by_key,
            ir::{
                EvalObject, EvalType, EvalUnion, PropKey, eval_key, from_union_members,
                make_intersection,
            },
            object::eval_members,
            printer::format_ts_type,
            push_frame, record_cutoff, span_pair,
        },
        typescript::{TypeLookup, type_arguments, unparen},
        value_type::host_name_kind,
    },
};

const MAX_SELF_RECURSION: usize = 16;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::model::eval) enum BindingNamespace {
    Type,
    Value,
}

fn merge_packages<'a>(
    current: &[&'a Path],
    extra: &[&'a Path],
    declarations: &'a Declarations,
    file: Option<&'a Path>,
) -> Vec<&'a Path> {
    let from_file = file.and_then(|f| declarations.dependency_package(f));
    let set: BTreeSet<&'a Path> =
        current.iter().copied().chain(extra.iter().copied()).chain(from_file).collect();
    set.into_iter().collect()
}

pub(in crate::model::eval) fn single_named_ref_hint<'a>(
    scope: EvalScope<'_, '_, 'a>,
    arms: &[&'a TSType<'a>],
) -> Option<String> {
    let mut present = arms.iter().copied().filter(|arm| !is_ast_nullish_or_never(arm));
    let (Some(single), None) = (present.next(), present.next()) else { return None };
    let TSType::TSTypeReference(reference) = unparen(single) else { return None };
    named_ref_hint(scope, reference)
}

pub(in crate::model::eval) fn single_nested_ref_hint<'a>(
    scope: EvalScope<'_, '_, 'a>,
    ty: &'a TSType<'a>,
) -> Option<String> {
    named_ref_hint(scope, unique_reference(ty)?)
}

// Suspend only nonempty sibling slices. Flat unions and tail descents need no heap.
struct UnionCursor<'a> {
    remaining: &'a [TSType<'a>],
    parent: Option<Box<Self>>,
}

fn next_union_node<'a>(cursor: &mut UnionCursor<'a>) -> Option<&'a TSType<'a>> {
    let (head, rest) = cursor.remaining.split_first()?;
    let arm = unparen(head);
    cursor.remaining = rest;
    if let TSType::TSUnionType(union) = arm {
        suspend_siblings(cursor);
        cursor.remaining = &union.types;
    }
    if cursor.remaining.is_empty()
        && let Some(parent) = cursor.parent.take()
    {
        *cursor = *parent;
    }
    Some(arm)
}

fn suspend_siblings(cursor: &mut UnionCursor<'_>) {
    if !cursor.remaining.is_empty() {
        cursor.parent = Some(Box::new(UnionCursor {
            remaining: cursor.remaining,
            parent: cursor.parent.take(),
        }));
    }
}

fn unique_reference<'a>(ty: &'a TSType<'a>) -> Option<&'a TSTypeReference<'a>> {
    let mut cursor = UnionCursor { remaining: core::slice::from_ref(ty), parent: None };
    let mut present = core::iter::from_fn(|| next_union_node(&mut cursor))
        .filter(|arm| !matches!(arm, TSType::TSUnionType(_)) && !is_ast_nullish_or_never(arm));
    let result = match present.next() {
        Some(TSType::TSTypeReference(reference)) if present.next().is_none() => Some(&**reference),
        _ => None,
    };
    // Early exits must also discard suspended frames iteratively.
    while let Some(parent) = cursor.parent {
        cursor = *parent;
    }
    result
}

fn named_ref_hint<'a>(
    scope: EvalScope<'_, '_, 'a>,
    reference: &'a TSTypeReference<'a>,
) -> Option<String> {
    let TSTypeName::IdentifierReference(id) = &reference.type_name else {
        return None;
    };
    let name = id.name.as_str();
    let args = type_arguments(reference);
    if args.is_empty() && env_lookup(scope.env, name).is_some() {
        return None;
    }
    if matches!(name, "String" | "Number" | "Boolean" | "Array" | "ReadonlyArray") {
        return None;
    }
    let Some(arena) = scope.ctx.arena else {
        return (name == "ReferrerPolicy" && args.is_empty()).then(|| "ReferrerPolicy".to_owned());
    };
    let resolved_name = resolve_alias_display_name(arena, scope.ctx, name, None)?;
    let arg_texts: Vec<String> = args.iter().map(|arg| format_ts_type(arg, scope)).collect();
    Some(instance_name(&resolved_name, &arg_texts))
}

fn is_ast_nullish_or_never(ty: &TSType<'_>) -> bool {
    matches!(
        unparen(ty),
        TSType::TSNullKeyword(_) | TSType::TSUndefinedKeyword(_) | TSType::TSNeverKeyword(_)
    )
}

struct DisplayVisit<'p, 'a> {
    file: &'a Path,
    name: &'a str,
    parent: Option<&'p DisplayVisit<'p, 'a>>,
}

fn resolve_alias_display_name<'ar, 'a>(
    arena: &'ar ArenaDeclarations<'a>,
    ctx: &EvalCtx<'ar, 'a>,
    requested: &str,
    visited: Option<&DisplayVisit<'_, 'a>>,
) -> Option<String> {
    if core::iter::successors(visited, |v| v.parent).take(MAX_EVAL_DEPTH).count() >= MAX_EVAL_DEPTH
    {
        return None;
    }
    let Some(target) = resolve_target_in_ctx(arena, ctx, requested, BindingNamespace::Type) else {
        return (requested == "ReferrerPolicy").then(|| "ReferrerPolicy".to_owned());
    };
    let (file, name, params, body, source, packages) = match target {
        ArenaTarget::Enum { resolved_name, .. } | ArenaTarget::Interface { resolved_name, .. } => {
            return Some(resolved_name.to_owned());
        }
        ArenaTarget::Alias { file, resolved_name, params, body, source, packages } => {
            (file, resolved_name, params, body, source, packages)
        }
        ArenaTarget::Opaque
        | ArenaTarget::Cutoff
        | ArenaTarget::ValueType { .. }
        | ArenaTarget::ValueExpr { .. } => return None,
    };
    if core::iter::successors(visited, |v| v.parent).any(|v| v.file == file && v.name == name) {
        return None;
    }
    let target_name = unparameterized_ident_ref(params, body);
    let next_ctx = EvalCtx {
        allocator: ctx.allocator,
        arena: Some(arena),
        source,
        file: Some(file),
        packages,
        ..EvalCtx::default()
    };
    let next_visit = DisplayVisit { file, name, parent: visited };
    target_name
        .and_then(|forwarded| {
            resolve_alias_display_name(arena, &next_ctx, forwarded, Some(&next_visit))
        })
        .or_else(|| Some(name.to_owned()))
}

fn unparameterized_ident_ref<'a>(
    params: &[TSTypeParameter<'_>],
    body: &'a TSType<'a>,
) -> Option<&'a str> {
    if !params.is_empty() {
        return None;
    }
    let TSType::TSTypeReference(inner) = body.without_parenthesized() else {
        return None;
    };
    if inner.type_arguments.is_some() {
        return None;
    }
    let TSTypeName::IdentifierReference(inner_id) = &inner.type_name else {
        return None;
    };
    Some(inner_id.name.as_str())
}

fn instance_name(name: &str, arguments: &[String]) -> String {
    let words = arguments.iter().flat_map(|arg| arg.split(|c: char| !c.is_alphanumeric()));
    let capitalised = words.map(|word| {
        word.chars()
            .next()
            .map(|first| first.to_uppercase().chain(word.chars().skip(1)).collect::<String>())
    });
    std::iter::once(name.to_owned()).chain(capitalised.flatten()).collect()
}

#[derive(Debug)]
pub(in crate::model::eval) struct EvalChain<'a> {
    file: &'a Path,
    binding: EvalBinding<'a>,
    arg_keys: Option<Vec<String>>,
    parent: Option<Rc<EvalChain<'a>>>,
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
pub(in crate::model::eval) struct AliasCacheKey<'a> {
    file: &'a Path,
    name: &'a str,
    arg_keys: Vec<String>,
    // Equal types can have different spellings in rendered callbacks and host types.
    arg_texts: Vec<String>,
    packages: Vec<&'a Path>,
}

fn chain_depth(chain: Option<&Rc<EvalChain<'_>>>) -> usize {
    core::iter::successors(chain, |node| node.parent.as_ref()).take(MAX_EVAL_DEPTH).count()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EvalBinding<'a> {
    Type(&'a str),
    Value(Span),
}

fn chain_hits_cycle(
    chain: Option<&Rc<EvalChain<'_>>>,
    file: &Path,
    binding: EvalBinding<'_>,
    arg_keys: Option<&[String]>,
) -> bool {
    core::iter::successors(chain, |node| node.parent.as_ref())
        .filter(|node| node.file == file && node.binding == binding)
        .enumerate()
        .any(|(depth, node)| {
            depth >= MAX_SELF_RECURSION
                || (arg_keys.is_some() && node.arg_keys.as_deref() == arg_keys)
        })
}

pub(in crate::model::eval) fn eval_type_ref<'ar, 'a>(
    scope: EvalScope<'_, 'ar, 'a>,
    reference: &'a TSTypeReference<'a>,
    full_ty: &'a TSType<'a>,
    state: &mut EvalState<'ar, 'a>,
) -> EvalType<'a> {
    let args = type_arguments(reference);
    let TSTypeName::IdentifierReference(id) = &reference.type_name else {
        return EvalType::Unresolved;
    };
    let name = id.name.as_str();
    if args.is_empty()
        && let Some(bound) = env_lookup(scope.env, name)
    {
        return bound.val.clone();
    }
    match (name, args) {
        ("String", []) => return EvalType::String,
        ("Number", []) => return EvalType::Number,
        ("Boolean", []) => return EvalType::Boolean,
        ("Array" | "ReadonlyArray", [elem]) if !is_declared_in_ctx(scope.ctx, name) => {
            return eval_array(scope, elem, full_ty, state);
        }
        ("Array" | "ReadonlyArray", [_]) => {
            return eval_declared_or_builtin(scope, name, args, state);
        }
        _ => {}
    }
    if let Some(kind) = host_name_kind(name, args, None)
        && !is_declared_in_ctx(scope.ctx, name)
    {
        return EvalType::from(HostValue { kind, text: format_ts_type(full_ty, scope) });
    }
    eval_declared_or_builtin(scope, name, args, state)
}

fn eval_declared_or_builtin<'ar, 'a>(
    scope: EvalScope<'_, 'ar, 'a>,
    name: &str,
    raw_args: &'a [TSType<'a>],
    state: &mut EvalState<'ar, 'a>,
) -> EvalType<'a> {
    if let Some(arena) = scope.ctx.arena
        && let Some(target) = resolve_target_in_ctx(arena, scope.ctx, name, BindingNamespace::Type)
    {
        return eval_resolved_target(scope, target, raw_args, state);
    }
    eval_builtin_type(scope, name, raw_args, state)
}

pub(in crate::model::eval) fn package_fallback<'a>(ctx: &EvalCtx<'_, 'a>) -> Option<&'a Path> {
    let decls = ctx.arena?.declarations();
    let entry = decls.package_entry()?;
    ctx.file.is_none_or(|file| file != entry && decls.is_package_own(file)).then_some(entry)
}

fn is_declared_in_ctx(ctx: &EvalCtx<'_, '_>, name: &str) -> bool {
    let Some(arena) = ctx.arena else {
        return false;
    };
    let decls = arena.declarations();
    ctx.file.is_some_and(|file| decls.declares(file, name, None))
        || ctx
            .lookup
            .and_then(TypeLookup::declaration_file)
            .is_some_and(|df| decls.declares(df, name, None))
        || package_fallback(ctx).is_some_and(|entry| decls.declares_exported(entry, name, None))
}

fn resolve_target_in_ctx<'ar, 'a>(
    arena: &'ar ArenaDeclarations<'a>,
    ctx: &EvalCtx<'ar, 'a>,
    name: &str,
    ns: BindingNamespace,
) -> Option<ArenaTarget<'a>> {
    let (lex, exp) = match ns {
        BindingNamespace::Value => (Namespace::ValueLexical, Namespace::ValueExported),
        BindingNamespace::Type => (Namespace::Lexical, Namespace::Exported),
    };
    if let Some(ref_file) = referenced_file(ctx, name) {
        let query = TargetQuery { file: ref_file, name, namespace: exp };
        return arena.resolve_target(query, &ctx.packages);
    }
    let local = ctx
        .file
        .and_then(|file| resolve_in_file(arena, file, (name, lex), &ctx.packages))
        .or_else(|| {
            ctx.lookup
                .and_then(TypeLookup::declaration_file)
                .and_then(|df| resolve_in_file(arena, df, (name, lex), &ctx.packages))
        })
        .or_else(|| {
            package_fallback(ctx)
                .and_then(|entry| resolve_in_file(arena, entry, (name, exp), &ctx.packages))
        });
    local.or_else(|| {
        ctx.lookup
            .is_some_and(TypeLookup::is_package_range)
            .then(|| arena.resolve_declared_target(name, lex, &ctx.packages))
            .flatten()
    })
}

fn referenced_file<'a>(ctx: &EvalCtx<'_, 'a>, name: &str) -> Option<&'a Path> {
    ctx.arena?.path_key(&ctx.lookup?.referenced_file(name)?)
}

fn resolve_in_file<'a>(
    arena: &ArenaDeclarations<'a>,
    file: &Path,
    (name, namespace): (&str, Namespace),
    packages: &[&'a Path],
) -> Option<ArenaTarget<'a>> {
    let file_key = arena.path_key(file)?;
    let query = TargetQuery { file: file_key, name, namespace };
    arena.resolve_target(query, packages)
}

fn eval_resolved_target<'ar, 'a>(
    scope: EvalScope<'_, 'ar, 'a>,
    target: ArenaTarget<'a>,
    raw_args: &'a [TSType<'a>],
    state: &mut EvalState<'ar, 'a>,
) -> EvalType<'a> {
    let (file, name, params, body, source, packages) = match target {
        ArenaTarget::Enum { resolved_name, members } => {
            return from_union_members(
                members,
                (!resolved_name.is_empty()).then(|| resolved_name.to_owned()),
            );
        }
        ArenaTarget::Opaque => return EvalType::Opaque,
        ArenaTarget::Cutoff => return record_cutoff(state),
        ArenaTarget::Alias { file, resolved_name, params, body, source, packages } => {
            (file, resolved_name, params, TypeBody::Alias(body), source, packages)
        }
        ArenaTarget::Interface {
            file,
            resolved_name,
            params,
            extends,
            members,
            source,
            packages,
        } => (
            file,
            resolved_name,
            params,
            TypeBody::Interface { extends, members },
            source,
            packages,
        ),
        ArenaTarget::ValueType { .. } | ArenaTarget::ValueExpr { .. } => {
            return EvalType::Unresolved;
        }
    };
    let args = eval_call_args(scope, raw_args, state);
    let Some(arena) = scope.ctx.arena else { return EvalType::Unresolved };
    let declarations = arena.declarations();
    if args.len() > params.len() || declarations.exceeds_package_depth(file, &scope.ctx.packages) {
        return record_cutoff(state);
    }
    // A deep argument can still be evaluated, but cannot prove a cycle or a cache hit.
    let arg_keys: Option<Vec<_>> = args.iter().map(|a| eval_key(&a.val)).collect();
    let binding = EvalBinding::Type(name);
    if chain_depth(scope.chain) >= MAX_EVAL_DEPTH
        || chain_hits_cycle(scope.chain, file, binding, arg_keys.as_deref())
    {
        return record_cutoff(state);
    }
    let packages = merge_packages(&scope.ctx.packages, &packages, declarations, Some(file));
    let arg_texts: Vec<_> = args.iter().map(|a| a.text.clone()).collect();
    let (cache_key, uncached_args) = match (&body, &arg_keys) {
        (TypeBody::Alias(_), Some(keys)) => (
            Some(AliasCacheKey {
                file,
                name,
                arg_keys: keys.clone(),
                arg_texts,
                packages: packages.clone(),
            }),
            Vec::new(),
        ),
        (TypeBody::Interface { .. }, _) | (TypeBody::Alias(_), None) => (None, arg_texts),
    };
    if let Some(cached) = cache_key.as_ref().and_then(|key| state.alias_cache.get(key)) {
        return cached.clone();
    }
    let ctx = EvalCtx {
        allocator: Some(state.allocator),
        arena: scope.ctx.arena,
        source,
        file: Some(file),
        packages,
        ..EvalCtx::default()
    };
    let chain = Rc::new(EvalChain { file, binding, arg_keys, parent: scope.chain.cloned() });
    let base_scope = EvalScope { ctx: &ctx, env: None, chain: Some(&chain) };
    let Some(bound) = bind_alias_params(base_scope, params, args, state) else {
        return record_cutoff(state);
    };
    let body_scope = EvalScope { env: bound.env.as_ref(), ..base_scope };
    let result = match body {
        TypeBody::Alias(ty) => eval_ts_type(body_scope, ty, state),
        TypeBody::Interface { extends, members } => {
            eval_interface(body_scope, extends, members, state)
        }
    };
    let texts = cache_key.as_ref().map(|key| &key.arg_texts).unwrap_or(&uncached_args);
    let result = stamp_alias_name(result, name, texts);
    if let Some(key) = bound.into_cache_key(cache_key, state) {
        state.alias_cache.entry(key).or_insert_with(|| result.clone());
    }
    result
}

enum TypeBody<'a> {
    Alias(&'a TSType<'a>),
    Interface { extends: &'a [TSInterfaceHeritage<'a>], members: &'a [TSSignature<'a>] },
}

fn eval_call_args<'ar, 'a>(
    scope: EvalScope<'_, 'ar, 'a>,
    raw_args: &'a [TSType<'a>],
    state: &mut EvalState<'ar, 'a>,
) -> Vec<BoundParam<'a>> {
    raw_args
        .iter()
        .map(|arg| BoundParam {
            val: eval_ts_type(scope, arg, state),
            text: format_ts_type(arg, scope),
        })
        .collect()
}

pub(in crate::model::eval) fn stamp_alias_name<'a>(
    mut val: EvalType<'a>,
    name: &str,
    arg_texts: &[String],
) -> EvalType<'a> {
    if let EvalType::Object(EvalObject { name: slot, .. })
    | EvalType::Union(EvalUnion { name: slot, .. }) = &mut val
    {
        slot.get_or_insert_with(|| instance_name(name, arg_texts));
    }
    val
}

fn eval_interface<'ar, 'a>(
    scope: EvalScope<'_, 'ar, 'a>,
    extends: &'a [TSInterfaceHeritage<'a>],
    members: &'a [TSSignature<'a>],
    state: &mut EvalState<'ar, 'a>,
) -> EvalType<'a> {
    let bases: Vec<_> = extends.iter().map(|ext| eval_heritage(scope, ext, state)).collect();
    let own = if members.is_empty() && !bases.is_empty() {
        None
    } else {
        let span = members.first().map(|m| span_pair(m.span())).unwrap_or((0, 0));
        Some(EvalType::Object(eval_members(scope, members, span, state)))
    };
    make_intersection(bases.into_iter().chain(own), state)
}

fn eval_heritage<'ar, 'a>(
    scope: EvalScope<'_, 'ar, 'a>,
    ext: &'a TSInterfaceHeritage<'a>,
    state: &mut EvalState<'ar, 'a>,
) -> EvalType<'a> {
    let TSTypeName::IdentifierReference(id) = &ext.type_name else {
        return EvalType::Unresolved;
    };
    let args = ext.type_arguments.as_deref().map(|tp| tp.params.as_slice()).unwrap_or(&[]);
    let name = id.name.as_str();
    if args.is_empty()
        && let Some(bound) = env_lookup(scope.env, name)
    {
        return bound.val.clone();
    }
    eval_declared_or_builtin(scope, name, args, state)
}

struct BoundParams<'a> {
    env: Option<Rc<EnvFrame<'a>>>,
    before_cutoffs: usize,
}

impl<'a> BoundParams<'a> {
    fn into_cache_key(
        self,
        key: Option<AliasCacheKey<'a>>,
        state: &EvalState<'_, 'a>,
    ) -> Option<AliasCacheKey<'a>> {
        key.filter(|_| self.before_cutoffs == state.cutoff_hits)
    }
}

fn bind_alias_params<'ar, 'a>(
    base_scope: EvalScope<'_, 'ar, 'a>,
    params: &'a [TSTypeParameter<'a>],
    args: Vec<BoundParam<'a>>,
    state: &mut EvalState<'ar, 'a>,
) -> Option<BoundParams<'a>> {
    // Defaults evaluate in the current chain and may hit its limit before the body runs.
    let before_cutoffs = state.cutoff_hits;
    let mut iter = args.into_iter();
    params
        .iter()
        .try_fold(None, |env: Option<Rc<EnvFrame<'a>>>, param| {
            let step_scope = EvalScope { env: env.as_ref(), ..base_scope };
            let bound = next_param_value(step_scope, &mut iter, param, state)?;
            Some(Some(push_frame(env.as_ref(), vec![(param.name.name.as_str().to_owned(), bound)])))
        })
        .map(|env| BoundParams { env, before_cutoffs })
}

fn next_param_value<'ar, 'a>(
    scope: EvalScope<'_, 'ar, 'a>,
    iter: &mut std::vec::IntoIter<BoundParam<'a>>,
    param: &'a TSTypeParameter<'a>,
    state: &mut EvalState<'ar, 'a>,
) -> Option<BoundParam<'a>> {
    if let Some(arg) = iter.next() {
        return Some(arg);
    }
    let default = param.default.as_ref()?;
    Some(BoundParam {
        val: eval_ts_type(scope, default, state),
        text: format_ts_type(default, scope),
    })
}

pub(in crate::model::eval) fn eval_type_query<'ar, 'a>(
    scope: EvalScope<'_, 'ar, 'a>,
    query: &'a TSTypeQuery<'a>,
    state: &mut EvalState<'ar, 'a>,
) -> EvalType<'a> {
    if let TSTypeQueryExprName::TSImportType(imp) = &query.expr_name {
        return eval_import_common(scope, imp, BindingNamespace::Value, state);
    }
    query
        .expr_name
        .as_ts_type_name()
        .map(|name| eval_value_type_name(scope, name, state))
        .unwrap_or(EvalType::Opaque)
}

fn eval_value_type_name<'ar, 'a>(
    scope: EvalScope<'_, 'ar, 'a>,
    name: &'a TSTypeName<'a>,
    state: &mut EvalState<'ar, 'a>,
) -> EvalType<'a> {
    match name {
        TSTypeName::IdentifierReference(id) => eval_value_ident(scope, id.name.as_str(), state),
        TSTypeName::QualifiedName(qual) => {
            let base = eval_value_type_name(scope, &qual.left, state);
            index_by_key(&base, &PropKey::String(qual.right.name.as_str().to_owned()), state)
        }
        TSTypeName::ThisExpression(_) => EvalType::Opaque,
    }
}

fn eval_value_ident<'ar, 'a>(
    scope: EvalScope<'_, 'ar, 'a>,
    name: &str,
    state: &mut EvalState<'ar, 'a>,
) -> EvalType<'a> {
    let Some(arena) = scope.ctx.arena else {
        return EvalType::Unresolved;
    };
    let Some(target) = resolve_target_in_ctx(arena, scope.ctx, name, BindingNamespace::Value)
    else {
        return EvalType::Unresolved;
    };
    eval_value_target(scope, arena.declarations(), target, state)
}

fn eval_value_target<'ar, 'a>(
    scope: EvalScope<'_, 'ar, 'a>,
    declarations: &'a Declarations,
    target: ArenaTarget<'a>,
    state: &mut EvalState<'ar, 'a>,
) -> EvalType<'a> {
    let (file, source, packages, value) = match target {
        ArenaTarget::Enum { members, .. } => return enum_object(members),
        ArenaTarget::Opaque => return EvalType::Opaque,
        ArenaTarget::Cutoff => return record_cutoff(state),
        ArenaTarget::ValueType { file, body, source, packages } => {
            (file, source, packages, ValueBody::Type(body))
        }
        ArenaTarget::ValueExpr { file, expr, source, packages } => {
            (file, source, packages, ValueBody::Expr(expr))
        }
        ArenaTarget::Alias { .. } | ArenaTarget::Interface { .. } => return EvalType::Unresolved,
    };
    if declarations.exceeds_package_depth(file, &scope.ctx.packages) {
        return record_cutoff(state);
    }
    let packages = merge_packages(&scope.ctx.packages, &packages, declarations, Some(file));
    let ctx = EvalCtx {
        allocator: Some(state.allocator),
        arena: scope.ctx.arena,
        source,
        file: Some(file),
        packages,
        ..EvalCtx::default()
    };
    let binding = EvalBinding::Value(match value {
        ValueBody::Type(body) => body.span(),
        ValueBody::Expr(expr) => expr.span(),
    });
    if chain_depth(scope.chain) >= MAX_EVAL_DEPTH
        || chain_hits_cycle(scope.chain, file, binding, Some(&[]))
    {
        return record_cutoff(state);
    }
    let chain = Rc::new(EvalChain {
        file,
        binding,
        arg_keys: Some(Vec::new()),
        parent: scope.chain.cloned(),
    });
    let body_scope = EvalScope { ctx: &ctx, env: None, chain: Some(&chain) };
    match value {
        ValueBody::Type(body) => eval_ts_type(body_scope, body, state),
        ValueBody::Expr(expr) => eval_const_expr(body_scope, expr, state),
    }
}

enum ValueBody<'a> {
    Type(&'a TSType<'a>),
    Expr(&'a Expression<'a>),
}

pub(in crate::model::eval) fn eval_import_common<'ar, 'a>(
    scope: EvalScope<'_, 'ar, 'a>,
    imp: &'a TSImportType<'a>,
    ns: BindingNamespace,
    state: &mut EvalState<'ar, 'a>,
) -> EvalType<'a> {
    let (Some(file), Some(arena)) = (scope.ctx.file, scope.ctx.arena) else {
        return EvalType::Unresolved;
    };
    let declarations = arena.declarations();
    let specifier = imp.source.value.as_str();
    let Some(target_file) = declarations.resolve_import(file, specifier) else {
        return EvalType::Unresolved;
    };
    if declarations.exceeds_package_depth(target_file, &scope.ctx.packages) {
        return record_cutoff(state);
    }
    let Some(qualifier) = imp.qualifier.as_ref() else {
        return EvalType::Unresolved;
    };
    let args = imp.type_arguments.as_deref().map(|tp| tp.params.as_slice()).unwrap_or(&[]);
    eval_imported_qualifier((scope, arena), (target_file, ns), (qualifier, args), state)
}

fn eval_imported_qualifier<'ar, 'a>(
    (scope, arena): (EvalScope<'_, 'ar, 'a>, &'ar ArenaDeclarations<'a>),
    (file, ns): (&'a Path, BindingNamespace),
    (qualifier, raw_args): (&'a TSImportTypeQualifier<'a>, &'a [TSType<'a>]),
    state: &mut EvalState<'ar, 'a>,
) -> EvalType<'a> {
    match qualifier {
        TSImportTypeQualifier::Identifier(id) => {
            eval_imported_ident((scope, arena), (file, ns), (id.name.as_str(), raw_args), state)
        }
        TSImportTypeQualifier::QualifiedName(qual) => {
            let base =
                eval_imported_qualifier((scope, arena), (file, ns), (&qual.left, &[]), state);
            index_by_key(&base, &PropKey::String(qual.right.name.as_str().to_owned()), state)
        }
    }
}

fn eval_imported_ident<'ar, 'a>(
    (scope, arena): (EvalScope<'_, 'ar, 'a>, &'ar ArenaDeclarations<'a>),
    (file, ns): (&'a Path, BindingNamespace),
    (name, raw_args): (&'a str, &'a [TSType<'a>]),
    state: &mut EvalState<'ar, 'a>,
) -> EvalType<'a> {
    let namespace = match ns {
        BindingNamespace::Value => Namespace::ValueExported,
        BindingNamespace::Type => Namespace::Exported,
    };
    let Some(target) = resolve_in_file(arena, file, (name, namespace), &scope.ctx.packages) else {
        return EvalType::Unresolved;
    };
    if matches!(target, ArenaTarget::ValueType { .. } | ArenaTarget::ValueExpr { .. })
        || (ns == BindingNamespace::Value && matches!(target, ArenaTarget::Enum { .. }))
    {
        eval_value_target(scope, arena.declarations(), target, state)
    } else {
        eval_resolved_target(scope, target, raw_args, state)
    }
}

#[cfg(test)]
pub(crate) fn lookup_resolved<'a>(
    allocator: &'a Allocator,
    arena: &ArenaDeclarations<'a>,
    link: &Chain<'_>,
    caller: &TypeLookup<'_>,
) -> Option<ResolvedType> {
    let LookupOutcome::Resolved { name: Some(name), analysis } =
        lookup_analysis_in(allocator, arena, link, caller)
    else {
        return None;
    };
    (analysis.ty.kind.unmodelled().is_none() || analysis.ty.nullish != Nullish::Neither)
        .then_some((name, analysis.ty))
}

#[cfg(test)]
pub(crate) fn lookup_analysis_in<'a>(
    allocator: &'a Allocator,
    arena: &ArenaDeclarations<'a>,
    link: &Chain<'_>,
    caller: &TypeLookup<'_>,
) -> LookupOutcome {
    let Some(link_file) = arena.path_key(link.file) else {
        return LookupOutcome::Unresolved;
    };
    let Some(target) = arena.resolve_target(
        TargetQuery { file: link_file, name: link.name, namespace: link.namespace },
        &[],
    ) else {
        return LookupOutcome::Unresolved;
    };
    let mut state = EvalState::new(allocator, Some(arena));
    let empty_ctx = root_eval_ctx(allocator, arena, "", caller);
    let root_scope = EvalScope { ctx: &empty_ctx, env: None, chain: None };
    let (resolved_name, params) = match target {
        ArenaTarget::Opaque | ArenaTarget::Cutoff => return LookupOutcome::OpaqueOrCutoff,
        ArenaTarget::Enum { resolved_name, members } => {
            return LookupOutcome::Resolved {
                name: link.arguments.is_empty().then(|| resolved_name.to_owned()),
                analysis: TypeAnalysis {
                    ty: ValueType { kind: ValueKind::Union(members), nullish: Nullish::Neither },
                    lattice: TypeCertainty::Concrete,
                },
            };
        }
        ArenaTarget::Alias { resolved_name, params, .. }
        | ArenaTarget::Interface { resolved_name, params, .. } => (resolved_name, params),
        ArenaTarget::ValueType { .. } | ArenaTarget::ValueExpr { .. } => {
            return LookupOutcome::Unresolved;
        }
    };
    if !link.arguments.is_empty() || params.iter().any(|p| p.default.is_none()) {
        return LookupOutcome::OpaqueOrCutoff;
    }
    let is_alias = matches!(target, ArenaTarget::Alias { .. });
    let val = eval_resolved_target(root_scope, target, &[], &mut state);
    let mut analysis = to_type_analysis(val, || resolved_name.to_owned(), || None, &mut state);
    if is_alias && let ValueKind::Alias { members, .. } = analysis.ty.kind {
        analysis.ty.kind = ValueKind::Union(members);
    }
    let name = (analysis.ty.kind.unmodelled().is_none() || analysis.ty.nullish != Nullish::Neither)
        .then(|| resolved_name.to_owned());
    LookupOutcome::Resolved { name, analysis }
}

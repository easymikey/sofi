//! Unified Oxc arena TypeScript type-level evaluator for `typeof`, indexed access,
//! `keyof`, template literals, conditional `infer`, mapped types, utility aliases,
//! host-type classification, and JSON shape lowering.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
    path::Path,
    rc::Rc,
};

use oxc_allocator::Allocator;
use oxc_ast::ast::{
    ArrayExpressionElement, Expression, ObjectPropertyKind, PropertyKey, TSConditionalType,
    TSImportType, TSImportTypeQualifier, TSIndexSignature, TSIndexedAccessType, TSInferType,
    TSInterfaceHeritage, TSLiteral, TSMappedType, TSMappedTypeModifierOperator, TSOptionalType,
    TSPropertySignature, TSSignature, TSTemplateLiteralType, TSTupleElement, TSType, TSTypeName,
    TSTypeOperator, TSTypeOperatorOperator, TSTypeParameter, TSTypeParameterDeclaration,
    TSTypeQuery, TSTypeQueryExprName, TSTypeReference, TemplateElement,
};
use oxc_ast_visit::{Visit, walk};
use oxc_ecmascript::{PropName as _, StringToNumber as _, ToUint32 as _};
use oxc_span::{GetSpan, Span};
use oxc_syntax::number::ToJsString as _;

use super::{
    Field, HostKind, HostValue, JsonShape, Nullish, Presence, TypeAnalysis, TypeCertainty,
    UnionMember, ValueKind, ValueType,
    typescript::{
        TypeLookup, parse_type_in_arena, type_arguments, unparen, unparen_only, unparsed_analysis,
    },
    value_type::host_name_kind,
};
use crate::manifest::declarations::{
    ArenaDeclarations, ArenaTarget, Declarations, Namespace, TargetQuery,
};
#[cfg(test)]
use crate::manifest::declarations::{Chain, LookupOutcome, ResolvedType};

const MAX_EVAL_STEPS: usize = 32_768;
const MAX_EVAL_DEPTH: usize = 48;
const MAX_KEY_DEPTH: usize = 24;
const MAX_SELF_RECURSION: usize = 16;
const MAX_UNION_VARIANTS: usize = 4096;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
struct NumKey(u64);

fn number_literal<'a>(value: f64) -> EvalType<'a> {
    if !value.is_finite() {
        return EvalType::Unknown;
    }
    EvalType::NumberLit { text: value.to_js_string(), key: NumKey::from(value), label: None }
}

impl From<f64> for NumKey {
    fn from(value: f64) -> Self {
        match value {
            0.0 => Self(0),
            other => Self(other.to_bits()),
        }
    }
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug)]
struct PropKey {
    name: String,
    is_numeric: bool,
}

fn prop_key_string(name: String) -> PropKey {
    PropKey { name, is_numeric: false }
}

fn prop_key_numeric(name: String) -> PropKey {
    PropKey { name, is_numeric: true }
}

#[derive(Debug)]
struct NotLiteralKey;

impl TryFrom<&EvalType<'_>> for PropKey {
    type Error = NotLiteralKey;

    fn try_from(ty: &EvalType<'_>) -> Result<Self, Self::Error> {
        match ty {
            EvalType::StringLit { value, .. } => Ok(prop_key_string(value.clone())),
            EvalType::NumberLit { text, .. } => Ok(prop_key_numeric(text.clone())),
            EvalType::Never
            | EvalType::Null
            | EvalType::Undefined
            | EvalType::Any
            | EvalType::Unknown
            | EvalType::Unresolved
            | EvalType::Opaque
            | EvalType::Cutoff
            | EvalType::String
            | EvalType::Number
            | EvalType::Boolean
            | EvalType::Symbol
            | EvalType::ObjectKeyword
            | EvalType::Function(_)
            | EvalType::Host(..)
            | EvalType::BooleanLit(_)
            | EvalType::TemplatePattern(_)
            | EvalType::Union(_)
            | EvalType::Tuple(_)
            | EvalType::Array(_)
            | EvalType::Object(_) => Err(NotLiteralKey),
        }
    }
}

impl From<&PropKey> for EvalType<'_> {
    fn from(key: &PropKey) -> Self {
        let numeric = key.is_numeric.then(|| finite_number(&key.name)).flatten();
        match numeric {
            Some(num) => Self::NumberLit { text: key.name.clone(), key: num.into(), label: None },
            None => Self::StringLit { value: key.name.clone(), label: None },
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum HoleKind {
    String,
    Number,
    Boolean,
    Unknown,
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug)]
struct TemplatePattern {
    quasis: Vec<String>,
    holes: Vec<HoleKind>,
}

#[derive(Clone, Copy, Debug)]
enum FieldBody<'a> {
    Type(&'a TSType<'a>),
    Method,
}

#[derive(Clone, Debug)]
struct AstField<'a> {
    key: PropKey,
    optional: bool,
    body: FieldBody<'a>,
}

#[derive(Clone, Debug)]
struct ComputedField<'a> {
    key: PropKey,
    optional: bool,
    value: EvalType<'a>,
}

#[derive(Clone, Debug)]
struct MappedGroup<'a> {
    key: PropKey,
    optional: bool,
    inputs: Vec<EvalType<'a>>,
}

#[derive(Clone, Debug)]
enum ObjectLayer<'a> {
    Literal {
        chain: Option<Rc<EvalChain<'a>>>,
        fields: Vec<AstField<'a>>,
        index: BTreeMap<String, usize>,
        span_id: (u32, u32),
        file: Option<&'a Path>,
        source: &'a str,
        env: Option<Rc<EnvFrame<'a>>>,
        packages: Vec<&'a Path>,
    },
    Computed {
        fields: Vec<ComputedField<'a>>,
        index: BTreeMap<String, usize>,
    },
    Mapped {
        chain: Option<Rc<EvalChain<'a>>>,
        groups: Vec<MappedGroup<'a>>,
        index: BTreeMap<String, usize>,
        param: &'a str,
        body: Option<&'a TSType<'a>>,
        span_id: (u32, u32),
        file: Option<&'a Path>,
        source: &'a str,
        env: Option<Rc<EnvFrame<'a>>>,
        packages: Vec<&'a Path>,
    },
    IndexSig {
        key: Box<EvalType<'a>>,
        value: LazyValue<'a>,
    },
}

#[derive(Clone, Debug)]
enum LazyValue<'a> {
    Ast {
        chain: Option<Rc<EvalChain<'a>>>,
        body: &'a TSType<'a>,
        file: Option<&'a Path>,
        source: &'a str,
        env: Option<Rc<EnvFrame<'a>>>,
        packages: Vec<&'a Path>,
    },
}

#[derive(Clone, Debug, Default)]
struct EvalObject<'a> {
    name: Option<String>,
    layers: Vec<ObjectLayer<'a>>,
}

fn object_is_empty(obj: &EvalObject<'_>) -> bool {
    obj.layers.iter().all(layer_is_empty)
}

impl<'a> FromIterator<ComputedField<'a>> for EvalObject<'a> {
    fn from_iter<T: IntoIterator<Item = ComputedField<'a>>>(iter: T) -> Self {
        let fields: Vec<_> = iter.into_iter().collect();
        let index = fields.iter().enumerate().map(|(i, f)| (f.key.name.clone(), i)).collect();
        let layers = match fields.as_slice() {
            [] => Vec::new(),
            _ => vec![ObjectLayer::Computed { fields, index }],
        };
        Self { name: None, layers }
    }
}

fn object_with_index_sig<'a>(key: EvalType<'a>, value: LazyValue<'a>) -> EvalObject<'a> {
    EvalObject { name: None, layers: vec![ObjectLayer::IndexSig { key: Box::new(key), value }] }
}

fn layer_is_empty(layer: &ObjectLayer<'_>) -> bool {
    match layer {
        ObjectLayer::Literal { fields, .. } => fields.is_empty(),
        ObjectLayer::Computed { fields, .. } => fields.is_empty(),
        ObjectLayer::Mapped { groups, .. } => groups.is_empty(),
        ObjectLayer::IndexSig { .. } => false,
    }
}

#[derive(Clone, Debug)]
struct EvalTupleElem<'a> {
    ty: EvalType<'a>,
    optional: bool,
    rest: bool,
}

#[derive(Clone, Debug)]
struct EvalUnion<'a> {
    name: Option<String>,
    items: Vec<EvalType<'a>>,
}

#[derive(Clone, Debug)]
enum EvalType<'a> {
    Never,
    Null,
    Undefined,
    Any,
    Unknown,
    Unresolved,
    Opaque,
    Cutoff,
    String,
    Number,
    Boolean,
    Symbol,
    ObjectKeyword,
    Function(String),
    Host(HostKind, String),
    StringLit { value: String, label: Option<String> },
    NumberLit { text: String, key: NumKey, label: Option<String> },
    BooleanLit(bool),
    TemplatePattern(TemplatePattern),
    Union(EvalUnion<'a>),
    Tuple(Vec<EvalTupleElem<'a>>),
    Array(Box<EvalType<'a>>),
    Object(EvalObject<'a>),
}

#[derive(Clone, Debug)]
struct BoundParam<'a> {
    val: EvalType<'a>,
    text: String,
}

#[derive(Debug)]
struct EnvFrame<'a> {
    bindings: Vec<(String, BoundParam<'a>)>,
    parent: Option<Rc<EnvFrame<'a>>>,
}

fn env_lookup<'e, 'a>(env: Option<&'e Rc<EnvFrame<'a>>>, name: &str) -> Option<&'e BoundParam<'a>> {
    let frame = env?;
    if let Some((_, bound)) = frame.bindings.iter().rfind(|(n, _)| n == name) {
        return Some(bound);
    }
    env_lookup(frame.parent.as_ref(), name)
}

fn push_frame<'a>(
    parent: Option<&Rc<EnvFrame<'a>>>,
    bindings: Vec<(String, BoundParam<'a>)>,
) -> Rc<EnvFrame<'a>> {
    Rc::new(EnvFrame { bindings, parent: parent.cloned() })
}

struct EvalCtx<'ar, 'a> {
    arena: Option<&'ar ArenaDeclarations<'a>>,
    declarations: Option<&'a Declarations>,
    references: &'ar [crate::manifest::cem::Reference],
    declaration_file: Option<&'ar Path>,
    source: &'a str,
    file: Option<&'a Path>,
    package_range: bool,
    packages: Vec<&'a Path>,
}

#[derive(Clone, Copy)]
struct EvalScope<'r, 'ar, 'a> {
    ctx: &'r EvalCtx<'ar, 'a>,
    env: &'r Option<Rc<EnvFrame<'a>>>,
    chain: Option<&'r Rc<EvalChain<'a>>>,
}

#[derive(Debug)]
struct EvalChain<'a> {
    file: Option<&'a Path>,
    name: &'a str,
    arg_keys: Vec<String>,
    parent: Option<Rc<EvalChain<'a>>>,
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct AliasCacheKey<'a> {
    file: &'a Path,
    name: &'a str,
    arg_keys: Vec<String>,
    // Equal types can have different spellings in rendered callbacks and host types.
    arg_texts: Vec<String>,
    packages: Vec<&'a Path>,
}

#[derive(Default)]
struct EvalState<'ar, 'a> {
    steps: usize,
    shape_depth: usize,
    cutoff_hits: usize,
    arena: Option<&'ar ArenaDeclarations<'a>>,
    declarations: Option<&'a Declarations>,
    alias_cache: BTreeMap<AliasCacheKey<'a>, EvalType<'a>>,
}

fn tick_state(state: &mut EvalState<'_, '_>) -> bool {
    state.steps += 1;
    state.steps <= MAX_EVAL_STEPS
}

const fn record_cutoff<'a>(state: &mut EvalState<'_, '_>) -> EvalType<'a> {
    state.cutoff_hits += 1;
    EvalType::Cutoff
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum Extends {
    Always,
    Never,
    Unknown,
}

/// Evaluates an arbitrary TypeScript type text string inside `allocator`.
pub(crate) fn analyze_type_in_arena<'a>(
    allocator: &'a Allocator,
    arena: Option<&ArenaDeclarations<'a>>,
    text: &str,
    scope: Option<&TypeLookup<'_>>,
) -> TypeAnalysis {
    let Some((ast, source)) = parse_type_in_arena(allocator, text) else {
        return unparsed_analysis(text);
    };
    analyze_ast_in_arena(arena, ast, source, scope)
}

/// Evaluates an Oxc `&'a TSType<'a>` inside `allocator` to [`TypeAnalysis`].
pub(crate) fn analyze_ast_in_arena<'a>(
    arena: Option<&ArenaDeclarations<'a>>,
    ty: &'a TSType<'a>,
    source: &'a str,
    scope: Option<&TypeLookup<'_>>,
) -> TypeAnalysis {
    run_eval_single(arena, ty, source, scope)
}

/// Evaluates already-split union arm `&'a TSType<'a>` slices to [`TypeAnalysis`].
pub(crate) fn analyze_arms_in_arena<'a>(
    arena: Option<&ArenaDeclarations<'a>>,
    arms: &[&'a TSType<'a>],
    source: &'a str,
    scope: Option<&TypeLookup<'_>>,
) -> TypeAnalysis {
    let (ctx, env, mut state) = make_root_eval(arena, source, scope);
    let eval_scope = EvalScope { ctx: &ctx, env: &env, chain: None };
    let values = arms.iter().map(|member| eval_ts_type(eval_scope, member, &mut state));
    let combined = make_union(values);
    let non_nullish: Vec<&TSType<'a>> =
        arms.iter().copied().filter(|arm| !is_ast_nullish(arm)).collect();
    let fallback = format_union_arms(&non_nullish, source, eval_scope);
    let alias_hint = single_named_ref_hint(eval_scope, arms, &mut state);
    to_type_analysis(&combined, &fallback, alias_hint, &mut state)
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
    (!analysis.ty.kind.is_unknown() || analysis.ty.nullish != Nullish::Neither)
        .then_some((name, analysis.ty))
}

#[cfg(test)]
pub(crate) fn lookup_analysis_in<'a>(
    _allocator: &'a Allocator,
    arena: &ArenaDeclarations<'a>,
    link: &Chain<'_>,
    caller: &TypeLookup<'_>,
) -> LookupOutcome {
    let declarations = arena.declarations();
    let Some(link_file) = arena.path_key(link.file) else {
        return LookupOutcome::Unresolved;
    };
    let Some(target) = arena.resolve_type_target(
        TargetQuery { file: link_file, name: link.name, namespace: link.namespace },
        &[],
    ) else {
        return LookupOutcome::Unresolved;
    };
    let mut state =
        EvalState { arena: Some(arena), declarations: Some(declarations), ..EvalState::default() };
    let empty_ctx = root_eval_ctx(Some(arena), "", caller.file(), caller);
    let empty_env = None;
    let root_scope = EvalScope { ctx: &empty_ctx, env: &empty_env, chain: None };
    match target {
        ArenaTarget::Opaque | ArenaTarget::Cutoff => LookupOutcome::OpaqueOrCutoff,
        ArenaTarget::Enum { resolved_name, members } => LookupOutcome::Resolved {
            name: link.arguments.is_empty().then(|| resolved_name.to_owned()),
            analysis: TypeAnalysis {
                ty: ValueType { kind: ValueKind::Union(members), nullish: Nullish::Neither },
                lattice: TypeCertainty::CONCRETE,
                is_fn_type: false,
                is_never: false,
            },
        },
        ArenaTarget::Alias { file, resolved_name, params, body, source, packages } => {
            lookup_alias_outcome(
                root_scope,
                link,
                AliasDef { file, name: resolved_name, params, body, source, packages },
                &mut state,
            )
        }
        ArenaTarget::Interface {
            file,
            resolved_name,
            params,
            extends,
            members,
            source,
            packages,
        } => lookup_interface_outcome(
            root_scope,
            link,
            &InterfaceDef { file, name: resolved_name, params, extends, members, source, packages },
            &mut state,
        ),
        ArenaTarget::ValueType { .. } | ArenaTarget::ValueExpr { .. } => LookupOutcome::Unresolved,
    }
}

#[cfg(test)]
fn lookup_alias_outcome<'a>(
    root_scope: EvalScope<'_, 'a, 'a>,
    link: &Chain<'_>,
    def: AliasDef<'a>,
    state: &mut EvalState<'a, 'a>,
) -> LookupOutcome {
    if !link.arguments.is_empty() || def.params.iter().any(|p| p.default.is_none()) {
        return LookupOutcome::OpaqueOrCutoff;
    }
    let resolved_name = def.name;
    let val = eval_alias_call(root_scope, def, Vec::new(), state);
    let mut analysis = to_type_analysis(&val, resolved_name, None, state);
    if let ValueKind::Alias { members, .. } = analysis.ty.kind {
        analysis.ty.kind = ValueKind::Union(members);
    }
    let name = (!analysis.ty.kind.is_unknown() || analysis.ty.nullish != Nullish::Neither)
        .then(|| resolved_name.to_owned());
    LookupOutcome::Resolved { name, analysis }
}

#[cfg(test)]
fn lookup_interface_outcome<'a>(
    root_scope: EvalScope<'_, 'a, 'a>,
    link: &Chain<'_>,
    def: &InterfaceDef<'a>,
    state: &mut EvalState<'a, 'a>,
) -> LookupOutcome {
    if !link.arguments.is_empty() || def.params.iter().any(|p| p.default.is_none()) {
        return LookupOutcome::OpaqueOrCutoff;
    }
    let resolved_name = def.name;
    let val = eval_interface_call(root_scope, def, Vec::new(), state);
    let analysis = to_type_analysis(&val, resolved_name, None, state);
    let name = (!analysis.ty.kind.is_unknown() || analysis.ty.nullish != Nullish::Neither)
        .then(|| resolved_name.to_owned());
    LookupOutcome::Resolved { name, analysis }
}

fn make_root_eval<'ar, 'a>(
    arena: Option<&'ar ArenaDeclarations<'a>>,
    source: &'a str,
    scope: Option<&'ar TypeLookup<'_>>,
) -> (EvalCtx<'ar, 'a>, Option<Rc<EnvFrame<'a>>>, EvalState<'ar, 'a>) {
    let declarations = arena.map(ArenaDeclarations::declarations);
    let mut state = EvalState { arena, declarations, ..EvalState::default() };
    let (ctx, env) = match (arena, scope) {
        (Some(arena), Some(lookup)) => {
            let ctx = root_eval_ctx(Some(arena), source, lookup.file(), lookup);
            let env = bind_class_defaults(arena, &ctx, lookup.class_name(), &mut state);
            (ctx, env)
        }
        _ => (
            EvalCtx {
                arena,
                declarations,
                references: &[],
                declaration_file: None,
                source,
                file: None,
                package_range: false,
                packages: Vec::new(),
            },
            None,
        ),
    };
    (ctx, env, state)
}

fn root_eval_ctx<'ar, 'a>(
    arena: Option<&'ar ArenaDeclarations<'a>>,
    source: &'a str,
    file: &Path,
    lookup: &'ar TypeLookup<'_>,
) -> EvalCtx<'ar, 'a> {
    let declarations = arena.map(ArenaDeclarations::declarations);
    let resolved_file = arena.and_then(|a| a.path_key(file));
    let packages = declarations.and_then(|d| d.dependency_package(file)).into_iter().collect();
    EvalCtx {
        arena,
        declarations,
        references: lookup.references(),
        declaration_file: lookup.declaration_file(),
        source,
        file: resolved_file,
        package_range: lookup.is_package_range(),
        packages,
    }
}

fn bind_class_defaults<'ar, 'a>(
    arena: &'ar ArenaDeclarations<'a>,
    base_ctx: &EvalCtx<'ar, 'a>,
    class: Option<&str>,
    state: &mut EvalState<'ar, 'a>,
) -> Option<Rc<EnvFrame<'a>>> {
    let class = class?;
    let (decl_file, params, decl_source) = base_ctx
        .file
        .and_then(|file| arena.class_type_scope(file, class))
        .or_else(|| {
            base_ctx
                .declaration_file
                .and_then(|f| arena.path_key(f))
                .and_then(|f| arena.class_type_scope(f, class))
        })
        .or_else(|| {
            package_fallback(base_ctx)
                .and_then(|entry| arena.path_key(entry))
                .and_then(|entry| arena.class_type_scope(entry, class))
        })?;
    let decl_ctx = EvalCtx {
        arena: Some(arena),
        declarations: Some(arena.declarations()),
        references: &[],
        declaration_file: None,
        source: decl_source,
        file: Some(decl_file),
        package_range: false,
        packages: Vec::new(),
    };
    params.iter().fold(None, |env, param| {
        let name = param.name.name.as_str().to_owned();
        let scope = EvalScope { ctx: &decl_ctx, env: &env, chain: None };
        let bound = match param.default.as_ref() {
            Some(default) => BoundParam {
                val: eval_ts_type(scope, default, state),
                text: format_ts_type(default, decl_source, scope),
            },
            None => BoundParam { val: EvalType::Unknown, text: "unknown".to_owned() },
        };
        Some(push_frame(env.as_ref(), vec![(name, bound)]))
    })
}

fn run_eval_single<'ar, 'a>(
    arena: Option<&'ar ArenaDeclarations<'a>>,
    ty: &'a TSType<'a>,
    source: &'a str,
    scope: Option<&'ar TypeLookup<'_>>,
) -> TypeAnalysis {
    let (ctx, env, mut state) = make_root_eval(arena, source, scope);
    let eval_scope = EvalScope { ctx: &ctx, env: &env, chain: None };
    let value = eval_ts_type(eval_scope, ty, &mut state);
    let top_arms = super::typescript::union_members(ty);
    let non_nullish: Vec<&TSType<'a>> =
        top_arms.iter().copied().filter(|arm| !is_ast_nullish(arm)).collect();
    let fallback = if non_nullish.len() == top_arms.len() {
        format_ts_type(ty, source, eval_scope)
    } else {
        format_union_arms(&non_nullish, source, eval_scope)
    };
    let arms = flatten_ast_union(ty);
    let alias_hint = single_named_ref_hint(eval_scope, &arms, &mut state);
    to_type_analysis(&value, &fallback, alias_hint, &mut state)
}

fn flatten_ast_union<'a>(ty: &'a TSType<'a>) -> Vec<&'a TSType<'a>> {
    let unwrapped = unparen(ty);
    let TSType::TSUnionType(u) = unwrapped else {
        return vec![unwrapped];
    };
    u.types.iter().flat_map(flatten_ast_union).collect()
}

fn single_named_ref_hint<'ar, 'a>(
    scope: EvalScope<'_, 'ar, 'a>,
    arms: &[&'a TSType<'a>],
    _state: &mut EvalState<'ar, 'a>,
) -> Option<String> {
    let non_nullish: Vec<&TSType<'a>> =
        arms.iter().copied().filter(|arm| !is_ast_nullish_or_never(arm)).collect();
    let [single] = non_nullish.as_slice() else {
        return None;
    };
    let TSType::TSTypeReference(reference) = unparen(single) else {
        return None;
    };
    let TSTypeName::IdentifierReference(id) = &reference.type_name else {
        return None;
    };
    let name = id.name.as_str();
    let args = reference.type_arguments.as_deref().map(|tp| tp.params.as_slice()).unwrap_or(&[]);
    if args.is_empty() && env_lookup(scope.env.as_ref(), name).is_some() {
        return None;
    }
    if matches!(name, "String" | "Number" | "Boolean" | "Array" | "ReadonlyArray") {
        return None;
    }
    let Some(arena) = scope.ctx.arena else {
        return (name == "ReferrerPolicy" && args.is_empty()).then(|| "ReferrerPolicy".to_owned());
    };
    let resolved_name = resolve_alias_display_name(arena, scope.ctx, name, None)?;
    let arg_texts: Vec<String> =
        args.iter().map(|arg| format_ts_type(arg, scope.ctx.source, scope)).collect();
    Some(instance_name(&resolved_name, &arg_texts))
}

fn is_ast_nullish(ty: &TSType<'_>) -> bool {
    matches!(unparen(ty), TSType::TSNullKeyword(_) | TSType::TSUndefinedKeyword(_))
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
    name: &str,
    visited: Option<&DisplayVisit<'_, 'a>>,
) -> Option<String> {
    if core::iter::successors(visited, |v| v.parent).take(MAX_EVAL_DEPTH).count() >= MAX_EVAL_DEPTH
    {
        return None;
    }
    let Some(target) = resolve_target_in_ctx(arena, ctx, name, false) else {
        return (name == "ReferrerPolicy").then(|| "ReferrerPolicy".to_owned());
    };
    match target {
        ArenaTarget::Enum { resolved_name, .. } | ArenaTarget::Interface { resolved_name, .. } => {
            Some(resolved_name.to_owned())
        }
        ArenaTarget::Alias { file, resolved_name, params, body, source, packages } => {
            follow_alias_display(
                arena,
                AliasDef { file, name: resolved_name, params, body, source, packages },
                visited,
            )
        }
        ArenaTarget::Opaque
        | ArenaTarget::Cutoff
        | ArenaTarget::ValueType { .. }
        | ArenaTarget::ValueExpr { .. } => None,
    }
}

fn follow_alias_display<'a>(
    arena: &ArenaDeclarations<'a>,
    def: AliasDef<'a>,
    visited: Option<&DisplayVisit<'_, 'a>>,
) -> Option<String> {
    let seen = core::iter::successors(visited, |v| v.parent)
        .any(|v| v.file == def.file && v.name == def.name);
    if seen {
        return None;
    }
    if let Some(target_name) = unparameterized_ident_ref(def.params, def.body) {
        let next_ctx = EvalCtx {
            arena: Some(arena),
            declarations: Some(arena.declarations()),
            references: &[],
            declaration_file: None,
            source: def.source,
            file: Some(def.file),
            package_range: false,
            packages: def.packages,
        };
        let next_visit = DisplayVisit { file: def.file, name: def.name, parent: visited };
        let forwarded =
            resolve_alias_display_name(arena, &next_ctx, target_name, Some(&next_visit));
        return forwarded.or_else(|| Some(def.name.to_owned()));
    }
    Some(def.name.to_owned())
}

fn unparameterized_ident_ref<'a>(
    params: &[TSTypeParameter<'_>],
    body: &'a TSType<'a>,
) -> Option<&'a str> {
    if !params.is_empty() {
        return None;
    }
    let TSType::TSTypeReference(inner) = unparen_only(body) else {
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

/// Standard DOM `ReferrerPolicy` literal union when not shadowed by the package.
pub(super) fn referrer_policy_analysis() -> TypeAnalysis {
    const VALUES: &[&str] = &[
        "",
        "no-referrer",
        "no-referrer-when-downgrade",
        "origin",
        "origin-when-cross-origin",
        "same-origin",
        "strict-origin",
        "strict-origin-when-cross-origin",
        "unsafe-url",
    ];
    let members = VALUES
        .iter()
        .map(|value| UnionMember::StringLiteral { value: (*value).to_owned(), label: None })
        .collect();
    TypeAnalysis {
        ty: ValueType { kind: ValueKind::Union(members), nullish: Nullish::Neither },
        lattice: TypeCertainty::CONCRETE,
        is_fn_type: false,
        is_never: false,
    }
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

fn chain_depth(chain: Option<&Rc<EvalChain<'_>>>) -> usize {
    core::iter::successors(chain, |node| node.parent.as_ref()).take(MAX_EVAL_DEPTH).count()
}

fn chain_hits_cycle(
    chain: Option<&Rc<EvalChain<'_>>>,
    file: Option<&Path>,
    name: &str,
    arg_keys: &[String],
) -> bool {
    let same = |node: &&Rc<EvalChain<'_>>| node.file == file && node.name == name;
    let exact = core::iter::successors(chain, |node| node.parent.as_ref())
        .filter(same)
        .any(|node| node.arg_keys == arg_keys);
    let capped = core::iter::successors(chain, |node| node.parent.as_ref())
        .filter(same)
        .nth(MAX_SELF_RECURSION)
        .is_some();
    exact || capped
}

fn eval_key(ty: &EvalType<'_>, depth: usize) -> String {
    if depth > MAX_KEY_DEPTH {
        return "...".to_owned();
    }
    match ty {
        EvalType::Never => "!".to_owned(),
        EvalType::Null => "n".to_owned(),
        EvalType::Undefined => "u".to_owned(),
        EvalType::Any => "a".to_owned(),
        EvalType::Unknown => "?".to_owned(),
        EvalType::Unresolved => "R".to_owned(),
        EvalType::Opaque => "O".to_owned(),
        EvalType::Cutoff => "C".to_owned(),
        EvalType::String => "S".to_owned(),
        EvalType::Number => "N".to_owned(),
        EvalType::Boolean => "B".to_owned(),
        EvalType::Symbol => "Y".to_owned(),
        EvalType::ObjectKeyword => "K".to_owned(),
        EvalType::Function(t) => format!("F({t})"),
        EvalType::Host(kind, t) => format!("H({kind:?}:{t})"),
        EvalType::StringLit { value, .. } => format!("s:{value}"),
        EvalType::NumberLit { key: NumKey(bits), .. } => format!("d:{bits}"),
        EvalType::BooleanLit(b) => format!("b:{b}"),
        EvalType::TemplatePattern(p) => format!("T:{p:?}"),
        EvalType::Union(u) => join_keys("U", &u.items, depth),
        EvalType::Tuple(elems) => tuple_key(elems, depth),
        EvalType::Array(inner) => format!("A({})", eval_key(inner, depth + 1)),
        EvalType::Object(obj) => object_key(obj, depth + 1),
    }
}

fn tuple_key(elems: &[EvalTupleElem<'_>], depth: usize) -> String {
    let body = elems
        .iter()
        .map(|e| format!("{}:{}:{}", e.optional, e.rest, eval_key(&e.ty, depth + 1)))
        .collect::<Vec<_>>()
        .join(",");
    format!("P({body})")
}

fn join_keys(tag: &str, items: &[EvalType<'_>], depth: usize) -> String {
    let body = items.iter().map(|item| eval_key(item, depth + 1)).collect::<Vec<_>>().join("|");
    format!("{tag}({}:{})", items.len(), body)
}

fn file_key(file: Option<&Path>) -> String {
    file.map(|p| format!("{}", p.display())).unwrap_or_default()
}

fn env_key(env: Option<&Rc<EnvFrame<'_>>>, depth: usize) -> String {
    if depth > MAX_KEY_DEPTH {
        return "...".to_owned();
    }
    let Some(frame) = env else {
        return String::new();
    };
    let parent = env_key(frame.parent.as_ref(), depth);
    let here = frame
        .bindings
        .iter()
        .map(|(n, v)| format!("{n}={}", eval_key(&v.val, depth + 1)))
        .collect::<Vec<_>>()
        .join(",");
    if parent.is_empty() { here } else { format!("{parent};{here}") }
}

fn object_key(obj: &EvalObject<'_>, depth: usize) -> String {
    if depth > MAX_KEY_DEPTH {
        return "...".to_owned();
    }
    let parts: Vec<String> = obj.layers.iter().map(|layer| layer_key(layer, depth)).collect();
    format!("Obj({})", parts.join("+"))
}

struct LayerKeyMeta<'l, 'a> {
    span_id: (u32, u32),
    file: Option<&'a Path>,
    env: Option<&'l Rc<EnvFrame<'a>>>,
}

fn layer_key(layer: &ObjectLayer<'_>, depth: usize) -> String {
    match layer {
        ObjectLayer::Literal { fields, span_id, file, env, .. } => literal_layer_key(
            fields,
            &LayerKeyMeta { span_id: *span_id, file: *file, env: env.as_ref() },
            depth,
        ),
        ObjectLayer::Computed { fields, .. } => computed_layer_key(fields, depth),
        ObjectLayer::Mapped { groups, span_id, file, env, .. } => mapped_layer_key(
            groups,
            &LayerKeyMeta { span_id: *span_id, file: *file, env: env.as_ref() },
            depth,
        ),
        ObjectLayer::IndexSig { key, value } => index_sig_layer_key(key, value, depth),
    }
}

fn literal_layer_key(fields: &[AstField<'_>], meta: &LayerKeyMeta<'_, '_>, depth: usize) -> String {
    let names: Vec<String> =
        fields.iter().map(|f| format!("{}:{}", f.optional, f.key.name)).collect();
    format!(
        "L({},{},{},{}:{})",
        file_key(meta.file),
        meta.span_id.0,
        meta.span_id.1,
        env_key(meta.env, depth),
        names.join(",")
    )
}

fn computed_layer_key(fields: &[ComputedField<'_>], depth: usize) -> String {
    let parts: Vec<String> = fields
        .iter()
        .map(|f| format!("{}:{}:{}", f.optional, f.key.name, eval_key(&f.value, depth + 1)))
        .collect();
    format!("C({}:{})", fields.len(), parts.join(","))
}

fn mapped_layer_key(
    groups: &[MappedGroup<'_>],
    meta: &LayerKeyMeta<'_, '_>,
    depth: usize,
) -> String {
    let parts: Vec<String> = groups.iter().map(|g| mapped_group_key(g, depth)).collect();
    format!(
        "G({},{},{},{}:{}:{})",
        file_key(meta.file),
        meta.span_id.0,
        meta.span_id.1,
        env_key(meta.env, depth),
        groups.len(),
        parts.join(",")
    )
}

fn mapped_group_key(group: &MappedGroup<'_>, depth: usize) -> String {
    let inputs = group.inputs.iter().map(|v| eval_key(v, depth + 1)).collect::<Vec<_>>().join(";");
    format!("{}:{}:{}:[{}]", group.optional, group.key.name, group.inputs.len(), inputs)
}

fn index_sig_layer_key(key: &EvalType<'_>, value: &LazyValue<'_>, depth: usize) -> String {
    let LazyValue::Ast { body, file, env, .. } = value;
    let span = body.span();
    format!(
        "I({},{},{},{},{})",
        eval_key(key, depth + 1),
        file_key(*file),
        span.start,
        span.end,
        env_key(env.as_ref(), depth),
    )
}

fn eval_ts_type<'ar, 'a>(
    scope: EvalScope<'_, 'ar, 'a>,
    ty: &'a TSType<'a>,
    state: &mut EvalState<'ar, 'a>,
) -> EvalType<'a> {
    if !tick_state(state) {
        return record_cutoff(state);
    }
    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "remaining TS AST variants are non-modelled opaque types"
    )]
    match unparen(ty) {
        TSType::TSStringKeyword(_) => EvalType::String,
        TSType::TSNumberKeyword(_) | TSType::TSBigIntKeyword(_) => EvalType::Number,
        TSType::TSBooleanKeyword(_) => EvalType::Boolean,
        TSType::TSNullKeyword(_) => EvalType::Null,
        TSType::TSUndefinedKeyword(_) | TSType::TSVoidKeyword(_) => EvalType::Undefined,
        TSType::TSNeverKeyword(_) => EvalType::Never,
        TSType::TSAnyKeyword(_) => EvalType::Any,
        TSType::TSUnknownKeyword(_) | TSType::TSIntrinsicKeyword(_) => EvalType::Unknown,
        TSType::TSSymbolKeyword(_) => EvalType::Symbol,
        TSType::TSObjectKeyword(_) => EvalType::ObjectKeyword,
        TSType::TSLiteralType(lit) => eval_lit(&lit.literal),
        TSType::TSTemplateLiteralType(tpl) => eval_tpl_lit(scope, tpl, state),
        TSType::TSArrayType(arr) => eval_array(scope, &arr.element_type, ty, state),
        TSType::TSTupleType(tuple) => eval_tuple(scope, &tuple.element_types, state),
        TSType::TSTypeLiteral(lit) => {
            EvalType::Object(eval_members(scope, &lit.members, span_pair(lit.span), state))
        }
        TSType::TSFunctionType(_) | TSType::TSConstructorType(_) => {
            EvalType::Function(format_ts_type(ty, scope.ctx.source, scope))
        }
        TSType::TSUnionType(u) => {
            let items = u.types.iter().map(|t| eval_ts_type(scope, t, state));
            make_union(items)
        }
        TSType::TSIntersectionType(i) => {
            let items = i.types.iter().map(|t| eval_ts_type(scope, t, state));
            make_intersection(items)
        }
        TSType::TSTypeReference(reference) => eval_type_ref(scope, reference, ty, state),
        TSType::TSTypeQuery(query) => eval_type_query(scope, query, state),
        TSType::TSIndexedAccessType(access) => eval_indexed_access(scope, access, state),
        TSType::TSTypeOperatorType(op) => eval_operator(scope, op, state),
        TSType::TSMappedType(mapped) => eval_mapped(scope, mapped, state),
        TSType::TSConditionalType(cond) => eval_conditional(scope, cond, state),
        TSType::TSImportType(imp) => eval_import_type(scope, imp, state),
        TSType::TSParenthesizedType(p) => eval_ts_type(scope, &p.type_annotation, state),
        _ => EvalType::Opaque,
    }
}

const fn span_pair(span: Span) -> (u32, u32) {
    (span.start, span.end)
}

fn eval_lit<'a>(lit: &TSLiteral<'a>) -> EvalType<'a> {
    match lit {
        TSLiteral::StringLiteral(s) => {
            EvalType::StringLit { value: s.value.as_str().to_owned(), label: None }
        }
        TSLiteral::NumericLiteral(n) => number_literal(n.value),
        TSLiteral::BooleanLiteral(b) => EvalType::BooleanLit(b.value),
        TSLiteral::BigIntLiteral(bi) => {
            EvalType::StringLit { value: bi.value.as_str().to_owned(), label: None }
        }
        TSLiteral::TemplateLiteral(tpl) => {
            let value = tpl.quasis.first().map(tpl_quasi_str).unwrap_or_default();
            EvalType::StringLit { value, label: None }
        }
        TSLiteral::UnaryExpression(u) => {
            crate::numbers::unary(u).map(number_literal).unwrap_or(EvalType::Unknown)
        }
    }
}

fn eval_array<'ar, 'a>(
    scope: EvalScope<'_, 'ar, 'a>,
    elem_ty: &'a TSType<'a>,
    array_ty: &'a TSType<'a>,
    state: &mut EvalState<'ar, 'a>,
) -> EvalType<'a> {
    let inner = eval_ts_type(scope, elem_ty, state);
    if matches!(inner, EvalType::Host(..)) {
        return EvalType::Host(HostKind::Opaque, format_ts_type(array_ty, scope.ctx.source, scope));
    }
    EvalType::Array(Box::new(inner))
}

fn eval_tuple<'ar, 'a>(
    scope: EvalScope<'_, 'ar, 'a>,
    elements: &'a [TSTupleElement<'a>],
    state: &mut EvalState<'ar, 'a>,
) -> EvalType<'a> {
    if elements.iter().any(|e| matches!(e, TSTupleElement::TSNamedTupleMember(_))) {
        return EvalType::Opaque;
    }
    EvalType::Tuple(elements.iter().flat_map(|item| eval_tuple_elem(scope, item, state)).collect())
}

fn eval_tuple_elem<'ar, 'a>(
    scope: EvalScope<'_, 'ar, 'a>,
    item: &'a TSTupleElement<'a>,
    state: &mut EvalState<'ar, 'a>,
) -> Vec<EvalTupleElem<'a>> {
    if let TSTupleElement::TSOptionalType(opt) = item {
        return vec![EvalTupleElem {
            ty: eval_ts_type(scope, &opt.type_annotation, state),
            optional: true,
            rest: false,
        }];
    }
    if let TSTupleElement::TSRestType(rest) = item {
        #[expect(
            clippy::wildcard_enum_match_arm,
            reason = "non-tuple and non-array rest elements stay a single rest element"
        )]
        return match eval_ts_type(scope, &rest.type_annotation, state) {
            EvalType::Tuple(items) => items,
            EvalType::Array(elem) => vec![EvalTupleElem { ty: *elem, optional: false, rest: true }],
            other => vec![EvalTupleElem { ty: other, optional: false, rest: true }],
        };
    }
    item.as_ts_type()
        .map(|ts_ty| EvalTupleElem {
            ty: eval_ts_type(scope, unparen(ts_ty), state),
            optional: false,
            rest: false,
        })
        .into_iter()
        .collect()
}

fn eval_members<'ar, 'a>(
    scope: EvalScope<'_, 'ar, 'a>,
    members: &'a [TSSignature<'a>],
    span_id: (u32, u32),
    state: &mut EvalState<'ar, 'a>,
) -> EvalObject<'a> {
    if let [TSSignature::TSIndexSignature(index)] = members {
        return eval_index_sig_object(scope, index, state);
    }
    let has_index = members.iter().any(|m| matches!(m, TSSignature::TSIndexSignature(_)));
    if has_index {
        return eval_mixed_lit_members(scope, (members, span_id), state);
    }
    let fields: Vec<AstField<'a>> = members.iter().filter_map(ast_field_from_member).collect();
    let index = fields.iter().enumerate().map(|(i, f)| (f.key.name.clone(), i)).collect();
    let layer = ObjectLayer::Literal {
        chain: scope.chain.cloned(),
        fields,
        index,
        span_id,
        file: scope.ctx.file,
        source: scope.ctx.source,
        env: scope.env.clone(),
        packages: scope.ctx.packages.clone(),
    };
    EvalObject { name: None, layers: vec![layer] }
}

fn eval_index_sig_object<'ar, 'a>(
    scope: EvalScope<'_, 'ar, 'a>,
    index: &'a TSIndexSignature<'a>,
    state: &mut EvalState<'ar, 'a>,
) -> EvalObject<'a> {
    let key = eval_ts_type(scope, &index.parameter.type_annotation.type_annotation, state);
    let value = LazyValue::Ast {
        chain: scope.chain.cloned(),
        body: &index.type_annotation.type_annotation,
        file: scope.ctx.file,
        source: scope.ctx.source,
        env: scope.env.clone(),
        packages: scope.ctx.packages.clone(),
    };
    object_with_index_sig(key, value)
}

fn eval_mixed_lit_members<'ar, 'a>(
    scope: EvalScope<'_, 'ar, 'a>,
    (members, span_id): (&'a [TSSignature<'a>], (u32, u32)),
    state: &mut EvalState<'ar, 'a>,
) -> EvalObject<'a> {
    let lit_layer = literal_layer(scope, members, span_id);
    let sig_layers = members
        .iter()
        .filter_map(index_sig_member)
        .flat_map(|ix| eval_index_sig_object(scope, ix, state).layers);
    EvalObject { name: None, layers: lit_layer.into_iter().chain(sig_layers).collect() }
}

fn index_sig_member<'a>(m: &'a TSSignature<'a>) -> Option<&'a TSIndexSignature<'a>> {
    let TSSignature::TSIndexSignature(ix) = m else {
        return None;
    };
    Some(ix)
}

fn literal_layer<'a>(
    scope: EvalScope<'_, '_, 'a>,
    members: &'a [TSSignature<'a>],
    span_id: (u32, u32),
) -> Option<ObjectLayer<'a>> {
    let fields: Vec<AstField<'a>> = members.iter().filter_map(ast_field_from_member).collect();
    if fields.is_empty() {
        return None;
    }
    let index = fields.iter().enumerate().map(|(i, f)| (f.key.name.clone(), i)).collect();
    Some(ObjectLayer::Literal {
        chain: scope.chain.cloned(),
        fields,
        index,
        span_id,
        file: scope.ctx.file,
        source: scope.ctx.source,
        env: scope.env.clone(),
        packages: scope.ctx.packages.clone(),
    })
}

fn ast_field_from_member<'a>(member: &'a TSSignature<'a>) -> Option<AstField<'a>> {
    match member {
        TSSignature::TSPropertySignature(prop) => ast_prop_sig(prop),
        TSSignature::TSMethodSignature(method) => {
            let key = prop_key(&method.key, method.computed)?;
            Some(AstField { key, optional: false, body: FieldBody::Method })
        }
        TSSignature::TSIndexSignature(_)
        | TSSignature::TSCallSignatureDeclaration(_)
        | TSSignature::TSConstructSignatureDeclaration(_) => None,
    }
}

fn ast_prop_sig<'a>(prop: &'a TSPropertySignature<'a>) -> Option<AstField<'a>> {
    let key = prop_key(&prop.key, prop.computed)?;
    let body = &prop.type_annotation.as_ref()?.type_annotation;
    Some(AstField { key, optional: prop.optional, body: FieldBody::Type(body) })
}

fn prop_key(key: &PropertyKey<'_>, computed: bool) -> Option<PropKey> {
    if let PropertyKey::NumericLiteral(n) = key {
        return n.value.is_finite().then(|| prop_key_numeric(n.value.to_js_string()));
    }
    if !computed || matches!(key, PropertyKey::StringLiteral(_)) {
        return key.prop_name().map(|(name, _)| prop_key_string(name.to_owned()));
    }
    None
}

fn eval_type_ref<'ar, 'a>(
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
        && let Some(bound) = env_lookup(scope.env.as_ref(), name)
    {
        return bound.val.clone();
    }
    eval_named_type(scope, name, (args, full_ty), state)
}

fn eval_named_type<'ar, 'a>(
    scope: EvalScope<'_, 'ar, 'a>,
    name: &'a str,
    (raw_args, full_ty): (&'a [TSType<'a>], &'a TSType<'a>),
    state: &mut EvalState<'ar, 'a>,
) -> EvalType<'a> {
    let declared = is_declared_in_ctx(scope.ctx, name);
    if !declared && let Some(host) = eval_host_ref(scope, name, (raw_args, full_ty), state) {
        return host;
    }
    match (name, raw_args) {
        ("String", []) => return EvalType::String,
        ("Number", []) => return EvalType::Number,
        ("Boolean", []) => return EvalType::Boolean,
        ("Array" | "ReadonlyArray", [elem]) if !declared => {
            return eval_array(scope, elem, full_ty, state);
        }
        _ => {}
    }
    if let Some(arena) = scope.ctx.arena
        && let Some(target) = resolve_target_in_ctx(arena, scope.ctx, name, false)
    {
        return eval_resolved_target(scope, target, raw_args, state);
    }
    eval_builtin_type(scope, name, raw_args, state)
}

fn eval_host_ref<'ar, 'a>(
    scope: EvalScope<'_, 'ar, 'a>,
    name: &str,
    (raw_args, full_ty): (&'a [TSType<'a>], &'a TSType<'a>),
    state: &mut EvalState<'ar, 'a>,
) -> Option<EvalType<'a>> {
    if matches!(name, "Array" | "ReadonlyArray")
        && let [elem] = raw_args
    {
        return eval_host_array_elem(scope, elem, full_ty, state);
    }
    let kind = host_name_kind(name, raw_args, None)?;
    if kind == HostKind::Function {
        return Some(EvalType::Function(format_ts_type(full_ty, scope.ctx.source, scope)));
    }
    Some(EvalType::Host(kind, format_ts_type(full_ty, scope.ctx.source, scope)))
}

fn eval_host_array_elem<'ar, 'a>(
    scope: EvalScope<'_, 'ar, 'a>,
    elem: &'a TSType<'a>,
    full_ty: &'a TSType<'a>,
    state: &mut EvalState<'ar, 'a>,
) -> Option<EvalType<'a>> {
    let inner = eval_ts_type(scope, elem, state);
    matches!(inner, EvalType::Host(..))
        .then(|| EvalType::Host(HostKind::Opaque, format_ts_type(full_ty, scope.ctx.source, scope)))
}

fn package_fallback<'a>(ctx: &EvalCtx<'_, 'a>) -> Option<&'a Path> {
    let decls = ctx.declarations?;
    let entry = decls.package_entry()?;
    ctx.file.is_none_or(|file| file != entry && decls.is_package_own(file)).then_some(entry)
}

fn is_declared_in_ctx(ctx: &EvalCtx<'_, '_>, name: &str) -> bool {
    let Some(decls) = ctx.declarations else {
        return false;
    };
    ctx.file.is_some_and(|file| decls.declares(file, name, None))
        || ctx.declaration_file.is_some_and(|df| decls.declares(df, name, None))
        || package_fallback(ctx).is_some_and(|entry| decls.declares_exported(entry, name, None))
}

fn resolve_target_in_ctx<'ar, 'a>(
    arena: &'ar ArenaDeclarations<'a>,
    ctx: &EvalCtx<'ar, 'a>,
    name: &str,
    is_value: bool,
) -> Option<ArenaTarget<'a>> {
    let (lex, exp) = if is_value {
        (Namespace::ValueLexical, Namespace::ValueExported)
    } else {
        (Namespace::Lexical, Namespace::Exported)
    };
    if let Some(ref_file) = referenced_file(ctx, name) {
        return resolve_in_file(arena, ref_file, (name, exp), &ctx.packages);
    }
    let local = ctx
        .file
        .and_then(|file| resolve_in_file(arena, file, (name, lex), &ctx.packages))
        .or_else(|| {
            ctx.declaration_file
                .and_then(|df| resolve_in_file(arena, df, (name, lex), &ctx.packages))
        })
        .or_else(|| {
            package_fallback(ctx)
                .and_then(|entry| resolve_in_file(arena, entry, (name, exp), &ctx.packages))
        });
    local.or_else(|| {
        ctx.package_range.then(|| arena.resolve_declared_target(name, lex, &ctx.packages)).flatten()
    })
}

fn referenced_file<'a>(ctx: &EvalCtx<'_, 'a>, name: &str) -> Option<&'a Path> {
    let arena = ctx.arena?;
    let decls = ctx.declarations?;
    let module = ctx
        .references
        .iter()
        .find(|r| r.name == name && r.package.is_none())
        .and_then(|r| r.module.as_deref())?;
    let entry = decls.entry(module);
    arena.path_key(&entry)
}

fn resolve_in_file<'a>(
    arena: &ArenaDeclarations<'a>,
    file: &Path,
    (name, namespace): (&str, Namespace),
    packages: &[&'a Path],
) -> Option<ArenaTarget<'a>> {
    let file_key = arena.path_key(file)?;
    let query = TargetQuery { file: file_key, name, namespace };
    if is_value_ns(namespace) {
        arena.resolve_value_target(query, packages)
    } else {
        arena.resolve_type_target(query, packages)
    }
}

const fn is_value_ns(ns: Namespace) -> bool {
    matches!(ns, Namespace::ValueLexical | Namespace::ValueExported)
}

fn eval_resolved_target<'ar, 'a>(
    scope: EvalScope<'_, 'ar, 'a>,
    target: ArenaTarget<'a>,
    raw_args: &'a [TSType<'a>],
    state: &mut EvalState<'ar, 'a>,
) -> EvalType<'a> {
    match target {
        ArenaTarget::Enum { resolved_name, members } => from_union_members(
            members,
            (!resolved_name.is_empty()).then(|| resolved_name.to_owned()),
        ),
        ArenaTarget::Opaque => EvalType::Opaque,
        ArenaTarget::Cutoff => record_cutoff(state),
        ArenaTarget::Alias { file, resolved_name, params, body, source, packages } => {
            let evaluated_args = eval_call_args(scope, raw_args, state);
            eval_alias_call(
                scope,
                AliasDef { file, name: resolved_name, params, body, source, packages },
                evaluated_args,
                state,
            )
        }
        ArenaTarget::Interface {
            file,
            resolved_name,
            params,
            extends,
            members,
            source,
            packages,
        } => {
            let evaluated_args = eval_call_args(scope, raw_args, state);
            eval_interface_call(
                scope,
                &InterfaceDef {
                    file,
                    name: resolved_name,
                    params,
                    extends,
                    members,
                    source,
                    packages,
                },
                evaluated_args,
                state,
            )
        }
        ArenaTarget::ValueType { .. } | ArenaTarget::ValueExpr { .. } => EvalType::Unresolved,
    }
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
            text: format_ts_type(arg, scope.ctx.source, scope),
        })
        .collect()
}

struct AliasDef<'a> {
    file: &'a Path,
    name: &'a str,
    params: &'a [TSTypeParameter<'a>],
    body: &'a TSType<'a>,
    source: &'a str,
    packages: Vec<&'a Path>,
}

struct AliasCall<'a> {
    args: Vec<BoundParam<'a>>,
    arg_keys: Vec<String>,
    cache_key: AliasCacheKey<'a>,
}

fn eval_alias_call<'ar, 'a>(
    scope: EvalScope<'_, 'ar, 'a>,
    mut def: AliasDef<'a>,
    args: Vec<BoundParam<'a>>,
    state: &mut EvalState<'ar, 'a>,
) -> EvalType<'a> {
    let Some(declarations) = scope.ctx.declarations else {
        return EvalType::Unresolved;
    };
    if args.len() > def.params.len()
        || declarations.exceeds_package_depth(def.file, &scope.ctx.packages)
    {
        return record_cutoff(state);
    }
    let arg_texts: Vec<String> = args.iter().map(|a| a.text.clone()).collect();
    let arg_keys: Vec<String> = args.iter().map(|a| eval_key(&a.val, 0)).collect();
    if chain_depth(scope.chain) >= MAX_EVAL_DEPTH
        || chain_hits_cycle(scope.chain, Some(def.file), def.name, &arg_keys)
    {
        return record_cutoff(state);
    }
    let next_packages =
        merge_packages(&scope.ctx.packages, &def.packages, declarations, Some(def.file));
    let cache_key = AliasCacheKey {
        file: def.file,
        name: def.name,
        arg_keys: arg_keys.clone(),
        arg_texts,
        packages: next_packages.clone(),
    };
    if let Some(cached) = state.alias_cache.get(&cache_key) {
        return cached.clone();
    }
    def.packages = next_packages;
    eval_uncached_alias(scope, def, AliasCall { args, arg_keys, cache_key }, state)
}

fn stamp_alias_name<'a>(mut val: EvalType<'a>, name: &str, arg_texts: &[String]) -> EvalType<'a> {
    if let EvalType::Object(ref mut obj) = val
        && obj.name.is_none()
    {
        obj.name = Some(instance_name(name, arg_texts));
    } else if let EvalType::Union(ref mut u) = val
        && u.name.is_none()
    {
        u.name = Some(instance_name(name, arg_texts));
    }
    val
}

fn eval_uncached_alias<'ar, 'a>(
    scope: EvalScope<'_, 'ar, 'a>,
    def: AliasDef<'a>,
    call: AliasCall<'a>,
    state: &mut EvalState<'ar, 'a>,
) -> EvalType<'a> {
    let next_ctx = EvalCtx {
        arena: scope.ctx.arena,
        declarations: scope.ctx.declarations,
        references: &[],
        declaration_file: None,
        source: def.source,
        file: Some(def.file),
        package_range: false,
        packages: def.packages,
    };
    let next_chain = Rc::new(EvalChain {
        file: Some(def.file),
        name: def.name,
        arg_keys: call.arg_keys,
        parent: scope.chain.cloned(),
    });
    let empty_env = None;
    let base_scope = EvalScope { ctx: &next_ctx, env: &empty_env, chain: Some(&next_chain) };
    let BoundEnv::Ok(bound_env) = bind_alias_params(base_scope, def.params, call.args, state)
    else {
        return record_cutoff(state);
    };
    let before_cutoffs = state.cutoff_hits;
    let body_scope = EvalScope { ctx: &next_ctx, env: &bound_env, chain: Some(&next_chain) };
    let result = eval_ts_type(body_scope, def.body, state);
    let result = stamp_alias_name(result, def.name, &call.cache_key.arg_texts);
    if state.cutoff_hits == before_cutoffs {
        state.alias_cache.entry(call.cache_key).or_insert_with(|| result.clone());
    }
    result
}

struct InterfaceDef<'a> {
    file: &'a Path,
    name: &'a str,
    params: &'a [TSTypeParameter<'a>],
    extends: &'a [TSInterfaceHeritage<'a>],
    members: &'a [TSSignature<'a>],
    source: &'a str,
    packages: Vec<&'a Path>,
}

fn eval_interface_call<'ar, 'a>(
    scope: EvalScope<'_, 'ar, 'a>,
    def: &InterfaceDef<'a>,
    args: Vec<BoundParam<'a>>,
    state: &mut EvalState<'ar, 'a>,
) -> EvalType<'a> {
    let Some(declarations) = scope.ctx.declarations else {
        return EvalType::Unresolved;
    };
    if args.len() > def.params.len()
        || declarations.exceeds_package_depth(def.file, &scope.ctx.packages)
    {
        return record_cutoff(state);
    }
    let arg_texts: Vec<String> = args.iter().map(|a| a.text.clone()).collect();
    let arg_keys: Vec<String> = args.iter().map(|a| eval_key(&a.val, 0)).collect();
    if chain_depth(scope.chain) >= MAX_EVAL_DEPTH
        || chain_hits_cycle(scope.chain, Some(def.file), def.name, &arg_keys)
    {
        return record_cutoff(state);
    }
    let next_packages =
        merge_packages(&scope.ctx.packages, &def.packages, declarations, Some(def.file));
    let next_ctx = EvalCtx {
        arena: scope.ctx.arena,
        declarations: Some(declarations),
        references: &[],
        declaration_file: None,
        source: def.source,
        file: Some(def.file),
        package_range: false,
        packages: next_packages,
    };
    let next_chain = Rc::new(EvalChain {
        file: Some(def.file),
        name: def.name,
        arg_keys,
        parent: scope.chain.cloned(),
    });
    let empty_env = None;
    let base_scope = EvalScope { ctx: &next_ctx, env: &empty_env, chain: Some(&next_chain) };
    let BoundEnv::Ok(bound_env) = bind_alias_params(base_scope, def.params, args, state) else {
        return record_cutoff(state);
    };
    let body_scope = EvalScope { ctx: &next_ctx, env: &bound_env, chain: Some(&next_chain) };
    let base_vals: Vec<EvalType<'a>> =
        def.extends.iter().map(|ext| eval_heritage(body_scope, ext, state)).collect();
    let own = if def.members.is_empty() && !base_vals.is_empty() {
        None
    } else {
        let span = def.members.first().map(|m| span_pair(m.span())).unwrap_or((0, 0));
        Some(EvalType::Object(eval_members(body_scope, def.members, span, state)))
    };
    let combined = make_intersection(base_vals.into_iter().chain(own));
    stamp_alias_name(combined, def.name, &arg_texts)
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
        && let Some(bound) = env_lookup(scope.env.as_ref(), name)
    {
        return bound.val.clone();
    }
    if let Some(arena) = scope.ctx.arena
        && let Some(target) = resolve_target_in_ctx(arena, scope.ctx, name, false)
    {
        return eval_resolved_target(scope, target, args, state);
    }
    eval_builtin_type(scope, name, args, state)
}

enum BoundEnv<'a> {
    Ok(Option<Rc<EnvFrame<'a>>>),
    Missing,
}

fn bind_alias_params<'ar, 'a>(
    base_scope: EvalScope<'_, 'ar, 'a>,
    params: &'a [TSTypeParameter<'a>],
    args: Vec<BoundParam<'a>>,
    state: &mut EvalState<'ar, 'a>,
) -> BoundEnv<'a> {
    let mut iter = args.into_iter();
    params
        .iter()
        .try_fold(None, |env: Option<Rc<EnvFrame<'a>>>, param| {
            let step_scope = EvalScope { ctx: base_scope.ctx, env: &env, chain: base_scope.chain };
            let bound = next_param_value(step_scope, &mut iter, param, state)?;
            Some(Some(push_frame(env.as_ref(), vec![(param.name.name.as_str().to_owned(), bound)])))
        })
        .map(BoundEnv::Ok)
        .unwrap_or(BoundEnv::Missing)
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
        text: format_ts_type(default, scope.ctx.source, scope),
    })
}

fn eval_builtin_type<'ar, 'a>(
    scope: EvalScope<'_, 'ar, 'a>,
    name: &str,
    raw_args: &'a [TSType<'a>],
    state: &mut EvalState<'ar, 'a>,
) -> EvalType<'a> {
    match (name, raw_args.len()) {
        ("ReferrerPolicy", 0) => {
            stamp_alias_name(EvalType::from(referrer_policy_analysis()), "ReferrerPolicy", &[])
        }
        ("NoInfer" | "Readonly", 1) => {
            eval_unary_arg(scope, raw_args, state).unwrap_or(EvalType::Unresolved)
        }
        ("Partial", 1) => {
            eval_partial_or_required(eval_unary_arg(scope, raw_args, state), true, state)
        }
        ("Required", 1) => {
            eval_partial_or_required(eval_unary_arg(scope, raw_args, state), false, state)
        }
        ("NonNullable", 1) => eval_non_nullable(eval_unary_arg(scope, raw_args, state)),
        ("Exclude", 2) => eval_exclude(scope, raw_args, state),
        ("Extract", 2) => eval_extract(scope, raw_args, state),
        ("Pick", 2) => eval_pick(scope, raw_args, state),
        ("Omit", 2) => eval_omit(scope, raw_args, state),
        ("Record", 2) => eval_record(scope, raw_args, state),
        ("Uppercase" | "Lowercase" | "Capitalize" | "Uncapitalize", 1) => {
            eval_intrinsic_str(name, eval_unary_arg(scope, raw_args, state))
        }
        _ => EvalType::Unresolved,
    }
}

fn eval_unary_arg<'ar, 'a>(
    scope: EvalScope<'_, 'ar, 'a>,
    raw_args: &'a [TSType<'a>],
    state: &mut EvalState<'ar, 'a>,
) -> Option<EvalType<'a>> {
    raw_args.first().map(|ty| eval_ts_type(scope, ty, state))
}

fn eval_partial_or_required<'a>(
    arg: Option<EvalType<'a>>,
    make_optional: bool,
    state: &mut EvalState<'_, 'a>,
) -> EvalType<'a> {
    let Some(target) = arg else { return EvalType::Unresolved };
    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "Partial/Required leaves non-object/non-union types unchanged"
    )]
    match target {
        EvalType::Union(u) => make_union(
            u.items.into_iter().map(|i| eval_partial_or_required(Some(i), make_optional, state)),
        ),
        EvalType::Object(obj) => partial_or_required_object(&obj, make_optional, state),
        other => other,
    }
}

fn partial_or_required_object<'a>(
    obj: &EvalObject<'a>,
    make_optional: bool,
    state: &mut EvalState<'_, 'a>,
) -> EvalType<'a> {
    if contains_index_sig(obj) {
        return EvalType::Unresolved;
    }
    let fields = obj_props(obj, state)
        .into_iter()
        .map(|(k, _, value)| ComputedField { key: k, optional: make_optional, value })
        .collect();
    EvalType::Object(fields)
}

fn eval_non_nullable(arg: Option<EvalType<'_>>) -> EvalType<'_> {
    let Some(target) = arg else { return EvalType::Unresolved };
    let arms =
        union_items(target).filter(|arm| !matches!(arm, EvalType::Null | EvalType::Undefined));
    make_union(arms)
}

fn eval_exclude<'ar, 'a>(
    scope: EvalScope<'_, 'ar, 'a>,
    raw_args: &'a [TSType<'a>],
    state: &mut EvalState<'ar, 'a>,
) -> EvalType<'a> {
    let (Some(a), Some(b)) = (raw_args.first(), raw_args.get(1)) else {
        return EvalType::Unresolved;
    };
    let lhs = eval_ts_type(scope, a, state);
    let rhs = eval_ts_type(scope, b, state);
    let kept = union_items(lhs).filter_map(|arm| exclude_arm(arm, &rhs, state));
    make_union(kept)
}

fn exclude_arm<'a>(
    arm: EvalType<'a>,
    rhs: &EvalType<'a>,
    state: &mut EvalState<'_, 'a>,
) -> Option<EvalType<'a>> {
    match eval_assignable(&arm, rhs, state) {
        Extends::Always => None,
        Extends::Never => Some(arm),
        Extends::Unknown => Some(EvalType::Unresolved),
    }
}

fn eval_extract<'ar, 'a>(
    scope: EvalScope<'_, 'ar, 'a>,
    raw_args: &'a [TSType<'a>],
    state: &mut EvalState<'ar, 'a>,
) -> EvalType<'a> {
    let (Some(a), Some(b)) = (raw_args.first(), raw_args.get(1)) else {
        return EvalType::Unresolved;
    };
    let lhs = eval_ts_type(scope, a, state);
    let rhs = eval_ts_type(scope, b, state);
    let kept = union_items(lhs).filter_map(|arm| extract_arm(arm, &rhs, state));
    make_union(kept)
}

fn extract_arm<'a>(
    arm: EvalType<'a>,
    rhs: &EvalType<'a>,
    state: &mut EvalState<'_, 'a>,
) -> Option<EvalType<'a>> {
    match eval_assignable(&arm, rhs, state) {
        Extends::Always => Some(arm),
        Extends::Never => None,
        Extends::Unknown => Some(EvalType::Unresolved),
    }
}

fn eval_pick<'ar, 'a>(
    scope: EvalScope<'_, 'ar, 'a>,
    raw_args: &'a [TSType<'a>],
    state: &mut EvalState<'ar, 'a>,
) -> EvalType<'a> {
    let (Some(a), Some(b)) = (raw_args.first(), raw_args.get(1)) else {
        return EvalType::Unresolved;
    };
    let target = eval_ts_type(scope, a, state);
    let key_val = eval_ts_type(scope, b, state);
    let Ok(wanted) =
        flatten_eval_union(key_val).iter().map(PropKey::try_from).collect::<Result<Vec<_>, _>>()
    else {
        return EvalType::Unresolved;
    };
    let arms = union_items(target).map(|arm| pick_arm(arm, &wanted, state));
    make_union(arms)
}

fn pick_arm<'a>(
    target: EvalType<'a>,
    wanted: &[PropKey],
    state: &mut EvalState<'_, 'a>,
) -> EvalType<'a> {
    let EvalType::Object(obj) = target else {
        return EvalType::Unresolved;
    };
    let fields: Option<EvalObject<'a>> =
        wanted.iter().map(|k| pick_one_field(&obj, k.clone(), state)).collect();
    fields.map(EvalType::Object).unwrap_or(EvalType::Unresolved)
}

fn pick_one_field<'a>(
    obj: &EvalObject<'a>,
    key: PropKey,
    state: &mut EvalState<'_, 'a>,
) -> Option<ComputedField<'a>> {
    let (found, optional) = lookup_object_prop(obj, &key, state)?;
    Some(ComputedField { key, optional, value: found })
}

fn eval_omit<'ar, 'a>(
    scope: EvalScope<'_, 'ar, 'a>,
    raw_args: &'a [TSType<'a>],
    state: &mut EvalState<'ar, 'a>,
) -> EvalType<'a> {
    let (Some(a), Some(b)) = (raw_args.first(), raw_args.get(1)) else {
        return EvalType::Unresolved;
    };
    let target = eval_ts_type(scope, a, state);
    let key_val = eval_ts_type(scope, b, state);
    let omitted: BTreeSet<String> = flatten_eval_union(key_val)
        .iter()
        .filter_map(|ty| PropKey::try_from(ty).ok())
        .map(|k| k.name)
        .collect();
    let arms = union_items(target).map(|arm| omit_arm(arm, &omitted, state));
    make_union(arms)
}

fn omit_arm<'a>(
    target: EvalType<'a>,
    omitted: &BTreeSet<String>,
    state: &mut EvalState<'_, 'a>,
) -> EvalType<'a> {
    let EvalType::Object(obj) = target else {
        return EvalType::Unresolved;
    };
    if contains_index_sig(&obj) {
        return EvalType::Unresolved;
    }
    let fields = obj_keys(&obj)
        .into_iter()
        .filter(|k| !omitted.contains(&k.name))
        .filter_map(|k| pick_one_field(&obj, k, state))
        .collect();
    EvalType::Object(fields)
}

fn eval_record<'ar, 'a>(
    scope: EvalScope<'_, 'ar, 'a>,
    raw_args: &'a [TSType<'a>],
    state: &mut EvalState<'ar, 'a>,
) -> EvalType<'a> {
    let (Some(a), Some(b)) = (raw_args.first(), raw_args.get(1)) else {
        return EvalType::Unresolved;
    };
    let key_ty = eval_ts_type(scope, a, state);
    let val = LazyValue::Ast {
        chain: scope.chain.cloned(),
        body: b,
        file: scope.ctx.file,
        source: scope.ctx.source,
        env: scope.env.clone(),
        packages: scope.ctx.packages.clone(),
    };
    EvalType::Object(object_with_index_sig(key_ty, val))
}

fn eval_intrinsic_str<'a>(op: &str, arg: Option<EvalType<'a>>) -> EvalType<'a> {
    let Some(target) = arg else { return EvalType::Unresolved };
    let arms = union_items(target).map(|arm| transform_str_arm(op, arm));
    make_union(arms)
}

fn transform_str_arm<'a>(op: &str, arm: EvalType<'a>) -> EvalType<'a> {
    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "intrinsic string utilities widen non-literal/non-never types to string"
    )]
    match arm {
        EvalType::StringLit { value, .. } => {
            EvalType::StringLit { value: apply_str_op(op, &value), label: None }
        }
        EvalType::Never => EvalType::Never,
        EvalType::Any => EvalType::Any,
        EvalType::Unresolved => EvalType::Unresolved,
        EvalType::Cutoff => EvalType::Cutoff,
        _ => EvalType::String,
    }
}

fn apply_str_op(op: &str, s: &str) -> String {
    match op {
        "Uppercase" => s.to_uppercase(),
        "Lowercase" => s.to_lowercase(),
        "Capitalize" => capitalize_first(s, true),
        "Uncapitalize" => capitalize_first(s, false),
        _ => s.to_owned(),
    }
}

fn capitalize_first(s: &str, upper: bool) -> String {
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    let mapped: String =
        if upper { first.to_uppercase().collect() } else { first.to_lowercase().collect() };
    format!("{mapped}{}", chars.as_str())
}

fn eval_type_query<'ar, 'a>(
    scope: EvalScope<'_, 'ar, 'a>,
    query: &'a TSTypeQuery<'a>,
    state: &mut EvalState<'ar, 'a>,
) -> EvalType<'a> {
    match &query.expr_name {
        TSTypeQueryExprName::IdentifierReference(id) => {
            eval_value_ident(scope, id.name.as_str(), state)
        }
        TSTypeQueryExprName::QualifiedName(qual) => {
            let base = eval_value_type_name(scope, &qual.left, state);
            index_by_key(&base, &prop_key_string(qual.right.name.as_str().to_owned()), state)
        }
        TSTypeQueryExprName::TSImportType(imp) => eval_import_common(scope, imp, true, state),
        TSTypeQueryExprName::ThisExpression(_) => EvalType::Opaque,
    }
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
            index_by_key(&base, &prop_key_string(qual.right.name.as_str().to_owned()), state)
        }
        TSTypeName::ThisExpression(_) => EvalType::Opaque,
    }
}

fn eval_value_ident<'ar, 'a>(
    scope: EvalScope<'_, 'ar, 'a>,
    name: &str,
    state: &mut EvalState<'ar, 'a>,
) -> EvalType<'a> {
    let (Some(arena), Some(declarations)) = (scope.ctx.arena, scope.ctx.declarations) else {
        return EvalType::Unresolved;
    };
    let Some(target) = resolve_target_in_ctx(arena, scope.ctx, name, true) else {
        return EvalType::Unresolved;
    };
    eval_value_target(scope, declarations, target, state)
}

fn eval_value_target<'ar, 'a>(
    scope: EvalScope<'_, 'ar, 'a>,
    declarations: &'a Declarations,
    target: ArenaTarget<'a>,
    state: &mut EvalState<'ar, 'a>,
) -> EvalType<'a> {
    match target {
        ArenaTarget::Enum { members, .. } => enum_object(&members),
        ArenaTarget::Opaque => EvalType::Opaque,
        ArenaTarget::Cutoff => record_cutoff(state),
        ArenaTarget::ValueType { file, body, source, packages } => {
            eval_value_in_file((scope, declarations), (file, source, packages), body, state)
        }
        ArenaTarget::ValueExpr { file, expr, source, packages } => {
            eval_value_in_file_expr((scope, declarations), (file, source, packages), expr, state)
        }
        ArenaTarget::Alias { .. } | ArenaTarget::Interface { .. } => EvalType::Unresolved,
    }
}

fn eval_value_in_file<'ar, 'a>(
    (scope, declarations): (EvalScope<'_, 'ar, 'a>, &'a Declarations),
    (file, source, packages): (&'a Path, &'a str, Vec<&'a Path>),
    body: &'a TSType<'a>,
    state: &mut EvalState<'ar, 'a>,
) -> EvalType<'a> {
    if declarations.exceeds_package_depth(file, &scope.ctx.packages) {
        return record_cutoff(state);
    }
    let next_ctx = EvalCtx {
        arena: scope.ctx.arena,
        declarations: Some(declarations),
        references: &[],
        declaration_file: None,
        source,
        file: Some(file),
        package_range: false,
        packages: merge_packages(&scope.ctx.packages, &packages, declarations, Some(file)),
    };
    let env = None;
    let body_scope = EvalScope { ctx: &next_ctx, env: &env, chain: scope.chain };
    eval_ts_type(body_scope, body, state)
}

fn eval_value_in_file_expr<'ar, 'a>(
    (scope, declarations): (EvalScope<'_, 'ar, 'a>, &'a Declarations),
    (file, source, packages): (&'a Path, &'a str, Vec<&'a Path>),
    expr: &'a Expression<'a>,
    state: &mut EvalState<'ar, 'a>,
) -> EvalType<'a> {
    if declarations.exceeds_package_depth(file, &scope.ctx.packages) {
        return record_cutoff(state);
    }
    let next_ctx = EvalCtx {
        arena: scope.ctx.arena,
        declarations: Some(declarations),
        references: &[],
        declaration_file: None,
        source,
        file: Some(file),
        package_range: false,
        packages: merge_packages(&scope.ctx.packages, &packages, declarations, Some(file)),
    };
    let env = None;
    let body_scope = EvalScope { ctx: &next_ctx, env: &env, chain: scope.chain };
    eval_const_expr(body_scope, expr, state)
}

fn eval_const_expr<'ar, 'a>(
    scope: EvalScope<'_, 'ar, 'a>,
    expr: &'a Expression<'a>,
    state: &mut EvalState<'ar, 'a>,
) -> EvalType<'a> {
    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "non-constant JS expressions cannot be evaluated statically"
    )]
    match expr {
        Expression::ParenthesizedExpression(p) => eval_const_expr(scope, &p.expression, state),
        Expression::TSSatisfiesExpression(s) => eval_const_expr(scope, &s.expression, state),
        Expression::TSAsExpression(a) if is_const_assertion(&a.type_annotation) => {
            eval_const_expr(scope, &a.expression, state)
        }
        Expression::TSAsExpression(a) => eval_ts_type(scope, &a.type_annotation, state),
        Expression::StringLiteral(s) => {
            EvalType::StringLit { value: s.value.as_str().to_owned(), label: None }
        }
        Expression::NumericLiteral(n) => number_literal(n.value),
        Expression::BooleanLiteral(b) => EvalType::BooleanLit(b.value),
        Expression::NullLiteral(_) => EvalType::Null,
        Expression::UnaryExpression(_) | Expression::BinaryExpression(_) => {
            crate::numbers::constant(expr, |_| None)
                .map(number_literal)
                .unwrap_or(EvalType::Unresolved)
        }
        Expression::ArrayExpression(arr) => eval_const_array(scope, arr, state),
        Expression::ObjectExpression(obj) => eval_const_object(scope, obj, state),
        _ => EvalType::Unresolved,
    }
}

fn is_const_assertion(ty: &TSType<'_>) -> bool {
    matches!(
        ty,
        TSType::TSTypeReference(r)
            if r.type_arguments.is_none()
                && matches!(&r.type_name, TSTypeName::IdentifierReference(id) if id.name == "const")
    )
}

fn eval_const_array<'ar, 'a>(
    scope: EvalScope<'_, 'ar, 'a>,
    arr: &'a oxc_ast::ast::ArrayExpression<'a>,
    state: &mut EvalState<'ar, 'a>,
) -> EvalType<'a> {
    let elems: Option<Vec<EvalTupleElem<'a>>> =
        arr.elements.iter().map(|elem| eval_const_array_elem(scope, elem, state)).collect();
    elems.map(EvalType::Tuple).unwrap_or(EvalType::Unresolved)
}

fn eval_const_array_elem<'ar, 'a>(
    scope: EvalScope<'_, 'ar, 'a>,
    elem: &'a ArrayExpressionElement<'a>,
    state: &mut EvalState<'ar, 'a>,
) -> Option<EvalTupleElem<'a>> {
    if matches!(elem, ArrayExpressionElement::SpreadElement(_) | ArrayExpressionElement::Elision(_))
    {
        return None;
    }
    let expr = elem.as_expression()?;
    Some(EvalTupleElem { ty: eval_const_expr(scope, expr, state), optional: false, rest: false })
}

fn eval_const_object<'ar, 'a>(
    scope: EvalScope<'_, 'ar, 'a>,
    obj: &'a oxc_ast::ast::ObjectExpression<'a>,
    state: &mut EvalState<'ar, 'a>,
) -> EvalType<'a> {
    let fields: Option<EvalObject<'a>> =
        obj.properties.iter().map(|prop| eval_const_obj_prop(scope, prop, state)).collect();
    fields.map(EvalType::Object).unwrap_or(EvalType::Unresolved)
}

fn eval_const_obj_prop<'ar, 'a>(
    scope: EvalScope<'_, 'ar, 'a>,
    prop: &'a ObjectPropertyKind<'a>,
    state: &mut EvalState<'ar, 'a>,
) -> Option<ComputedField<'a>> {
    let ObjectPropertyKind::ObjectProperty(kv) = prop else {
        return None;
    };
    let key = prop_key(&kv.key, kv.computed)?;
    let value = eval_const_expr(scope, &kv.value, state);
    Some(ComputedField { key, optional: false, value })
}

fn enum_object<'a>(members: &[UnionMember]) -> EvalType<'a> {
    EvalType::Object(members.iter().filter_map(enum_member_field).collect())
}

fn enum_member_field<'a>(member: &UnionMember) -> Option<ComputedField<'a>> {
    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "non-literal enum member values cannot be statically evaluated"
    )]
    match member {
        UnionMember::StringLiteral { value, label: Some(label) } => Some(ComputedField {
            key: prop_key_string(label.clone()),
            optional: false,
            value: EvalType::StringLit { value: value.clone(), label: Some(label.clone()) },
        }),
        UnionMember::NumberLiteral { text, label: Some(label) } => {
            let num = finite_number(text)?;
            Some(ComputedField {
                key: prop_key_string(label.clone()),
                optional: false,
                value: EvalType::NumberLit {
                    text: text.clone(),
                    key: NumKey::from(num),
                    label: Some(label.clone()),
                },
            })
        }
        _ => None,
    }
}

fn eval_import_type<'ar, 'a>(
    scope: EvalScope<'_, 'ar, 'a>,
    imp: &'a TSImportType<'a>,
    state: &mut EvalState<'ar, 'a>,
) -> EvalType<'a> {
    eval_import_common(scope, imp, false, state)
}

fn eval_import_common<'ar, 'a>(
    scope: EvalScope<'_, 'ar, 'a>,
    imp: &'a TSImportType<'a>,
    is_value: bool,
    state: &mut EvalState<'ar, 'a>,
) -> EvalType<'a> {
    let (Some(file), Some(declarations), Some(arena)) =
        (scope.ctx.file, scope.ctx.declarations, scope.ctx.arena)
    else {
        return EvalType::Unresolved;
    };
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
    eval_imported_qualifier((scope, arena), (target_file, is_value), (qualifier, args), state)
}

fn eval_imported_qualifier<'ar, 'a>(
    (scope, arena): (EvalScope<'_, 'ar, 'a>, &'ar ArenaDeclarations<'a>),
    (file, is_value): (&'a Path, bool),
    (qualifier, raw_args): (&'a TSImportTypeQualifier<'a>, &'a [TSType<'a>]),
    state: &mut EvalState<'ar, 'a>,
) -> EvalType<'a> {
    match qualifier {
        TSImportTypeQualifier::Identifier(id) => eval_imported_ident(
            (scope, arena),
            (file, is_value),
            (id.name.as_str(), raw_args),
            state,
        ),
        TSImportTypeQualifier::QualifiedName(qual) => {
            let base =
                eval_imported_qualifier((scope, arena), (file, is_value), (&qual.left, &[]), state);
            index_by_key(&base, &prop_key_string(qual.right.name.as_str().to_owned()), state)
        }
    }
}

fn eval_imported_ident<'ar, 'a>(
    (scope, arena): (EvalScope<'_, 'ar, 'a>, &'ar ArenaDeclarations<'a>),
    (file, is_value): (&'a Path, bool),
    (name, raw_args): (&'a str, &'a [TSType<'a>]),
    state: &mut EvalState<'ar, 'a>,
) -> EvalType<'a> {
    let Some(target_key) = arena.path_key(file) else {
        return EvalType::Unresolved;
    };
    let resolved = if is_value {
        arena.resolve_value_target(
            TargetQuery { file: target_key, name, namespace: Namespace::ValueExported },
            &scope.ctx.packages,
        )
    } else {
        arena.resolve_type_target(
            TargetQuery { file: target_key, name, namespace: Namespace::Exported },
            &scope.ctx.packages,
        )
    };
    let Some(found) = resolved else { return EvalType::Unresolved };
    match found {
        ArenaTarget::Enum { members, .. } if is_value => enum_object(&members),
        ArenaTarget::Enum { resolved_name, members } => from_union_members(
            members,
            (!resolved_name.is_empty()).then(|| resolved_name.to_owned()),
        ),
        ArenaTarget::Opaque => EvalType::Opaque,
        ArenaTarget::Cutoff => record_cutoff(state),
        other @ (ArenaTarget::Alias { .. } | ArenaTarget::Interface { .. }) => {
            eval_resolved_target(scope, other, raw_args, state)
        }
        ArenaTarget::ValueType { file: target_file, body, source, packages } => eval_value_in_file(
            (scope, arena.declarations()),
            (target_file, source, packages),
            body,
            state,
        ),
        ArenaTarget::ValueExpr { file: target_file, expr, source, packages } => {
            eval_value_in_file_expr(
                (scope, arena.declarations()),
                (target_file, source, packages),
                expr,
                state,
            )
        }
    }
}

fn eval_indexed_access<'ar, 'a>(
    scope: EvalScope<'_, 'ar, 'a>,
    access: &'a TSIndexedAccessType<'a>,
    state: &mut EvalState<'ar, 'a>,
) -> EvalType<'a> {
    let obj = eval_ts_type(scope, &access.object_type, state);
    let idx = eval_ts_type(scope, &access.index_type, state);
    index_type(&obj, &idx, state)
}

fn index_type<'a>(
    obj: &EvalType<'a>,
    idx: &EvalType<'a>,
    state: &mut EvalState<'_, 'a>,
) -> EvalType<'a> {
    if !tick_state(state) {
        return record_cutoff(state);
    }
    if let EvalType::Union(indices) = idx {
        return make_union(indices.items.iter().map(|i| index_type(obj, i, state)));
    }
    if let EvalType::Union(objs) = obj {
        return make_union(objs.items.iter().map(|o| index_type(o, idx, state)));
    }
    index_non_union(obj, idx, state)
}

fn index_non_union<'a>(
    obj: &EvalType<'a>,
    idx: &EvalType<'a>,
    state: &mut EvalState<'_, 'a>,
) -> EvalType<'a> {
    if matches!(idx, EvalType::Never) || matches!(obj, EvalType::Never) {
        return EvalType::Never;
    }
    if matches!(obj, EvalType::Cutoff) || matches!(idx, EvalType::Cutoff) {
        return EvalType::Cutoff;
    }
    if matches!(obj, EvalType::Unresolved) || matches!(idx, EvalType::Unresolved) {
        return EvalType::Unresolved;
    }
    if matches!(obj, EvalType::Any) || matches!(idx, EvalType::Any) {
        return EvalType::Any;
    }
    index_concrete(obj, idx, state)
}

fn index_concrete<'a>(
    obj: &EvalType<'a>,
    idx: &EvalType<'a>,
    state: &mut EvalState<'_, 'a>,
) -> EvalType<'a> {
    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "only tuples, arrays, and objects support indexed access"
    )]
    match obj {
        EvalType::Tuple(elems) => index_tuple(elems, idx),
        EvalType::Array(inner) => index_array(inner, idx),
        EvalType::Object(o) => index_object(o, idx, state),
        _ => EvalType::Unresolved,
    }
}

fn index_array<'a>(inner: &EvalType<'a>, idx: &EvalType<'a>) -> EvalType<'a> {
    if matches!(idx, EvalType::Number | EvalType::NumberLit { .. }) {
        inner.clone()
    } else {
        EvalType::Unresolved
    }
}

fn index_tuple<'a>(elems: &[EvalTupleElem<'a>], idx: &EvalType<'a>) -> EvalType<'a> {
    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "only numeric and length indices apply to tuples"
    )]
    match idx {
        EvalType::Number => index_tuple_by_number(elems),
        EvalType::NumberLit { key: NumKey(bits), .. } => {
            index_tuple_lit(elems, f64::from_bits(*bits))
        }
        EvalType::StringLit { value, .. } if value == "length" => tuple_length_type(elems),
        _ => EvalType::Unresolved,
    }
}

fn index_object<'a>(
    obj: &EvalObject<'a>,
    idx: &EvalType<'a>,
    state: &mut EvalState<'_, 'a>,
) -> EvalType<'a> {
    if matches!(idx, EvalType::String | EvalType::Number) {
        return index_object_broad(obj, matches!(idx, EvalType::Number), state);
    }
    PropKey::try_from(idx)
        .map(|prop| index_object_key(obj, &prop, state))
        .unwrap_or(EvalType::Unresolved)
}

fn index_tuple_by_number<'a>(elems: &[EvalTupleElem<'a>]) -> EvalType<'a> {
    let arms = elems.iter().map(tuple_elem_value);
    make_union(arms)
}

fn tuple_elem_value<'a>(elem: &EvalTupleElem<'a>) -> EvalType<'a> {
    if elem.optional { make_union([elem.ty.clone(), EvalType::Undefined]) } else { elem.ty.clone() }
}

fn index_tuple_lit<'a>(elems: &[EvalTupleElem<'a>], index: f64) -> EvalType<'a> {
    // ToUint32 wraps, so check the range first and retain both words on 64-bit targets.
    const WORD: f64 = 4_294_967_296.0;
    if !(0.0..WORD * WORD).contains(&index) || index.fract() != 0.0 {
        return EvalType::Unresolved;
    }
    let high = u64::from((index / WORD).to_uint_32());
    let Ok(pos) = usize::try_from((high << 32) | u64::from(index.to_uint_32())) else {
        return EvalType::Unresolved;
    };

    if let Some(elem) = elems.get(pos)
        && !elem.rest
    {
        return tuple_elem_value(elem);
    }
    match elems.last() {
        Some(last) if last.rest => last.ty.clone(),
        Some(_) | None => EvalType::Unresolved,
    }
}

fn tuple_length_type<'a>(elems: &[EvalTupleElem<'a>]) -> EvalType<'a> {
    if elems.iter().any(|e| e.optional || e.rest) {
        return EvalType::Number;
    }
    i32::try_from(elems.len())
        .ok()
        .map(f64::from)
        .map(|n| EvalType::NumberLit { text: format!("{n}"), key: NumKey::from(n), label: None })
        .unwrap_or(EvalType::Number)
}

fn index_by_key<'a>(
    obj: &EvalType<'a>,
    key: &PropKey,
    state: &mut EvalState<'_, 'a>,
) -> EvalType<'a> {
    index_type(obj, &EvalType::from(key), state)
}

fn optionalize((val, opt): (EvalType<'_>, bool)) -> EvalType<'_> {
    if opt { make_union([val, EvalType::Undefined]) } else { val }
}

fn index_object_key<'a>(
    obj: &EvalObject<'a>,
    key: &PropKey,
    state: &mut EvalState<'_, 'a>,
) -> EvalType<'a> {
    lookup_object_prop(obj, key, state).map(optionalize).unwrap_or(EvalType::Unresolved)
}

fn index_object_broad<'a>(
    obj: &EvalObject<'a>,
    numeric_only: bool,
    state: &mut EvalState<'_, 'a>,
) -> EvalType<'a> {
    let values: Vec<_> = obj_keys(obj)
        .into_iter()
        .filter(|k| !numeric_only || k.is_numeric)
        .filter_map(|k| lookup_object_prop(obj, &k, state))
        .map(optionalize)
        .collect();
    let sig_values =
        obj.layers.iter().filter_map(|layer| index_sig_broad_value(layer, numeric_only, state));
    make_union(values.into_iter().chain(sig_values))
}

fn index_sig_broad_value<'a>(
    layer: &ObjectLayer<'a>,
    numeric_only: bool,
    state: &mut EvalState<'_, 'a>,
) -> Option<EvalType<'a>> {
    let ObjectLayer::IndexSig { key, value } = layer else {
        return None;
    };
    if !sig_key_matches_broad(key, numeric_only) {
        return None;
    }
    Some(value.eval(state))
}

fn sig_key_matches_broad(sig_key: &EvalType<'_>, numeric_only: bool) -> bool {
    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "other types cannot match broad string/number index signatures"
    )]
    match sig_key {
        EvalType::String => true,
        EvalType::Number | EvalType::NumberLit { .. } => numeric_only,
        EvalType::StringLit { .. } | EvalType::TemplatePattern(_) => !numeric_only,
        EvalType::Union(arms) => {
            arms.items.iter().any(|arm| sig_key_matches_broad(arm, numeric_only))
        }
        _ => false,
    }
}

fn eval_operator<'ar, 'a>(
    scope: EvalScope<'_, 'ar, 'a>,
    op: &'a TSTypeOperator<'a>,
    state: &mut EvalState<'ar, 'a>,
) -> EvalType<'a> {
    match op.operator {
        TSTypeOperatorOperator::Readonly => eval_ts_type(scope, &op.type_annotation, state),
        TSTypeOperatorOperator::Unique => EvalType::Symbol,
        TSTypeOperatorOperator::Keyof => {
            let inner = eval_ts_type(scope, &op.type_annotation, state);
            keyof_type(&inner, state)
        }
    }
}

fn keyof_type<'a>(ty: &EvalType<'a>, state: &mut EvalState<'_, 'a>) -> EvalType<'a> {
    if !tick_state(state) {
        return record_cutoff(state);
    }
    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "non-object scalar types have opaque keyof sets"
    )]
    match ty {
        EvalType::Object(obj) => keyof_object(obj),
        EvalType::Union(arms) => keyof_union(&arms.items, state),
        EvalType::Any => make_union([EvalType::String, EvalType::Number, EvalType::Symbol]),
        EvalType::Never => EvalType::Unknown,
        EvalType::Unresolved => EvalType::Unresolved,
        EvalType::Cutoff => EvalType::Cutoff,
        _ => EvalType::Opaque,
    }
}

fn keyof_object<'a>(obj: &EvalObject<'a>) -> EvalType<'a> {
    if let [ObjectLayer::IndexSig { key, .. }] = obj.layers.as_slice()
        && !matches!(&**key, EvalType::String | EvalType::Number)
    {
        return (**key).clone();
    }
    if has_index_sig(obj, false) {
        return make_union([EvalType::String, EvalType::Number]);
    }
    let keys = obj_keys(obj);
    if keys.is_empty() && has_index_sig(obj, true) {
        return EvalType::Number;
    }
    make_union(keys.iter().map(EvalType::from))
}

fn has_index_sig(obj: &EvalObject<'_>, numeric_only: bool) -> bool {
    obj.layers.iter().any(|layer| layer_has_index_sig(layer, numeric_only))
}

fn layer_has_index_sig(layer: &ObjectLayer<'_>, numeric_only: bool) -> bool {
    let ObjectLayer::IndexSig { key, .. } = layer else {
        return false;
    };
    if numeric_only {
        matches!(&**key, EvalType::Number)
    } else {
        !matches!(&**key, EvalType::Number)
    }
}

fn keyof_union<'a>(arms: &[EvalType<'a>], state: &mut EvalState<'_, 'a>) -> EvalType<'a> {
    let mut sets: Vec<Vec<EvalType<'a>>> =
        arms.iter().map(|arm| flatten_eval_union(keyof_type(arm, state))).collect();
    let Some((first, tail)) = sets.split_first_mut() else {
        return EvalType::Never;
    };
    let shared = first.drain(..).filter(|k| key_in_all_sets(&eval_key(k, 0), tail));
    make_union(shared)
}

fn key_in_all_sets(kk: &str, sets: &[Vec<EvalType<'_>>]) -> bool {
    sets.iter().all(|s| s.iter().any(|other| eval_key(other, 0) == kk))
}

fn eval_mapped<'ar, 'a>(
    scope: EvalScope<'_, 'ar, 'a>,
    mapped: &'a TSMappedType<'a>,
    state: &mut EvalState<'ar, 'a>,
) -> EvalType<'a> {
    let constraint = eval_ts_type(scope, &mapped.constraint, state);
    if matches!(constraint, EvalType::String | EvalType::Number) {
        return eval_open_mapped(scope, mapped, constraint);
    }
    let key_items = flatten_eval_union(constraint);
    if key_items.iter().any(|k| matches!(k, EvalType::Cutoff)) {
        return EvalType::Cutoff;
    }
    if key_items.iter().any(|k| matches!(k, EvalType::Unresolved | EvalType::Opaque)) {
        return EvalType::Unresolved;
    }
    if let Some(open_outcome) = eval_open_mapped_union(scope, mapped, &key_items) {
        return open_outcome;
    }
    let homomorphic_source = homomorphic_source_obj(scope, &mapped.constraint, state);
    build_mapped_object(scope, (mapped, homomorphic_source.as_ref()), key_items, state)
}

fn eval_open_mapped_union<'a>(
    scope: EvalScope<'_, '_, 'a>,
    mapped: &'a TSMappedType<'a>,
    key_items: &[EvalType<'a>],
) -> Option<EvalType<'a>> {
    if key_items
        .iter()
        .all(|k| matches!(k, EvalType::StringLit { .. } | EvalType::NumberLit { .. }))
    {
        return None;
    }
    if mapped.name_type.is_some() || !key_items.iter().all(is_open_mapped_key) {
        return Some(EvalType::Unresolved);
    }
    let non_symbol =
        make_union(key_items.iter().filter(|k| !matches!(k, EvalType::Symbol)).cloned());
    if matches!(non_symbol, EvalType::Never) {
        return Some(EvalType::Object(EvalObject::default()));
    }
    Some(eval_open_mapped(scope, mapped, non_symbol))
}

const fn is_open_mapped_key(ty: &EvalType<'_>) -> bool {
    matches!(
        ty,
        EvalType::String | EvalType::Number | EvalType::Symbol | EvalType::TemplatePattern(_)
    )
}

fn eval_open_mapped<'a>(
    scope: EvalScope<'_, '_, 'a>,
    mapped: &'a TSMappedType<'a>,
    key: EvalType<'a>,
) -> EvalType<'a> {
    let Some(body) = mapped.type_annotation.as_ref() else {
        return EvalType::Object(EvalObject::default());
    };
    EvalType::Object(object_with_index_sig(
        key,
        LazyValue::Ast {
            chain: scope.chain.cloned(),
            body,
            file: scope.ctx.file,
            source: scope.ctx.source,
            env: scope.env.clone(),
            packages: scope.ctx.packages.clone(),
        },
    ))
}

fn homomorphic_source_obj<'ar, 'a>(
    scope: EvalScope<'_, 'ar, 'a>,
    constraint_ast: &'a TSType<'a>,
    state: &mut EvalState<'ar, 'a>,
) -> Option<EvalObject<'a>> {
    let TSType::TSTypeOperatorType(op) = unparen(constraint_ast) else {
        return None;
    };
    (op.operator == TSTypeOperatorOperator::Keyof).then_some(())?;
    let EvalType::Object(obj) = eval_ts_type(scope, &op.type_annotation, state) else {
        return None;
    };
    Some(obj)
}

fn build_mapped_object<'ar, 'a>(
    scope: EvalScope<'_, 'ar, 'a>,
    (mapped, homomorphic): (&'a TSMappedType<'a>, Option<&EvalObject<'a>>),
    key_items: Vec<EvalType<'a>>,
    state: &mut EvalState<'ar, 'a>,
) -> EvalType<'a> {
    let param_name = mapped.key.name.as_str();
    let Some(entries) = key_items
        .into_iter()
        .map(|orig_k| map_one_key((scope, mapped), (param_name, orig_k), homomorphic, state))
        .collect::<Option<Vec<_>>>()
    else {
        return EvalType::Unresolved;
    };
    let groups = group_mapped_entries(entries);
    let index = groups.iter().enumerate().map(|(i, g)| (g.key.name.clone(), i)).collect();
    let layer = ObjectLayer::Mapped {
        chain: scope.chain.cloned(),
        groups,
        index,
        param: param_name,
        body: mapped.type_annotation.as_ref(),
        span_id: span_pair(mapped.span),
        file: scope.ctx.file,
        source: scope.ctx.source,
        env: scope.env.clone(),
        packages: scope.ctx.packages.clone(),
    };
    EvalType::Object(EvalObject { name: None, layers: vec![layer] })
}

enum RemapSlot<'a> {
    Key((PropKey, bool, EvalType<'a>)),
    Skip,
}

fn map_one_key<'ar, 'a>(
    (scope, mapped): (EvalScope<'_, 'ar, 'a>, &'a TSMappedType<'a>),
    (param_name, orig_k): (&'a str, EvalType<'a>),
    homomorphic: Option<&EvalObject<'a>>,
    state: &mut EvalState<'ar, 'a>,
) -> Option<Vec<(PropKey, bool, EvalType<'a>)>> {
    let opt = mapped_optional_flag(mapped.optional, &orig_k, homomorphic);
    let Some(name_ast) = mapped.name_type.as_ref() else {
        return Some(PropKey::try_from(&orig_k).map(|k| (k, opt, orig_k)).into_iter().collect());
    };
    let bound = BoundParam { val: orig_k.clone(), text: String::new() };
    let inner_env = Some(push_frame(scope.env.as_ref(), vec![(param_name.to_owned(), bound)]));
    let inner_scope = EvalScope { ctx: scope.ctx, env: &inner_env, chain: scope.chain };
    let new_names = eval_ts_type(inner_scope, name_ast, state);
    let slots = union_items(new_names)
        .map(|name_ty| classify_remapped_key(&name_ty, opt, &orig_k))
        .collect::<Option<Vec<_>>>()?;
    Some(slots.into_iter().filter_map(remap_slot_key).collect())
}

fn classify_remapped_key<'a>(
    name_ty: &EvalType<'_>,
    opt: bool,
    orig_k: &EvalType<'a>,
) -> Option<RemapSlot<'a>> {
    if matches!(name_ty, EvalType::Unresolved | EvalType::Cutoff) {
        return None;
    }
    match PropKey::try_from(name_ty) {
        Ok(k) => Some(RemapSlot::Key((k, opt, orig_k.clone()))),
        Err(NotLiteralKey) => Some(RemapSlot::Skip),
    }
}

fn remap_slot_key(slot: RemapSlot<'_>) -> Option<(PropKey, bool, EvalType<'_>)> {
    match slot {
        RemapSlot::Key(entry) => Some(entry),
        RemapSlot::Skip => None,
    }
}

fn mapped_optional_flag(
    modifier: Option<TSMappedTypeModifierOperator>,
    orig_k: &EvalType<'_>,
    homomorphic: Option<&EvalObject<'_>>,
) -> bool {
    match modifier {
        Some(TSMappedTypeModifierOperator::True | TSMappedTypeModifierOperator::Plus) => true,
        Some(TSMappedTypeModifierOperator::Minus) => false,
        None => homomorphic
            .and_then(|obj| {
                PropKey::try_from(orig_k).ok().map(|k| object_key_optional(obj, &k.name))
            })
            .unwrap_or(false),
    }
}

fn group_mapped_entries(entries: Vec<Vec<(PropKey, bool, EvalType<'_>)>>) -> Vec<MappedGroup<'_>> {
    // Keep source order within collisions, then restore the first occurrence of each key.
    let mut entries: Vec<_> = entries.into_iter().flatten().enumerate().collect();
    entries.sort_by(|(_, (a, ..)), (_, (b, ..))| a.name.cmp(&b.name));
    let mut entries = entries.into_iter();
    let mut groups: Vec<_> = core::iter::from_fn(|| {
        let chunk =
            entries.as_slice().chunk_by(|(_, (a, ..)), (_, (b, ..))| a.name == b.name).next()?;
        let optional = chunk.iter().any(|(_, (_, opt, _))| *opt);
        let count = chunk.len();
        let mut group = entries.by_ref().take(count);
        let (position, (key, _, first)) = group.next()?;
        let inputs = core::iter::once(first).chain(group.map(|(_, (_, _, input))| input)).collect();
        Some((position, MappedGroup { key, optional, inputs }))
    })
    .collect();

    groups.sort_unstable_by_key(|(position, _)| *position);
    groups.into_iter().map(|(_, group)| group).collect()
}

fn eval_conditional<'ar, 'a>(
    scope: EvalScope<'_, 'ar, 'a>,
    cond: &'a TSConditionalType<'a>,
    state: &mut EvalState<'ar, 'a>,
) -> EvalType<'a> {
    if !tick_state(state) {
        return record_cutoff(state);
    }
    if let TSType::TSTypeReference(reference) = unparen(&cond.check_type)
        && reference.type_arguments.is_none()
        && let TSTypeName::IdentifierReference(id) = &reference.type_name
        && let Some(bound) = env_lookup(scope.env.as_ref(), id.name.as_str())
    {
        return distribute_cond(scope, cond, (id.name.as_str(), bound.val.clone()), state);
    }
    let check_val = eval_ts_type(scope, &cond.check_type, state);
    eval_non_distributive_cond(scope, cond, &check_val, state)
}

fn distribute_cond<'ar, 'a>(
    scope: EvalScope<'_, 'ar, 'a>,
    cond: &'a TSConditionalType<'a>,
    (param, bound): (&'a str, EvalType<'a>),
    state: &mut EvalState<'ar, 'a>,
) -> EvalType<'a> {
    if matches!(bound, EvalType::Any) {
        return eval_any_cond(scope, cond, state);
    }
    let results =
        union_items(bound).map(|arm| eval_cond_arm_with_param((scope, cond), param, &arm, state));
    make_union(results)
}

fn eval_any_cond<'ar, 'a>(
    scope: EvalScope<'_, 'ar, 'a>,
    cond: &'a TSConditionalType<'a>,
    state: &mut EvalState<'ar, 'a>,
) -> EvalType<'a> {
    let t = eval_ts_type(scope, &cond.true_type, state);
    let f = eval_ts_type(scope, &cond.false_type, state);
    make_union([t, f])
}

fn eval_cond_arm_with_param<'ar, 'a>(
    (scope, cond): (EvalScope<'_, 'ar, 'a>, &'a TSConditionalType<'a>),
    param: &str,
    arm: &EvalType<'a>,
    state: &mut EvalState<'ar, 'a>,
) -> EvalType<'a> {
    let arm_bound = BoundParam { val: arm.clone(), text: String::new() };
    match check_extends_with_infer(scope, arm, &cond.extends_type, state) {
        ExtendsOutcome::Always(inferred) => {
            eval_cond_true_branch((scope, &cond.true_type), param, (arm_bound, inferred), state)
        }
        ExtendsOutcome::Never => {
            let next_env =
                Some(push_frame(scope.env.as_ref(), vec![(param.to_owned(), arm_bound)]));
            let next_scope = EvalScope { ctx: scope.ctx, env: &next_env, chain: scope.chain };
            eval_ts_type(next_scope, &cond.false_type, state)
        }
        ExtendsOutcome::Unknown => {
            let next_env =
                Some(push_frame(scope.env.as_ref(), vec![(param.to_owned(), arm_bound)]));
            let next_scope = EvalScope { ctx: scope.ctx, env: &next_env, chain: scope.chain };
            eval_unknown_branches(next_scope, cond, arm, state)
        }
    }
}

fn eval_cond_true_branch<'ar, 'a>(
    (scope, true_type): (EvalScope<'_, 'ar, 'a>, &'a TSType<'a>),
    param: &str,
    (arm_bound, inferred): (BoundParam<'a>, Vec<(String, BoundParam<'a>)>),
    state: &mut EvalState<'ar, 'a>,
) -> EvalType<'a> {
    let bindings = core::iter::once((param.to_owned(), arm_bound)).chain(inferred).collect();
    let next_env = Some(push_frame(scope.env.as_ref(), bindings));
    let next_scope = EvalScope { ctx: scope.ctx, env: &next_env, chain: scope.chain };
    eval_ts_type(next_scope, true_type, state)
}

fn eval_non_distributive_cond<'ar, 'a>(
    scope: EvalScope<'_, 'ar, 'a>,
    cond: &'a TSConditionalType<'a>,
    check_val: &EvalType<'a>,
    state: &mut EvalState<'ar, 'a>,
) -> EvalType<'a> {
    match check_extends_with_infer(scope, check_val, &cond.extends_type, state) {
        ExtendsOutcome::Always(inferred) => {
            eval_inferred_true(scope, &cond.true_type, inferred, state)
        }
        ExtendsOutcome::Never => eval_ts_type(scope, &cond.false_type, state),
        ExtendsOutcome::Unknown => eval_unknown_branches(scope, cond, check_val, state),
    }
}

fn eval_inferred_true<'ar, 'a>(
    scope: EvalScope<'_, 'ar, 'a>,
    true_type: &'a TSType<'a>,
    inferred: Vec<(String, BoundParam<'a>)>,
    state: &mut EvalState<'ar, 'a>,
) -> EvalType<'a> {
    let next_env = if inferred.is_empty() {
        scope.env.clone()
    } else {
        Some(push_frame(scope.env.as_ref(), inferred))
    };
    let next_scope = EvalScope { ctx: scope.ctx, env: &next_env, chain: scope.chain };
    eval_ts_type(next_scope, true_type, state)
}

fn eval_unknown_branches<'ar, 'a>(
    scope: EvalScope<'_, 'ar, 'a>,
    cond: &'a TSConditionalType<'a>,
    arm: &EvalType<'a>,
    state: &mut EvalState<'ar, 'a>,
) -> EvalType<'a> {
    if matches!(arm, EvalType::Any) {
        return eval_any_cond(scope, cond, state);
    }
    let t = eval_ts_type(scope, &cond.true_type, state);
    let f = eval_ts_type(scope, &cond.false_type, state);
    if eval_key(&t, 0) == eval_key(&f, 0) {
        return t;
    }
    if matches!(arm, EvalType::Opaque | EvalType::Unknown) {
        EvalType::Unknown
    } else if matches!(arm, EvalType::Cutoff) {
        EvalType::Cutoff
    } else {
        EvalType::Unresolved
    }
}

enum ExtendsOutcome<'a> {
    Always(Vec<(String, BoundParam<'a>)>),
    Never,
    Unknown,
}

fn has_infer(ty: &TSType<'_>) -> bool {
    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "only composite TS AST nodes can enclose an infer parameter"
    )]
    match unparen(ty) {
        TSType::TSInferType(_) => true,
        TSType::TSArrayType(arr) => has_infer(&arr.element_type),
        TSType::TSTupleType(t) => t.element_types.iter().any(tuple_elem_has_infer),
        TSType::TSUnionType(u) => u.types.iter().any(has_infer),
        TSType::TSIntersectionType(i) => i.types.iter().any(has_infer),
        TSType::TSTemplateLiteralType(tpl) => tpl.types.iter().any(has_infer),
        TSType::TSTypeReference(r) => {
            r.type_arguments.as_deref().is_some_and(|tp| tp.params.iter().any(has_infer))
        }
        TSType::TSTypeLiteral(lit) => lit.members.iter().any(member_has_infer),
        _ => false,
    }
}

fn tuple_elem_has_infer(elem: &TSTupleElement<'_>) -> bool {
    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "optional/rest wrap a TSType; remaining elements coerce via as_ts_type"
    )]
    match elem {
        TSTupleElement::TSOptionalType(o) => has_infer(&o.type_annotation),
        TSTupleElement::TSRestType(r) => has_infer(&r.type_annotation),
        other => other.as_ts_type().is_some_and(has_infer),
    }
}

fn member_has_infer(member: &TSSignature<'_>) -> bool {
    let TSSignature::TSPropertySignature(p) = member else {
        return false;
    };
    p.type_annotation.as_ref().is_some_and(|a| has_infer(&a.type_annotation))
}

fn check_extends_with_infer<'ar, 'a>(
    scope: EvalScope<'_, 'ar, 'a>,
    lhs: &EvalType<'a>,
    rhs_ast: &'a TSType<'a>,
    state: &mut EvalState<'ar, 'a>,
) -> ExtendsOutcome<'a> {
    if !has_infer(rhs_ast) {
        let rhs = eval_ts_type(scope, rhs_ast, state);
        return ExtendsOutcome::from(eval_assignable(lhs, &rhs, state));
    }
    let mut matcher = InferMatch { scope, bindings: Vec::new(), state };
    match match_infer_pattern(&mut matcher, lhs, rhs_ast) {
        Extends::Always => ExtendsOutcome::Always(matcher.bindings.into_iter().flatten().collect()),
        Extends::Never => ExtendsOutcome::Never,
        Extends::Unknown => ExtendsOutcome::Unknown,
    }
}

impl From<Extends> for ExtendsOutcome<'_> {
    fn from(verdict: Extends) -> Self {
        match verdict {
            Extends::Always => ExtendsOutcome::Always(Vec::new()),
            Extends::Never => ExtendsOutcome::Never,
            Extends::Unknown => ExtendsOutcome::Unknown,
        }
    }
}

struct InferMatch<'s, 'ar, 'a> {
    scope: EvalScope<'s, 'ar, 'a>,
    bindings: Vec<Option<(String, BoundParam<'a>)>>,
    state: &'s mut EvalState<'ar, 'a>,
}

fn match_infer_pattern<'a>(
    m: &mut InferMatch<'_, '_, 'a>,
    lhs: &EvalType<'a>,
    rhs_ast: &'a TSType<'a>,
) -> Extends {
    let unwrapped = unparen(rhs_ast);
    if let TSType::TSInferType(infer) = unwrapped {
        return match_single_infer(m, lhs, infer);
    }
    if let TSType::TSTemplateLiteralType(tpl) = unwrapped {
        return match_tpl_infer(m, lhs, tpl);
    }
    if let TSType::TSArrayType(arr) = unwrapped {
        return match_array_infer(m, lhs, &arr.element_type);
    }
    if let TSType::TSTypeReference(reference) = unwrapped {
        return match_ref_infer(m, lhs, reference);
    }
    let rhs = eval_ts_type(m.scope, rhs_ast, m.state);
    eval_assignable(lhs, &rhs, m.state)
}

fn match_array_infer<'a>(
    m: &mut InferMatch<'_, '_, 'a>,
    lhs: &EvalType<'a>,
    elem_ast: &'a TSType<'a>,
) -> Extends {
    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "non-array/non-tuple types cannot match an array infer pattern"
    )]
    match lhs {
        EvalType::Array(elem) => match_infer_pattern(m, elem, elem_ast),
        EvalType::Tuple(elems) => match_infer_pattern(m, &index_tuple_by_number(elems), elem_ast),
        _ => Extends::Never,
    }
}

fn match_single_infer<'a>(
    m: &mut InferMatch<'_, '_, 'a>,
    lhs: &EvalType<'a>,
    infer: &'a TSInferType<'a>,
) -> Extends {
    let verdict = check_infer_constraint(m, lhs, infer.type_parameter.constraint.as_ref());
    if verdict != Extends::Always {
        return verdict;
    }
    m.bindings = vec![Some((
        infer.type_parameter.name.name.as_str().to_owned(),
        BoundParam { val: lhs.clone(), text: String::new() },
    ))];
    Extends::Always
}

fn check_infer_constraint<'a>(
    m: &mut InferMatch<'_, '_, 'a>,
    lhs: &EvalType<'a>,
    constraint: Option<&'a TSType<'a>>,
) -> Extends {
    let Some(constraint) = constraint else {
        return Extends::Always;
    };
    let c = eval_ts_type(m.scope, constraint, m.state);
    eval_assignable(lhs, &c, m.state)
}

fn match_ref_infer<'a>(
    m: &mut InferMatch<'_, '_, 'a>,
    lhs: &EvalType<'a>,
    reference: &'a TSTypeReference<'a>,
) -> Extends {
    let args = reference.type_arguments.as_deref().map(|p| p.params.as_slice()).unwrap_or(&[]);
    if let (TSTypeName::IdentifierReference(id), [elem]) = (&reference.type_name, args)
        && matches!(id.name.as_str(), "Array" | "ReadonlyArray")
    {
        return match_array_infer(m, lhs, elem);
    }
    Extends::Unknown
}

fn match_tpl_infer<'a>(
    m: &mut InferMatch<'_, '_, 'a>,
    lhs: &EvalType<'a>,
    tpl: &'a TSTemplateLiteralType<'a>,
) -> Extends {
    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "non-string types cannot match a template literal infer pattern"
    )]
    match lhs {
        EvalType::StringLit { value, .. } => {
            // Every successful path visits every hole, overwriting captures from failed splits.
            m.bindings = vec![None; tpl.types.len()];
            bool_extends(match_tpl_str(m, value, tpl, 0))
        }
        EvalType::Any | EvalType::Unresolved | EvalType::Cutoff => Extends::Unknown,
        _ => Extends::Never,
    }
}

fn match_tpl_str<'a>(
    m: &mut InferMatch<'_, '_, 'a>,
    input: &str,
    tpl: &'a TSTemplateLiteralType<'a>,
    idx: usize,
) -> bool {
    let Some(quasi) = tpl.quasis.get(idx).map(tpl_quasi_str) else {
        return input.is_empty();
    };
    let Some(rest) = input.strip_prefix(&quasi) else {
        return false;
    };
    match_tpl_hole(m, rest, tpl, idx)
}

fn match_tpl_hole<'a>(
    m: &mut InferMatch<'_, '_, 'a>,
    rest: &str,
    tpl: &'a TSTemplateLiteralType<'a>,
    idx: usize,
) -> bool {
    let Some(hole) = tpl.types.get(idx) else {
        return rest.is_empty();
    };
    let next_quasi = tpl.quasis.get(idx + 1).map(tpl_quasi_str).unwrap_or_default();
    if idx + 1 >= tpl.types.len() && next_quasi.is_empty() {
        return capture_hole(m, rest, hole, idx);
    }
    if idx + 1 >= tpl.types.len() {
        return rest.strip_suffix(&next_quasi).is_some_and(|head| capture_hole(m, head, hole, idx));
    }
    rest.match_indices(&next_quasi).any(|(pos, _)| {
        let head = rest.get(..pos).unwrap_or_default();
        let tail = rest.get(pos..).unwrap_or_default();
        capture_hole(m, head, hole, idx) && match_tpl_str(m, tail, tpl, idx + 1)
    })
}

fn capture_hole<'a>(
    m: &mut InferMatch<'_, '_, 'a>,
    sub: &str,
    hole: &'a TSType<'a>,
    idx: usize,
) -> bool {
    let TSType::TSInferType(infer) = unparen(hole) else {
        let hole_ty = eval_ts_type(m.scope, hole, m.state);
        return eval_assignable(
            &EvalType::StringLit { value: sub.to_owned(), label: None },
            &hole_ty,
            m.state,
        ) == Extends::Always;
    };
    let Some(val) = coerce_inferred_str(m, sub, infer.type_parameter.constraint.as_ref()) else {
        return false;
    };
    let Some(slot) = m.bindings.get_mut(idx) else {
        return false;
    };
    *slot = Some((
        infer.type_parameter.name.name.as_str().to_owned(),
        BoundParam { val, text: String::new() },
    ));
    true
}

fn finite_number(text: &str) -> Option<f64> {
    // TS excludes the empty template capture even though Number("") is zero.
    // Oxc 0.152 also accepts a leading '+' after a radix prefix via from_str_radix.
    if text.is_empty()
        || text
            .split_once('+')
            .is_some_and(|(prefix, _)| prefix.ends_with(['x', 'X', 'b', 'B', 'o', 'O']))
    {
        return None;
    }
    let value = text.string_to_number();
    value.is_finite().then_some(value)
}

fn inferred_number<'a>(sub: &str) -> Option<EvalType<'a>> {
    let n = finite_number(sub)?;
    // TypeScript only infers a literal when it round-trips through Number.
    let text = n.to_js_string();
    Some(if text == sub {
        EvalType::NumberLit { text, key: NumKey::from(n), label: None }
    } else {
        EvalType::Number
    })
}

fn coerce_inferred_str<'a>(
    m: &mut InferMatch<'_, '_, 'a>,
    sub: &str,
    constraint: Option<&'a TSType<'a>>,
) -> Option<EvalType<'a>> {
    let Some(c_ast) = constraint else {
        return Some(EvalType::StringLit { value: sub.to_owned(), label: None });
    };
    let c_ty = eval_ts_type(m.scope, c_ast, m.state);
    let candidate = if matches!(c_ty, EvalType::Number) {
        inferred_number(sub)?
    } else {
        EvalType::StringLit { value: sub.to_owned(), label: None }
    };
    (eval_assignable(&candidate, &c_ty, m.state) == Extends::Always).then_some(candidate)
}

fn eval_tpl_lit<'ar, 'a>(
    scope: EvalScope<'_, 'ar, 'a>,
    tpl: &'a TSTemplateLiteralType<'a>,
    state: &mut EvalState<'ar, 'a>,
) -> EvalType<'a> {
    let quasis: Vec<String> = tpl.quasis.iter().map(tpl_quasi_str).collect();
    let slots: Vec<EvalType<'a>> =
        tpl.types.iter().map(|t| eval_ts_type(scope, t, state)).collect();
    if slots.iter().any(|s| matches!(s, EvalType::Never)) {
        return EvalType::Never;
    }
    if slots.iter().any(|s| matches!(s, EvalType::Cutoff)) {
        return EvalType::Cutoff;
    }
    if slots.iter().any(|s| matches!(s, EvalType::Unresolved)) {
        return EvalType::Unresolved;
    }
    fold_tpl_patterns(&quasis, &slots).unwrap_or_else(|| coarse_tpl_pattern(quasis, &slots))
}

fn coarse_tpl_pattern<'a>(quasis: Vec<String>, slots: &[EvalType<'a>]) -> EvalType<'a> {
    let holes = slots.iter().map(HoleKind::from).collect();
    EvalType::TemplatePattern(TemplatePattern { quasis, holes })
}

fn fold_tpl_patterns<'a>(quasis: &[String], slots: &[EvalType<'a>]) -> Option<EvalType<'a>> {
    let initial = TemplatePattern { quasis: vec![quasis.first()?.clone()], holes: Vec::new() };
    let patterns = slots.iter().enumerate().try_fold(vec![initial], |acc, (i, slot)| {
        step_tpl_patterns(&acc, slot, quasis.get(i + 1)?)
    })?;
    Some(make_union(patterns.into_iter().map(EvalType::from)))
}

fn step_tpl_patterns(
    acc: &[TemplatePattern],
    slot: &EvalType<'_>,
    suffix: &str,
) -> Option<Vec<TemplatePattern>> {
    if let Some(strings) = tpl_slot_strings(slot) {
        return combine_tpl_strings(acc, &strings, suffix);
    }
    let arms = if let EvalType::Union(union) = slot {
        union.items.as_slice()
    } else if matches!(slot, EvalType::Never) {
        &[]
    } else {
        core::slice::from_ref(slot)
    };
    if acc.len().saturating_mul(arms.len()) > MAX_UNION_VARIANTS {
        return None;
    }
    Some(arms.iter().flat_map(|arm| append_slot_arm(acc, arm, suffix)).collect())
}

fn combine_tpl_strings(
    acc: &[TemplatePattern],
    strings: &[String],
    suffix: &str,
) -> Option<Vec<TemplatePattern>> {
    if acc.len().saturating_mul(strings.len()) > MAX_UNION_VARIANTS {
        return None;
    }
    Some(
        acc.iter()
            .flat_map(|pat| strings.iter().map(move |s| append_tpl_str(pat, s, suffix)))
            .collect(),
    )
}

fn append_slot_arm(
    acc: &[TemplatePattern],
    arm: &EvalType<'_>,
    suffix: &str,
) -> Vec<TemplatePattern> {
    if let Some(strings) = tpl_slot_strings(arm) {
        return acc
            .iter()
            .flat_map(|pat| strings.iter().map(move |s| append_tpl_str(pat, s, suffix)))
            .collect();
    }
    if let EvalType::TemplatePattern(inner) = arm {
        return acc.iter().map(|pat| splice_tpl_pattern(pat, inner, suffix)).collect();
    }
    let hole = HoleKind::from(arm);
    acc.iter().map(|pat| append_tpl_hole(pat, hole, suffix)).collect()
}

fn append_tpl_str(pat: &TemplatePattern, mid: &str, suffix: &str) -> TemplatePattern {
    let Some((last, head)) = pat.quasis.split_last() else {
        return TemplatePattern {
            quasis: vec![format!("{mid}{suffix}")],
            holes: pat.holes.clone(),
        };
    };
    TemplatePattern {
        quasis: head
            .iter()
            .cloned()
            .chain(core::iter::once(format!("{last}{mid}{suffix}")))
            .collect(),
        holes: pat.holes.clone(),
    }
}

fn append_tpl_hole(pat: &TemplatePattern, hole: HoleKind, suffix: &str) -> TemplatePattern {
    TemplatePattern {
        quasis: pat.quasis.iter().cloned().chain(core::iter::once(suffix.to_owned())).collect(),
        holes: pat.holes.iter().copied().chain(core::iter::once(hole)).collect(),
    }
}

fn splice_tpl_pattern(
    pat: &TemplatePattern,
    inner: &TemplatePattern,
    suffix: &str,
) -> TemplatePattern {
    let Some((inner_first, inner_rest)) = inner.quasis.split_first() else {
        return append_tpl_str(pat, "", suffix);
    };
    let merged_prefix = append_tpl_str(pat, inner_first, "");
    let joined = TemplatePattern {
        quasis: merged_prefix.quasis.into_iter().chain(inner_rest.iter().cloned()).collect(),
        holes: merged_prefix.holes.into_iter().chain(inner.holes.iter().copied()).collect(),
    };
    append_tpl_str(&joined, "", suffix)
}

impl From<TemplatePattern> for EvalType<'_> {
    fn from(pat: TemplatePattern) -> Self {
        match pat.holes.as_slice() {
            [] => Self::StringLit {
                value: pat.quasis.into_iter().next().unwrap_or_default(),
                label: None,
            },
            _ => Self::TemplatePattern(pat),
        }
    }
}

fn tpl_quasi_str(elem: &TemplateElement<'_>) -> String {
    elem.value
        .cooked
        .as_ref()
        .map(|w| w.as_str().to_owned())
        .unwrap_or_else(|| elem.value.raw.as_str().to_owned())
}

impl From<&EvalType<'_>> for HoleKind {
    fn from(ty: &EvalType<'_>) -> Self {
        use EvalType::{String, StringLit, TemplatePattern};

        match ty {
            String | StringLit { .. } | TemplatePattern(_) => Self::String,
            EvalType::Number | EvalType::NumberLit { .. } => HoleKind::Number,
            EvalType::Boolean | EvalType::BooleanLit(_) => HoleKind::Boolean,
            EvalType::Never
            | EvalType::Null
            | EvalType::Undefined
            | EvalType::Any
            | EvalType::Unknown
            | EvalType::Unresolved
            | EvalType::Opaque
            | EvalType::Cutoff
            | EvalType::Symbol
            | EvalType::ObjectKeyword
            | EvalType::Function(_)
            | EvalType::Host(..)
            | EvalType::Union(_)
            | EvalType::Tuple(_)
            | EvalType::Array(_)
            | EvalType::Object(_) => HoleKind::Unknown,
        }
    }
}

fn tpl_slot_strings(ty: &EvalType<'_>) -> Option<Vec<String>> {
    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "non-literal enum member values cannot be statically evaluated"
    )]
    match ty {
        EvalType::StringLit { value, .. } => Some(vec![value.clone()]),
        EvalType::NumberLit { text, .. } => Some(vec![text.clone()]),
        EvalType::Boolean => Some(vec!["true".to_owned(), "false".to_owned()]),
        EvalType::BooleanLit(true) => Some(vec!["true".to_owned()]),
        EvalType::BooleanLit(false) => Some(vec!["false".to_owned()]),
        EvalType::Null => Some(vec!["null".to_owned()]),
        EvalType::Undefined => Some(vec!["undefined".to_owned()]),
        EvalType::Union(u) => {
            let expanded = u.items.iter().map(tpl_slot_strings).collect::<Option<Vec<_>>>()?;
            Some(expanded.into_iter().flatten().collect())
        }
        _ => None,
    }
}

fn eval_assignable<'a>(
    lhs: &EvalType<'a>,
    rhs: &EvalType<'a>,
    state: &mut EvalState<'_, 'a>,
) -> Extends {
    if !tick_state(state) {
        return Extends::Unknown;
    }
    if matches!(lhs, EvalType::Never) || matches!(rhs, EvalType::Unknown | EvalType::Any) {
        return Extends::Always;
    }
    if matches!(lhs, EvalType::Unresolved | EvalType::Cutoff | EvalType::Any)
        || matches!(rhs, EvalType::Unresolved | EvalType::Cutoff)
    {
        return Extends::Unknown;
    }
    if matches!(lhs, EvalType::Unknown) {
        return Extends::Never;
    }
    assignable_structural(lhs, rhs, state)
}

fn assignable_structural<'a>(
    lhs: &EvalType<'a>,
    rhs: &EvalType<'a>,
    state: &mut EvalState<'_, 'a>,
) -> Extends {
    if let EvalType::Union(lefts) = lhs {
        return assignable_left_union(&lefts.items, rhs, state);
    }
    if let EvalType::Union(rights) = rhs {
        return assignable_right_union(lhs, &rights.items, state);
    }
    if matches!(rhs, EvalType::ObjectKeyword) {
        return assignable_to_object_keyword(lhs);
    }
    if let EvalType::Object(target_obj) = rhs {
        return assignable_to_object(lhs, target_obj, state);
    }
    assignable_scalar_or_composite(lhs, rhs, state)
}

fn assignable_left_union<'a>(
    lefts: &[EvalType<'a>],
    rhs: &EvalType<'a>,
    state: &mut EvalState<'_, 'a>,
) -> Extends {
    combine_conjunction(lefts.iter().map(|l| eval_assignable(l, rhs, state)))
}

fn assignable_right_union<'a>(
    lhs: &EvalType<'a>,
    rights: &[EvalType<'a>],
    state: &mut EvalState<'_, 'a>,
) -> Extends {
    rights
        .iter()
        .try_fold(Extends::Never, |acc, r| match eval_assignable(lhs, r, state) {
            Extends::Never => Some(acc),
            Extends::Unknown => Some(Extends::Unknown),
            Extends::Always => None,
        })
        .unwrap_or(Extends::Always)
}

const fn assignable_to_object_keyword(lhs: &EvalType<'_>) -> Extends {
    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "primitive and nullish types are not assignable to TS object"
    )]
    match lhs {
        EvalType::Object(_)
        | EvalType::Tuple(_)
        | EvalType::Array(_)
        | EvalType::Function(_)
        | EvalType::Host(..)
        | EvalType::ObjectKeyword => Extends::Always,
        EvalType::Opaque => Extends::Unknown,
        _ => Extends::Never,
    }
}

fn assignable_to_object<'a>(
    lhs: &EvalType<'a>,
    target: &EvalObject<'a>,
    state: &mut EvalState<'_, 'a>,
) -> Extends {
    if object_is_empty(target) {
        return bool_extends(!matches!(lhs, EvalType::Null | EvalType::Undefined));
    }
    if let [ObjectLayer::IndexSig { key, value }] = target.layers.as_slice() {
        let val = value.eval(state);
        return assignable_to_map(lhs, key, &val, state);
    }
    let EvalType::Object(src) = lhs else {
        return Extends::Never;
    };
    let checks =
        obj_keys(target).into_iter().map(|k| check_object_field_assignable(src, target, &k, state));
    combine_conjunction(checks)
}

fn check_object_field_assignable<'a>(
    src: &EvalObject<'a>,
    target: &EvalObject<'a>,
    key: &PropKey,
    state: &mut EvalState<'_, 'a>,
) -> Extends {
    let Some((target_ty, target_opt)) = lookup_object_prop(target, key, state) else {
        return Extends::Unknown;
    };
    let Some((src_ty, src_opt)) = lookup_object_prop(src, key, state) else {
        return bool_extends(target_opt);
    };
    if src_opt && !target_opt {
        return Extends::Never;
    }
    eval_assignable(&src_ty, &target_ty, state)
}

fn assignable_to_map<'a>(
    lhs: &EvalType<'a>,
    target_key: &EvalType<'a>,
    target_val: &EvalType<'a>,
    state: &mut EvalState<'_, 'a>,
) -> Extends {
    let any_value = matches!(target_val, EvalType::Any | EvalType::Unknown);
    if let EvalType::Object(obj) = lhs {
        return assignable_obj_to_map(obj, (target_key, target_val), any_value, state);
    }
    Extends::Never
}

fn assignable_obj_to_map<'a>(
    obj: &EvalObject<'a>,
    (target_key, target_val): (&EvalType<'a>, &EvalType<'a>),
    any_value: bool,
    state: &mut EvalState<'_, 'a>,
) -> Extends {
    let keys = obj_keys(obj);
    let key_checks = combine_conjunction(
        keys.iter().map(|k| eval_assignable(&EvalType::from(k), target_key, state)),
    );
    if key_checks == Extends::Never {
        return Extends::Never;
    }
    let sig_checks = obj.layers.iter().filter_map(|layer| {
        index_sig_assignable_to_map(layer, (target_key, target_val), any_value, state)
    });
    let verdict = combine_conjunction(core::iter::once(key_checks).chain(sig_checks));
    if any_value || verdict == Extends::Never {
        return verdict;
    }
    combine_conjunction(
        core::iter::once(verdict)
            .chain(keys.iter().map(|k| check_map_value(obj, k, target_val, state))),
    )
}

fn index_sig_assignable_to_map<'a>(
    layer: &ObjectLayer<'a>,
    (target_key, target_val): (&EvalType<'a>, &EvalType<'a>),
    any_value: bool,
    state: &mut EvalState<'_, 'a>,
) -> Option<Extends> {
    let ObjectLayer::IndexSig { key, value } = layer else {
        return None;
    };
    let key_ok = eval_assignable(key, target_key, state);
    if any_value || key_ok == Extends::Never {
        return Some(key_ok);
    }
    let val_ty = value.eval(state);
    Some(combine_conjunction([key_ok, eval_assignable(&val_ty, target_val, state)]))
}

fn check_map_value<'a>(
    obj: &EvalObject<'a>,
    k: &PropKey,
    target_val: &EvalType<'a>,
    state: &mut EvalState<'_, 'a>,
) -> Extends {
    lookup_object_prop(obj, k, state)
        .map(|(v, _)| eval_assignable(&v, target_val, state))
        .unwrap_or(Extends::Unknown)
}

fn combine_conjunction(verdicts: impl IntoIterator<Item = Extends>) -> Extends {
    verdicts
        .into_iter()
        .try_fold(Extends::Always, |acc, verdict| match verdict {
            Extends::Always => Some(acc),
            Extends::Unknown => Some(Extends::Unknown),
            Extends::Never => None,
        })
        .unwrap_or(Extends::Never)
}

fn assignable_scalar_or_composite<'a>(
    lhs: &EvalType<'a>,
    rhs: &EvalType<'a>,
    state: &mut EvalState<'_, 'a>,
) -> Extends {
    match (lhs, rhs) {
        (EvalType::Null, EvalType::Null)
        | (EvalType::Undefined, EvalType::Undefined)
        | (
            EvalType::String | EvalType::StringLit { .. } | EvalType::TemplatePattern(_),
            EvalType::String,
        )
        | (EvalType::Number | EvalType::NumberLit { .. }, EvalType::Number)
        | (EvalType::Boolean | EvalType::BooleanLit(_), EvalType::Boolean)
        | (EvalType::Symbol, EvalType::Symbol)
        | (EvalType::Function(_), EvalType::Function(_)) => Extends::Always,
        (EvalType::StringLit { value: a, .. }, EvalType::StringLit { value: b, .. }) => {
            bool_extends(a == b)
        }
        (EvalType::StringLit { value, .. }, EvalType::TemplatePattern(pat)) => {
            bool_extends(matches_concrete_pattern(value, pat))
        }
        (EvalType::NumberLit { key: a, .. }, EvalType::NumberLit { key: b, .. }) => {
            bool_extends(a == b)
        }
        (EvalType::BooleanLit(a), EvalType::BooleanLit(b)) => bool_extends(a == b),
        (EvalType::Array(a), EvalType::Array(b)) => eval_assignable(a, b, state),
        (EvalType::Tuple(a), EvalType::Tuple(b)) => tuple_assignable(a, b, state),
        (EvalType::Tuple(elems), EvalType::Array(elem_target)) => {
            combine_conjunction(elems.iter().map(|e| eval_assignable(&e.ty, elem_target, state)))
        }
        (EvalType::Opaque, _) | (_, EvalType::Opaque) => Extends::Unknown,
        (EvalType::Host(a, _), EvalType::Host(b, _)) => bool_unknown_or_never(a == b),
        _ => Extends::Never,
    }
}

const fn bool_unknown_or_never(same: bool) -> Extends {
    if same { Extends::Unknown } else { Extends::Never }
}

const fn bool_extends(ok: bool) -> Extends {
    if ok { Extends::Always } else { Extends::Never }
}

fn tuple_assignable<'a>(
    lhs: &[EvalTupleElem<'a>],
    rhs: &[EvalTupleElem<'a>],
    state: &mut EvalState<'_, 'a>,
) -> Extends {
    if lhs.len() != rhs.len() {
        return Extends::Never;
    }
    combine_conjunction(lhs.iter().zip(rhs).map(|(a, b)| tuple_pair_assignable(a, b, state)))
}

fn tuple_pair_assignable<'a>(
    a: &EvalTupleElem<'a>,
    b: &EvalTupleElem<'a>,
    state: &mut EvalState<'_, 'a>,
) -> Extends {
    if (a.optional && !b.optional) || (a.rest != b.rest) {
        return Extends::Never;
    }
    eval_assignable(&a.ty, &b.ty, state)
}

fn matches_concrete_pattern(text: &str, pat: &TemplatePattern) -> bool {
    let Some((first, rest_quasis)) = pat.quasis.split_first() else {
        return false;
    };
    let Some(cur) = text.strip_prefix(first) else {
        return false;
    };
    pat.holes
        .iter()
        .zip(rest_quasis)
        .try_fold(cur, |rest, (hole, sep)| match_pattern_step(rest, *hole, sep))
        .is_some_and(str::is_empty)
}

fn match_pattern_step<'s>(rest: &'s str, hole: HoleKind, sep: &str) -> Option<&'s str> {
    let end = if sep.is_empty() { rest.len() } else { find_sep_end(rest, sep)? };
    let chunk = rest.get(..end)?;
    hole_matches_str(hole, chunk).then(|| rest.get(end + sep.len()..)).flatten()
}

fn find_sep_end(rest: &str, sep: &str) -> Option<usize> {
    rest.find(sep)
}

fn hole_matches_str(hole: HoleKind, chunk: &str) -> bool {
    match hole {
        HoleKind::String | HoleKind::Unknown => true,
        HoleKind::Number => finite_number(chunk).is_some(),
        HoleKind::Boolean => matches!(chunk, "true" | "false"),
    }
}

fn flatten_eval_union(ty: EvalType<'_>) -> Vec<EvalType<'_>> {
    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "atomic types become single-element lists while Never drops out"
    )]
    match ty {
        // make_union is the only constructor and flattens its inputs.
        EvalType::Union(u) => u.items,
        EvalType::Never => Vec::new(),
        other => vec![other],
    }
}

fn union_items(ty: EvalType<'_>) -> impl Iterator<Item = EvalType<'_>> {
    let (single, arms) =
        if let EvalType::Union(union) = ty { (None, union.items) } else { (Some(ty), Vec::new()) };
    single.into_iter().chain(arms).filter(|item| !matches!(item, EvalType::Never))
}

fn make_union<'a>(items: impl IntoIterator<Item = EvalType<'a>>) -> EvalType<'a> {
    let mut seen = BTreeSet::new();
    let flat: Vec<EvalType<'a>> = items
        .into_iter()
        .flat_map(union_items)
        .filter(|item| crate::claim(&mut seen, eval_key(item, 0)))
        .collect();
    if flat.iter().any(|x| matches!(x, EvalType::Any)) {
        return EvalType::Any;
    }
    match flat.as_slice() {
        [] => EvalType::Never,
        [_] => flat.into_iter().next().unwrap_or(EvalType::Never),
        _ => EvalType::Union(EvalUnion { name: None, items: flat }),
    }
}

fn make_intersection<'a>(items: impl IntoIterator<Item = EvalType<'a>>) -> EvalType<'a> {
    items.into_iter().reduce(intersect_two).unwrap_or(EvalType::Unknown)
}

fn intersect_two<'a>(a: EvalType<'a>, b: EvalType<'a>) -> EvalType<'a> {
    match (a, b) {
        (EvalType::Never, _) | (_, EvalType::Never) => EvalType::Never,
        (EvalType::Any, _) | (_, EvalType::Any) => EvalType::Any,
        (EvalType::Cutoff, _) | (_, EvalType::Cutoff) => EvalType::Cutoff,
        (EvalType::Unknown, other) | (other, EvalType::Unknown) => other,
        (EvalType::Unresolved, _) | (_, EvalType::Unresolved) => EvalType::Unresolved,
        (EvalType::Union(lefts), right) => {
            make_union(lefts.items.into_iter().map(|l| intersect_two(l, right.clone())))
        }
        (left, EvalType::Union(rights)) => {
            make_union(rights.items.into_iter().map(|r| intersect_two(left.clone(), r)))
        }
        (EvalType::Object(o), other) if object_is_empty(&o) => intersect_empty_object(other),
        (other, EvalType::Object(o)) if object_is_empty(&o) => intersect_empty_object(other),
        (EvalType::Object(a), EvalType::Object(b)) => EvalType::Object(EvalObject {
            name: None,
            layers: a.layers.into_iter().chain(b.layers).collect(),
        }),
        (left, right) => intersect_scalars(left, right),
    }
}

fn intersect_empty_object(other: EvalType<'_>) -> EvalType<'_> {
    if matches!(other, EvalType::Null | EvalType::Undefined) { EvalType::Never } else { other }
}

fn intersect_scalars<'a>(left: EvalType<'a>, right: EvalType<'a>) -> EvalType<'a> {
    match (left, right) {
        (EvalType::String, EvalType::String) => EvalType::String,
        (EvalType::String, s @ (EvalType::StringLit { .. } | EvalType::TemplatePattern(_)))
        | (s @ (EvalType::StringLit { .. } | EvalType::TemplatePattern(_)), EvalType::String) => s,
        (EvalType::StringLit { value: a, label }, EvalType::StringLit { value: b, .. })
            if a == b =>
        {
            EvalType::StringLit { value: a, label }
        }
        (EvalType::StringLit { value, label }, EvalType::TemplatePattern(p))
        | (EvalType::TemplatePattern(p), EvalType::StringLit { value, label })
            if matches_concrete_pattern(&value, &p) =>
        {
            EvalType::StringLit { value, label }
        }
        (EvalType::Number, EvalType::Number) => EvalType::Number,
        (EvalType::Number, n @ EvalType::NumberLit { .. })
        | (n @ EvalType::NumberLit { .. }, EvalType::Number) => n,
        (EvalType::NumberLit { text, key: a, label }, EvalType::NumberLit { key: b, .. })
            if a == b =>
        {
            EvalType::NumberLit { text, key: a, label }
        }
        (EvalType::Boolean, EvalType::Boolean) => EvalType::Boolean,
        (EvalType::Boolean, b @ EvalType::BooleanLit(_))
        | (b @ EvalType::BooleanLit(_), EvalType::Boolean) => b,
        (EvalType::BooleanLit(a), EvalType::BooleanLit(b)) if a == b => EvalType::BooleanLit(a),
        (EvalType::Null, EvalType::Null) => EvalType::Null,
        (EvalType::Undefined, EvalType::Undefined) => EvalType::Undefined,
        (EvalType::Symbol, EvalType::Symbol) => EvalType::Symbol,
        (EvalType::ObjectKeyword, EvalType::ObjectKeyword) => EvalType::ObjectKeyword,
        (EvalType::Opaque, _) | (_, EvalType::Opaque) => EvalType::Opaque,
        _ => EvalType::Never,
    }
}

fn obj_keys(obj: &EvalObject<'_>) -> Vec<PropKey> {
    obj.layers
        .iter()
        .flat_map(layer_keys)
        .scan(BTreeSet::new(), |seen, key| {
            Some(crate::claim(seen, key.name.clone()).then_some(key))
        })
        .flatten()
        .collect()
}

fn layer_keys(layer: &ObjectLayer<'_>) -> Vec<PropKey> {
    match layer {
        ObjectLayer::Literal { fields, .. } => fields.iter().map(|f| f.key.clone()).collect(),
        ObjectLayer::Computed { fields, .. } => fields.iter().map(|f| f.key.clone()).collect(),
        ObjectLayer::Mapped { groups, .. } => groups.iter().map(|g| g.key.clone()).collect(),
        ObjectLayer::IndexSig { .. } => Vec::new(),
    }
}

fn contains_index_sig(obj: &EvalObject<'_>) -> bool {
    obj.layers.iter().any(|layer| matches!(layer, ObjectLayer::IndexSig { .. }))
}

fn obj_props<'a>(
    obj: &EvalObject<'a>,
    state: &mut EvalState<'_, 'a>,
) -> Vec<(PropKey, bool, EvalType<'a>)> {
    obj_keys(obj)
        .into_iter()
        .filter_map(|k| lookup_object_prop(obj, &k, state).map(|(v, opt)| (k, opt, v)))
        .collect()
}

fn object_key_optional(obj: &EvalObject<'_>, key: &str) -> bool {
    obj.layers.iter().rev().find_map(|layer| layer_key_optional(layer, key)).unwrap_or(false)
}

fn layer_key_optional(layer: &ObjectLayer<'_>, key: &str) -> Option<bool> {
    match layer {
        ObjectLayer::Literal { fields, index, .. } => Some(fields.get(*index.get(key)?)?.optional),
        ObjectLayer::Computed { fields, index } => Some(fields.get(*index.get(key)?)?.optional),
        ObjectLayer::Mapped { groups, index, .. } => Some(groups.get(*index.get(key)?)?.optional),
        ObjectLayer::IndexSig { .. } => None,
    }
}

fn key_matches_index_sig(prop: &PropKey, sig_key: &EvalType<'_>) -> bool {
    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "non-key signature types cannot match string/number keys"
    )]
    match sig_key {
        EvalType::String => true,
        EvalType::Number => prop.is_numeric,
        EvalType::StringLit { value, .. } => !prop.is_numeric && prop.name == *value,
        EvalType::NumberLit { text, .. } => prop.is_numeric && prop.name == *text,
        EvalType::TemplatePattern(pat) => {
            !prop.is_numeric && matches_concrete_pattern(&prop.name, pat)
        }
        EvalType::Union(arms) => arms.items.iter().any(|a| key_matches_index_sig(prop, a)),
        _ => false,
    }
}

fn lookup_object_prop<'a>(
    obj: &EvalObject<'a>,
    key: &PropKey,
    state: &mut EvalState<'_, 'a>,
) -> Option<(EvalType<'a>, bool)> {
    // Derived fields follow their bases. Explicit fields outrank index signatures.
    let layers = obj.layers.iter().rev();
    layers
        .clone()
        .filter(|layer| !matches!(layer, ObjectLayer::IndexSig { .. }))
        .chain(layers.filter(|layer| matches!(layer, ObjectLayer::IndexSig { .. })))
        .find_map(|layer| lookup_layer_prop(layer, key, state))
}

fn lookup_layer_prop<'a>(
    layer: &ObjectLayer<'a>,
    key: &PropKey,
    state: &mut EvalState<'_, 'a>,
) -> Option<(EvalType<'a>, bool)> {
    match layer {
        ObjectLayer::Literal { fields, index, file, source, env, packages, chain, .. } => {
            let field = fields.get(*index.get(&key.name)?)?;
            let ctx = LayerCtx {
                file: *file,
                source,
                env: env.as_ref(),
                packages,
                chain: chain.as_ref(),
            };
            let val = eval_field_body(field.body, ctx, state);
            Some((val, field.optional))
        }
        ObjectLayer::Computed { fields, index } => {
            let field = fields.get(*index.get(&key.name)?)?;
            Some((field.value.clone(), field.optional))
        }
        ObjectLayer::Mapped {
            groups,
            index,
            param,
            body,
            file,
            source,
            env,
            packages,
            chain,
            ..
        } => {
            let group = groups.get(*index.get(&key.name)?)?;
            let ctx = LayerCtx {
                file: *file,
                source,
                env: env.as_ref(),
                packages,
                chain: chain.as_ref(),
            };
            let val =
                eval_mapped_group(ctx, MappedEval { param, body: (*body)? }, &group.inputs, state);
            Some((val, group.optional))
        }
        ObjectLayer::IndexSig { key: sig_key, value } => {
            key_matches_index_sig(key, sig_key).then(|| (value.eval(state), false))
        }
    }
}

#[derive(Clone, Copy)]
struct MappedEval<'m, 'a> {
    param: &'m str,
    body: &'a TSType<'a>,
}

fn eval_mapped_group<'a>(
    ctx: LayerCtx<'_, 'a>,
    mapped: MappedEval<'_, 'a>,
    inputs: &[EvalType<'a>],
    state: &mut EvalState<'_, 'a>,
) -> EvalType<'a> {
    let vals = inputs.iter().map(|orig_k| {
        let bound = BoundParam { val: orig_k.clone(), text: String::new() };
        let next_env = push_frame(ctx.env, vec![(mapped.param.to_owned(), bound)]);
        eval_in_layer(LayerCtx { env: Some(&next_env), ..ctx }, mapped.body, state)
    });
    make_union(vals)
}

fn eval_field_body<'a>(
    body: FieldBody<'a>,
    ctx: LayerCtx<'_, 'a>,
    state: &mut EvalState<'_, 'a>,
) -> EvalType<'a> {
    match body {
        FieldBody::Type(ty) => eval_in_layer(ctx, ty, state),
        FieldBody::Method => EvalType::Function(String::new()),
    }
}

#[derive(Clone, Copy)]
struct LayerCtx<'l, 'a> {
    chain: Option<&'l Rc<EvalChain<'a>>>,
    file: Option<&'a Path>,
    source: &'a str,
    env: Option<&'l Rc<EnvFrame<'a>>>,
    packages: &'l [&'a Path],
}

fn eval_in_layer<'a>(
    layer: LayerCtx<'_, 'a>,
    body: &'a TSType<'a>,
    state: &mut EvalState<'_, 'a>,
) -> EvalType<'a> {
    let ctx = EvalCtx {
        arena: state.arena,
        declarations: state.declarations,
        references: &[],
        declaration_file: None,
        source: layer.source,
        file: layer.file,
        package_range: false,
        packages: layer.packages.to_vec(),
    };
    let env_opt = layer.env.cloned();
    let scope = EvalScope { ctx: &ctx, env: &env_opt, chain: layer.chain };
    eval_ts_type(scope, body, state)
}

impl<'a> LazyValue<'a> {
    fn eval(&self, state: &mut EvalState<'_, 'a>) -> EvalType<'a> {
        let Self::Ast { body, file, source, env, packages, chain } = self;
        eval_in_layer(
            LayerCtx { file: *file, source, env: env.as_ref(), packages, chain: chain.as_ref() },
            body,
            state,
        )
    }
}

fn from_union_members<'a>(members: Vec<UnionMember>, name: Option<String>) -> EvalType<'a> {
    let arms = members.into_iter().map(EvalType::from);
    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "non-union collapsed results remain unchanged"
    )]
    match make_union(arms) {
        EvalType::Union(mut u) => {
            u.name = name;
            EvalType::Union(u)
        }
        other => other,
    }
}

impl From<UnionMember> for EvalType<'_> {
    fn from(member: UnionMember) -> Self {
        match member {
            UnionMember::StringLiteral { value, label } => Self::StringLit { value, label },
            UnionMember::NumberLiteral { text, label } => finite_number(&text)
                .map(|n| Self::NumberLit { text, key: n.into(), label })
                .unwrap_or(Self::Unknown),
            UnionMember::String => Self::String,
            UnionMember::Number => Self::Number,
            UnionMember::Boolean => Self::Boolean,
        }
    }
}

impl From<TypeAnalysis> for EvalType<'_> {
    fn from(analysis: TypeAnalysis) -> Self {
        let base = match (analysis.is_never, analysis.ty.kind) {
            (true, _) => return Self::Never,
            (false, ValueKind::String) => Self::String,
            (false, ValueKind::Number) => Self::Number,
            (false, ValueKind::Boolean) => Self::Boolean,
            (false, ValueKind::Union(members)) => from_union_members(members, None),
            (false, ValueKind::Alias { name, members }) => from_union_members(members, Some(name)),
            (false, ValueKind::JsOnly(host)) => Self::from(host),
            (false, ValueKind::Json(_) | ValueKind::Unknown(_)) => Self::Unknown,
        };
        with_nullish_type(base, analysis.ty.nullish)
    }
}

impl From<HostValue> for EvalType<'_> {
    fn from(host: HostValue) -> Self {
        use HostKind::{Date, Element, Function, Opaque};

        match host.kind {
            Function => Self::Function(host.text),
            Date | Element | Opaque => Self::Host(host.kind, host.text),
        }
    }
}

fn with_nullish_type(base: EvalType<'_>, nullish: Nullish) -> EvalType<'_> {
    let present = (!matches!(base, EvalType::Never)).then_some(base);
    let extra = match nullish {
        Nullish::Neither => [None, None],
        Nullish::Null => [Some(EvalType::Null), None],
        Nullish::Undefined => [Some(EvalType::Undefined), None],
        Nullish::Both => [Some(EvalType::Null), Some(EvalType::Undefined)],
    };
    make_union(present.into_iter().chain(extra.into_iter().flatten()))
}

struct LowerContext<'a> {
    nullish: Nullish,
    fallback: &'a str,
    alias_hint: Option<String>,
}

fn to_type_analysis<'a>(
    value: &EvalType<'a>,
    fallback: &str,
    alias_hint: Option<String>,
    state: &mut EvalState<'_, 'a>,
) -> TypeAnalysis {
    if matches!(value, EvalType::Never) {
        return TypeAnalysis {
            ty: ValueType {
                kind: ValueKind::Unknown("never".to_owned()),
                nullish: Nullish::Neither,
            },
            lattice: TypeCertainty::CONCRETE,
            is_fn_type: false,
            is_never: true,
        };
    }
    let flat = flatten_eval_union(value.clone());
    let (nullish, present) = partition_nullish(flat);
    if present.is_empty() {
        return TypeAnalysis {
            ty: ValueType { kind: ValueKind::Unknown(String::new()), nullish },
            lattice: TypeCertainty::NULLISH,
            is_fn_type: false,
            is_never: false,
        };
    }
    lower_present_eval(&present, LowerContext { nullish, fallback, alias_hint }, state)
}

fn nullish_step(acc: Nullish, item: &EvalType<'_>) -> Nullish {
    if matches!(item, EvalType::Null) {
        acc.union(Nullish::Null)
    } else if matches!(item, EvalType::Undefined) {
        acc.union(Nullish::Undefined)
    } else {
        acc
    }
}

fn partition_nullish(items: Vec<EvalType<'_>>) -> (Nullish, Vec<EvalType<'_>>) {
    let nullish = items.iter().fold(Nullish::Neither, nullish_step);
    let present = items
        .into_iter()
        .filter(|item| !matches!(item, EvalType::Null | EvalType::Undefined))
        .collect();
    (nullish, present)
}

fn lower_present_eval<'a>(
    present: &[EvalType<'a>],
    ctx: LowerContext<'_>,
    state: &mut EvalState<'_, 'a>,
) -> TypeAnalysis {
    let has_unresolved = present.iter().any(|x| matches!(x, EvalType::Unresolved));
    let has_opaque = present.iter().any(is_eval_opaque);
    let has_concrete =
        present.iter().any(|x| !matches!(x, EvalType::Unresolved) && !is_eval_opaque(x));
    let lattice = TypeCertainty { has_concrete, has_unresolved, has_opaque_or_any: has_opaque };
    let nullish = ctx.nullish;
    let fallback = ctx.fallback;
    if has_unresolved || has_opaque {
        return TypeAnalysis {
            ty: ValueType { kind: ValueKind::Unknown(fallback.to_owned()), nullish },
            lattice,
            is_fn_type: false,
            is_never: false,
        };
    }
    lower_concrete_present(present, ctx, state).unwrap_or_else(|| TypeAnalysis {
        ty: ValueType { kind: ValueKind::Unknown(fallback.to_owned()), nullish },
        lattice,
        is_fn_type: false,
        is_never: false,
    })
}

const fn is_eval_opaque(ty: &EvalType<'_>) -> bool {
    matches!(
        ty,
        EvalType::Any
            | EvalType::Unknown
            | EvalType::Opaque
            | EvalType::Cutoff
            | EvalType::Symbol
            | EvalType::ObjectKeyword
    )
}

fn lower_concrete_present<'a>(
    present: &[EvalType<'a>],
    ctx: LowerContext<'_>,
    state: &mut EvalState<'_, 'a>,
) -> Option<TypeAnalysis> {
    if present.iter().all(|x| matches!(x, EvalType::Host(..) | EvalType::Function(_))) {
        return Some(lower_host_present(present, ctx.nullish, ctx.fallback));
    }
    let normalized = collapse_bool_literals(present);
    if let [single] = normalized.as_slice() {
        return lower_single_concrete(single, ctx, state);
    }
    if let [a, b] = normalized.as_slice()
        && let (Some(sa), Some(sb)) = (eval_to_shape(a, state), eval_to_shape(b, state))
        && let Some(one_or_many) = one_or_many_shape(sa, sb)
    {
        return Some(TypeAnalysis {
            ty: ValueType { kind: ValueKind::Json(one_or_many), nullish: ctx.nullish },
            lattice: TypeCertainty::CONCRETE,
            is_fn_type: false,
            is_never: false,
        });
    }
    lower_eval_union(normalized, ctx.nullish, ctx.alias_hint)
}

fn lower_host_present(present: &[EvalType<'_>], nullish: Nullish, fallback: &str) -> TypeAnalysis {
    match present {
        [EvalType::Function(text)] => TypeAnalysis {
            ty: ValueType {
                kind: ValueKind::JsOnly(HostValue {
                    kind: HostKind::Function,
                    text: if text.is_empty() { fallback.to_owned() } else { text.clone() },
                }),
                nullish,
            },
            lattice: TypeCertainty::CONCRETE,
            is_fn_type: true,
            is_never: false,
        },
        [EvalType::Host(kind, text)] => TypeAnalysis {
            ty: ValueType {
                kind: ValueKind::JsOnly(HostValue {
                    kind: *kind,
                    text: if text.is_empty() { fallback.to_owned() } else { text.clone() },
                }),
                nullish,
            },
            lattice: TypeCertainty::CONCRETE,
            is_fn_type: false,
            is_never: false,
        },
        _ => TypeAnalysis {
            ty: ValueType {
                kind: ValueKind::JsOnly(HostValue {
                    kind: HostKind::Opaque,
                    text: fallback.to_owned(),
                }),
                nullish,
            },
            lattice: TypeCertainty::CONCRETE,
            is_fn_type: false,
            is_never: false,
        },
    }
}

fn collapse_bool_literals<'a>(items: &[EvalType<'a>]) -> Vec<EvalType<'a>> {
    let has_t = items.iter().any(|x| matches!(x, EvalType::BooleanLit(true)));
    let has_f = items.iter().any(|x| matches!(x, EvalType::BooleanLit(false)));
    if !has_t || !has_f {
        return items.to_vec();
    }
    items
        .iter()
        .filter(|x| !matches!(x, EvalType::BooleanLit(_)))
        .cloned()
        .chain(core::iter::once(EvalType::Boolean))
        .collect()
}

fn one_or_many_shape(a: JsonShape, b: JsonShape) -> Option<JsonShape> {
    match (a, b) {
        (one, JsonShape::Array(many)) | (JsonShape::Array(many), one) if one == *many => {
            Some(JsonShape::OneOrMany(many))
        }
        _ => None,
    }
}

fn lower_single_concrete<'a>(
    single: &EvalType<'a>,
    ctx: LowerContext<'_>,
    state: &mut EvalState<'_, 'a>,
) -> Option<TypeAnalysis> {
    let (kind, is_fn_type) = single_concrete_kind(single, ctx.fallback, ctx.alias_hint, state)?;
    Some(TypeAnalysis {
        ty: ValueType { kind, nullish: ctx.nullish },
        lattice: TypeCertainty::CONCRETE,
        is_fn_type,
        is_never: false,
    })
}

fn single_concrete_kind<'a>(
    single: &EvalType<'a>,
    fallback: &str,
    alias_hint: Option<String>,
    state: &mut EvalState<'_, 'a>,
) -> Option<(ValueKind, bool)> {
    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "non-literal enum member values cannot be statically evaluated"
    )]
    match single {
        EvalType::String | EvalType::TemplatePattern(_) => Some((ValueKind::String, false)),
        EvalType::Number => Some((ValueKind::Number, false)),
        EvalType::Boolean | EvalType::BooleanLit(_) => Some((ValueKind::Boolean, false)),
        EvalType::StringLit { value, label } => {
            let members =
                vec![UnionMember::StringLiteral { value: value.clone(), label: label.clone() }];
            Some((wrap_alias_kind(alias_hint, members), false))
        }
        EvalType::NumberLit { text, label, .. } => {
            let members =
                vec![UnionMember::NumberLiteral { text: text.clone(), label: label.clone() }];
            Some((wrap_alias_kind(alias_hint, members), false))
        }
        EvalType::Function(text) => Some((
            ValueKind::JsOnly(HostValue {
                kind: HostKind::Function,
                text: if text.is_empty() { fallback.to_owned() } else { text.clone() },
            }),
            true,
        )),
        EvalType::Host(kind, text) => Some((
            ValueKind::JsOnly(HostValue {
                kind: *kind,
                text: if text.is_empty() { fallback.to_owned() } else { text.clone() },
            }),
            false,
        )),
        EvalType::Array(_) | EvalType::Tuple(_) | EvalType::Object(_) => {
            Some((ValueKind::Json(eval_to_shape(single, state)?), false))
        }
        _ => None,
    }
}

fn wrap_alias_kind(alias_hint: Option<String>, members: Vec<UnionMember>) -> ValueKind {
    match alias_hint {
        Some(name) => ValueKind::Alias { name, members },
        None => ValueKind::Union(members),
    }
}

fn lower_eval_union(
    items: Vec<EvalType<'_>>,
    nullish: Nullish,
    alias_hint: Option<String>,
) -> Option<TypeAnalysis> {
    let mut seen = BTreeSet::new();
    let members = items
        .into_iter()
        .map(UnionMember::try_from)
        .filter(|result| match result {
            Ok(member) => crate::claim(&mut seen, member.clone()),
            Err(NotUnionMember) => true,
        })
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    (!members.is_empty()).then_some(TypeAnalysis {
        ty: ValueType { kind: wrap_alias_kind(alias_hint, members), nullish },
        lattice: TypeCertainty::CONCRETE,
        is_fn_type: false,
        is_never: false,
    })
}

#[derive(Debug)]
struct NotUnionMember;

impl TryFrom<EvalType<'_>> for UnionMember {
    type Error = NotUnionMember;

    fn try_from(item: EvalType<'_>) -> Result<Self, Self::Error> {
        let member = match item {
            EvalType::StringLit { value, label } => Self::StringLiteral { value, label },
            EvalType::NumberLit { text, label, .. } => Self::NumberLiteral { text, label },
            EvalType::String | EvalType::TemplatePattern(_) => Self::String,
            EvalType::Number => Self::Number,
            EvalType::Boolean | EvalType::BooleanLit(_) => Self::Boolean,
            EvalType::Never
            | EvalType::Null
            | EvalType::Undefined
            | EvalType::Any
            | EvalType::Unknown
            | EvalType::Unresolved
            | EvalType::Opaque
            | EvalType::Cutoff
            | EvalType::Symbol
            | EvalType::ObjectKeyword
            | EvalType::Function(_)
            | EvalType::Host(..)
            | EvalType::Union(_)
            | EvalType::Tuple(_)
            | EvalType::Array(_)
            | EvalType::Object(_) => return Err(NotUnionMember),
        };
        Ok(member)
    }
}

fn eval_to_shape<'a>(ty: &EvalType<'a>, state: &mut EvalState<'_, 'a>) -> Option<JsonShape> {
    if state.shape_depth >= MAX_EVAL_DEPTH {
        return None;
    }
    state.shape_depth += 1;
    let result = shape_at_depth(ty, state);
    state.shape_depth -= 1;
    result
}

fn shape_at_depth<'a>(ty: &EvalType<'a>, state: &mut EvalState<'_, 'a>) -> Option<JsonShape> {
    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "non-literal enum member values cannot be statically evaluated"
    )]
    match ty {
        EvalType::String | EvalType::TemplatePattern(_) => Some(JsonShape::String),
        EvalType::Number => Some(JsonShape::Number),
        EvalType::Boolean | EvalType::BooleanLit(_) => Some(JsonShape::Boolean),
        EvalType::StringLit { value, label } => Some(JsonShape::Union {
            name: None,
            members: vec![UnionMember::StringLiteral {
                value: value.clone(),
                label: label.clone(),
            }],
        }),
        EvalType::NumberLit { text, label, .. } => Some(JsonShape::Union {
            name: None,
            members: vec![UnionMember::NumberLiteral { text: text.clone(), label: label.clone() }],
        }),
        EvalType::Array(inner) => Some(JsonShape::Array(Box::new(eval_to_shape(inner, state)?))),
        EvalType::Tuple(elems) => tuple_to_shape(elems, state),
        EvalType::Object(obj) => object_to_shape(obj, state),
        EvalType::Union(u) => union_to_shape(u.name.clone(), &u.items, state),
        _ => None,
    }
}

fn union_to_shape<'a>(
    name: Option<String>,
    items: &[EvalType<'a>],
    state: &mut EvalState<'_, 'a>,
) -> Option<JsonShape> {
    let norm = collapse_bool_literals(items);
    if let [a, b] = norm.as_slice()
        && let (Some(sa), Some(sb)) = (eval_to_shape(a, state), eval_to_shape(b, state))
        && let Some(om) = one_or_many_shape(sa, sb)
    {
        return Some(om);
    }
    let analysis = lower_eval_union(norm, Nullish::Neither, name)?;
    analysis.ty.kind.into_shape(None)
}

fn is_json_map_key(key: &EvalType<'_>) -> bool {
    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "only string/number/literal keys can index JSON maps"
    )]
    match key {
        EvalType::String
        | EvalType::TemplatePattern(_)
        | EvalType::Number
        | EvalType::StringLit { .. }
        | EvalType::NumberLit { .. } => true,
        EvalType::Union(arms) => arms.items.iter().all(is_json_map_key),
        _ => false,
    }
}

fn tuple_to_shape<'a>(
    elems: &[EvalTupleElem<'a>],
    state: &mut EvalState<'_, 'a>,
) -> Option<JsonShape> {
    if elems.is_empty() {
        return None;
    }
    if let [single] = elems
        && single.rest
    {
        return Some(JsonShape::Array(Box::new(eval_to_shape(&single.ty, state)?)));
    }
    if let [first, last] = elems
        && !first.optional
        && !first.rest
        && last.rest
    {
        return Some(JsonShape::Rest {
            first: Box::new(eval_to_shape(&first.ty, state)?),
            rest: Box::new(eval_to_shape(&last.ty, state)?),
        });
    }
    let mut seen_opt = false;
    let items: Option<Vec<(JsonShape, Presence)>> =
        elems.iter().map(|elem| tuple_elem_shape(elem, &mut seen_opt, state)).collect();
    items.map(JsonShape::Tuple)
}

fn tuple_elem_shape<'a>(
    elem: &EvalTupleElem<'a>,
    seen_opt: &mut bool,
    state: &mut EvalState<'_, 'a>,
) -> Option<(JsonShape, Presence)> {
    if elem.rest || (*seen_opt && !elem.optional) {
        return None;
    }
    *seen_opt |= elem.optional;
    let presence = if elem.optional { Presence::Optional } else { Presence::Required };
    Some((eval_to_shape(&elem.ty, state)?, presence))
}

enum PropOutcome {
    Field(Field),
    Dropped(String),
}

fn object_to_shape<'a>(obj: &EvalObject<'a>, state: &mut EvalState<'_, 'a>) -> Option<JsonShape> {
    if let [ObjectLayer::IndexSig { key, value }] = obj.layers.as_slice()
        && is_json_map_key(key)
    {
        let val = value.eval(state);
        return Some(JsonShape::Map(Box::new(eval_to_shape(&val, state)?)));
    }
    if contains_index_sig(obj) {
        return None;
    }
    let outcomes: Vec<PropOutcome> = obj_props(obj, state)
        .into_iter()
        .map(|(key, opt, val)| classify_object_prop(key.name, opt, val, state))
        .collect::<Option<Vec<_>>>()?;
    let (field_outcomes, dropped_outcomes): (Vec<_>, Vec<_>) =
        outcomes.into_iter().partition(|o| matches!(o, PropOutcome::Field(_)));
    let fields: Vec<Field> = field_outcomes
        .into_iter()
        .filter_map(|o| match o {
            PropOutcome::Field(field) => Some(field),
            PropOutcome::Dropped(_) => None,
        })
        .collect();
    let dropped: Vec<String> = dropped_outcomes
        .into_iter()
        .filter_map(|o| match o {
            PropOutcome::Dropped(name) => Some(name),
            PropOutcome::Field(_) => None,
        })
        .collect();
    (!fields.is_empty()).then_some(JsonShape::Object { name: obj.name.clone(), fields, dropped })
}

fn classify_object_prop<'a>(
    name: String,
    opt: bool,
    val: EvalType<'a>,
    state: &mut EvalState<'_, 'a>,
) -> Option<PropOutcome> {
    let Some((nullish, non_null)) = split_prop_nullish(val) else {
        return Some(PropOutcome::Dropped(name));
    };
    let shape = eval_to_shape(&non_null, state)?;
    let presence =
        if opt || nullish != Nullish::Neither { Presence::Optional } else { Presence::Required };
    Some(PropOutcome::Field(Field { name, shape, presence }))
}

fn split_prop_nullish(val: EvalType<'_>) -> Option<(Nullish, EvalType<'_>)> {
    if let EvalType::Union(ref u) = val
        && !u.items.iter().any(|x| matches!(x, EvalType::Null | EvalType::Undefined))
    {
        return (!matches!(u.items.as_slice(), [EvalType::Function(_)]))
            .then_some((Nullish::Neither, val));
    }
    let (nullish, rest) = partition_nullish(flatten_eval_union(val));
    (!matches!(rest.as_slice(), [EvalType::Function(_)])).then(|| (nullish, make_union(rest)))
}

/// Copy source spelling except at free type references identified by Oxc.
fn format_ts_type(ty: &TSType<'_>, source: &str, scope: EvalScope<'_, '_, '_>) -> String {
    let span = ty.span();
    let Some(env) = scope.env.as_ref() else {
        return span.source_text(source).to_owned();
    };
    let mut printer = TypePrinter {
        source,
        env,
        cursor: span.start,
        output: String::with_capacity(span.source_text(source).len()),
        arguments: BTreeMap::new(),
        context: Precedence::Loose,
        shadowed: Vec::new(),
        inferred: Vec::new(),
    };
    printer.visit_ts_type(ty);
    let tail = Span::new(printer.cursor, span.end).source_text(source);
    let () = write!(printer.output, "{tail}").unwrap_or(());
    printer.output
}

fn format_union_arms<'a>(
    arms: &[&'a TSType<'a>],
    source: &str,
    scope: EvalScope<'_, '_, 'a>,
) -> String {
    arms.iter().map(|arm| format_ts_type(arm, source, scope)).collect::<Vec<_>>().join(" | ")
}

struct TypePrinter<'s, 'a, 'env> {
    source: &'s str,
    env: &'s Rc<EnvFrame<'env>>,
    cursor: u32,
    output: String,
    arguments: BTreeMap<&'a str, Precedence>,
    context: Precedence,
    shadowed: Vec<&'a str>,
    inferred: Vec<&'a str>,
}

impl<'a> Visit<'a> for TypePrinter<'_, 'a, '_> {
    fn visit_ts_type(&mut self, it: &TSType<'a>) {
        let depth = self.shadowed.len();
        let outer = self.context;
        self.context = type_context(it, outer);
        walk::walk_ts_type(self, it);
        self.context = outer;
        self.shadowed.truncate(depth);
    }

    fn visit_ts_type_reference(&mut self, it: &TSTypeReference<'a>) {
        substitute_reference(self, it);
    }

    fn visit_ts_signature(&mut self, it: &TSSignature<'a>) {
        let depth = self.shadowed.len();
        walk::walk_ts_signature(self, it);
        self.shadowed.truncate(depth);
    }

    fn visit_ts_optional_type(&mut self, it: &TSOptionalType<'a>) {
        let outer = self.context;
        self.context = Precedence::Postfix;
        walk::walk_ts_optional_type(self, it);
        self.context = outer;
    }

    fn visit_ts_indexed_access_type(&mut self, it: &TSIndexedAccessType<'a>) {
        self.context = Precedence::Postfix;
        self.visit_ts_type(&it.object_type);
        self.context = Precedence::Loose;
        self.visit_ts_type(&it.index_type);
    }

    fn visit_ts_type_parameter_declaration(&mut self, it: &TSTypeParameterDeclaration<'a>) {
        self.shadowed = self
            .shadowed
            .iter()
            .copied()
            .chain(it.params.iter().map(|p| p.name.name.as_str()))
            .collect();
        walk::walk_ts_type_parameter_declaration(self, it);
    }

    fn visit_ts_mapped_type(&mut self, it: &TSMappedType<'a>) {
        self.visit_ts_type(&it.constraint);
        self.shadowed = self.shadowed.iter().copied().chain([it.key.name.as_str()]).collect();
        visit_mapped_body(self, it);
    }

    fn visit_ts_infer_type(&mut self, it: &TSInferType<'a>) {
        self.inferred =
            self.inferred.iter().copied().chain([it.type_parameter.name.name.as_str()]).collect();
        walk::walk_ts_infer_type(self, it);
    }

    fn visit_ts_conditional_type(&mut self, it: &TSConditionalType<'a>) {
        self.context = Precedence::Union;
        self.visit_ts_type(&it.check_type);
        // `infer` declarations in the pattern bind only in the true branch.
        let start = self.inferred.len();
        self.visit_ts_type(&it.extends_type);
        self.context = Precedence::Loose;
        let depth = self.shadowed.len();
        self.shadowed = self.shadowed.iter().copied().chain(self.inferred.drain(start..)).collect();
        self.visit_ts_type(&it.true_type);
        self.shadowed.truncate(depth);
        self.visit_ts_type(&it.false_type);
    }
}

fn visit_mapped_body<'a>(printer: &mut TypePrinter<'_, 'a, '_>, mapped: &TSMappedType<'a>) {
    for ty in mapped.name_type.iter().chain(&mapped.type_annotation) {
        printer.visit_ts_type(ty);
    }
}

fn substitute_reference<'a>(
    printer: &mut TypePrinter<'_, 'a, '_>,
    reference: &TSTypeReference<'a>,
) {
    if reference.type_arguments.is_some() {
        walk::walk_ts_type_reference(printer, reference);
        return;
    }
    let TSTypeName::IdentifierReference(id) = &reference.type_name else { return };
    let name = id.name.as_str();
    let Some(bound) = env_lookup(Some(printer.env), name) else { return };
    if printer.shadowed.contains(&name) || bound.text.is_empty() {
        return;
    }
    let before = Span::new(printer.cursor, id.span.start).source_text(printer.source);
    // The environment is fixed for this visit; only the use-site context varies.
    let group = printer.context != Precedence::Loose
        && *printer.arguments.entry(name).or_insert_with(|| argument_precedence(&bound.text))
            < printer.context;
    let (open, close) = if group { ("(", ")") } else { ("", "") };
    let () = write!(printer.output, "{before}{open}{}{close}", bound.text).unwrap_or(());
    printer.cursor = id.span.end;
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Precedence {
    Loose,
    Union,
    Intersection,
    Operator,
    Postfix,
}

fn type_context(ty: &TSType<'_>, outer: Precedence) -> Precedence {
    if matches!(ty, TSType::TSTypeReference(r) if r.type_arguments.is_none()) {
        return outer;
    }
    type_precedence(ty, Precedence::Loose)
}

fn type_precedence(ty: &TSType<'_>, fallback: Precedence) -> Precedence {
    if matches!(ty, TSType::TSArrayType(_)) {
        Precedence::Postfix
    } else if matches!(ty, TSType::TSTypeOperatorType(_)) {
        Precedence::Operator
    } else if matches!(ty, TSType::TSIntersectionType(_)) {
        Precedence::Intersection
    } else if matches!(ty, TSType::TSUnionType(_)) {
        Precedence::Union
    } else if matches!(
        ty,
        TSType::TSConditionalType(_) | TSType::TSFunctionType(_) | TSType::TSConstructorType(_)
    ) {
        Precedence::Loose
    } else {
        fallback
    }
}

fn argument_precedence(text: &str) -> Precedence {
    // Leading separators are legal at the start of a type, not after another separator.
    if text.starts_with(['|', '&']) {
        return Precedence::Loose;
    }
    if oxc_syntax::identifier::is_identifier_name(text) {
        return Precedence::Postfix;
    }
    let allocator = Allocator::default();
    parse_type_in_arena(&allocator, text)
        .map(|(ty, _)| type_precedence(ty, Precedence::Postfix))
        .unwrap_or(Precedence::Loose)
}

#[cfg(test)]
mod tests {
    use crate::model::{ValueKind, typescript::parse_type};

    #[rstest::rstest]
    #[case::negative("-1")]
    #[case::fractional("0.5")]
    #[case::overflow("18446744073709551616")]
    fn invalid_tuple_indices_do_not_select_the_rest(#[case] index: &str) {
        let ty = parse_type(&format!("[string, ...number[]][{index}]"));
        assert!(matches!(ty.kind, ValueKind::Unknown(_)));
    }

    #[cfg(target_pointer_width = "64")]
    #[test]
    fn wide_tuple_index_does_not_wrap_to_zero() {
        assert_eq!(parse_type("[string, ...number[]][4294967296]").kind, ValueKind::Number);
    }

    #[rstest::rstest]
    #[case::template_backtracking(
        "'a-b-2' extends `${infer S}-${infer N extends number}` ? S | N : never",
        "'a-b' | 2"
    )]
    #[case::key_order("keyof { [K in 'z' | 'a' | 'Z' as Lowercase<K>]: K }", "'z' | 'a'")]
    #[case::merged_inputs("{ [K in 'z' | 'a' | 'Z' as Lowercase<K>]: K }['z']", "'z' | 'Z'")]
    #[case::definite_failure_after_unknown(
        "[any, number] extends [string, string] ? boolean : string",
        "string"
    )]
    fn evaluated_types_preserve_order_and_verdicts(#[case] expr: &str, #[case] expected: &str) {
        assert_eq!(parse_type(expr), parse_type(expected));
    }
}

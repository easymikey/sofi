//! TypeScript type-level evaluator for `typeof`, indexed access, `keyof`,
//! template literals, conditional `infer`, mapped types, and utility aliases.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::Arc,
};

use swc_common::Spanned as _;
use swc_ecma_ast::{
    Expr, Lit, TruePlusMinus, TsArrayType, TsConditionalType, TsEntityName, TsImportType,
    TsIndexedAccessType, TsInferType, TsKeywordTypeKind, TsLit, TsMappedType, TsOptionalType,
    TsPropertySignature, TsTplLitType, TsTupleType, TsType, TsTypeElement, TsTypeLit,
    TsTypeOperator, TsTypeOperatorOp, TsTypeQuery, TsTypeQueryExpr, TsTypeRef,
    TsUnionOrIntersectionType,
};

use super::{
    Field, HostKind, HostValue, JsonShape, Nullish, Presence, TypeAnalysis, TypeCertainty,
    UnionMember, ValueKind, ValueType,
    typescript::{TypeLookup, render_type, text_of, unparen},
};
use crate::manifest::declarations::{Argument, Declarations, Param, ResolvedAstTarget};

const MAX_EVAL_STEPS: usize = 32_768;
const MAX_EVAL_DEPTH: usize = 48;
const MAX_KEY_DEPTH: usize = 24;
const MAX_SELF_RECURSION: usize = 16;
const MAX_UNION_VARIANTS: usize = 4096;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
struct NumKey(u64);

fn format_js_lit_num(value: f64) -> String {
    if value == 0.0 { "0".to_owned() } else { format!("{value}") }
}

fn num_key_from_f64(value: f64) -> NumKey {
    let normalized = if value == 0.0 { 0.0 } else { value };
    NumKey(normalized.to_bits())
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

fn prop_key_from_eval(ty: &EvalType<'_>) -> Option<PropKey> {
    match ty {
        EvalType::StringLit(name) => Some(prop_key_string(name.clone())),
        EvalType::NumberLit(text, _) => Some(prop_key_numeric(text.clone())),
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
        | EvalType::BooleanLit(_)
        | EvalType::TemplatePattern(_)
        | EvalType::Union(_)
        | EvalType::Tuple(_)
        | EvalType::Array(_)
        | EvalType::Map { .. }
        | EvalType::Object(_) => None,
    }
}

fn prop_key_to_eval<'a>(key: &PropKey) -> EvalType<'a> {
    if key.is_numeric
        && let Ok(num) = key.name.parse::<f64>()
    {
        return EvalType::NumberLit(key.name.clone(), num_key_from_f64(num));
    }
    EvalType::StringLit(key.name.clone())
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug)]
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

#[derive(Clone, Debug)]
struct AstField<'a> {
    key: PropKey,
    optional: bool,
    body: &'a TsType,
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
        fields: Vec<AstField<'a>>,
        index: BTreeMap<String, usize>,
        span_id: (u32, u32),
        file: Option<&'a Path>,
        source: &'a str,
        env: Option<Arc<EnvFrame<'a>>>,
        root_bindings: bool,
        packages: Vec<&'a Path>,
    },
    Computed {
        fields: Vec<ComputedField<'a>>,
        index: BTreeMap<String, usize>,
    },
    Mapped {
        groups: Vec<MappedGroup<'a>>,
        index: BTreeMap<String, usize>,
        param: &'a str,
        body: Option<&'a TsType>,
        span_id: (u32, u32),
        file: Option<&'a Path>,
        source: &'a str,
        env: Option<Arc<EnvFrame<'a>>>,
        root_bindings: bool,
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
        body: &'a TsType,
        file: Option<&'a Path>,
        source: &'a str,
        env: Option<Arc<EnvFrame<'a>>>,
        root_bindings: bool,
        packages: Vec<&'a Path>,
    },
}

#[derive(Clone, Debug, Default)]
struct EvalObject<'a> {
    layers: Vec<ObjectLayer<'a>>,
}

fn object_is_empty(obj: &EvalObject<'_>) -> bool {
    obj.layers.iter().all(layer_is_empty)
}

fn object_from_computed(fields: Vec<ComputedField<'_>>) -> EvalObject<'_> {
    if fields.is_empty() {
        return EvalObject::default();
    }
    let index = fields.iter().enumerate().map(|(i, f)| (f.key.name.clone(), i)).collect();
    EvalObject { layers: vec![ObjectLayer::Computed { fields, index }] }
}

fn object_with_index_sig<'a>(key: EvalType<'a>, value: LazyValue<'a>) -> EvalObject<'a> {
    EvalObject { layers: vec![ObjectLayer::IndexSig { key: Box::new(key), value }] }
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
    StringLit(String),
    NumberLit(String, NumKey),
    BooleanLit(bool),
    TemplatePattern(TemplatePattern),
    Union(Vec<EvalType<'a>>),
    Tuple(Vec<EvalTupleElem<'a>>),
    Array(Box<EvalType<'a>>),
    Map { key: Box<EvalType<'a>>, value: Box<EvalType<'a>> },
    Object(EvalObject<'a>),
}

#[derive(Debug)]
struct EnvFrame<'a> {
    bindings: Vec<(String, EvalType<'a>)>,
    parent: Option<Arc<EnvFrame<'a>>>,
}

fn env_lookup<'e, 'a>(env: Option<&'e Arc<EnvFrame<'a>>>, name: &str) -> Option<&'e EvalType<'a>> {
    let frame = env?;
    if let Some((_, val)) = frame.bindings.iter().rfind(|(n, _)| n == name) {
        return Some(val);
    }
    env_lookup(frame.parent.as_ref(), name)
}

fn push_frame<'a>(
    parent: Option<&Arc<EnvFrame<'a>>>,
    bindings: Vec<(String, EvalType<'a>)>,
) -> Arc<EnvFrame<'a>> {
    Arc::new(EnvFrame { bindings, parent: parent.cloned() })
}

struct EvalCtx<'r, 'a> {
    type_scope: Option<&'r TypeLookup<'a>>,
    declarations: Option<&'a Declarations>,
    source: &'a str,
    file: Option<&'a Path>,
    use_root_bindings: bool,
    packages: Vec<&'a Path>,
}

#[derive(Clone, Copy)]
struct EvalScope<'r, 'a> {
    ctx: &'r EvalCtx<'r, 'a>,
    env: &'r Option<Arc<EnvFrame<'a>>>,
    chain: Option<&'r EvalChain<'r, 'a>>,
}

struct EvalChain<'r, 'a> {
    file: Option<&'a Path>,
    name: &'a str,
    arg_keys: Vec<String>,
    parent: Option<&'r EvalChain<'r, 'a>>,
}

type AliasCacheKey<'a> = (&'a Path, &'a str, Vec<String>, Vec<&'a Path>);

struct EvalState<'a> {
    steps: usize,
    cutoff_hits: usize,
    root_scope: Option<&'a TypeLookup<'a>>,
    declarations: Option<&'a Declarations>,
    alias_cache: BTreeMap<AliasCacheKey<'a>, EvalType<'a>>,
}

fn tick_state(state: &mut EvalState<'_>) -> bool {
    state.steps += 1;
    state.steps <= MAX_EVAL_STEPS
}

const fn record_cutoff<'a>(state: &mut EvalState<'_>) -> EvalType<'a> {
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

/// Evaluates an arbitrary TypeScript type AST node to a [`TypeAnalysis`] when
/// evaluation yields a representation.
pub(super) fn evaluate_to_analysis(
    ty: &TsType,
    source: &str,
    scope: Option<&TypeLookup<'_>>,
) -> Option<TypeAnalysis> {
    run_eval(ty, source, scope)
}

fn run_eval<'a>(
    ty: &'a TsType,
    source: &'a str,
    scope: Option<&'a TypeLookup<'a>>,
) -> Option<TypeAnalysis> {
    let declarations = scope.map(TypeLookup::declarations);
    let file = scope.map(TypeLookup::file);
    let packages = scope.map(TypeLookup::chain_packages).unwrap_or_default();
    let ctx = EvalCtx {
        type_scope: scope,
        declarations,
        source,
        file,
        use_root_bindings: scope.is_some(),
        packages,
    };
    let env = None;
    let mut state = EvalState {
        steps: 0,
        cutoff_hits: 0,
        root_scope: scope,
        declarations,
        alias_cache: BTreeMap::new(),
    };
    let eval_scope = EvalScope { ctx: &ctx, env: &env, chain: None };
    let value = eval_ts_type(eval_scope, ty, &mut state);
    let fallback = render_type(ty, source, scope);
    to_type_analysis(&value, &fallback, &mut state)
}

/// Evaluates an AST node into a [`JsonShape`] when structured serialization applies.
pub(super) fn evaluate_to_shape(
    ty: &TsType,
    source: &str,
    scope: Option<&TypeLookup<'_>>,
) -> Option<JsonShape> {
    let analysis = evaluate_to_analysis(ty, source, scope)?;
    (analysis.ty.nullish == Nullish::Neither).then(|| analysis.ty.kind.into_shape(None)).flatten()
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

fn chain_depth(chain: Option<&EvalChain<'_, '_>>) -> usize {
    core::iter::successors(chain, |node| node.parent).take(MAX_EVAL_DEPTH).count()
}

fn chain_hits_cycle(
    chain: Option<&EvalChain<'_, '_>>,
    file: Option<&Path>,
    name: &str,
    arg_keys: &[String],
) -> bool {
    let same = |node: &&EvalChain<'_, '_>| node.file == file && node.name == name;
    let exact = core::iter::successors(chain, |node| node.parent)
        .filter(same)
        .any(|node| node.arg_keys == arg_keys);
    let capped = core::iter::successors(chain, |node| node.parent)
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
        EvalType::StringLit(s) => format!("s:{s}"),
        EvalType::NumberLit(_, NumKey(bits)) => format!("d:{bits}"),
        EvalType::BooleanLit(b) => format!("b:{b}"),
        EvalType::TemplatePattern(p) => format!("T:{p:?}"),
        EvalType::Union(items) => join_keys("U", items, depth),
        EvalType::Tuple(elems) => tuple_key(elems, depth),
        EvalType::Array(inner) => format!("A({})", eval_key(inner, depth + 1)),
        EvalType::Map { key, value } => {
            format!("M({},{})", eval_key(key, depth + 1), eval_key(value, depth + 1))
        }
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

fn env_key(env: Option<&Arc<EnvFrame<'_>>>, depth: usize) -> String {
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
        .map(|(n, v)| format!("{n}={}", eval_key(v, depth + 1)))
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
    env: Option<&'l Arc<EnvFrame<'a>>>,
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
        span.lo.0,
        span.hi.0,
        env_key(env.as_ref(), depth),
    )
}

fn eval_ts_type<'a>(
    scope: EvalScope<'_, 'a>,
    ty: &'a TsType,
    state: &mut EvalState<'a>,
) -> EvalType<'a> {
    if !tick_state(state) {
        return record_cutoff(state);
    }
    match unparen(ty) {
        TsType::TsKeywordType(k) => eval_keyword(k.kind),
        TsType::TsLitType(lit) => eval_lit(scope, &lit.lit, state),
        TsType::TsArrayType(arr) => eval_array(scope, arr, state),
        TsType::TsTupleType(tuple) => eval_tuple(scope, tuple, state),
        TsType::TsTypeLit(lit) => EvalType::Object(eval_type_lit(scope, lit, state)),
        TsType::TsFnOrConstructorType(_) => {
            EvalType::Function(text_of(ty, scope.ctx.source).to_owned())
        }
        TsType::TsUnionOrIntersectionType(ui) => eval_union_or_intersection(scope, ui, state),
        TsType::TsTypeRef(reference) => eval_type_ref(scope, reference, state),
        TsType::TsTypeQuery(query) => eval_type_query(scope, query, state),
        TsType::TsIndexedAccessType(access) => eval_indexed_access(scope, access, state),
        TsType::TsTypeOperator(op) => eval_operator(scope, op, state),
        TsType::TsMappedType(mapped) => eval_mapped(scope, mapped, state),
        TsType::TsConditionalType(cond) => eval_conditional(scope, cond, state),
        TsType::TsImportType(imp) => eval_import_type(scope, imp, state),
        TsType::TsOptionalType(opt) => eval_optional(scope, opt, state),
        TsType::TsRestType(rest) => eval_ts_type(scope, &rest.type_ann, state),
        TsType::TsParenthesizedType(p) => eval_ts_type(scope, &p.type_ann, state),
        TsType::TsThisType(_) | TsType::TsInferType(_) | TsType::TsTypePredicate(_) => {
            EvalType::Opaque
        }
    }
}

const fn eval_keyword<'a>(kind: TsKeywordTypeKind) -> EvalType<'a> {
    match kind {
        TsKeywordTypeKind::TsStringKeyword => EvalType::String,
        TsKeywordTypeKind::TsNumberKeyword | TsKeywordTypeKind::TsBigIntKeyword => EvalType::Number,
        TsKeywordTypeKind::TsBooleanKeyword => EvalType::Boolean,
        TsKeywordTypeKind::TsNullKeyword => EvalType::Null,
        TsKeywordTypeKind::TsUndefinedKeyword | TsKeywordTypeKind::TsVoidKeyword => {
            EvalType::Undefined
        }
        TsKeywordTypeKind::TsNeverKeyword => EvalType::Never,
        TsKeywordTypeKind::TsAnyKeyword => EvalType::Any,
        TsKeywordTypeKind::TsUnknownKeyword | TsKeywordTypeKind::TsIntrinsicKeyword => {
            EvalType::Unknown
        }
        TsKeywordTypeKind::TsSymbolKeyword => EvalType::Symbol,
        TsKeywordTypeKind::TsObjectKeyword => EvalType::ObjectKeyword,
    }
}

fn eval_lit<'a>(
    scope: EvalScope<'_, 'a>,
    lit: &'a TsLit,
    state: &mut EvalState<'a>,
) -> EvalType<'a> {
    match lit {
        TsLit::Str(s) => EvalType::StringLit(s.value.to_string_lossy().into_owned()),
        TsLit::Number(n) => {
            EvalType::NumberLit(format_js_lit_num(n.value), num_key_from_f64(n.value))
        }
        TsLit::Bool(b) => EvalType::BooleanLit(b.value),
        TsLit::BigInt(bi) => EvalType::StringLit(bi.value.to_string()),
        TsLit::Tpl(tpl) => eval_tpl_lit(scope, tpl, state),
    }
}

fn eval_array<'a>(
    scope: EvalScope<'_, 'a>,
    arr: &'a TsArrayType,
    state: &mut EvalState<'a>,
) -> EvalType<'a> {
    EvalType::Array(Box::new(eval_ts_type(scope, &arr.elem_type, state)))
}

fn eval_optional<'a>(
    scope: EvalScope<'_, 'a>,
    opt: &'a TsOptionalType,
    state: &mut EvalState<'a>,
) -> EvalType<'a> {
    make_union(vec![eval_ts_type(scope, &opt.type_ann, state), EvalType::Undefined])
}

fn eval_tuple<'a>(
    scope: EvalScope<'_, 'a>,
    tuple: &'a TsTupleType,
    state: &mut EvalState<'a>,
) -> EvalType<'a> {
    let mut elems = Vec::new();
    for item in &tuple.elem_types {
        append_tuple_elem(scope, &item.ty, &mut elems, state);
    }
    EvalType::Tuple(elems)
}

#[expect(
    clippy::disallowed_methods,
    reason = "build tuple elements while expanding nested tuple rest spreads"
)]
fn append_tuple_elem<'a>(
    scope: EvalScope<'_, 'a>,
    ty: &'a TsType,
    out: &mut Vec<EvalTupleElem<'a>>,
    state: &mut EvalState<'a>,
) {
    let inner = unparen(ty);
    if let TsType::TsOptionalType(opt) = inner {
        out.push(EvalTupleElem {
            ty: eval_ts_type(scope, &opt.type_ann, state),
            optional: true,
            rest: false,
        });
        return;
    }
    if let TsType::TsRestType(rest) = inner {
        append_tuple_rest(scope, &rest.type_ann, out, state);
        return;
    }
    out.push(EvalTupleElem { ty: eval_ts_type(scope, inner, state), optional: false, rest: false });
}

#[expect(clippy::disallowed_methods, reason = "expand tuple rest element cleanly into tuple list")]
fn append_tuple_rest<'a>(
    scope: EvalScope<'_, 'a>,
    rest_ty: &'a TsType,
    out: &mut Vec<EvalTupleElem<'a>>,
    state: &mut EvalState<'a>,
) {
    match eval_ts_type(scope, rest_ty, state) {
        EvalType::Tuple(items) => out.extend(items),
        EvalType::Array(elem) => {
            out.push(EvalTupleElem { ty: *elem, optional: false, rest: true });
        }
        other @ (EvalType::Never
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
        | EvalType::StringLit(_)
        | EvalType::NumberLit(..)
        | EvalType::BooleanLit(_)
        | EvalType::TemplatePattern(_)
        | EvalType::Union(_)
        | EvalType::Map { .. }
        | EvalType::Object(_)) => {
            out.push(EvalTupleElem { ty: other, optional: false, rest: true });
        }
    }
}

fn eval_type_lit<'a>(
    scope: EvalScope<'_, 'a>,
    lit: &'a TsTypeLit,
    state: &mut EvalState<'a>,
) -> EvalObject<'a> {
    if let [TsTypeElement::TsIndexSignature(index)] = lit.members.as_slice() {
        return eval_index_sig_object(scope, index, state);
    }
    let has_index = lit.members.iter().any(|m| matches!(m, TsTypeElement::TsIndexSignature(_)));
    if has_index {
        return eval_mixed_lit_members(
            scope,
            (&lit.members, (lit.span.lo.0, lit.span.hi.0)),
            state,
        );
    }
    let fields: Vec<AstField<'a>> = lit.members.iter().filter_map(ast_field_from_member).collect();
    let index = fields.iter().enumerate().map(|(i, f)| (f.key.name.clone(), i)).collect();
    let layer = ObjectLayer::Literal {
        fields,
        index,
        span_id: (lit.span.lo.0, lit.span.hi.0),
        file: scope.ctx.file,
        source: scope.ctx.source,
        env: scope.env.clone(),
        root_bindings: scope.ctx.use_root_bindings,
        packages: scope.ctx.packages.clone(),
    };
    EvalObject { layers: vec![layer] }
}

fn eval_index_sig_object<'a>(
    scope: EvalScope<'_, 'a>,
    index: &'a swc_ecma_ast::TsIndexSignature,
    state: &mut EvalState<'a>,
) -> EvalObject<'a> {
    let Some(swc_ecma_ast::TsFnParam::Ident(param)) = index.params.first() else {
        return EvalObject::default();
    };
    let Some(key_ann) = param.type_ann.as_deref() else {
        return EvalObject::default();
    };
    let Some(val_ann) = index.type_ann.as_deref() else {
        return EvalObject::default();
    };
    let key = eval_ts_type(scope, &key_ann.type_ann, state);
    let value = LazyValue::Ast {
        body: &val_ann.type_ann,
        file: scope.ctx.file,
        source: scope.ctx.source,
        env: scope.env.clone(),
        root_bindings: scope.ctx.use_root_bindings,
        packages: scope.ctx.packages.clone(),
    };
    object_with_index_sig(key, value)
}

fn eval_mixed_lit_members<'a>(
    scope: EvalScope<'_, 'a>,
    (members, span_id): (&'a [TsTypeElement], (u32, u32)),
    state: &mut EvalState<'a>,
) -> EvalObject<'a> {
    let lit_layer = literal_layer(scope, members, span_id);
    let sig_layers =
        members.iter().filter_map(|member| index_sig_layers(scope, member, state)).flatten();
    EvalObject { layers: lit_layer.into_iter().chain(sig_layers).collect() }
}

fn literal_layer<'a>(
    scope: EvalScope<'_, 'a>,
    members: &'a [TsTypeElement],
    span_id: (u32, u32),
) -> Option<ObjectLayer<'a>> {
    let fields: Vec<AstField<'a>> = members.iter().filter_map(ast_field_from_member).collect();
    if fields.is_empty() {
        return None;
    }
    let index = fields.iter().enumerate().map(|(i, f)| (f.key.name.clone(), i)).collect();
    Some(ObjectLayer::Literal {
        fields,
        index,
        span_id,
        file: scope.ctx.file,
        source: scope.ctx.source,
        env: scope.env.clone(),
        root_bindings: scope.ctx.use_root_bindings,
        packages: scope.ctx.packages.clone(),
    })
}

fn index_sig_layers<'a>(
    scope: EvalScope<'_, 'a>,
    member: &'a TsTypeElement,
    state: &mut EvalState<'a>,
) -> Option<Vec<ObjectLayer<'a>>> {
    match member {
        TsTypeElement::TsIndexSignature(ix) => Some(eval_index_sig_object(scope, ix, state).layers),
        TsTypeElement::TsCallSignatureDecl(_)
        | TsTypeElement::TsConstructSignatureDecl(_)
        | TsTypeElement::TsPropertySignature(_)
        | TsTypeElement::TsGetterSignature(_)
        | TsTypeElement::TsSetterSignature(_)
        | TsTypeElement::TsMethodSignature(_) => None,
    }
}

fn ast_field_from_member(member: &TsTypeElement) -> Option<AstField<'_>> {
    match member {
        TsTypeElement::TsPropertySignature(prop) => ast_prop_sig(prop),
        TsTypeElement::TsMethodSignature(_)
        | TsTypeElement::TsGetterSignature(_)
        | TsTypeElement::TsSetterSignature(_)
        | TsTypeElement::TsIndexSignature(_)
        | TsTypeElement::TsCallSignatureDecl(_)
        | TsTypeElement::TsConstructSignatureDecl(_) => None,
    }
}

fn ast_prop_sig(prop: &TsPropertySignature) -> Option<AstField<'_>> {
    let key = prop_key(&prop.key, prop.computed)?;
    let body = &prop.type_ann.as_ref()?.type_ann;
    Some(AstField { key, optional: prop.optional, body })
}

fn prop_key(expr: &Expr, computed: bool) -> Option<PropKey> {
    if let Expr::Ident(id) = expr
        && !computed
    {
        return Some(prop_key_string(id.sym.to_string()));
    }
    if let Expr::Lit(Lit::Str(s)) = expr {
        return Some(prop_key_string(s.value.to_string_lossy().into_owned()));
    }
    if let Expr::Lit(Lit::Num(n)) = expr {
        return Some(prop_key_numeric(format_js_lit_num(n.value)));
    }
    None
}

fn eval_union_or_intersection<'a>(
    scope: EvalScope<'_, 'a>,
    ui: &'a TsUnionOrIntersectionType,
    state: &mut EvalState<'a>,
) -> EvalType<'a> {
    match ui {
        TsUnionOrIntersectionType::TsUnionType(u) => {
            let items = u.types.iter().map(|t| eval_ts_type(scope, t, state)).collect();
            make_union(items)
        }
        TsUnionOrIntersectionType::TsIntersectionType(i) => {
            let items: Vec<_> = i.types.iter().map(|t| eval_ts_type(scope, t, state)).collect();
            make_intersection(items)
        }
    }
}

fn eval_type_ref<'a>(
    scope: EvalScope<'_, 'a>,
    reference: &'a TsTypeRef,
    state: &mut EvalState<'a>,
) -> EvalType<'a> {
    let args = reference.type_params.as_ref().map(|tp| tp.params.as_slice()).unwrap_or_default();
    let TsEntityName::Ident(id) = &reference.type_name else {
        return EvalType::Unresolved;
    };
    let name = &*id.sym;
    if args.is_empty()
        && let Some(bound) = lookup_lexical(scope, name)
    {
        return bound;
    }
    eval_named_type(scope, name, args, state)
}

fn lookup_lexical<'a>(scope: EvalScope<'_, 'a>, name: &str) -> Option<EvalType<'a>> {
    if let Some(bound) = env_lookup(scope.env.as_ref(), name) {
        return Some(bound.clone());
    }
    if scope.ctx.use_root_bindings
        && let Some(ts) = scope.ctx.type_scope
        && let Some(arg) = ts.bound_name(name)
    {
        return Some(from_argument(arg));
    }
    None
}

fn eval_named_type<'a>(
    scope: EvalScope<'_, 'a>,
    name: &'a str,
    raw_args: &'a [Box<TsType>],
    state: &mut EvalState<'a>,
) -> EvalType<'a> {
    let declared = scope.ctx.type_scope.is_some_and(|s| s.declares(name));
    match (name, raw_args) {
        ("String", []) => return EvalType::String,
        ("Number", []) => return EvalType::Number,
        ("Boolean", []) => return EvalType::Boolean,
        ("Array" | "ReadonlyArray", [elem]) if !declared => {
            return EvalType::Array(Box::new(eval_ts_type(scope, elem, state)));
        }
        _ => {}
    }
    if let Some(ts) = scope.ctx.type_scope
        && let Some(target) = ts.resolve_type_ast_with_packages(name, &scope.ctx.packages)
    {
        return eval_resolved_target(scope, (name, target), raw_args, state);
    }
    eval_builtin_type(scope, name, raw_args, state)
}

fn eval_resolved_target<'a>(
    scope: EvalScope<'_, 'a>,
    (name, target): (&'a str, ResolvedAstTarget<'a>),
    raw_args: &'a [Box<TsType>],
    state: &mut EvalState<'a>,
) -> EvalType<'a> {
    match target {
        ResolvedAstTarget::Enum(members) => from_union_members(members),
        ResolvedAstTarget::Opaque => EvalType::Opaque,
        ResolvedAstTarget::Cutoff => record_cutoff(state),
        ResolvedAstTarget::Alias { file, params, body, source, packages } => {
            let evaluated_args: Vec<_> =
                raw_args.iter().map(|arg| eval_ts_type(scope, arg, state)).collect();
            eval_alias_call(
                scope,
                ((file, packages), name, params, body, source),
                evaluated_args,
                state,
            )
        }
    }
}

type AliasTarget<'a> = ((&'a Path, Vec<&'a Path>), &'a str, &'a [Param], &'a TsType, &'a str);

fn eval_alias_call<'a>(
    scope: EvalScope<'_, 'a>,
    ((file, packages), name, params, body, source): AliasTarget<'a>,
    args: Vec<EvalType<'a>>,
    state: &mut EvalState<'a>,
) -> EvalType<'a> {
    let Some(declarations) = scope.ctx.declarations else {
        return EvalType::Unresolved;
    };
    if args.len() > params.len() || declarations.exceeds_package_depth(file, &scope.ctx.packages) {
        return record_cutoff(state);
    }
    let arg_keys: Vec<String> = args.iter().map(|a| eval_key(a, 0)).collect();
    if chain_depth(scope.chain) >= MAX_EVAL_DEPTH
        || chain_hits_cycle(scope.chain, Some(file), name, &arg_keys)
    {
        return record_cutoff(state);
    }
    let next_packages = merge_packages(&scope.ctx.packages, &packages, declarations, Some(file));
    let cache_key = (file, name, arg_keys.clone(), next_packages.clone());
    if let Some(cached) = state.alias_cache.get(&cache_key) {
        return cached.clone();
    }
    eval_uncached_alias(
        (scope, declarations),
        ((file, next_packages), name, params, body, source),
        (args, arg_keys, cache_key),
        state,
    )
}

#[expect(clippy::disallowed_methods, reason = "memoize pure evaluated type alias instantiations")]
fn eval_uncached_alias<'a>(
    (scope, declarations): (EvalScope<'_, 'a>, &'a Declarations),
    ((file, next_packages), name, params, body, source): AliasTarget<'a>,
    (args, arg_keys, cache_key): (Vec<EvalType<'a>>, Vec<String>, AliasCacheKey<'a>),
    state: &mut EvalState<'a>,
) -> EvalType<'a> {
    let next_lookup = TypeLookup::at_file(declarations, file);
    let next_ctx = EvalCtx {
        type_scope: Some(&next_lookup),
        declarations: Some(declarations),
        source,
        file: Some(file),
        use_root_bindings: false,
        packages: next_packages,
    };
    let next_chain = EvalChain { file: Some(file), name, arg_keys, parent: scope.chain };
    let BoundEnv::Ok(bound_env) =
        bind_alias_params((&next_ctx, Some(&next_chain)), params, args, state)
    else {
        return record_cutoff(state);
    };
    let before_cutoffs = state.cutoff_hits;
    let body_scope = EvalScope { ctx: &next_ctx, env: &bound_env, chain: Some(&next_chain) };
    let result = eval_ts_type(body_scope, body, state);
    if state.cutoff_hits == before_cutoffs {
        let _: Option<EvalType<'_>> = state.alias_cache.insert(cache_key, result.clone());
    }
    result
}

enum BoundEnv<'a> {
    Ok(Option<Arc<EnvFrame<'a>>>),
    Missing,
}

fn bind_alias_params<'a>(
    (ctx, chain): (&EvalCtx<'_, 'a>, Option<&EvalChain<'_, 'a>>),
    params: &'a [Param],
    args: Vec<EvalType<'a>>,
    state: &mut EvalState<'a>,
) -> BoundEnv<'a> {
    let mut iter = args.into_iter();
    params
        .iter()
        .try_fold(None, |env: Option<Arc<EnvFrame<'a>>>, param| {
            let value = next_param_value((ctx, chain, env.as_ref()), (&mut iter, param), state)?;
            Some(Some(push_frame(env.as_ref(), vec![(param.name.clone(), value)])))
        })
        .map(BoundEnv::Ok)
        .unwrap_or(BoundEnv::Missing)
}

fn next_param_value<'a>(
    (ctx, chain, env): (&EvalCtx<'_, 'a>, Option<&EvalChain<'_, 'a>>, Option<&Arc<EnvFrame<'a>>>),
    (iter, param): (&mut std::vec::IntoIter<EvalType<'a>>, &'a Param),
    state: &mut EvalState<'a>,
) -> Option<EvalType<'a>> {
    if let Some(arg) = iter.next() {
        return Some(arg);
    }
    let default = param.default.as_deref()?;
    let env_opt = env.cloned();
    let scope = EvalScope { ctx, env: &env_opt, chain };
    Some(eval_ts_type(scope, default, state))
}

fn eval_builtin_type<'a>(
    scope: EvalScope<'_, 'a>,
    name: &str,
    raw_args: &'a [Box<TsType>],
    state: &mut EvalState<'a>,
) -> EvalType<'a> {
    match (name, raw_args.len()) {
        ("ReferrerPolicy", 0) => from_type_analysis(&referrer_policy_analysis()),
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

fn eval_unary_arg<'a>(
    scope: EvalScope<'_, 'a>,
    raw_args: &'a [Box<TsType>],
    state: &mut EvalState<'a>,
) -> Option<EvalType<'a>> {
    raw_args.first().map(|ty| eval_ts_type(scope, ty, state))
}

fn eval_partial_or_required<'a>(
    arg: Option<EvalType<'a>>,
    make_optional: bool,
    state: &mut EvalState<'a>,
) -> EvalType<'a> {
    let Some(target) = arg else { return EvalType::Unresolved };
    match target {
        EvalType::Union(items) => make_union(
            items
                .into_iter()
                .map(|i| eval_partial_or_required(Some(i), make_optional, state))
                .collect(),
        ),
        EvalType::Object(obj) => partial_or_required_object(&obj, make_optional, state),
        other @ (EvalType::Never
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
        | EvalType::StringLit(_)
        | EvalType::NumberLit(..)
        | EvalType::BooleanLit(_)
        | EvalType::TemplatePattern(_)
        | EvalType::Tuple(_)
        | EvalType::Array(_)
        | EvalType::Map { .. }) => other,
    }
}

fn partial_or_required_object<'a>(
    obj: &EvalObject<'a>,
    make_optional: bool,
    state: &mut EvalState<'a>,
) -> EvalType<'a> {
    if contains_index_sig(obj) {
        return EvalType::Unresolved;
    }
    let fields = obj_props(obj, state)
        .into_iter()
        .map(|(k, _, value)| ComputedField { key: k, optional: make_optional, value })
        .collect();
    EvalType::Object(object_from_computed(fields))
}

fn eval_non_nullable(arg: Option<EvalType<'_>>) -> EvalType<'_> {
    let Some(target) = arg else { return EvalType::Unresolved };
    let arms = flatten_eval_union(target)
        .into_iter()
        .filter(|arm| !matches!(arm, EvalType::Null | EvalType::Undefined))
        .collect();
    make_union(arms)
}

fn eval_exclude<'a>(
    scope: EvalScope<'_, 'a>,
    raw_args: &'a [Box<TsType>],
    state: &mut EvalState<'a>,
) -> EvalType<'a> {
    let (Some(a), Some(b)) = (raw_args.first(), raw_args.get(1)) else {
        return EvalType::Unresolved;
    };
    let lhs = eval_ts_type(scope, a, state);
    let rhs = eval_ts_type(scope, b, state);
    let kept = flatten_eval_union(lhs)
        .into_iter()
        .filter_map(|arm| exclude_arm(arm, &rhs, state))
        .collect();
    make_union(kept)
}

fn exclude_arm<'a>(
    arm: EvalType<'a>,
    rhs: &EvalType<'a>,
    state: &mut EvalState<'a>,
) -> Option<EvalType<'a>> {
    match eval_assignable(&arm, rhs, state) {
        Extends::Always => None,
        Extends::Never => Some(arm),
        Extends::Unknown => Some(EvalType::Unresolved),
    }
}

fn eval_extract<'a>(
    scope: EvalScope<'_, 'a>,
    raw_args: &'a [Box<TsType>],
    state: &mut EvalState<'a>,
) -> EvalType<'a> {
    let (Some(a), Some(b)) = (raw_args.first(), raw_args.get(1)) else {
        return EvalType::Unresolved;
    };
    let lhs = eval_ts_type(scope, a, state);
    let rhs = eval_ts_type(scope, b, state);
    let kept = flatten_eval_union(lhs)
        .into_iter()
        .filter_map(|arm| extract_arm(arm, &rhs, state))
        .collect();
    make_union(kept)
}

fn extract_arm<'a>(
    arm: EvalType<'a>,
    rhs: &EvalType<'a>,
    state: &mut EvalState<'a>,
) -> Option<EvalType<'a>> {
    match eval_assignable(&arm, rhs, state) {
        Extends::Always => Some(arm),
        Extends::Never => None,
        Extends::Unknown => Some(EvalType::Unresolved),
    }
}

fn eval_pick<'a>(
    scope: EvalScope<'_, 'a>,
    raw_args: &'a [Box<TsType>],
    state: &mut EvalState<'a>,
) -> EvalType<'a> {
    let (Some(a), Some(b)) = (raw_args.first(), raw_args.get(1)) else {
        return EvalType::Unresolved;
    };
    let target = eval_ts_type(scope, a, state);
    let key_val = eval_ts_type(scope, b, state);
    let Some(wanted) =
        flatten_eval_union(key_val).iter().map(prop_key_from_eval).collect::<Option<Vec<_>>>()
    else {
        return EvalType::Unresolved;
    };
    let arms =
        flatten_eval_union(target).into_iter().map(|arm| pick_arm(arm, &wanted, state)).collect();
    make_union(arms)
}

fn pick_arm<'a>(
    target: EvalType<'a>,
    wanted: &[PropKey],
    state: &mut EvalState<'a>,
) -> EvalType<'a> {
    let EvalType::Object(obj) = target else {
        return EvalType::Unresolved;
    };
    let fields: Option<Vec<ComputedField<'a>>> =
        wanted.iter().map(|k| pick_one_field(&obj, k.clone(), state)).collect();
    fields.map(|f| EvalType::Object(object_from_computed(f))).unwrap_or(EvalType::Unresolved)
}

fn pick_one_field<'a>(
    obj: &EvalObject<'a>,
    key: PropKey,
    state: &mut EvalState<'a>,
) -> Option<ComputedField<'a>> {
    let (found, optional) = lookup_object_prop(obj, &key, state)?;
    Some(ComputedField { key, optional, value: found })
}

fn eval_omit<'a>(
    scope: EvalScope<'_, 'a>,
    raw_args: &'a [Box<TsType>],
    state: &mut EvalState<'a>,
) -> EvalType<'a> {
    let (Some(a), Some(b)) = (raw_args.first(), raw_args.get(1)) else {
        return EvalType::Unresolved;
    };
    let target = eval_ts_type(scope, a, state);
    let key_val = eval_ts_type(scope, b, state);
    let omitted: BTreeSet<String> =
        flatten_eval_union(key_val).iter().filter_map(prop_key_from_eval).map(|k| k.name).collect();
    let arms =
        flatten_eval_union(target).into_iter().map(|arm| omit_arm(arm, &omitted, state)).collect();
    make_union(arms)
}

fn omit_arm<'a>(
    target: EvalType<'a>,
    omitted: &BTreeSet<String>,
    state: &mut EvalState<'a>,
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
    EvalType::Object(object_from_computed(fields))
}

fn eval_record<'a>(
    scope: EvalScope<'_, 'a>,
    raw_args: &'a [Box<TsType>],
    state: &mut EvalState<'a>,
) -> EvalType<'a> {
    let (Some(a), Some(b)) = (raw_args.first(), raw_args.get(1)) else {
        return EvalType::Unresolved;
    };
    let key_ty = eval_ts_type(scope, a, state);
    let key_arms = flatten_eval_union(key_ty.clone());
    let literal_keys: Option<Vec<PropKey>> = key_arms.iter().map(prop_key_from_eval).collect();
    if let Some(keys) = literal_keys
        && !keys.is_empty()
        && keys.len() <= MAX_UNION_VARIANTS
    {
        return record_literal_keys(scope, keys, b, state);
    }
    let val = LazyValue::Ast {
        body: b,
        file: scope.ctx.file,
        source: scope.ctx.source,
        env: scope.env.clone(),
        root_bindings: scope.ctx.use_root_bindings,
        packages: scope.ctx.packages.clone(),
    };
    EvalType::Object(object_with_index_sig(key_ty, val))
}

fn record_literal_keys<'a>(
    scope: EvalScope<'_, 'a>,
    keys: Vec<PropKey>,
    val_ast: &'a TsType,
    state: &mut EvalState<'a>,
) -> EvalType<'a> {
    let val_ty = eval_ts_type(scope, val_ast, state);
    let fields = keys
        .into_iter()
        .map(|key| ComputedField { key, optional: false, value: val_ty.clone() })
        .collect();
    EvalType::Object(object_from_computed(fields))
}

fn eval_intrinsic_str<'a>(op: &str, arg: Option<EvalType<'a>>) -> EvalType<'a> {
    let Some(target) = arg else { return EvalType::Unresolved };
    let arms =
        flatten_eval_union(target).into_iter().map(|arm| transform_str_arm(op, arm)).collect();
    make_union(arms)
}

fn transform_str_arm<'a>(op: &str, arm: EvalType<'a>) -> EvalType<'a> {
    match arm {
        EvalType::StringLit(s) => EvalType::StringLit(apply_str_op(op, &s)),
        EvalType::Never => EvalType::Never,
        EvalType::Any => EvalType::Any,
        EvalType::Unresolved => EvalType::Unresolved,
        EvalType::Cutoff => EvalType::Cutoff,
        EvalType::Null
        | EvalType::Undefined
        | EvalType::Unknown
        | EvalType::Opaque
        | EvalType::String
        | EvalType::Number
        | EvalType::Boolean
        | EvalType::Symbol
        | EvalType::ObjectKeyword
        | EvalType::Function(_)
        | EvalType::NumberLit(_, _)
        | EvalType::BooleanLit(_)
        | EvalType::TemplatePattern(_)
        | EvalType::Union(_)
        | EvalType::Tuple(_)
        | EvalType::Array(_)
        | EvalType::Map { .. }
        | EvalType::Object(_) => EvalType::String,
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

fn eval_type_query<'a>(
    scope: EvalScope<'_, 'a>,
    query: &'a TsTypeQuery,
    state: &mut EvalState<'a>,
) -> EvalType<'a> {
    match &query.expr_name {
        TsTypeQueryExpr::TsEntityName(entity) => eval_value_entity(scope, entity, state),
        TsTypeQueryExpr::Import(imp) => eval_import_common(scope, imp, true, state),
    }
}

fn eval_value_entity<'a>(
    scope: EvalScope<'_, 'a>,
    entity: &TsEntityName,
    state: &mut EvalState<'a>,
) -> EvalType<'a> {
    match entity {
        TsEntityName::Ident(id) => eval_value_ident(scope, &id.sym, state),
        TsEntityName::TsQualifiedName(qual) => {
            let base = eval_value_entity(scope, &qual.left, state);
            index_by_key(&base, &prop_key_string(qual.right.sym.to_string()), state)
        }
    }
}

fn eval_value_ident<'a>(
    scope: EvalScope<'_, 'a>,
    name: &str,
    state: &mut EvalState<'a>,
) -> EvalType<'a> {
    let (Some(ts), Some(declarations)) = (scope.ctx.type_scope, scope.ctx.declarations) else {
        return EvalType::Unresolved;
    };
    let Some(target) = ts.resolve_value_ast_with_packages(name, &scope.ctx.packages) else {
        return EvalType::Unresolved;
    };
    eval_value_target(scope, declarations, target, state)
}

fn eval_value_target<'a>(
    scope: EvalScope<'_, 'a>,
    declarations: &'a Declarations,
    target: ResolvedAstTarget<'a>,
    state: &mut EvalState<'a>,
) -> EvalType<'a> {
    match target {
        ResolvedAstTarget::Enum(members) => enum_object(members),
        ResolvedAstTarget::Opaque => EvalType::Opaque,
        ResolvedAstTarget::Cutoff => record_cutoff(state),
        ResolvedAstTarget::Alias { file, body, source, packages, .. } => {
            eval_value_alias(scope, declarations, (file, body, source, packages), state)
        }
    }
}

fn eval_value_alias<'a>(
    scope: EvalScope<'_, 'a>,
    declarations: &'a Declarations,
    (file, body, source, packages): (&'a Path, &'a TsType, &'a str, Vec<&'a Path>),
    state: &mut EvalState<'a>,
) -> EvalType<'a> {
    if declarations.exceeds_package_depth(file, &scope.ctx.packages) {
        return record_cutoff(state);
    }
    let next_lookup = TypeLookup::at_file(declarations, file);
    let next_ctx = EvalCtx {
        type_scope: Some(&next_lookup),
        declarations: Some(declarations),
        source,
        file: Some(file),
        use_root_bindings: false,
        packages: merge_packages(&scope.ctx.packages, &packages, declarations, Some(file)),
    };
    let env = None;
    let body_scope = EvalScope { ctx: &next_ctx, env: &env, chain: scope.chain };
    eval_ts_type(body_scope, body, state)
}

fn enum_object<'a>(members: &[UnionMember]) -> EvalType<'a> {
    let fields = members.iter().filter_map(enum_member_field).collect();
    EvalType::Object(object_from_computed(fields))
}

fn enum_member_field<'a>(member: &UnionMember) -> Option<ComputedField<'a>> {
    match member {
        UnionMember::StringLiteral { value, label: Some(label) } => Some(ComputedField {
            key: prop_key_string(label.clone()),
            optional: false,
            value: EvalType::StringLit(value.clone()),
        }),
        UnionMember::NumberLiteral { text, label: Some(label) } => {
            let num = text.parse::<f64>().unwrap_or(0.0);
            Some(ComputedField {
                key: prop_key_string(label.clone()),
                optional: false,
                value: EvalType::NumberLit(text.clone(), num_key_from_f64(num)),
            })
        }
        UnionMember::StringLiteral { label: None, .. }
        | UnionMember::NumberLiteral { label: None, .. }
        | UnionMember::String
        | UnionMember::Number
        | UnionMember::Boolean => None,
    }
}

fn eval_import_type<'a>(
    scope: EvalScope<'_, 'a>,
    imp: &'a TsImportType,
    state: &mut EvalState<'a>,
) -> EvalType<'a> {
    eval_import_common(scope, imp, false, state)
}

fn eval_import_common<'a>(
    scope: EvalScope<'_, 'a>,
    imp: &'a TsImportType,
    is_value: bool,
    state: &mut EvalState<'a>,
) -> EvalType<'a> {
    let (Some(file), Some(declarations)) = (scope.ctx.file, scope.ctx.declarations) else {
        return EvalType::Unresolved;
    };
    let specifier = imp.arg.value.to_string_lossy();
    let Some(target_file) = declarations.resolve_import(file, &specifier) else {
        return EvalType::Unresolved;
    };
    if declarations.exceeds_package_depth(target_file, &scope.ctx.packages) {
        return record_cutoff(state);
    }
    let Some(qualifier) = imp.qualifier.as_ref() else {
        return EvalType::Unresolved;
    };
    let args = imp.type_args.as_ref().map(|tp| tp.params.as_slice()).unwrap_or_default();
    eval_imported_qualifier(scope, (target_file, is_value), (qualifier, args), state)
}

fn eval_imported_qualifier<'a>(
    scope: EvalScope<'_, 'a>,
    (file, is_value): (&'a Path, bool),
    (qualifier, raw_args): (&'a TsEntityName, &'a [Box<TsType>]),
    state: &mut EvalState<'a>,
) -> EvalType<'a> {
    match qualifier {
        TsEntityName::Ident(id) => {
            eval_imported_ident(scope, (file, is_value), (&id.sym, raw_args), state)
        }
        TsEntityName::TsQualifiedName(qual) => {
            let base = eval_imported_qualifier(scope, (file, is_value), (&qual.left, &[]), state);
            index_by_key(&base, &prop_key_string(qual.right.sym.to_string()), state)
        }
    }
}

fn eval_imported_ident<'a>(
    scope: EvalScope<'_, 'a>,
    (file, is_value): (&'a Path, bool),
    (name, raw_args): (&'a str, &'a [Box<TsType>]),
    state: &mut EvalState<'a>,
) -> EvalType<'a> {
    let Some(declarations) = scope.ctx.declarations else {
        return EvalType::Unresolved;
    };
    let target_lookup = TypeLookup::at_file(declarations, file);
    let resolved = resolve_imported_member(&target_lookup, is_value, name, &scope.ctx.packages);
    let Some(found) = resolved else { return EvalType::Unresolved };
    eval_imported_target(scope, (file, is_value), (name, found, raw_args), state)
}

fn resolve_imported_member<'p>(
    lookup: &TypeLookup<'p>,
    is_value: bool,
    name: &str,
    packages: &[&Path],
) -> Option<ResolvedAstTarget<'p>> {
    if is_value {
        lookup.resolve_value_ast_with_packages(name, packages)
    } else {
        lookup.resolve_type_ast_with_packages(name, packages)
    }
}

fn eval_imported_target<'a>(
    scope: EvalScope<'_, 'a>,
    (file, is_value): (&'a Path, bool),
    (name, target, raw_args): (&'a str, ResolvedAstTarget<'a>, &'a [Box<TsType>]),
    state: &mut EvalState<'a>,
) -> EvalType<'a> {
    let Some(declarations) = scope.ctx.declarations else {
        return EvalType::Unresolved;
    };
    match target {
        ResolvedAstTarget::Enum(members) => enum_or_object(members, is_value),
        ResolvedAstTarget::Opaque => EvalType::Opaque,
        ResolvedAstTarget::Cutoff => record_cutoff(state),
        ResolvedAstTarget::Alias { file: target_file, params, body, source, packages } => {
            let args: Vec<_> = raw_args.iter().map(|a| eval_ts_type(scope, a, state)).collect();
            let target_lookup = TypeLookup::at_file(declarations, file);
            let target_ctx = EvalCtx {
                type_scope: Some(&target_lookup),
                declarations: Some(declarations),
                source,
                file: Some(file),
                use_root_bindings: false,
                packages: merge_packages(&scope.ctx.packages, &packages, declarations, Some(file)),
            };
            let target_scope = EvalScope { ctx: &target_ctx, env: scope.env, chain: scope.chain };
            eval_alias_call(
                target_scope,
                ((target_file, packages), name, params, body, source),
                args,
                state,
            )
        }
    }
}

fn enum_or_object<'a>(members: &[UnionMember], is_value: bool) -> EvalType<'a> {
    if is_value { enum_object(members) } else { from_union_members(members) }
}

fn eval_indexed_access<'a>(
    scope: EvalScope<'_, 'a>,
    access: &'a TsIndexedAccessType,
    state: &mut EvalState<'a>,
) -> EvalType<'a> {
    let obj = eval_ts_type(scope, &access.obj_type, state);
    let idx = eval_ts_type(scope, &access.index_type, state);
    index_type(&obj, &idx, state)
}

fn index_type<'a>(
    obj: &EvalType<'a>,
    idx: &EvalType<'a>,
    state: &mut EvalState<'a>,
) -> EvalType<'a> {
    if !tick_state(state) {
        return record_cutoff(state);
    }
    if let EvalType::Union(indices) = idx {
        return make_union(indices.iter().map(|i| index_type(obj, i, state)).collect());
    }
    if let EvalType::Union(objs) = obj {
        return make_union(objs.iter().map(|o| index_type(o, idx, state)).collect());
    }
    index_non_union(obj, idx, state)
}

fn index_non_union<'a>(
    obj: &EvalType<'a>,
    idx: &EvalType<'a>,
    state: &mut EvalState<'a>,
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
    state: &mut EvalState<'a>,
) -> EvalType<'a> {
    match obj {
        EvalType::Tuple(elems) => index_tuple(elems, idx),
        EvalType::Array(inner) => index_array(inner, idx),
        EvalType::Map { value, .. } => (**value).clone(),
        EvalType::Object(o) => index_object(o, idx, state),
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
        | EvalType::StringLit(_)
        | EvalType::NumberLit(..)
        | EvalType::BooleanLit(_)
        | EvalType::TemplatePattern(_)
        | EvalType::Union(_) => EvalType::Unresolved,
    }
}

fn index_array<'a>(inner: &EvalType<'a>, idx: &EvalType<'a>) -> EvalType<'a> {
    if matches!(idx, EvalType::Number | EvalType::NumberLit(..)) {
        inner.clone()
    } else {
        EvalType::Unresolved
    }
}

fn index_tuple<'a>(elems: &[EvalTupleElem<'a>], idx: &EvalType<'a>) -> EvalType<'a> {
    match idx {
        EvalType::Number => index_tuple_by_number(elems),
        EvalType::NumberLit(_, NumKey(bits)) => index_tuple_lit(elems, f64::from_bits(*bits)),
        EvalType::StringLit(name) if name == "length" => tuple_length_type(elems),
        EvalType::Never
        | EvalType::Null
        | EvalType::Undefined
        | EvalType::Any
        | EvalType::Unknown
        | EvalType::Unresolved
        | EvalType::Opaque
        | EvalType::Cutoff
        | EvalType::String
        | EvalType::Boolean
        | EvalType::Symbol
        | EvalType::ObjectKeyword
        | EvalType::Function(_)
        | EvalType::StringLit(_)
        | EvalType::BooleanLit(_)
        | EvalType::TemplatePattern(_)
        | EvalType::Union(_)
        | EvalType::Tuple(_)
        | EvalType::Array(_)
        | EvalType::Map { .. }
        | EvalType::Object(_) => EvalType::Unresolved,
    }
}

fn index_object<'a>(
    obj: &EvalObject<'a>,
    idx: &EvalType<'a>,
    state: &mut EvalState<'a>,
) -> EvalType<'a> {
    if matches!(idx, EvalType::String | EvalType::Number) {
        return index_object_broad(obj, matches!(idx, EvalType::Number), state);
    }
    prop_key_from_eval(idx)
        .map(|prop| index_object_key(obj, &prop, state))
        .unwrap_or(EvalType::Unresolved)
}

fn index_tuple_by_number<'a>(elems: &[EvalTupleElem<'a>]) -> EvalType<'a> {
    let arms = elems.iter().map(tuple_elem_value).collect();
    make_union(arms)
}

fn tuple_elem_value<'a>(elem: &EvalTupleElem<'a>) -> EvalType<'a> {
    if elem.optional {
        make_union(vec![elem.ty.clone(), EvalType::Undefined])
    } else {
        elem.ty.clone()
    }
}

fn index_tuple_lit<'a>(elems: &[EvalTupleElem<'a>], index: f64) -> EvalType<'a> {
    if index < 0.0 || index.fract() != 0.0 {
        return EvalType::Unresolved;
    }
    let Some(pos) = format!("{index}").parse::<usize>().ok() else {
        return EvalType::Unresolved;
    };
    if let Some(elem) = elems.get(pos)
        && !elem.rest
    {
        return tuple_elem_value(elem);
    }
    elems.last().filter(|e| e.rest).map(|e| e.ty.clone()).unwrap_or(EvalType::Unresolved)
}

fn tuple_length_type<'a>(elems: &[EvalTupleElem<'a>]) -> EvalType<'a> {
    if elems.iter().any(|e| e.optional || e.rest) {
        return EvalType::Number;
    }
    i32::try_from(elems.len())
        .ok()
        .map(f64::from)
        .map(|n| EvalType::NumberLit(format!("{n}"), num_key_from_f64(n)))
        .unwrap_or(EvalType::Number)
}

fn index_by_key<'a>(obj: &EvalType<'a>, key: &PropKey, state: &mut EvalState<'a>) -> EvalType<'a> {
    index_type(obj, &prop_key_to_eval(key), state)
}

fn optionalize((val, opt): (EvalType<'_>, bool)) -> EvalType<'_> {
    if opt { make_union(vec![val, EvalType::Undefined]) } else { val }
}

fn index_object_key<'a>(
    obj: &EvalObject<'a>,
    key: &PropKey,
    state: &mut EvalState<'a>,
) -> EvalType<'a> {
    lookup_object_prop(obj, key, state).map(optionalize).unwrap_or(EvalType::Unresolved)
}

fn index_object_broad<'a>(
    obj: &EvalObject<'a>,
    numeric_only: bool,
    state: &mut EvalState<'a>,
) -> EvalType<'a> {
    let mut values: Vec<_> = obj_keys(obj)
        .into_iter()
        .filter(|k| !numeric_only || k.is_numeric)
        .filter_map(|k| lookup_object_prop(obj, &k, state))
        .map(optionalize)
        .collect();
    let sig_values: Vec<_> = obj
        .layers
        .iter()
        .filter_map(|layer| index_sig_broad_value(layer, numeric_only, state))
        .collect();
    #[expect(clippy::disallowed_methods, reason = "combine named and index-sig broad values")]
    values.extend(sig_values);
    make_union(values)
}

fn index_sig_broad_value<'a>(
    layer: &ObjectLayer<'a>,
    numeric_only: bool,
    state: &mut EvalState<'a>,
) -> Option<EvalType<'a>> {
    let ObjectLayer::IndexSig { key, value } = layer else {
        return None;
    };
    if !sig_key_matches_broad(key, numeric_only) {
        return None;
    }
    let LazyValue::Ast { body, file, source, env, root_bindings, packages } = value;
    eval_lazy_sig((*file, source, env.as_ref(), *root_bindings, packages), body, state)
}

fn sig_key_matches_broad(sig_key: &EvalType<'_>, numeric_only: bool) -> bool {
    match sig_key {
        EvalType::String => true,
        EvalType::Number | EvalType::NumberLit(..) => numeric_only,
        EvalType::StringLit(_) | EvalType::TemplatePattern(_) => !numeric_only,
        EvalType::Union(arms) => arms.iter().any(|arm| sig_key_matches_broad(arm, numeric_only)),
        EvalType::Never
        | EvalType::Null
        | EvalType::Undefined
        | EvalType::Any
        | EvalType::Unknown
        | EvalType::Unresolved
        | EvalType::Opaque
        | EvalType::Cutoff
        | EvalType::Boolean
        | EvalType::Symbol
        | EvalType::ObjectKeyword
        | EvalType::Function(_)
        | EvalType::BooleanLit(_)
        | EvalType::Tuple(_)
        | EvalType::Array(_)
        | EvalType::Map { .. }
        | EvalType::Object(_) => false,
    }
}

fn eval_operator<'a>(
    scope: EvalScope<'_, 'a>,
    op: &'a TsTypeOperator,
    state: &mut EvalState<'a>,
) -> EvalType<'a> {
    match op.op {
        TsTypeOperatorOp::ReadOnly => eval_ts_type(scope, &op.type_ann, state),
        TsTypeOperatorOp::Unique => EvalType::Symbol,
        TsTypeOperatorOp::KeyOf => {
            let inner = eval_ts_type(scope, &op.type_ann, state);
            keyof_type(&inner, state)
        }
    }
}

fn keyof_type<'a>(ty: &EvalType<'a>, state: &mut EvalState<'a>) -> EvalType<'a> {
    if !tick_state(state) {
        return record_cutoff(state);
    }
    match ty {
        EvalType::Object(obj) => keyof_object(obj),
        EvalType::Map { key, .. } => (**key).clone(),
        EvalType::Union(arms) => keyof_union(arms, state),
        EvalType::Any => make_union(vec![EvalType::String, EvalType::Number, EvalType::Symbol]),
        EvalType::Never => EvalType::Unknown,
        EvalType::Unresolved => EvalType::Unresolved,
        EvalType::Cutoff => EvalType::Cutoff,
        EvalType::Null
        | EvalType::Undefined
        | EvalType::Unknown
        | EvalType::Opaque
        | EvalType::String
        | EvalType::Number
        | EvalType::Boolean
        | EvalType::Symbol
        | EvalType::ObjectKeyword
        | EvalType::Function(_)
        | EvalType::StringLit(_)
        | EvalType::NumberLit(..)
        | EvalType::BooleanLit(_)
        | EvalType::TemplatePattern(_)
        | EvalType::Tuple(_)
        | EvalType::Array(_) => EvalType::Opaque,
    }
}

fn keyof_object<'a>(obj: &EvalObject<'a>) -> EvalType<'a> {
    let mut key_arms: Vec<EvalType<'a>> = obj_keys(obj).iter().map(prop_key_to_eval).collect();
    if has_index_sig(obj, false) {
        key_arms = vec![EvalType::String, EvalType::Number];
    } else if has_index_sig(obj, true) && key_arms.is_empty() {
        key_arms = vec![EvalType::Number];
    }
    make_union(key_arms)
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

fn keyof_union<'a>(arms: &[EvalType<'a>], state: &mut EvalState<'a>) -> EvalType<'a> {
    let mut sets: Vec<Vec<EvalType<'a>>> =
        arms.iter().map(|arm| flatten_eval_union(keyof_type(arm, state))).collect();
    let Some((first, tail)) = sets.split_first_mut() else {
        return EvalType::Never;
    };
    let shared: Vec<EvalType<'a>> =
        first.drain(..).filter(|k| key_in_all_sets(&eval_key(k, 0), tail)).collect();
    make_union(shared)
}

fn key_in_all_sets(kk: &str, sets: &[Vec<EvalType<'_>>]) -> bool {
    sets.iter().all(|s| s.iter().any(|other| eval_key(other, 0) == kk))
}

fn eval_mapped<'a>(
    scope: EvalScope<'_, 'a>,
    mapped: &'a TsMappedType,
    state: &mut EvalState<'a>,
) -> EvalType<'a> {
    let Some(constraint_ast) = mapped.type_param.constraint.as_deref() else {
        return EvalType::Opaque;
    };
    let constraint = eval_ts_type(scope, constraint_ast, state);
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
    let homomorphic_source = homomorphic_source_obj(scope, constraint_ast, state);
    build_mapped_object(scope, (mapped, homomorphic_source.as_ref()), key_items, state)
}

fn eval_open_mapped_union<'a>(
    scope: EvalScope<'_, 'a>,
    mapped: &'a TsMappedType,
    key_items: &[EvalType<'a>],
) -> Option<EvalType<'a>> {
    if key_items.iter().all(|k| prop_key_from_eval(k).is_some()) {
        return None;
    }
    if mapped.name_type.is_some() || !key_items.iter().all(is_open_mapped_key) {
        return Some(EvalType::Unresolved);
    }
    let non_symbol: Vec<_> =
        key_items.iter().filter(|k| !matches!(k, EvalType::Symbol)).cloned().collect();
    if non_symbol.is_empty() {
        return Some(EvalType::Object(EvalObject::default()));
    }
    Some(eval_open_mapped(scope, mapped, make_union(non_symbol)))
}

const fn is_open_mapped_key(ty: &EvalType<'_>) -> bool {
    matches!(
        ty,
        EvalType::String | EvalType::Number | EvalType::Symbol | EvalType::TemplatePattern(_)
    )
}

fn eval_open_mapped<'a>(
    scope: EvalScope<'_, 'a>,
    mapped: &'a TsMappedType,
    key: EvalType<'a>,
) -> EvalType<'a> {
    let Some(body) = mapped.type_ann.as_deref() else {
        return EvalType::Object(EvalObject::default());
    };
    EvalType::Object(object_with_index_sig(
        key,
        LazyValue::Ast {
            body,
            file: scope.ctx.file,
            source: scope.ctx.source,
            env: scope.env.clone(),
            root_bindings: scope.ctx.use_root_bindings,
            packages: scope.ctx.packages.clone(),
        },
    ))
}

fn homomorphic_source_obj<'a>(
    scope: EvalScope<'_, 'a>,
    constraint_ast: &'a TsType,
    state: &mut EvalState<'a>,
) -> Option<EvalObject<'a>> {
    let TsType::TsTypeOperator(op) = unparen(constraint_ast) else {
        return None;
    };
    (op.op == TsTypeOperatorOp::KeyOf).then_some(())?;
    let EvalType::Object(obj) = eval_ts_type(scope, &op.type_ann, state) else {
        return None;
    };
    Some(obj)
}

fn build_mapped_object<'a>(
    scope: EvalScope<'_, 'a>,
    (mapped, homomorphic): (&'a TsMappedType, Option<&EvalObject<'a>>),
    key_items: Vec<EvalType<'a>>,
    state: &mut EvalState<'a>,
) -> EvalType<'a> {
    let param_name = &*mapped.type_param.name.sym;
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
        groups,
        index,
        param: param_name,
        body: mapped.type_ann.as_deref(),
        span_id: (mapped.span.lo.0, mapped.span.hi.0),
        file: scope.ctx.file,
        source: scope.ctx.source,
        env: scope.env.clone(),
        root_bindings: scope.ctx.use_root_bindings,
        packages: scope.ctx.packages.clone(),
    };
    EvalType::Object(EvalObject { layers: vec![layer] })
}

enum RemapSlot<'a> {
    Key((PropKey, bool, EvalType<'a>)),
    Skip,
}

fn map_one_key<'a>(
    (scope, mapped): (EvalScope<'_, 'a>, &'a TsMappedType),
    (param_name, orig_k): (&'a str, EvalType<'a>),
    homomorphic: Option<&EvalObject<'a>>,
    state: &mut EvalState<'a>,
) -> Option<Vec<(PropKey, bool, EvalType<'a>)>> {
    let opt = mapped_optional_flag(mapped.optional, &orig_k, homomorphic);
    let Some(name_ast) = mapped.name_type.as_deref() else {
        return Some(
            prop_key_from_eval(&orig_k).into_iter().map(|k| (k, opt, orig_k.clone())).collect(),
        );
    };
    let inner_env =
        Some(push_frame(scope.env.as_ref(), vec![(param_name.to_owned(), orig_k.clone())]));
    let inner_scope = EvalScope { ctx: scope.ctx, env: &inner_env, chain: scope.chain };
    let new_names = eval_ts_type(inner_scope, name_ast, state);
    let slots = flatten_eval_union(new_names)
        .into_iter()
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
    Some(
        prop_key_from_eval(name_ty)
            .map(|k| RemapSlot::Key((k, opt, orig_k.clone())))
            .unwrap_or(RemapSlot::Skip),
    )
}

fn remap_slot_key(slot: RemapSlot<'_>) -> Option<(PropKey, bool, EvalType<'_>)> {
    match slot {
        RemapSlot::Key(entry) => Some(entry),
        RemapSlot::Skip => None,
    }
}

fn mapped_optional_flag(
    modifier: Option<TruePlusMinus>,
    orig_k: &EvalType<'_>,
    homomorphic: Option<&EvalObject<'_>>,
) -> bool {
    match modifier {
        Some(TruePlusMinus::True | TruePlusMinus::Plus) => true,
        Some(TruePlusMinus::Minus) => false,
        None => homomorphic
            .and_then(|obj| prop_key_from_eval(orig_k).map(|k| object_key_optional(obj, &k.name)))
            .unwrap_or(false),
    }
}

type GroupMap<'a> = BTreeMap<String, (PropKey, bool, Vec<EvalType<'a>>)>;

fn group_mapped_entries(entries: Vec<Vec<(PropKey, bool, EvalType<'_>)>>) -> Vec<MappedGroup<'_>> {
    let mut seen_order: Vec<String> = Vec::new();
    let mut seen_set = BTreeSet::new();
    let mut by_name: GroupMap<'_> = BTreeMap::new();
    for (key, opt, orig) in entries.into_iter().flatten() {
        record_mapped_group((&mut seen_order, &mut seen_set, &mut by_name), (key, opt, orig));
    }
    seen_order
        .into_iter()
        .filter_map(|name| by_name.remove(&name))
        .map(|(key, optional, inputs)| MappedGroup { key, optional, inputs })
        .collect()
}

#[expect(clippy::disallowed_methods, reason = "group multiple remapped keys in declaration order")]
fn record_mapped_group<'a>(
    (seen_order, seen_set, by_name): (&mut Vec<String>, &mut BTreeSet<String>, &mut GroupMap<'a>),
    (key, opt, orig): (PropKey, bool, EvalType<'a>),
) {
    if seen_set.insert(key.name.clone()) {
        seen_order.push(key.name.clone());
    }
    let slot = by_name.entry(key.name.clone()).or_insert_with(|| (key, opt, Vec::new()));
    slot.1 |= opt;
    slot.2.push(orig);
}

fn eval_conditional<'a>(
    scope: EvalScope<'_, 'a>,
    cond: &'a TsConditionalType,
    state: &mut EvalState<'a>,
) -> EvalType<'a> {
    if !tick_state(state) {
        return record_cutoff(state);
    }
    if let TsType::TsTypeRef(reference) = &*cond.check_type
        && reference.type_params.is_none()
        && let TsEntityName::Ident(id) = &reference.type_name
        && let Some(bound) = lookup_lexical(scope, &id.sym)
    {
        return distribute_cond(scope, cond, (&id.sym, bound), state);
    }
    let check_val = eval_ts_type(scope, &cond.check_type, state);
    eval_non_distributive_cond(scope, cond, &check_val, state)
}

fn distribute_cond<'a>(
    scope: EvalScope<'_, 'a>,
    cond: &'a TsConditionalType,
    (param, bound): (&'a str, EvalType<'a>),
    state: &mut EvalState<'a>,
) -> EvalType<'a> {
    if matches!(bound, EvalType::Any) {
        return eval_any_cond(scope, cond, state);
    }
    let arms = flatten_eval_union(bound);
    if arms.is_empty() {
        return EvalType::Never;
    }
    let results = arms
        .into_iter()
        .map(|arm| eval_cond_arm_with_param((scope, cond), param, &arm, state))
        .collect();
    make_union(results)
}

fn eval_any_cond<'a>(
    scope: EvalScope<'_, 'a>,
    cond: &'a TsConditionalType,
    state: &mut EvalState<'a>,
) -> EvalType<'a> {
    let t = eval_ts_type(scope, &cond.true_type, state);
    let f = eval_ts_type(scope, &cond.false_type, state);
    make_union(vec![t, f])
}

fn eval_cond_arm_with_param<'a>(
    (scope, cond): (EvalScope<'_, 'a>, &'a TsConditionalType),
    param: &str,
    arm: &EvalType<'a>,
    state: &mut EvalState<'a>,
) -> EvalType<'a> {
    match check_extends_with_infer(scope, arm, &cond.extends_type, state) {
        ExtendsOutcome::Always(inferred) => {
            eval_cond_true_branch((scope, &cond.true_type), param, (arm, inferred), state)
        }
        ExtendsOutcome::Never => {
            let next_env =
                Some(push_frame(scope.env.as_ref(), vec![(param.to_owned(), arm.clone())]));
            let next_scope = EvalScope { ctx: scope.ctx, env: &next_env, chain: scope.chain };
            eval_ts_type(next_scope, &cond.false_type, state)
        }
        ExtendsOutcome::Unknown => {
            let next_env =
                Some(push_frame(scope.env.as_ref(), vec![(param.to_owned(), arm.clone())]));
            let next_scope = EvalScope { ctx: scope.ctx, env: &next_env, chain: scope.chain };
            eval_unknown_branches(next_scope, cond, arm, state)
        }
    }
}

#[expect(clippy::disallowed_methods, reason = "combine narrowed param and infer bindings")]
fn eval_cond_true_branch<'a>(
    (scope, true_type): (EvalScope<'_, 'a>, &'a TsType),
    param: &str,
    (arm, inferred): (&EvalType<'a>, Vec<(String, EvalType<'a>)>),
    state: &mut EvalState<'a>,
) -> EvalType<'a> {
    let mut bindings = vec![(param.to_owned(), arm.clone())];
    bindings.extend(inferred);
    let next_env = Some(push_frame(scope.env.as_ref(), bindings));
    let next_scope = EvalScope { ctx: scope.ctx, env: &next_env, chain: scope.chain };
    eval_ts_type(next_scope, true_type, state)
}

fn eval_non_distributive_cond<'a>(
    scope: EvalScope<'_, 'a>,
    cond: &'a TsConditionalType,
    check_val: &EvalType<'a>,
    state: &mut EvalState<'a>,
) -> EvalType<'a> {
    match check_extends_with_infer(scope, check_val, &cond.extends_type, state) {
        ExtendsOutcome::Always(inferred) => {
            eval_inferred_true(scope, &cond.true_type, inferred, state)
        }
        ExtendsOutcome::Never => eval_ts_type(scope, &cond.false_type, state),
        ExtendsOutcome::Unknown => eval_unknown_branches(scope, cond, check_val, state),
    }
}

fn eval_inferred_true<'a>(
    scope: EvalScope<'_, 'a>,
    true_type: &'a TsType,
    inferred: Vec<(String, EvalType<'a>)>,
    state: &mut EvalState<'a>,
) -> EvalType<'a> {
    let next_env = if inferred.is_empty() {
        scope.env.clone()
    } else {
        Some(push_frame(scope.env.as_ref(), inferred))
    };
    let next_scope = EvalScope { ctx: scope.ctx, env: &next_env, chain: scope.chain };
    eval_ts_type(next_scope, true_type, state)
}

fn eval_unknown_branches<'a>(
    scope: EvalScope<'_, 'a>,
    cond: &'a TsConditionalType,
    arm: &EvalType<'a>,
    state: &mut EvalState<'a>,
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
    Always(Vec<(String, EvalType<'a>)>),
    Never,
    Unknown,
}

fn has_infer(ty: &TsType) -> bool {
    match unparen(ty) {
        TsType::TsInferType(_) => true,
        TsType::TsArrayType(arr) => has_infer(&arr.elem_type),
        TsType::TsTupleType(t) => t.elem_types.iter().any(|e| has_infer(&e.ty)),
        TsType::TsOptionalType(o) => has_infer(&o.type_ann),
        TsType::TsRestType(r) => has_infer(&r.type_ann),
        TsType::TsUnionOrIntersectionType(TsUnionOrIntersectionType::TsUnionType(u)) => {
            u.types.iter().any(|t| has_infer(t))
        }
        TsType::TsUnionOrIntersectionType(TsUnionOrIntersectionType::TsIntersectionType(i)) => {
            i.types.iter().any(|t| has_infer(t))
        }
        TsType::TsLitType(lit) => lit_has_infer(&lit.lit),
        TsType::TsTypeRef(r) => {
            r.type_params.as_ref().is_some_and(|tp| tp.params.iter().any(|p| has_infer(p)))
        }
        TsType::TsTypeLit(lit) => lit.members.iter().any(member_has_infer),
        TsType::TsKeywordType(_)
        | TsType::TsThisType(_)
        | TsType::TsFnOrConstructorType(_)
        | TsType::TsTypeQuery(_)
        | TsType::TsConditionalType(_)
        | TsType::TsParenthesizedType(_)
        | TsType::TsTypeOperator(_)
        | TsType::TsIndexedAccessType(_)
        | TsType::TsMappedType(_)
        | TsType::TsTypePredicate(_)
        | TsType::TsImportType(_) => false,
    }
}

fn lit_has_infer(lit: &TsLit) -> bool {
    match lit {
        TsLit::Tpl(tpl) => tpl.types.iter().any(|t| has_infer(t)),
        TsLit::Str(_) | TsLit::Number(_) | TsLit::Bool(_) | TsLit::BigInt(_) => false,
    }
}

fn member_has_infer(member: &TsTypeElement) -> bool {
    match member {
        TsTypeElement::TsPropertySignature(p) => {
            p.type_ann.as_ref().is_some_and(|a| has_infer(&a.type_ann))
        }
        TsTypeElement::TsCallSignatureDecl(_)
        | TsTypeElement::TsConstructSignatureDecl(_)
        | TsTypeElement::TsGetterSignature(_)
        | TsTypeElement::TsSetterSignature(_)
        | TsTypeElement::TsMethodSignature(_)
        | TsTypeElement::TsIndexSignature(_) => false,
    }
}

fn check_extends_with_infer<'a>(
    scope: EvalScope<'_, 'a>,
    lhs: &EvalType<'a>,
    rhs_ast: &'a TsType,
    state: &mut EvalState<'a>,
) -> ExtendsOutcome<'a> {
    if !has_infer(rhs_ast) {
        let rhs = eval_ts_type(scope, rhs_ast, state);
        return outcome_from_extends(eval_assignable(lhs, &rhs, state));
    }
    let mut bindings = Vec::new();
    match match_infer_pattern(scope, lhs, rhs_ast, (&mut bindings, state)) {
        Extends::Always => ExtendsOutcome::Always(bindings),
        Extends::Never => ExtendsOutcome::Never,
        Extends::Unknown => ExtendsOutcome::Unknown,
    }
}

const fn outcome_from_extends<'a>(verdict: Extends) -> ExtendsOutcome<'a> {
    match verdict {
        Extends::Always => ExtendsOutcome::Always(Vec::new()),
        Extends::Never => ExtendsOutcome::Never,
        Extends::Unknown => ExtendsOutcome::Unknown,
    }
}

fn match_infer_pattern<'a>(
    scope: EvalScope<'_, 'a>,
    lhs: &EvalType<'a>,
    rhs_ast: &'a TsType,
    (bindings, state): (&mut Vec<(String, EvalType<'a>)>, &mut EvalState<'a>),
) -> Extends {
    let unwrapped = unparen(rhs_ast);
    if let TsType::TsInferType(infer) = unwrapped {
        return match_single_infer(scope, lhs, infer, (bindings, state));
    }
    if let TsType::TsLitType(lit) = unwrapped
        && let TsLit::Tpl(tpl) = &lit.lit
    {
        return match_tpl_infer(scope, lhs, tpl, (bindings, state));
    }
    if let TsType::TsArrayType(arr) = unwrapped {
        return match_array_infer(scope, lhs, &arr.elem_type, (bindings, state));
    }
    if let TsType::TsTypeRef(reference) = unwrapped {
        return match_ref_infer(scope, lhs, reference, (bindings, state));
    }
    let rhs = eval_ts_type(scope, rhs_ast, state);
    eval_assignable(lhs, &rhs, state)
}

fn match_array_infer<'a>(
    scope: EvalScope<'_, 'a>,
    lhs: &EvalType<'a>,
    elem_ast: &'a TsType,
    pair: (&mut Vec<(String, EvalType<'a>)>, &mut EvalState<'a>),
) -> Extends {
    match lhs {
        EvalType::Array(elem) => match_infer_pattern(scope, elem, elem_ast, pair),
        EvalType::Tuple(elems) => {
            match_infer_pattern(scope, &index_tuple_by_number(elems), elem_ast, pair)
        }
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
        | EvalType::StringLit(_)
        | EvalType::NumberLit(..)
        | EvalType::BooleanLit(_)
        | EvalType::TemplatePattern(_)
        | EvalType::Union(_)
        | EvalType::Map { .. }
        | EvalType::Object(_) => Extends::Never,
    }
}

fn match_single_infer<'a>(
    scope: EvalScope<'_, 'a>,
    lhs: &EvalType<'a>,
    infer: &'a TsInferType,
    (bindings, state): (&mut Vec<(String, EvalType<'a>)>, &mut EvalState<'a>),
) -> Extends {
    let verdict = check_infer_constraint(scope, lhs, infer.type_param.constraint.as_deref(), state);
    if verdict != Extends::Always {
        return verdict;
    }
    push_infer_binding(bindings, infer.type_param.name.sym.to_string(), lhs.clone());
    Extends::Always
}

fn check_infer_constraint<'a>(
    scope: EvalScope<'_, 'a>,
    lhs: &EvalType<'a>,
    constraint: Option<&'a TsType>,
    state: &mut EvalState<'a>,
) -> Extends {
    let Some(constraint) = constraint else {
        return Extends::Always;
    };
    let c = eval_ts_type(scope, constraint, state);
    eval_assignable(lhs, &c, state)
}

#[expect(
    clippy::disallowed_methods,
    reason = "record inferred binding while traversing TsInferType"
)]
fn push_infer_binding<'a>(
    bindings: &mut Vec<(String, EvalType<'a>)>,
    name: String,
    val: EvalType<'a>,
) {
    bindings.push((name, val));
}

fn match_ref_infer<'a>(
    scope: EvalScope<'_, 'a>,
    lhs: &EvalType<'a>,
    reference: &'a TsTypeRef,
    pair: (&mut Vec<(String, EvalType<'a>)>, &mut EvalState<'a>),
) -> Extends {
    let args = reference.type_params.as_ref().map(|p| p.params.as_slice()).unwrap_or_default();
    if let (TsEntityName::Ident(id), [elem]) = (&reference.type_name, args)
        && matches!(&*id.sym, "Array" | "ReadonlyArray")
    {
        return match_array_infer(scope, lhs, elem, pair);
    }
    Extends::Unknown
}

fn match_tpl_infer<'a>(
    scope: EvalScope<'_, 'a>,
    lhs: &EvalType<'a>,
    tpl: &'a TsTplLitType,
    (bindings, state): (&mut Vec<(String, EvalType<'a>)>, &mut EvalState<'a>),
) -> Extends {
    match lhs {
        EvalType::StringLit(text) => {
            bool_extends(match_tpl_str(scope, text, (tpl, 0), (bindings, state)))
        }
        EvalType::Any | EvalType::Unresolved | EvalType::Cutoff => Extends::Unknown,
        EvalType::Never
        | EvalType::Null
        | EvalType::Undefined
        | EvalType::Unknown
        | EvalType::Opaque
        | EvalType::String
        | EvalType::Number
        | EvalType::Boolean
        | EvalType::Symbol
        | EvalType::ObjectKeyword
        | EvalType::Function(_)
        | EvalType::NumberLit(..)
        | EvalType::BooleanLit(_)
        | EvalType::TemplatePattern(_)
        | EvalType::Union(_)
        | EvalType::Tuple(_)
        | EvalType::Array(_)
        | EvalType::Map { .. }
        | EvalType::Object(_) => Extends::Never,
    }
}

fn match_tpl_str<'a>(
    scope: EvalScope<'_, 'a>,
    input: &str,
    (tpl, idx): (&'a TsTplLitType, usize),
    (bindings, state): (&mut Vec<(String, EvalType<'a>)>, &mut EvalState<'a>),
) -> bool {
    let Some(quasi) = tpl.quasis.get(idx).map(tpl_quasi_str) else {
        return input.is_empty();
    };
    let Some(rest) = input.strip_prefix(&quasi) else {
        return false;
    };
    let Some(hole) = tpl.types.get(idx) else {
        return rest.is_empty();
    };
    match_tpl_hole(scope, rest, (tpl, idx, hole), (bindings, state))
}

fn match_tpl_hole<'a>(
    scope: EvalScope<'_, 'a>,
    rest: &str,
    (tpl, idx, hole): (&'a TsTplLitType, usize, &'a TsType),
    (bindings, state): (&mut Vec<(String, EvalType<'a>)>, &mut EvalState<'a>),
) -> bool {
    let next_quasi = tpl.quasis.get(idx + 1).map(tpl_quasi_str).unwrap_or_default();
    if idx + 1 >= tpl.types.len() && next_quasi.is_empty() {
        return capture_hole(scope, rest, hole, (bindings, state));
    }
    if idx + 1 >= tpl.types.len() {
        return rest
            .strip_suffix(&next_quasi)
            .is_some_and(|head| capture_hole(scope, head, hole, (bindings, state)));
    }
    let saved_len = bindings.len();
    rest.match_indices(&next_quasi).any(|(pos, _)| {
        bindings.truncate(saved_len);
        let head = rest.get(..pos).unwrap_or_default();
        let tail = rest.get(pos..).unwrap_or_default();
        capture_hole(scope, head, hole, (bindings, state))
            && match_tpl_str(scope, tail, (tpl, idx + 1), (bindings, state))
    })
}

fn capture_hole<'a>(
    scope: EvalScope<'_, 'a>,
    sub: &str,
    hole: &'a TsType,
    (bindings, state): (&mut Vec<(String, EvalType<'a>)>, &mut EvalState<'a>),
) -> bool {
    if let TsType::TsInferType(infer) = unparen(hole) {
        return capture_infer_hole(scope, sub, infer, (bindings, state));
    }
    let hole_ty = eval_ts_type(scope, hole, state);
    eval_assignable(&EvalType::StringLit(sub.to_owned()), &hole_ty, state) == Extends::Always
}

#[expect(
    clippy::disallowed_methods,
    reason = "capture matched template substring into infer bindings"
)]
fn capture_infer_hole<'a>(
    scope: EvalScope<'_, 'a>,
    sub: &str,
    infer: &'a TsInferType,
    (bindings, state): (&mut Vec<(String, EvalType<'a>)>, &mut EvalState<'a>),
) -> bool {
    let Some(val) = coerce_inferred_str(scope, sub, infer.type_param.constraint.as_deref(), state)
    else {
        return false;
    };
    bindings.push((infer.type_param.name.sym.to_string(), val));
    true
}

fn coerce_inferred_str<'a>(
    scope: EvalScope<'_, 'a>,
    sub: &str,
    constraint: Option<&'a TsType>,
    state: &mut EvalState<'a>,
) -> Option<EvalType<'a>> {
    let Some(c_ast) = constraint else {
        return Some(EvalType::StringLit(sub.to_owned()));
    };
    let c_ty = eval_ts_type(scope, c_ast, state);
    let candidate = if matches!(c_ty, EvalType::Number) {
        sub.parse::<f64>().ok().map(|n| EvalType::NumberLit(sub.to_owned(), num_key_from_f64(n)))?
    } else {
        EvalType::StringLit(sub.to_owned())
    };
    (eval_assignable(&candidate, &c_ty, state) == Extends::Always).then_some(candidate)
}

fn eval_tpl_lit<'a>(
    scope: EvalScope<'_, 'a>,
    tpl: &'a TsTplLitType,
    state: &mut EvalState<'a>,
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
    let holes = slots.iter().map(hole_kind_of).collect();
    EvalType::TemplatePattern(TemplatePattern { quasis, holes })
}

fn fold_tpl_patterns<'a>(quasis: &[String], slots: &[EvalType<'a>]) -> Option<EvalType<'a>> {
    let initial = TemplatePattern { quasis: vec![quasis.first()?.clone()], holes: Vec::new() };
    let patterns = slots.iter().enumerate().try_fold(vec![initial], |acc, (i, slot)| {
        step_tpl_patterns(&acc, slot, quasis.get(i + 1)?)
    })?;
    Some(make_union(patterns.into_iter().map(pattern_to_eval).collect()))
}

fn step_tpl_patterns(
    acc: &[TemplatePattern],
    slot: &EvalType<'_>,
    suffix: &str,
) -> Option<Vec<TemplatePattern>> {
    if let Some(strings) = tpl_slot_strings(slot) {
        return combine_tpl_strings(acc, &strings, suffix);
    }
    let arms = flatten_eval_union(slot.clone());
    if acc.len().saturating_mul(arms.len()) > MAX_UNION_VARIANTS {
        return None;
    }
    Some(arms.into_iter().flat_map(|arm| append_slot_arm(acc, &arm, suffix)).collect())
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
    let hole = hole_kind_of(arm);
    acc.iter().map(|pat| append_tpl_hole(pat, hole.clone(), suffix)).collect()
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
        holes: pat.holes.iter().cloned().chain(core::iter::once(hole)).collect(),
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
        holes: merged_prefix.holes.into_iter().chain(inner.holes.iter().cloned()).collect(),
    };
    append_tpl_str(&joined, "", suffix)
}

fn pattern_to_eval<'a>(pat: TemplatePattern) -> EvalType<'a> {
    if pat.holes.is_empty() {
        EvalType::StringLit(pat.quasis.into_iter().next().unwrap_or_default())
    } else {
        EvalType::TemplatePattern(pat)
    }
}

fn tpl_quasi_str(elem: &swc_ecma_ast::TplElement) -> String {
    elem.cooked
        .as_ref()
        .and_then(|w| w.as_str())
        .map(str::to_owned)
        .unwrap_or_else(|| elem.raw.to_string())
}

const fn hole_kind_of(ty: &EvalType<'_>) -> HoleKind {
    match ty {
        EvalType::String | EvalType::StringLit(_) | EvalType::TemplatePattern(_) => {
            HoleKind::String
        }
        EvalType::Number | EvalType::NumberLit(..) => HoleKind::Number,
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
        | EvalType::Union(_)
        | EvalType::Tuple(_)
        | EvalType::Array(_)
        | EvalType::Map { .. }
        | EvalType::Object(_) => HoleKind::Unknown,
    }
}

fn tpl_slot_strings(ty: &EvalType<'_>) -> Option<Vec<String>> {
    match ty {
        EvalType::StringLit(s) => Some(vec![s.clone()]),
        EvalType::NumberLit(text, _) => Some(vec![text.clone()]),
        EvalType::Boolean => Some(vec!["true".to_owned(), "false".to_owned()]),
        EvalType::BooleanLit(true) => Some(vec!["true".to_owned()]),
        EvalType::BooleanLit(false) => Some(vec!["false".to_owned()]),
        EvalType::Null => Some(vec!["null".to_owned()]),
        EvalType::Undefined => Some(vec!["undefined".to_owned()]),
        EvalType::Union(items) => {
            let expanded = items.iter().map(tpl_slot_strings).collect::<Option<Vec<_>>>()?;
            Some(expanded.into_iter().flatten().collect())
        }
        EvalType::Never
        | EvalType::Any
        | EvalType::Unknown
        | EvalType::Unresolved
        | EvalType::Opaque
        | EvalType::Cutoff
        | EvalType::String
        | EvalType::Number
        | EvalType::Symbol
        | EvalType::ObjectKeyword
        | EvalType::Function(_)
        | EvalType::TemplatePattern(_)
        | EvalType::Tuple(_)
        | EvalType::Array(_)
        | EvalType::Map { .. }
        | EvalType::Object(_) => None,
    }
}

fn eval_assignable<'a>(
    lhs: &EvalType<'a>,
    rhs: &EvalType<'a>,
    state: &mut EvalState<'a>,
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
    state: &mut EvalState<'a>,
) -> Extends {
    if let EvalType::Union(lefts) = lhs {
        return assignable_left_union(lefts, rhs, state);
    }
    if let EvalType::Union(rights) = rhs {
        return assignable_right_union(lhs, rights, state);
    }
    if matches!(rhs, EvalType::ObjectKeyword) {
        return assignable_to_object_keyword(lhs);
    }
    if let EvalType::Object(target_obj) = rhs {
        return assignable_to_object(lhs, target_obj, state);
    }
    if let EvalType::Map { key, value } = rhs {
        return assignable_to_map(lhs, key, value, state);
    }
    assignable_scalar_or_composite(lhs, rhs, state)
}

fn assignable_left_union<'a>(
    lefts: &[EvalType<'a>],
    rhs: &EvalType<'a>,
    state: &mut EvalState<'a>,
) -> Extends {
    if lefts.is_empty() {
        return Extends::Always;
    }
    let verdicts: Vec<_> = lefts.iter().map(|l| eval_assignable(l, rhs, state)).collect();
    combine_conjunction(&verdicts)
}

fn assignable_right_union<'a>(
    lhs: &EvalType<'a>,
    rights: &[EvalType<'a>],
    state: &mut EvalState<'a>,
) -> Extends {
    let verdicts: Vec<_> = rights.iter().map(|r| eval_assignable(lhs, r, state)).collect();
    if verdicts.contains(&Extends::Always) {
        Extends::Always
    } else if verdicts.iter().all(|v| *v == Extends::Never) {
        Extends::Never
    } else {
        Extends::Unknown
    }
}

const fn assignable_to_object_keyword(lhs: &EvalType<'_>) -> Extends {
    match lhs {
        EvalType::Object(_)
        | EvalType::Tuple(_)
        | EvalType::Array(_)
        | EvalType::Map { .. }
        | EvalType::Function(_)
        | EvalType::ObjectKeyword => Extends::Always,
        EvalType::Opaque => Extends::Unknown,
        EvalType::Never
        | EvalType::Null
        | EvalType::Undefined
        | EvalType::Any
        | EvalType::Unknown
        | EvalType::Unresolved
        | EvalType::Cutoff
        | EvalType::String
        | EvalType::Number
        | EvalType::Boolean
        | EvalType::Symbol
        | EvalType::StringLit(_)
        | EvalType::NumberLit(..)
        | EvalType::BooleanLit(_)
        | EvalType::TemplatePattern(_)
        | EvalType::Union(_) => Extends::Never,
    }
}

fn assignable_to_object<'a>(
    lhs: &EvalType<'a>,
    target: &EvalObject<'a>,
    state: &mut EvalState<'a>,
) -> Extends {
    if object_is_empty(target) {
        return bool_extends(!matches!(lhs, EvalType::Null | EvalType::Undefined));
    }
    if let [ObjectLayer::IndexSig { key, value }] = target.layers.as_slice() {
        let LazyValue::Ast { body, file, source, env, root_bindings, packages } = value;
        return eval_lazy_sig((*file, source, env.as_ref(), *root_bindings, packages), body, state)
            .map(|v| assignable_to_map(lhs, key, &v, state))
            .unwrap_or(Extends::Unknown);
    }
    let EvalType::Object(src) = lhs else {
        return Extends::Never;
    };
    let checks: Vec<_> = obj_keys(target)
        .into_iter()
        .map(|k| check_object_field_assignable(src, target, &k, state))
        .collect();
    combine_conjunction(&checks)
}

fn check_object_field_assignable<'a>(
    src: &EvalObject<'a>,
    target: &EvalObject<'a>,
    key: &PropKey,
    state: &mut EvalState<'a>,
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
    state: &mut EvalState<'a>,
) -> Extends {
    let any_value = matches!(target_val, EvalType::Any | EvalType::Unknown);
    if let EvalType::Object(obj) = lhs {
        return assignable_obj_to_map(obj, (target_key, target_val), any_value, state);
    }
    if let EvalType::Map { key, value } = lhs {
        return combine_conjunction(&[
            eval_assignable(key, target_key, state),
            eval_assignable(value, target_val, state),
        ]);
    }
    Extends::Never
}

fn assignable_obj_to_map<'a>(
    obj: &EvalObject<'a>,
    (target_key, target_val): (&EvalType<'a>, &EvalType<'a>),
    any_value: bool,
    state: &mut EvalState<'a>,
) -> Extends {
    let keys = obj_keys(obj);
    let key_checks: Vec<_> =
        keys.iter().map(|k| eval_assignable(&prop_key_to_eval(k), target_key, state)).collect();
    let sig_checks: Vec<_> = obj
        .layers
        .iter()
        .filter_map(|layer| {
            index_sig_assignable_to_map(layer, (target_key, target_val), any_value, state)
        })
        .collect();
    let key_verdict = combine_conjunction(&key_checks);
    let sig_verdict = combine_conjunction(&sig_checks);
    if key_verdict != Extends::Always || sig_verdict != Extends::Always || any_value {
        return combine_conjunction(&[key_verdict, sig_verdict]);
    }
    let val_checks: Vec<_> =
        keys.iter().filter_map(|k| check_map_value(obj, k, target_val, state)).collect();
    combine_conjunction(&val_checks)
}

fn index_sig_assignable_to_map<'a>(
    layer: &ObjectLayer<'a>,
    (target_key, target_val): (&EvalType<'a>, &EvalType<'a>),
    any_value: bool,
    state: &mut EvalState<'a>,
) -> Option<Extends> {
    let ObjectLayer::IndexSig { key, value } = layer else {
        return None;
    };
    let key_ok = eval_assignable(key, target_key, state);
    if key_ok != Extends::Always || any_value {
        return Some(key_ok);
    }
    let LazyValue::Ast { body, file, source, env, root_bindings, packages } = value;
    let val = eval_lazy_sig((*file, source, env.as_ref(), *root_bindings, packages), body, state)?;
    Some(eval_assignable(&val, target_val, state))
}

fn check_map_value<'a>(
    obj: &EvalObject<'a>,
    key: &PropKey,
    target_val: &EvalType<'a>,
    state: &mut EvalState<'a>,
) -> Option<Extends> {
    let (v, _) = lookup_object_prop(obj, key, state)?;
    Some(eval_assignable(&v, target_val, state))
}

fn combine_conjunction(verdicts: &[Extends]) -> Extends {
    if verdicts.contains(&Extends::Never) {
        Extends::Never
    } else if verdicts.iter().all(|v| *v == Extends::Always) {
        Extends::Always
    } else {
        Extends::Unknown
    }
}

fn assignable_scalar_or_composite<'a>(
    lhs: &EvalType<'a>,
    rhs: &EvalType<'a>,
    state: &mut EvalState<'a>,
) -> Extends {
    match (lhs, rhs) {
        (
            EvalType::String | EvalType::StringLit(_) | EvalType::TemplatePattern(_),
            EvalType::String,
        )
        | (EvalType::Number | EvalType::NumberLit(..), EvalType::Number)
        | (EvalType::Boolean | EvalType::BooleanLit(_), EvalType::Boolean)
        | (EvalType::Symbol, EvalType::Symbol)
        | (EvalType::Null, EvalType::Null)
        | (EvalType::Undefined, EvalType::Undefined) => Extends::Always,
        (EvalType::StringLit(a), EvalType::StringLit(b)) => bool_extends(a == b),
        (EvalType::StringLit(text), EvalType::TemplatePattern(pat)) => {
            bool_extends(matches_concrete_pattern(text, pat))
        }
        (EvalType::NumberLit(_, a), EvalType::NumberLit(_, b)) => bool_extends(a == b),
        (EvalType::BooleanLit(a), EvalType::BooleanLit(b)) => bool_extends(a == b),
        (EvalType::Array(a), EvalType::Array(b)) => eval_assignable(a, b, state),
        (EvalType::Tuple(elems), EvalType::Array(b)) => {
            let checks: Vec<_> = elems.iter().map(|e| eval_assignable(&e.ty, b, state)).collect();
            combine_conjunction(&checks)
        }
        (EvalType::Tuple(a), EvalType::Tuple(b)) => tuple_assignable(a, b, state),
        (EvalType::TemplatePattern(a), EvalType::TemplatePattern(b)) => bool_extends(a == b),
        _ => Extends::Never,
    }
}

const fn bool_extends(yes: bool) -> Extends {
    if yes { Extends::Always } else { Extends::Never }
}

fn tuple_assignable<'a>(
    lhs: &[EvalTupleElem<'a>],
    rhs: &[EvalTupleElem<'a>],
    state: &mut EvalState<'a>,
) -> Extends {
    if lhs.len() != rhs.len() || lhs.iter().any(|e| e.rest) || rhs.iter().any(|e| e.rest) {
        return Extends::Unknown;
    }
    let checks: Vec<_> =
        lhs.iter().zip(rhs).map(|(a, b)| tuple_pair_assignable(a, b, state)).collect();
    combine_conjunction(&checks)
}

fn tuple_pair_assignable<'a>(
    a: &EvalTupleElem<'a>,
    b: &EvalTupleElem<'a>,
    state: &mut EvalState<'a>,
) -> Extends {
    if a.optional && !b.optional { Extends::Never } else { eval_assignable(&a.ty, &b.ty, state) }
}

fn matches_concrete_pattern(text: &str, pat: &TemplatePattern) -> bool {
    let Some((first, tail_quasis)) = pat.quasis.split_first() else {
        return text.is_empty();
    };
    let Some(rest) = text.strip_prefix(first) else {
        return false;
    };
    pat.holes
        .iter()
        .zip(tail_quasis)
        .try_fold(rest, |cur, (hole, sep)| match_pattern_step(cur, hole, sep))
        .is_some_and(str::is_empty)
}

fn match_pattern_step<'s>(rest: &'s str, hole: &HoleKind, sep: &str) -> Option<&'s str> {
    let chunk_end = find_sep_end(rest, sep)?;
    let chunk = rest.get(..chunk_end).unwrap_or_default();
    hole_matches_str(hole, chunk).then(|| rest.get(chunk_end + sep.len()..).unwrap_or_default())
}

fn find_sep_end(rest: &str, sep: &str) -> Option<usize> {
    if sep.is_empty() { Some(rest.len()) } else { rest.find(sep) }
}

fn hole_matches_str(hole: &HoleKind, chunk: &str) -> bool {
    match hole {
        HoleKind::String | HoleKind::Unknown => true,
        HoleKind::Number => chunk.parse::<f64>().is_ok_and(f64::is_finite),
        HoleKind::Boolean => matches!(chunk, "true" | "false"),
    }
}

fn flatten_eval_union(ty: EvalType<'_>) -> Vec<EvalType<'_>> {
    match ty {
        EvalType::Never => Vec::new(),
        EvalType::Union(items) => items.into_iter().flat_map(flatten_eval_union).collect(),
        other @ (EvalType::Null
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
        | EvalType::StringLit(_)
        | EvalType::NumberLit(..)
        | EvalType::BooleanLit(_)
        | EvalType::TemplatePattern(_)
        | EvalType::Tuple(_)
        | EvalType::Array(_)
        | EvalType::Map { .. }
        | EvalType::Object(_)) => vec![other],
    }
}

fn make_union<'a>(items: Vec<EvalType<'a>>) -> EvalType<'a> {
    let flat: Vec<EvalType<'a>> = items.into_iter().flat_map(flatten_eval_union).collect();
    if flat.is_empty() {
        return EvalType::Never;
    }
    if flat.iter().any(|x| matches!(x, EvalType::Any)) {
        return EvalType::Any;
    }
    let deduped: Vec<EvalType<'a>> = flat
        .into_iter()
        .scan(BTreeSet::new(), |seen, item| {
            let key = eval_key(&item, 0);
            Some(crate::claim(seen, key).then_some(item))
        })
        .flatten()
        .collect();
    match deduped.as_slice() {
        [] => EvalType::Never,
        [one] => one.clone(),
        _ => EvalType::Union(deduped),
    }
}

fn make_intersection(items: Vec<EvalType<'_>>) -> EvalType<'_> {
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
            make_union(lefts.into_iter().map(|l| intersect_two(l, right.clone())).collect())
        }
        (left, EvalType::Union(rights)) => {
            make_union(rights.into_iter().map(|r| intersect_two(left.clone(), r)).collect())
        }
        (EvalType::Object(o), other) if object_is_empty(&o) => intersect_empty_object(other),
        (other, EvalType::Object(o)) if object_is_empty(&o) => intersect_empty_object(other),
        (EvalType::Object(a), EvalType::Object(b)) => {
            EvalType::Object(EvalObject { layers: a.layers.into_iter().chain(b.layers).collect() })
        }
        (left, right) => intersect_scalars(left, right),
    }
}

fn intersect_empty_object(other: EvalType<'_>) -> EvalType<'_> {
    match other {
        EvalType::Null | EvalType::Undefined => EvalType::Never,
        other @ (EvalType::Never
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
        | EvalType::StringLit(_)
        | EvalType::NumberLit(..)
        | EvalType::BooleanLit(_)
        | EvalType::TemplatePattern(_)
        | EvalType::Union(_)
        | EvalType::Tuple(_)
        | EvalType::Array(_)
        | EvalType::Map { .. }
        | EvalType::Object(_)) => other,
    }
}

fn intersect_scalars<'a>(left: EvalType<'a>, right: EvalType<'a>) -> EvalType<'a> {
    match (left, right) {
        (EvalType::String, EvalType::String) => EvalType::String,
        (EvalType::String, s @ (EvalType::StringLit(_) | EvalType::TemplatePattern(_)))
        | (s @ (EvalType::StringLit(_) | EvalType::TemplatePattern(_)), EvalType::String) => s,
        (EvalType::StringLit(a), EvalType::StringLit(b)) if a == b => EvalType::StringLit(a),
        (EvalType::StringLit(s), EvalType::TemplatePattern(p))
        | (EvalType::TemplatePattern(p), EvalType::StringLit(s))
            if matches_concrete_pattern(&s, &p) =>
        {
            EvalType::StringLit(s)
        }
        (EvalType::Number, EvalType::Number) => EvalType::Number,
        (EvalType::Number, n @ EvalType::NumberLit(..))
        | (n @ EvalType::NumberLit(..), EvalType::Number) => n,
        (EvalType::NumberLit(t, a), EvalType::NumberLit(_, b)) if a == b => {
            EvalType::NumberLit(t, a)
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
    state: &mut EvalState<'a>,
) -> Vec<(PropKey, bool, EvalType<'a>)> {
    obj_keys(obj)
        .into_iter()
        .filter_map(|k| lookup_object_prop(obj, &k, state).map(|(v, o)| (k, o, v)))
        .collect()
}

fn object_key_optional(obj: &EvalObject<'_>, key: &str) -> bool {
    obj.layers.iter().any(|layer| layer_key_optional(layer, key))
}

fn layer_key_optional(layer: &ObjectLayer<'_>, key: &str) -> bool {
    match layer {
        ObjectLayer::Literal { fields, index, .. } => {
            index.get(key).and_then(|&i| fields.get(i)).is_some_and(|f| f.optional)
        }
        ObjectLayer::Computed { fields, index } => {
            index.get(key).and_then(|&i| fields.get(i)).is_some_and(|f| f.optional)
        }
        ObjectLayer::Mapped { groups, index, .. } => {
            index.get(key).and_then(|&i| groups.get(i)).is_some_and(|g| g.optional)
        }
        ObjectLayer::IndexSig { .. } => false,
    }
}

fn key_matches_index_sig(prop: &PropKey, sig_key: &EvalType<'_>) -> bool {
    match sig_key {
        EvalType::String => true,
        EvalType::Number => prop.is_numeric,
        EvalType::StringLit(s) => s == &prop.name,
        EvalType::NumberLit(text, _) => prop.is_numeric && text == &prop.name,
        EvalType::TemplatePattern(pat) => matches_concrete_pattern(&prop.name, pat),
        EvalType::Union(arms) => arms.iter().any(|arm| key_matches_index_sig(prop, arm)),
        EvalType::Never
        | EvalType::Null
        | EvalType::Undefined
        | EvalType::Any
        | EvalType::Unknown
        | EvalType::Unresolved
        | EvalType::Opaque
        | EvalType::Cutoff
        | EvalType::Boolean
        | EvalType::Symbol
        | EvalType::ObjectKeyword
        | EvalType::Function(_)
        | EvalType::BooleanLit(_)
        | EvalType::Tuple(_)
        | EvalType::Array(_)
        | EvalType::Map { .. }
        | EvalType::Object(_) => false,
    }
}

fn lookup_object_prop<'a>(
    obj: &EvalObject<'a>,
    key: &PropKey,
    state: &mut EvalState<'a>,
) -> Option<(EvalType<'a>, bool)> {
    let hits: Vec<_> =
        obj.layers.iter().filter_map(|layer| lookup_layer_prop(layer, key, state)).collect();
    if hits.is_empty() {
        return None;
    }
    let all_optional = hits.iter().all(|(_, opt)| *opt);
    let types = hits.into_iter().map(|(ty, _)| ty).collect();
    Some((make_intersection(types), all_optional))
}

fn lookup_layer_prop<'a>(
    layer: &ObjectLayer<'a>,
    key: &PropKey,
    state: &mut EvalState<'a>,
) -> Option<(EvalType<'a>, bool)> {
    match layer {
        ObjectLayer::Literal {
            fields, index, file, source, env, root_bindings, packages, ..
        } => {
            let field = fields.get(*index.get(&key.name)?)?;
            let val = eval_in_layer(
                (*file, source, env.as_ref(), *root_bindings, packages),
                field.body,
                state,
            )?;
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
            root_bindings,
            packages,
            ..
        } => {
            let group = groups.get(*index.get(&key.name)?)?;
            let val = eval_mapped_group(
                (*file, source, env.as_ref(), *root_bindings, packages),
                (param, *body, &group.inputs),
                state,
            )?;
            Some((val, group.optional))
        }
        ObjectLayer::IndexSig { key: sig_key, value } => {
            lookup_index_sig_prop((key, sig_key, value), state)
        }
    }
}

fn lookup_index_sig_prop<'a>(
    (key, sig_key, value): (&PropKey, &EvalType<'a>, &LazyValue<'a>),
    state: &mut EvalState<'a>,
) -> Option<(EvalType<'a>, bool)> {
    if !key_matches_index_sig(key, sig_key) {
        return None;
    }
    let LazyValue::Ast { body, file, source, env, root_bindings, packages } = value;
    Some((
        eval_lazy_sig((*file, source, env.as_ref(), *root_bindings, packages), body, state)?,
        false,
    ))
}

type LayerCtx<'l, 'a> =
    (Option<&'a Path>, &'a str, Option<&'l Arc<EnvFrame<'a>>>, bool, &'l [&'a Path]);

fn eval_in_layer<'a>(
    (file, source, env, root_bindings, packages): LayerCtx<'_, 'a>,
    body: &'a TsType,
    state: &mut EvalState<'a>,
) -> Option<EvalType<'a>> {
    if root_bindings {
        return Some(eval_with_scope(
            (state.root_scope, state.declarations, source, file, true, packages),
            env,
            body,
            state,
        ));
    }
    let declarations = state.declarations?;
    let owned_lookup = TypeLookup::at_file(declarations, file?);
    Some(eval_with_scope(
        (Some(&owned_lookup), Some(declarations), source, file, false, packages),
        env,
        body,
        state,
    ))
}

type WithScopeCtx<'l, 'a> = (
    Option<&'l TypeLookup<'a>>,
    Option<&'a Declarations>,
    &'a str,
    Option<&'a Path>,
    bool,
    &'l [&'a Path],
);

fn eval_with_scope<'a>(
    (type_scope, declarations, source, file, use_root_bindings, packages): WithScopeCtx<'_, 'a>,
    env: Option<&Arc<EnvFrame<'a>>>,
    body: &'a TsType,
    state: &mut EvalState<'a>,
) -> EvalType<'a> {
    let ctx = EvalCtx {
        type_scope,
        declarations,
        source,
        file,
        use_root_bindings,
        packages: packages.to_vec(),
    };
    let env_opt = env.cloned();
    let scope = EvalScope { ctx: &ctx, env: &env_opt, chain: None };
    eval_ts_type(scope, body, state)
}

fn eval_mapped_group<'a>(
    (file, source, env, root_bindings, packages): LayerCtx<'_, 'a>,
    (param, body, inputs): (&str, Option<&'a TsType>, &[EvalType<'a>]),
    state: &mut EvalState<'a>,
) -> Option<EvalType<'a>> {
    let body = body?;
    let vals: Vec<_> = inputs
        .iter()
        .map(|orig_k| {
            let next_env = push_frame(env, vec![(param.to_owned(), orig_k.clone())]);
            eval_in_layer((file, source, Some(&next_env), root_bindings, packages), body, state)
        })
        .collect::<Option<Vec<_>>>()?;
    Some(make_union(vals))
}

fn eval_lazy_sig<'a>(
    (file, source, env, root_bindings, packages): LayerCtx<'_, 'a>,
    body: &'a TsType,
    state: &mut EvalState<'a>,
) -> Option<EvalType<'a>> {
    eval_in_layer((file, source, env, root_bindings, packages), body, state)
}

fn from_argument<'a>(arg: &Argument) -> EvalType<'a> {
    if arg.is_never {
        return EvalType::Never;
    }
    let base = from_value_type(&arg.ty, arg.lattice, arg.is_fn_type);
    with_nullish_type(base, arg.ty.nullish)
}

fn from_value_type<'a>(ty: &ValueType, lattice: TypeCertainty, is_fn: bool) -> EvalType<'a> {
    match &ty.kind {
        ValueKind::String => EvalType::String,
        ValueKind::Number => EvalType::Number,
        ValueKind::Boolean => EvalType::Boolean,
        ValueKind::Union(members) | ValueKind::Alias { members, .. } => from_union_members(members),
        ValueKind::Json(shape) => from_json_shape(shape),
        ValueKind::JsOnly(_) => js_only_eval(is_fn),
        ValueKind::Unknown(text) => from_unknown_text(text, lattice),
    }
}

fn js_only_eval<'a>(is_fn: bool) -> EvalType<'a> {
    if is_fn { EvalType::Function(String::new()) } else { EvalType::Opaque }
}

fn from_unknown_text<'a>(text: &str, lattice: TypeCertainty) -> EvalType<'a> {
    if lattice.is_only_nullish() {
        return EvalType::Never;
    }
    if lattice.has_unresolved {
        return EvalType::Unresolved;
    }
    match text {
        "symbol" => EvalType::Symbol,
        "object" => EvalType::ObjectKeyword,
        "any" => EvalType::Any,
        "unknown" => EvalType::Unknown,
        _ => EvalType::Opaque,
    }
}

fn with_nullish_type(base: EvalType<'_>, nullish: Nullish) -> EvalType<'_> {
    let mut arms = if matches!(base, EvalType::Never) { Vec::new() } else { vec![base] };
    #[expect(clippy::disallowed_methods, reason = "append 0-2 nullish members cleanly")]
    match nullish {
        Nullish::Neither => {}
        Nullish::Null => arms.push(EvalType::Null),
        Nullish::Undefined => arms.push(EvalType::Undefined),
        Nullish::Both => {
            arms.push(EvalType::Null);
            arms.push(EvalType::Undefined);
        }
    }
    make_union(arms)
}

fn from_union_members<'a>(members: &[UnionMember]) -> EvalType<'a> {
    let arms = members.iter().map(union_member_to_eval).collect();
    make_union(arms)
}

fn union_member_to_eval<'a>(member: &UnionMember) -> EvalType<'a> {
    match member {
        UnionMember::StringLiteral { value, .. } => EvalType::StringLit(value.clone()),
        UnionMember::NumberLiteral { text, .. } => {
            let n = text.parse::<f64>().unwrap_or(0.0);
            EvalType::NumberLit(text.clone(), num_key_from_f64(n))
        }
        UnionMember::String => EvalType::String,
        UnionMember::Number => EvalType::Number,
        UnionMember::Boolean => EvalType::Boolean,
    }
}

fn from_json_shape<'a>(shape: &JsonShape) -> EvalType<'a> {
    match shape {
        JsonShape::String => EvalType::String,
        JsonShape::Number => EvalType::Number,
        JsonShape::Boolean => EvalType::Boolean,
        JsonShape::Union { members, .. } => from_union_members(members),
        JsonShape::Array(inner) => EvalType::Array(Box::new(from_json_shape(inner))),
        JsonShape::Tuple(items) => from_json_tuple(items),
        JsonShape::Rest { first, rest } => EvalType::Tuple(vec![
            EvalTupleElem { ty: from_json_shape(first), optional: false, rest: false },
            EvalTupleElem { ty: from_json_shape(rest), optional: false, rest: true },
        ]),
        JsonShape::Object { fields, dropped, .. } => from_json_object(fields, dropped),
        JsonShape::Map(val) => {
            EvalType::Map { key: Box::new(EvalType::String), value: Box::new(from_json_shape(val)) }
        }
        JsonShape::OneOrMany(inner) => {
            let single = from_json_shape(inner);
            let arr = EvalType::Array(Box::new(single.clone()));
            make_union(vec![single, arr])
        }
    }
}

fn from_json_tuple<'a>(items: &[(JsonShape, Presence)]) -> EvalType<'a> {
    let elems = items
        .iter()
        .map(|(s, p)| EvalTupleElem {
            ty: from_json_shape(s),
            optional: *p == Presence::Optional,
            rest: false,
        })
        .collect();
    EvalType::Tuple(elems)
}

fn from_json_object<'a>(fields: &[Field], dropped: &[String]) -> EvalType<'a> {
    let field_items = fields.iter().map(|f| ComputedField {
        key: prop_key_string(f.name.clone()),
        optional: f.presence == Presence::Optional,
        value: from_json_shape(&f.shape),
    });
    let fn_items = dropped.iter().map(|name| ComputedField {
        key: prop_key_string(name.clone()),
        optional: false,
        value: EvalType::Function(String::new()),
    });
    EvalType::Object(object_from_computed(field_items.chain(fn_items).collect()))
}

fn from_type_analysis<'a>(analysis: &TypeAnalysis) -> EvalType<'a> {
    if analysis.is_never {
        return EvalType::Never;
    }
    let base = from_value_type(&analysis.ty, analysis.lattice, analysis.is_fn_type);
    with_nullish_type(base, analysis.ty.nullish)
}

fn to_type_analysis<'a>(
    value: &EvalType<'a>,
    fallback: &str,
    state: &mut EvalState<'a>,
) -> Option<TypeAnalysis> {
    if matches!(value, EvalType::Never) {
        return Some(TypeAnalysis {
            ty: ValueType {
                kind: ValueKind::Unknown("never".to_owned()),
                nullish: Nullish::Neither,
            },
            lattice: TypeCertainty::CONCRETE,
            is_fn_type: false,
            is_never: true,
        });
    }
    let flat = flatten_eval_union(value.clone());
    let (nullish, present) = partition_nullish(flat);
    if present.is_empty() {
        return (nullish != Nullish::Neither).then_some(TypeAnalysis {
            ty: ValueType { kind: ValueKind::Unknown(String::new()), nullish },
            lattice: TypeCertainty::NULLISH,
            is_fn_type: false,
            is_never: false,
        });
    }
    lower_present_eval(&present, nullish, fallback, state)
}

fn partition_nullish(items: Vec<EvalType<'_>>) -> (Nullish, Vec<EvalType<'_>>) {
    let mut nullish = Nullish::Neither;
    let mut present = Vec::new();
    #[expect(clippy::disallowed_methods, reason = "partition nullish arms from present union arms")]
    for item in items {
        match item {
            EvalType::Null => nullish = nullish.union(Nullish::Null),
            EvalType::Undefined => nullish = nullish.union(Nullish::Undefined),
            other @ (EvalType::Never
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
            | EvalType::StringLit(_)
            | EvalType::NumberLit(..)
            | EvalType::BooleanLit(_)
            | EvalType::TemplatePattern(_)
            | EvalType::Union(_)
            | EvalType::Tuple(_)
            | EvalType::Array(_)
            | EvalType::Map { .. }
            | EvalType::Object(_)) => present.push(other),
        }
    }
    (nullish, present)
}

fn lower_present_eval<'a>(
    present: &[EvalType<'a>],
    nullish: Nullish,
    fallback: &str,
    state: &mut EvalState<'a>,
) -> Option<TypeAnalysis> {
    let has_unresolved = present.iter().any(|x| matches!(x, EvalType::Unresolved));
    let has_opaque = present.iter().any(is_eval_opaque);
    let has_concrete =
        present.iter().any(|x| !matches!(x, EvalType::Unresolved) && !is_eval_opaque(x));
    let lattice = TypeCertainty { has_concrete, has_unresolved, has_opaque_or_any: has_opaque };
    if has_unresolved || has_opaque {
        return Some(TypeAnalysis {
            ty: ValueType { kind: ValueKind::Unknown(fallback.to_owned()), nullish },
            lattice,
            is_fn_type: false,
            is_never: false,
        });
    }
    lower_concrete_present(present, nullish, fallback, state)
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
    nullish: Nullish,
    fallback: &str,
    state: &mut EvalState<'a>,
) -> Option<TypeAnalysis> {
    let normalized = collapse_bool_literals(present);
    if let [single] = normalized.as_slice() {
        return lower_single_concrete(single, nullish, fallback, state);
    }
    if let [a, b] = normalized.as_slice()
        && let (Some(sa), Some(sb)) = (eval_to_shape(a, state), eval_to_shape(b, state))
        && let Some(one_or_many) = one_or_many_shape(sa, sb)
    {
        return Some(TypeAnalysis {
            ty: ValueType { kind: ValueKind::Json(one_or_many), nullish },
            lattice: TypeCertainty::CONCRETE,
            is_fn_type: false,
            is_never: false,
        });
    }
    lower_eval_union(&normalized, nullish)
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
    nullish: Nullish,
    fallback: &str,
    state: &mut EvalState<'a>,
) -> Option<TypeAnalysis> {
    let (kind, is_fn_type) = single_concrete_kind(single, fallback, state)?;
    Some(TypeAnalysis {
        ty: ValueType { kind, nullish },
        lattice: TypeCertainty::CONCRETE,
        is_fn_type,
        is_never: false,
    })
}

fn single_concrete_kind<'a>(
    single: &EvalType<'a>,
    fallback: &str,
    state: &mut EvalState<'a>,
) -> Option<(ValueKind, bool)> {
    match single {
        EvalType::String | EvalType::TemplatePattern(_) => Some((ValueKind::String, false)),
        EvalType::Number => Some((ValueKind::Number, false)),
        EvalType::Boolean => Some((ValueKind::Boolean, false)),
        EvalType::StringLit(v) => Some((
            ValueKind::Union(vec![UnionMember::StringLiteral { value: v.clone(), label: None }]),
            false,
        )),
        EvalType::NumberLit(text, _) => Some((
            ValueKind::Union(vec![UnionMember::NumberLiteral { text: text.clone(), label: None }]),
            false,
        )),
        EvalType::Function(text) => Some((
            ValueKind::JsOnly(HostValue {
                kind: HostKind::Function,
                text: if text.is_empty() { fallback.to_owned() } else { text.clone() },
            }),
            true,
        )),
        EvalType::Array(_) | EvalType::Tuple(_) | EvalType::Map { .. } | EvalType::Object(_) => {
            Some((ValueKind::Json(eval_to_shape(single, state)?), false))
        }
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
        | EvalType::BooleanLit(_)
        | EvalType::Union(_) => None,
    }
}

fn lower_eval_union(items: &[EvalType<'_>], nullish: Nullish) -> Option<TypeAnalysis> {
    let members: Vec<UnionMember> = items
        .iter()
        .map(union_member_of)
        .collect::<Option<Vec<_>>>()?
        .into_iter()
        .scan(BTreeSet::new(), |seen, member| {
            Some(crate::claim(seen, member.clone()).then_some(member))
        })
        .flatten()
        .collect();
    (!members.is_empty()).then_some(TypeAnalysis {
        ty: ValueType { kind: ValueKind::Union(members), nullish },
        lattice: TypeCertainty::CONCRETE,
        is_fn_type: false,
        is_never: false,
    })
}

fn union_member_of(item: &EvalType<'_>) -> Option<UnionMember> {
    match item {
        EvalType::StringLit(value) => {
            Some(UnionMember::StringLiteral { value: value.clone(), label: None })
        }
        EvalType::NumberLit(text, _) => {
            Some(UnionMember::NumberLiteral { text: text.clone(), label: None })
        }
        EvalType::String | EvalType::TemplatePattern(_) => Some(UnionMember::String),
        EvalType::Number => Some(UnionMember::Number),
        EvalType::Boolean => Some(UnionMember::Boolean),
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
        | EvalType::BooleanLit(_)
        | EvalType::Union(_)
        | EvalType::Tuple(_)
        | EvalType::Array(_)
        | EvalType::Map { .. }
        | EvalType::Object(_) => None,
    }
}

fn eval_to_shape<'a>(ty: &EvalType<'a>, state: &mut EvalState<'a>) -> Option<JsonShape> {
    match ty {
        EvalType::String | EvalType::TemplatePattern(_) => Some(JsonShape::String),
        EvalType::Number => Some(JsonShape::Number),
        EvalType::Boolean => Some(JsonShape::Boolean),
        EvalType::StringLit(v) => Some(JsonShape::Union {
            name: None,
            members: vec![UnionMember::StringLiteral { value: v.clone(), label: None }],
        }),
        EvalType::NumberLit(text, _) => Some(JsonShape::Union {
            name: None,
            members: vec![UnionMember::NumberLiteral { text: text.clone(), label: None }],
        }),
        EvalType::Array(inner) => Some(JsonShape::Array(Box::new(eval_to_shape(inner, state)?))),
        EvalType::Tuple(elems) => tuple_to_shape(elems, state),
        EvalType::Map { key, value } => map_to_shape(key, value, state),
        EvalType::Object(obj) => object_to_shape(obj, state),
        EvalType::Union(items) => union_to_shape(items, state),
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
        | EvalType::BooleanLit(_) => None,
    }
}

fn map_to_shape<'a>(
    key: &EvalType<'a>,
    value: &EvalType<'a>,
    state: &mut EvalState<'a>,
) -> Option<JsonShape> {
    is_json_map_key(key)
        .then(|| eval_to_shape(value, state))
        .flatten()
        .map(|s| JsonShape::Map(Box::new(s)))
}

fn union_to_shape<'a>(items: &[EvalType<'a>], state: &mut EvalState<'a>) -> Option<JsonShape> {
    let norm = collapse_bool_literals(items);
    if let [a, b] = norm.as_slice()
        && let (Some(sa), Some(sb)) = (eval_to_shape(a, state), eval_to_shape(b, state))
        && let Some(om) = one_or_many_shape(sa, sb)
    {
        return Some(om);
    }
    let analysis = lower_eval_union(&norm, Nullish::Neither)?;
    analysis.ty.kind.into_shape(None)
}

fn is_json_map_key(key: &EvalType<'_>) -> bool {
    match key {
        EvalType::String | EvalType::Number | EvalType::StringLit(_) | EvalType::NumberLit(..) => {
            true
        }
        EvalType::Union(arms) => arms.iter().all(is_json_map_key),
        EvalType::Never
        | EvalType::Null
        | EvalType::Undefined
        | EvalType::Any
        | EvalType::Unknown
        | EvalType::Unresolved
        | EvalType::Opaque
        | EvalType::Cutoff
        | EvalType::Boolean
        | EvalType::Symbol
        | EvalType::ObjectKeyword
        | EvalType::Function(_)
        | EvalType::BooleanLit(_)
        | EvalType::TemplatePattern(_)
        | EvalType::Tuple(_)
        | EvalType::Array(_)
        | EvalType::Map { .. }
        | EvalType::Object(_) => false,
    }
}

fn tuple_to_shape<'a>(elems: &[EvalTupleElem<'a>], state: &mut EvalState<'a>) -> Option<JsonShape> {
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
    state: &mut EvalState<'a>,
) -> Option<(JsonShape, Presence)> {
    if elem.rest || (*seen_opt && !elem.optional) {
        return None;
    }
    *seen_opt |= elem.optional;
    let presence = if elem.optional { Presence::Optional } else { Presence::Required };
    Some((eval_to_shape(&elem.ty, state)?, presence))
}

fn object_to_shape<'a>(obj: &EvalObject<'a>, state: &mut EvalState<'a>) -> Option<JsonShape> {
    if let [ObjectLayer::IndexSig { key, value }] = obj.layers.as_slice()
        && is_json_map_key(key)
    {
        let LazyValue::Ast { body, file, source, env, root_bindings, packages } = value;
        let val =
            eval_lazy_sig((*file, source, env.as_ref(), *root_bindings, packages), body, state)?;
        return Some(JsonShape::Map(Box::new(eval_to_shape(&val, state)?)));
    }
    if contains_index_sig(obj) {
        return None;
    }
    let props = obj_props(obj, state);
    let mut fields = Vec::new();
    let mut dropped = Vec::new();
    for (key, opt, val) in props {
        classify_object_prop((key.name, opt, val), &mut fields, &mut dropped, state)?;
    }
    (!fields.is_empty()).then_some(JsonShape::Object { name: None, fields, dropped })
}

#[expect(
    clippy::disallowed_methods,
    reason = "partition evaluated object fields and dropped functions"
)]
fn classify_object_prop<'a>(
    (name, opt, val): (String, bool, EvalType<'a>),
    fields: &mut Vec<Field>,
    dropped: &mut Vec<String>,
    state: &mut EvalState<'a>,
) -> Option<()> {
    let (nullish, rest) = partition_nullish(flatten_eval_union(val));
    if matches!(rest.as_slice(), [EvalType::Function(_)]) {
        dropped.push(name);
        return Some(());
    }
    let non_null = make_union(rest);
    let shape = eval_to_shape(&non_null, state)?;
    let presence =
        if opt || nullish != Nullish::Neither { Presence::Optional } else { Presence::Required };
    fields.push(Field { name, shape, presence });
    Some(())
}

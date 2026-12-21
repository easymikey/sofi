//! Build literal and mapped layers and evaluate their properties on demand.

use crate::model::eval::expression::eval_ts_type;
use crate::model::eval::index::{IndexKey, index_key};
use crate::model::eval::ir::{
    AstField, EvalObject, EvalType, FieldBody, LayerCtx, LazyValue, MappedGroup, NotLiteralKey,
    ObjectLayer, PropKey, flatten_eval_union, make_union, object_with_index_sig, prop_key_numeric,
    prop_key_string, union_items,
};
use crate::model::eval::template;
use crate::model::eval::{
    BoundParam, EnvFrame, EvalCtx, EvalScope, EvalState, push_frame, span_pair,
};
use crate::model::typescript::unparen;
use oxc_ast::ast::{
    PropertyKey, TSIndexSignature, TSMappedType, TSMappedTypeModifierOperator, TSPropertySignature,
    TSSignature, TSType, TSTypeOperatorOperator,
};
use oxc_ecmascript::PropName as _;
use oxc_span::GetSpan;
use oxc_syntax::number::ToJsString as _;
use std::rc::Rc;

pub(in crate::model::eval) fn eval_members<'ar, 'a>(
    scope: EvalScope<'_, 'ar, 'a>,
    members: &'a [TSSignature<'a>],
    span_id: (u32, u32),
    state: &mut EvalState<'ar, 'a>,
) -> EvalObject<'a> {
    let fields: Vec<_> = members.iter().filter_map(ast_field_from_member).collect();
    let mut signatures = members
        .iter()
        .filter_map(index_signature)
        .map(|index| {
            let key = eval_ts_type(scope, &index.parameter.type_annotation.type_annotation, state);
            let value = LazyValue::new(scope, &index.type_annotation.type_annotation);
            ObjectLayer::IndexSig { key: Box::new(key), value }
        })
        .peekable();
    // Keep an empty literal layer for `{}`, but not alongside index signatures.
    let literal = (!fields.is_empty() || signatures.peek().is_none()).then(|| {
        let index = fields.iter().enumerate().map(|(i, f)| (f.key.name.clone(), i)).collect();
        ObjectLayer::Literal { ctx: LayerCtx::capture(scope, span_id), fields, index }
    });
    EvalObject { name: None, layers: literal.into_iter().chain(signatures).collect() }
}

fn index_signature<'a>(member: &'a TSSignature<'a>) -> Option<&'a TSIndexSignature<'a>> {
    let TSSignature::TSIndexSignature(index) = member else { return None };
    Some(index)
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

pub(in crate::model::eval) fn prop_key(key: &PropertyKey<'_>, computed: bool) -> Option<PropKey> {
    if let PropertyKey::NumericLiteral(n) = key {
        return n.value.is_finite().then(|| prop_key_numeric(n.value.to_js_string()));
    }
    if !computed || matches!(key, PropertyKey::StringLiteral(_)) {
        return key.prop_name().map(|(name, _)| prop_key_string(name.to_owned()));
    }
    None
}

pub(in crate::model::eval) fn eval_mapped<'ar, 'a>(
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
    let homomorphic_source = homomorphic_source(scope, &mapped.constraint, state);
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
    EvalType::Object(object_with_index_sig(key, LazyValue::new(scope, body)))
}

fn homomorphic_source<'ar, 'a>(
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
        .map(|source_key| {
            map_one_key((scope, mapped), (param_name, source_key), homomorphic, state)
        })
        .collect::<Option<Vec<_>>>()
    else {
        return EvalType::Unresolved;
    };
    let groups = group_mapped_entries(entries);
    let index = groups.iter().enumerate().map(|(i, g)| (g.key.name.clone(), i)).collect();
    let layer = ObjectLayer::Mapped {
        ctx: LayerCtx::capture(scope, span_pair(mapped.span)),
        groups,
        index,
        param: param_name,
        body: mapped.type_annotation.as_ref(),
    };
    EvalType::Object(EvalObject { name: None, layers: vec![layer] })
}

enum RemapSlot<'a> {
    Key((PropKey, bool, EvalType<'a>)),
    Skip,
}

fn map_one_key<'ar, 'a>(
    (scope, mapped): (EvalScope<'_, 'ar, 'a>, &'a TSMappedType<'a>),
    (param_name, source_key): (&'a str, EvalType<'a>),
    homomorphic: Option<&EvalObject<'a>>,
    state: &mut EvalState<'ar, 'a>,
) -> Option<Vec<(PropKey, bool, EvalType<'a>)>> {
    let opt = mapped_optional_flag(mapped.optional, &source_key, homomorphic);
    let Some(name_ast) = mapped.name_type.as_ref() else {
        return Some(
            PropKey::try_from(&source_key).map(|k| (k, opt, source_key)).into_iter().collect(),
        );
    };
    let bound = BoundParam { val: source_key.clone(), text: String::new() };
    let inner_env = push_frame(scope.env, vec![(param_name.to_owned(), bound)]);
    let inner_scope = EvalScope { env: Some(&inner_env), ..scope };
    let new_names = eval_ts_type(inner_scope, name_ast, state);
    let slots = union_items(new_names)
        .map(|name_ty| classify_remapped_key(&name_ty, opt, &source_key))
        .collect::<Option<Vec<_>>>()?;
    Some(slots.into_iter().filter_map(remapped_key).collect())
}

fn classify_remapped_key<'a>(
    name_ty: &EvalType<'_>,
    opt: bool,
    source_key: &EvalType<'a>,
) -> Option<RemapSlot<'a>> {
    if matches!(name_ty, EvalType::Unresolved | EvalType::Cutoff) {
        return None;
    }
    match PropKey::try_from(name_ty) {
        Ok(k) => Some(RemapSlot::Key((k, opt, source_key.clone()))),
        Err(NotLiteralKey) => Some(RemapSlot::Skip),
    }
}

fn remapped_key(slot: RemapSlot<'_>) -> Option<(PropKey, bool, EvalType<'_>)> {
    match slot {
        RemapSlot::Key(entry) => Some(entry),
        RemapSlot::Skip => None,
    }
}

fn mapped_optional_flag(
    modifier: Option<TSMappedTypeModifierOperator>,
    source_key: &EvalType<'_>,
    homomorphic: Option<&EvalObject<'_>>,
) -> bool {
    match modifier {
        Some(TSMappedTypeModifierOperator::True | TSMappedTypeModifierOperator::Plus) => true,
        Some(TSMappedTypeModifierOperator::Minus) => false,
        None => homomorphic
            .and_then(|obj| {
                PropKey::try_from(source_key).ok().map(|k| key_is_optional(obj, &k.name))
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

pub(in crate::model::eval) fn keys(obj: &EvalObject<'_>) -> Vec<PropKey> {
    obj.layers
        .iter()
        .flat_map(layer_keys)
        .scan(crate::Seen::default(), |seen, key| {
            Some(seen.record(key.name.clone()).then_some(key))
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

pub(in crate::model::eval) fn has_index_signature(obj: &EvalObject<'_>) -> bool {
    obj.layers.iter().any(|layer| matches!(layer, ObjectLayer::IndexSig { .. }))
}

pub(in crate::model::eval) fn properties<'a>(
    obj: &EvalObject<'a>,
    state: &mut EvalState<'_, 'a>,
) -> Vec<(PropKey, bool, EvalType<'a>)> {
    keys(obj)
        .into_iter()
        .filter_map(|key| lookup(obj, &key, state).map(|(value, optional)| (key, optional, value)))
        .collect()
}

fn key_is_optional(obj: &EvalObject<'_>, key: &str) -> bool {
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

fn matches_index_signature(prop: &PropKey, sig_key: &EvalType<'_>) -> bool {
    match index_key(sig_key) {
        IndexKey::String(None) => true,
        IndexKey::Number(None) => prop.is_numeric,
        IndexKey::String(Some(value)) => !prop.is_numeric && prop.name == value,
        IndexKey::Number(Some(text)) => prop.is_numeric && prop.name == text,
        IndexKey::Pattern(pat) => !prop.is_numeric && template::matches(&prop.name, pat),
        IndexKey::Union(items) => items.iter().any(|a| matches_index_signature(prop, a)),
        IndexKey::Unsupported => false,
    }
}

pub(in crate::model::eval) fn lookup<'a>(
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
        .find_map(|layer| lookup_in_layer(layer, key, state))
}

fn lookup_in_layer<'a>(
    layer: &ObjectLayer<'a>,
    key: &PropKey,
    state: &mut EvalState<'_, 'a>,
) -> Option<(EvalType<'a>, bool)> {
    match layer {
        ObjectLayer::Literal { fields, index, ctx } => {
            let field = fields.get(*index.get(&key.name)?)?;
            let val = eval_field_body(field.body, ctx, state);
            Some((val, field.optional))
        }
        ObjectLayer::Computed { fields, index } => {
            let field = fields.get(*index.get(&key.name)?)?;
            Some((field.value.clone(), field.optional))
        }
        ObjectLayer::Mapped { groups, index, param, body, ctx } => {
            let group = groups.get(*index.get(&key.name)?)?;
            let val =
                eval_mapped_group(ctx, MappedValue { param, body: (*body)? }, &group.inputs, state);
            Some((val, group.optional))
        }
        ObjectLayer::IndexSig { key: sig_key, value } => {
            matches_index_signature(key, sig_key).then(|| (value.eval(state), false))
        }
    }
}

#[derive(Clone, Copy)]
struct MappedValue<'m, 'a> {
    param: &'m str,
    body: &'a TSType<'a>,
}

fn eval_mapped_group<'a>(
    ctx: &LayerCtx<'a>,
    mapped: MappedValue<'_, 'a>,
    inputs: &[EvalType<'a>],
    state: &mut EvalState<'_, 'a>,
) -> EvalType<'a> {
    let vals = inputs.iter().map(|source_key| {
        let bound = BoundParam { val: source_key.clone(), text: String::new() };
        let next_env = push_frame(ctx.env.as_ref(), vec![(mapped.param.to_owned(), bound)]);
        eval_in_layer(ctx, Some(&next_env), mapped.body, state)
    });
    make_union(vals)
}

fn eval_field_body<'a>(
    body: FieldBody<'a>,
    ctx: &LayerCtx<'a>,
    state: &mut EvalState<'_, 'a>,
) -> EvalType<'a> {
    match body {
        FieldBody::Type(ty) => eval_in_layer(ctx, ctx.env.as_ref(), ty, state),
        FieldBody::Method => EvalType::Function(String::new()),
    }
}

fn eval_in_layer<'a>(
    layer: &LayerCtx<'a>,
    env: Option<&Rc<EnvFrame<'a>>>,
    body: &'a TSType<'a>,
    state: &mut EvalState<'_, 'a>,
) -> EvalType<'a> {
    let ctx = EvalCtx {
        arena: state.arena,
        declarations: state.declarations,
        source: layer.source,
        file: layer.file,
        packages: layer.packages.clone(),
        ..EvalCtx::default()
    };
    let scope = EvalScope { ctx: &ctx, env, chain: layer.chain.as_ref() };
    eval_ts_type(scope, body, state)
}

impl<'a> LazyValue<'a> {
    pub(in crate::model::eval) fn new(scope: EvalScope<'_, '_, 'a>, body: &'a TSType<'a>) -> Self {
        Self { ctx: LayerCtx::capture(scope, span_pair(body.span())), body }
    }

    pub(in crate::model::eval) fn eval(&self, state: &mut EvalState<'_, 'a>) -> EvalType<'a> {
        eval_in_layer(&self.ctx, self.ctx.env.as_ref(), self.body, state)
    }
}

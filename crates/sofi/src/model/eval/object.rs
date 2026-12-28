//! Build literal and mapped layers and evaluate their properties on demand.

use std::rc::Rc;

use oxc_ast::ast::{
    PropertyKey, TSIndexSignature, TSMappedType, TSMappedTypeModifierOperator, TSPropertySignature,
    TSSignature, TSType, TSTypeOperatorOperator,
};
use oxc_ecmascript::PropName as _;
use oxc_span::GetSpan;
use sofi_codegen::ir::Presence;

use crate::model::{
    eval::{
        BoundParam, EnvFrame, EvalCtx, EvalScope, EvalState,
        expression::eval_ts_type,
        index::{IndexKey, index_key},
        ir::{
            AstField, EvalObject, EvalType, FieldBody, LayerCtx, LazyValue, MappedGroup,
            NotLiteralKey, NumKey, ObjectLayer, PropKey, flatten_eval_union, make_union,
            object_with_index_sig, union_items,
        },
        push_frame, span_pair, template,
    },
    typescript::unparen,
};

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
        let index =
            fields.iter().enumerate().map(|(i, f)| (f.key.name().into_owned(), i)).collect();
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
            Some(AstField { key, presence: Presence::Required, body: FieldBody::Method })
        }
        TSSignature::TSIndexSignature(_)
        | TSSignature::TSCallSignatureDeclaration(_)
        | TSSignature::TSConstructSignatureDeclaration(_) => None,
    }
}

fn ast_prop_sig<'a>(prop: &'a TSPropertySignature<'a>) -> Option<AstField<'a>> {
    let key = prop_key(&prop.key, prop.computed)?;
    let body = &prop.type_annotation.as_ref()?.type_annotation;
    let presence = if prop.optional { Presence::Optional } else { Presence::Required };
    Some(AstField { key, presence, body: FieldBody::Type(body) })
}

pub(in crate::model::eval) fn prop_key(key: &PropertyKey<'_>, computed: bool) -> Option<PropKey> {
    if let PropertyKey::NumericLiteral(n) = key {
        return NumKey::new(n.value).map(PropKey::Number);
    }
    if !computed || matches!(key, PropertyKey::StringLiteral(_)) {
        return key.prop_name().map(|(name, _)| PropKey::String(name.to_owned()));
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
    let index = groups.iter().enumerate().map(|(i, g)| (g.key.name().into_owned(), i)).collect();
    let layer = ObjectLayer::Mapped {
        ctx: LayerCtx::capture(scope, span_pair(mapped.span)),
        groups,
        index,
        param: param_name,
        body: mapped.type_annotation.as_ref(),
    };
    EvalType::Object(EvalObject { name: None, layers: vec![layer] })
}

struct MappedEntry<'a> {
    key: PropKey,
    presence: Presence,
    input: EvalType<'a>,
}

enum RemapSlot<'a> {
    Key(MappedEntry<'a>),
    Skip,
}

fn map_one_key<'ar, 'a>(
    (scope, mapped): (EvalScope<'_, 'ar, 'a>, &'a TSMappedType<'a>),
    (param_name, source_key): (&'a str, EvalType<'a>),
    homomorphic: Option<&EvalObject<'a>>,
    state: &mut EvalState<'ar, 'a>,
) -> Option<Vec<MappedEntry<'a>>> {
    let presence = mapped_presence(mapped.optional, &source_key, homomorphic);
    let Some(name_ast) = mapped.name_type.as_ref() else {
        return Some(
            PropKey::try_from(&source_key)
                .map(|key| MappedEntry { key, presence, input: source_key })
                .into_iter()
                .collect(),
        );
    };
    let bound = BoundParam { val: source_key.clone(), text: String::new() };
    let inner_env = push_frame(scope.env, vec![(param_name.to_owned(), bound)]);
    let inner_scope = EvalScope { env: Some(&inner_env), ..scope };
    let new_names = eval_ts_type(inner_scope, name_ast, state);
    let slots = union_items(new_names)
        .map(|name_ty| classify_remapped_key(&name_ty, presence, &source_key))
        .collect::<Option<Vec<_>>>()?;
    Some(slots.into_iter().filter_map(remapped_key).collect())
}

fn classify_remapped_key<'a>(
    name_ty: &EvalType<'_>,
    presence: Presence,
    source_key: &EvalType<'a>,
) -> Option<RemapSlot<'a>> {
    if matches!(name_ty, EvalType::Unresolved | EvalType::Cutoff) {
        return None;
    }
    match PropKey::try_from(name_ty) {
        Ok(key) => Some(RemapSlot::Key(MappedEntry { key, presence, input: source_key.clone() })),
        Err(NotLiteralKey) => Some(RemapSlot::Skip),
    }
}

fn remapped_key(slot: RemapSlot<'_>) -> Option<MappedEntry<'_>> {
    match slot {
        RemapSlot::Key(entry) => Some(entry),
        RemapSlot::Skip => None,
    }
}

fn mapped_presence(
    modifier: Option<TSMappedTypeModifierOperator>,
    source_key: &EvalType<'_>,
    homomorphic: Option<&EvalObject<'_>>,
) -> Presence {
    match modifier {
        Some(TSMappedTypeModifierOperator::True | TSMappedTypeModifierOperator::Plus) => {
            Presence::Optional
        }
        Some(TSMappedTypeModifierOperator::Minus) => Presence::Required,
        None => homomorphic
            .and_then(|obj| {
                PropKey::try_from(source_key).ok().map(|k| key_presence(obj, k.name().as_ref()))
            })
            .unwrap_or(Presence::Required),
    }
}

fn group_mapped_entries(entries: Vec<Vec<MappedEntry<'_>>>) -> Vec<MappedGroup<'_>> {
    // Keep source order within collisions, then restore the first occurrence of each key.
    let mut entries: Vec<_> = entries.into_iter().flatten().enumerate().collect();
    entries.sort_by(|(_, a), (_, b)| a.key.name().cmp(&b.key.name()));
    let mut entries = entries.into_iter();
    let mut groups: Vec<_> = core::iter::from_fn(|| next_mapped_group(&mut entries)).collect();

    groups.sort_unstable_by_key(|(position, _)| *position);
    groups.into_iter().map(|(_, group)| group).collect()
}

fn next_mapped_group<'a>(
    entries: &mut std::vec::IntoIter<(usize, MappedEntry<'a>)>,
) -> Option<(usize, MappedGroup<'a>)> {
    let chunk =
        entries.as_slice().chunk_by(|(_, a), (_, b)| a.key.name() == b.key.name()).next()?;
    let presence = if chunk.iter().any(|(_, entry)| entry.presence == Presence::Optional) {
        Presence::Optional
    } else {
        Presence::Required
    };
    let count = chunk.len();
    let mut group = entries.by_ref().take(count);
    let (position, first) = group.next()?;
    let inputs = core::iter::once(first.input).chain(group.map(|(_, entry)| entry.input)).collect();
    Some((position, MappedGroup { key: first.key, presence, inputs }))
}

pub(in crate::model::eval) fn keys(obj: &EvalObject<'_>) -> Vec<PropKey> {
    obj.layers
        .iter()
        .flat_map(layer_keys)
        .scan(crate::Seen::default(), |seen, key| {
            Some(crate::record(seen, key.name().into_owned()).then_some(key))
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

#[derive(Debug)]
pub(in crate::model::eval) struct ObjectProperty<'a> {
    pub(in crate::model::eval) key: PropKey,
    pub(in crate::model::eval) presence: Presence,
    pub(in crate::model::eval) value: EvalType<'a>,
}

#[derive(Debug)]
pub(in crate::model::eval) struct FoundField<'a> {
    pub(in crate::model::eval) value: EvalType<'a>,
    pub(in crate::model::eval) presence: Presence,
}

pub(in crate::model::eval) fn properties<'a>(
    obj: &EvalObject<'a>,
    state: &mut EvalState<'_, 'a>,
) -> Vec<ObjectProperty<'a>> {
    keys(obj)
        .into_iter()
        .filter_map(|key| {
            lookup(obj, &key, state).map(|found| ObjectProperty {
                key,
                presence: found.presence,
                value: found.value,
            })
        })
        .collect()
}

fn key_presence(obj: &EvalObject<'_>, key: &str) -> Presence {
    obj.layers
        .iter()
        .rev()
        .find_map(|layer| layer_key_presence(layer, key))
        .unwrap_or(Presence::Required)
}

fn layer_key_presence(layer: &ObjectLayer<'_>, key: &str) -> Option<Presence> {
    match layer {
        ObjectLayer::Literal { fields, index, .. } => Some(fields.get(*index.get(key)?)?.presence),
        ObjectLayer::Computed { fields, index } => Some(fields.get(*index.get(key)?)?.presence),
        ObjectLayer::Mapped { groups, index, .. } => Some(groups.get(*index.get(key)?)?.presence),
        ObjectLayer::IndexSig { .. } => None,
    }
}

fn matches_index_signature(prop: &PropKey, sig_key: &EvalType<'_>) -> bool {
    match index_key(sig_key) {
        IndexKey::String(None) => true,
        IndexKey::Number(None) => matches!(prop, PropKey::Number(_)),
        IndexKey::String(Some(value)) => matches!(prop, PropKey::String(name) if name == value),
        IndexKey::Number(Some(sig_num)) => {
            matches!(prop, PropKey::Number(prop_num) if *prop_num == sig_num)
        }
        IndexKey::Pattern(pat) => {
            matches!(prop, PropKey::String(name) if template::matches(name, pat))
        }
        IndexKey::Union(items) => items.iter().any(|a| matches_index_signature(prop, a)),
        IndexKey::Unsupported => false,
    }
}

pub(in crate::model::eval) fn lookup<'a>(
    obj: &EvalObject<'a>,
    key: &PropKey,
    state: &mut EvalState<'_, 'a>,
) -> Option<FoundField<'a>> {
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
) -> Option<FoundField<'a>> {
    match layer {
        ObjectLayer::Literal { fields, index, ctx } => {
            let field = fields.get(*index.get(key.name().as_ref())?)?;
            let value = eval_field_body(field.body, ctx, state);
            Some(FoundField { value, presence: field.presence })
        }
        ObjectLayer::Computed { fields, index } => {
            let field = fields.get(*index.get(key.name().as_ref())?)?;
            Some(FoundField { value: field.value.clone(), presence: field.presence })
        }
        ObjectLayer::Mapped { groups, index, param, body, ctx } => {
            let group = groups.get(*index.get(key.name().as_ref())?)?;
            let value =
                eval_mapped_group(ctx, MappedValue { param, body: (*body)? }, &group.inputs, state);
            Some(FoundField { value, presence: group.presence })
        }
        ObjectLayer::IndexSig { key: sig_key, value } => matches_index_signature(key, sig_key)
            .then(|| FoundField { value: value.eval(state), presence: Presence::Required }),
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
        allocator: Some(state.allocator),
        arena: state.arena,
        lookup: layer.lookup,
        source: layer.source,
        file: layer.file,
        packages: layer.packages.clone(),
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

//! Indexed access and `keyof` across objects, arrays, tuples and unions.

use std::collections::BTreeSet;

use oxc_ast::ast::{TSIndexedAccessType, TSTypeOperator, TSTypeOperatorOperator};
use oxc_ecmascript::ToUint32 as _;
use sofi_codegen::ir::Presence;

use crate::model::eval::{
    EvalScope, EvalState, env_lookup,
    expression::eval_ts_type,
    ir::{
        EvalObject, EvalTupleElem, EvalType, NumKey, ObjectLayer, PropKey, TupleKind, eval_key,
        make_union, number_literal, union_items,
    },
    object, record_cutoff,
    references::bare_ident_ref,
    template::TemplatePattern,
    tick_state,
};

pub(in crate::model::eval) fn eval_indexed_access<'ar, 'a>(
    scope: EvalScope<'_, 'ar, 'a>,
    access: &'a TSIndexedAccessType<'a>,
    state: &mut EvalState<'ar, 'a>,
) -> EvalType<'a> {
    // In a mapped T[K], every key reads the same bound T.
    let bound = bare_ident_ref(&access.object_type).and_then(|name| env_lookup(scope.env, name));
    let evaluated;
    let obj = match bound {
        Some(_) if !tick_state(state) => return record_cutoff(state),
        Some(param) => &param.val,
        None => {
            evaluated = eval_ts_type(scope, &access.object_type, state);
            &evaluated
        }
    };
    let idx = eval_ts_type(scope, &access.index_type, state);
    index_type(obj, &idx, state)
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
    match (obj, idx) {
        (EvalType::Never, _) | (_, EvalType::Never) => EvalType::Never,
        (EvalType::Cutoff, _) | (_, EvalType::Cutoff) => EvalType::Cutoff,
        (EvalType::Unresolved, _) | (_, EvalType::Unresolved) => EvalType::Unresolved,
        (EvalType::Any, _) | (_, EvalType::Any) => EvalType::Any,
        (object, index) => index_concrete(object, index, state),
    }
}

fn index_concrete<'a>(
    obj: &EvalType<'a>,
    idx: &EvalType<'a>,
    state: &mut EvalState<'_, 'a>,
) -> EvalType<'a> {
    if let EvalType::Tuple(elems) = obj {
        index_tuple(elems, idx)
    } else if let EvalType::Array(inner) = obj {
        index_array(inner, idx)
    } else if let EvalType::Object(o) = obj {
        index_object(o, idx, state)
    } else {
        EvalType::Unresolved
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
    if let EvalType::NumberLit { key, .. } = idx {
        index_tuple_lit(elems, key.as_f64())
    } else if matches!(idx, EvalType::Number) {
        index_tuple_by_number(elems)
    } else if matches!(idx, EvalType::StringLit { value, .. } if value == "length") {
        tuple_length_type(elems)
    } else {
        EvalType::Unresolved
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BroadIndexScope {
    AllKeys,
    NumericOnly,
}

const fn broad_index_scope(idx: &EvalType<'_>) -> Option<BroadIndexScope> {
    if matches!(idx, EvalType::Number) {
        Some(BroadIndexScope::NumericOnly)
    } else if matches!(idx, EvalType::String) {
        Some(BroadIndexScope::AllKeys)
    } else {
        None
    }
}

fn index_object<'a>(
    obj: &EvalObject<'a>,
    idx: &EvalType<'a>,
    state: &mut EvalState<'_, 'a>,
) -> EvalType<'a> {
    if let Some(scope) = broad_index_scope(idx) {
        return index_object_broad(obj, scope, state);
    }
    PropKey::try_from(idx)
        .map(|prop| index_object_key(obj, &prop, state))
        .unwrap_or(EvalType::Unresolved)
}

pub(in crate::model::eval) fn index_tuple_by_number<'a>(
    elems: &[EvalTupleElem<'a>],
) -> EvalType<'a> {
    let arms = elems.iter().map(tuple_elem_value);
    make_union(arms)
}

fn tuple_elem_value<'a>(elem: &EvalTupleElem<'a>) -> EvalType<'a> {
    if elem.kind == TupleKind::Fixed(Presence::Optional) {
        make_union([elem.ty.clone(), EvalType::Undefined])
    } else {
        elem.ty.clone()
    }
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
        && elem.kind != TupleKind::Rest
    {
        return tuple_elem_value(elem);
    }
    match elems.last() {
        Some(EvalTupleElem { kind: TupleKind::Rest, ty }) => ty.clone(),
        Some(_) | None => EvalType::Unresolved,
    }
}

fn tuple_length_type<'a>(elems: &[EvalTupleElem<'a>]) -> EvalType<'a> {
    if elems.iter().any(|e| e.kind != TupleKind::Fixed(Presence::Required)) {
        return EvalType::Number;
    }
    i32::try_from(elems.len()).ok().map(f64::from).map(number_literal).unwrap_or(EvalType::Number)
}

pub(in crate::model::eval) fn index_by_key<'a>(
    obj: &EvalType<'a>,
    key: &PropKey,
    state: &mut EvalState<'_, 'a>,
) -> EvalType<'a> {
    index_type(obj, &EvalType::from(key), state)
}

fn optionalize(found: object::FoundField<'_>) -> EvalType<'_> {
    match found.presence {
        Presence::Optional => make_union([found.value, EvalType::Undefined]),
        Presence::Required => found.value,
    }
}

fn index_object_key<'a>(
    obj: &EvalObject<'a>,
    key: &PropKey,
    state: &mut EvalState<'_, 'a>,
) -> EvalType<'a> {
    object::lookup(obj, key, state).map(optionalize).unwrap_or(EvalType::Unresolved)
}

fn index_object_broad<'a>(
    obj: &EvalObject<'a>,
    scope: BroadIndexScope,
    state: &mut EvalState<'_, 'a>,
) -> EvalType<'a> {
    let values: Vec<_> = object::keys(obj)
        .into_iter()
        .filter(|k| scope == BroadIndexScope::AllKeys || matches!(k, PropKey::Number(_)))
        .filter_map(|k| object::lookup(obj, &k, state))
        .map(optionalize)
        .collect();
    let sig_values =
        obj.layers.iter().filter_map(|layer| index_sig_broad_value(layer, scope, state));
    make_union(values.into_iter().chain(sig_values))
}

fn index_sig_broad_value<'a>(
    layer: &ObjectLayer<'a>,
    scope: BroadIndexScope,
    state: &mut EvalState<'_, 'a>,
) -> Option<EvalType<'a>> {
    let ObjectLayer::IndexSig { key, value } = layer else {
        return None;
    };
    if !sig_key_matches_broad(key, scope) {
        return None;
    }
    Some(value.eval(state))
}

pub(in crate::model::eval) enum IndexKey<'s, 'a> {
    String(Option<&'s str>),
    Number(Option<NumKey>),
    Pattern(&'s TemplatePattern),
    Union(&'s [EvalType<'a>]),
    Unsupported,
}

pub(in crate::model::eval) fn index_key<'s, 'a>(ty: &'s EvalType<'a>) -> IndexKey<'s, 'a> {
    match ty {
        EvalType::String => IndexKey::String(None),
        EvalType::Number => IndexKey::Number(None),
        EvalType::StringLit { value, .. } => IndexKey::String(Some(value)),
        EvalType::NumberLit { key, .. } => IndexKey::Number(Some(*key)),
        EvalType::TemplatePattern(pattern) => IndexKey::Pattern(pattern),
        EvalType::Union(arms) => IndexKey::Union(&arms.items),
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
        | EvalType::Function(..)
        | EvalType::Host(..)
        | EvalType::BooleanLit(..)
        | EvalType::Tuple(..)
        | EvalType::Array(..)
        | EvalType::Object(..) => IndexKey::Unsupported,
    }
}

fn sig_key_matches_broad(sig_key: &EvalType<'_>, scope: BroadIndexScope) -> bool {
    match index_key(sig_key) {
        IndexKey::String(None) => true,
        IndexKey::Number(_) => scope == BroadIndexScope::NumericOnly,
        IndexKey::String(Some(_)) | IndexKey::Pattern(_) => scope == BroadIndexScope::AllKeys,
        IndexKey::Union(items) => items.iter().any(|arm| sig_key_matches_broad(arm, scope)),
        IndexKey::Unsupported => false,
    }
}

pub(in crate::model::eval) fn eval_operator<'ar, 'a>(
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
    match ty {
        EvalType::Object(obj) => keyof_object(obj),
        EvalType::Union(arms) => keyof_union(&arms.items, state),
        EvalType::Any => make_union([EvalType::String, EvalType::Number, EvalType::Symbol]),
        EvalType::Never => EvalType::Unknown,
        EvalType::Unresolved => EvalType::Unresolved,
        EvalType::Cutoff => EvalType::Cutoff,
        EvalType::String
        | EvalType::Number
        | EvalType::Symbol
        | EvalType::Unknown
        | EvalType::Opaque
        | EvalType::Null
        | EvalType::Undefined
        | EvalType::Boolean
        | EvalType::ObjectKeyword
        | EvalType::Function(..)
        | EvalType::Host(..)
        | EvalType::StringLit { .. }
        | EvalType::NumberLit { .. }
        | EvalType::BooleanLit(..)
        | EvalType::TemplatePattern(..)
        | EvalType::Tuple(..)
        | EvalType::Array(..) => EvalType::Opaque,
    }
}

fn keyof_object<'a>(obj: &EvalObject<'a>) -> EvalType<'a> {
    if let [ObjectLayer::IndexSig { key, .. }] = obj.layers.as_slice()
        && !matches!(&**key, EvalType::String | EvalType::Number)
    {
        return (**key).clone();
    }
    if has_index_sig(obj, BroadIndexScope::AllKeys) {
        return make_union([EvalType::String, EvalType::Number]);
    }
    let keys = object::keys(obj);
    if keys.is_empty() && has_index_sig(obj, BroadIndexScope::NumericOnly) {
        return EvalType::Number;
    }
    make_union(keys.iter().map(EvalType::from))
}

fn has_index_sig(obj: &EvalObject<'_>, scope: BroadIndexScope) -> bool {
    obj.layers.iter().any(|layer| layer_has_index_sig(layer, scope))
}

fn layer_has_index_sig(layer: &ObjectLayer<'_>, scope: BroadIndexScope) -> bool {
    let ObjectLayer::IndexSig { key, .. } = layer else {
        return false;
    };
    match scope {
        BroadIndexScope::NumericOnly => matches!(&**key, EvalType::Number),
        BroadIndexScope::AllKeys => !matches!(&**key, EvalType::Number),
    }
}

fn keyof_union<'a>(arms: &[EvalType<'a>], state: &mut EvalState<'_, 'a>) -> EvalType<'a> {
    let Some((head, tail)) = arms.split_first() else { return EvalType::Never };
    let first = keyof_type(head, state);
    let sets: Option<Vec<BTreeSet<String>>> = tail
        .iter()
        .map(|arm| union_items(keyof_type(arm, state)).map(|key| eval_key(&key)).collect())
        .collect();
    let Some(sets) = sets else { return record_cutoff(state) };
    make_union(union_items(first).map(|key| common_key(key, &sets, state)))
}

fn common_key<'a>(
    key: EvalType<'a>,
    sets: &[BTreeSet<String>],
    state: &mut EvalState<'_, 'a>,
) -> EvalType<'a> {
    let Some(id) = eval_key(&key) else { return record_cutoff(state) };
    if sets.iter().all(|set| set.contains(&id)) { key } else { EvalType::Never }
}

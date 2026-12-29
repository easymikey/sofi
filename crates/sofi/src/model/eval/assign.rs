//! Three-valued structural assignability for `extends` and utility types.

use sofi_codegen::ir::Presence;

use crate::model::eval::{
    EvalState,
    ir::{EvalObject, EvalTupleElem, EvalType, ObjectLayer, PropKey, TupleKind, object_is_empty},
    object, template, tick_state,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::model::eval) enum Extends {
    Always,
    Never,
    Unknown,
}

pub(in crate::model::eval) fn eval_assignable<'a>(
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
    if matches!(
        lhs,
        EvalType::Object(_)
            | EvalType::Tuple(_)
            | EvalType::Array(_)
            | EvalType::Function(_)
            | EvalType::Host(..)
            | EvalType::ObjectKeyword
    ) {
        Extends::Always
    } else if matches!(lhs, EvalType::Opaque) {
        Extends::Unknown
    } else {
        Extends::Never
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
    let checks = object::keys(target)
        .into_iter()
        .map(|k| check_object_field_assignable(src, target, &k, state));
    combine_conjunction(checks)
}

fn check_object_field_assignable<'a>(
    src: &EvalObject<'a>,
    target: &EvalObject<'a>,
    key: &PropKey,
    state: &mut EvalState<'_, 'a>,
) -> Extends {
    let Some(target_field) = object::lookup(target, key, state) else {
        return Extends::Unknown;
    };
    let Some(src_field) = object::lookup(src, key, state) else {
        return bool_extends(target_field.presence == Presence::Optional);
    };
    if src_field.presence == Presence::Optional && target_field.presence == Presence::Required {
        return Extends::Never;
    }
    eval_assignable(&src_field.value, &target_field.value, state)
}

#[derive(Clone, Copy)]
enum MapValueTarget<'t, 'a> {
    Unconstrained,
    Typed(&'t EvalType<'a>),
}

fn assignable_to_map<'a>(
    lhs: &EvalType<'a>,
    target_key: &EvalType<'a>,
    target_val: &EvalType<'a>,
    state: &mut EvalState<'_, 'a>,
) -> Extends {
    let value_target = if matches!(target_val, EvalType::Any | EvalType::Unknown) {
        MapValueTarget::Unconstrained
    } else {
        MapValueTarget::Typed(target_val)
    };
    if let EvalType::Object(obj) = lhs {
        return assignable_obj_to_map(obj, target_key, value_target, state);
    }
    Extends::Never
}

fn assignable_obj_to_map<'a>(
    obj: &EvalObject<'a>,
    target_key: &EvalType<'a>,
    target_val: MapValueTarget<'_, 'a>,
    state: &mut EvalState<'_, 'a>,
) -> Extends {
    let keys = object::keys(obj);
    let key_checks = combine_conjunction(
        keys.iter().map(|k| eval_assignable(&EvalType::from(k), target_key, state)),
    );
    if key_checks == Extends::Never {
        return Extends::Never;
    }
    let sig_checks = obj
        .layers
        .iter()
        .filter_map(|layer| index_sig_assignable_to_map(layer, target_key, target_val, state));
    let verdict = combine_conjunction(core::iter::once(key_checks).chain(sig_checks));
    let MapValueTarget::Typed(target_ty) = target_val else {
        return verdict;
    };
    if verdict == Extends::Never {
        return verdict;
    }
    combine_conjunction(
        core::iter::once(verdict)
            .chain(keys.iter().map(|k| check_map_value(obj, k, target_ty, state))),
    )
}

fn index_sig_assignable_to_map<'a>(
    layer: &ObjectLayer<'a>,
    target_key: &EvalType<'a>,
    target_val: MapValueTarget<'_, 'a>,
    state: &mut EvalState<'_, 'a>,
) -> Option<Extends> {
    let ObjectLayer::IndexSig { key, value } = layer else {
        return None;
    };
    let key_ok = eval_assignable(key, target_key, state);
    let MapValueTarget::Typed(target_ty) = target_val else {
        return Some(key_ok);
    };
    if key_ok == Extends::Never {
        return Some(key_ok);
    }
    let val_ty = value.eval(state);
    Some(combine_conjunction([key_ok, eval_assignable(&val_ty, target_ty, state)]))
}

fn check_map_value<'a>(
    obj: &EvalObject<'a>,
    k: &PropKey,
    target_val: &EvalType<'a>,
    state: &mut EvalState<'_, 'a>,
) -> Extends {
    object::lookup(obj, k, state)
        .map(|found| eval_assignable(&found.value, target_val, state))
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
            bool_extends(template::matches(value, pat))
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

pub(in crate::model::eval) const fn bool_extends(ok: bool) -> Extends {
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
    match (a.kind, b.kind) {
        (TupleKind::Fixed(Presence::Optional), TupleKind::Fixed(Presence::Required))
        | (TupleKind::Rest, TupleKind::Fixed(_))
        | (TupleKind::Fixed(_), TupleKind::Rest) => Extends::Never,
        (TupleKind::Fixed(_), TupleKind::Fixed(_)) | (TupleKind::Rest, TupleKind::Rest) => {
            eval_assignable(&a.ty, &b.ty, state)
        }
    }
}

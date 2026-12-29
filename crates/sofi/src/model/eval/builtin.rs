//! Built-in utility types and string transformations.

use std::collections::BTreeSet;

use oxc_ast::ast::TSType;
use sofi_codegen::ir::Presence;

use crate::model::eval::{
    EvalScope, EvalState,
    assign::{Extends, bool_extends, eval_assignable},
    expression::eval_ts_type,
    ir::{
        ComputedField, EvalObject, EvalType, LazyValue, NumKey, PropKey, flatten_eval_union,
        make_union, object_with_index_sig, union_items,
    },
    object,
    references::stamp_alias_name,
    tick_state,
};

/// Standard DOM `ReferrerPolicy` literal union when not shadowed by the package.
fn referrer_policy<'a>() -> EvalType<'a> {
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
    let members =
        VALUES.iter().map(|value| EvalType::StringLit { value: (*value).to_owned(), label: None });
    stamp_alias_name(make_union(members), "ReferrerPolicy", &[])
}

#[derive(Clone, Copy)]
enum FilterMode {
    Extract,
    Exclude,
}

#[derive(Clone, Copy)]
enum FirstCharCase {
    Upper,
    Lower,
}

pub(in crate::model::eval) fn eval_builtin_type<'ar, 'a>(
    scope: EvalScope<'_, 'ar, 'a>,
    name: &str,
    raw_args: &'a [TSType<'a>],
    state: &mut EvalState<'ar, 'a>,
) -> EvalType<'a> {
    match (name, raw_args) {
        ("ReferrerPolicy", []) => referrer_policy(),
        ("NoInfer" | "Readonly", [arg]) => eval_ts_type(scope, arg, state),
        ("Partial", [arg]) => {
            eval_partial_or_required(eval_ts_type(scope, arg, state), Presence::Optional, state)
        }
        ("Required", [arg]) => {
            eval_partial_or_required(eval_ts_type(scope, arg, state), Presence::Required, state)
        }
        ("NonNullable", [arg]) => eval_non_nullable(eval_ts_type(scope, arg, state)),
        ("Exclude", [a, b]) => {
            let lhs = eval_ts_type(scope, a, state);
            let rhs = eval_ts_type(scope, b, state);
            eval_filter(lhs, &rhs, FilterMode::Exclude, state)
        }
        ("Extract", [a, b]) => {
            let lhs = eval_ts_type(scope, a, state);
            let rhs = eval_ts_type(scope, b, state);
            eval_filter(lhs, &rhs, FilterMode::Extract, state)
        }
        ("Pick", [a, b]) => {
            eval_pick(eval_ts_type(scope, a, state), eval_ts_type(scope, b, state), state)
        }
        ("Omit", [a, b]) => {
            eval_omit(eval_ts_type(scope, a, state), eval_ts_type(scope, b, state), state)
        }
        ("Record", [key, body]) => {
            let key = eval_ts_type(scope, key, state);
            EvalType::Object(object_with_index_sig(key, LazyValue::new(scope, body)))
        }
        ("Uppercase" | "Lowercase" | "Capitalize" | "Uncapitalize", [arg]) => {
            eval_intrinsic_str(name, eval_ts_type(scope, arg, state))
        }
        _ => EvalType::Unresolved,
    }
}

fn eval_partial_or_required<'a>(
    target: EvalType<'a>,
    presence: Presence,
    state: &mut EvalState<'_, 'a>,
) -> EvalType<'a> {
    if let EvalType::Union(u) = target {
        make_union(u.items.into_iter().map(|i| eval_partial_or_required(i, presence, state)))
    } else if let EvalType::Object(obj) = target {
        partial_or_required_object(&obj, presence, state)
    } else {
        target
    }
}

fn partial_or_required_object<'a>(
    obj: &EvalObject<'a>,
    presence: Presence,
    state: &mut EvalState<'_, 'a>,
) -> EvalType<'a> {
    if object::has_index_signature(obj) {
        return EvalType::Unresolved;
    }
    let fields = object::properties(obj, state)
        .into_iter()
        .map(|prop| ComputedField { key: prop.key, presence, value: prop.value })
        .collect();
    EvalType::Object(fields)
}

fn eval_non_nullable(target: EvalType<'_>) -> EvalType<'_> {
    let arms =
        union_items(target).filter(|arm| !matches!(arm, EvalType::Null | EvalType::Undefined));
    make_union(arms)
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum FilterLiteral<'s> {
    String(&'s str),
    Number(NumKey),
    Boolean(bool),
}

fn filter_literal<'s>(ty: &'s EvalType<'_>) -> Option<FilterLiteral<'s>> {
    if let EvalType::StringLit { value, .. } = ty {
        Some(FilterLiteral::String(value))
    } else if let EvalType::NumberLit { key, .. } = ty {
        Some(FilterLiteral::Number(*key))
    } else if let EvalType::BooleanLit(value) = ty {
        Some(FilterLiteral::Boolean(*value))
    } else {
        None
    }
}

fn eval_filter<'a>(
    lhs: EvalType<'a>,
    rhs: &EvalType<'a>,
    mode: FilterMode,
    state: &mut EvalState<'_, 'a>,
) -> EvalType<'a> {
    // Only an all-literal target reduces assignability to set membership.
    let literals = if let (EvalType::Union(_), EvalType::Union(right)) = (&lhs, rhs) {
        right.items.iter().map(filter_literal).collect::<Option<BTreeSet<_>>>()
    } else {
        None
    };
    let mut check = |arm: &EvalType<'a>| match (&literals, filter_literal(arm)) {
        (Some(set), Some(key)) if tick_state(state) => bool_extends(set.contains(&key)),
        (Some(_), Some(_)) => Extends::Unknown,
        _ => eval_assignable(arm, rhs, state),
    };
    make_union(union_items(lhs).filter_map(|arm| match (mode, check(&arm)) {
        (FilterMode::Extract, Extends::Always) | (FilterMode::Exclude, Extends::Never) => Some(arm),
        (FilterMode::Extract, Extends::Never) | (FilterMode::Exclude, Extends::Always) => None,
        (FilterMode::Extract | FilterMode::Exclude, Extends::Unknown) => Some(EvalType::Unresolved),
    }))
}

fn eval_pick<'a>(
    target: EvalType<'a>,
    key_val: EvalType<'a>,
    state: &mut EvalState<'_, 'a>,
) -> EvalType<'a> {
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
    let found = object::lookup(obj, &key, state)?;
    Some(ComputedField { key, presence: found.presence, value: found.value })
}

fn eval_omit<'a>(
    target: EvalType<'a>,
    key_val: EvalType<'a>,
    state: &mut EvalState<'_, 'a>,
) -> EvalType<'a> {
    let omitted: BTreeSet<String> = flatten_eval_union(key_val)
        .iter()
        .filter_map(|ty| PropKey::try_from(ty).ok())
        .map(PropKey::into_name)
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
    if object::has_index_signature(&obj) {
        return EvalType::Unresolved;
    }
    let fields = object::keys(&obj)
        .into_iter()
        .filter(|k| !omitted.contains(k.name().as_ref()))
        .filter_map(|k| pick_one_field(&obj, k, state))
        .collect();
    EvalType::Object(fields)
}

fn eval_intrinsic_str<'a>(op: &str, target: EvalType<'a>) -> EvalType<'a> {
    let arms = union_items(target).map(|arm| transform_str_arm(op, arm));
    make_union(arms)
}

fn transform_str_arm<'a>(op: &str, arm: EvalType<'a>) -> EvalType<'a> {
    if let EvalType::StringLit { value, .. } = arm {
        EvalType::StringLit { value: apply_str_op(op, &value), label: None }
    } else if matches!(
        arm,
        EvalType::Never | EvalType::Any | EvalType::Unresolved | EvalType::Cutoff
    ) {
        arm
    } else {
        EvalType::String
    }
}

fn apply_str_op(op: &str, s: &str) -> String {
    match op {
        "Uppercase" => s.to_uppercase(),
        "Lowercase" => s.to_lowercase(),
        "Capitalize" => capitalize_first(s, FirstCharCase::Upper),
        "Uncapitalize" => capitalize_first(s, FirstCharCase::Lower),
        _ => s.to_owned(),
    }
}

fn capitalize_first(s: &str, case: FirstCharCase) -> String {
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    let mapped: String = match case {
        FirstCharCase::Upper => first.to_uppercase().collect(),
        FirstCharCase::Lower => first.to_lowercase().collect(),
    };
    format!("{mapped}{}", chars.as_str())
}

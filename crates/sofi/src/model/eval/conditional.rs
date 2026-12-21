//! Conditional distribution and `infer` matching, including template captures.

use crate::model::eval::assign::{Extends, bool_extends, eval_assignable};
use crate::model::eval::expression::eval_ts_type;
use crate::model::eval::index::index_tuple_by_number;
use crate::model::eval::ir::{EvalType, NumKey, eval_key, finite_number, make_union, union_items};
use crate::model::eval::template::tpl_quasi_str;
use crate::model::eval::{
    BoundParam, EvalScope, EvalState, MAX_EVAL_STEPS, env_lookup, push_frame, record_cutoff,
    tick_state,
};
use crate::model::typescript::{type_arguments, unparen};
use oxc_ast::ast::{
    TSConditionalType, TSInferType, TSSignature, TSTemplateLiteralType, TSTupleElement, TSType,
    TSTypeName, TSTypeReference,
};
use oxc_syntax::number::ToJsString as _;

pub(in crate::model::eval) fn eval_conditional<'ar, 'a>(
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
        && let Some(bound) = env_lookup(scope.env, id.name.as_str())
    {
        return distribute_cond(scope, cond, (id.name.as_str(), bound.val.clone()), state);
    }
    let check_val = eval_ts_type(scope, &cond.check_type, state);
    eval_cond_arm(scope, cond, (None, &check_val), state)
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
        union_items(bound).map(|arm| eval_cond_arm(scope, cond, (Some(param), &arm), state));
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

fn eval_cond_arm<'ar, 'a>(
    scope: EvalScope<'_, 'ar, 'a>,
    cond: &'a TSConditionalType<'a>,
    (param, arm): (Option<&str>, &EvalType<'a>),
    state: &mut EvalState<'ar, 'a>,
) -> EvalType<'a> {
    let (branch, inferred) = match check_extends_with_infer(scope, arm, &cond.extends_type, state) {
        ExtendsOutcome::Always(bindings) => (Some(&cond.true_type), bindings),
        ExtendsOutcome::Never => (Some(&cond.false_type), Vec::new()),
        ExtendsOutcome::Unknown => (None, Vec::new()),
    };
    let binding =
        param.map(|name| (name.to_owned(), BoundParam { val: arm.clone(), text: String::new() }));
    let frame = (binding.is_some() || !inferred.is_empty())
        .then(|| push_frame(scope.env, binding.into_iter().chain(inferred).collect()));
    let next = EvalScope { env: frame.as_ref().or(scope.env), ..scope };
    match branch {
        Some(ty) => eval_ts_type(next, ty, state),
        None => eval_unknown_branches(next, cond, arm, state),
    }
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
    if eval_key(&t) == eval_key(&f) {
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
        TSType::TSAnyKeyword(_)
        | TSType::TSBigIntKeyword(_)
        | TSType::TSBooleanKeyword(_)
        | TSType::TSIntrinsicKeyword(_)
        | TSType::TSNeverKeyword(_)
        | TSType::TSNullKeyword(_)
        | TSType::TSNumberKeyword(_)
        | TSType::TSObjectKeyword(_)
        | TSType::TSStringKeyword(_)
        | TSType::TSSymbolKeyword(_)
        | TSType::TSUndefinedKeyword(_)
        | TSType::TSUnknownKeyword(_)
        | TSType::TSVoidKeyword(_)
        | TSType::TSConditionalType(_)
        | TSType::TSConstructorType(_)
        | TSType::TSFunctionType(_)
        | TSType::TSImportType(_)
        | TSType::TSIndexedAccessType(_)
        | TSType::TSLiteralType(_)
        | TSType::TSMappedType(_)
        | TSType::TSNamedTupleMember(_)
        | TSType::TSThisType(_)
        | TSType::TSTypeOperatorType(_)
        | TSType::TSTypePredicate(_)
        | TSType::TSTypeQuery(_)
        | TSType::TSParenthesizedType(_)
        | TSType::JSDocNullableType(_)
        | TSType::JSDocNonNullableType(_)
        | TSType::JSDocUnknownType(_) => false,
    }
}

fn tuple_elem_has_infer(elem: &TSTupleElement<'_>) -> bool {
    if let TSTupleElement::TSOptionalType(o) = elem {
        has_infer(&o.type_annotation)
    } else if let TSTupleElement::TSRestType(r) = elem {
        has_infer(&r.type_annotation)
    } else {
        elem.as_ts_type().is_some_and(has_infer)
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
    if let EvalType::Array(elem) = lhs {
        match_infer_pattern(m, elem, elem_ast)
    } else if let EvalType::Tuple(elems) = lhs {
        match_infer_pattern(m, &index_tuple_by_number(elems), elem_ast)
    } else {
        Extends::Never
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
    let args = type_arguments(reference);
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
    if let EvalType::StringLit { value, .. } = lhs {
        // Every successful path visits every hole, overwriting captures from failed splits.
        m.bindings = vec![None; tpl.types.len()];
        bool_extends(match_tpl_str(m, value, tpl, 0))
    } else if matches!(lhs, EvalType::Any | EvalType::Unresolved | EvalType::Cutoff) {
        Extends::Unknown
    } else {
        Extends::Never
    }
}

fn match_tpl_str<'a>(
    m: &mut InferMatch<'_, '_, 'a>,
    input: &str,
    tpl: &'a TSTemplateLiteralType<'a>,
    idx: usize,
) -> bool {
    if !tick_state(m.state) {
        return false;
    }
    let Some(quasi) = tpl.quasis.get(idx).map(tpl_quasi_str) else {
        return input.is_empty();
    };
    let Some(rest) = input.strip_prefix(quasi) else {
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
        return rest.strip_suffix(next_quasi).is_some_and(|head| capture_hole(m, head, hole, idx));
    }
    rest.match_indices(next_quasi)
        .find_map(|(pos, _)| {
            let head = rest.get(..pos).unwrap_or_default();
            let tail = rest.get(pos..).unwrap_or_default();
            let matched = capture_hole(m, head, hole, idx) && match_tpl_str(m, tail, tpl, idx + 1);
            (matched || m.state.steps >= MAX_EVAL_STEPS).then_some(matched)
        })
        .unwrap_or(false)
}

fn capture_hole<'a>(
    m: &mut InferMatch<'_, '_, 'a>,
    sub: &str,
    hole: &'a TSType<'a>,
    idx: usize,
) -> bool {
    if !tick_state(m.state) {
        return false;
    }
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

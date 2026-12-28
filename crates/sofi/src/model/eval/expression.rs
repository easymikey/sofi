//! TypeScript AST dispatch and constant expression evaluation.

use oxc_allocator::Allocator;
use oxc_ast::ast::{
    ArrayExpressionElement, Expression, ObjectPropertyKind, TSLiteral, TSTupleElement, TSType,
};
use sofi_codegen::ir::{HostKind, Presence, UnionMember};

use crate::model::{
    eval::{
        EvalScope, EvalState,
        conditional::eval_conditional,
        index::{eval_indexed_access, eval_operator},
        ir::{
            ComputedField, EvalObject, EvalTupleElem, EvalType, PropKey, TupleKind,
            make_intersection, make_union, number_literal,
        },
        object::{eval_mapped, eval_members, prop_key},
        printer::format_ts_type,
        record_cutoff,
        references::{BindingNamespace, eval_import_common, eval_type_query, eval_type_ref},
        span_pair, template, tick_state,
    },
    typescript::unparen,
};

pub(in crate::model::eval) fn eval_ts_type<'ar, 'a>(
    scope: EvalScope<'_, 'ar, 'a>,
    ty: &'a TSType<'a>,
    state: &mut EvalState<'ar, 'a>,
) -> EvalType<'a> {
    if !tick_state(state) {
        return record_cutoff(state);
    }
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
        TSType::TSLiteralType(lit) => eval_lit(state.allocator, &lit.literal),
        TSType::TSTemplateLiteralType(literal) => template::evaluate(scope, literal, state),
        TSType::TSArrayType(arr) => eval_array(scope, &arr.element_type, ty, state),
        TSType::TSTupleType(tuple) => eval_tuple(scope, &tuple.element_types, state),
        TSType::TSTypeLiteral(lit) => {
            EvalType::Object(eval_members(scope, &lit.members, span_pair(lit.span), state))
        }
        TSType::TSFunctionType(_) | TSType::TSConstructorType(_) => {
            EvalType::Function(format_ts_type(ty, scope))
        }
        TSType::TSUnionType(u) => {
            let items = u.types.iter().map(|t| eval_ts_type(scope, t, state));
            make_union(items)
        }
        TSType::TSIntersectionType(i) => {
            let items: Vec<_> = i.types.iter().map(|t| eval_ts_type(scope, t, state)).collect();
            make_intersection(items, state)
        }
        TSType::TSTypeReference(reference) => eval_type_ref(scope, reference, ty, state),
        TSType::TSTypeQuery(query) => eval_type_query(scope, query, state),
        TSType::TSIndexedAccessType(access) => eval_indexed_access(scope, access, state),
        TSType::TSTypeOperatorType(op) => eval_operator(scope, op, state),
        TSType::TSMappedType(mapped) => eval_mapped(scope, mapped, state),
        TSType::TSConditionalType(cond) => eval_conditional(scope, cond, state),
        TSType::TSImportType(imp) => eval_import_common(scope, imp, BindingNamespace::Type, state),
        TSType::TSInferType(_)
        | TSType::TSNamedTupleMember(_)
        | TSType::TSThisType(_)
        | TSType::TSTypePredicate(_)
        | TSType::TSParenthesizedType(_)
        | TSType::JSDocNullableType(_)
        | TSType::JSDocNonNullableType(_)
        | TSType::JSDocUnknownType(_) => EvalType::Opaque,
    }
}

fn eval_lit<'a>(allocator: &Allocator, lit: &TSLiteral<'a>) -> EvalType<'a> {
    match lit {
        TSLiteral::StringLiteral(s) => {
            EvalType::StringLit { value: s.value.as_str().to_owned(), label: None }
        }
        TSLiteral::NumericLiteral(n) => number_literal(n.value),
        TSLiteral::BooleanLiteral(b) => EvalType::BooleanLit(b.value),
        TSLiteral::BigIntLiteral(bi) => {
            EvalType::StringLit { value: bi.value.as_str().to_owned(), label: None }
        }
        TSLiteral::TemplateLiteral(literal) => {
            let value =
                literal.quasis.first().map(template::quasi_text).unwrap_or_default().to_owned();
            EvalType::StringLit { value, label: None }
        }
        TSLiteral::UnaryExpression(unary) => crate::numbers::unary_literal(allocator, unary)
            .map(number_literal)
            .unwrap_or(EvalType::Unknown),
    }
}

pub(in crate::model::eval) fn eval_array<'ar, 'a>(
    scope: EvalScope<'_, 'ar, 'a>,
    elem_ty: &'a TSType<'a>,
    array_ty: &'a TSType<'a>,
    state: &mut EvalState<'ar, 'a>,
) -> EvalType<'a> {
    let inner = eval_ts_type(scope, elem_ty, state);
    if matches!(inner, EvalType::Host(..)) {
        return EvalType::Host(HostKind::Opaque, format_ts_type(array_ty, scope));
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
            kind: TupleKind::Fixed(Presence::Optional),
        }];
    }
    if let TSTupleElement::TSRestType(rest) = item {
        return tuple_rest(eval_ts_type(scope, &rest.type_annotation, state));
    }
    item.as_ts_type()
        .map(|ts_ty| EvalTupleElem {
            ty: eval_ts_type(scope, unparen(ts_ty), state),
            kind: TupleKind::Fixed(Presence::Required),
        })
        .into_iter()
        .collect()
}

fn tuple_rest(ty: EvalType<'_>) -> Vec<EvalTupleElem<'_>> {
    if let EvalType::Tuple(items) = ty {
        return items;
    }
    let ty = if let EvalType::Array(elem) = ty { *elem } else { ty };
    vec![EvalTupleElem { ty, kind: TupleKind::Rest }]
}

pub(in crate::model::eval) fn eval_const_expr<'ar, 'a>(
    scope: EvalScope<'_, 'ar, 'a>,
    expr: &'a Expression<'a>,
    state: &mut EvalState<'ar, 'a>,
) -> EvalType<'a> {
    match expr.without_parentheses() {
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
            eval_const_unary_or_binary(state.allocator, expr)
        }
        Expression::TemplateLiteral(_) => crate::numbers::evaluate_string(state.allocator, expr)
            .map(|value| EvalType::StringLit { value, label: None })
            .unwrap_or(EvalType::Unresolved),
        Expression::ArrayExpression(arr) => eval_const_array(scope, arr, state),
        Expression::ObjectExpression(obj) => eval_const_object(scope, obj, state),
        Expression::BigIntLiteral(_)
        | Expression::RegExpLiteral(_)
        | Expression::Identifier(_)
        | Expression::Super(_)
        | Expression::ArrowFunctionExpression(_)
        | Expression::AssignmentExpression(_)
        | Expression::AwaitExpression(_)
        | Expression::CallExpression(_)
        | Expression::ChainExpression(_)
        | Expression::ClassExpression(_)
        | Expression::ConditionalExpression(_)
        | Expression::FunctionExpression(_)
        | Expression::ImportExpression(_)
        | Expression::LogicalExpression(_)
        | Expression::NewExpression(_)
        | Expression::ParenthesizedExpression(_)
        | Expression::SequenceExpression(_)
        | Expression::TaggedTemplateExpression(_)
        | Expression::ThisExpression(_)
        | Expression::UpdateExpression(_)
        | Expression::YieldExpression(_)
        | Expression::PrivateInExpression(_)
        | Expression::ImportMeta(_)
        | Expression::NewTarget(_)
        | Expression::JSXElement(_)
        | Expression::JSXFragment(_)
        | Expression::TSTypeAssertion(_)
        | Expression::TSNonNullExpression(_)
        | Expression::TSInstantiationExpression(_)
        | Expression::V8IntrinsicExpression(_)
        | Expression::ComputedMemberExpression(_)
        | Expression::StaticMemberExpression(_)
        | Expression::PrivateFieldExpression(_) => EvalType::Unresolved,
    }
}

fn eval_const_unary_or_binary<'a>(allocator: &Allocator, expr: &Expression<'_>) -> EvalType<'a> {
    if let Some(num) = crate::numbers::evaluate(allocator, expr, |_| None) {
        return number_literal(num);
    }
    crate::numbers::evaluate_string(allocator, expr)
        .map(|value| EvalType::StringLit { value, label: None })
        .unwrap_or(EvalType::Unresolved)
}

fn is_const_assertion(ty: &TSType<'_>) -> bool {
    matches!(ty, TSType::TSTypeReference(r) if r.type_arguments.is_none() && r.type_name.is_const())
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
    let expr = elem.as_expression()?;
    Some(EvalTupleElem {
        ty: eval_const_expr(scope, expr, state),
        kind: TupleKind::Fixed(Presence::Required),
    })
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
    Some(ComputedField { key, presence: Presence::Required, value })
}

pub(in crate::model::eval) fn enum_object<'a>(members: Vec<UnionMember>) -> EvalType<'a> {
    EvalType::Object(
        members.into_iter().map(EvalType::from).filter_map(enum_member_field).collect(),
    )
}

fn enum_member_field(value: EvalType<'_>) -> Option<ComputedField<'_>> {
    let (EvalType::StringLit { label: Some(label), .. }
    | EvalType::NumberLit { label: Some(label), .. }) = &value
    else {
        return None;
    };
    Some(ComputedField { key: PropKey::String(label.clone()), presence: Presence::Required, value })
}

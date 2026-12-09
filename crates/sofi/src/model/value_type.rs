//! Lowers TypeScript types to the value types, lattices, and JSON shapes used by the generator.

use std::collections::BTreeSet;

use swc_ecma_ast::{
    Expr, Lit, TsConditionalType, TsEntityName, TsFnOrConstructorType, TsFnParam, TsIndexSignature,
    TsKeywordTypeKind, TsLit, TsRestType, TsTupleElement, TsType, TsTypeElement, TsTypeRef,
    TsUnionOrIntersectionType,
};

use super::{
    Field, HostKind, HostValue, JsonShape, Nullish, Presence, TypeAnalysis, TypeCertainty,
    UnionMember, ValueKind, ValueType, eval,
    typescript::{
        Arm, Frame, TypeLookup, arm, flatten_union, reference_arm, render_type, text_of,
        type_arguments, union, union_members, unparen,
    },
};
use crate::manifest::declarations::{self, LookupOutcome, TypePrecedence};

/// Partitions a type's top-level union members into `(host_arms, rest_arms)`.
pub(super) fn split_host_arms<'a>(
    ty: &'a TsType,
    scope: Option<&TypeLookup<'_>>,
) -> (Vec<&'a TsType>, Vec<&'a TsType>) {
    union_members(ty).into_iter().partition(|member| is_host(member, scope))
}

/// Whether `ty` has at least one host union arm.
pub(super) fn has_host_member(ty: &TsType, scope: Option<&TypeLookup<'_>>) -> bool {
    union_members(ty).into_iter().any(|member| is_host(member, scope))
}

/// The rendered texts of `types` joined as a TS union.
pub(super) fn union_text(
    types: &[&TsType],
    source: &str,
    scope: Option<&TypeLookup<'_>>,
) -> String {
    types.iter().map(|member| render_type(member, source, scope)).collect::<Vec<_>>().join(" | ")
}

/// Whether `ty` only exists in JS: DOM and built-in objects, promises,
/// functions, and arrays of them. A name the package declares itself is not
/// a host type.
pub(super) fn is_host(ty: &TsType, scope: Option<&TypeLookup<'_>>) -> bool {
    host_kind(ty, scope).is_some()
}

fn host_kind(ty: &TsType, scope: Option<&TypeLookup<'_>>) -> Option<HostKind> {
    match unparen(ty) {
        TsType::TsFnOrConstructorType(_) => Some(HostKind::Function),
        TsType::TsArrayType(array) => is_host(&array.elem_type, scope).then_some(HostKind::Opaque),
        TsType::TsTypeRef(reference) => host_reference(reference, scope),
        TsType::TsKeywordType(_)
        | TsType::TsThisType(_)
        | TsType::TsTypeQuery(_)
        | TsType::TsTypeLit(_)
        | TsType::TsTupleType(_)
        | TsType::TsOptionalType(_)
        | TsType::TsRestType(_)
        | TsType::TsUnionOrIntersectionType(_)
        | TsType::TsConditionalType(_)
        | TsType::TsInferType(_)
        | TsType::TsParenthesizedType(_)
        | TsType::TsTypeOperator(_)
        | TsType::TsIndexedAccessType(_)
        | TsType::TsMappedType(_)
        | TsType::TsLitType(_)
        | TsType::TsTypePredicate(_)
        | TsType::TsImportType(_) => None,
    }
}

fn host_value(argument: &declarations::Argument) -> Option<&HostValue> {
    let ValueKind::JsOnly(host) = &argument.ty.kind else { return None };
    Some(host)
}

fn host_reference(reference: &TsTypeRef, scope: Option<&TypeLookup<'_>>) -> Option<HostKind> {
    let TsEntityName::Ident(name) = &reference.type_name else { return None };
    if let Some(argument) = scope.and_then(|scope| scope.bound(reference)) {
        return host_value(argument).map(|host| host.kind);
    }
    let name = &*name.sym;
    if scope.is_some_and(|scope| scope.declares(name)) {
        return None;
    }
    let params = reference.type_params.as_ref().map(|p| p.params.as_slice()).unwrap_or_default();
    match (name, params) {
        ("Array" | "ReadonlyArray", [element]) => {
            is_host(element, scope).then_some(HostKind::Opaque)
        }
        ("Function", []) => Some(HostKind::Function),
        ("Element", []) => Some(HostKind::Element),
        ("Date", []) => Some(HostKind::Date),
        (
            "Node" | "Event" | "File" | "Blob" | "Promise" | "Map" | "Set" | "RegExp" | "Function"
            | "Element" | "Date" | "Uint8Array" | "Int8Array" | "Uint16Array" | "Int16Array"
            | "Uint32Array" | "Int32Array" | "Float32Array" | "Float64Array" | "Uint8ClampedArray"
            | "BigInt64Array" | "BigUint64Array" | "ArrayBuffer" | "SharedArrayBuffer" | "DataView",
            _,
        ) => Some(HostKind::Opaque),
        _ if name.starts_with("HTML") && name.ends_with("Element") => Some(HostKind::Opaque),
        _ => None,
    }
}

fn bound<'a>(ty: &TsType, scope: Option<&'a TypeLookup<'_>>) -> Option<&'a declarations::Argument> {
    let TsType::TsTypeRef(reference) = unparen(ty) else { return None };
    scope?.bound(reference)
}

struct AnalyzedArm<'a> {
    member: &'a TsType,
    arm: Arm<'a>,
    resolved: Option<declarations::ResolvedType>,
    nullish: Nullish,
    only_empty: bool,
    is_never: bool,
    is_fn_type: bool,
    lattice: TypeCertainty,
}

/// Single-pass banana-split analysis of `&TsType`: computes both `ValueType` and
/// `TypeCertainty` without redundant AST traversals.
pub(super) fn analyze_ast_value(
    ty: &TsType,
    source: &str,
    scope: Option<&TypeLookup<'_>>,
) -> TypeAnalysis {
    let members = flatten_union(ty);
    analyze_arms(&members, source, scope)
}

/// Single-pass analysis over already-partitioned union arm `&TsType` slices.
pub(super) fn analyze_arms(
    members: &[&TsType],
    source: &str,
    scope: Option<&TypeLookup<'_>>,
) -> TypeAnalysis {
    let analyzed: Vec<_> = members.iter().map(|m| analyze_arm(m, source, scope)).collect();
    if analyzed.iter().all(|item| item.is_never) && !analyzed.is_empty() {
        return TypeAnalysis {
            ty: ValueType {
                kind: ValueKind::Unknown(union_text(members, source, scope)),
                nullish: Nullish::Neither,
            },
            lattice: TypeCertainty::CONCRETE,
            is_fn_type: false,
            is_never: true,
        };
    }
    let kept: Vec<_> = analyzed.into_iter().filter(|item| !item.is_never).collect();
    let lattice = kept.iter().fold(TypeCertainty::NULLISH, |acc, item| acc.join(item.lattice));
    let nullish = kept.iter().fold(Nullish::Neither, |acc, item| acc.union(item.nullish));
    let single_fn = matches!(kept.as_slice(), [one] if one.is_fn_type);
    let present: Vec<_> = kept.into_iter().filter(|item| !item.only_empty).collect();
    let kind = lower_present(&present, source, scope);
    TypeAnalysis {
        ty: ValueType { kind, nullish },
        lattice,
        is_fn_type: single_fn,
        is_never: false,
    }
}

fn lower_present(
    present: &[AnalyzedArm<'_>],
    source: &str,
    scope: Option<&TypeLookup<'_>>,
) -> ValueKind {
    let rest: Vec<&TsType> = present.iter().map(|item| item.member).collect();
    let resolved: Vec<Option<declarations::ResolvedType>> =
        present.iter().map(|item| item.resolved.clone()).collect();
    let arms: Vec<Arm<'_>> = present.iter().map(|item| arm_from_analyzed(item)).collect();
    match (arms.as_slice(), resolved.as_slice()) {
        (_, [Some((name, resolved_type))])
            if name.is_empty()
                || rest.first().is_some_and(|m| {
                    bound(m, scope).is_some() || matches!(unparen(m), TsType::TsConditionalType(_))
                }) =>
        {
            resolved_type.kind.clone()
        }
        (_, [Some((alias, resolved_type))]) => match &resolved_type.kind {
            ValueKind::Union(values) => {
                ValueKind::Alias { name: alias.clone(), members: values.clone() }
            }
            ValueKind::Alias { .. }
            | ValueKind::String
            | ValueKind::Number
            | ValueKind::Boolean
            | ValueKind::Json(_)
            | ValueKind::JsOnly(_) => resolved_type.kind.clone(),
            ValueKind::Unknown(_) => ValueKind::Unknown(union_text(&rest, source, scope)),
        },
        ([Arm::String], _) => ValueKind::String,
        ([Arm::Number], _) => ValueKind::Number,
        ([Arm::Boolean], _) => ValueKind::Boolean,
        _ => lower_composite(&rest, (&arms, &resolved), source, scope),
    }
}

fn arm_from_analyzed<'a>(item: &AnalyzedArm<'a>) -> Arm<'a> {
    match &item.arm {
        Arm::String => Arm::String,
        Arm::Number => Arm::Number,
        Arm::Boolean => Arm::Boolean,
        Arm::Null => Arm::Null,
        Arm::Undefined => Arm::Undefined,
        Arm::StringLiteral(s) => Arm::StringLiteral(s),
        Arm::NumberLiteral(n) => Arm::NumberLiteral(*n),
        Arm::Reference(r) => Arm::Reference(r),
        Arm::Other => Arm::Other,
    }
}

fn lower_composite(
    rest: &[&TsType],
    (arms, resolved): (&[Arm<'_>], &[Option<declarations::ResolvedType>]),
    source: &str,
    scope: Option<&TypeLookup<'_>>,
) -> ValueKind {
    if let Some(kind) = host_union(rest, scope) {
        return ValueKind::JsOnly(HostValue { kind, text: union_text(rest, source, scope) });
    }
    union(arms, resolved)
        .map(ValueKind::Union)
        .unwrap_or_else(|| json_or_unknown(rest, source, scope))
}

fn is_eval_arm(ty: &TsType) -> bool {
    matches!(
        ty,
        TsType::TsTypeQuery(_)
            | TsType::TsIndexedAccessType(_)
            | TsType::TsTypeOperator(_)
            | TsType::TsMappedType(_)
            | TsType::TsImportType(_)
            | TsType::TsUnionOrIntersectionType(TsUnionOrIntersectionType::TsIntersectionType(_))
    ) || matches!(ty, TsType::TsLitType(lit) if matches!(lit.lit, TsLit::Tpl(_)))
}

fn eval_improves(analysis: &TypeAnalysis) -> bool {
    !analysis.ty.kind.is_unknown()
        || analysis.is_never
        || (analysis.lattice.is_only_nullish() && analysis.ty.nullish != Nullish::Neither)
}

fn analyzed_from_analysis<'a>(
    member: &'a TsType,
    arm: Arm<'a>,
    name: Option<String>,
    analysis: &TypeAnalysis,
) -> AnalyzedArm<'a> {
    let only_empty = analysis.lattice.is_only_nullish() && analysis.ty.nullish != Nullish::Neither;
    let resolved = (!only_empty
        && (!analysis.ty.kind.is_unknown() || analysis.ty.nullish != Nullish::Neither))
        .then(|| (name.unwrap_or_default(), analysis.ty.clone()));
    AnalyzedArm {
        member,
        arm,
        resolved,
        nullish: analysis.ty.nullish,
        only_empty,
        is_never: analysis.is_never,
        is_fn_type: analysis.is_fn_type,
        lattice: analysis.lattice,
    }
}

fn analyze_arm<'a>(
    member: &'a TsType,
    source: &'a str,
    scope: Option<&TypeLookup<'_>>,
) -> AnalyzedArm<'a> {
    let unwrapped = unparen(member);
    if let TsType::TsConditionalType(cond) = unwrapped {
        return analyzed_from_conditional(member, cond, source, scope);
    }
    if let TsType::TsTypeRef(reference) = unwrapped {
        return analyze_reference_arm(member, reference, source, scope);
    }
    if is_eval_arm(unwrapped)
        && let Some(evaluated) = eval::evaluate_to_analysis(member, source, scope)
        && eval_improves(&evaluated)
    {
        return analyzed_from_analysis(member, Arm::Other, None, &evaluated);
    }
    let lattice = unnamed_lattice(unwrapped);
    let arm_kind = arm(member, source);
    let is_never = matches!(
        unwrapped,
        TsType::TsKeywordType(k) if k.kind == TsKeywordTypeKind::TsNeverKeyword
    );
    let is_fn_type = function(unwrapped);
    let (nullish, only_empty) = match arm_kind {
        Arm::Null => (Nullish::Null, true),
        Arm::Undefined => (Nullish::Undefined, true),
        Arm::String
        | Arm::Number
        | Arm::Boolean
        | Arm::StringLiteral(_)
        | Arm::NumberLiteral(_)
        | Arm::Reference(_)
        | Arm::Other => (Nullish::Neither, false),
    };
    AnalyzedArm {
        member,
        arm: arm_kind,
        resolved: None,
        nullish,
        only_empty,
        is_never,
        is_fn_type,
        lattice,
    }
}

fn analyzed_from_conditional<'a>(
    member: &'a TsType,
    cond: &TsConditionalType,
    source: &str,
    scope: Option<&TypeLookup<'_>>,
) -> AnalyzedArm<'a> {
    let analysis = analyze_conditional(cond, source, scope);
    if eval_improves(&analysis) {
        return analyzed_from_analysis(member, Arm::Other, None, &analysis);
    }
    if let Some(evaluated) = eval::evaluate_to_analysis(member, source, scope)
        && eval_improves(&evaluated)
    {
        return analyzed_from_analysis(member, Arm::Other, None, &evaluated);
    }
    analyzed_from_analysis(member, Arm::Other, None, &analysis)
}

fn analyze_reference_arm<'a>(
    member: &'a TsType,
    reference: &TsTypeRef,
    source: &'a str,
    scope: Option<&TypeLookup<'_>>,
) -> AnalyzedArm<'a> {
    if let Some(arg) = scope.and_then(|s| s.bound(reference)) {
        let only_empty = arg.lattice.is_only_nullish() && arg.ty.nullish != Nullish::Neither;
        return AnalyzedArm {
            member,
            arm: Arm::Reference(text_of(&reference.type_name, source)),
            resolved: (!only_empty).then(|| (arg.text.clone(), arg.ty.clone())),
            nullish: arg.ty.nullish,
            only_empty,
            is_never: arg.is_never,
            is_fn_type: arg.is_fn_type,
            lattice: arg.lattice,
        };
    }
    let ref_arm = reference_arm(reference, source);
    let name = text_of(&reference.type_name, source);
    let builtin_record = name == "Record" && !scope.is_some_and(|s| s.declares(name));
    if is_host(member, scope) || builtin_record || !matches!(ref_arm, Arm::Reference(_)) {
        return concrete_arm(member, ref_arm);
    }
    let Some(scope) = scope else {
        return analyze_unscoped_ref((member, reference), ref_arm, name, source);
    };
    let arguments: Vec<_> =
        type_arguments(reference).into_iter().map(|arg| scope.argument_ast(arg, source)).collect();
    analyze_scoped_ref((member, reference, scope), (ref_arm, name), source, &arguments)
}

fn concrete_arm<'a>(member: &'a TsType, arm: Arm<'a>) -> AnalyzedArm<'a> {
    AnalyzedArm {
        member,
        arm,
        resolved: None,
        nullish: Nullish::Neither,
        only_empty: false,
        is_never: false,
        is_fn_type: false,
        lattice: TypeCertainty::CONCRETE,
    }
}

fn unresolved_arm<'a>(member: &'a TsType, arm: Arm<'a>) -> AnalyzedArm<'a> {
    AnalyzedArm {
        member,
        arm,
        resolved: None,
        nullish: Nullish::Neither,
        only_empty: false,
        is_never: false,
        is_fn_type: false,
        lattice: TypeCertainty::UNRESOLVED,
    }
}

fn analyze_unscoped_ref<'a>(
    (member, reference): (&'a TsType, &TsTypeRef),
    ref_arm: Arm<'a>,
    name: &str,
    source: &str,
) -> AnalyzedArm<'a> {
    if name == "ReferrerPolicy" && type_arguments(reference).is_empty() {
        return analyzed_from_analysis(
            member,
            ref_arm,
            Some("ReferrerPolicy".to_owned()),
            &eval::referrer_policy_analysis(),
        );
    }
    if let Some(evaluated) = eval::evaluate_to_analysis(member, source, None)
        && eval_improves(&evaluated)
    {
        return analyzed_from_analysis(member, Arm::Other, None, &evaluated);
    }
    unresolved_arm(member, ref_arm)
}

fn analyze_scoped_ref<'a>(
    (member, reference, scope): (&'a TsType, &TsTypeRef, &TypeLookup<'_>),
    (ref_arm, name): (Arm<'a>, &str),
    source: &str,
    arguments: &[declarations::Argument],
) -> AnalyzedArm<'a> {
    match scope.lookup_analysis(name, arguments) {
        LookupOutcome::Resolved { name: resolved_name, analysis } => analyze_resolved_ref(
            (member, reference, scope),
            (ref_arm, resolved_name, analysis),
            source,
        ),
        LookupOutcome::OpaqueOrCutoff => opaque_or_evaluated_arm(member, ref_arm, source, scope),
        LookupOutcome::Unresolved => unresolved_or_evaluated_arm(
            (member, ref_arm, name),
            source,
            scope,
            arguments.is_empty(),
        ),
    }
}

fn opaque_or_evaluated_arm<'a>(
    member: &'a TsType,
    ref_arm: Arm<'a>,
    source: &str,
    scope: &TypeLookup<'_>,
) -> AnalyzedArm<'a> {
    if let Some(evaluated) = eval::evaluate_to_analysis(member, source, Some(scope))
        && eval_improves(&evaluated)
    {
        return analyzed_from_analysis(member, Arm::Other, None, &evaluated);
    }
    AnalyzedArm {
        member,
        arm: ref_arm,
        resolved: None,
        nullish: Nullish::Neither,
        only_empty: false,
        is_never: false,
        is_fn_type: false,
        lattice: TypeCertainty::OPAQUE_OR_ANY,
    }
}

fn unresolved_or_evaluated_arm<'a>(
    (member, ref_arm, name): (&'a TsType, Arm<'a>, &str),
    source: &str,
    scope: &TypeLookup<'_>,
    no_args: bool,
) -> AnalyzedArm<'a> {
    if name == "ReferrerPolicy" && no_args {
        return analyzed_from_analysis(
            member,
            ref_arm,
            Some("ReferrerPolicy".to_owned()),
            &eval::referrer_policy_analysis(),
        );
    }
    if let Some(evaluated) = eval::evaluate_to_analysis(member, source, Some(scope))
        && eval_improves(&evaluated)
    {
        return analyzed_from_analysis(member, Arm::Other, None, &evaluated);
    }
    unresolved_arm(member, ref_arm)
}

fn analyze_resolved_ref<'a>(
    (member, reference, scope): (&'a TsType, &TsTypeRef, &TypeLookup<'_>),
    (ref_arm, resolved_name, analysis): (Arm<'a>, Option<String>, TypeAnalysis),
    source: &str,
) -> AnalyzedArm<'a> {
    if !eval_improves(&analysis)
        && reference.type_params.is_some()
        && let Some(evaluated) = eval::evaluate_to_analysis(member, source, Some(scope))
        && eval_improves(&evaluated)
    {
        return analyzed_from_analysis(member, Arm::Other, resolved_name, &evaluated);
    }
    analyzed_from_analysis(member, ref_arm, resolved_name, &analysis)
}

fn unnamed_lattice(ty: &TsType) -> TypeCertainty {
    use TsKeywordTypeKind as Keyword;

    if let TsType::TsKeywordType(keyword) = ty {
        return match keyword.kind {
            Keyword::TsNullKeyword | Keyword::TsUndefinedKeyword => TypeCertainty::NULLISH,
            Keyword::TsAnyKeyword
            | Keyword::TsUnknownKeyword
            | Keyword::TsVoidKeyword
            | Keyword::TsIntrinsicKeyword => TypeCertainty::OPAQUE_OR_ANY,
            Keyword::TsStringKeyword
            | Keyword::TsBooleanKeyword
            | Keyword::TsNumberKeyword
            | Keyword::TsNeverKeyword
            | Keyword::TsObjectKeyword
            | Keyword::TsBigIntKeyword
            | Keyword::TsSymbolKeyword => TypeCertainty::CONCRETE,
        };
    }
    matches!(
        ty,
        TsType::TsLitType(_)
            | TsType::TsArrayType(_)
            | TsType::TsTupleType(_)
            | TsType::TsTypeLit(_)
            | TsType::TsFnOrConstructorType(_)
    )
    .then_some(TypeCertainty::CONCRETE)
    .unwrap_or(TypeCertainty::OPAQUE_OR_ANY)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Extends {
    Always,
    Never,
    Unknown,
}

#[derive(Clone)]
enum CheckArm {
    Null,
    Undefined,
    Never,
    String,
    Number,
    Boolean,
    StringLit(String),
    NumberLit(String),
    Json(JsonShape),
    JsOnly(HostValue, bool),
    AnyOrUnknown,
    Unresolved,
}

fn decompose_analysis(analysis: &TypeAnalysis) -> Vec<CheckArm> {
    if analysis.is_never {
        return vec![CheckArm::Never];
    }
    let mut arms = match &analysis.ty.kind {
        ValueKind::String => vec![CheckArm::String],
        ValueKind::Number => vec![CheckArm::Number],
        ValueKind::Boolean => vec![CheckArm::Boolean],
        ValueKind::Union(members) | ValueKind::Alias { members, .. } => {
            members.iter().map(arm_from_union_member).collect()
        }
        ValueKind::Json(shape) => vec![CheckArm::Json(shape.clone())],
        ValueKind::JsOnly(host) => vec![CheckArm::JsOnly(host.clone(), analysis.is_fn_type)],
        ValueKind::Unknown(_) if analysis.lattice.is_only_nullish() => Vec::new(),
        ValueKind::Unknown(_) if analysis.lattice.has_opaque_or_any => {
            vec![CheckArm::AnyOrUnknown]
        }
        ValueKind::Unknown(_) => vec![CheckArm::Unresolved],
    };
    push_nullish_arms(&mut arms, analysis.ty.nullish);
    arms
}

fn decompose_argument(arg: &declarations::Argument) -> Vec<CheckArm> {
    decompose_analysis(&TypeAnalysis {
        ty: arg.ty.clone(),
        lattice: arg.lattice,
        is_fn_type: arg.is_fn_type,
        is_never: arg.is_never,
    })
}

fn push_nullish_arms(arms: &mut Vec<CheckArm>, nullish: Nullish) {
    #[expect(
        clippy::disallowed_methods,
        reason = "append 0-2 nullish variants when decomposing union arms for conditional dispatch"
    )]
    match nullish {
        Nullish::Neither => {}
        Nullish::Null => arms.push(CheckArm::Null),
        Nullish::Undefined => arms.push(CheckArm::Undefined),
        Nullish::Both => {
            arms.push(CheckArm::Null);
            arms.push(CheckArm::Undefined);
        }
    }
}

fn arm_from_union_member(member: &UnionMember) -> CheckArm {
    match member {
        UnionMember::StringLiteral { value, .. } => CheckArm::StringLit(value.clone()),
        UnionMember::NumberLiteral { text, .. } => CheckArm::NumberLit(text.clone()),
        UnionMember::String => CheckArm::String,
        UnionMember::Number => CheckArm::Number,
        UnionMember::Boolean => CheckArm::Boolean,
    }
}

fn arm_to_argument(arm: &CheckArm, template: &declarations::Argument) -> declarations::Argument {
    let (ty, lattice, is_fn_type, is_never) = match arm {
        CheckArm::Null => (
            ValueType { kind: ValueKind::Unknown(String::new()), nullish: Nullish::Null },
            TypeCertainty::NULLISH,
            false,
            false,
        ),
        CheckArm::Undefined => (
            ValueType { kind: ValueKind::Unknown(String::new()), nullish: Nullish::Undefined },
            TypeCertainty::NULLISH,
            false,
            false,
        ),
        CheckArm::Never => (
            ValueType { kind: ValueKind::Unknown("never".to_owned()), nullish: Nullish::Neither },
            TypeCertainty::CONCRETE,
            false,
            true,
        ),
        CheckArm::String => (
            ValueType { kind: ValueKind::String, nullish: Nullish::Neither },
            TypeCertainty::CONCRETE,
            false,
            false,
        ),
        CheckArm::Number => (
            ValueType { kind: ValueKind::Number, nullish: Nullish::Neither },
            TypeCertainty::CONCRETE,
            false,
            false,
        ),
        CheckArm::Boolean => (
            ValueType { kind: ValueKind::Boolean, nullish: Nullish::Neither },
            TypeCertainty::CONCRETE,
            false,
            false,
        ),
        CheckArm::StringLit(value) => (
            ValueType {
                kind: ValueKind::Union(vec![UnionMember::StringLiteral {
                    value: value.clone(),
                    label: None,
                }]),
                nullish: Nullish::Neither,
            },
            TypeCertainty::CONCRETE,
            false,
            false,
        ),
        CheckArm::NumberLit(text) => (
            ValueType {
                kind: ValueKind::Union(vec![UnionMember::NumberLiteral {
                    text: text.clone(),
                    label: None,
                }]),
                nullish: Nullish::Neither,
            },
            TypeCertainty::CONCRETE,
            false,
            false,
        ),
        CheckArm::Json(shape) => (
            ValueType { kind: ValueKind::Json(shape.clone()), nullish: Nullish::Neither },
            TypeCertainty::CONCRETE,
            false,
            false,
        ),
        CheckArm::JsOnly(host, is_fn) => (
            ValueType { kind: ValueKind::JsOnly(host.clone()), nullish: Nullish::Neither },
            TypeCertainty::CONCRETE,
            *is_fn,
            false,
        ),
        CheckArm::AnyOrUnknown | CheckArm::Unresolved => {
            return template.clone();
        }
    };
    declarations::Argument {
        text: template.text.clone(),
        ty,
        lattice,
        is_fn_type,
        is_never,
        prec: TypePrecedence::Atomic,
    }
}

struct ConditionalCtx<'a> {
    source: &'a str,
    scope: &'a TypeLookup<'a>,
    fallback_text: &'a str,
}

fn analyze_conditional(
    cond: &TsConditionalType,
    source: &str,
    scope: Option<&TypeLookup<'_>>,
) -> TypeAnalysis {
    let fallback_text = render_type(&TsType::TsConditionalType(cond.clone()), source, scope);
    if let TsType::TsTypeRef(reference) = unparen(&cond.check_type)
        && let Some(scope) = scope
        && let Some(arg) = scope.bound(reference)
        && let TsEntityName::Ident(param) = &reference.type_name
    {
        let ctx = ConditionalCtx { source, scope, fallback_text: &fallback_text };
        return distribute_conditional(cond, &param.sym, arg, &ctx);
    }
    let check = analyze_ast_value(&cond.check_type, source, scope);
    let arms = decompose_analysis(&check);
    let judgments: Vec<_> =
        arms.iter().map(|a| check_extends(a, &cond.extends_type, source, scope)).collect();
    if !judgments.is_empty() && judgments.iter().all(|j| *j == Extends::Always) {
        return analyze_ast_value(&cond.true_type, source, scope);
    }
    if !judgments.is_empty() && judgments.iter().all(|j| *j == Extends::Never) {
        return analyze_ast_value(&cond.false_type, source, scope);
    }
    merge_unknown_branches(cond, source, scope, &fallback_text)
}

fn distribute_conditional(
    cond: &TsConditionalType,
    param_name: &str,
    arg: &declarations::Argument,
    ctx: &ConditionalCtx<'_>,
) -> TypeAnalysis {
    if arg.is_never {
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
    let arms = decompose_argument(arg);
    if arms.is_empty() {
        return analyze_ast_value(&cond.false_type, ctx.source, Some(ctx.scope));
    }
    let results: Vec<_> =
        arms.iter().map(|arm| eval_conditional_arm(cond, (param_name, arg), arm, ctx)).collect();
    merge_analyses(results, ctx.fallback_text)
}

fn eval_conditional_arm(
    cond: &TsConditionalType,
    (param_name, arg): (&str, &declarations::Argument),
    arm: &CheckArm,
    ctx: &ConditionalCtx<'_>,
) -> TypeAnalysis {
    let narrowed = arm_to_argument(arm, arg);
    let frame = Frame { name: param_name, argument: narrowed, parent: ctx.scope.frame() };
    let next_scope = ctx.scope.with_frame(&frame);
    match check_extends(arm, &cond.extends_type, ctx.source, Some(ctx.scope)) {
        Extends::Always => analyze_ast_value(&cond.true_type, ctx.source, Some(&next_scope)),
        Extends::Never => analyze_ast_value(&cond.false_type, ctx.source, Some(&next_scope)),
        Extends::Unknown => {
            merge_unknown_branches(cond, ctx.source, Some(&next_scope), ctx.fallback_text)
        }
    }
}

fn merge_unknown_branches(
    cond: &TsConditionalType,
    source: &str,
    scope: Option<&TypeLookup<'_>>,
    fallback_text: &str,
) -> TypeAnalysis {
    let true_branch = analyze_ast_value(&cond.true_type, source, scope);
    let false_branch = analyze_ast_value(&cond.false_type, source, scope);
    let lattice = join_branch_lattices(&true_branch, &false_branch);
    if true_branch.ty == false_branch.ty {
        return TypeAnalysis {
            ty: true_branch.ty,
            lattice,
            is_fn_type: true_branch.is_fn_type && false_branch.is_fn_type,
            is_never: true_branch.is_never && false_branch.is_never,
        };
    }
    TypeAnalysis {
        ty: ValueType {
            kind: ValueKind::Unknown(fallback_text.to_owned()),
            nullish: Nullish::Neither,
        },
        lattice,
        is_fn_type: false,
        is_never: false,
    }
}

fn join_branch_lattices(left: &TypeAnalysis, right: &TypeAnalysis) -> TypeCertainty {
    if right.is_never {
        left.lattice
    } else if left.is_never {
        right.lattice
    } else {
        left.lattice.join(right.lattice)
    }
}

fn merge_analyses(results: Vec<TypeAnalysis>, fallback_text: &str) -> TypeAnalysis {
    if results.iter().all(|r| r.is_never) && !results.is_empty() {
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
    let kept: Vec<_> = results.into_iter().filter(|r| !r.is_never).collect();
    let lattice = kept.iter().fold(TypeCertainty::NULLISH, |acc, r| acc.join(r.lattice));
    let nullish = kept.iter().fold(Nullish::Neither, |acc, r| acc.union(r.ty.nullish));
    let non_empty: Vec<_> = kept
        .iter()
        .filter(|r| !(r.lattice.is_only_nullish() && r.ty.nullish != Nullish::Neither))
        .collect();
    if non_empty.is_empty() {
        return TypeAnalysis {
            ty: ValueType { kind: ValueKind::Unknown(String::new()), nullish },
            lattice,
            is_fn_type: false,
            is_never: false,
        };
    }
    if let [single] = non_empty.as_slice() {
        return TypeAnalysis {
            ty: ValueType { kind: single.ty.kind.clone(), nullish },
            lattice,
            is_fn_type: single.is_fn_type,
            is_never: false,
        };
    }
    let kind = merge_value_kinds(&non_empty, fallback_text);
    TypeAnalysis { ty: ValueType { kind, nullish }, lattice, is_fn_type: false, is_never: false }
}

fn merge_value_kinds(items: &[&TypeAnalysis], fallback_text: &str) -> ValueKind {
    if let Some((first, tail)) = items.split_first()
        && tail.iter().all(|item| item.ty.kind == first.ty.kind)
    {
        return first.ty.kind.clone();
    }
    if let Some(members) = merge_union_members(items) {
        return ValueKind::Union(members);
    }
    if let [a, b] = items
        && let (Some(sa), Some(sb)) =
            (a.ty.kind.clone().into_shape(None), b.ty.kind.clone().into_shape(None))
        && let Some(one_many) = one_or_many(sa, sb)
    {
        return ValueKind::Json(one_many);
    }
    ValueKind::Unknown(fallback_text.to_owned())
}

fn merge_union_members(items: &[&TypeAnalysis]) -> Option<Vec<UnionMember>> {
    let mut seen = BTreeSet::new();
    let members: Vec<UnionMember> = items
        .iter()
        .map(|item| match &item.ty.kind {
            ValueKind::String => Some(vec![UnionMember::String]),
            ValueKind::Number => Some(vec![UnionMember::Number]),
            ValueKind::Boolean => Some(vec![UnionMember::Boolean]),
            ValueKind::Union(m) | ValueKind::Alias { members: m, .. } => Some(m.clone()),
            ValueKind::Json(_) | ValueKind::JsOnly(_) | ValueKind::Unknown(_) => None,
        })
        .collect::<Option<Vec<_>>>()?
        .into_iter()
        .flatten()
        .filter(|member| crate::claim(&mut seen, member.clone()))
        .collect();
    (!members.is_empty()).then_some(members)
}

fn check_extends(
    arm: &CheckArm,
    extends_type: &TsType,
    source: &str,
    scope: Option<&TypeLookup<'_>>,
) -> Extends {
    let ext = analyze_ast_value(extends_type, source, scope);
    let ext_arms = decompose_analysis(&ext);
    if matches!(unparen(extends_type), TsType::TsKeywordType(k) if k.kind == TsKeywordTypeKind::TsObjectKeyword)
    {
        return extends_object_keyword(arm);
    }
    if ext_arms.iter().any(|e| matches!(e, CheckArm::AnyOrUnknown)) {
        return Extends::Always;
    }
    if ext_arms.iter().any(|e| check_arm_extends(arm, e) == Extends::Always) {
        return Extends::Always;
    }
    if !ext_arms.is_empty() && ext_arms.iter().all(|e| check_arm_extends(arm, e) == Extends::Never)
    {
        return Extends::Never;
    }
    Extends::Unknown
}

fn extends_object_keyword(arm: &CheckArm) -> Extends {
    match arm {
        CheckArm::Json(_) | CheckArm::JsOnly(_, _) => Extends::Always,
        CheckArm::Null
        | CheckArm::Undefined
        | CheckArm::Never
        | CheckArm::String
        | CheckArm::Number
        | CheckArm::Boolean
        | CheckArm::StringLit(_)
        | CheckArm::NumberLit(_) => Extends::Never,
        CheckArm::AnyOrUnknown | CheckArm::Unresolved => Extends::Unknown,
    }
}

fn check_arm_extends(arm: &CheckArm, target: &CheckArm) -> Extends {
    match (arm, target) {
        (CheckArm::AnyOrUnknown | CheckArm::Unresolved, _) | (_, CheckArm::Unresolved) => {
            Extends::Unknown
        }
        (_, CheckArm::AnyOrUnknown)
        | (CheckArm::Never, _)
        | (CheckArm::Null, CheckArm::Null)
        | (CheckArm::Undefined, CheckArm::Undefined)
        | (CheckArm::String | CheckArm::StringLit(_), CheckArm::String)
        | (CheckArm::Number | CheckArm::NumberLit(_), CheckArm::Number)
        | (CheckArm::Boolean, CheckArm::Boolean) => Extends::Always,
        (CheckArm::StringLit(a), CheckArm::StringLit(b)) if a == b => Extends::Always,
        (CheckArm::NumberLit(a), CheckArm::NumberLit(b)) if a == b => Extends::Always,
        (CheckArm::Json(a), CheckArm::Json(b)) if a == b => Extends::Always,
        (CheckArm::JsOnly(a, _), CheckArm::JsOnly(b, _)) if a == b => Extends::Always,
        (CheckArm::Json(_), CheckArm::Json(_)) => Extends::Unknown,
        (CheckArm::JsOnly(a, _), CheckArm::JsOnly(b, _)) if a.kind == b.kind => Extends::Unknown,
        _ => Extends::Never,
    }
}

/// A union of host values has no single typed client projection.
fn host_union(types: &[&TsType], scope: Option<&TypeLookup<'_>>) -> Option<HostKind> {
    match types {
        [] => None,
        [single] => host_kind(single, scope),
        many => many.iter().all(|member| is_host(member, scope)).then_some(HostKind::Opaque),
    }
}

/// The JSON shape of `rest`, or its text when it has none.
fn json_or_unknown(rest: &[&TsType], source: &str, scope: Option<&TypeLookup<'_>>) -> ValueKind {
    shape(rest, source, scope)
        .map(ValueKind::Json)
        .unwrap_or_else(|| ValueKind::Unknown(union_text(rest, source, scope)))
}

/// The named type `ty` refers to, instantiated with its type arguments.
pub(super) fn resolve(
    ty: &TsType,
    source: &str,
    scope: Option<&TypeLookup<'_>>,
) -> Option<declarations::ResolvedType> {
    if let Some(arg) = bound(ty, scope) {
        return Some((arg.text.clone(), arg.ty.clone()));
    }
    let TsType::TsTypeRef(reference) = unparen(ty) else { return None };
    let Arm::Reference(name) = reference_arm(reference, source) else { return None };
    let Some(scope) = scope else {
        return (name == "ReferrerPolicy" && type_arguments(reference).is_empty())
            .then(|| ("ReferrerPolicy".to_owned(), eval::referrer_policy_analysis().ty));
    };
    let arguments: Vec<_> =
        type_arguments(reference).into_iter().map(|arg| scope.argument_ast(arg, source)).collect();
    match scope.lookup_analysis(name, &arguments) {
        LookupOutcome::Resolved { name: Some(resolved_name), analysis } => {
            (!analysis.ty.kind.is_unknown() || analysis.ty.nullish != Nullish::Neither)
                .then_some((resolved_name, analysis.ty))
        }
        LookupOutcome::Unresolved if name == "ReferrerPolicy" && arguments.is_empty() => {
            Some(("ReferrerPolicy".to_owned(), eval::referrer_policy_analysis().ty))
        }
        LookupOutcome::Resolved { name: None, .. }
        | LookupOutcome::OpaqueOrCutoff
        | LookupOutcome::Unresolved => None,
    }
}

/// The JSON shape of union members `types`, null and undefined already
/// removed; `None` when any part is not modelled.
pub(super) fn shape(
    types: &[&TsType],
    source: &str,
    scope: Option<&TypeLookup<'_>>,
) -> Option<JsonShape> {
    let present_arm = |ty: &TsType| {
        bound(ty, scope)
            .map(|arg| arg.ty.kind.clone().into_shape(None))
            .unwrap_or_else(|| single_shape(ty, source, scope))
    };
    match types {
        [single] => present_arm(single),
        [first, second] => one_or_many(present_arm(first)?, present_arm(second)?)
            .or_else(|| literal_union(types, source, scope)),
        _ => literal_union(types, source, scope),
    }
}

/// `OneOrMany` when one shape is an array of the other.
fn one_or_many(first: JsonShape, second: JsonShape) -> Option<JsonShape> {
    match (first, second) {
        (one, JsonShape::Array(many)) | (JsonShape::Array(many), one) if one == *many => {
            Some(JsonShape::OneOrMany(many))
        }
        _ => None,
    }
}

pub(super) fn literal_union(
    types: &[&TsType],
    source: &str,
    scope: Option<&TypeLookup<'_>>,
) -> Option<JsonShape> {
    let arms: Vec<Arm<'_>> = types.iter().map(|member| arm(member, source)).collect();
    let resolved: Vec<_> = types.iter().map(|member| resolve(member, source, scope)).collect();
    union(&arms, &resolved).map(|members| JsonShape::Union { name: None, members })
}

/// Members of a union type, without `null` and `undefined`, and whether any
/// were removed.
pub(super) fn present<'b>(ty: &'b TsType, source: &str) -> (Vec<&'b TsType>, Presence) {
    let members = union_members(ty);
    let count = members.len();
    let rest: Vec<_> = members
        .into_iter()
        .filter(|member| !matches!(arm(member, source), Arm::Null | Arm::Undefined))
        .collect();
    let presence = if rest.len() == count { Presence::Required } else { Presence::Optional };
    (rest, presence)
}

pub(super) fn single_shape(
    ty: &TsType,
    source: &str,
    scope: Option<&TypeLookup<'_>>,
) -> Option<JsonShape> {
    if let Some(arg) = bound(ty, scope) {
        return (arg.ty.nullish == Nullish::Neither)
            .then(|| arg.ty.kind.clone().into_shape(None))
            .flatten();
    }
    let ty = unparen(ty);
    match ty {
        TsType::TsKeywordType(keyword) => match keyword.kind {
            TsKeywordTypeKind::TsStringKeyword => Some(JsonShape::String),
            TsKeywordTypeKind::TsNumberKeyword => Some(JsonShape::Number),
            TsKeywordTypeKind::TsBooleanKeyword => Some(JsonShape::Boolean),
            TsKeywordTypeKind::TsAnyKeyword
            | TsKeywordTypeKind::TsUnknownKeyword
            | TsKeywordTypeKind::TsObjectKeyword
            | TsKeywordTypeKind::TsBigIntKeyword
            | TsKeywordTypeKind::TsSymbolKeyword
            | TsKeywordTypeKind::TsVoidKeyword
            | TsKeywordTypeKind::TsUndefinedKeyword
            | TsKeywordTypeKind::TsNullKeyword
            | TsKeywordTypeKind::TsNeverKeyword
            | TsKeywordTypeKind::TsIntrinsicKeyword => None,
        },
        TsType::TsLitType(lit) => match &lit.lit {
            TsLit::Tpl(_) => eval::evaluate_to_shape(ty, source, scope),
            TsLit::Str(_) | TsLit::Number(_) | TsLit::Bool(_) | TsLit::BigInt(_) => {
                literal_union(&[ty], source, scope)
            }
        },
        TsType::TsUnionOrIntersectionType(TsUnionOrIntersectionType::TsUnionType(_)) => {
            let union = analyze_ast_value(ty, source, scope).ty;
            (union.nullish == Nullish::Neither).then(|| union.kind.into_shape(None)).flatten()
        }
        TsType::TsConditionalType(cond) => {
            let resolved = analyze_conditional(cond, source, scope).ty;
            (resolved.nullish == Nullish::Neither)
                .then(|| resolved.kind.into_shape(None))
                .flatten()
                .or_else(|| eval::evaluate_to_shape(ty, source, scope))
        }
        TsType::TsArrayType(array) => {
            Some(JsonShape::Array(Box::new(single_shape(&array.elem_type, source, scope)?)))
        }
        TsType::TsTupleType(tuple) => tuple_shape(&tuple.elem_types, source, scope),
        TsType::TsTypeLit(literal) => object(&literal.members, source, scope),
        TsType::TsTypeRef(reference) => reference_shape(ty, reference, source, scope),
        TsType::TsTypeQuery(_)
        | TsType::TsUnionOrIntersectionType(_)
        | TsType::TsTypeOperator(_)
        | TsType::TsIndexedAccessType(_)
        | TsType::TsMappedType(_)
        | TsType::TsImportType(_) => eval::evaluate_to_shape(ty, source, scope),
        TsType::TsThisType(_)
        | TsType::TsOptionalType(_)
        | TsType::TsRestType(_)
        | TsType::TsInferType(_)
        | TsType::TsParenthesizedType(_)
        | TsType::TsTypePredicate(_)
        | TsType::TsFnOrConstructorType(_) => None,
    }
}

/// The shape of the type `reference` names; `ty` is the reference itself.
fn reference_shape(
    ty: &TsType,
    reference: &TsTypeRef,
    source: &str,
    scope: Option<&TypeLookup<'_>>,
) -> Option<JsonShape> {
    let arguments = type_arguments(reference);
    match (&reference.type_name, arguments.as_slice()) {
        (TsEntityName::Ident(name), [element])
            if name.sym == "Array" || name.sym == "ReadonlyArray" =>
        {
            Some(JsonShape::Array(Box::new(single_shape(element, source, scope)?)))
        }
        (TsEntityName::Ident(name), [key, value])
            if name.sym == "Record" && is_key(key, source, scope) =>
        {
            Some(JsonShape::Map(Box::new(single_shape(value, source, scope)?)))
        }
        (TsEntityName::Ident(name), []) if name.sym == "String" => Some(JsonShape::String),
        (TsEntityName::Ident(name), []) if name.sym == "Number" => Some(JsonShape::Number),
        (TsEntityName::Ident(name), []) if name.sym == "Boolean" => Some(JsonShape::Boolean),
        _ => alias_shape(ty, source, scope),
    }
}

/// The shape of the alias `ty` resolves to; `None` when it is optional.
fn alias_shape(ty: &TsType, source: &str, scope: Option<&TypeLookup<'_>>) -> Option<JsonShape> {
    let Some((alias, resolved_type)) = resolve(ty, source, scope) else {
        return eval::evaluate_to_shape(ty, source, scope);
    };
    (resolved_type.nullish == Nullish::Neither)
        .then(|| resolved_type.kind.into_shape(Some(alias)))
        .flatten()
}

/// The shape of tuple `elements`, expanding `[...T]` spreads over tuples and trailing arrays.
pub(super) fn tuple_shape(
    elements: &[TsTupleElement],
    source: &str,
    scope: Option<&TypeLookup<'_>>,
) -> Option<JsonShape> {
    if elements.is_empty() || elements.iter().any(|element| element.label.is_some()) {
        return None;
    }
    if let [single] = elements
        && let TsType::TsRestType(rest) = &*single.ty
    {
        return single_rest_shape(rest, source, scope);
    }
    if let [first, last] = elements
        && let TsType::TsRestType(rest) = &*last.ty
        && let Some(shape) = rest_shape(first, rest, source, scope)
    {
        return Some(shape);
    }
    let expanded = expand_tuple_elements(elements, source, scope)?;
    (!expanded.is_empty()).then_some(JsonShape::Tuple(expanded))
}

fn single_rest_shape(
    rest: &TsRestType,
    source: &str,
    scope: Option<&TypeLookup<'_>>,
) -> Option<JsonShape> {
    match single_shape(&rest.type_ann, source, scope)? {
        shape @ (JsonShape::Array(_) | JsonShape::Tuple(_) | JsonShape::Rest { .. }) => Some(shape),
        JsonShape::String
        | JsonShape::Number
        | JsonShape::Boolean
        | JsonShape::Union { .. }
        | JsonShape::Object { .. }
        | JsonShape::Map(_)
        | JsonShape::OneOrMany(_) => None,
    }
}

fn expand_tuple_elements(
    elements: &[TsTupleElement],
    source: &str,
    scope: Option<&TypeLookup<'_>>,
) -> Option<Vec<(JsonShape, Presence)>> {
    let mut seen_optional = false;
    elements
        .iter()
        .map(|element| element_items(element, source, scope))
        .collect::<Option<Vec<_>>>()?
        .into_iter()
        .flatten()
        .map(|(item_shape, presence)| {
            let valid = !seen_optional || presence == Presence::Optional;
            seen_optional |= presence == Presence::Optional;
            valid.then_some((item_shape, presence))
        })
        .collect()
}

fn element_items(
    element: &TsTupleElement,
    source: &str,
    scope: Option<&TypeLookup<'_>>,
) -> Option<Vec<(JsonShape, Presence)>> {
    if let TsType::TsOptionalType(optional) = &*element.ty {
        return Some(vec![(single_shape(&optional.type_ann, source, scope)?, Presence::Optional)]);
    }
    if let TsType::TsRestType(rest) = &*element.ty {
        return match single_shape(&rest.type_ann, source, scope)? {
            JsonShape::Tuple(items) => Some(items),
            JsonShape::String
            | JsonShape::Number
            | JsonShape::Boolean
            | JsonShape::Union { .. }
            | JsonShape::Array(_)
            | JsonShape::Rest { .. }
            | JsonShape::Object { .. }
            | JsonShape::Map(_)
            | JsonShape::OneOrMany(_) => None,
        };
    }
    Some(vec![(single_shape(&element.ty, source, scope)?, Presence::Required)])
}

/// The shape of a tuple `[first, ...rest]`.
fn rest_shape(
    first: &TsTupleElement,
    rest: &TsRestType,
    source: &str,
    scope: Option<&TypeLookup<'_>>,
) -> Option<JsonShape> {
    if matches!(&*first.ty, TsType::TsOptionalType(_) | TsType::TsRestType(_)) {
        return None;
    }
    let JsonShape::Array(rest) = single_shape(&rest.type_ann, source, scope)? else {
        return None;
    };
    Some(JsonShape::Rest { first: Box::new(single_shape(&first.ty, source, scope)?), rest })
}

fn function(ty: &TsType) -> bool {
    matches!(unparen(ty), TsType::TsFnOrConstructorType(TsFnOrConstructorType::TsFnType(_)))
}

fn function_property(ty: &TsType, scope: Option<&TypeLookup<'_>>) -> bool {
    function(ty) || bound(ty, scope).is_some_and(|arg| arg.is_fn_type)
}

/// The key of a method or function-typed property, which cannot be
/// serialized.
fn function_key<'a>(member: &'a TsTypeElement, scope: Option<&TypeLookup<'_>>) -> Option<&'a Expr> {
    match member {
        TsTypeElement::TsMethodSignature(method) => Some(&method.key),
        TsTypeElement::TsGetterSignature(getter) => Some(&getter.key),
        TsTypeElement::TsSetterSignature(setter) => Some(&setter.key),
        TsTypeElement::TsPropertySignature(property)
            if property
                .type_ann
                .as_ref()
                .is_some_and(|ann| function_property(&ann.type_ann, scope)) =>
        {
            Some(&property.key)
        }
        TsTypeElement::TsPropertySignature(_)
        | TsTypeElement::TsCallSignatureDecl(_)
        | TsTypeElement::TsConstructSignatureDecl(_)
        | TsTypeElement::TsIndexSignature(_) => None,
    }
}

pub(super) fn object(
    members: &[TsTypeElement],
    source: &str,
    scope: Option<&TypeLookup<'_>>,
) -> Option<JsonShape> {
    if let [TsTypeElement::TsIndexSignature(index)] = members {
        return index_shape(index, source, scope);
    }
    // Functions cannot be serialized; the data members still can.
    let dropped: Vec<String> = members
        .iter()
        .filter_map(|member| function_key(member, scope))
        .map(|key| text_of(key, source).to_owned())
        .collect();
    let fields = members
        .iter()
        .filter(|member| function_key(member, scope).is_none())
        .map(|member| field(member, source, scope))
        .collect::<Option<Vec<_>>>()?;
    (!fields.is_empty()).then_some(JsonShape::Object { name: None, fields, dropped })
}

/// The map shape of an index signature `{ [key: K]: V }`.
fn index_shape(
    index: &TsIndexSignature,
    source: &str,
    scope: Option<&TypeLookup<'_>>,
) -> Option<JsonShape> {
    let [TsFnParam::Ident(parameter)] = index.params.as_slice() else {
        return None;
    };
    if !is_key(&parameter.type_ann.as_ref()?.type_ann, source, scope) {
        return None;
    }
    Some(JsonShape::Map(Box::new(single_shape(&index.type_ann.as_ref()?.type_ann, source, scope)?)))
}

/// The field a data `member` of an object type stands for.
fn field(member: &TsTypeElement, source: &str, scope: Option<&TypeLookup<'_>>) -> Option<Field> {
    let TsTypeElement::TsPropertySignature(property) = member else {
        return None;
    };
    let name = if let Expr::Ident(id) = &*property.key
        && !property.computed
    {
        id.sym.to_string()
    } else if let Expr::Lit(Lit::Str(value)) = &*property.key {
        value.value.to_string_lossy().into_owned()
    } else {
        return None;
    };
    let ty = &property.type_ann.as_ref()?.type_ann;
    let (types, presence) = present(ty, source);
    let needs_eval = types.iter().any(|arm| {
        let unwrapped = unparen(arm);
        bound(arm, scope).is_some()
            || matches!(unwrapped, TsType::TsConditionalType(_))
            || is_eval_arm(unwrapped)
    });
    let (shape, nullable_argument) = if needs_eval {
        let field_type = analyze_ast_value(ty, source, scope).ty;
        (field_type.kind.into_shape(None)?, field_type.nullish != Nullish::Neither)
    } else {
        (shape(&types, source, scope)?, false)
    };
    let presence =
        if property.optional || nullable_argument { Presence::Optional } else { presence };
    Some(Field { name, shape, presence })
}

/// Whether `ty` can key a JSON object: strings, numbers and their literals.
pub(super) fn is_key(ty: &TsType, source: &str, scope: Option<&TypeLookup<'_>>) -> bool {
    match single_shape(ty, source, scope) {
        Some(JsonShape::String | JsonShape::Number) => true,
        Some(JsonShape::Union { members, .. }) => {
            !members.iter().any(|member| matches!(member, UnionMember::Boolean))
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::super::{
        Field, HostKind, HostValue, JsonShape, Nullish, Presence, UnionMember, ValueKind,
        ValueType, typescript::parse_type,
    };

    fn lit(values: &[&str]) -> ValueKind {
        ValueKind::Union(
            values
                .iter()
                .map(|v| UnionMember::StringLiteral { value: (*v).to_owned(), label: None })
                .collect(),
        )
    }

    #[test]
    fn lowers_type_text() {
        let num = |text: &str| UnionMember::NumberLiteral { text: text.to_owned(), label: None };
        let s = |text: &str| UnionMember::StringLiteral { value: text.to_owned(), label: None };
        let unknown = |text: &str| ValueKind::Unknown(text.to_owned());
        let cases = [
            ("string", ValueKind::String, Nullish::Neither),
            ("number", ValueKind::Number, Nullish::Neither),
            ("boolean", ValueKind::Boolean, Nullish::Neither),
            ("string | undefined", ValueKind::String, Nullish::Undefined),
            ("number | null", ValueKind::Number, Nullish::Null),
            ("(string)", ValueKind::String, Nullish::Neither),
            ("'a' | 'b'", lit(&["a", "b"]), Nullish::Neither),
            ("\n | 'a'\n | 'b'", lit(&["a", "b"]), Nullish::Neither),
            ("\"x\" | 'y' | undefined", lit(&["x", "y"]), Nullish::Undefined),
            (
                "HTMLElement | undefined",
                ValueKind::JsOnly(HostValue {
                    kind: HostKind::Opaque,
                    text: "HTMLElement".to_owned(),
                }),
                Nullish::Undefined,
            ),
            (
                "1 | 2.5 | -3",
                ValueKind::Union(vec![num("1"), num("2.5"), num("-3")]),
                Nullish::Neither,
            ),
            (
                "number | 'any'",
                ValueKind::Union(vec![UnionMember::Number, s("any")]),
                Nullish::Neither,
            ),
            (
                "string | number | undefined",
                ValueKind::Union(vec![UnionMember::String, UnionMember::Number]),
                Nullish::Undefined,
            ),
            (
                "'_self' | '_blank' | string",
                ValueKind::Union(vec![s("_self"), s("_blank"), UnionMember::String]),
                Nullish::Neither,
            ),
            ("string | 'a'", ValueKind::Union(vec![UnionMember::String, s("a")]), Nullish::Neither),
            (
                "boolean | null | 1",
                ValueKind::Union(vec![UnionMember::Boolean, num("1")]),
                Nullish::Null,
            ),
            ("'a' | Date", unknown("'a' | Date"), Nullish::Neither),
            ("undefined", unknown(""), Nullish::Undefined),
            ("String", ValueKind::String, Nullish::Neither),
            ("Number | undefined", ValueKind::Number, Nullish::Undefined),
            ("Boolean", ValueKind::Boolean, Nullish::Neither),
            (
                "string[] | undefined",
                ValueKind::Json(JsonShape::Array(Box::new(JsonShape::String))),
                Nullish::Undefined,
            ),
            ("'a' |", unknown("'a' |"), Nullish::Neither),
        ];
        let actual = cases.iter().map(|(text, ..)| parse_type(text)).collect::<Vec<_>>();
        let expected = cases
            .into_iter()
            .map(|(_, kind, nullish)| ValueType { kind, nullish })
            .collect::<Vec<_>>();
        assert_eq!(actual, expected);
    }

    #[test]
    fn lowers_json_shapes() {
        let json = |shape: JsonShape| ValueKind::Json(shape);
        let array = |shape: JsonShape| JsonShape::Array(Box::new(shape));
        let literals = JsonShape::Union {
            name: None,
            members: vec![
                UnionMember::StringLiteral { value: "a".to_owned(), label: None },
                UnionMember::StringLiteral { value: "b".to_owned(), label: None },
            ],
        };
        let cases = [
            ("Array<number>", json(array(JsonShape::Number))),
            ("ReadonlyArray<boolean>", json(array(JsonShape::Boolean))),
            ("string[][]", json(array(array(JsonShape::String)))),
            ("('a' | 'b')[]", json(array(literals))),
            (
                "[string, number]",
                json(JsonShape::Tuple(vec![
                    (JsonShape::String, Presence::Required),
                    (JsonShape::Number, Presence::Required),
                ])),
            ),
            (
                "[string, number?]",
                json(JsonShape::Tuple(vec![
                    (JsonShape::String, Presence::Required),
                    (JsonShape::Number, Presence::Optional),
                ])),
            ),
            (
                "[string, ...number[]]",
                json(JsonShape::Rest {
                    first: Box::new(JsonShape::String),
                    rest: Box::new(JsonShape::Number),
                }),
            ),
            ("string | string[]", json(JsonShape::OneOrMany(Box::new(JsonShape::String)))),
            ("number[] | number", json(JsonShape::OneOrMany(Box::new(JsonShape::Number)))),
            ("Record<string, number>", json(JsonShape::Map(Box::new(JsonShape::Number)))),
            ("Record<'a' | 'b', string>", json(JsonShape::Map(Box::new(JsonShape::String)))),
            ("{ [key: string]: boolean }", json(JsonShape::Map(Box::new(JsonShape::Boolean)))),
            ("{ [key: number]: string }", json(JsonShape::Map(Box::new(JsonShape::String)))),
            ("Boolean[]", json(array(JsonShape::Boolean))),
            ("readonly string[]", json(array(JsonShape::String))),
        ];
        let actual = cases.iter().map(|(text, _)| parse_type(text)).collect::<Vec<_>>();
        let expected = cases
            .into_iter()
            .map(|(_, kind)| ValueType { kind, nullish: Nullish::Neither })
            .collect::<Vec<_>>();
        assert_eq!(actual, expected);
    }

    #[test]
    fn lowers_json_objects_and_js_only_types() {
        let json = |shape: JsonShape| ValueKind::Json(shape);
        let array = |shape: JsonShape| JsonShape::Array(Box::new(shape));
        let field = |name: &str, shape: JsonShape, presence: Presence| Field {
            name: name.to_owned(),
            shape,
            presence,
        };
        let literals = JsonShape::Union {
            name: None,
            members: vec![
                UnionMember::StringLiteral { value: "a".to_owned(), label: None },
                UnionMember::StringLiteral { value: "b".to_owned(), label: None },
            ],
        };
        let cases = [
            (
                "{ a: string; 'b-c'?: number; d: boolean | null }",
                json(JsonShape::Object {
                    name: None,
                    fields: vec![
                        field("a", JsonShape::String, Presence::Required),
                        field("b-c", JsonShape::Number, Presence::Optional),
                        field("d", JsonShape::Boolean, Presence::Optional),
                    ],
                    dropped: Vec::new(),
                }),
            ),
            (
                "Array<{ id: string; tags?: ('a' | 'b')[] }>",
                json(array(JsonShape::Object {
                    name: None,
                    fields: vec![
                        field("id", JsonShape::String, Presence::Required),
                        field("tags", array(literals), Presence::Optional),
                    ],
                    dropped: Vec::new(),
                })),
            ),
            (
                "{ a: readonly number[] }",
                json(JsonShape::Object {
                    name: None,
                    fields: vec![field("a", array(JsonShape::Number), Presence::Required)],
                    dropped: Vec::new(),
                }),
            ),
            (
                "Element[]",
                ValueKind::JsOnly(HostValue {
                    kind: HostKind::Opaque,
                    text: "Element[]".to_owned(),
                }),
            ),
            (
                "() => void",
                ValueKind::JsOnly(HostValue {
                    kind: HostKind::Function,
                    text: "() => void".to_owned(),
                }),
            ),
            (
                "Promise<void> | HTMLInputElement",
                ValueKind::JsOnly(HostValue {
                    kind: HostKind::Opaque,
                    text: "Promise<void> | HTMLInputElement".to_owned(),
                }),
            ),
            (
                "Array<Date>",
                ValueKind::JsOnly(HostValue {
                    kind: HostKind::Opaque,
                    text: "Array<Date>".to_owned(),
                }),
            ),
            ("{ f(): void }", ValueKind::Unknown("{ f(): void }".to_owned())),
            (
                "{ a: string; f(): void; g?: () => void }",
                json(JsonShape::Object {
                    name: None,
                    fields: vec![field("a", JsonShape::String, Presence::Required)],
                    dropped: vec!["f".to_owned(), "g".to_owned()],
                }),
            ),
            ("[...string[], number]", ValueKind::Unknown("[...string[], number]".to_owned())),
            ("string | number[]", ValueKind::Unknown("string | number[]".to_owned())),
        ];
        let actual = cases.iter().map(|(text, _)| parse_type(text)).collect::<Vec<_>>();
        let expected = cases
            .into_iter()
            .map(|(_, kind)| ValueType { kind, nullish: Nullish::Neither })
            .collect::<Vec<_>>();
        assert_eq!(actual, expected);
    }

    #[rstest::rstest]
    #[case::double_quote_before_function_and_undefined(
        r#""a'b" | function | undefined"#,
        ValueKind::Unknown(r#""a'b" | function"#.to_owned()),
        Nullish::Undefined,
    )]
    #[case::escaped_single_before_function_and_undefined(
        r"'a\'b' | function | undefined",
        ValueKind::Unknown(r"'a\'b' | function".to_owned()),
        Nullish::Undefined,
    )]
    #[case::readonly_tuple(
        "readonly [string, number]",
        ValueKind::Json(JsonShape::Tuple(vec![
            (JsonShape::String, Presence::Required),
            (JsonShape::Number, Presence::Required),
        ])),
        Nullish::Neither,
    )]
    #[case::direct_conditional_true(
        "'a' extends string ? number : boolean",
        ValueKind::Number,
        Nullish::Neither
    )]
    #[case::direct_conditional_false(
        "'a' extends number ? string : boolean",
        ValueKind::Boolean,
        Nullish::Neither
    )]
    fn lowers_quote_parity_readonly_and_direct_conditionals(
        #[case] input: &str,
        #[case] kind: ValueKind,
        #[case] nullish: Nullish,
    ) {
        assert_eq!(parse_type(input), ValueType { kind, nullish });
    }

    #[rstest::rstest]
    #[case::rest_tuple_spread(
        "List<[string, number]>",
        ValueType {
            kind: ValueKind::Json(JsonShape::Tuple(vec![
                (JsonShape::String, Presence::Required),
                (JsonShape::Number, Presence::Required),
            ])),
            nullish: Nullish::Neither,
        },
    )]
    #[case::rest_array_spread(
        "List<string[]>",
        ValueType {
            kind: ValueKind::Json(JsonShape::Array(Box::new(JsonShape::String))),
            nullish: Nullish::Neither,
        },
    )]
    #[case::tail_rest_tuple(
        "Tail<number, [string, boolean]>",
        ValueType {
            kind: ValueKind::Json(JsonShape::Tuple(vec![
                (JsonShape::Number, Presence::Required),
                (JsonShape::String, Presence::Required),
                (JsonShape::Boolean, Presence::Required),
            ])),
            nullish: Nullish::Neither,
        },
    )]
    #[case::non_null_conditional(
        "NonNull<string | null | undefined>",
        ValueType { kind: ValueKind::String, nullish: Nullish::Neither },
    )]
    #[case::non_null_union_literals(
        "NonNull<'a' | 'b' | null>",
        ValueType {
            kind: ValueKind::Alias {
                name: "NonNullABNull".to_owned(),
                members: vec![
                    UnionMember::StringLiteral { value: "a".to_owned(), label: None },
                    UnionMember::StringLiteral { value: "b".to_owned(), label: None },
                ],
            },
            nullish: Nullish::Neither,
        },
    )]
    #[case::non_null_union_with_never_arm(
        "string | NonNull<null>",
        ValueType { kind: ValueKind::String, nullish: Nullish::Neither },
    )]
    fn lowers_generic_rest_tuples_and_conditionals(
        #[case] expr: &str,
        #[case] expected: ValueType,
    ) {
        use std::path::Path;

        use super::super::typescript::{TypeLookup, parse_in};
        use crate::manifest::declarations::{self, Declarations};

        let defs = declarations::parse(
            "type List<T> = [...T];
             type Tail<H, T> = [H, ...T];
             type NonNull<T> = T extends null | undefined ? never : T;",
            |_| declarations::Resolution::Nowhere(None),
        );
        let package =
            Declarations::new(Path::new("").into(), [("a.d.ts".into(), defs)].into(), None, None);
        let scope = TypeLookup::new(&package, Path::new("a.d.ts"), &[]);
        assert_eq!(parse_in(expr, Some(&scope)), expected);
    }

    fn parse_dts(file: &str, dts: &str, expr: &str) -> ValueType {
        use std::path::Path;

        use super::super::typescript::{TypeLookup, parse_in};
        use crate::manifest::declarations::{self, Declarations};

        let defs = declarations::parse(dts, |_| declarations::Resolution::Nowhere(None));
        let package =
            Declarations::new(Path::new("").into(), [(file.into(), defs)].into(), None, None);
        let scope = TypeLookup::new(&package, Path::new(file), &[]);
        parse_in(expr, Some(&scope))
    }

    fn str_lit(value: &str) -> UnionMember {
        UnionMember::StringLiteral { value: value.to_owned(), label: None }
    }

    fn num_lit(text: &str) -> UnionMember {
        UnionMember::NumberLiteral { text: text.to_owned(), label: None }
    }

    fn alias_ty(name: &str, members: Vec<UnionMember>) -> ValueType {
        ValueType {
            kind: ValueKind::Alias { name: name.to_owned(), members },
            nullish: Nullish::Neither,
        }
    }

    #[test]
    fn lowers_typeof_const_arrays_and_keyof_lookups() {
        let dts = r#"
            declare const SPINNER_SIZES: readonly ["xl", "l", "m", "s", "xs", "2xs"];
            type SpinnerSize = (typeof SPINNER_SIZES)[number];
            const SIZES = ["sm", "md"] as const;
            type ConstSize = (typeof SIZES)[number];

            type Tokens = {
                typography: {
                    fontSize: { xs: string; m: string; l: string };
                    fontWeight: { 400: number; 500: number; 600: number };
                };
            };
            type FontSizes = keyof Tokens["typography"]["fontSize"];
            type FontWeights = keyof Tokens["typography"]["fontWeight"];
        "#;
        assert_eq!(
            parse_dts("a.d.ts", dts, "SpinnerSize"),
            alias_ty(
                "SpinnerSize",
                ["xl", "l", "m", "s", "xs", "2xs"].into_iter().map(str_lit).collect()
            ),
        );
        assert_eq!(
            parse_dts("a.d.ts", dts, "ConstSize"),
            alias_ty("ConstSize", vec![str_lit("sm"), str_lit("md")]),
        );
        assert_eq!(
            parse_dts("a.d.ts", dts, "FontSizes"),
            alias_ty("FontSizes", vec![str_lit("xs"), str_lit("m"), str_lit("l")]),
        );
        assert_eq!(
            parse_dts("a.d.ts", dts, "FontWeights"),
            alias_ty("FontWeights", vec![num_lit("400"), num_lit("500"), num_lit("600")]),
        );
    }

    #[test]
    fn lowers_template_literals_and_open_string_unions() {
        let dts = r#"
            type Gap = "s" | "m" | (string & {});
            type CssVariable = `var(--${string})`;
            type TagCombo = `${"xs" | "sm"}-${"red" | "blue"}`;
        "#;
        assert_eq!(
            parse_dts("a.d.ts", dts, "Gap"),
            alias_ty("Gap", vec![str_lit("s"), str_lit("m"), UnionMember::String]),
        );
        assert_eq!(
            parse_dts("a.d.ts", dts, "CssVariable"),
            ValueType { kind: ValueKind::String, nullish: Nullish::Neither },
        );
        assert_eq!(
            parse_dts("a.d.ts", dts, "TagCombo"),
            alias_ty(
                "TagCombo",
                vec![str_lit("xs-red"), str_lit("xs-blue"), str_lit("sm-red"), str_lit("sm-blue")],
            ),
        );
    }

    #[test]
    fn lowers_object_and_string_utility_types() {
        let dts = r#"
            interface Base { a: "one"; extra: number }
            interface Derived extends Base { b: "two" }
            type Picked = Pick<Derived, "a" | "b">;
            type Omitted = Omit<Derived, "extra">;
            type PartialObj = Partial<{ req: string }>;
            type RequiredObj = Required<{ opt?: boolean }>;
            type OnlyB = Extract<"a" | "b" | number, string>;
            type Upper = Uppercase<"left" | "right">;
        "#;
        let expected_obj = |name: &str| ValueType {
            kind: ValueKind::Json(JsonShape::Object {
                name: Some(name.to_owned()),
                fields: vec![
                    Field {
                        name: "a".to_owned(),
                        shape: JsonShape::Union { name: None, members: vec![str_lit("one")] },
                        presence: Presence::Required,
                    },
                    Field {
                        name: "b".to_owned(),
                        shape: JsonShape::Union { name: None, members: vec![str_lit("two")] },
                        presence: Presence::Required,
                    },
                ],
                dropped: Vec::new(),
            }),
            nullish: Nullish::Neither,
        };
        assert_eq!(parse_dts("a.d.ts", dts, "Picked"), expected_obj("Picked"));
        assert_eq!(parse_dts("a.d.ts", dts, "Omitted"), expected_obj("Omitted"));
        assert_eq!(
            parse_dts("a.d.ts", dts, "PartialObj"),
            ValueType {
                kind: ValueKind::Json(JsonShape::Object {
                    name: Some("PartialObj".to_owned()),
                    fields: vec![Field {
                        name: "req".to_owned(),
                        shape: JsonShape::String,
                        presence: Presence::Optional,
                    }],
                    dropped: Vec::new(),
                }),
                nullish: Nullish::Neither,
            },
        );
        assert_eq!(
            parse_dts("a.d.ts", dts, "RequiredObj"),
            ValueType {
                kind: ValueKind::Json(JsonShape::Object {
                    name: Some("RequiredObj".to_owned()),
                    fields: vec![Field {
                        name: "opt".to_owned(),
                        shape: JsonShape::Boolean,
                        presence: Presence::Required,
                    }],
                    dropped: Vec::new(),
                }),
                nullish: Nullish::Neither,
            },
        );
        assert_eq!(
            parse_dts("a.d.ts", dts, "OnlyB"),
            alias_ty("OnlyB", vec![str_lit("a"), str_lit("b")])
        );
        assert_eq!(
            parse_dts("a.d.ts", dts, "Upper"),
            alias_ty("Upper", vec![str_lit("LEFT"), str_lit("RIGHT")])
        );
    }

    #[test]
    fn lowers_intrinsic_and_shadowed_referrer_policy() {
        let ref_members = match super::eval::referrer_policy_analysis().ty.kind {
            ValueKind::Union(members) => Some(members),
            ValueKind::String
            | ValueKind::Number
            | ValueKind::Boolean
            | ValueKind::Alias { .. }
            | ValueKind::Json(_)
            | ValueKind::JsOnly(_)
            | ValueKind::Unknown(_) => None,
        }
        .unwrap();
        assert_eq!(
            parse_dts("a.d.ts", "", "ReferrerPolicy"),
            alias_ty("ReferrerPolicy", ref_members)
        );
        assert_eq!(
            parse_dts("b.d.ts", "type ReferrerPolicy = 'strict';", "ReferrerPolicy"),
            alias_ty("ReferrerPolicy", vec![str_lit("strict")]),
        );
    }

    const TOCHKA_TOKENS_DTS: &str = r#"
        type Primitive = string | boolean | number | null | undefined;
        type CssVariable = `var(--${string})`;
        type MapLeafNodes<Obj, LeafType> = {
            [Prop in keyof Obj]: Obj[Prop] extends Primitive
                ? LeafType
                : Obj[Prop] extends Record<string | number, any>
                    ? MapLeafNodes<Obj[Prop], LeafType>
                    : never;
        };
        declare const themeContract: {
            primitive: {
                brand: { 100: null; 200: null };
                neutral: { 50: null };
            };
            marketing: { hero: null };
            border: { subtle: null };
        };
        type ThemeTokens<Value = CssVariable> = MapLeafNodes<typeof themeContract, Value>;
        type Leaves<T> = T extends object
            ? {
                [K in keyof T]: `${Exclude<K, symbol>}${Leaves<T[K]> extends never ? "" : `.${Leaves<T[K]>}`}`;
            }[keyof T]
            : never;
        type Paths<T> = T extends object
            ? { [K in keyof T]: `${Exclude<K, symbol>}${"" | `.${Paths<T[K]>}`}` }[keyof T]
            : never;
        type DeepPickPath<T, P extends string> = P extends `${infer Head}.${infer Tail}`
            ? Head extends keyof T
                ? { [K in Head]: DeepPickPath<T[K], Tail> }
                : never
            : P extends keyof T
                ? { [K in P]: T[K] }
                : never;
        type DeepPickMapped<T, K> = {
            [P in keyof T as P extends K ? P : K extends `${Exclude<P, symbol>}.${string}` ? P : never]:
                P extends K
                    ? T[P]
                    : DeepPickMapped<T[P], K extends `${Exclude<P, symbol>}.${infer Rest}` ? Rest : never>
        };
        type Colors = Leaves<ThemeTokens>;
        type PickColorsPath<T extends Paths<ThemeTokens>> = Leaves<DeepPickPath<ThemeTokens, T>>;
        type PickColorsMapped<T extends Paths<ThemeTokens>> = Leaves<DeepPickMapped<ThemeTokens, T>>;
        type TopPaths = Paths<ThemeTokens>;
    "#;

    #[test]
    fn lowers_tochka_token_leaves_and_top_paths() {
        assert_eq!(
            parse_dts("tokens.d.ts", TOCHKA_TOKENS_DTS, "Colors"),
            alias_ty(
                "Colors",
                vec![
                    str_lit("primitive.brand.100"),
                    str_lit("primitive.brand.200"),
                    str_lit("primitive.neutral.50"),
                    str_lit("marketing.hero"),
                    str_lit("border.subtle"),
                ],
            ),
        );
        assert_eq!(
            parse_dts("tokens.d.ts", TOCHKA_TOKENS_DTS, "TopPaths"),
            alias_ty(
                "TopPaths",
                vec![
                    str_lit("primitive"),
                    str_lit("primitive.brand"),
                    str_lit("primitive.brand.100"),
                    str_lit("primitive.brand.200"),
                    str_lit("primitive.neutral"),
                    str_lit("primitive.neutral.50"),
                    str_lit("marketing"),
                    str_lit("marketing.hero"),
                    str_lit("border"),
                    str_lit("border.subtle"),
                ],
            ),
        );
    }

    #[test]
    fn lowers_tochka_deep_pick_variants() {
        assert_eq!(
            parse_dts(
                "tokens.d.ts",
                TOCHKA_TOKENS_DTS,
                "PickColorsPath<'primitive.brand' | 'marketing'>"
            ),
            alias_ty(
                "PickColorsPathPrimitiveBrandMarketing",
                vec![
                    str_lit("primitive.brand.100"),
                    str_lit("primitive.brand.200"),
                    str_lit("marketing.hero")
                ],
            ),
        );
        assert_eq!(
            parse_dts(
                "tokens.d.ts",
                TOCHKA_TOKENS_DTS,
                "PickColorsMapped<'primitive' | 'marketing'>"
            ),
            alias_ty(
                "PickColorsMappedPrimitiveMarketing",
                vec![
                    str_lit("primitive.brand.100"),
                    str_lit("primitive.brand.200"),
                    str_lit("primitive.neutral.50"),
                    str_lit("marketing.hero"),
                ],
            ),
        );
        assert_eq!(
            parse_dts(
                "tokens.d.ts",
                TOCHKA_TOKENS_DTS,
                "PickColorsMapped<'primitive.neutral' | 'marketing'>"
            ),
            alias_ty(
                "PickColorsMappedPrimitiveNeutralMarketing",
                vec![str_lit("primitive.neutral.50"), str_lit("marketing.hero")],
            ),
        );
    }

    #[test]
    fn eval_keys_distinguish_generic_object_instantiations_and_long_unions() {
        let dts = r#"
            type Boxed<T> = { value: T };
            type Both = Boxed<"a"> | Boxed<"b">;
            type BothValues = Both["value"];
            type ReadVal<B> = B extends { value: string } ? B["value"] : never;
            type ReadBoth = ReadVal<Boxed<"a">> | ReadVal<Boxed<"b">>;
            type LookupSig<R> = R[string];
            type Sigs = LookupSig<Record<string, "x">> | LookupSig<Record<string, "y">>;
            type Twenty =
                | "v01" | "v02" | "v03" | "v04" | "v05" | "v06" | "v07" | "v08"
                | "v09" | "v10" | "v11" | "v12" | "v13" | "v14" | "v15" | "v16"
                | "v17" | "v18" | "v19" | "v20";
            type TailMember<U> = Extract<U, "v17" | "v20">;
            type TailA = TailMember<Twenty | "extra-a">;
            type TailB = TailMember<Twenty | "extra-b">;
            type Has<U, K> = K extends U ? "yes" : "no";
            type CheckExtraB = Has<Twenty | "extra-a", "extra-b">;
        "#;
        assert_eq!(
            parse_dts("a.d.ts", dts, "BothValues"),
            alias_ty("BothValues", vec![str_lit("a"), str_lit("b")])
        );
        assert_eq!(
            parse_dts("a.d.ts", dts, "ReadBoth"),
            alias_ty("ReadBoth", vec![str_lit("a"), str_lit("b")])
        );
        assert_eq!(
            parse_dts("a.d.ts", dts, "Sigs"),
            alias_ty("Sigs", vec![str_lit("x"), str_lit("y")])
        );
        assert_eq!(
            parse_dts("a.d.ts", dts, "TailA"),
            alias_ty("TailA", vec![str_lit("v17"), str_lit("v20")])
        );
        assert_eq!(
            parse_dts("a.d.ts", dts, "TailB"),
            alias_ty("TailB", vec![str_lit("v17"), str_lit("v20")])
        );
        assert_eq!(
            parse_dts("a.d.ts", dts, "CheckExtraB"),
            alias_ty("CheckExtraB", vec![str_lit("no")])
        );
    }

    #[test]
    fn handles_index_signatures_mixed_literals_and_open_mapped_records() {
        let dts = r#"
            type Mixed = { a: "one"; [key: string]: string | number };
            type MixedProp = Mixed["a"];
            type MixedKeys = keyof Mixed;
            type NumIndexedWithNamed = { a: "only"; [key: number]: boolean };
            type NamedFromNumIndexed = NumIndexedWithNamed["a"];
            type RecLookup = Record<string, number>[string];
            type NumRecLookup = Record<number, boolean>[number];
            type MappedFromRec = { [K in keyof Record<string, number>]: boolean };
            type KeyofPartialRec = keyof Partial<Record<string, number>>;
            type KeyofOmitRec = keyof Omit<Record<string, number>, "a">;
        "#;
        assert_eq!(
            parse_dts("a.d.ts", dts, "MixedProp"),
            alias_ty("MixedProp", vec![str_lit("one")])
        );
        assert_eq!(
            parse_dts("a.d.ts", dts, "Mixed"),
            ValueType { kind: ValueKind::Unknown("Mixed".to_owned()), nullish: Nullish::Neither }
        );
        assert_eq!(
            parse_dts("a.d.ts", dts, "MixedKeys"),
            alias_ty("MixedKeys", vec![UnionMember::String, UnionMember::Number])
        );
        assert_eq!(
            parse_dts("a.d.ts", dts, "NamedFromNumIndexed"),
            alias_ty("NamedFromNumIndexed", vec![str_lit("only")])
        );
        assert_eq!(
            parse_dts("a.d.ts", dts, "RecLookup"),
            ValueType { kind: ValueKind::Number, nullish: Nullish::Neither }
        );
        assert_eq!(
            parse_dts("a.d.ts", dts, "NumRecLookup"),
            ValueType { kind: ValueKind::Boolean, nullish: Nullish::Neither }
        );
        assert_eq!(
            parse_dts("a.d.ts", dts, "MappedFromRec"),
            ValueType {
                kind: ValueKind::Json(JsonShape::Map(Box::new(JsonShape::Boolean))),
                nullish: Nullish::Neither,
            }
        );
        assert_eq!(
            parse_dts("a.d.ts", dts, "KeyofPartialRec"),
            ValueType {
                kind: ValueKind::Unknown("KeyofPartialRec".to_owned()),
                nullish: Nullish::Neither
            }
        );
        assert_eq!(
            parse_dts("a.d.ts", dts, "KeyofOmitRec"),
            ValueType {
                kind: ValueKind::Unknown("KeyofOmitRec".to_owned()),
                nullish: Nullish::Neither
            }
        );
    }
}

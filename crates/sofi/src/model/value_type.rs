//! Lowers TypeScript types to the value types and JSON shapes used by the generator.

use swc_ecma_ast::{
    Expr, Lit, TsEntityName, TsFnOrConstructorType, TsFnParam, TsIndexSignature, TsKeywordTypeKind,
    TsRestType, TsTupleElement, TsType, TsTypeElement, TsTypeRef, TsUnionOrIntersectionType,
};

use super::{
    Field, HostKind, HostValue, JsonShape, Nullish, Presence, UnionMember, ValueKind, ValueType,
    typescript::{
        Arm, TypeLookup, arm, flatten_union, reference_arm, text_of, type_arguments, union,
        union_members, unparen, with_type,
    },
};
use crate::manifest::declarations;

/// Splits a union with host-type members into the rest (`None` when nothing
/// is left; `null` and `undefined` stay with the rest) and the host part,
/// each as TS text; `None` when no member is a host type.
pub(super) fn split_host(
    text: &str,
    scope: Option<&TypeLookup<'_>>,
) -> Option<(Option<String>, String)> {
    with_type(text, |ty, source| {
        let (host, rest): (Vec<_>, Vec<_>) =
            union_members(ty).into_iter().partition(|member| is_host(member, scope));
        let renderable = rest
            .iter()
            .any(|member| !matches!(arm(member, source), Arm::Null | Arm::Undefined))
            .then(|| union_text(&rest, source));
        (!host.is_empty()).then(|| (renderable, union_text(&host, source)))
    })
    .flatten()
}

/// The source texts of `types` joined as a TS union.
fn union_text(types: &[&TsType], source: &str) -> String {
    types.iter().map(|member| text_of(*member, source)).collect::<Vec<_>>().join(" | ")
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
            | "Element" | "Date",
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

pub(super) fn lower(ty: &TsType, source: &str, scope: Option<&TypeLookup<'_>>) -> ValueType {
    let members: Vec<_> = flatten_union(ty)
        .into_iter()
        .map(|member| {
            let resolved_type = resolve(member, source, scope);
            let (empty, only_empty) = match (arm(member, source), &resolved_type) {
                (Arm::Null, _) => (Nullish::Null, true),
                (Arm::Undefined, _) => (Nullish::Undefined, true),
                (_, Some((_, alias))) => (
                    alias.nullish,
                    matches!(&alias.kind, ValueKind::Unknown(text) if text.is_empty()),
                ),
                _ => (Nullish::Neither, false),
            };
            (empty, (!only_empty).then_some((member, resolved_type)))
        })
        .collect();
    let nullish = members.iter().fold(Nullish::Neither, |all, (empty, _)| all.union(*empty));
    let (rest, resolved): (Vec<_>, Vec<_>) =
        members.into_iter().filter_map(|(_, present)| present).unzip();
    let arms: Vec<Arm<'_>> = rest.iter().map(|member| arm(member, source)).collect();
    let kind = match (arms.as_slice(), resolved.as_slice()) {
        (_, [Some((_, resolved_type))])
            if rest.first().and_then(|arm| bound(arm, scope)).is_some() =>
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
            ValueKind::Unknown(_) => ValueKind::Unknown(union_text(&rest, source)),
        },
        ([Arm::String], _) => ValueKind::String,
        ([Arm::Number], _) => ValueKind::Number,
        ([Arm::Boolean], _) => ValueKind::Boolean,
        _ => match host_union(&rest, scope) {
            Some(kind) => {
                let text = union_text(&rest, source);
                ValueKind::JsOnly(HostValue {
                    kind,
                    text: scope.map(|scope| scope.spelling(&text)).unwrap_or(text),
                })
            }
            None => union(&arms, &resolved)
                .map(ValueKind::Union)
                .unwrap_or_else(|| json_or_unknown(&rest, source, scope)),
        },
    };
    ValueType { kind, nullish }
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
        .unwrap_or_else(|| ValueKind::Unknown(union_text(rest, source)))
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
    let scope = scope?;
    let TsType::TsTypeRef(reference) = unparen(ty) else { return None };
    let Arm::Reference(name) = reference_arm(reference, source) else { return None };
    let arguments: Vec<_> = type_arguments(reference)
        .into_iter()
        .map(|argument| text_of(argument, source).to_owned())
        .collect();
    scope.lookup(name, &arguments)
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
        TsType::TsLitType(_) => literal_union(&[ty], source, scope),
        TsType::TsUnionOrIntersectionType(TsUnionOrIntersectionType::TsUnionType(_)) => {
            let union = lower(ty, source, scope);
            (union.nullish == Nullish::Neither).then(|| union.kind.into_shape(None)).flatten()
        }
        TsType::TsArrayType(array) => {
            Some(JsonShape::Array(Box::new(single_shape(&array.elem_type, source, scope)?)))
        }
        TsType::TsTupleType(tuple) => tuple_shape(&tuple.elem_types, source, scope),
        TsType::TsTypeLit(literal) => object(&literal.members, source, scope),
        TsType::TsTypeRef(reference) => reference_shape(ty, reference, source, scope),
        TsType::TsThisType(_)
        | TsType::TsTypeQuery(_)
        | TsType::TsOptionalType(_)
        | TsType::TsRestType(_)
        | TsType::TsUnionOrIntersectionType(_)
        | TsType::TsConditionalType(_)
        | TsType::TsInferType(_)
        | TsType::TsParenthesizedType(_)
        | TsType::TsTypeOperator(_)
        | TsType::TsIndexedAccessType(_)
        | TsType::TsMappedType(_)
        | TsType::TsTypePredicate(_)
        | TsType::TsImportType(_)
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
    let (alias, resolved_type) = resolve(ty, source, scope)?;
    if resolved_type.nullish != Nullish::Neither {
        return None;
    }
    resolved_type.kind.into_shape(Some(alias))
}

/// The shape of tuple `elements`; labelled elements are not modelled.
pub(super) fn tuple_shape(
    elements: &[TsTupleElement],
    source: &str,
    scope: Option<&TypeLookup<'_>>,
) -> Option<JsonShape> {
    if elements.iter().any(|element| element.label.is_some()) {
        return None;
    }
    if let [first, last] = elements
        && let TsType::TsRestType(rest) = &*last.ty
    {
        return rest_shape(first, rest, source, scope);
    }
    elements
        .iter()
        .map(|element| element_shape(element, source, scope))
        .collect::<Option<Vec<_>>>()
        .filter(|elements| !elements.is_empty())
        .map(JsonShape::Tuple)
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

/// The shape and presence of one tuple element; a rest element is not modelled.
fn element_shape(
    element: &TsTupleElement,
    source: &str,
    scope: Option<&TypeLookup<'_>>,
) -> Option<(JsonShape, Presence)> {
    if let TsType::TsOptionalType(optional) = &*element.ty {
        Some((single_shape(&optional.type_ann, source, scope)?, Presence::Optional))
    } else if matches!(&*element.ty, TsType::TsRestType(_)) {
        None
    } else {
        Some((single_shape(&element.ty, source, scope)?, Presence::Required))
    }
}

fn function(ty: &TsType) -> bool {
    matches!(unparen(ty), TsType::TsFnOrConstructorType(TsFnOrConstructorType::TsFnType(_)))
}

fn function_property(ty: &TsType, scope: Option<&TypeLookup<'_>>) -> bool {
    function(ty)
        || bound(ty, scope).and_then(host_value).is_some_and(|host| {
            with_type(&host.text, |resolved, _| function(resolved)) == Some(true)
        })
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
    let (shape, nullable_argument) = if types.iter().any(|arm| bound(arm, scope).is_some()) {
        let field_type = lower(ty, source, scope);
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
}

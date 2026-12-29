//! Lower evaluated values to host types, JSON shapes and certainty.

use sofi_codegen::ir::{
    Field, HostKind, HostValue, JsonShape, Nullish, Presence, UnionMember, ValueKind, ValueType,
};

use crate::model::{
    TypeCertainty,
    eval::{
        EvalState, MAX_EVAL_DEPTH, charge_steps,
        index::{IndexKey, index_key},
        ir::{
            EvalObject, EvalTupleElem, EvalType, ObjectLayer, TupleKind, flatten_eval_union,
            make_union,
        },
        object,
    },
    typescript::{HostArms, TypeAnalysis},
};

pub(in crate::model::eval) fn to_type_analysis<'a>(
    value: EvalType<'a>,
    fallback: impl FnOnce() -> String,
    alias_hint: Option<String>,
    state: &mut EvalState<'_, 'a>,
) -> TypeAnalysis {
    if matches!(value, EvalType::Never) {
        return TypeAnalysis {
            hosts: HostArms::None,
            ty: ValueType {
                kind: ValueKind::Unknown("never".to_owned()),
                nullish: Nullish::Neither,
            },
            lattice: TypeCertainty::Concrete,
        };
    }
    let flat = flatten_eval_union(value);
    let (nullish, present) = partition_nullish(flat);
    if present.is_empty() {
        return TypeAnalysis {
            hosts: HostArms::None,
            ty: ValueType { kind: ValueKind::Unknown(String::new()), nullish },
            lattice: TypeCertainty::Nullish,
        };
    }
    let lattice = present_certainty(&present);
    let (host, markup): (Vec<_>, Vec<_>) = present
        .into_iter()
        .partition(|item| matches!(item, EvalType::Host(..) | EvalType::Function(_)));
    let (kind, hosts) = if markup.is_empty() {
        (ValueKind::JsOnly(lower_host(&host, fallback)), HostArms::None)
    } else if host.is_empty() {
        let kind = (lattice == TypeCertainty::Concrete)
            .then(|| concrete_kind(markup, alias_hint, state))
            .flatten()
            .unwrap_or_else(|| ValueKind::Unknown(fallback()));
        (kind, HostArms::None)
    } else {
        let hosts = mixed_hosts(host, markup, alias_hint, state);
        (ValueKind::Unknown(fallback()), hosts)
    };
    TypeAnalysis { ty: ValueType { kind, nullish }, lattice, hosts }
}

fn mixed_hosts<'a>(
    host: Vec<EvalType<'a>>,
    markup: Vec<EvalType<'a>>,
    alias_hint: Option<String>,
    state: &mut EvalState<'_, 'a>,
) -> HostArms {
    let Some(markup) = concrete_kind(markup, alias_hint, state) else { return HostArms::Opaque };
    let omitted = host.into_iter().filter_map(host_text).collect::<Vec<_>>().join(" | ");
    HostArms::Mixed { markup: Box::new(markup), omitted }
}

fn host_text(item: EvalType<'_>) -> Option<String> {
    if let EvalType::Host(_, text) | EvalType::Function(text) = item { Some(text) } else { None }
}

fn nullish_step(acc: Nullish, item: &EvalType<'_>) -> Nullish {
    if matches!(item, EvalType::Null) {
        acc.union(Nullish::Null)
    } else if matches!(item, EvalType::Undefined) {
        acc.union(Nullish::Undefined)
    } else {
        acc
    }
}

fn partition_nullish(items: Vec<EvalType<'_>>) -> (Nullish, Vec<EvalType<'_>>) {
    let nullish = items.iter().fold(Nullish::Neither, nullish_step);
    let present = items
        .into_iter()
        .filter(|item| !matches!(item, EvalType::Null | EvalType::Undefined))
        .collect();
    (nullish, present)
}

fn present_certainty(present: &[EvalType<'_>]) -> TypeCertainty {
    present
        .iter()
        .map(|ty| match ty {
            EvalType::Unresolved => TypeCertainty::Unresolved,
            EvalType::Any
            | EvalType::Unknown
            | EvalType::Opaque
            | EvalType::Cutoff
            | EvalType::Symbol
            | EvalType::ObjectKeyword => TypeCertainty::Indeterminate,
            EvalType::Null | EvalType::Undefined => TypeCertainty::Nullish,
            EvalType::Never
            | EvalType::String
            | EvalType::Number
            | EvalType::Boolean
            | EvalType::Function(_)
            | EvalType::Host(..)
            | EvalType::StringLit { .. }
            | EvalType::NumberLit { .. }
            | EvalType::BooleanLit(_)
            | EvalType::TemplatePattern(_)
            | EvalType::Union(_)
            | EvalType::Tuple(_)
            | EvalType::Array(_)
            | EvalType::Object(_) => TypeCertainty::Concrete,
        })
        .fold(TypeCertainty::Nullish, TypeCertainty::join)
}

fn concrete_kind<'a>(
    present: Vec<EvalType<'a>>,
    alias_hint: Option<String>,
    state: &mut EvalState<'_, 'a>,
) -> Option<ValueKind> {
    let items = collapse_bool_literals(present);
    match items.as_slice() {
        [EvalType::String | EvalType::TemplatePattern(_)] => Some(ValueKind::String),
        [EvalType::Number] => Some(ValueKind::Number),
        [EvalType::Boolean | EvalType::BooleanLit(_)] => Some(ValueKind::Boolean),
        [single @ (EvalType::Array(_) | EvalType::Tuple(_) | EvalType::Object(_))] => {
            eval_to_shape(single, state).map(ValueKind::Json)
        }
        _ => lower_eval_union(items, alias_hint, state),
    }
}

fn lower_host(present: &[EvalType<'_>], fallback: impl FnOnce() -> String) -> HostValue {
    let (kind, text) = match present {
        [EvalType::Function(text)] => (HostKind::Function, text.as_str()),
        [EvalType::Host(kind, text)] => (*kind, text.as_str()),
        _ => return HostValue { kind: HostKind::Opaque, text: fallback() },
    };
    HostValue { kind, text: if text.is_empty() { fallback() } else { text.to_owned() } }
}

fn collapse_bool_literals(items: Vec<EvalType<'_>>) -> Vec<EvalType<'_>> {
    let has_t = items.iter().any(|x| matches!(x, EvalType::BooleanLit(true)));
    let has_f = items.iter().any(|x| matches!(x, EvalType::BooleanLit(false)));
    if !has_t || !has_f {
        return items;
    }
    items
        .into_iter()
        .filter(|x| !matches!(x, EvalType::BooleanLit(_)))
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

fn wrap_alias_kind(alias_hint: Option<String>, members: Vec<UnionMember>) -> ValueKind {
    match alias_hint {
        Some(name) => ValueKind::Alias { name, members },
        None => ValueKind::Union(members),
    }
}

fn lower_eval_union<'a>(
    items: Vec<EvalType<'a>>,
    alias_hint: Option<String>,
    state: &mut EvalState<'_, 'a>,
) -> Option<ValueKind> {
    if let [a, b] = items.as_slice()
        && let (Some(sa), Some(sb)) = (eval_to_shape(a, state), eval_to_shape(b, state))
        && let Some(shape) = one_or_many_shape(sa, sb)
    {
        return Some(ValueKind::Json(shape));
    }
    if items.len() == 1 {
        let member = UnionMember::try_from(items.into_iter().next()?).ok()?;
        return Some(wrap_alias_kind(alias_hint, vec![member]));
    }
    let mut seen = crate::Seen::default();
    let members = items
        .into_iter()
        .map(UnionMember::try_from)
        .filter(|result| match result {
            Ok(member) => crate::record(&mut seen, member.clone()),
            Err(NotUnionMember) => true,
        })
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    (!members.is_empty()).then(|| wrap_alias_kind(alias_hint, members))
}

#[derive(Debug)]
pub(in crate::model::eval) struct NotUnionMember;

impl TryFrom<EvalType<'_>> for UnionMember {
    type Error = NotUnionMember;

    fn try_from(item: EvalType<'_>) -> Result<Self, Self::Error> {
        let member = match item {
            EvalType::StringLit { value, label } => Self::StringLiteral { value, label },
            EvalType::NumberLit { text, label, .. } => Self::NumberLiteral { text, label },
            EvalType::String | EvalType::TemplatePattern(_) => Self::String,
            EvalType::Number => Self::Number,
            EvalType::Boolean | EvalType::BooleanLit(_) => Self::Boolean,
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
            | EvalType::Host(..)
            | EvalType::Union(_)
            | EvalType::Tuple(_)
            | EvalType::Array(_)
            | EvalType::Object(_) => return Err(NotUnionMember),
        };
        Ok(member)
    }
}

fn eval_to_shape<'a>(ty: &EvalType<'a>, state: &mut EvalState<'_, 'a>) -> Option<JsonShape> {
    if state.shape_depth >= MAX_EVAL_DEPTH {
        return None;
    }
    state.shape_depth += 1;
    let result = shape_at_depth(ty, state);
    state.shape_depth -= 1;
    result
}

fn shape_at_depth<'a>(ty: &EvalType<'a>, state: &mut EvalState<'_, 'a>) -> Option<JsonShape> {
    match ty {
        EvalType::String | EvalType::TemplatePattern(_) => Some(JsonShape::String),
        EvalType::Number => Some(JsonShape::Number),
        EvalType::Boolean | EvalType::BooleanLit(_) => Some(JsonShape::Boolean),
        EvalType::StringLit { .. } | EvalType::NumberLit { .. } => Some(JsonShape::Union {
            name: None,
            members: vec![UnionMember::try_from(ty.clone()).ok()?],
        }),
        EvalType::Array(inner) => Some(JsonShape::Array(Box::new(eval_to_shape(inner, state)?))),
        EvalType::Tuple(elems) => tuple_to_shape(elems, state),
        EvalType::Object(obj) => object_to_shape(obj, state),
        EvalType::Union(u) => {
            lower_eval_union(collapse_bool_literals(u.items.clone()), u.name.clone(), state)?
                .into_shape(None)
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
        | EvalType::Function(..)
        | EvalType::Host(..) => None,
    }
}

fn is_json_map_key(key: &EvalType<'_>) -> bool {
    match index_key(key) {
        IndexKey::String(_) | IndexKey::Number(_) | IndexKey::Pattern(_) => true,
        IndexKey::Union(items) => items.iter().all(is_json_map_key),
        IndexKey::Unsupported => false,
    }
}

fn tuple_to_shape<'a>(
    elems: &[EvalTupleElem<'a>],
    state: &mut EvalState<'_, 'a>,
) -> Option<JsonShape> {
    // The output shape owns its children even when the evaluator shares them.
    if !charge_steps(state, elems.len()) {
        return None;
    }
    match elems {
        [] => None,
        [EvalTupleElem { kind: TupleKind::Rest, ty }] => {
            Some(JsonShape::Array(Box::new(eval_to_shape(ty, state)?)))
        }
        [
            EvalTupleElem { kind: TupleKind::Fixed(Presence::Required), ty: first },
            EvalTupleElem { kind: TupleKind::Rest, ty: rest },
        ] => Some(JsonShape::Rest {
            first: Box::new(eval_to_shape(first, state)?),
            rest: Box::new(eval_to_shape(rest, state)?),
        }),
        _ => {
            let mut previous = Presence::Required;
            elems
                .iter()
                .map(|elem| tuple_elem_shape(elem, &mut previous, state))
                .collect::<Option<_>>()
                .map(JsonShape::Tuple)
        }
    }
}

fn tuple_elem_shape<'a>(
    elem: &EvalTupleElem<'a>,
    previous: &mut Presence,
    state: &mut EvalState<'_, 'a>,
) -> Option<(JsonShape, Presence)> {
    let TupleKind::Fixed(presence) = elem.kind else { return None };
    if *previous == Presence::Optional && presence == Presence::Required {
        return None;
    }
    *previous = presence;
    Some((eval_to_shape(&elem.ty, state)?, presence))
}

fn object_to_shape<'a>(obj: &EvalObject<'a>, state: &mut EvalState<'_, 'a>) -> Option<JsonShape> {
    if let [ObjectLayer::IndexSig { key, value }] = obj.layers.as_slice()
        && is_json_map_key(key)
    {
        let val = value.eval(state);
        return Some(JsonShape::Map(Box::new(eval_to_shape(&val, state)?)));
    }
    if object::has_index_signature(obj) {
        return None;
    }
    // Partition in place: the original property buffer retains only dropped callbacks.
    let mut props = object::properties(obj, state);
    let fields = props
        .extract_if(.., |prop| !is_callback_prop(&prop.value))
        .map(|prop| object_field(prop.key.into_name(), prop.presence, prop.value, state))
        .collect::<Option<Vec<_>>>()?;
    if fields.is_empty() {
        return None;
    }
    let dropped = props.into_iter().map(|prop| prop.key.into_name()).collect();
    Some(JsonShape::Object { name: obj.name.clone(), fields, dropped })
}

fn is_callback_prop(val: &EvalType<'_>) -> bool {
    let EvalType::Union(union) = val else { return matches!(val, EvalType::Function(_)) };
    let mut present =
        union.items.iter().filter(|ty| !matches!(ty, EvalType::Null | EvalType::Undefined));
    matches!(present.next(), Some(EvalType::Function(_))) && present.next().is_none()
}

fn object_field<'a>(
    name: String,
    base: Presence,
    val: EvalType<'a>,
    state: &mut EvalState<'_, 'a>,
) -> Option<Field> {
    let (nullish, non_null) = split_prop_nullish(val);
    let shape = eval_to_shape(&non_null, state)?;
    let presence = if nullish == Nullish::Neither { base } else { Presence::Optional };
    Some(Field { name, shape, presence })
}

fn split_prop_nullish(val: EvalType<'_>) -> (Nullish, EvalType<'_>) {
    if matches!(val, EvalType::Null | EvalType::Undefined) {
        return (nullish_step(Nullish::Neither, &val), EvalType::Never);
    }
    if let EvalType::Union(ref u) = val
        && u.items.iter().any(|x| matches!(x, EvalType::Null | EvalType::Undefined))
    {
        let (nullish, rest) = partition_nullish(flatten_eval_union(val));
        return (nullish, make_union(rest));
    }
    (Nullish::Neither, val)
}

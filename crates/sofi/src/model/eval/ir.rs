//! Evaluated types, structural keys and union and intersection normalization.

use crate::model::eval::template::{TemplatePattern, matches_concrete_pattern};
use crate::model::eval::{EnvFrame, EvalChain, EvalScope};
use crate::model::value_type::write_separated;
use crate::model::{HostKind, HostValue, Presence, UnionMember};
use core::fmt::{self, Write as _};
use oxc_ast::ast::TSType;
use oxc_ecmascript::StringToNumber as _;
use oxc_syntax::number::ToJsString as _;
use std::collections::BTreeMap;
use std::path::Path;
use std::rc::Rc;

const MAX_KEY_DEPTH: usize = 24;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(in crate::model::eval) struct NumKey(pub(in crate::model::eval) u64);

pub(in crate::model::eval) fn number_literal<'a>(value: f64) -> EvalType<'a> {
    if !value.is_finite() {
        return EvalType::Unknown;
    }
    EvalType::NumberLit { text: value.to_js_string(), key: NumKey::from(value), label: None }
}

impl From<f64> for NumKey {
    fn from(value: f64) -> Self {
        match value {
            0.0 => Self(0),
            other => Self(other.to_bits()),
        }
    }
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(in crate::model::eval) struct PropKey {
    pub(in crate::model::eval) name: String,
    pub(in crate::model::eval) is_numeric: bool,
}

pub(in crate::model::eval) fn prop_key_string(name: String) -> PropKey {
    PropKey { name, is_numeric: false }
}

pub(in crate::model::eval) fn prop_key_numeric(name: String) -> PropKey {
    PropKey { name, is_numeric: true }
}

#[derive(Debug)]
pub(in crate::model::eval) struct NotLiteralKey;

impl TryFrom<&EvalType<'_>> for PropKey {
    type Error = NotLiteralKey;

    fn try_from(ty: &EvalType<'_>) -> Result<Self, Self::Error> {
        match ty {
            EvalType::StringLit { value, .. } => Ok(prop_key_string(value.clone())),
            EvalType::NumberLit { text, .. } => Ok(prop_key_numeric(text.clone())),
            EvalType::Never
            | EvalType::Null
            | EvalType::Undefined
            | EvalType::Any
            | EvalType::Unknown
            | EvalType::Unresolved
            | EvalType::Opaque
            | EvalType::Cutoff
            | EvalType::String
            | EvalType::Number
            | EvalType::Boolean
            | EvalType::Symbol
            | EvalType::ObjectKeyword
            | EvalType::Function(_)
            | EvalType::Host(..)
            | EvalType::BooleanLit(_)
            | EvalType::TemplatePattern(_)
            | EvalType::Union(_)
            | EvalType::Tuple(_)
            | EvalType::Array(_)
            | EvalType::Object(_) => Err(NotLiteralKey),
        }
    }
}

impl From<&PropKey> for EvalType<'_> {
    fn from(key: &PropKey) -> Self {
        let numeric = key.is_numeric.then(|| finite_number(&key.name)).flatten();
        match numeric {
            Some(num) => Self::NumberLit { text: key.name.clone(), key: num.into(), label: None },
            None => Self::StringLit { value: key.name.clone(), label: None },
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(in crate::model::eval) enum FieldBody<'a> {
    Type(&'a TSType<'a>),
    Method,
}

#[derive(Clone, Debug)]
pub(in crate::model::eval) struct AstField<'a> {
    pub(in crate::model::eval) key: PropKey,
    pub(in crate::model::eval) optional: bool,
    pub(in crate::model::eval) body: FieldBody<'a>,
}

#[derive(Clone, Debug)]
pub(in crate::model::eval) struct ComputedField<'a> {
    pub(in crate::model::eval) key: PropKey,
    pub(in crate::model::eval) optional: bool,
    pub(in crate::model::eval) value: EvalType<'a>,
}

#[derive(Clone, Debug)]
pub(in crate::model::eval) struct MappedGroup<'a> {
    pub(in crate::model::eval) key: PropKey,
    pub(in crate::model::eval) optional: bool,
    pub(in crate::model::eval) inputs: Vec<EvalType<'a>>,
}

#[derive(Clone, Debug)]
pub(in crate::model::eval) enum ObjectLayer<'a> {
    Literal {
        ctx: LayerCtx<'a>,
        fields: Vec<AstField<'a>>,
        index: BTreeMap<String, usize>,
    },
    Computed {
        fields: Vec<ComputedField<'a>>,
        index: BTreeMap<String, usize>,
    },
    Mapped {
        ctx: LayerCtx<'a>,
        groups: Vec<MappedGroup<'a>>,
        index: BTreeMap<String, usize>,
        param: &'a str,
        body: Option<&'a TSType<'a>>,
    },
    IndexSig {
        key: Box<EvalType<'a>>,
        value: LazyValue<'a>,
    },
}

#[derive(Clone, Debug)]
pub(in crate::model::eval) struct LayerCtx<'a> {
    span_id: (u32, u32),
    pub(in crate::model::eval) chain: Option<Rc<EvalChain<'a>>>,
    pub(in crate::model::eval) file: Option<&'a Path>,
    pub(in crate::model::eval) source: &'a str,
    pub(in crate::model::eval) env: Option<Rc<EnvFrame<'a>>>,
    pub(in crate::model::eval) packages: Vec<&'a Path>,
}

impl<'a> LayerCtx<'a> {
    pub(in crate::model::eval) fn capture(
        scope: EvalScope<'_, '_, 'a>,
        span_id: (u32, u32),
    ) -> Self {
        Self {
            span_id,
            chain: scope.chain.cloned(),
            file: scope.ctx.file,
            source: scope.ctx.source,
            env: scope.env.cloned(),
            packages: scope.ctx.packages.clone(),
        }
    }
}

#[derive(Clone, Debug)]
pub(in crate::model::eval) struct LazyValue<'a> {
    pub(in crate::model::eval) ctx: LayerCtx<'a>,
    pub(in crate::model::eval) body: &'a TSType<'a>,
}

#[derive(Clone, Debug, Default)]
pub(in crate::model::eval) struct EvalObject<'a> {
    pub(in crate::model::eval) name: Option<String>,
    pub(in crate::model::eval) layers: Vec<ObjectLayer<'a>>,
}

pub(in crate::model::eval) fn object_is_empty(obj: &EvalObject<'_>) -> bool {
    obj.layers.iter().all(layer_is_empty)
}

impl<'a> FromIterator<ComputedField<'a>> for EvalObject<'a> {
    fn from_iter<T: IntoIterator<Item = ComputedField<'a>>>(iter: T) -> Self {
        let fields: Vec<_> = iter.into_iter().collect();
        let index = fields.iter().enumerate().map(|(i, f)| (f.key.name.clone(), i)).collect();
        let layers = match fields.as_slice() {
            [] => Vec::new(),
            _ => vec![ObjectLayer::Computed { fields, index }],
        };
        Self { name: None, layers }
    }
}

pub(in crate::model::eval) fn object_with_index_sig<'a>(
    key: EvalType<'a>,
    value: LazyValue<'a>,
) -> EvalObject<'a> {
    EvalObject { name: None, layers: vec![ObjectLayer::IndexSig { key: Box::new(key), value }] }
}

fn layer_is_empty(layer: &ObjectLayer<'_>) -> bool {
    match layer {
        ObjectLayer::Literal { fields, .. } => fields.is_empty(),
        ObjectLayer::Computed { fields, .. } => fields.is_empty(),
        ObjectLayer::Mapped { groups, .. } => groups.is_empty(),
        ObjectLayer::IndexSig { .. } => false,
    }
}

#[derive(Clone, Debug)]
pub(in crate::model::eval) struct EvalTupleElem<'a> {
    pub(in crate::model::eval) ty: EvalType<'a>,
    pub(in crate::model::eval) kind: TupleKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::model::eval) enum TupleKind {
    Fixed(Presence),
    Rest,
}

#[derive(Clone, Debug)]
pub(in crate::model::eval) struct EvalUnion<'a> {
    pub(in crate::model::eval) name: Option<String>,
    pub(in crate::model::eval) items: Vec<EvalType<'a>>,
}

#[derive(Clone, Debug)]
pub(in crate::model::eval) enum EvalType<'a> {
    Never,
    Null,
    Undefined,
    Any,
    Unknown,
    Unresolved,
    Opaque,
    Cutoff,
    String,
    Number,
    Boolean,
    Symbol,
    ObjectKeyword,
    Function(String),
    Host(HostKind, String),
    StringLit { value: String, label: Option<String> },
    NumberLit { text: String, key: NumKey, label: Option<String> },
    BooleanLit(bool),
    TemplatePattern(TemplatePattern),
    Union(EvalUnion<'a>),
    Tuple(Vec<EvalTupleElem<'a>>),
    Array(Box<EvalType<'a>>),
    Object(EvalObject<'a>),
}

pub(in crate::model::eval) fn finite_number(text: &str) -> Option<f64> {
    // TS excludes the empty template capture even though Number("") is zero.
    // Oxc 0.152 also accepts a leading '+' after a radix prefix via from_str_radix.
    if text.is_empty()
        || text
            .split_once('+')
            .is_some_and(|(prefix, _)| prefix.ends_with(['x', 'X', 'b', 'B', 'o', 'O']))
    {
        return None;
    }
    let value = text.string_to_number();
    value.is_finite().then_some(value)
}

pub(in crate::model::eval) fn eval_key(ty: &EvalType<'_>) -> String {
    let mut out = String::new();
    let () = write_eval_key(&mut out, ty, 0).unwrap_or(());
    out
}

fn write_eval_key(out: &mut String, ty: &EvalType<'_>, depth: usize) -> fmt::Result {
    if depth > MAX_KEY_DEPTH {
        return out.write_str("...");
    }
    match ty {
        EvalType::Never => out.write_str("!"),
        EvalType::Null => out.write_str("n"),
        EvalType::Undefined => out.write_str("u"),
        EvalType::Any => out.write_str("a"),
        EvalType::Unknown => out.write_str("?"),
        EvalType::Unresolved => out.write_str("R"),
        EvalType::Opaque => out.write_str("O"),
        EvalType::Cutoff => out.write_str("C"),
        EvalType::String => out.write_str("S"),
        EvalType::Number => out.write_str("N"),
        EvalType::Boolean => out.write_str("B"),
        EvalType::Symbol => out.write_str("Y"),
        EvalType::ObjectKeyword => out.write_str("K"),
        EvalType::Function(t) => write!(out, "F({t})"),
        EvalType::Host(kind, t) => write!(out, "H({kind:?}:{t})"),
        EvalType::StringLit { value, .. } => write!(out, "s:{value}"),
        EvalType::NumberLit { key: NumKey(bits), .. } => write!(out, "d:{bits}"),
        EvalType::BooleanLit(b) => write!(out, "b:{b}"),
        EvalType::TemplatePattern(p) => write!(out, "T:{p:?}"),
        EvalType::Union(u) => {
            write!(out, "U({}:", u.items.len())?;
            write_separated(out, &u.items, "|", |out, item| write_eval_key(out, item, depth + 1))?;
            out.write_char(')')
        }
        EvalType::Tuple(elems) => write_tuple_key(out, elems, depth),
        EvalType::Array(inner) => {
            out.write_str("A(")?;
            write_eval_key(out, inner, depth + 1)?;
            out.write_char(')')
        }
        EvalType::Object(obj) => write_object_key(out, obj, depth + 1),
    }
}

fn write_tuple_key(out: &mut String, elems: &[EvalTupleElem<'_>], depth: usize) -> fmt::Result {
    out.write_str("P(")?;
    write_separated(out, elems, ",", |out, elem| {
        out.write_str(match elem.kind {
            TupleKind::Fixed(Presence::Required) => "false:false:",
            TupleKind::Fixed(Presence::Optional) => "true:false:",
            TupleKind::Rest => "false:true:",
        })?;
        write_eval_key(out, &elem.ty, depth + 1)
    })?;
    out.write_char(')')
}

fn write_env_key(out: &mut String, env: Option<&EnvFrame<'_>>, depth: usize) -> fmt::Result {
    let Some(frame) = env else { return Ok(()) };
    let start = out.len();
    write_env_key(out, frame.parent.as_deref(), depth)?;
    if out.len() != start {
        out.write_char(';')?;
    }
    write_separated(out, &frame.bindings, ",", |out, (name, bound)| {
        write!(out, "{name}=")?;
        write_eval_key(out, &bound.val, depth + 1)
    })
}

fn write_object_key(out: &mut String, obj: &EvalObject<'_>, depth: usize) -> fmt::Result {
    if depth > MAX_KEY_DEPTH {
        return out.write_str("...");
    }
    out.write_str("Obj(")?;
    write_separated(out, &obj.layers, "+", |out, layer| write_layer_key(out, layer, depth))?;
    out.write_char(')')
}

fn write_context_key(out: &mut String, ctx: &LayerCtx<'_>, depth: usize) -> fmt::Result {
    if let Some(file) = ctx.file {
        write!(out, "{}", file.display())?;
    }
    write!(out, ",{},{},", ctx.span_id.0, ctx.span_id.1)?;
    write_env_key(out, ctx.env.as_deref(), depth)
}

fn write_layer_key(out: &mut String, layer: &ObjectLayer<'_>, depth: usize) -> fmt::Result {
    match layer {
        ObjectLayer::Literal { fields, ctx, .. } => {
            out.write_str("L(")?;
            write_context_key(out, ctx, depth)?;
            out.write_char(':')?;
            write_separated(out, fields, ",", write_field_key)?;
        }
        ObjectLayer::Computed { fields, .. } => {
            write!(out, "C({}:", fields.len())?;
            write_separated(out, fields, ",", |out, f| write_computed_key(out, f, depth))?;
        }
        ObjectLayer::Mapped { groups, ctx, .. } => {
            out.write_str("G(")?;
            write_context_key(out, ctx, depth)?;
            write!(out, ":{}:", groups.len())?;
            write_separated(out, groups, ",", |out, g| write_group_key(out, g, depth))?;
        }
        ObjectLayer::IndexSig { key, value } => {
            out.write_str("I(")?;
            write_eval_key(out, key, depth + 1)?;
            out.write_char(',')?;
            write_context_key(out, &value.ctx, depth)?;
        }
    }
    out.write_char(')')
}

fn write_field_key(out: &mut String, field: &AstField<'_>) -> fmt::Result {
    write!(out, "{}:{}", field.optional, field.key.name)
}

fn write_computed_key(out: &mut String, field: &ComputedField<'_>, depth: usize) -> fmt::Result {
    write!(out, "{}:{}:", field.optional, field.key.name)?;
    write_eval_key(out, &field.value, depth + 1)
}

fn write_group_key(out: &mut String, group: &MappedGroup<'_>, depth: usize) -> fmt::Result {
    write!(out, "{}:{}:{}:[", group.optional, group.key.name, group.inputs.len())?;
    write_separated(out, &group.inputs, ";", |out, item| write_eval_key(out, item, depth + 1))?;
    out.write_char(']')
}

pub(in crate::model::eval) fn flatten_eval_union(ty: EvalType<'_>) -> Vec<EvalType<'_>> {
    // make_union is the only constructor and flattens its inputs.
    if let EvalType::Union(u) = ty {
        u.items
    } else if matches!(ty, EvalType::Never) {
        Vec::new()
    } else {
        vec![ty]
    }
}

pub(in crate::model::eval) fn union_items(ty: EvalType<'_>) -> impl Iterator<Item = EvalType<'_>> {
    let (single, arms) =
        if let EvalType::Union(union) = ty { (None, union.items) } else { (Some(ty), Vec::new()) };
    single.into_iter().chain(arms).filter(|item| !matches!(item, EvalType::Never))
}

pub(in crate::model::eval) fn make_union<'a>(
    items: impl IntoIterator<Item = EvalType<'a>>,
) -> EvalType<'a> {
    let mut items = items.into_iter().flat_map(union_items);
    let Some(first) = items.next() else { return EvalType::Never };
    let Some(second) = items.next() else { return first };
    let mut seen = crate::Seen::default();
    let flat: Vec<_> = [first, second]
        .into_iter()
        .chain(items)
        .filter(|item| seen.record(eval_key(item)))
        .collect();
    if flat.iter().any(|x| matches!(x, EvalType::Any)) {
        return EvalType::Any;
    }
    match flat.as_slice() {
        [] => EvalType::Never,
        [_] => flat.into_iter().next().unwrap_or(EvalType::Never),
        _ => EvalType::Union(EvalUnion { name: None, items: flat }),
    }
}

pub(in crate::model::eval) fn make_intersection<'a>(
    items: impl IntoIterator<Item = EvalType<'a>>,
) -> EvalType<'a> {
    items.into_iter().reduce(intersect_two).unwrap_or(EvalType::Unknown)
}

fn intersect_two<'a>(a: EvalType<'a>, b: EvalType<'a>) -> EvalType<'a> {
    match (a, b) {
        (EvalType::Never, _) | (_, EvalType::Never) => EvalType::Never,
        (EvalType::Any, _) | (_, EvalType::Any) => EvalType::Any,
        (EvalType::Cutoff, _) | (_, EvalType::Cutoff) => EvalType::Cutoff,
        (EvalType::Unknown, other) | (other, EvalType::Unknown) => other,
        (EvalType::Unresolved, _) | (_, EvalType::Unresolved) => EvalType::Unresolved,
        (EvalType::Union(lefts), right) => {
            make_union(lefts.items.into_iter().map(|l| intersect_two(l, right.clone())))
        }
        (left, EvalType::Union(rights)) => {
            make_union(rights.items.into_iter().map(|r| intersect_two(left.clone(), r)))
        }
        (EvalType::Object(o), other) if object_is_empty(&o) => intersect_empty_object(other),
        (other, EvalType::Object(o)) if object_is_empty(&o) => intersect_empty_object(other),
        (EvalType::Object(a), EvalType::Object(b)) => EvalType::Object(EvalObject {
            name: None,
            layers: a.layers.into_iter().chain(b.layers).collect(),
        }),
        (left, right) => intersect_scalars(left, right),
    }
}

fn intersect_empty_object(other: EvalType<'_>) -> EvalType<'_> {
    if matches!(other, EvalType::Null | EvalType::Undefined) { EvalType::Never } else { other }
}

fn intersect_scalars<'a>(left: EvalType<'a>, right: EvalType<'a>) -> EvalType<'a> {
    match (left, right) {
        (EvalType::String, EvalType::String) => EvalType::String,
        (EvalType::String, s @ (EvalType::StringLit { .. } | EvalType::TemplatePattern(_)))
        | (s @ (EvalType::StringLit { .. } | EvalType::TemplatePattern(_)), EvalType::String) => s,
        (EvalType::StringLit { value: a, label }, EvalType::StringLit { value: b, .. })
            if a == b =>
        {
            EvalType::StringLit { value: a, label }
        }
        (EvalType::StringLit { value, label }, EvalType::TemplatePattern(p))
        | (EvalType::TemplatePattern(p), EvalType::StringLit { value, label })
            if matches_concrete_pattern(&value, &p) =>
        {
            EvalType::StringLit { value, label }
        }
        (EvalType::Number, EvalType::Number) => EvalType::Number,
        (EvalType::Number, n @ EvalType::NumberLit { .. })
        | (n @ EvalType::NumberLit { .. }, EvalType::Number) => n,
        (EvalType::NumberLit { text, key: a, label }, EvalType::NumberLit { key: b, .. })
            if a == b =>
        {
            EvalType::NumberLit { text, key: a, label }
        }
        (EvalType::Boolean, EvalType::Boolean) => EvalType::Boolean,
        (EvalType::Boolean, b @ EvalType::BooleanLit(_))
        | (b @ EvalType::BooleanLit(_), EvalType::Boolean) => b,
        (EvalType::BooleanLit(a), EvalType::BooleanLit(b)) if a == b => EvalType::BooleanLit(a),
        (EvalType::Null, EvalType::Null) => EvalType::Null,
        (EvalType::Undefined, EvalType::Undefined) => EvalType::Undefined,
        (EvalType::Symbol, EvalType::Symbol) => EvalType::Symbol,
        (EvalType::ObjectKeyword, EvalType::ObjectKeyword) => EvalType::ObjectKeyword,
        (EvalType::Opaque, _) | (_, EvalType::Opaque) => EvalType::Opaque,
        _ => EvalType::Never,
    }
}

pub(in crate::model::eval) fn from_union_members<'a>(
    members: Vec<UnionMember>,
    name: Option<String>,
) -> EvalType<'a> {
    let arms = members.into_iter().map(EvalType::from);
    let mut result = make_union(arms);
    if let EvalType::Union(u) = &mut result {
        u.name = name;
    }
    result
}

impl From<UnionMember> for EvalType<'_> {
    fn from(member: UnionMember) -> Self {
        match member {
            UnionMember::StringLiteral { value, label } => Self::StringLit { value, label },
            UnionMember::NumberLiteral { text, label } => finite_number(&text)
                .map(|n| Self::NumberLit { text, key: n.into(), label })
                .unwrap_or(Self::Unknown),
            UnionMember::String => Self::String,
            UnionMember::Number => Self::Number,
            UnionMember::Boolean => Self::Boolean,
        }
    }
}

impl From<HostValue> for EvalType<'_> {
    fn from(host: HostValue) -> Self {
        use HostKind::{Date, Element, Function, Opaque};

        match host.kind {
            Function => Self::Function(host.text),
            Date | Element | Opaque => Self::Host(host.kind, host.text),
        }
    }
}

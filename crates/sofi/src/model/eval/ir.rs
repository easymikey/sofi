//! Evaluated types, structural keys and union and intersection normalization.

use core::fmt::{self, Write as _};
use std::{borrow::Cow, collections::BTreeMap, path::Path, rc::Rc};

use oxc_ast::ast::TSType;
use oxc_ecmascript::StringToNumber as _;
use oxc_syntax::number::ToJsString as _;
use sofi_codegen::ir::{
    HostKind,
    HostKind::{Date, Element, Opaque},
    HostValue, Presence, UnionMember,
};

use crate::model::{
    eval::{
        EnvFrame, EvalScope, EvalState, record_cutoff,
        references::EvalChain,
        template::{self, TemplatePattern},
        tick_state,
    },
    typescript::TypeLookup,
    value_type::write_separated,
};

const MAX_KEY_DEPTH: usize = 24;
const MAX_KEY_BYTES: usize = 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(in crate::model::eval) struct NumKey(u64);

impl NumKey {
    pub(in crate::model::eval) fn new(value: f64) -> Option<Self> {
        value.is_finite().then_some(value).map(canonical_bits).map(Self)
    }

    pub(in crate::model::eval) fn parse(text: &str) -> Option<Self> {
        finite_number(text).and_then(Self::new)
    }

    pub(in crate::model::eval) const fn bits(self) -> u64 {
        self.0
    }

    pub(in crate::model::eval) const fn as_f64(self) -> f64 {
        f64::from_bits(self.0)
    }

    pub(in crate::model::eval) fn to_js_string(self) -> String {
        self.as_f64().to_js_string()
    }
}

fn canonical_bits(value: f64) -> u64 {
    if value == 0.0 { 0 } else { value.to_bits() }
}

pub(in crate::model::eval) fn number_literal<'a>(value: f64) -> EvalType<'a> {
    match NumKey::new(value) {
        Some(key) => EvalType::NumberLit { text: key.to_js_string(), key, label: None },
        None => EvalType::Unknown,
    }
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(in crate::model::eval) enum PropKey {
    String(String),
    Number(NumKey),
}

impl PropKey {
    pub(in crate::model::eval) fn name(&self) -> Cow<'_, str> {
        match self {
            Self::String(name) => Cow::Borrowed(name),
            Self::Number(key) => Cow::Owned(key.to_js_string()),
        }
    }

    pub(in crate::model::eval) fn into_name(self) -> String {
        match self {
            Self::String(name) => name,
            Self::Number(key) => key.to_js_string(),
        }
    }
}

#[derive(Debug)]
pub(in crate::model::eval) struct NotLiteralKey;

impl TryFrom<&EvalType<'_>> for PropKey {
    type Error = NotLiteralKey;

    fn try_from(ty: &EvalType<'_>) -> Result<Self, Self::Error> {
        match ty {
            EvalType::StringLit { value, .. } => Ok(Self::String(value.clone())),
            EvalType::NumberLit { key, .. } => Ok(Self::Number(*key)),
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
        match key {
            PropKey::String(v) => Self::StringLit { value: v.clone(), label: None },
            PropKey::Number(n) => Self::NumberLit { text: n.to_js_string(), key: *n, label: None },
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
    pub(in crate::model::eval) presence: Presence,
    pub(in crate::model::eval) body: FieldBody<'a>,
}

#[derive(Clone, Debug)]
pub(in crate::model::eval) struct ComputedField<'a> {
    pub(in crate::model::eval) key: PropKey,
    pub(in crate::model::eval) presence: Presence,
    pub(in crate::model::eval) value: EvalType<'a>,
}

#[derive(Clone, Debug)]
pub(in crate::model::eval) struct MappedGroup<'a> {
    pub(in crate::model::eval) key: PropKey,
    pub(in crate::model::eval) presence: Presence,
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
    pub(in crate::model::eval) lookup: Option<&'a TypeLookup<'a>>,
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
            lookup: scope.ctx.lookup,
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
        let index =
            fields.iter().enumerate().map(|(i, f)| (f.key.name().into_owned(), i)).collect();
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
    // Cached aliases can reference the same nested tuple more than once.
    Tuple(Rc<[EvalTupleElem<'a>]>),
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

// Crossing either budget makes the key unavailable, not equal to another
// truncated key. Prefix embedded text with byte lengths so it cannot add siblings.
pub(in crate::model::eval) fn eval_key(ty: &EvalType<'_>) -> Option<String> {
    let mut out = String::new();
    write_eval_key(&mut out, ty, 0).ok()?;
    Some(out)
}

fn write_eval_key(out: &mut String, ty: &EvalType<'_>, depth: usize) -> fmt::Result {
    if depth > MAX_KEY_DEPTH || out.len() > MAX_KEY_BYTES {
        return Err(fmt::Error);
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
        EvalType::Function(t) => write!(out, "F({}:{t})", t.len()),
        EvalType::Host(kind, t) => write!(out, "H({kind:?}:{}:{t})", t.len()),
        EvalType::StringLit { value, .. } => write!(out, "s:{}:{value}", value.len()),
        EvalType::NumberLit { key, .. } => write!(out, "d:{}", key.bits()),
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
        return Err(fmt::Error);
    }
    out.write_str("Obj(")?;
    write_separated(out, &obj.layers, "+", |out, layer| write_layer_key(out, layer, depth))?;
    out.write_char(')')
}

fn write_context_key(out: &mut String, ctx: &LayerCtx<'_>, depth: usize) -> fmt::Result {
    // Inline CEM and declaration spans can coincide in the same file scope.
    write!(out, "{:?},{},{},{},", ctx.file, ctx.lookup.is_some(), ctx.span_id.0, ctx.span_id.1)?;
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

fn write_prop_key(out: &mut String, key: &PropKey) -> fmt::Result {
    match key {
        PropKey::String(name) => write!(out, "false:{}:{name}", name.len()),
        PropKey::Number(num) => write!(out, "true:{}", num.bits()),
    }
}

const fn presence_key_tag(presence: Presence) -> &'static str {
    match presence {
        Presence::Required => "false:",
        Presence::Optional => "true:",
    }
}

fn write_field_key(out: &mut String, field: &AstField<'_>) -> fmt::Result {
    out.write_str(presence_key_tag(field.presence))?;
    write_prop_key(out, &field.key)
}

fn write_computed_key(out: &mut String, field: &ComputedField<'_>, depth: usize) -> fmt::Result {
    out.write_str(presence_key_tag(field.presence))?;
    write_prop_key(out, &field.key)?;
    out.write_char(':')?;
    write_eval_key(out, &field.value, depth + 1)
}

fn write_group_key(out: &mut String, group: &MappedGroup<'_>, depth: usize) -> fmt::Result {
    out.write_str(presence_key_tag(group.presence))?;
    write_prop_key(out, &group.key)?;
    write!(out, ":{}:[", group.inputs.len())?;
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
        .filter(|item| eval_key(item).is_none_or(|key| crate::record(&mut seen, key)))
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
    state: &mut EvalState<'_, 'a>,
) -> EvalType<'a> {
    let mut iter = items.into_iter();
    let Some(first) = iter.next() else {
        return EvalType::Unknown;
    };
    if matches!(first, EvalType::Cutoff) {
        return EvalType::Cutoff;
    }
    iter.try_fold(first, |acc, item| intersect_step(intersect_two(acc, item, state)))
        .unwrap_or(EvalType::Cutoff)
}

fn intersect_step(ty: EvalType<'_>) -> Result<EvalType<'_>, ()> {
    if matches!(ty, EvalType::Cutoff) { Err(()) } else { Ok(ty) }
}

fn intersect_two<'a>(
    a: EvalType<'a>,
    b: EvalType<'a>,
    state: &mut EvalState<'_, 'a>,
) -> EvalType<'a> {
    if !tick_state(state) {
        return record_cutoff(state);
    }
    match (a, b) {
        (EvalType::Never, _) | (_, EvalType::Never) => EvalType::Never,
        (EvalType::Any, _) | (_, EvalType::Any) => EvalType::Any,
        (EvalType::Cutoff, _) | (_, EvalType::Cutoff) => EvalType::Cutoff,
        (EvalType::Unknown, other) | (other, EvalType::Unknown) => other,
        (EvalType::Unresolved, _) | (_, EvalType::Unresolved) => EvalType::Unresolved,
        (EvalType::Union(lefts), right) => {
            distribute_intersection(lefts.items, |l, s| intersect_two(l, right.clone(), s), state)
        }
        (left, EvalType::Union(rights)) => {
            distribute_intersection(rights.items, |r, s| intersect_two(left.clone(), r, s), state)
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

fn distribute_intersection<'a>(
    arms: Vec<EvalType<'a>>,
    intersect_arm: impl Fn(EvalType<'a>, &mut EvalState<'_, 'a>) -> EvalType<'a>,
    state: &mut EvalState<'_, 'a>,
) -> EvalType<'a> {
    let Ok(items) = arms
        .into_iter()
        .map(|arm| intersect_step(intersect_arm(arm, state)))
        .collect::<Result<Vec<_>, ()>>()
    else {
        return EvalType::Cutoff;
    };
    make_union(items)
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
            if template::matches(&value, &p) =>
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
            UnionMember::NumberLiteral { text, label } => NumKey::parse(&text)
                .map(|key| Self::NumberLit { text, key, label })
                .unwrap_or(Self::Unknown),
            UnionMember::String => Self::String,
            UnionMember::Number => Self::Number,
            UnionMember::Boolean => Self::Boolean,
        }
    }
}

impl From<HostValue> for EvalType<'_> {
    fn from(host: HostValue) -> Self {
        match host.kind {
            HostKind::Function => Self::Function(host.text),
            Date | Element | Opaque => Self::Host(host.kind, host.text),
        }
    }
}

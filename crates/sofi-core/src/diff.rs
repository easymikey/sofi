//! What changes for Rust users between the elements of two manifests.

use std::collections::BTreeMap;

use crate::model::{AttributeKind, Element, JsonShape, Slot, UnionMember};

/// Whether a [`Change`] can break code written against the old module.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Impact {
    /// Code using the old module may stop compiling or behave differently.
    Breaking,
    /// New API only.
    Additive,
}

/// One difference between two manifests as seen from the generated Rust.
#[derive(Debug, PartialEq, Eq)]
pub struct Change {
    /// Whether it breaks users.
    pub impact: Impact,
    /// The element's tag.
    pub tag: String,
    /// What changed, as a sentence fragment such as ``attribute `size`
    /// removed``.
    pub what: String,
}

/// Changes from `old` to `new`, by tag.
pub(crate) fn elements(old: &[Element], new: &[Element]) -> Vec<Change> {
    let old: BTreeMap<&str, &Element> = old.iter().map(|e| (e.tag.as_str(), e)).collect();
    let new: BTreeMap<&str, &Element> = new.iter().map(|e| (e.tag.as_str(), e)).collect();
    let tags: std::collections::BTreeSet<&str> = old.keys().chain(new.keys()).copied().collect();
    tags.into_iter()
        .flat_map(|tag| {
            let changes = match (old.get(tag), new.get(tag)) {
                (Some(_), None) => vec![(Impact::Breaking, "element removed".to_owned())],
                (None, Some(_)) => vec![(Impact::Additive, "element added".to_owned())],
                (Some(old), Some(new)) => element(old, new),
                (None, None) => vec![],
            };
            changes.into_iter().map(move |(impact, what)| Change {
                impact,
                tag: tag.to_owned(),
                what,
            })
        })
        .collect()
}

type Found = Vec<(Impact, String)>;

fn element(old: &Element, new: &Element) -> Found {
    let attrs = |e: &Element| -> BTreeMap<String, AttributeKind> {
        e.attributes.iter().map(|a| (a.name.clone(), a.ty.kind.clone())).collect()
    };
    let props = |e: &Element| -> BTreeMap<String, AttributeKind> {
        e.properties.iter().map(|p| (p.name.clone(), p.kind.clone())).collect()
    };
    let events = |e: &Element| -> BTreeMap<String, String> {
        e.events.iter().map(|v| (v.name.clone(), v.text.clone())).collect()
    };
    let slots = |e: &Element| -> BTreeMap<String, String> {
        e.slots
            .iter()
            .map(|s| match s {
                Slot::Default => (String::new(), String::new()),
                Slot::Named { name, .. } => (name.clone(), name.clone()),
            })
            .collect()
    };
    [
        typed("attribute", &attrs(old), &attrs(new)),
        typed("property", &props(old), &props(new)),
        compare("event", &events(old), &events(new), |name, old, new| {
            if old == new {
                vec![]
            } else {
                vec![(Impact::Breaking, format!("event `{name}` detail type `{old}` → `{new}`"))]
            }
        }),
        compare("slot", &slots(old), &slots(new), |_, _, _| vec![]),
    ]
    .concat()
}

/// Removed, added and common keys of two maps; `common` reports changes of
/// a key in both.
fn compare<V>(
    noun: &str,
    old: &BTreeMap<String, V>,
    new: &BTreeMap<String, V>,
    common: impl Fn(&str, &V, &V) -> Found,
) -> Found {
    let removed_or_common = old.iter().flat_map(|(name, before)| {
        new.get(name).map_or_else(
            || vec![(Impact::Breaking, format!("{noun} `{name}` removed"))],
            |after| common(name, before, after),
        )
    });
    let added = new
        .keys()
        .filter(|name| !old.contains_key(*name))
        .map(|name| (Impact::Additive, format!("{noun} `{name}` added")));
    removed_or_common.chain(added).collect()
}

fn typed(
    noun: &str,
    old: &BTreeMap<String, AttributeKind>,
    new: &BTreeMap<String, AttributeKind>,
) -> Found {
    compare(noun, old, new, |name, old, new| match (literals(old), literals(new)) {
        (Some(before), Some(after)) if rust_type(old) == rust_type(new) => {
            before
                .iter()
                .filter(|v| !after.contains(v))
                .map(|value| (Impact::Breaking, format!("{noun} `{name}` variant {value} removed")))
                .chain(after.iter().filter(|v| !before.contains(v)).map(|value| {
                    (Impact::Additive, format!("{noun} `{name}` variant {value} added"))
                }))
                .collect()
        }
        _ if old != new => vec![(
            Impact::Breaking,
            format!("{noun} `{name}` type `{}` → `{}`", rust_type(old), rust_type(new)),
        )],
        _ => vec![],
    })
}

/// The literal values of an all-literal union, quoted as in TS.
fn literals(kind: &AttributeKind) -> Option<Vec<String>> {
    let (AttributeKind::Union(members) | AttributeKind::Alias { members, .. }) = kind else {
        return None;
    };
    members
        .iter()
        .map(|member| match member {
            UnionMember::StringLiteral { value, .. } => Some(format!("{value:?}")),
            UnionMember::NumberLiteral { text, .. } => Some(text.clone()),
            UnionMember::String | UnionMember::Number | UnionMember::Boolean => None,
        })
        .collect()
}

/// The Rust type a field of `kind` gets, short: an anonymous union is
/// `enum`, a JSON value its shape.
fn rust_type(kind: &AttributeKind) -> String {
    match kind {
        AttributeKind::String | AttributeKind::JsOnly(_) | AttributeKind::Unknown(_) => {
            "String".to_owned()
        }
        AttributeKind::Number => "f64".to_owned(),
        AttributeKind::Boolean => "bool".to_owned(),
        AttributeKind::Union(members) => union(members),
        AttributeKind::Alias { name, .. } => name.clone(),
        AttributeKind::Json(shape) => shape_type(shape),
    }
}

fn union(members: &[UnionMember]) -> String {
    let open: Vec<&str> = members
        .iter()
        .filter_map(|member| match member {
            UnionMember::String => Some("String"),
            UnionMember::Number => Some("f64"),
            UnionMember::Boolean => Some("bool"),
            UnionMember::StringLiteral { .. } | UnionMember::NumberLiteral { .. } => None,
        })
        .collect();
    if open.is_empty() {
        "enum".to_owned()
    } else {
        format!("enum {{ literals, {} }}", open.join(", "))
    }
}

fn shape_type(shape: &JsonShape) -> String {
    match shape {
        JsonShape::String => "String".to_owned(),
        JsonShape::Number => "f64".to_owned(),
        JsonShape::Boolean => "bool".to_owned(),
        JsonShape::Union { name: Some(name), .. } | JsonShape::Object { name: Some(name), .. } => {
            name.clone()
        }
        JsonShape::Union { members, .. } => union(members),
        JsonShape::Object { name: None, .. } => "struct".to_owned(),
        JsonShape::Array(item) | JsonShape::OneOrMany(item) => {
            format!("Vec<{}>", shape_type(item))
        }
        JsonShape::Tuple(items) => {
            let items: Vec<String> = items.iter().map(|(s, _)| shape_type(s)).collect();
            format!("({})", items.join(", "))
        }
        JsonShape::Rest { first, rest } => {
            format!("({}, Vec<{}>)", shape_type(first), shape_type(rest))
        }
        JsonShape::Map(value) => format!("BTreeMap<String, {}>", shape_type(value)),
    }
}

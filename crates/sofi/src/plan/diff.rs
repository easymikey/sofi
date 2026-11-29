//! What changes for Rust users between the elements of two manifests.

use std::collections::BTreeMap;

use sofi_types::{
    diff::{Change, Magnitude},
    element::TagName,
};

use crate::{
    GeneratedModule,
    model::{Access, Element, JsonShape, Nullish, Property, Slot, UnionMember, ValueKind},
};

/// Changes from `old` to `new`, by tag.
pub(crate) fn elements(old: &[Element], new: &[Element]) -> Vec<Change> {
    let old: BTreeMap<&TagName, &Element> = old.iter().map(|e| (&e.tag, e)).collect();
    let new: BTreeMap<&TagName, &Element> = new.iter().map(|e| (&e.tag, e)).collect();
    let tags: std::collections::BTreeSet<&TagName> =
        old.keys().chain(new.keys()).copied().collect();
    tags.into_iter()
        .flat_map(|tag| {
            let changes = match (old.get(tag), new.get(tag)) {
                (Some(_), None) => vec![(Magnitude::Major, "element removed".to_owned())],
                (None, Some(_)) => vec![(Magnitude::Minor, "element added".to_owned())],
                (Some(old), Some(new)) => element(old, new),
                (None, None) => vec![],
            };
            changes.into_iter().map(move |(magnitude, message)| Change {
                magnitude,
                tag: tag.clone(),
                message,
            })
        })
        .collect()
}

type ElementChanges = Vec<(Magnitude, String)>;

fn element(old: &Element, new: &Element) -> ElementChanges {
    let attrs = |e: &Element| -> BTreeMap<String, ValueKind> {
        e.attributes.iter().map(|a| (a.name.clone(), a.ty.kind.clone())).collect()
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
        compare("attribute", &attrs(old), &attrs(new), |name, old, new| {
            type_changes("attribute", name, old, new)
        }),
        compare("property", &properties(old), &properties(new), property_changes),
        compare("event", &events(old), &events(new), event_detail_change),
        compare("slot", &slots(old), &slots(new), |_, _, _| vec![]),
    ]
    .concat()
}

fn properties(element: &Element) -> BTreeMap<String, (&Property, Access)> {
    element
        .properties
        .iter()
        .map(|p| (p.name.clone(), (p, p.access)))
        .chain(element.reflected_properties.iter().map(|p| (p.name.clone(), (p, Access::ReadOnly))))
        .collect()
}

fn property_changes(
    name: &str,
    (old, before): &(&Property, Access),
    (new, after): &(&Property, Access),
) -> ElementChanges {
    let setter = match (before, after) {
        (Access::ReadWrite, Access::ReadOnly) => {
            Some((Magnitude::Major, format!("property `{name}` setter removed")))
        }
        (Access::ReadOnly, Access::ReadWrite) => {
            Some((Magnitude::Minor, format!("property `{name}` setter added")))
        }
        (Access::ReadWrite, Access::ReadWrite) if old.kind != new.kind => changed_type(
            &format!("property `{name}` setter"),
            &js_property_type(&old.kind),
            &js_property_type(&new.kind),
        ),
        _ => None,
    };
    let presence = if optional(new) { "optional" } else { "required" };
    let getter = (optional(old) != optional(new))
        .then(|| (Magnitude::Major, format!("property `{name}` getter return became {presence}")));
    getter_changes(name, old, new).into_iter().chain(setter).chain(getter).collect()
}

fn optional(property: &Property) -> bool {
    property.only_nullish.unwrap_or(property.nullish) != Nullish::Neither
}

fn changed_type(label: &str, before: &str, after: &str) -> Option<(Magnitude, String)> {
    (before != after).then(|| (Magnitude::Major, format!("{label} type `{before}` → `{after}`")))
}

fn js_property_type(kind: &ValueKind) -> String {
    crate::codegen::property_type(kind).0.to_string().replace(" :: ", "::")
}

fn getter_changes(name: &str, old: &Property, new: &Property) -> ElementChanges {
    if old.kind == new.kind {
        return vec![];
    }
    let js = |p: &Property| matches!(&p.kind, ValueKind::JsOnly(_) | ValueKind::Unknown(_));
    if !js(old) && !js(new) {
        return type_changes("property", name, &old.kind, &new.kind);
    }
    let base = |p: &Property| if js(p) { js_property_type(&p.kind) } else { rust_type(&p.kind) };
    let before = base(old);
    let after = base(new);
    if before == after {
        return vec![];
    }
    let wrap = |p: &Property, ty: String| if optional(p) { format!("Option<{ty}>") } else { ty };
    changed_type(&format!("property `{name}` getter"), &wrap(old, before), &wrap(new, after))
        .into_iter()
        .collect()
}

/// Removed, added and common keys of two maps; `common` reports changes of
/// a key in both.
fn compare<V>(
    noun: &str,
    old: &BTreeMap<String, V>,
    new: &BTreeMap<String, V>,
    common: impl Fn(&str, &V, &V) -> ElementChanges,
) -> ElementChanges {
    // The default slot is the one key without a name.
    let label = |name: &str| {
        Some(name)
            .filter(|name| !name.is_empty())
            .map(|name| format!("{noun} `{name}`"))
            .unwrap_or_else(|| format!("default {noun}"))
    };
    let removed_or_common = old.iter().flat_map(|(name, before)| {
        new.get(name)
            .map(|after| common(name, before, after))
            .unwrap_or_else(|| vec![(Magnitude::Major, format!("{} removed", label(name)))])
    });
    let added = new
        .keys()
        .filter(|name| !old.contains_key(*name))
        .map(|name| (Magnitude::Minor, format!("{} added", label(name))));
    removed_or_common.chain(added).collect()
}

/// A changed detail type of an event in both versions.
fn event_detail_change<V: PartialEq + std::fmt::Display>(
    name: &str,
    old: &V,
    new: &V,
) -> ElementChanges {
    (old != new)
        .then(|| (Magnitude::Major, format!("event `{name}` detail type `{old}` → `{new}`")))
        .into_iter()
        .collect()
}

/// Removed and added literal variants of an attribute or property.
fn variant_changes(noun: &str, name: &str, before: &[String], after: &[String]) -> ElementChanges {
    let removed =
        |value: &String| (Magnitude::Major, format!("{noun} `{name}` variant {value} removed"));
    let added =
        |value: &String| (Magnitude::Minor, format!("{noun} `{name}` variant {value} added"));
    before
        .iter()
        .filter(|v| !after.contains(v))
        .map(removed)
        .chain(after.iter().filter(|v| !before.contains(v)).map(added))
        .collect()
}

fn type_changes(noun: &str, name: &str, old: &ValueKind, new: &ValueKind) -> ElementChanges {
    match (literals(old), literals(new)) {
        (Some(before), Some(after)) if rust_type(old) == rust_type(new) => {
            variant_changes(noun, name, &before, &after)
        }
        _ if old != new => vec![(
            Magnitude::Major,
            format!("{noun} `{name}` type `{}` → `{}`", rust_type(old), rust_type(new)),
        )],
        _ => vec![],
    }
}

/// The literal values of an all-literal union, quoted as in TS.
fn literals(kind: &ValueKind) -> Option<Vec<String>> {
    kind.union_members()?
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
fn rust_type(kind: &ValueKind) -> String {
    match kind {
        ValueKind::String | ValueKind::JsOnly(_) | ValueKind::Unknown(_) => "String".to_owned(),
        ValueKind::Number => "f64".to_owned(),
        ValueKind::Boolean => "bool".to_owned(),
        ValueKind::Union(members) => union(members),
        ValueKind::Alias { name, .. } => name.clone(),
        ValueKind::Json(shape) => shape_type(shape),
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

/// What changes for Rust users between the elements of two modules, in tag
/// order. `None` is a module without elements, as when `only` and `except`
/// keep none of one side's.
///
/// ```no_run
/// # fn main() -> Result<(), sofi::Errors> {
/// use sofi::html::Elements;
///
/// let old = Elements::new("old/custom-elements.json").generate()?;
/// let new = Elements::new("new/custom-elements.json").generate()?;
/// let changes = sofi::__private::diff(&old, &new);
/// # let _ = changes;
/// # Ok(())
/// # }
/// ```
#[must_use]
pub fn diff<'a>(
    old: impl Into<Option<&'a GeneratedModule>>,
    new: impl Into<Option<&'a GeneratedModule>>,
) -> Vec<Change> {
    elements(
        old.into().map(GeneratedModule::elements).unwrap_or(&[]),
        new.into().map(GeneratedModule::elements).unwrap_or(&[]),
    )
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::html;

    /// The elements of the fixture manifest `name` of this crate's tests.
    fn generated(name: &str) -> GeneratedModule {
        html::Elements::new(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures").join(name),
        )
        .generate()
        .unwrap()
    }

    #[test]
    fn diff_against_no_module_adds_or_removes_every_element() {
        let module = generated("button.json");
        let added = diff(None, &module);
        let removed = diff(&module, None);
        assert_eq!(added.len(), module.elements().len());
        assert!(added.iter().all(|change| change.message == "element added"));
        assert_eq!(removed.len(), added.len());
        assert!(removed.iter().all(|change| change.message == "element removed"));
    }

    #[test]
    fn diff_of_a_module_with_itself_is_empty() {
        let module = generated("button.json");
        assert_eq!(diff(&module, &module), Vec::new());
    }
}

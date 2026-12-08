//! What changes for Rust users between the elements of two manifests.

use std::collections::{BTreeMap, BTreeSet};

use sofi_types::{
    diff::{Change, Magnitude},
    element::TagName,
};

use crate::{
    GeneratedModule,
    model::{
        Access, Element, JsPropertyType, JsonShape, Property, SlotKey, UnionMember, ValueKind,
    },
};

enum MergeItem<'a, K, V> {
    Old(&'a K),
    New(&'a K),
    Both(&'a K, V, V),
}

impl<K, V: Copy> Clone for MergeItem<'_, K, V> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<K, V: Copy> Copy for MergeItem<'_, K, V> {}

fn merge_entries<'a, K: Ord + 'a, V: 'a>(
    old: impl Iterator<Item = (&'a K, V)>,
    new: impl Iterator<Item = (&'a K, V)>,
) -> impl Iterator<Item = MergeItem<'a, K, V>> {
    let mut left = old.peekable();
    let mut right = new.peekable();
    core::iter::from_fn(move || match (left.peek(), right.peek()) {
        (Some(&(lk, _)), Some(&(rk, _))) => match lk.cmp(rk) {
            std::cmp::Ordering::Less => left.next().map(|(k, _)| MergeItem::Old(k)),
            std::cmp::Ordering::Greater => right.next().map(|(k, _)| MergeItem::New(k)),
            std::cmp::Ordering::Equal => {
                left.next().zip(right.next()).map(|((k, lv), (_, rv))| MergeItem::Both(k, lv, rv))
            }
        },
        (Some(_), None) => left.next().map(|(k, _)| MergeItem::Old(k)),
        (None, Some(_)) => right.next().map(|(k, _)| MergeItem::New(k)),
        (None, None) => None,
    })
}

fn element_change_item<'a>(
    item: MergeItem<'a, &'a TagName, &'a Element>,
) -> (&'a TagName, ElementChanges) {
    match item {
        MergeItem::Old(tag) => (tag, vec![(Magnitude::Major, "element removed".to_owned())]),
        MergeItem::New(tag) => (tag, vec![(Magnitude::Minor, "element added".to_owned())]),
        MergeItem::Both(tag, old, new) => (tag, element(old, new)),
    }
}

/// Changes from `old` to `new`, by tag.
pub(crate) fn elements(old: &[Element], new: &[Element]) -> Vec<Change> {
    let old: BTreeMap<&TagName, &Element> = old.iter().map(|e| (&e.tag, e)).collect();
    let new: BTreeMap<&TagName, &Element> = new.iter().map(|e| (&e.tag, e)).collect();
    merge_entries(old.iter().map(|(k, v)| (k, *v)), new.iter().map(|(k, v)| (k, *v)))
        .flat_map(|item| {
            let (tag, changes) = element_change_item(item);
            changes.into_iter().map(move |(magnitude, message)| Change {
                magnitude,
                tag: (*tag).clone(),
                message,
            })
        })
        .collect()
}

type ElementChanges = Vec<(Magnitude, String)>;

fn attrs(e: &Element) -> BTreeMap<&str, &ValueKind> {
    e.attributes.iter().map(|a| (a.name.as_str(), &a.ty.kind)).collect()
}

fn events(e: &Element) -> BTreeMap<&str, &str> {
    e.events.iter().map(|v| (v.name.as_str(), v.text.as_str())).collect()
}

fn slots(e: &Element) -> BTreeSet<SlotKey<'_>> {
    e.slots.iter().map(crate::model::Slot::key).collect()
}

fn element(old: &Element, new: &Element) -> ElementChanges {
    let named = |noun| move |name: &&str| format!("{noun} `{name}`");
    let slot_label = |key: &SlotKey<'_>| match key {
        SlotKey::Default => "default slot".to_owned(),
        SlotKey::Named(name) => format!("slot `{name}`"),
    };
    let (old_slots, new_slots) = (slots(old), slots(new));
    [
        compare(attrs(old).iter(), attrs(new).iter(), named("attribute"), |name, old, new| {
            type_changes("attribute", name, old, new)
        }),
        compare(
            properties(old).iter(),
            properties(new).iter(),
            named("property"),
            |name, old, new| property_changes(name, old, new),
        ),
        compare(events(old).iter(), events(new).iter(), named("event"), |name, old, new| {
            event_detail_change(name, old, new)
        }),
        compare(
            old_slots.iter().map(|k| (k, ())),
            new_slots.iter().map(|k| (k, ())),
            slot_label,
            |_, (), ()| vec![],
        ),
    ]
    .concat()
}

fn properties(element: &Element) -> BTreeMap<&str, (&Property, Access)> {
    element.js_fields().map(|p| (p.name.as_str(), (p, p.effective_access()))).collect()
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
        (Access::ReadWrite, Access::ReadWrite) => changed_type(
            &format!("property `{name}` setter"),
            &js_property_type(&old.ty),
            &js_property_type(&new.ty),
        ),
        _ => None,
    };
    let presence = if new.is_optional() { "optional" } else { "required" };
    let getter = (old.is_optional() != new.is_optional())
        .then(|| (Magnitude::Major, format!("property `{name}` getter return became {presence}")));
    getter_changes(name, old, new).into_iter().chain(setter).chain(getter).collect()
}

fn changed_type(label: &str, before: &str, after: &str) -> Option<(Magnitude, String)> {
    (before != after).then(|| (Magnitude::Major, format!("{label} type `{before}` → `{after}`")))
}

fn js_property_type(ty: &JsPropertyType) -> String {
    crate::codegen::property_type_of(ty).0.to_string().replace(" :: ", "::")
}

fn modelled_kind(ty: &JsPropertyType) -> Option<&ValueKind> {
    let kind = match ty {
        JsPropertyType::Modelled(vt) => &vt.kind,
        JsPropertyType::OnlyNullish { fallback: Some(fb), .. } => &fb.kind,
        JsPropertyType::JsOnly { .. }
        | JsPropertyType::OnlyNullish { fallback: None, .. }
        | JsPropertyType::Unmodelled { .. }
        | JsPropertyType::Untyped => return None,
    };
    match kind {
        ValueKind::String
        | ValueKind::Number
        | ValueKind::Boolean
        | ValueKind::Union(_)
        | ValueKind::Alias { .. }
        | ValueKind::Json(_) => Some(kind),
        ValueKind::JsOnly(_) | ValueKind::Unknown(_) => None,
    }
}

fn getter_changes(name: &str, old: &Property, new: &Property) -> ElementChanges {
    if let (Some(old_kind), Some(new_kind)) = (modelled_kind(&old.ty), modelled_kind(&new.ty)) {
        return type_changes("property", name, old_kind, new_kind);
    }
    let base = |p: &Property| {
        modelled_kind(&p.ty).map(rust_type).unwrap_or_else(|| js_property_type(&p.ty))
    };
    let before = base(old);
    let after = base(new);
    if before == after {
        return vec![];
    }
    let wrap =
        |p: &Property, ty: String| if p.is_optional() { format!("Option<{ty}>") } else { ty };
    changed_type(&format!("property `{name}` getter"), &wrap(old, before), &wrap(new, after))
        .into_iter()
        .collect()
}

/// Removed, added and common keys of two sorted entry iterators in one lockstep pass.
fn compare<'a, K: Ord + 'a, V: 'a>(
    old: impl Iterator<Item = (&'a K, V)>,
    new: impl Iterator<Item = (&'a K, V)>,
    label: impl Fn(&K) -> String,
    common: impl Fn(&K, V, V) -> ElementChanges,
) -> ElementChanges {
    let (primary, added): (Vec<_>, Vec<_>) = merge_entries(old, new)
        .map(|item| match item {
            MergeItem::Old(key) => Ok(vec![(Magnitude::Major, format!("{} removed", label(key)))]),
            MergeItem::Both(key, before, after) => Ok(common(key, before, after)),
            MergeItem::New(key) => Err((Magnitude::Minor, format!("{} added", label(key)))),
        })
        .partition(Result::is_ok);
    primary
        .into_iter()
        .flatten()
        .flatten()
        .chain(added.into_iter().filter_map(Result::err))
        .collect()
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
    let before_set: BTreeSet<&str> = before.iter().map(String::as_str).collect();
    let after_set: BTreeSet<&str> = after.iter().map(String::as_str).collect();
    let removed =
        |value: &String| (Magnitude::Major, format!("{noun} `{name}` variant {value} removed"));
    let added =
        |value: &String| (Magnitude::Minor, format!("{noun} `{name}` variant {value} added"));
    before
        .iter()
        .filter(|v| !after_set.contains(v.as_str()))
        .map(removed)
        .chain(after.iter().filter(|v| !before_set.contains(v.as_str())).map(added))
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
/// let changes = sofi::diff::diff(&old, &new);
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

    #[expect(clippy::disallowed_methods, reason = "test writes temporary manifest fixtures")]
    fn build_module(json: &str) -> GeneratedModule {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("custom-elements.json");
        std::fs::write(&path, json).unwrap();
        html::Elements::new(path).generate().unwrap()
    }

    #[rstest::rstest]
    #[case::removed_and_added_variant(
        r#"{"modules":[{"path":"a.js","declarations":[{"name":"A","customElement":true,"tagName":"x-a","attributes":[{"name":"size","type":{"text":"'s' | 'm'"}}]}]}]}"#,
        r#"{"modules":[{"path":"a.js","declarations":[{"name":"A","customElement":true,"tagName":"x-a","attributes":[{"name":"size","type":{"text":"'m' | 'l'"}}]}]}]}"#,
        &["attribute `size` variant \"s\" removed", "attribute `size` variant \"l\" added"],
    )]
    #[case::property_setter_removed(
        r#"{"modules":[{"path":"a.js","declarations":[{"name":"A","customElement":true,"tagName":"x-a","members":[{"kind":"field","name":"val","type":{"text":"number"}}]}]}]}"#,
        r#"{"modules":[{"path":"a.js","declarations":[{"name":"A","customElement":true,"tagName":"x-a","members":[{"kind":"field","name":"val","readonly":true,"type":{"text":"number"}}]}]}]}"#,
        &["property `val` setter removed"],
    )]
    #[case::reflected_attribute_property_stays_readonly(
        r#"{"modules":[{"path":"a.js","declarations":[{"name":"A","customElement":true,"tagName":"x-a","members":[{"kind":"field","name":"val","attribute":"val","type":{"text":"string"}}]}]}]}"#,
        r#"{"modules":[{"path":"a.js","declarations":[{"name":"A","customElement":true,"tagName":"x-a","members":[{"kind":"field","name":"val","attribute":"val","readonly":true,"type":{"text":"string"}}]}]}]}"#,
        &[],
    )]
    fn parameterized_diff_cases(
        #[case] old_json: &str,
        #[case] new_json: &str,
        #[case] expected: &[&str],
    ) {
        let actual: Vec<String> = diff(&build_module(old_json), &build_module(new_json))
            .into_iter()
            .map(|c| c.message)
            .collect();
        assert_eq!(actual, expected);
    }
}

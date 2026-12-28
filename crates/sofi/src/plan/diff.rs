//! Changes to Rust bindings between two manifests.

use std::collections::{BTreeMap, BTreeSet};

use sofi_codegen::{
    engine::tooling::property_type,
    ir::{
        Access, Detail, Element, Event, JsPropertyType, JsonShape, Property, Slot, SlotKey,
        UnionMember, ValueKind,
    },
};
use sofi_types::{
    diff::{Change, Magnitude},
    element::TagName,
};

use crate::GeneratedModule;

enum Entry<'a, K, V> {
    Old(&'a K),
    New(&'a K),
    Both(&'a K, V, V),
}

impl<K, V: Copy> Clone for Entry<'_, K, V> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<K, V: Copy> Copy for Entry<'_, K, V> {}

fn merge_entries<'a, K: Ord + 'a, V: 'a>(
    old: impl Iterator<Item = (&'a K, V)>,
    new: impl Iterator<Item = (&'a K, V)>,
) -> impl Iterator<Item = Entry<'a, K, V>> {
    let mut left = old.peekable();
    let mut right = new.peekable();
    core::iter::from_fn(move || match (left.peek(), right.peek()) {
        (Some(&(old_key, _)), Some(&(new_key, _))) => match old_key.cmp(new_key) {
            std::cmp::Ordering::Less => left.next().map(|(k, _)| Entry::Old(k)),
            std::cmp::Ordering::Greater => right.next().map(|(k, _)| Entry::New(k)),
            std::cmp::Ordering::Equal => left
                .next()
                .zip(right.next())
                .map(|((k, before), (_, after))| Entry::Both(k, before, after)),
        },
        (Some(_), None) => left.next().map(|(k, _)| Entry::Old(k)),
        (None, Some(_)) => right.next().map(|(k, _)| Entry::New(k)),
        (None, None) => None,
    })
}

fn changes_for_tag<'a>(item: Entry<'a, &'a TagName, &'a Element>) -> (&'a TagName, ElementChanges) {
    match item {
        Entry::Old(tag) => (tag, vec![(Magnitude::Major, "element removed".to_owned())]),
        Entry::New(tag) => (tag, vec![(Magnitude::Minor, "element added".to_owned())]),
        Entry::Both(tag, old, new) => (tag, compare_element(old, new)),
    }
}

/// Changes from `old` to `new`, by tag.
pub(crate) fn elements(old: &[Element], new: &[Element]) -> Vec<Change> {
    let old: BTreeMap<&TagName, &Element> = old.iter().map(|e| (&e.tag, e)).collect();
    let new: BTreeMap<&TagName, &Element> = new.iter().map(|e| (&e.tag, e)).collect();
    merge_entries(old.iter().map(|(k, v)| (k, *v)), new.iter().map(|(k, v)| (k, *v)))
        .flat_map(|item| {
            let (tag, changes) = changes_for_tag(item);
            changes.into_iter().map(move |(magnitude, message)| Change {
                magnitude,
                tag: (*tag).clone(),
                message,
            })
        })
        .collect()
}

type ElementChanges = Vec<(Magnitude, String)>;

fn attributes(element: &Element) -> BTreeMap<&str, &ValueKind> {
    element
        .attributes
        .iter()
        .map(|attribute| (attribute.name.as_str(), &attribute.ty.kind))
        .collect()
}

fn events(element: &Element) -> BTreeMap<&str, &Event> {
    element.events.iter().map(|event| (event.name.as_str(), event)).collect()
}

fn slots(element: &Element) -> BTreeSet<SlotKey<'_>> {
    element.slots.iter().map(Slot::key).collect()
}

fn compare_element(old: &Element, new: &Element) -> ElementChanges {
    let named = |noun| move |name: &&str| format!("{noun} `{name}`");
    let slot_label = |key: &SlotKey<'_>| match key {
        SlotKey::Default => "default slot".to_owned(),
        SlotKey::Named(name) => format!("slot `{name}`"),
    };
    let (old_slots, new_slots) = (slots(old), slots(new));
    [
        compare_members(
            attributes(old).iter(),
            attributes(new).iter(),
            named("attribute"),
            |name, old, new| type_changes("attribute", name, old, new),
        ),
        compare_members(
            properties(old).iter(),
            properties(new).iter(),
            named("property"),
            |name, old, new| property_changes(name, old, new),
        ),
        compare_members(
            events(old).iter(),
            events(new).iter(),
            named("event"),
            |name, old, new| event_detail_change(name, old, new),
        ),
        compare_members(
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
            &property_type(&old.ty),
            &property_type(&new.ty),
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

fn modelled_kind(ty: &JsPropertyType) -> Option<&ValueKind> {
    let kind = match ty {
        JsPropertyType::Modelled(value) => &value.kind,
        JsPropertyType::OnlyNullish { fallback: Some(fallback), .. } => &fallback.kind,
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
    let getter_type =
        |p: &Property| modelled_kind(&p.ty).map(rust_type).unwrap_or_else(|| property_type(&p.ty));
    let before = getter_type(old);
    let after = getter_type(new);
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
fn compare_members<'a, K: Ord + 'a, V: 'a>(
    old: impl Iterator<Item = (&'a K, V)>,
    new: impl Iterator<Item = (&'a K, V)>,
    label: impl Fn(&K) -> String,
    common: impl Fn(&K, V, V) -> ElementChanges,
) -> ElementChanges {
    let (primary, added): (Vec<_>, Vec<_>) = merge_entries(old, new)
        .map(|item| match item {
            Entry::Old(key) => Ok(vec![(Magnitude::Major, format!("{} removed", label(key)))]),
            Entry::Both(key, before, after) => Ok(common(key, before, after)),
            Entry::New(key) => Err((Magnitude::Minor, format!("{} added", label(key)))),
        })
        .partition(Result::is_ok);
    primary
        .into_iter()
        .flatten()
        .flatten()
        .chain(added.into_iter().filter_map(Result::err))
        .collect()
}

fn detail_label(event: &Event) -> String {
    match &event.detail {
        Detail::Mapped(shape) => shape_type(shape),
        Detail::JsOnly | Detail::None => event.text.clone(),
    }
}

/// A changed detail type of an event in both versions.
fn event_detail_change(name: &str, old: &Event, new: &Event) -> ElementChanges {
    let changed = match (&old.detail, &new.detail) {
        (Detail::Mapped(before), Detail::Mapped(after)) => before != after,
        (Detail::JsOnly, Detail::JsOnly) | (Detail::None, Detail::None) => old.text != new.text,
        (Detail::Mapped(_), Detail::JsOnly | Detail::None)
        | (Detail::JsOnly, Detail::Mapped(_) | Detail::None)
        | (Detail::None, Detail::Mapped(_) | Detail::JsOnly) => true,
    };
    changed
        .then(|| {
            (
                Magnitude::Major,
                format!(
                    "event `{name}` detail type `{}` → `{}`",
                    detail_label(old),
                    detail_label(new)
                ),
            )
        })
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
    use crate::{
        GeneratedModule,
        plan::{diff::diff, elements::html},
    };

    #[test]
    fn diff_against_no_module_adds_or_removes_every_element() {
        let module = build_module(include_str!("../../../../tests/fixtures/button.json"));
        let added = diff(None, &module);
        let removed = diff(&module, None);
        assert_eq!(added.len(), module.elements().len());
        assert!(added.iter().all(|change| change.message == "element added"));
        assert_eq!(removed.len(), added.len());
        assert!(removed.iter().all(|change| change.message == "element removed"));
    }

    #[test]
    fn diff_of_a_module_with_itself_is_empty() {
        let module = build_module(include_str!("../../../../tests/fixtures/button.json"));
        assert_eq!(diff(&module, &module), Vec::new());
    }

    fn build_module(json: &str) -> GeneratedModule {
        html::Elements::from_manifest_json(json).generate().unwrap()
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
    #[case::mapped_event_detail_change(
        r#"{"modules":[{"path":"a.js","declarations":[{"name":"A","customElement":true,"tagName":"x-a","events":[{"name":"go","type":{"text":"CustomEvent<number>"}}]}]}]}"#,
        r#"{"modules":[{"path":"a.js","declarations":[{"name":"A","customElement":true,"tagName":"x-a","events":[{"name":"go","type":{"text":"CustomEvent<string>"}}]}]}]}"#,
        &["event `go` detail type `f64` → `String`"],
    )]
    #[case::event_detail_jsonly_to_mapped(
        r#"{"modules":[{"path":"a.js","declarations":[{"name":"A","customElement":true,"tagName":"x-a","events":[{"name":"go","type":{"text":"Event"}}]}]}]}"#,
        r#"{"modules":[{"path":"a.js","declarations":[{"name":"A","customElement":true,"tagName":"x-a","events":[{"name":"go","type":{"text":"CustomEvent<number>"}}]}]}]}"#,
        &["event `go` detail type `Event` → `f64`"],
    )]
    #[case::event_detail_none_to_mapped(
        r#"{"modules":[{"path":"a.js","declarations":[{"name":"A","customElement":true,"tagName":"x-a","events":[{"name":"go"}]}]}]}"#,
        r#"{"modules":[{"path":"a.js","declarations":[{"name":"A","customElement":true,"tagName":"x-a","events":[{"name":"go","type":{"text":"CustomEvent<number>"}}]}]}]}"#,
        &["event `go` detail type `` → `f64`"],
    )]
    #[case::event_detail_jsonly_same(
        r#"{"modules":[{"path":"a.js","declarations":[{"name":"A","customElement":true,"tagName":"x-a","events":[{"name":"go","type":{"text":"Event"}}]}]}]}"#,
        r#"{"modules":[{"path":"a.js","declarations":[{"name":"A","customElement":true,"tagName":"x-a","events":[{"name":"go","type":{"text":"Event"}}]}]}]}"#,
        &[],
    )]
    #[case::event_detail_jsonly_change(
        r#"{"modules":[{"path":"a.js","declarations":[{"name":"A","customElement":true,"tagName":"x-a","events":[{"name":"go","type":{"text":"Event"}}]}]}]}"#,
        r#"{"modules":[{"path":"a.js","declarations":[{"name":"A","customElement":true,"tagName":"x-a","events":[{"name":"go","type":{"text":"MouseEvent"}}]}]}]}"#,
        &["event `go` detail type `Event` → `MouseEvent`"],
    )]
    #[case::event_detail_none_same(
        r#"{"modules":[{"path":"a.js","declarations":[{"name":"A","customElement":true,"tagName":"x-a","events":[{"name":"go"}]}]}]}"#,
        r#"{"modules":[{"path":"a.js","declarations":[{"name":"A","customElement":true,"tagName":"x-a","events":[{"name":"go"}]}]}]}"#,
        &[],
    )]
    #[case::event_detail_none_to_jsonly(
        r#"{"modules":[{"path":"a.js","declarations":[{"name":"A","customElement":true,"tagName":"x-a","events":[{"name":"go"}]}]}]}"#,
        r#"{"modules":[{"path":"a.js","declarations":[{"name":"A","customElement":true,"tagName":"x-a","events":[{"name":"go","type":{"text":"Event"}}]}]}]}"#,
        &["event `go` detail type `` → `Event`"],
    )]
    #[case::event_detail_mapped_to_none(
        r#"{"modules":[{"path":"a.js","declarations":[{"name":"A","customElement":true,"tagName":"x-a","events":[{"name":"go","type":{"text":"CustomEvent<number>"}}]}]}]}"#,
        r#"{"modules":[{"path":"a.js","declarations":[{"name":"A","customElement":true,"tagName":"x-a","events":[{"name":"go"}]}]}]}"#,
        &["event `go` detail type `f64` → ``"],
    )]
    #[case::event_detail_mapped_to_jsonly(
        r#"{"modules":[{"path":"a.js","declarations":[{"name":"A","customElement":true,"tagName":"x-a","events":[{"name":"go","type":{"text":"CustomEvent<number>"}}]}]}]}"#,
        r#"{"modules":[{"path":"a.js","declarations":[{"name":"A","customElement":true,"tagName":"x-a","events":[{"name":"go","type":{"text":"Event"}}]}]}]}"#,
        &["event `go` detail type `f64` → `Event`"],
    )]
    #[case::event_detail_jsonly_to_none(
        r#"{"modules":[{"path":"a.js","declarations":[{"name":"A","customElement":true,"tagName":"x-a","events":[{"name":"go","type":{"text":"Event"}}]}]}]}"#,
        r#"{"modules":[{"path":"a.js","declarations":[{"name":"A","customElement":true,"tagName":"x-a","events":[{"name":"go"}]}]}]}"#,
        &["event `go` detail type `Event` → ``"],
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

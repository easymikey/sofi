//! Lowers a manifest to the element model: inheritance, slots, events,
//! dependencies.

use sofi_types::element::{InvalidTagName, TagName};
use swc_ecma_ast::{TsEntityName, TsType};

use super::{
    Access, Attribute, CssCustomProperty, Detail, Element, Event, HostKind, HostValue, JsonShape,
    Module, ModulePath, Named, Nullish, NullishExpansion, Property, Slot, Style, ValueKind,
    ValueType,
    typescript::{
        TypeLookup, nullish_expansion, parse_in, parse_typed, text_of, type_arguments,
        union_members, unparen, with_type,
    },
    value_type::split_host,
};
use crate::{
    manifest::declarations,
    manifest::{
        Deprecated,
        cem::{self, Manifest},
    },
};

/// The diagnostic when `name` is no markup name.
fn invalid_name(tag: &TagName, name: &str) -> Option<crate::Diagnostic> {
    (!is_markup_name(name))
        .then(|| crate::Diagnostic::InvalidName { tag: tag.clone(), name: name.to_owned() })
}

/// `attribute`, or the diagnostic when its name is no markup name.
fn valid_name(tag: &TagName, attribute: Attribute) -> Result<Attribute, crate::Diagnostic> {
    match invalid_name(tag, &attribute.name) {
        Some(diagnostic) => Err(diagnostic),
        None => Ok(attribute),
    }
}

/// The `Ok` values of `items`, and the diagnostics of the `Err` ones.
fn split<T>(
    items: impl Iterator<Item = Result<T, crate::Diagnostic>>,
) -> (Vec<T>, Vec<crate::Diagnostic>) {
    let (kept, rejected): (Vec<_>, Vec<_>) = items.partition(Result::is_ok);
    (kept.into_iter().flatten().collect(), rejected.into_iter().filter_map(Result::err).collect())
}

/// The first item of each key, in order.
fn first_by<T, K: Ord>(items: impl Iterator<Item = T>, key: impl Fn(&T) -> K) -> Vec<T> {
    items
        .scan(std::collections::BTreeSet::new(), |seen, item| {
            Some(crate::claim(seen, key(&item)).then_some(item))
        })
        .flatten()
        .collect()
}

/// The slots of `slots` whose names are markup names, or the default slot
/// when there are none, so `children` exists; with the diagnostics of the
/// others.
fn checked_slots(tag: &TagName, slots: Vec<Slot>) -> (Vec<Slot>, Vec<crate::Diagnostic>) {
    if slots.is_empty() {
        return (vec![Slot::Default], Vec::new());
    }
    split(slots.into_iter().map(|slot| {
        let invalid = match &slot {
            Slot::Default => None,
            Slot::Named { name, .. } => invalid_name(tag, name),
        };
        invalid.map(Err).unwrap_or(Ok(slot))
    }))
}

/// The dependencies of `declaration` that are tags; the others become
/// diagnostics.
pub(super) fn parsed_dependencies(
    tag: &TagName,
    declaration: &cem::Declaration,
) -> (Vec<TagName>, Vec<crate::Diagnostic>) {
    split(declaration.dependencies.iter().flatten().map(|entry| {
        entry.parse::<TagName>().map_err(|_| crate::Diagnostic::InvalidDependency {
            tag: tag.clone(),
            dependency: entry.clone(),
        })
    }))
}

/// Elements by first declaration of each tag, with the diagnostics of the
/// rest. Attributes: own ones (from
/// `attributes`, then attribute-reflecting `members`), then inherited ones
/// from the superclass and mixins declared in the same manifest, parent-first;
/// the first attribute of each name wins. Later declarations of a tag are
/// diagnostics.
pub(crate) fn elements(
    manifest: &Manifest,
    declarations: Option<&declarations::Declarations>,
) -> (Vec<Element>, Vec<crate::Diagnostic>) {
    let index = DeclarationIndex::new(manifest, declarations);
    let definitions: std::collections::BTreeMap<&str, &str> = manifest
        .modules
        .iter()
        .flat_map(|module| {
            module
                .exports
                .iter()
                .filter(|export| export.kind == "custom-element-definition")
                .map(|export| (export.name.as_str(), module.path.as_str()))
        })
        .collect();
    let tagged = manifest
        .modules
        .iter()
        .flat_map(|module| module.declarations.iter().map(move |d| (module.path.as_str(), d)))
        .filter(|(_, declaration)| declaration.custom_element)
        .filter_map(|(path, declaration)| {
            let text = declaration.tag_name.as_deref()?;
            let import = definitions.get(text).copied().unwrap_or(path);
            Some((path, import, declaration, text, text.parse::<TagName>()))
        });
    let registered = manifest
        .modules
        .iter()
        .flat_map(|module| module.exports.iter().map(move |export| (module, export)))
        .filter(|(_, export)| export.kind == "custom-element-definition")
        .filter_map(|(module, export)| Some((module, export, export.declaration.as_ref()?)))
        .filter(|(_, _, reference)| reference.package.is_none() && !reference.name.is_empty())
        .filter_map(|(module, export, reference)| {
            let &(path, declaration) = index.by_path.get(&(
                reference.module.as_deref().unwrap_or(&module.path),
                reference.name.as_str(),
            ))?;
            Some((path, module.path.as_str(), declaration, export.name.as_str()))
        })
        .filter(|(_, _, declaration, _)| {
            declaration.custom_element && declaration.tag_name.is_none()
        })
        .map(|(path, import, declaration, text)| {
            (path, import, declaration, text, text.parse::<TagName>())
        });
    let candidates: Vec<_> = tagged.chain(registered).collect();
    let (elements, diagnostics): (Vec<_>, Vec<_>) = candidates
        .iter()
        .enumerate()
        .map(|(position, candidate)| {
            let earlier = candidates.get(..position).unwrap_or_default();
            candidate_element(&index, earlier, candidate)
        })
        .unzip();
    (elements.into_iter().flatten().collect(), diagnostics.into_iter().flatten().collect())
}

/// A custom element candidate: its class module path, runtime import path,
/// declaration, tag text and that text parsed.
type ElementCandidate<'m> =
    (&'m str, &'m str, &'m cem::Declaration, &'m str, Result<TagName, InvalidTagName>);

/// The element `candidate` declares, or the diagnostics why it declares none;
/// `earlier` holds the candidates before it, which win a shared tag.
fn candidate_element(
    index: &DeclarationIndex<'_>,
    earlier: &[ElementCandidate<'_>],
    &(path, import, declaration, text, ref parsed): &ElementCandidate<'_>,
) -> (Option<Element>, Vec<crate::Diagnostic>) {
    let Ok(tag) = parsed else {
        let invalid =
            crate::Diagnostic::InvalidTag { tag: text.to_owned(), module: path.to_owned() };
        return (None, vec![invalid]);
    };
    if earlier.iter().any(|(_, _, _, _, before)| before.as_ref() == Ok(tag)) {
        let duplicate =
            crate::Diagnostic::DuplicateTag { tag: tag.clone(), module: path.to_owned() };
        return (None, vec![duplicate]);
    }
    let members = members(index, path, declaration);
    let (attributes, invalid) =
        split(members.attributes.into_iter().map(|attribute| valid_name(tag, attribute)));
    let (slots, bad_slots) = checked_slots(tag, members.slots);
    let (dependency_tags, bad_dependencies) = parsed_dependencies(tag, declaration);
    let properties = |reflected| {
        members
            .properties
            .iter()
            .filter(|(_, member)| member.attribute.is_some() == reflected)
            .map(|(at, member)| property(index.declarations, at, member))
            .collect()
    };
    let element = Element {
        summary: declaration.summary.clone(),
        description: declaration.description.clone(),
        deprecated: declaration.deprecated.clone(),
        methods: members.methods,
        attributes,
        properties: properties(false),
        reflected_properties: properties(true),
        events: members.events,
        style: members.style,
        slots,
        module: Module::Path(ModulePath(import.to_owned())),
        dependency_tags,
        manifest_tag: tag.clone(),
        tag: tag.clone(),
    };
    (Some(element), [invalid, bad_slots, bad_dependencies].concat())
}

/// Whether `name` can sit in markup unescaped as an attribute or slot name:
/// not empty, no whitespace or control character, none of `"'<>/={}`: braces
/// are format-string syntax in `rsx!`. Generated `is_name` applies the same
/// rule, minus braces, to the names of `data`/`aria`/`extra` pairs: those are
/// written by `Display` at run time, never put in an `rsx!`/`view!` literal.
pub(crate) fn is_markup_name(name: &str) -> bool {
    !name.is_empty()
        && !name.chars().any(|c| c.is_whitespace() || c.is_control() || "\"'<>/={}".contains(c))
}

/// Attributes, properties, events, methods and slots collected along the
/// inheritance walk; the first of each name wins.
pub(super) struct Members<'m> {
    attributes: Vec<Attribute>,
    properties: Vec<(&'m str, &'m cem::Member)>,
    events: Vec<Event>,
    methods: Vec<Named>,
    slots: Vec<Slot>,
    style: Style,
}

/// A manifest declaration with the path of the module declaring it.
type ModuleDeclaration<'m> = (&'m str, &'m cem::Declaration);

/// The slots, parts, CSS properties and states along `lineage`, the first of
/// each name.
fn style(lineage: &[ModuleDeclaration<'_>]) -> Style {
    let listed = |list: fn(&cem::Declaration) -> &[cem::Slot]| {
        first_by(lineage.iter().flat_map(|(_, node)| list(node)), |&item| item.name.as_str())
            .into_iter()
            .map(|item| Named {
                name: item.name.clone(),
                description: first_line(item.description.as_deref()),
                deprecated: item.deprecated.clone(),
            })
            .collect()
    };
    Style {
        slots: listed(|d| &d.slots),
        parts: listed(|d| &d.css_parts),
        css_custom_properties: first_by(
            lineage
                .iter()
                .flat_map(|(_, node)| &node.css_properties)
                .filter(|item| !item.name.is_empty()),
            |&item| item.name.as_str(),
        )
        .into_iter()
        .map(|item| CssCustomProperty {
            name: item.name.clone(),
            description: first_line(item.description.as_deref()),
            syntax: item.syntax.clone(),
            default: item.default.clone(),
        })
        .collect(),
        states: listed(|d| &d.css_states),
    }
}

/// Declarations by `(module path, name)` and by name alone.
pub(super) struct DeclarationIndex<'m> {
    by_path: std::collections::BTreeMap<(&'m str, &'m str), ModuleDeclaration<'m>>,
    by_name: std::collections::BTreeMap<&'m str, ModuleDeclaration<'m>>,
    declarations: Option<&'m declarations::Declarations>,
}

impl<'m> DeclarationIndex<'m> {
    fn new(manifest: &'m Manifest, declarations: Option<&'m declarations::Declarations>) -> Self {
        let entries: Vec<_> = manifest
            .modules
            .iter()
            .flat_map(|module| module.declarations.iter().map(move |d| (module.path.as_str(), d)))
            .collect();
        // The first declaration of a name wins: collect the last one of the reversed list.
        Self {
            by_path: entries
                .iter()
                .rev()
                .map(|&entry| ((entry.0, entry.1.name.as_str()), entry))
                .collect(),
            by_name: entries.iter().rev().map(|&entry| (entry.1.name.as_str(), entry)).collect(),
            declarations,
        }
    }

    fn resolve(&self, reference: &cem::Reference) -> Option<ModuleDeclaration<'m>> {
        reference
            .module
            .as_ref()
            .map(|module| self.by_path.get(&(module.as_str(), reference.name.as_str())))
            .unwrap_or_else(|| self.by_name.get(reference.name.as_str()))
            .copied()
    }
}

/// `declaration` and its ancestors depth-first, parents in order, each once,
/// on an explicit stack so a deep chain cannot overflow the call stack.
fn lineage<'m>(
    index: &DeclarationIndex<'m>,
    path: &'m str,
    declaration: &'m cem::Declaration,
) -> Vec<ModuleDeclaration<'m>> {
    std::iter::successors(
        Some((vec![(path, declaration)], std::collections::BTreeSet::new(), None)),
        |(stack, visited, _): &(Vec<ModuleDeclaration<'m>>, std::collections::BTreeSet<_>, _)| {
            let (&(at, current), rest) = stack.split_last()?;
            let key = (at, current.name.as_str());
            let fresh = !visited.contains(&key);
            let parents: Vec<_> = current
                .superclass
                .iter()
                .chain(&current.mixins)
                .filter_map(|parent| index.resolve(parent))
                .collect();
            Some((
                rest.iter().copied().chain(parents.into_iter().rev().filter(|_| fresh)).collect(),
                visited.iter().copied().chain(fresh.then_some(key)).collect(),
                fresh.then_some((at, current)),
            ))
        },
    )
    .filter_map(|(_, _, node)| node)
    .collect()
}

/// The instance fields `node` declares, each with the module path `at`.
fn instance_fields<'m>(
    at: &'m str,
    node: &'m cem::Declaration,
) -> impl Iterator<Item = (&'m str, &'m cem::Member)> {
    node.members
        .iter()
        .filter(|member| member.kind == "field" && !member.is_static)
        .map(move |member| (at, member))
}

/// The attributes `node` declares: its own, then the ones its non-private
/// fields reflect.
fn declared_attributes<'m>(
    declarations: Option<&'m declarations::Declarations>,
    at: &'m str,
    node: &'m cem::Declaration,
) -> impl Iterator<Item = Attribute> {
    let own = node.attributes.iter().map(|own| DeclaredAttribute {
        name: &own.name,
        description: own.description.as_ref(),
        ty: own.ty.as_ref(),
        default: own.default.as_deref(),
        deprecated: own.deprecated.as_ref(),
    });
    let reflected = instance_fields(at, node)
        .filter(|(_, member)| member.privacy.as_deref() != Some("private"))
        .filter_map(|(_, member)| reflected_attribute(member));
    own.chain(reflected).map(move |declared| attribute(declarations, at, &declared))
}

/// The attribute a field reflects, when it reflects one.
fn reflected_attribute(member: &cem::Member) -> Option<DeclaredAttribute<'_>> {
    Some(DeclaredAttribute {
        name: member.attribute.as_deref()?,
        description: member.description.as_ref(),
        ty: member.ty.as_ref(),
        default: member.default.as_deref(),
        deprecated: member.deprecated.as_ref(),
    })
}

fn members<'m>(
    index: &DeclarationIndex<'m>,
    path: &'m str,
    declaration: &'m cem::Declaration,
) -> Members<'m> {
    let lineage = lineage(index, path, declaration);
    let public = |member: &cem::Member| member.privacy.as_deref().is_none_or(|p| p == "public");
    let attributes =
        lineage.iter().flat_map(|&(at, node)| declared_attributes(index.declarations, at, node));
    let methods = lineage.iter().flat_map(|(_, node)| &node.members).filter(|member| {
        member.kind == "method"
            && !member.is_static
            && public(member)
            && !member.name.starts_with(['#', '_'])
    });
    let properties = first_by(
        lineage
            .iter()
            .flat_map(|&(at, node)| instance_fields(at, node))
            .filter(|(_, member)| public(member) && !member.name.starts_with('#')),
        |&(_, member)| member.name.as_str(),
    );
    let events = lineage
        .iter()
        .flat_map(|&(at, node)| node.events.iter().map(move |event| (at, event)))
        .filter(|(_, event)| !event.name.is_empty());
    Members {
        attributes: first_by(attributes, |attribute| attribute.name.clone()),
        properties,
        events: first_by(events, |&(_, event)| event.name.as_str())
            .into_iter()
            .map(|(at, declared)| event(index.declarations, at, declared))
            .collect(),
        methods: first_by(methods, |member| member.name.as_str())
            .into_iter()
            .map(|member| Named {
                name: member.name.clone(),
                description: first_line(member.description.as_deref()),
                deprecated: member.deprecated.clone(),
            })
            .collect(),
        slots: first_by(lineage.iter().flat_map(|(_, node)| &node.slots).map(slot), |slot| {
            match slot {
                Slot::Default => None,
                Slot::Named { name, .. } => Some(name.clone()),
            }
        }),
        style: style(&lineage),
    }
}

/// The scope that resolves names in `ty`, declared in manifest module `path`.
fn type_scope<'p>(
    declarations: Option<&'p declarations::Declarations>,
    path: &str,
    ty: &'p cem::TypeText,
) -> Option<TypeLookup<'p>> {
    declarations.map(|declarations| {
        TypeLookup::new(declarations, &declarations.entry(path), &ty.references)
    })
}

fn event(
    declarations: Option<&declarations::Declarations>,
    path: &str,
    event: &cem::Event,
) -> Event {
    let text = event.ty.as_ref().map(|ty| ty.text.trim()).unwrap_or_default();
    let detail = match &event.ty {
        None => Detail::None,
        Some(_) if text.is_empty() => Detail::None,
        Some(ty) => detail_text(text)
            .and_then(|inner| detail_shape(declarations, path, ty, &inner))
            .map(Detail::Mapped)
            .unwrap_or(Detail::JsOnly),
    };
    Event {
        name: event.name.clone(),
        text: text.to_owned(),
        description: noted(event.description.as_ref(), event.deprecated.as_ref()),
        detail,
    }
}

/// The detail type text of event type `text`; `None` for a DOM event.
fn detail_text(text: &str) -> Option<String> {
    // Shoelace and Web Awesome write the detail type alone.
    custom_event_detail(text).or_else(|| {
        let dom = text.ends_with("Event") && text.chars().all(|c| c.is_ascii_alphanumeric());
        (!dom).then(|| text.to_owned())
    })
}

/// The JSON shape of detail type text `inner`, from event type `ty` declared
/// in manifest module `path`.
fn detail_shape(
    declarations: Option<&declarations::Declarations>,
    path: &str,
    ty: &cem::TypeText,
    inner: &str,
) -> Option<JsonShape> {
    let scope = type_scope(declarations, path, ty).map(TypeLookup::in_package);
    parse_in(inner, scope.as_ref()).kind.into_shape(None)
}

fn property(
    declarations: Option<&declarations::Declarations>,
    path: &str,
    member: &cem::Member,
) -> Property {
    let text = member.ty.as_ref().map(|ty| ty.text.as_str()).unwrap_or_default();
    let (ty, only_nullish, required_value) =
        member.ty.as_ref().map(|ty| property_type(declarations, path, ty)).unwrap_or_else(|| {
            (
                ValueType { kind: ValueKind::Unknown(String::new()), nullish: Nullish::Neither },
                None,
                false,
            )
        });
    Property {
        name: member.name.clone(),
        text: text.trim().to_owned(),
        kind: ty.kind,
        nullish: ty.nullish,
        only_nullish,
        required_value,
        access: if member.readonly { Access::ReadOnly } else { Access::ReadWrite },
    }
}

/// Preserves presence and treats an unmodelled type with a host part as JS-only.
fn property_type(
    declarations: Option<&declarations::Declarations>,
    path: &str,
    ty: &cem::TypeText,
) -> (ValueType, Option<Nullish>, bool) {
    let scope = type_scope(declarations, path, ty);
    let (parsed, only_nullish) = parse_typed(ty, scope.as_ref());
    let classify =
        |text: &str| nullish_expansion(text, scope.as_ref(), &std::collections::BTreeMap::new());
    let required_value = parsed.nullish == Nullish::Neither
        && matches!(parsed.kind, ValueKind::Unknown(_) | ValueKind::JsOnly(_))
        && match classify(&ty.text) {
            NullishExpansion::Concrete => true,
            NullishExpansion::Unresolved => ty
                .fallback
                .as_deref()
                .is_some_and(|text| classify(text) == NullishExpansion::Concrete),
            NullishExpansion::Nullish | NullishExpansion::Other => false,
        };
    if let ValueKind::Unknown(unmodelled) = &parsed.kind
        && split_host(unmodelled, scope.as_ref()).is_some()
    {
        return (
            ValueType {
                kind: ValueKind::JsOnly(HostValue {
                    kind: HostKind::Opaque,
                    text: unmodelled.clone(),
                }),
                ..parsed
            },
            only_nullish,
            required_value,
        );
    }
    (parsed, only_nullish, required_value)
}

/// An attribute as the manifest declares it, on its own or through a field.
struct DeclaredAttribute<'m> {
    name: &'m str,
    description: Option<&'m String>,
    ty: Option<&'m cem::TypeText>,
    default: Option<&'m str>,
    deprecated: Option<&'m Deprecated>,
}

/// `path` is the manifest module declaring the attribute; named types are
/// looked up from its declaration file.
fn attribute(
    declarations: Option<&declarations::Declarations>,
    path: &str,
    declared: &DeclaredAttribute<'_>,
) -> Attribute {
    let &DeclaredAttribute { name, description, ty, default, deprecated } = declared;
    let default = default
        .map(str::trim)
        .filter(|text| !matches!(*text, "" | "undefined" | "null"))
        .map(str::to_owned);
    // Untyped: any string, server render needs it.
    let (ty, dropped) = ty.map(|ty| typed_attribute(declarations, path, ty)).unwrap_or_else(|| {
        (ValueType { kind: ValueKind::String, nullish: Nullish::Neither }, None)
    });
    Attribute {
        name: name.to_owned(),
        description: description.cloned(),
        ty,
        dropped,
        default,
        deprecated: deprecated.cloned(),
    }
}

/// The type of an attribute typed `ty`, and the host part of it that server
/// render drops.
fn typed_attribute(
    declarations: Option<&declarations::Declarations>,
    path: &str,
    ty: &cem::TypeText,
) -> (ValueType, Option<String>) {
    let scope = type_scope(declarations, path, ty);
    let (first, _) = parse_typed(ty, scope.as_ref());
    let split = first
        .kind
        .is_unknown()
        .then(|| split_host(&ty.text, scope.as_ref()))
        .flatten()
        .and_then(|(renderable, host)| Some((parse_in(&renderable?, scope.as_ref()), host)));
    let rescued = split.filter(|(kept, _)| !kept.kind.is_unknown());
    let (parsed, dropped) = rescued.map(|(kept, host)| (kept, Some(host))).unwrap_or((first, None));
    // Nothing renderable: server render treats it as any unmodelled type.
    let kind = match parsed.kind {
        ValueKind::JsOnly(host) => ValueKind::Unknown(host.text),
        kind @ (ValueKind::String
        | ValueKind::Number
        | ValueKind::Boolean
        | ValueKind::Union(_)
        | ValueKind::Alias { .. }
        | ValueKind::Json(_)
        | ValueKind::Unknown(_)) => kind,
    };
    (ValueType { kind, ..parsed }, dropped)
}

/// The detail type text of `CustomEvent<A>`, or `A | B` of
/// `CustomEvent<A> | CustomEvent<B>`; `None` for anything else.
pub(super) fn custom_event_detail(text: &str) -> Option<String> {
    with_type(text, |ty, source| {
        union_members(ty)
            .iter()
            .map(|member| custom_event_argument(member, source))
            .collect::<Option<Vec<_>>>()
            .map(|details| details.join(" | "))
    })
    .flatten()
}

/// The text of `A` when `member` is `CustomEvent<A>`.
fn custom_event_argument<'s>(member: &TsType, source: &'s str) -> Option<&'s str> {
    let TsType::TsTypeRef(reference) = unparen(member) else {
        return None;
    };
    match (&reference.type_name, type_arguments(reference).as_slice()) {
        (TsEntityName::Ident(name), [detail]) if name.sym == "CustomEvent" => {
            Some(text_of(*detail, source))
        }
        _ => None,
    }
}

pub(super) fn first_line(description: Option<&str>) -> String {
    description.and_then(|text| text.split(['\r', '\n']).next()).unwrap_or("").trim().to_owned()
}

pub(super) fn slot(slot: &cem::Slot) -> Slot {
    if slot.name.is_empty() {
        Slot::Default
    } else {
        Slot::Named {
            name: slot.name.clone(),
            description: noted(slot.description.as_ref(), slot.deprecated.as_ref()),
        }
    }
}

/// `description` followed by the manifest's deprecation, if any.
pub(super) fn noted(
    description: Option<&String>,
    deprecated: Option<&Deprecated>,
) -> Option<String> {
    let note = match deprecated {
        Some(Deprecated::Note(note)) if !note.is_empty() => Some(format!("Deprecated: {note}")),
        Some(Deprecated::Note(_) | Deprecated::Flag(true)) => Some("Deprecated.".to_owned()),
        Some(Deprecated::Flag(false)) | None => None,
    };
    match (description, note) {
        (Some(description), Some(note)) => Some(format!("{description}\n\n{note}")),
        (description, note) => description.cloned().or(note),
    }
}

#[cfg(test)]
mod tests {
    use super::super::ValueKind;

    #[test]
    fn inherits_members_and_parents() {
        let json = r#"{"modules": [
            {"path": "base.js", "declarations": [
                {"name": "Base", "superclass": {"name": "Sub", "module": "sub.js"},
                 "attributes": [{"name": "size"}, {"name": "kind", "type": {"text": "number"}}]},
                {"name": "Lit", "superclass": {"name": "LitElement", "package": "lit"}}
            ]},
            {"path": "mixin.js", "declarations": [
                {"name": "Focusable", "members": [
                    {"kind": "field", "name": "tabbable", "attribute": "tabbable", "type": {"text": "boolean"}}
                ]}
            ]},
            {"path": "sub.js", "declarations": [
                {"name": "Sub", "customElement": true, "tagName": "x-sub",
                 "superclass": {"name": "Base", "module": "base.js"},
                 "mixins": [{"name": "Focusable", "module": "mixin.js"}, {"name": "Missing"}],
                 "attributes": [{"name": "kind", "type": {"text": "boolean"}}],
                 "members": [
                    {"kind": "field", "name": "label", "attribute": "label", "description": "Label."},
                    {"kind": "field", "name": "secret", "attribute": "secret", "privacy": "private"},
                    {"kind": "field", "name": "shared", "attribute": "shared", "static": true}
                 ]}
            ]}
        ]}"#;
        let manifest = serde_json::from_str::<crate::manifest::cem::Manifest>(json).ok();
        let elements =
            manifest.as_ref().map(|manifest| super::elements(manifest, None).0).unwrap_or_default();
        assert_eq!(elements.len(), 1);
        let element = &elements.first().map(|e| &e.attributes);
        let names: Vec<_> = element
            .iter()
            .flat_map(|attributes| attributes.iter().map(|a| a.name.as_str()))
            .collect();
        assert_eq!(names, ["kind", "label", "size", "tabbable"]);
        let first = element.and_then(|attributes| attributes.first());
        assert_eq!(first.map(|a| &a.ty.kind), Some(&ValueKind::Boolean));
        let second = element.and_then(|attributes| attributes.get(1));
        assert_eq!(second.and_then(|a| a.description.as_deref()), Some("Label."));
    }

    #[test]
    fn a_parents_mixin_contributes_to_the_child() {
        let json = r#"{"modules": [{"path": "a.js", "declarations": [
            {"name": "M", "members": [
                {"kind": "field", "name": "tabbable", "attribute": "tabbable"}
            ]},
            {"name": "B", "superclass": {"name": "A", "module": "a.js"},
             "mixins": [{"name": "M", "module": "a.js"}],
             "attributes": [{"name": "size"}]},
            {"name": "A", "customElement": true, "tagName": "x-a",
             "superclass": {"name": "B", "module": "a.js"}}
        ]}]}"#;
        let manifest = serde_json::from_str::<crate::manifest::cem::Manifest>(json).ok();
        let elements =
            manifest.as_ref().map(|manifest| super::elements(manifest, None).0).unwrap_or_default();
        let names: Vec<_> = elements
            .first()
            .iter()
            .flat_map(|element| element.attributes.iter().map(|a| a.name.as_str()))
            .collect();
        assert_eq!(names, ["size", "tabbable"]);
    }

    /// The slots of the first element of `json`, as their debug text.
    fn slots_of(json: &str) -> Result<Vec<String>, serde_json::Error> {
        let manifest = serde_json::from_str::<crate::manifest::cem::Manifest>(json)?;
        Ok(super::elements(&manifest, None)
            .0
            .first()
            .iter()
            .flat_map(|element| element.slots.iter().map(|slot| format!("{slot:?}")))
            .collect())
    }

    #[test]
    fn a_subclass_keeps_the_slots_it_inherits() {
        let json = r#"{"modules": [{"path": "a.js", "declarations": [
            {"name": "Base", "slots": [{"name": "header"}, {"name": ""}]},
            {"name": "Sub", "customElement": true, "tagName": "x-sub",
             "superclass": {"name": "Base", "module": "a.js"},
             "slots": [{"name": "footer"}, {"name": "header", "description": "Shadowed."}]}
        ]}]}"#;
        assert_eq!(
            slots_of(json).unwrap(),
            [
                r#"Named { name: "footer", description: None }"#,
                r#"Named { name: "header", description: Some("Shadowed.") }"#,
                "Default",
            ]
        );
        let bare = r#"{"modules": [{"path": "a.js", "declarations": [
            {"name": "Base", "slots": [{"name": "header"}]},
            {"name": "Sub", "customElement": true, "tagName": "x-sub",
             "superclass": {"name": "Base", "module": "a.js"}}
        ]}]}"#;
        assert_eq!(slots_of(bare).unwrap(), [r#"Named { name: "header", description: None }"#]);
    }

    #[test]
    fn no_slot_in_the_lineage_leaves_the_default_one() {
        let json = r#"{"modules": [{"path": "a.js", "declarations": [
            {"name": "Base"},
            {"name": "Sub", "customElement": true, "tagName": "x-sub",
             "superclass": {"name": "Base", "module": "a.js"}}
        ]}]}"#;
        assert_eq!(slots_of(json).unwrap(), ["Default"]);
    }
}

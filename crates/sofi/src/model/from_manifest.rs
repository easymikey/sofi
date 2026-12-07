//! Lowers a manifest to the element model: inheritance, slots, events,
//! dependencies.

use std::collections::BTreeSet;

use sofi_types::element::{InvalidTagName, TagName};
use swc_ecma_ast::{TsEntityName, TsType};

use super::{
    Access, Attribute, CssCustomProperty, Detail, Element, Event, FieldExposure, HostKind,
    HostValue, JsonShape, Module, ModulePath, Named, Nullish, Property, PropertyType, Slot,
    SlotKey, Style, ValueKind, ValueType,
    typescript::{
        Arm, TypeLookup, analyze_ast, arm, parse_type_ast, parse_typed_analysis, type_arguments,
        union_members, unparen,
    },
    value_type::{analyze_arms, has_host_member, split_host_arms, union_text},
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
        .scan(BTreeSet::new(), |seen, item| Some(crate::claim(seen, key(&item)).then_some(item)))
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
fn is_custom_element_definition(kind: &cem::ExportKind) -> bool {
    match kind {
        cem::ExportKind::CustomElementDefinition => true,
        cem::ExportKind::Js | cem::ExportKind::Other(_) => false,
    }
}

fn is_public(privacy: Option<cem::Privacy>) -> bool {
    match privacy {
        None | Some(cem::Privacy::Public) => true,
        Some(cem::Privacy::Protected | cem::Privacy::Private | cem::Privacy::Other) => false,
    }
}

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
                .filter(|export| is_custom_element_definition(&export.kind))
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
        .filter(|(_, export)| is_custom_element_definition(&export.kind))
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
    let (elements, diagnostics): (Vec<_>, Vec<_>) = tagged
        .chain(registered)
        .scan(BTreeSet::new(), |seen_tags, candidate| {
            Some(candidate_element(&index, seen_tags, &candidate))
        })
        .unzip();
    (elements.into_iter().flatten().collect(), diagnostics.into_iter().flatten().collect())
}

/// A custom element candidate: its class module path, runtime import path,
/// declaration, tag text and that text parsed.
type ElementCandidate<'m> =
    (&'m str, &'m str, &'m cem::Declaration, &'m str, Result<TagName, InvalidTagName>);

/// The element `candidate` declares, or the diagnostics why it declares none;
/// `seen_tags` records already-claimed tags in O(log N).
fn candidate_element(
    index: &DeclarationIndex<'_>,
    seen_tags: &mut BTreeSet<TagName>,
    &(path, import, declaration, text, ref parsed): &ElementCandidate<'_>,
) -> (Option<Element>, Vec<crate::Diagnostic>) {
    let Ok(tag) = parsed else {
        let invalid =
            crate::Diagnostic::InvalidTag { tag: text.to_owned(), module: path.to_owned() };
        return (None, vec![invalid]);
    };
    if !crate::claim(seen_tags, tag.clone()) {
        let duplicate =
            crate::Diagnostic::DuplicateTag { tag: tag.clone(), module: path.to_owned() };
        return (None, vec![duplicate]);
    }
    let members = members(index, path, declaration);
    let (attributes, invalid) =
        split(members.attributes.into_iter().map(|attribute| valid_name(tag, attribute)));
    let (slots, bad_slots) = checked_slots(tag, members.slots);
    let (dependency_tags, bad_dependencies) = parsed_dependencies(tag, declaration);
    let properties = |exposure: FieldExposure| {
        members
            .properties
            .iter()
            .filter(|(_, member)| match exposure {
                FieldExposure::PropertyOnly => member.attribute.is_none(),
                FieldExposure::ReflectedAttribute => member.attribute.is_some(),
            })
            .map(|(at, member)| property(index.declarations, at, member, exposure))
            .collect()
    };
    let element = Element {
        summary: declaration.summary.clone(),
        description: declaration.description.clone(),
        deprecated: declaration.deprecated.clone(),
        methods: members.methods,
        attributes,
        properties: properties(FieldExposure::PropertyOnly),
        reflected_properties: properties(FieldExposure::ReflectedAttribute),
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
/// on an explicit stack without cloning state per step.
fn lineage<'m>(
    index: &DeclarationIndex<'m>,
    path: &'m str,
    declaration: &'m cem::Declaration,
) -> Vec<ModuleDeclaration<'m>> {
    let mut stack = vec![(path, declaration)];
    let mut visited = BTreeSet::new();
    core::iter::from_fn(move || pop_fresh(index, &mut stack, &mut visited)).collect()
}

#[expect(
    clippy::disallowed_methods,
    reason = "in-place DFS stack/visited state in from_fn avoids cloning per step"
)]
fn pop_fresh<'m>(
    index: &DeclarationIndex<'m>,
    stack: &mut Vec<ModuleDeclaration<'m>>,
    visited: &mut BTreeSet<(&'m str, &'m str)>,
) -> Option<ModuleDeclaration<'m>> {
    let (at, current) = core::iter::from_fn(|| stack.pop())
        .find(|&(at, current)| visited.insert((at, current.name.as_str())))?;
    stack.extend(
        current.superclass.iter().chain(&current.mixins).rev().filter_map(|p| index.resolve(p)),
    );
    Some((at, current))
}

/// The instance fields `node` declares, each with the module path `at`.
fn instance_fields<'m>(
    at: &'m str,
    node: &'m cem::Declaration,
) -> impl Iterator<Item = (&'m str, &'m cem::Member)> {
    node.members
        .iter()
        .filter(|member| match member.kind {
            cem::MemberKind::Field => !member.is_static,
            cem::MemberKind::Method | cem::MemberKind::Other(_) => false,
        })
        .map(move |member| (at, member))
}

/// The attributes `node` declares: its own, then the ones its public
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
        .filter(|(_, member)| is_public(member.privacy))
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

fn is_public_method(member: &cem::Member) -> bool {
    match member.kind {
        cem::MemberKind::Method => {
            !member.is_static && is_public(member.privacy) && !member.name.starts_with(['#', '_'])
        }
        cem::MemberKind::Field | cem::MemberKind::Other(_) => false,
    }
}

fn cem_slot_key(item: &cem::Slot) -> SlotKey<'_> {
    if item.name.is_empty() { SlotKey::Default } else { SlotKey::Named(item.name.as_str()) }
}

fn members<'m>(
    index: &DeclarationIndex<'m>,
    path: &'m str,
    declaration: &'m cem::Declaration,
) -> Members<'m> {
    let lineage = lineage(index, path, declaration);
    let attributes =
        lineage.iter().flat_map(|&(at, node)| declared_attributes(index.declarations, at, node));
    let methods =
        lineage.iter().flat_map(|(_, node)| &node.members).filter(|m| is_public_method(m));
    let properties = first_by(
        lineage
            .iter()
            .flat_map(|&(at, node)| instance_fields(at, node))
            .filter(|(_, member)| is_public(member.privacy) && !member.name.starts_with('#')),
        |&(_, member)| member.name.as_str(),
    );
    let events = lineage
        .iter()
        .flat_map(|&(at, node)| node.events.iter().map(move |event| (at, event)))
        .filter(|(_, event)| !event.name.is_empty());
    let slots =
        first_by(lineage.iter().flat_map(|(_, node)| &node.slots), |item| cem_slot_key(item))
            .into_iter()
            .map(slot)
            .collect();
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
        slots,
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
        Some(ty) => {
            detail_shape(declarations, path, ty, text).map(Detail::Mapped).unwrap_or(Detail::JsOnly)
        }
    };
    Event {
        name: event.name.clone(),
        text: text.to_owned(),
        description: noted(event.description.as_ref(), event.deprecated.as_ref()),
        detail,
    }
}

/// The JSON shape of event type `ty`, parsed once without re-parsing `CustomEvent<A>` arguments.
fn detail_shape(
    declarations: Option<&declarations::Declarations>,
    path: &str,
    ty: &cem::TypeText,
    text: &str,
) -> Option<JsonShape> {
    let scope = type_scope(declarations, path, ty).map(TypeLookup::in_package);
    let ast = parse_type_ast(text)?;
    let custom_args: Option<Vec<&TsType>> =
        union_members(&ast.ty).iter().map(|member| custom_event_argument(member)).collect();
    if let Some(args) = custom_args {
        return analyze_arms(&args, &ast.source, scope.as_ref()).ty.kind.into_shape(None);
    }
    let dom = text.ends_with("Event") && text.chars().all(|c| c.is_ascii_alphanumeric());
    (!dom)
        .then(|| analyze_ast(&ast.ty, &ast.source, scope.as_ref()).ty.kind.into_shape(None))
        .flatten()
}

fn property(
    declarations: Option<&declarations::Declarations>,
    path: &str,
    member: &cem::Member,
    exposure: FieldExposure,
) -> Property {
    let text = member.ty.as_ref().map(|ty| ty.text.as_str()).unwrap_or_default();
    let access = if member.readonly { Access::ReadOnly } else { Access::ReadWrite };
    let ty = member
        .ty
        .as_ref()
        .map(|ty| property_type(declarations, path, ty))
        .unwrap_or(PropertyType::Untyped);
    Property::new(member.name.clone(), text.trim().to_owned(), (exposure, access), ty)
}

/// Preserves presence and treats an unmodelled type with a host part as JS-only.
fn property_type(
    declarations: Option<&declarations::Declarations>,
    path: &str,
    ty: &cem::TypeText,
) -> PropertyType {
    let scope = type_scope(declarations, path, ty);
    let typed = parse_typed_analysis(ty, scope.as_ref());
    if let Some(allowed) = typed.only_nullish {
        let fallback = (!typed.effective.kind.is_unknown()).then(|| Box::new(typed.effective));
        return PropertyType::OnlyNullish { allowed, fallback };
    }
    match typed.effective.kind {
        ValueKind::JsOnly(host) => PropertyType::JsOnly {
            host,
            nullish: typed.effective.nullish,
            required_value: typed.required_value,
        },
        ValueKind::Unknown(unmodelled) => unmodelled_property_type(
            unmodelled,
            typed.declared_ast.as_ref(),
            (typed.effective.nullish, typed.required_value),
            scope.as_ref(),
        ),
        ValueKind::String
        | ValueKind::Number
        | ValueKind::Boolean
        | ValueKind::Union(_)
        | ValueKind::Alias { .. }
        | ValueKind::Json(_) => PropertyType::Modelled(typed.effective),
    }
}

fn unmodelled_property_type(
    unmodelled: String,
    declared_ast: Option<&super::typescript::ParsedType>,
    (nullish, required_value): (Nullish, bool),
    scope: Option<&TypeLookup<'_>>,
) -> PropertyType {
    let has_host =
        !unmodelled.is_empty() && declared_ast.is_some_and(|ast| has_host_member(&ast.ty, scope));
    if has_host {
        return PropertyType::JsOnly {
            host: HostValue { kind: HostKind::Opaque, text: unmodelled },
            nullish,
            required_value,
        };
    }
    if unmodelled.is_empty() && nullish == Nullish::Neither {
        return PropertyType::Untyped;
    }
    PropertyType::Unmodelled { text: unmodelled, nullish, required_value }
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
/// render drops, computed directly over parsed union arms without string re-parsing.
fn typed_attribute(
    declarations: Option<&declarations::Declarations>,
    path: &str,
    ty: &cem::TypeText,
) -> (ValueType, Option<String>) {
    let scope = type_scope(declarations, path, ty);
    let typed = parse_typed_analysis(ty, scope.as_ref());
    let first = typed.effective;
    let rescued = first
        .kind
        .is_unknown()
        .then_some(typed.declared_ast.as_ref())
        .flatten()
        .and_then(|ast| rescue_non_host_arms(&ast.ty, &ast.source, scope.as_ref()))
        .filter(|(kept, _)| !kept.kind.is_unknown());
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

fn rescue_non_host_arms(
    ty: &TsType,
    source: &str,
    scope: Option<&TypeLookup<'_>>,
) -> Option<(ValueType, String)> {
    let (host, rest) = split_host_arms(ty, scope);
    if host.is_empty() {
        return None;
    }
    let has_renderable =
        rest.iter().any(|member| !matches!(arm(member, source), Arm::Null | Arm::Undefined));
    has_renderable
        .then(|| (analyze_arms(&rest, source, scope).ty, union_text(&host, source, scope)))
}

/// The detail type node `A` when `member` is `CustomEvent<A>`.
fn custom_event_argument(member: &TsType) -> Option<&TsType> {
    let TsType::TsTypeRef(reference) = unparen(member) else {
        return None;
    };
    match (&reference.type_name, type_arguments(reference).as_slice()) {
        (TsEntityName::Ident(name), [detail]) if name.sym == "CustomEvent" => Some(detail),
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

    #[rstest::rstest]
    #[case::public_included("public", &["shown"], &["shownAttr"], &["act"])]
    #[case::protected_excluded("protected", &[], &[], &[])]
    #[case::private_excluded("private", &[], &[], &[])]
    fn member_privacy_filters_fields_attributes_and_methods_consistently(
        #[case] privacy: &str,
        #[case] expected_props: &[&str],
        #[case] expected_attrs: &[&str],
        #[case] expected_methods: &[&str],
    ) {
        let json = format!(
            r#"{{"modules":[{{"path":"a.js","declarations":[{{"name":"X","customElement":true,"tagName":"x-p","members":[
                {{"kind":"field","name":"shown","privacy":"{privacy}","type":{{"text":"string"}}}},
                {{"kind":"field","name":"shownAttr","attribute":"shown-attr","privacy":"{privacy}","type":{{"text":"string"}}}},
                {{"kind":"method","name":"act","privacy":"{privacy}"}}
            ]}}]}}]}}"#
        );
        let manifest: crate::manifest::cem::Manifest = serde_json::from_str(&json).unwrap();
        let (elements, diagnostics) = super::elements(&manifest, None);
        assert_eq!(diagnostics.len(), 0, "{diagnostics:?}");
        let el = &elements[0];
        let props: Vec<_> = el.properties.iter().map(|p| p.name.as_str()).collect();
        let attrs: Vec<_> = el.attributes.iter().map(|a| a.name.as_str()).collect();
        let methods: Vec<_> = el.methods.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(props, expected_props);
        if privacy == "public" {
            assert_eq!(attrs, ["shown-attr"]);
            assert!(
                el.reflected_properties
                    .iter()
                    .all(|p| p.effective_access() == super::Access::ReadOnly)
            );
        } else {
            assert_eq!(attrs, expected_attrs);
        }
        assert_eq!(methods, expected_methods);
    }
}

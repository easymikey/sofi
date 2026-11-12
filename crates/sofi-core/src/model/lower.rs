// style: legacy
//! Lowers a manifest to the element model: inheritance, slots, events,
//! dependencies.

use swc_ecma_ast::{TsEntityName, TsType};

use super::{
    Access,
    Attribute,
    AttributeKind,
    AttributeType,
    CssProperty,
    Detail,
    Element,
    Event,
    JsonShape,
    Module,
    ModulePath,
    Named,
    Presence,
    Property,
    Slot,
    Style,
    attr_type::split_host,
    type_text::{
        TypeLookup,
        parse_in,
        parse_typed,
        text_of,
        type_arguments,
        union_members,
        unparen,
        with_type,
    },
};
use crate::{
    declarations,
    manifest::{self, Manifest},
    tag::TagName,
};

/// The slots of `declaration` whose names are markup names, or the default
/// slot when it declares none, so `children` exists.
pub(super) fn declared_slots(
    tag: &TagName,
    declaration: &manifest::Declaration,
    diagnostics: &mut Vec<crate::Diagnostic>,
) -> Vec<Slot> {
    if declaration.slots.is_empty() {
        return vec![Slot::Default];
    }
    declaration
        .slots
        .iter()
        .map(slot)
        .filter(|slot| match slot {
            Slot::Default => true,
            Slot::Named { name, .. } => reported_name(tag, name, diagnostics),
        })
        .collect()
}

/// The dependencies of `declaration` that are tags; the others go to
/// `diagnostics`.
pub(super) fn parsed_dependencies(
    tag: &TagName,
    declaration: &manifest::Declaration,
    diagnostics: &mut Vec<crate::Diagnostic>,
) -> Vec<TagName> {
    declaration
        .dependencies
        .iter()
        .flatten()
        .filter_map(|entry| {
            entry
                .parse::<TagName>()
                .map_err(|_| {
                    diagnostics.push(crate::Diagnostic::InvalidDependency {
                        tag: tag.clone(),
                        dependency: entry.clone(),
                    });
                })
                .ok()
        })
        .collect()
}

/// Elements by first declaration of each tag. Attributes: own ones (from
/// `attributes`, then attribute-reflecting `members`), then inherited ones
/// from the superclass and mixins declared in the same manifest, parent-first;
/// the first attribute of each name wins. Later declarations of a tag go to
/// `diagnostics`.
pub(crate) fn elements(
    manifest: &Manifest,
    package: Option<&declarations::Declarations>,
    diagnostics: &mut Vec<crate::Diagnostic>,
) -> Vec<Element> {
    let index = Index::new(manifest, package);
    let mut tags = std::collections::HashSet::<TagName>::new();
    let definitions: std::collections::HashMap<&str, &str> = manifest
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
    manifest
        .modules
        .iter()
        .flat_map(|module| {
            module
                .declarations
                .iter()
                .map(move |d| (module.path.as_str(), d))
        })
        .filter(|(_, declaration)| declaration.custom_element)
        .filter_map(|(path, declaration)| {
            let text = declaration.tag_name.as_deref()?;
            let Ok(tag) = text.parse::<TagName>() else {
                diagnostics.push(crate::Diagnostic::InvalidTag {
                    tag: text.to_owned(),
                    module: path.to_owned(),
                });
                return None;
            };
            if !tags.insert(tag.clone()) {
                diagnostics.push(crate::Diagnostic::DuplicateTag {
                    tag,
                    module: path.to_owned(),
                });
                return None;
            }
            let mut members = Members::default();
            index.collect(
                path,
                declaration,
                &mut std::collections::HashSet::new(),
                &mut members,
            );
            let attributes = members
                .attributes
                .into_iter()
                .filter(|attribute| reported_name(&tag, &attribute.name, diagnostics))
                .collect();
            let slots = declared_slots(&tag, declaration, diagnostics);
            let dependencies = parsed_dependencies(&tag, declaration, diagnostics);
            Some(Element {
                summary: declaration.summary.clone(),
                description: declaration.description.clone(),
                deprecated: declaration.deprecated.clone(),
                methods: members.methods,
                attributes,
                properties: members.properties,
                events: members.events,
                style: members.style,
                // No declared slots: the default one, so `children` exists.
                slots,
                module: Module::Path(ModulePath(
                    definitions
                        .get(tag.as_str())
                        .copied()
                        .unwrap_or(path)
                        .to_owned(),
                )),
                dependencies,
                name: tag.to_string(),
                tag,
            })
        })
        .collect()
}

/// Whether `name` can sit in markup unescaped as an attribute or slot name:
/// not empty, no whitespace or control character, none of `"'<>/=`. Generated
/// `is_name` applies the same rule to the names of `data`/`aria`/`extra` pairs.
pub(crate) fn is_markup_name(name: &str) -> bool {
    !name.is_empty()
        && !name
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || "\"'<>/=".contains(c))
}

/// Whether `name` is a markup name; if not, pushes the diagnostic.
pub(super) fn reported_name(
    tag: &TagName,
    name: &str,
    diagnostics: &mut Vec<crate::Diagnostic>,
) -> bool {
    let valid = is_markup_name(name);
    if !valid {
        diagnostics.push(crate::Diagnostic::InvalidName {
            tag: tag.clone(),
            name: name.to_owned(),
        });
    }
    valid
}

/// Attributes and properties collected along the inheritance walk; the first
/// of each name wins.
#[derive(Default)]
pub(super) struct Members<'m> {
    attribute_names: std::collections::HashSet<&'m str>,
    attributes: Vec<Attribute>,
    /// Names of all public fields seen, with or without an attribute.
    field_names: std::collections::HashSet<&'m str>,
    properties: Vec<Property>,
    event_names: std::collections::HashSet<&'m str>,
    events: Vec<Event>,
    method_names: std::collections::HashSet<&'m str>,
    methods: Vec<Named>,
    style_names: [std::collections::HashSet<&'m str>; 4],
    style: Style,
}

/// Declarations by `(module path, name)` and by name alone.
pub(super) struct Index<'m> {
    by_path: std::collections::HashMap<
        (&'m str, &'m str),
        (&'m str, &'m manifest::Declaration),
    >,
    by_name: std::collections::HashMap<&'m str, (&'m str, &'m manifest::Declaration)>,
    package: Option<&'m declarations::Declarations>,
}

impl<'m> Index<'m> {
    fn new(
        manifest: &'m Manifest,
        package: Option<&'m declarations::Declarations>,
    ) -> Self {
        let mut by_path = std::collections::HashMap::new();
        let mut by_name = std::collections::HashMap::new();
        for module in &manifest.modules {
            for declaration in &module.declarations {
                let entry = (module.path.as_str(), declaration);
                by_path
                    .entry((module.path.as_str(), declaration.name.as_str()))
                    .or_insert(entry);
                by_name.entry(declaration.name.as_str()).or_insert(entry);
            }
        }
        Self {
            by_path,
            by_name,
            package,
        }
    }

    fn resolve(
        &self,
        reference: &manifest::Reference,
    ) -> Option<(&'m str, &'m manifest::Declaration)> {
        reference
            .module
            .as_ref()
            .map_or_else(
                || self.by_name.get(reference.name.as_str()),
                |module| {
                    self.by_path
                        .get(&(module.as_str(), reference.name.as_str()))
                },
            )
            .copied()
    }

    /// Walks `declaration` and its ancestors depth-first, parents in order,
    /// on an explicit stack so a deep chain cannot overflow the call stack.
    fn collect(
        &self,
        path: &'m str,
        declaration: &'m manifest::Declaration,
        visited: &mut std::collections::HashSet<(&'m str, &'m str)>,
        out: &mut Members<'m>,
    ) {
        let mut stack = vec![(path, declaration)];
        while let Some((at, current)) = stack.pop() {
            if visited.insert((at, current.name.as_str())) {
                self.collect_own(at, current, out);
                let parents: Vec<_> = current
                    .superclass
                    .iter()
                    .chain(&declaration.mixins)
                    .filter_map(|parent| self.resolve(parent))
                    .collect();
                stack.extend(parents.into_iter().rev());
            }
        }
    }

    fn collect_own(
        &self,
        path: &'m str,
        declaration: &'m manifest::Declaration,
        out: &mut Members<'m>,
    ) {
        for own in &declaration.attributes {
            if out.attribute_names.insert(own.name.as_str()) {
                out.attributes.push(self.attribute(
                    path,
                    own.description.as_ref(),
                    own.ty.as_ref(),
                    &own.name,
                    own.default.as_deref(),
                    own.deprecated.as_ref(),
                ));
            }
        }
        for member in &declaration.members {
            if member.kind == "method"
                && !member.is_static
                && member.privacy.as_deref().is_none_or(|p| p == "public")
                && !member.name.starts_with(['#', '_'])
                && out.method_names.insert(member.name.as_str())
            {
                out.methods.push(Named {
                    name: member.name.clone(),
                    description: first_line(member.description.as_deref()),
                    deprecated: member.deprecated.clone(),
                });
            }
            if member.kind != "field" || member.is_static {
                continue;
            }
            if let Some(name) = member.attribute.as_deref()
                && member.privacy.as_deref() != Some("private")
                && out.attribute_names.insert(name)
            {
                out.attributes.push(self.attribute(
                    path,
                    member.description.as_ref(),
                    member.ty.as_ref(),
                    name,
                    member.default.as_deref(),
                    member.deprecated.as_ref(),
                ));
            }
            let public = member.privacy.as_deref().is_none_or(|p| p == "public");
            if !public
                || member.name.starts_with('#')
                || !out.field_names.insert(member.name.as_str())
                || member.attribute.is_some()
            {
                continue;
            }
            out.properties.push(self.property(path, member));
        }
        for event in &declaration.events {
            if !event.name.is_empty() && out.event_names.insert(event.name.as_str()) {
                out.events.push(self.event(path, event));
            }
        }
        let [slots, parts, properties, states] = &mut out.style_names;
        let named = |seen: &mut std::collections::HashSet<&'m str>,
                     list: &'m [manifest::Slot],
                     into: &mut Vec<Named>| {
            for item in list {
                if seen.insert(item.name.as_str()) {
                    into.push(Named {
                        name: item.name.clone(),
                        description: first_line(item.description.as_deref()),
                        deprecated: item.deprecated.clone(),
                    });
                }
            }
        };
        named(slots, &declaration.slots, &mut out.style.slots);
        named(parts, &declaration.css_parts, &mut out.style.parts);
        named(states, &declaration.css_states, &mut out.style.states);
        for item in &declaration.css_properties {
            if !item.name.is_empty() && properties.insert(item.name.as_str()) {
                out.style.css_properties.push(CssProperty {
                    name: item.name.clone(),
                    description: first_line(item.description.as_deref()),
                    syntax: item.syntax.clone(),
                    default: item.default.clone(),
                });
            }
        }
    }

    fn event(&self, path: &str, event: &manifest::Event) -> Event {
        let text = event.ty.as_ref().map_or("", |ty| ty.text.trim());
        let detail = match &event.ty {
            None => Detail::None,
            Some(_) if text.is_empty() => Detail::None,
            // Shoelace and Web Awesome write the detail type alone.
            Some(ty) => custom_event_detail(text)
                .or_else(|| {
                    let dom = text.ends_with("Event")
                        && text.chars().all(|c| c.is_ascii_alphanumeric());
                    (!dom).then(|| text.to_owned())
                })
                .and_then(|inner| {
                    let scope = self.package.map(|package| {
                        TypeLookup::new(
                            package,
                            &declarations::entry(&package.root, path),
                            &ty.references,
                        )
                        .anywhere()
                    });
                    match parse_in(&inner, scope.as_ref()).kind {
                        AttributeKind::String => Some(JsonShape::String),
                        AttributeKind::Number => Some(JsonShape::Number),
                        AttributeKind::Boolean => Some(JsonShape::Boolean),
                        AttributeKind::Union(members) => Some(JsonShape::Union {
                            name: None,
                            members,
                        }),
                        AttributeKind::Alias { name, members } => {
                            Some(JsonShape::Union {
                                name: Some(name),
                                members,
                            })
                        }
                        AttributeKind::Json(shape) => Some(shape),
                        AttributeKind::JsOnly(_) | AttributeKind::Unknown(_) => None,
                    }
                })
                .map_or(Detail::JsOnly, Detail::Mapped),
        };
        Event {
            name: event.name.clone(),
            text: text.to_owned(),
            description: noted(event.description.as_ref(), event.deprecated.as_ref()),
            detail,
        }
    }

    fn property(&self, path: &str, member: &manifest::Member) -> Property {
        let text = member.ty.as_ref().map_or("", |ty| ty.text.as_str());
        let kind = member.ty.as_ref().map_or_else(
            || AttributeKind::Unknown(String::new()),
            |ty| {
                let scope = self.package.map(|package| {
                    TypeLookup::new(
                        package,
                        &declarations::entry(&package.root, path),
                        &ty.references,
                    )
                });
                let kind = parse_typed(ty, scope.as_ref()).kind;
                if let AttributeKind::Unknown(unmodelled) = &kind
                    && split_host(unmodelled, scope.as_ref()).is_some()
                {
                    AttributeKind::JsOnly(unmodelled.clone())
                } else {
                    kind
                }
            },
        );
        Property {
            name: member.name.clone(),
            text: text.trim().to_owned(),
            kind,
            access: if member.readonly {
                Access::ReadOnly
            } else {
                Access::ReadWrite
            },
        }
    }

    /// `path` is the manifest module declaring the attribute; named types are
    /// looked up from its declaration file.
    fn attribute(
        &self,
        path: &str,
        description: Option<&String>,
        ty: Option<&manifest::TypeText>,
        name: &str,
        default: Option<&str>,
        deprecated: Option<&manifest::Deprecated>,
    ) -> Attribute {
        let default = default
            .map(str::trim)
            .filter(|text| !matches!(*text, "" | "undefined" | "null"))
            .map(str::to_owned);
        let Some(ty) = ty else {
            return Attribute {
                name: name.to_owned(),
                description: description.cloned(),
                ty: AttributeType {
                    kind: AttributeKind::String,
                    presence: Presence::Required,
                },
                dropped: None,
                default,
                deprecated: deprecated.cloned(),
            };
        };
        let scope = self.package.map(|package| {
            TypeLookup::new(
                package,
                &declarations::entry(&package.root, path),
                &ty.references,
            )
        });
        let mut parsed = parse_typed(ty, scope.as_ref());
        let mut dropped = None;
        if matches!(parsed.kind, AttributeKind::Unknown(_))
            && let Some((Some(renderable), host)) = split_host(&ty.text, scope.as_ref())
        {
            let kept = parse_in(&renderable, scope.as_ref());
            if !matches!(kept.kind, AttributeKind::Unknown(_)) {
                parsed = kept;
                dropped = Some(host);
            }
        }
        // Nothing renderable: server render treats it as any unmodelled type.
        if let AttributeKind::JsOnly(text) = &parsed.kind {
            parsed.kind = AttributeKind::Unknown(text.clone());
        }
        Attribute {
            name: name.to_owned(),
            description: description.cloned(),
            ty: parsed,
            dropped,
            default,
            deprecated: deprecated.cloned(),
        }
    }
}

#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "any other type is not a `CustomEvent`"
)]
/// The detail type text of `CustomEvent<A>`, or `A | B` of
/// `CustomEvent<A> | CustomEvent<B>`; `None` for anything else.
pub(super) fn custom_event_detail(text: &str) -> Option<String> {
    with_type(text, |ty, source| {
        union_members(ty)
            .iter()
            .map(|member| match unparen(member) {
                TsType::TsTypeRef(reference) => {
                    match (&reference.type_name, type_arguments(reference).as_slice()) {
                        (TsEntityName::Ident(name), [detail])
                            if name.sym == "CustomEvent" =>
                        {
                            Some(text_of(*detail, source))
                        }
                        _ => None,
                    }
                }
                _ => None,
            })
            .collect::<Option<Vec<_>>>()
            .map(|details| details.join(" | "))
    })
    .flatten()
}

pub(super) fn first_line(description: Option<&str>) -> String {
    description
        .and_then(|text| text.split(['\r', '\n']).next())
        .unwrap_or("")
        .trim()
        .to_owned()
}

pub(super) fn slot(slot: &manifest::Slot) -> Slot {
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
    deprecated: Option<&manifest::Deprecated>,
) -> Option<String> {
    let note = match deprecated {
        Some(manifest::Deprecated::Note(note)) if !note.is_empty() => {
            Some(format!("Deprecated: {note}"))
        }
        Some(manifest::Deprecated::Note(_) | manifest::Deprecated::Flag(true)) => {
            Some("Deprecated.".to_owned())
        }
        Some(manifest::Deprecated::Flag(false)) | None => None,
    };
    match (description, note) {
        (Some(description), Some(note)) => Some(format!("{description}\n\n{note}")),
        (description, note) => description.cloned().or(note),
    }
}

#[cfg(test)]
mod tests {
    use super::super::AttributeKind;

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
        let manifest = serde_json::from_str::<crate::manifest::Manifest>(json).ok();
        let elements = manifest
            .as_ref()
            .map(|manifest| super::elements(manifest, None, &mut Vec::new()))
            .unwrap_or_default();
        assert_eq!(elements.len(), 1);
        let element = &elements.first().map(|e| &e.attributes);
        let names: Vec<_> = element
            .iter()
            .flat_map(|attributes| attributes.iter().map(|a| a.name.as_str()))
            .collect();
        assert_eq!(names, ["kind", "label", "size", "tabbable"]);
        let first = element.and_then(|attributes| attributes.first());
        assert_eq!(first.map(|a| &a.ty.kind), Some(&AttributeKind::Boolean));
        let second = element.and_then(|attributes| attributes.get(1));
        assert_eq!(
            second.and_then(|a| a.description.as_deref()),
            Some("Label.")
        );
    }
}

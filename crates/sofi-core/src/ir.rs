// style: legacy
//! Backend-neutral model of the elements in a manifest.

use std::path::{Path, PathBuf};

use crate::{
    manifest::{self, Manifest},
    named,
    tag::TagName,
};

#[derive(Debug)]
#[non_exhaustive]
pub struct Element {
    /// The tag, renamed when `rename` says so.
    pub tag: TagName,
    /// The manifest's tag, which Rust names derive from; `tag` may be
    /// renamed.
    pub name: String,
    pub summary: Option<String>,
    pub description: Option<String>,
    pub deprecated: Option<manifest::Deprecated>,
    /// Public instance methods, own and inherited.
    pub methods: Vec<Named>,
    pub attributes: Vec<Attribute>,
    pub properties: Vec<Property>,
    pub events: Vec<Event>,
    pub slots: Vec<Slot>,
    /// Own and inherited: slots (`""` is the default one), CSS parts, CSS
    /// custom properties and custom states.
    pub style: Style,
    /// The module that defines the tag: its `custom-element-definition`
    /// export, else the declaring module; a specifier once the package's
    /// `package.json` is known.
    pub module: Module,
    /// Tags the element renders internally, best effort.
    pub dependencies: Vec<TagName>,
}

/// The path of a module as the manifest gives it, such as
/// `./components/button.js`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModulePath(String);

/// What a page imports to load a module: the package name and a path under
/// it, such as `@acme/ui/components/button.js`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModuleSpecifier(String);

/// The module that defines a tag, named as the manifest or as a page does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Module {
    /// As in the manifest.
    Path(ModulePath),
    /// As a page imports it.
    Specifier(ModuleSpecifier),
}

impl ModulePath {
    /// The path as written in the manifest.
    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

impl ModuleSpecifier {
    /// The module at `path` under the package `package`.
    pub(crate) fn new(package: &str, path: &str) -> Self {
        Self(format!("{package}/{path}"))
    }
}

impl Module {
    /// The path or the specifier, as written.
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::Path(ModulePath(text)) | Self::Specifier(ModuleSpecifier(text)) => {
                text
            }
        }
    }
}

/// Names an element exposes to markup and CSS, own and inherited.
#[derive(Debug, Default)]
#[non_exhaustive]
pub struct Style {
    pub slots: Vec<Named>,
    pub parts: Vec<Named>,
    pub css_properties: Vec<CssProperty>,
    pub states: Vec<Named>,
}

/// A name and the first line of its description, empty when absent.
#[derive(Debug)]
#[non_exhaustive]
pub struct Named {
    pub name: String,
    pub description: String,
    pub deprecated: Option<manifest::Deprecated>,
}

#[derive(Debug)]
#[non_exhaustive]
pub struct CssProperty {
    pub name: String,
    pub description: String,
    pub syntax: Option<String>,
    pub default: Option<String>,
}

/// An event the element fires, own or inherited.
#[derive(Debug)]
#[non_exhaustive]
pub struct Event {
    pub name: String,
    /// The TS type text as the manifest has it, empty when absent.
    pub text: String,
    pub description: Option<String>,
    pub detail: Detail,
}

/// What an event carries in `detail`.
#[derive(Debug)]
pub enum Detail {
    /// `CustomEvent<T>` with a `T` sofi models.
    Mapped(Shape),
    /// DOM events and `CustomEvent<T>` with a `T` only JS has.
    Host,
    /// No type in the manifest.
    None,
}

/// A public JS field without an attribute; client backends set it, server
/// render ignores it.
#[derive(Debug)]
#[non_exhaustive]
pub struct Property {
    pub name: String,
    /// The TS type text as the manifest has it, empty when absent.
    pub text: String,
    pub kind: Kind,
    pub access: Access,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    ReadWrite,
    ReadOnly,
}

#[derive(Debug)]
#[non_exhaustive]
pub struct Attribute {
    pub name: String,
    pub description: Option<String>,
    pub ty: AttrType,
    /// Host-type members of the union dropped for server render, as TS text.
    pub dropped: Option<String>,
    /// The manifest default as JS text; `None` for `undefined`/`null`.
    pub default: Option<String>,
    pub deprecated: Option<manifest::Deprecated>,
}

/// Whether the attribute may be absent (`| undefined` or `| null` in the type).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Presence {
    Required,
    Optional,
}

#[derive(Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct AttrType {
    pub kind: Kind,
    pub presence: Presence,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    String,
    Number,
    Boolean,
    /// A union of literals and keywords, in source order.
    Union(Vec<Member>),
    /// A union declared as a named type in the package; emitted once, under
    /// the name.
    Named {
        name: String,
        members: Vec<Member>,
    },
    /// Arrays, tuples and objects, rendered as JSON the way Lit's default
    /// converter reads `Array` and `Object` attributes.
    Json(Shape),
    /// A type that only exists in JS (DOM nodes, `Date`, functions, …);
    /// holds the original type text.
    Host(String),
    /// Anything sofi does not model; holds the original type text.
    Unknown(String),
}

/// The type of a JSON-rendered value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Shape {
    String,
    Number,
    Boolean,
    /// Literals and keywords; `name` when declared as a named type.
    Union {
        name: Option<String>,
        members: Vec<Member>,
    },
    Array(Box<Shape>),
    /// Elements; optional ones only after the required ones.
    Tuple(Vec<(Shape, Presence)>),
    /// `[A, ...B[]]`, written spread out.
    Rest {
        first: Box<Shape>,
        rest: Box<Shape>,
    },
    /// Object type; `name` when declared as a named type.
    Object {
        name: Option<String>,
        fields: Vec<Field>,
        /// Function members left out: they only exist in JS.
        dropped: Vec<String>,
    },
    /// `Record<K, V>` and index signatures, keys rendered as strings.
    Map(Box<Shape>),
    /// `T | T[]`.
    OneOrMany(Box<Shape>),
}

/// One member of a [`Shape::Object`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Field {
    pub name: String,
    pub shape: Shape,
    pub presence: Presence,
}

/// One member of a [`Kind::Union`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Member {
    /// String literal, and the TS enum member name when it has one.
    StringLiteral {
        value: String,
        label: Option<String>,
    },
    /// Number literal: its text, integers without `.0`, and the TS enum
    /// member name when it has one.
    NumberLiteral {
        text: String,
        label: Option<String>,
    },
    String,
    Number,
    Boolean,
}

#[derive(Debug)]
pub enum Slot {
    Default,
    Named {
        name: String,
        description: Option<String>,
    },
}

/// The slots of `declaration` whose names are markup names, or the default
/// slot when it declares none, so `children` exists.
fn declared_slots(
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
fn parsed_dependencies(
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
    package: Option<&named::Declarations>,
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
fn reported_name(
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
struct Members<'m> {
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
struct Index<'m> {
    by_path: std::collections::HashMap<
        (&'m str, &'m str),
        (&'m str, &'m manifest::Declaration),
    >,
    by_name: std::collections::HashMap<&'m str, (&'m str, &'m manifest::Declaration)>,
    package: Option<&'m named::Declarations>,
}

impl<'m> Index<'m> {
    fn new(manifest: &'m Manifest, package: Option<&'m named::Declarations>) -> Self {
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
                        Scope::new(
                            package,
                            &named::entry(&package.root, path),
                            &ty.references,
                        )
                    });
                    match parse_in(&inner, scope.as_ref()).kind {
                        Kind::String => Some(Shape::String),
                        Kind::Number => Some(Shape::Number),
                        Kind::Boolean => Some(Shape::Boolean),
                        Kind::Union(members) => Some(Shape::Union {
                            name: None,
                            members,
                        }),
                        Kind::Named { name, members } => Some(Shape::Union {
                            name: Some(name),
                            members,
                        }),
                        Kind::Json(shape) => Some(shape),
                        Kind::Host(_) | Kind::Unknown(_) => None,
                    }
                })
                .map_or(Detail::Host, Detail::Mapped),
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
            || Kind::Unknown(String::new()),
            |ty| {
                let scope = self.package.map(|package| {
                    Scope::new(
                        package,
                        &named::entry(&package.root, path),
                        &ty.references,
                    )
                });
                let kind = parse_typed(ty, scope.as_ref()).kind;
                if let Kind::Unknown(unmodelled) = &kind
                    && split_host(unmodelled, scope.as_ref()).is_some()
                {
                    Kind::Host(unmodelled.clone())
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
                ty: AttrType {
                    kind: Kind::String,
                    presence: Presence::Required,
                },
                dropped: None,
                default,
                deprecated: deprecated.cloned(),
            };
        };
        let scope = self.package.map(|package| {
            Scope::new(package, &named::entry(&package.root, path), &ty.references)
        });
        let mut parsed = parse_typed(ty, scope.as_ref());
        let mut dropped = None;
        if matches!(parsed.kind, Kind::Unknown(_))
            && let Some((Some(renderable), host)) = split_host(&ty.text, scope.as_ref())
        {
            let kept = parse_in(&renderable, scope.as_ref());
            if !matches!(kept.kind, Kind::Unknown(_)) {
                parsed = kept;
                dropped = Some(host);
            }
        }
        // Nothing renderable: server render treats it as any unmodelled type.
        if let Kind::Host(text) = &parsed.kind {
            parsed.kind = Kind::Unknown(text.clone());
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

/// Where type names are looked up: a declaration file of the package and the
/// manifest's `type.references`.
#[derive(Debug)]
pub(crate) struct Scope<'p> {
    package: &'p named::Declarations,
    file: PathBuf,
    references: &'p [manifest::Reference],
    /// The lookups that led here, when this scope reads an alias's text.
    chain: Option<&'p named::Chain<'p>>,
}

impl<'p> Scope<'p> {
    pub(crate) fn new(
        package: &'p named::Declarations,
        file: &Path,
        references: &'p [manifest::Reference],
    ) -> Self {
        Self {
            package,
            file: file.to_path_buf(),
            references,
            chain: None,
        }
    }

    /// The scope of the text that the lookup `chain` found in `file`.
    pub(crate) fn in_lookup(
        package: &'p named::Declarations,
        file: &Path,
        chain: &'p named::Chain<'p>,
    ) -> Self {
        Self {
            chain: Some(chain),
            ..Self::new(package, file, &[])
        }
    }

    /// The file to look `name` up in: its manifest reference, else this one.
    fn file(&self, name: &str) -> PathBuf {
        self.references
            .iter()
            .find(|reference| reference.name == name && reference.package.is_none())
            .and_then(|reference| reference.module.as_deref())
            .map_or_else(
                || self.file.clone(),
                |module| named::entry(&self.package.root, module),
            )
    }

    fn lookup(&self, name: &str, arguments: &[String]) -> Option<named::Resolved> {
        self.package
            .lookup(&self.file(name), name, arguments, self.chain)
    }

    fn declares(&self, name: &str) -> bool {
        self.package.declares(&self.file(name), name, self.chain)
    }
}

#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "any other type is not a `CustomEvent`"
)]
/// The detail type text of `CustomEvent<A>`, or `A | B` of
/// `CustomEvent<A> | CustomEvent<B>`; `None` for anything else.
fn custom_event_detail(text: &str) -> Option<String> {
    use oxc_ast::ast::{TSType, TSTypeName};
    with_type(text, |ty, source| {
        let ty = unparen(ty);
        let members: Vec<&TSType<'_>> = if let TSType::TSUnionType(union) = ty {
            union.types.iter().collect()
        } else {
            vec![ty]
        };
        members
            .iter()
            .map(|member| match unparen(member) {
                TSType::TSTypeReference(reference) => match (
                    &reference.type_name,
                    reference
                        .type_arguments
                        .as_ref()
                        .map(|a| a.params.as_slice()),
                ) {
                    (TSTypeName::IdentifierReference(name), Some([detail]))
                        if name.name == "CustomEvent" =>
                    {
                        Some(text_of(detail, source))
                    }
                    _ => None,
                },
                _ => None,
            })
            .collect::<Option<Vec<_>>>()
            .map(|details| details.join(" | "))
    })
    .flatten()
}

fn first_line(description: Option<&str>) -> String {
    description
        .and_then(|text| text.split(['\r', '\n']).next())
        .unwrap_or("")
        .trim()
        .to_owned()
}

fn slot(slot: &manifest::Slot) -> Slot {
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
fn noted(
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

/// TypeScript type tree, as far as sofi walks it.
#[derive(Debug, PartialEq)]
pub(crate) enum Type {
    String,
    Number,
    Boolean,
    Null,
    Undefined,
    StringLiteral(String),
    NumberLiteral(f64),
    BooleanLiteral(bool),
    Union(Vec<Type>),
    /// `T[]` and `Array<T>`.
    Array(Box<Type>),
    Tuple(Vec<Type>),
    /// Object type literal; holds its source text.
    Object(String),
    Reference {
        name: String,
        arguments: Vec<Type>,
    },
    /// Function type; holds its source text.
    Function(String),
    /// Any other type; holds its source text.
    Other(String),
}

const PREFIX: &str = "type __T = ";

/// Parses TypeScript type text such as `'a' | 'b' | undefined`.
#[cfg(test)]
pub(crate) fn parse_type(text: &str) -> AttrType {
    parse_in(text, None)
}

/// Parses type text, resolving names through `scope`.
pub(crate) fn parse_in(text: &str, scope: Option<&Scope<'_>>) -> AttrType {
    with_type(text, |ty, source| lower(ty, source, scope)).unwrap_or_else(|| AttrType {
        kind: Kind::Unknown(text.trim().to_owned()),
        presence: Presence::Required,
    })
}

/// `ty.text`, or the analyzer's resolved fallback text when sofi cannot
/// model `ty.text`.
fn parse_typed(ty: &manifest::TypeText, scope: Option<&Scope<'_>>) -> AttrType {
    let parsed = parse_in(&ty.text, scope);
    match &ty.fallback {
        Some(fallback) if matches!(parsed.kind, Kind::Unknown(_)) => {
            let resolved = parse_in(fallback, scope);
            if matches!(resolved.kind, Kind::Unknown(_)) {
                parsed
            } else {
                resolved
            }
        }
        _ => parsed,
    }
}

/// Runs `f` on the parsed type text and the source it was parsed from;
/// `None` when the text does not parse.
fn with_type<R>(
    text: &str,
    f: impl FnOnce(&oxc_ast::ast::TSType<'_>, &str) -> R,
) -> Option<R> {
    let source = format!("{PREFIX}{text};");
    let allocator = oxc_allocator::Allocator::default();
    let parsed =
        oxc_parser::Parser::new(&allocator, &source, oxc_span::SourceType::ts())
            .parse();
    match parsed.program.body.as_slice() {
        [oxc_ast::ast::Statement::TSTypeAliasDeclaration(alias)]
            if parsed.diagnostics.is_empty() =>
        {
            Some(f(&alias.type_annotation, &source))
        }
        _ => None,
    }
}

/// Splits a union with host-type members into the rest (`None` when nothing
/// is left; `null` and `undefined` stay with the rest) and the host part,
/// each as TS text; `None` when no member is a host type.
fn split_host(
    text: &str,
    scope: Option<&Scope<'_>>,
) -> Option<(Option<String>, String)> {
    with_type(text, |ty, source| {
        let ty = unparen(ty);
        let members: Vec<&oxc_ast::ast::TSType<'_>> =
            if let oxc_ast::ast::TSType::TSUnionType(union) = ty {
                union.types.iter().collect()
            } else {
                vec![ty]
            };
        let (host, rest): (Vec<_>, Vec<_>) = members
            .into_iter()
            .partition(|member| is_host(member, scope));
        let join = |types: &[&oxc_ast::ast::TSType<'_>]| {
            types
                .iter()
                .map(|member| text_of(*member, source))
                .collect::<Vec<_>>()
                .join(" | ")
        };
        let renderable = rest
            .iter()
            .any(|member| !matches!(tree(member, source), Type::Null | Type::Undefined))
            .then(|| join(&rest));
        (!host.is_empty()).then(|| (renderable, join(&host)))
    })
    .flatten()
}

/// Whether `ty` only exists in JS: DOM and built-in objects, promises,
/// functions, and arrays of them. A name the package declares itself is not
/// a host type.
#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "every other type node is not a host type"
)]
fn is_host(ty: &oxc_ast::ast::TSType<'_>, scope: Option<&Scope<'_>>) -> bool {
    use oxc_ast::ast::{TSType, TSTypeName};
    match unparen(ty) {
        TSType::TSFunctionType(_) | TSType::TSConstructorType(_) => true,
        TSType::TSArrayType(array) => is_host(&array.element_type, scope),
        TSType::TSTypeReference(reference) => {
            let TSTypeName::IdentifierReference(name) = &reference.type_name else {
                return false;
            };
            let arguments: Vec<&TSType<'_>> = reference
                .type_arguments
                .iter()
                .flat_map(|arguments| &arguments.params)
                .collect();
            let name = name.name.as_str();
            if scope.is_some_and(|scope| scope.declares(name)) {
                return false;
            }
            match (name, arguments.as_slice()) {
                ("Array" | "ReadonlyArray", [element]) => is_host(element, scope),
                _ => {
                    matches!(
                        name,
                        "Element"
                            | "Node"
                            | "Date"
                            | "Event"
                            | "File"
                            | "Blob"
                            | "Promise"
                            | "Map"
                            | "Set"
                            | "RegExp"
                            | "Function"
                    ) || (name.starts_with("HTML") && name.ends_with("Element"))
                }
            }
        }
        _ => false,
    }
}

fn lower(
    ty: &oxc_ast::ast::TSType<'_>,
    source: &str,
    scope: Option<&Scope<'_>>,
) -> AttrType {
    let mut members = Vec::new();
    flatten_union(ty, &mut members);
    let rest: Vec<&oxc_ast::ast::TSType<'_>> = members
        .iter()
        .copied()
        .filter(|member| !matches!(tree(member, source), Type::Null | Type::Undefined))
        .collect();
    let trees: Vec<Type> = rest.iter().map(|member| tree(member, source)).collect();
    let resolved: Vec<Option<named::Resolved>> = rest
        .iter()
        .map(|member| resolve(member, source, scope))
        .collect();
    let presence = if rest.len() == members.len()
        && resolved
            .iter()
            .flatten()
            .all(|(_, found)| found.presence == Presence::Required)
    {
        Presence::Required
    } else {
        Presence::Optional
    };
    let kind = match (trees.as_slice(), resolved.as_slice()) {
        (_, [Some((alias, found))]) => match &found.kind {
            Kind::Union(values) => Kind::Named {
                name: alias.clone(),
                members: values.clone(),
            },
            Kind::Named { .. }
            | Kind::String
            | Kind::Number
            | Kind::Boolean
            | Kind::Json(_)
            | Kind::Host(_)
            | Kind::Unknown(_) => found.kind.clone(),
        },
        ([Type::String], _) => Kind::String,
        ([Type::Number], _) => Kind::Number,
        ([Type::Boolean], _) => Kind::Boolean,
        _ if !rest.is_empty() && rest.iter().all(|member| is_host(member, scope)) => {
            Kind::Host(
                rest.iter()
                    .map(|member| text_of(*member, source))
                    .collect::<Vec<_>>()
                    .join(" | "),
            )
        }
        _ => union(&trees, &resolved).map_or_else(
            || {
                shape(&rest, source, scope).map_or_else(
                    || {
                        Kind::Unknown(
                            rest.iter()
                                .map(|member| text_of(*member, source))
                                .collect::<Vec<_>>()
                                .join(" | "),
                        )
                    },
                    Kind::Json,
                )
            },
            Kind::Union,
        ),
    };
    AttrType { kind, presence }
}

/// The named type `ty` refers to, instantiated with its type arguments.
fn resolve(
    ty: &oxc_ast::ast::TSType<'_>,
    source: &str,
    scope: Option<&Scope<'_>>,
) -> Option<named::Resolved> {
    let (
        Type::Reference { name, .. },
        Some(scope),
        oxc_ast::ast::TSType::TSTypeReference(reference),
    ) = (tree(ty, source), scope, unparen(ty))
    else {
        return None;
    };
    let arguments: Vec<String> = reference
        .type_arguments
        .iter()
        .flat_map(|arguments| &arguments.params)
        .map(|argument| text_of(argument, source).to_owned())
        .collect();
    scope.lookup(&name, &arguments)
}

/// The JSON shape of union members `types`, null and undefined already
/// removed; `None` when any part is not modelled.
fn shape(
    types: &[&oxc_ast::ast::TSType<'_>],
    source: &str,
    scope: Option<&Scope<'_>>,
) -> Option<Shape> {
    match types {
        [single] => single_shape(single, source, scope),
        [first, second] => match (
            single_shape(first, source, scope)?,
            single_shape(second, source, scope)?,
        ) {
            (one, Shape::Array(many)) | (Shape::Array(many), one) if one == *many => {
                Some(Shape::OneOrMany(many))
            }
            _ => literal_union(types, source, scope),
        },
        _ => literal_union(types, source, scope),
    }
}

fn literal_union(
    types: &[&oxc_ast::ast::TSType<'_>],
    source: &str,
    scope: Option<&Scope<'_>>,
) -> Option<Shape> {
    let trees: Vec<Type> = types.iter().map(|member| tree(member, source)).collect();
    let resolved: Vec<Option<named::Resolved>> = types
        .iter()
        .map(|member| resolve(member, source, scope))
        .collect();
    union(&trees, &resolved).map(|members| Shape::Union {
        name: None,
        members,
    })
}

/// Members of a union type, without `null` and `undefined`, and whether any
/// were removed.
fn present<'b, 'a>(
    ty: &'b oxc_ast::ast::TSType<'a>,
    source: &str,
) -> (Vec<&'b oxc_ast::ast::TSType<'a>>, Presence) {
    let ty = unparen(ty);
    let members: Vec<&oxc_ast::ast::TSType<'_>> =
        if let oxc_ast::ast::TSType::TSUnionType(union) = ty {
            union.types.iter().collect()
        } else {
            vec![ty]
        };
    let count = members.len();
    let rest: Vec<_> = members
        .into_iter()
        .filter(|member| !matches!(tree(member, source), Type::Null | Type::Undefined))
        .collect();
    let presence = if rest.len() == count {
        Presence::Required
    } else {
        Presence::Optional
    };
    (rest, presence)
}

#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "type nodes without a JSON shape are not modelled"
)]
#[expect(clippy::too_many_lines, reason = "one arm per type node")]
fn single_shape(
    ty: &oxc_ast::ast::TSType<'_>,
    source: &str,
    scope: Option<&Scope<'_>>,
) -> Option<Shape> {
    use oxc_ast::ast::{TSTupleElement, TSType, TSTypeName};
    let ty = unparen(ty);
    match ty {
        TSType::TSStringKeyword(_) => Some(Shape::String),
        TSType::TSNumberKeyword(_) => Some(Shape::Number),
        TSType::TSBooleanKeyword(_) => Some(Shape::Boolean),
        TSType::TSLiteralType(_) => literal_union(&[ty], source, scope),
        TSType::TSUnionType(_) => match present(ty, source) {
            (members, Presence::Required) => shape(&members, source, scope),
            (_, Presence::Optional) => None,
        },
        TSType::TSArrayType(array) => Some(Shape::Array(Box::new(single_shape(
            &array.element_type,
            source,
            scope,
        )?))),
        TSType::TSTupleType(tuple) => match tuple.element_types.as_slice() {
            [
                TSTupleElement::TSOptionalType(_) | TSTupleElement::TSRestType(_),
                TSTupleElement::TSRestType(_),
            ] => None,
            [first, TSTupleElement::TSRestType(rest)] => {
                let Shape::Array(rest) =
                    single_shape(&rest.type_annotation, source, scope)?
                else {
                    return None;
                };
                Some(Shape::Rest {
                    first: Box::new(single_shape(first.to_ts_type(), source, scope)?),
                    rest,
                })
            }
            elements => elements
                .iter()
                .map(|element| match element {
                    TSTupleElement::TSOptionalType(optional) => Some((
                        single_shape(&optional.type_annotation, source, scope)?,
                        Presence::Optional,
                    )),
                    TSTupleElement::TSRestType(_) => None,
                    other => Some((
                        single_shape(other.to_ts_type(), source, scope)?,
                        Presence::Required,
                    )),
                })
                .collect::<Option<Vec<_>>>()
                .filter(|elements| !elements.is_empty())
                .map(Shape::Tuple),
        },
        TSType::TSTypeLiteral(literal) => object(&literal.members, source, scope),
        TSType::TSTypeReference(reference) => {
            let arguments: Vec<&TSType<'_>> = reference
                .type_arguments
                .iter()
                .flat_map(|arguments| &arguments.params)
                .collect();
            match (&reference.type_name, arguments.as_slice()) {
                (TSTypeName::IdentifierReference(name), [element])
                    if name.name == "Array" || name.name == "ReadonlyArray" =>
                {
                    Some(Shape::Array(Box::new(single_shape(
                        element, source, scope,
                    )?)))
                }
                (TSTypeName::IdentifierReference(name), [key, value])
                    if name.name == "Record" && is_key(key, source, scope) =>
                {
                    Some(Shape::Map(Box::new(single_shape(value, source, scope)?)))
                }
                (TSTypeName::IdentifierReference(name), [])
                    if name.name == "String" =>
                {
                    Some(Shape::String)
                }
                (TSTypeName::IdentifierReference(name), [])
                    if name.name == "Number" =>
                {
                    Some(Shape::Number)
                }
                (TSTypeName::IdentifierReference(name), [])
                    if name.name == "Boolean" =>
                {
                    Some(Shape::Boolean)
                }
                _ => {
                    let (alias, found) = resolve(ty, source, scope)?;
                    if found.presence == Presence::Optional {
                        return None;
                    }
                    match found.kind {
                        Kind::String => Some(Shape::String),
                        Kind::Number => Some(Shape::Number),
                        Kind::Boolean => Some(Shape::Boolean),
                        Kind::Union(members) => Some(Shape::Union {
                            name: Some(alias),
                            members,
                        }),
                        Kind::Named { name, members } => Some(Shape::Union {
                            name: Some(name),
                            members,
                        }),
                        Kind::Json(shape) => Some(shape),
                        Kind::Host(_) | Kind::Unknown(_) => None,
                    }
                }
            }
        }
        _ => None,
    }
}

/// The key of a method or function-typed property, which cannot be
/// serialized.
#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "other members are not functions"
)]
fn function_key<'b, 'a>(
    member: &'b oxc_ast::ast::TSSignature<'a>,
) -> Option<&'b oxc_ast::ast::PropertyKey<'a>> {
    match member {
        oxc_ast::ast::TSSignature::TSMethodSignature(method) => Some(&method.key),
        oxc_ast::ast::TSSignature::TSPropertySignature(property)
            if property.type_annotation.as_ref().is_some_and(|annotation| {
                matches!(
                    unparen(&annotation.type_annotation),
                    oxc_ast::ast::TSType::TSFunctionType(_)
                )
            }) =>
        {
            Some(&property.key)
        }
        _ => None,
    }
}

#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "methods, index signatures and computed keys are not modelled"
)]
fn object(
    members: &[oxc_ast::ast::TSSignature<'_>],
    source: &str,
    scope: Option<&Scope<'_>>,
) -> Option<Shape> {
    use oxc_ast::ast::{PropertyKey, TSSignature};
    if let [TSSignature::TSIndexSignature(index)] = members {
        if !is_key(
            &index.parameter.type_annotation.type_annotation,
            source,
            scope,
        ) {
            return None;
        }
        return Some(Shape::Map(Box::new(single_shape(
            &index.type_annotation.type_annotation,
            source,
            scope,
        )?)));
    }
    // Functions cannot be serialized; the data members still can.
    let dropped: Vec<String> = members
        .iter()
        .filter_map(function_key)
        .map(|key| text_of(key, source).to_owned())
        .collect();
    let fields = members
        .iter()
        .filter(|member| function_key(member).is_none())
        .map(|member| {
            let TSSignature::TSPropertySignature(property) = member else {
                return None;
            };
            let name = match &property.key {
                PropertyKey::StaticIdentifier(id) if !property.computed => {
                    id.name.to_string()
                }
                PropertyKey::StringLiteral(value) => value.value.display().to_string(),
                _ => return None,
            };
            let (types, presence) =
                present(&property.type_annotation.as_ref()?.type_annotation, source);
            let presence = if property.optional {
                Presence::Optional
            } else {
                presence
            };
            Some(Field {
                name,
                shape: shape(&types, source, scope)?,
                presence,
            })
        })
        .collect::<Option<Vec<_>>>()?;
    (!fields.is_empty()).then_some(Shape::Object {
        name: None,
        fields,
        dropped,
    })
}

/// Whether `ty` can key a JSON object: strings, numbers and their literals.
fn is_key(
    ty: &oxc_ast::ast::TSType<'_>,
    source: &str,
    scope: Option<&Scope<'_>>,
) -> bool {
    match single_shape(ty, source, scope) {
        Some(Shape::String | Shape::Number) => true,
        Some(Shape::Union { members, .. }) => !members
            .iter()
            .any(|member| matches!(member, Member::Boolean)),
        _ => false,
    }
}

/// Union members, with resolved names spliced in; `None` when any member is
/// not modelled.
fn union(trees: &[Type], resolved: &[Option<named::Resolved>]) -> Option<Vec<Member>> {
    let mut out: Vec<Member> = Vec::new();
    for (member, found) in trees.iter().zip(resolved) {
        let members = match (member, found) {
            (_, Some((_, ty))) => match &ty.kind {
                Kind::String => vec![Member::String],
                Kind::Number => vec![Member::Number],
                Kind::Boolean => vec![Member::Boolean],
                Kind::Union(members) | Kind::Named { members, .. } => members.clone(),
                Kind::Json(_) | Kind::Host(_) | Kind::Unknown(_) => return None,
            },
            (Type::StringLiteral(value), None) => {
                vec![Member::StringLiteral {
                    value: value.clone(),
                    label: None,
                }]
            }
            (Type::NumberLiteral(value), None) => {
                vec![Member::NumberLiteral {
                    text: format!("{value}"),
                    label: None,
                }]
            }
            (Type::String, None) => vec![Member::String],
            (Type::Number, None) => vec![Member::Number],
            (Type::Boolean, None) => vec![Member::Boolean],
            (
                Type::Null
                | Type::Undefined
                | Type::BooleanLiteral(_)
                | Type::Union(_)
                | Type::Array(_)
                | Type::Tuple(_)
                | Type::Object(_)
                | Type::Reference { .. }
                | Type::Function(_)
                | Type::Other(_),
                None,
            ) => return None,
        };
        for value in members {
            if !out.contains(&value) {
                out.push(value);
            }
        }
    }
    (!out.is_empty()).then_some(out)
}

#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "other type nodes are their own unwrapped form"
)]
fn unparen<'b, 'a>(ty: &'b oxc_ast::ast::TSType<'a>) -> &'b oxc_ast::ast::TSType<'a> {
    use oxc_ast::ast::{TSType, TSTypeOperatorOperator};
    match ty {
        TSType::TSParenthesizedType(inner) => unparen(&inner.type_annotation),
        TSType::TSTypeOperatorType(operator)
            if operator.operator == TSTypeOperatorOperator::Readonly =>
        {
            unparen(&operator.type_annotation)
        }
        _ => ty,
    }
}

/// Pushes the members of `ty`, splicing parenthesised nested unions in.
fn flatten_union<'b, 'a>(
    ty: &'b oxc_ast::ast::TSType<'a>,
    out: &mut Vec<&'b oxc_ast::ast::TSType<'a>>,
) {
    let ty = unparen(ty);
    if let oxc_ast::ast::TSType::TSUnionType(union) = ty {
        for member in &union.types {
            flatten_union(member, out);
        }
    } else {
        out.push(ty);
    }
}

fn text_of<'s>(node: &impl oxc_span::GetSpan, source: &'s str) -> &'s str {
    node.span().source_text(source)
}

#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "oxc type nodes sofi does not walk all become `Other`"
)]
fn tree(ty: &oxc_ast::ast::TSType<'_>, source: &str) -> Type {
    use oxc_ast::ast::{TSLiteral, TSTupleElement, TSType, TSTypeName};
    match ty {
        TSType::TSStringKeyword(_) => Type::String,
        TSType::TSNumberKeyword(_) => Type::Number,
        TSType::TSBooleanKeyword(_) => Type::Boolean,
        TSType::TSNullKeyword(_) => Type::Null,
        TSType::TSUndefinedKeyword(_) => Type::Undefined,
        TSType::TSLiteralType(literal) => match &literal.literal {
            TSLiteral::StringLiteral(value) => {
                Type::StringLiteral(value.value.display().to_string())
            }
            TSLiteral::NumericLiteral(value) => Type::NumberLiteral(value.value),
            TSLiteral::BooleanLiteral(value) => Type::BooleanLiteral(value.value),
            TSLiteral::UnaryExpression(unary)
                if unary.operator == oxc_ast::ast::UnaryOperator::UnaryNegation =>
            {
                if let oxc_ast::ast::Expression::NumericLiteral(value) = &unary.argument
                {
                    Type::NumberLiteral(-value.value)
                } else {
                    Type::Other(text_of(ty, source).to_owned())
                }
            }
            _ => Type::Other(text_of(ty, source).to_owned()),
        },
        TSType::TSUnionType(union) => Type::Union(
            union
                .types
                .iter()
                .map(|member| tree(member, source))
                .collect(),
        ),
        TSType::TSParenthesizedType(_) | TSType::TSTypeOperatorType(_)
            if !std::ptr::eq(unparen(ty), ty) =>
        {
            tree(unparen(ty), source)
        }
        TSType::TSArrayType(array) => {
            Type::Array(Box::new(tree(&array.element_type, source)))
        }
        TSType::TSTupleType(tuple) => Type::Tuple(
            tuple
                .element_types
                .iter()
                .map(|element| match element {
                    TSTupleElement::TSOptionalType(_)
                    | TSTupleElement::TSRestType(_) => {
                        Type::Other(text_of(element, source).to_owned())
                    }
                    other => tree(other.to_ts_type(), source),
                })
                .collect(),
        ),
        TSType::TSTypeLiteral(_) => Type::Object(text_of(ty, source).to_owned()),
        TSType::TSFunctionType(_) => Type::Function(text_of(ty, source).to_owned()),
        TSType::TSTypeReference(reference) => {
            let arguments: Vec<Type> = reference
                .type_arguments
                .iter()
                .flat_map(|arguments| &arguments.params)
                .map(|argument| tree(argument, source))
                .collect();
            match (&reference.type_name, arguments.as_slice()) {
                (TSTypeName::IdentifierReference(name), [_])
                    if name.name == "Array" || name.name == "ReadonlyArray" =>
                {
                    Type::Array(Box::new(
                        arguments.into_iter().next().unwrap_or(Type::Undefined),
                    ))
                }
                (TSTypeName::IdentifierReference(name), [])
                    if name.name == "String" =>
                {
                    Type::String
                }
                (TSTypeName::IdentifierReference(name), [])
                    if name.name == "Number" =>
                {
                    Type::Number
                }
                (TSTypeName::IdentifierReference(name), [])
                    if name.name == "Boolean" =>
                {
                    Type::Boolean
                }
                (name, _) => Type::Reference {
                    name: text_of(name, source).to_owned(),
                    arguments,
                },
            }
        }
        _ => Type::Other(text_of(ty, source).to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        AttrType,
        Field,
        Kind,
        Member,
        PREFIX,
        Presence,
        Shape,
        Type,
        parse_type,
        tree,
    };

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
        assert_eq!(first.map(|a| &a.ty.kind), Some(&Kind::Boolean));
        let second = element.and_then(|attributes| attributes.get(1));
        assert_eq!(
            second.and_then(|a| a.description.as_deref()),
            Some("Label.")
        );
    }

    fn tree_of(text: &str) -> Type {
        let source = format!("{PREFIX}{text};");
        let allocator = oxc_allocator::Allocator::default();
        let parsed =
            oxc_parser::Parser::new(&allocator, &source, oxc_span::SourceType::ts())
                .parse();
        match parsed.program.body.as_slice() {
            [oxc_ast::ast::Statement::TSTypeAliasDeclaration(alias)] => {
                tree(&alias.type_annotation, &source)
            }
            _ => Type::Other(String::new()),
        }
    }

    #[test]
    fn builds_type_tree() {
        let string = || Type::StringLiteral("a".to_owned());
        let cases = [
            ("string", Type::String),
            ("number", Type::Number),
            ("boolean", Type::Boolean),
            ("null", Type::Null),
            ("undefined", Type::Undefined),
            ("'a'", string()),
            ("1.5", Type::NumberLiteral(1.5)),
            ("true", Type::BooleanLiteral(true)),
            (
                "\n | 'a'\n | 'b'",
                Type::Union(vec![string(), Type::StringLiteral("b".to_owned())]),
            ),
            ("('a')", string()),
            ("string[]", Type::Array(Box::new(Type::String))),
            ("Array<string>", Type::Array(Box::new(Type::String))),
            (
                "string[] | undefined",
                Type::Union(vec![Type::Array(Box::new(Type::String)), Type::Undefined]),
            ),
            (
                "[string, number]",
                Type::Tuple(vec![Type::String, Type::Number]),
            ),
            ("{ a: string }", Type::Object("{ a: string }".to_owned())),
            (
                "Map<string, number>",
                Type::Reference {
                    name: "Map".to_owned(),
                    arguments: vec![Type::String, Type::Number],
                },
            ),
            (
                "(value: number) => string",
                Type::Function("(value: number) => string".to_owned()),
            ),
            ("keyof T", Type::Other("keyof T".to_owned())),
        ];
        for (text, expected) in cases {
            assert_eq!(tree_of(text), expected, "{text}");
        }
    }

    #[test]
    fn lowers_type_text() {
        let lit = |values: &[&str]| {
            Kind::Union(
                values
                    .iter()
                    .map(|v| Member::StringLiteral {
                        value: (*v).to_owned(),
                        label: None,
                    })
                    .collect(),
            )
        };
        let num = |text: &str| Member::NumberLiteral {
            text: text.to_owned(),
            label: None,
        };
        let s = |text: &str| Member::StringLiteral {
            value: text.to_owned(),
            label: None,
        };
        let unknown = |text: &str| Kind::Unknown(text.to_owned());
        let cases = [
            ("string", Kind::String, Presence::Required),
            ("number", Kind::Number, Presence::Required),
            ("boolean", Kind::Boolean, Presence::Required),
            ("string | undefined", Kind::String, Presence::Optional),
            ("number | null", Kind::Number, Presence::Optional),
            ("(string)", Kind::String, Presence::Required),
            ("'a' | 'b'", lit(&["a", "b"]), Presence::Required),
            ("\n | 'a'\n | 'b'", lit(&["a", "b"]), Presence::Required),
            (
                "\"x\" | 'y' | undefined",
                lit(&["x", "y"]),
                Presence::Optional,
            ),
            (
                "HTMLElement | undefined",
                Kind::Host("HTMLElement".to_owned()),
                Presence::Optional,
            ),
            (
                "1 | 2.5 | -3",
                Kind::Union(vec![num("1"), num("2.5"), num("-3")]),
                Presence::Required,
            ),
            (
                "number | 'any'",
                Kind::Union(vec![Member::Number, s("any")]),
                Presence::Required,
            ),
            (
                "string | number | undefined",
                Kind::Union(vec![Member::String, Member::Number]),
                Presence::Optional,
            ),
            (
                "'_self' | '_blank' | string",
                Kind::Union(vec![s("_self"), s("_blank"), Member::String]),
                Presence::Required,
            ),
            (
                "string | 'a'",
                Kind::Union(vec![Member::String, s("a")]),
                Presence::Required,
            ),
            (
                "boolean | null | 1",
                Kind::Union(vec![Member::Boolean, num("1")]),
                Presence::Optional,
            ),
            ("'a' | Date", unknown("'a' | Date"), Presence::Required),
            ("undefined", unknown(""), Presence::Optional),
            ("String", Kind::String, Presence::Required),
            ("Number | undefined", Kind::Number, Presence::Optional),
            ("Boolean", Kind::Boolean, Presence::Required),
            (
                "string[] | undefined",
                Kind::Json(Shape::Array(Box::new(Shape::String))),
                Presence::Optional,
            ),
            ("'a' |", unknown("'a' |"), Presence::Required),
        ];
        for (text, kind, presence) in cases {
            assert_eq!(parse_type(text), AttrType { kind, presence }, "{text}");
        }
    }

    #[expect(clippy::too_many_lines, reason = "one case per shape")]
    #[test]
    fn lowers_json_shapes() {
        let json = |shape: Shape| Kind::Json(shape);
        let array = |shape: Shape| Shape::Array(Box::new(shape));
        let field = |name: &str, shape: Shape, presence: Presence| Field {
            name: name.to_owned(),
            shape,
            presence,
        };
        let literals = Shape::Union {
            name: None,
            members: vec![
                Member::StringLiteral {
                    value: "a".to_owned(),
                    label: None,
                },
                Member::StringLiteral {
                    value: "b".to_owned(),
                    label: None,
                },
            ],
        };
        let cases = [
            ("Array<number>", json(array(Shape::Number))),
            ("ReadonlyArray<boolean>", json(array(Shape::Boolean))),
            ("string[][]", json(array(array(Shape::String)))),
            ("('a' | 'b')[]", json(array(literals.clone()))),
            (
                "[string, number]",
                json(Shape::Tuple(vec![
                    (Shape::String, Presence::Required),
                    (Shape::Number, Presence::Required),
                ])),
            ),
            (
                "[string, number?]",
                json(Shape::Tuple(vec![
                    (Shape::String, Presence::Required),
                    (Shape::Number, Presence::Optional),
                ])),
            ),
            (
                "[string, ...number[]]",
                json(Shape::Rest {
                    first: Box::new(Shape::String),
                    rest: Box::new(Shape::Number),
                }),
            ),
            (
                "{ a: string; 'b-c'?: number; d: boolean | null }",
                json(Shape::Object {
                    name: None,
                    fields: vec![
                        field("a", Shape::String, Presence::Required),
                        field("b-c", Shape::Number, Presence::Optional),
                        field("d", Shape::Boolean, Presence::Optional),
                    ],
                    dropped: Vec::new(),
                }),
            ),
            (
                "Array<{ id: string; tags?: ('a' | 'b')[] }>",
                json(array(Shape::Object {
                    name: None,
                    fields: vec![
                        field("id", Shape::String, Presence::Required),
                        field("tags", array(literals), Presence::Optional),
                    ],
                    dropped: Vec::new(),
                })),
            ),
            (
                "string | string[]",
                json(Shape::OneOrMany(Box::new(Shape::String))),
            ),
            (
                "number[] | number",
                json(Shape::OneOrMany(Box::new(Shape::Number))),
            ),
            (
                "Record<string, number>",
                json(Shape::Map(Box::new(Shape::Number))),
            ),
            (
                "Record<'a' | 'b', string>",
                json(Shape::Map(Box::new(Shape::String))),
            ),
            (
                "{ [key: string]: boolean }",
                json(Shape::Map(Box::new(Shape::Boolean))),
            ),
            (
                "{ [key: number]: string }",
                json(Shape::Map(Box::new(Shape::String))),
            ),
            ("Boolean[]", json(array(Shape::Boolean))),
            ("readonly string[]", json(array(Shape::String))),
            (
                "{ a: readonly number[] }",
                json(Shape::Object {
                    name: None,
                    fields: vec![field("a", array(Shape::Number), Presence::Required)],
                    dropped: Vec::new(),
                }),
            ),
            ("Element[]", Kind::Host("Element[]".to_owned())),
            ("() => void", Kind::Host("() => void".to_owned())),
            (
                "Promise<void> | HTMLInputElement",
                Kind::Host("Promise<void> | HTMLInputElement".to_owned()),
            ),
            ("Array<Date>", Kind::Host("Array<Date>".to_owned())),
            ("{ f(): void }", Kind::Unknown("{ f(): void }".to_owned())),
            (
                "{ a: string; f(): void; g?: () => void }",
                json(Shape::Object {
                    name: None,
                    fields: vec![field("a", Shape::String, Presence::Required)],
                    dropped: vec!["f".to_owned(), "g".to_owned()],
                }),
            ),
            (
                "[...string[], number]",
                Kind::Unknown("[...string[], number]".to_owned()),
            ),
            (
                "string | number[]",
                Kind::Unknown("string | number[]".to_owned()),
            ),
        ];
        for (text, kind) in cases {
            assert_eq!(
                parse_type(text),
                AttrType {
                    kind,
                    presence: Presence::Required
                },
                "{text}"
            );
        }
    }
}

// style: legacy
//! Backend-neutral model of the elements in a manifest.

use std::path::{Path, PathBuf};

use swc_common::{BytePos, FileName, SourceMap, Spanned};
use swc_ecma_ast::{
    Decl,
    EsVersion,
    Expr,
    Lit,
    ModuleItem,
    Stmt,
    TsEntityName,
    TsFnOrConstructorType,
    TsFnParam,
    TsKeywordTypeKind,
    TsLit,
    TsTupleElement,
    TsType,
    TsTypeElement,
    TsTypeOperatorOp,
    TsTypeRef,
    TsUnionOrIntersectionType,
};
use swc_ecma_parser::{Parser, StringInput, Syntax, TsSyntax, lexer::Lexer};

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
                        .anywhere()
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
    /// Whether a name the file does not import is looked up in the whole
    /// package.
    anywhere: bool,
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
            anywhere: false,
        }
    }

    /// This scope, also finding names declared anywhere in the package.
    fn anywhere(self) -> Self {
        Self {
            anywhere: true,
            ..self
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
            .or_else(|| {
                self.anywhere
                    .then(|| self.package.lookup_declared(name, arguments, self.chain))
                    .flatten()
            })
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
fn with_type<R>(text: &str, f: impl FnOnce(&TsType, &str) -> R) -> Option<R> {
    let source = format!("{PREFIX}{text};");
    let ty =
        parse_alias(&source).or_else(|| parse_alias(&function_as_name(&source)))?;
    Some(f(&ty, &source))
}

/// The aliased type when `source` is exactly one `type` alias that parses
/// without errors.
fn parse_alias(source: &str) -> Option<Box<TsType>> {
    let map = SourceMap::default();
    let file = map.new_source_file(FileName::Anon.into(), source.to_owned());
    let lexer = Lexer::new(
        Syntax::Typescript(TsSyntax::default()),
        EsVersion::default(),
        StringInput::from(&*file),
        None,
    );
    let mut parser = Parser::new_from(lexer);
    let mut body = parser.parse_module().ok()?.body;
    if !parser.take_errors().is_empty() {
        return None;
    }
    match (body.pop(), body.is_empty()) {
        (Some(ModuleItem::Stmt(Stmt::Decl(Decl::TsTypeAlias(alias)))), true) => {
            Some(alias.type_ann)
        }
        _ => None,
    }
}

/// `source` with every word `function` outside string literals, which
/// JSDoc-style texts use as a type and swc rejects as a keyword, replaced by a
/// name of the same length that no rule matches, so spans and texts stay those
/// of `source`.
fn function_as_name(source: &str) -> String {
    // shortcut: a quote inside the other kind of quote toggles too; no fixture
    // has one
    source
        .split_inclusive(['\'', '"'])
        .scan(Quoting::Outside, |quoting, piece| {
            let text = match quoting {
                Quoting::Outside => function_words_renamed(piece),
                Quoting::Inside => piece.to_owned(),
            };
            if piece.ends_with(['\'', '"']) {
                *quoting = quoting.flipped();
            }
            Some(text)
        })
        .collect()
}

/// Whether a piece of a type text sits inside a string literal.
#[derive(Clone, Copy)]
enum Quoting {
    Outside,
    Inside,
}

impl Quoting {
    fn flipped(self) -> Self {
        match self {
            Self::Outside => Self::Inside,
            Self::Inside => Self::Outside,
        }
    }
}

/// `text` with each whole word `function` replaced by `__func__`.
fn function_words_renamed(text: &str) -> String {
    let word = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    let end = |at: usize| at + "function".len();
    let (out, last) = text
        .match_indices("function")
        .map(|(at, _)| at)
        .filter(|&at| {
            !text.get(..at).unwrap_or_default().ends_with(word)
                && !text.get(end(at)..).unwrap_or_default().starts_with(word)
        })
        .fold((String::new(), 0), |(out, last), at| {
            (
                out + text.get(last..at).unwrap_or_default() + "__func__",
                end(at),
            )
        });
    out + text.get(last..).unwrap_or_default()
}

/// The members of union `ty`, or `ty` itself when it is not a union.
fn union_members(ty: &TsType) -> Vec<&TsType> {
    let ty = unparen(ty);
    if let TsType::TsUnionOrIntersectionType(TsUnionOrIntersectionType::TsUnionType(
        union,
    )) = ty
    {
        union.types.iter().map(|member| &**member).collect()
    } else {
        vec![ty]
    }
}

fn type_arguments(reference: &TsTypeRef) -> Vec<&TsType> {
    reference
        .type_params
        .iter()
        .flat_map(|arguments| &arguments.params)
        .map(|argument| &**argument)
        .collect()
}

/// Splits a union with host-type members into the rest (`None` when nothing
/// is left; `null` and `undefined` stay with the rest) and the host part,
/// each as TS text; `None` when no member is a host type.
fn split_host(
    text: &str,
    scope: Option<&Scope<'_>>,
) -> Option<(Option<String>, String)> {
    with_type(text, |ty, source| {
        let (host, rest): (Vec<_>, Vec<_>) = union_members(ty)
            .into_iter()
            .partition(|member| is_host(member, scope));
        let join = |types: &[&TsType]| {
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
fn is_host(ty: &TsType, scope: Option<&Scope<'_>>) -> bool {
    match unparen(ty) {
        TsType::TsFnOrConstructorType(_) => true,
        TsType::TsArrayType(array) => is_host(&array.elem_type, scope),
        TsType::TsTypeRef(reference) => {
            let TsEntityName::Ident(name) = &reference.type_name else {
                return false;
            };
            let arguments = type_arguments(reference);
            let name = &*name.sym;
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

fn lower(ty: &TsType, source: &str, scope: Option<&Scope<'_>>) -> AttrType {
    let mut members = Vec::new();
    flatten_union(ty, &mut members);
    let rest: Vec<&TsType> = members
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
    ty: &TsType,
    source: &str,
    scope: Option<&Scope<'_>>,
) -> Option<named::Resolved> {
    let (Type::Reference { name, .. }, Some(scope), TsType::TsTypeRef(reference)) =
        (tree(ty, source), scope, unparen(ty))
    else {
        return None;
    };
    let arguments: Vec<String> = type_arguments(reference)
        .into_iter()
        .map(|argument| text_of(argument, source).to_owned())
        .collect();
    scope.lookup(&name, &arguments)
}

/// The JSON shape of union members `types`, null and undefined already
/// removed; `None` when any part is not modelled.
fn shape(types: &[&TsType], source: &str, scope: Option<&Scope<'_>>) -> Option<Shape> {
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
    types: &[&TsType],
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
fn present<'b>(ty: &'b TsType, source: &str) -> (Vec<&'b TsType>, Presence) {
    let members = union_members(ty);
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
fn single_shape(ty: &TsType, source: &str, scope: Option<&Scope<'_>>) -> Option<Shape> {
    let ty = unparen(ty);
    match ty {
        TsType::TsKeywordType(keyword) => match keyword.kind {
            TsKeywordTypeKind::TsStringKeyword => Some(Shape::String),
            TsKeywordTypeKind::TsNumberKeyword => Some(Shape::Number),
            TsKeywordTypeKind::TsBooleanKeyword => Some(Shape::Boolean),
            _ => None,
        },
        TsType::TsLitType(_) => literal_union(&[ty], source, scope),
        TsType::TsUnionOrIntersectionType(TsUnionOrIntersectionType::TsUnionType(
            _,
        )) => match present(ty, source) {
            (members, Presence::Required) => shape(&members, source, scope),
            (_, Presence::Optional) => None,
        },
        TsType::TsArrayType(array) => Some(Shape::Array(Box::new(single_shape(
            &array.elem_type,
            source,
            scope,
        )?))),
        TsType::TsTupleType(tuple) => tuple_shape(&tuple.elem_types, source, scope),
        TsType::TsTypeLit(literal) => object(&literal.members, source, scope),
        TsType::TsTypeRef(reference) => {
            let arguments = type_arguments(reference);
            match (&reference.type_name, arguments.as_slice()) {
                (TsEntityName::Ident(name), [element])
                    if name.sym == "Array" || name.sym == "ReadonlyArray" =>
                {
                    Some(Shape::Array(Box::new(single_shape(
                        element, source, scope,
                    )?)))
                }
                (TsEntityName::Ident(name), [key, value])
                    if name.sym == "Record" && is_key(key, source, scope) =>
                {
                    Some(Shape::Map(Box::new(single_shape(value, source, scope)?)))
                }
                (TsEntityName::Ident(name), []) if name.sym == "String" => {
                    Some(Shape::String)
                }
                (TsEntityName::Ident(name), []) if name.sym == "Number" => {
                    Some(Shape::Number)
                }
                (TsEntityName::Ident(name), []) if name.sym == "Boolean" => {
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

/// The shape of tuple `elements`; labelled elements are not modelled.
#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "any other element is a plain type"
)]
fn tuple_shape(
    elements: &[TsTupleElement],
    source: &str,
    scope: Option<&Scope<'_>>,
) -> Option<Shape> {
    if elements.iter().any(|element| element.label.is_some()) {
        return None;
    }
    if let [first, last] = elements
        && let TsType::TsRestType(rest) = &*last.ty
    {
        if matches!(
            &*first.ty,
            TsType::TsOptionalType(_) | TsType::TsRestType(_)
        ) {
            return None;
        }
        let Shape::Array(rest) = single_shape(&rest.type_ann, source, scope)? else {
            return None;
        };
        return Some(Shape::Rest {
            first: Box::new(single_shape(&first.ty, source, scope)?),
            rest,
        });
    }
    elements
        .iter()
        .map(|element| match &*element.ty {
            TsType::TsOptionalType(optional) => Some((
                single_shape(&optional.type_ann, source, scope)?,
                Presence::Optional,
            )),
            TsType::TsRestType(_) => None,
            other => Some((single_shape(other, source, scope)?, Presence::Required)),
        })
        .collect::<Option<Vec<_>>>()
        .filter(|elements| !elements.is_empty())
        .map(Shape::Tuple)
}

/// The key of a method or function-typed property, which cannot be
/// serialized.
#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "other members are not functions"
)]
fn function_key(member: &TsTypeElement) -> Option<&Expr> {
    match member {
        TsTypeElement::TsMethodSignature(method) => Some(&method.key),
        TsTypeElement::TsGetterSignature(getter) => Some(&getter.key),
        TsTypeElement::TsSetterSignature(setter) => Some(&setter.key),
        TsTypeElement::TsPropertySignature(property)
            if property.type_ann.as_ref().is_some_and(|annotation| {
                matches!(
                    unparen(&annotation.type_ann),
                    TsType::TsFnOrConstructorType(TsFnOrConstructorType::TsFnType(_))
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
    members: &[TsTypeElement],
    source: &str,
    scope: Option<&Scope<'_>>,
) -> Option<Shape> {
    if let [TsTypeElement::TsIndexSignature(index)] = members {
        let [TsFnParam::Ident(parameter)] = index.params.as_slice() else {
            return None;
        };
        if !is_key(&parameter.type_ann.as_ref()?.type_ann, source, scope) {
            return None;
        }
        return Some(Shape::Map(Box::new(single_shape(
            &index.type_ann.as_ref()?.type_ann,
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
            let TsTypeElement::TsPropertySignature(property) = member else {
                return None;
            };
            let name = match &*property.key {
                Expr::Ident(id) if !property.computed => id.sym.to_string(),
                Expr::Lit(Lit::Str(value)) => {
                    value.value.to_string_lossy().into_owned()
                }
                _ => return None,
            };
            let (types, presence) =
                present(&property.type_ann.as_ref()?.type_ann, source);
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
fn is_key(ty: &TsType, source: &str, scope: Option<&Scope<'_>>) -> bool {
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
fn unparen(ty: &TsType) -> &TsType {
    match ty {
        TsType::TsParenthesizedType(inner) => unparen(&inner.type_ann),
        TsType::TsTypeOperator(operator)
            if operator.op == TsTypeOperatorOp::ReadOnly =>
        {
            unparen(&operator.type_ann)
        }
        _ => ty,
    }
}

/// Pushes the members of `ty`, splicing parenthesised nested unions in.
fn flatten_union<'b>(ty: &'b TsType, out: &mut Vec<&'b TsType>) {
    let ty = unparen(ty);
    if let TsType::TsUnionOrIntersectionType(TsUnionOrIntersectionType::TsUnionType(
        union,
    )) = ty
    {
        for member in &union.types {
            flatten_union(member, out);
        }
    } else {
        out.push(ty);
    }
}

/// The source text of `node`, parsed from `source` in a fresh `SourceMap`,
/// where the first file starts at position 1.
fn text_of<'s>(node: &impl Spanned, source: &'s str) -> &'s str {
    let span = node.span();
    let offset = |pos: BytePos| usize::try_from(pos.0.saturating_sub(1)).ok();
    offset(span.lo)
        .zip(offset(span.hi))
        .and_then(|(lo, hi)| source.get(lo..hi))
        .unwrap_or_default()
}

#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "type nodes sofi does not walk all become `Other`"
)]
fn tree(ty: &TsType, source: &str) -> Type {
    match ty {
        TsType::TsKeywordType(keyword) => match keyword.kind {
            TsKeywordTypeKind::TsStringKeyword => Type::String,
            TsKeywordTypeKind::TsNumberKeyword => Type::Number,
            TsKeywordTypeKind::TsBooleanKeyword => Type::Boolean,
            TsKeywordTypeKind::TsNullKeyword => Type::Null,
            TsKeywordTypeKind::TsUndefinedKeyword => Type::Undefined,
            _ => Type::Other(text_of(ty, source).to_owned()),
        },
        TsType::TsLitType(literal) => match &literal.lit {
            TsLit::Str(value) => {
                Type::StringLiteral(value.value.to_string_lossy().into_owned())
            }
            TsLit::Number(value) => Type::NumberLiteral(value.value),
            TsLit::Bool(value) => Type::BooleanLiteral(value.value),
            _ => Type::Other(text_of(ty, source).to_owned()),
        },
        TsType::TsUnionOrIntersectionType(TsUnionOrIntersectionType::TsUnionType(
            union,
        )) => Type::Union(
            union
                .types
                .iter()
                .map(|member| tree(member, source))
                .collect(),
        ),
        TsType::TsParenthesizedType(_) | TsType::TsTypeOperator(_)
            if !std::ptr::eq(unparen(ty), ty) =>
        {
            tree(unparen(ty), source)
        }
        TsType::TsArrayType(array) => {
            Type::Array(Box::new(tree(&array.elem_type, source)))
        }
        TsType::TsTupleType(tuple) => Type::Tuple(
            tuple
                .elem_types
                .iter()
                .map(|element| {
                    if element.label.is_some()
                        || matches!(
                            &*element.ty,
                            TsType::TsOptionalType(_) | TsType::TsRestType(_)
                        )
                    {
                        Type::Other(text_of(element, source).to_owned())
                    } else {
                        tree(&element.ty, source)
                    }
                })
                .collect(),
        ),
        TsType::TsTypeLit(_) => Type::Object(text_of(ty, source).to_owned()),
        TsType::TsFnOrConstructorType(TsFnOrConstructorType::TsFnType(_)) => {
            Type::Function(text_of(ty, source).to_owned())
        }
        TsType::TsTypeRef(reference) => {
            let arguments: Vec<Type> = type_arguments(reference)
                .into_iter()
                .map(|argument| tree(argument, source))
                .collect();
            match (&reference.type_name, arguments.as_slice()) {
                (TsEntityName::Ident(name), [_])
                    if name.sym == "Array" || name.sym == "ReadonlyArray" =>
                {
                    Type::Array(Box::new(
                        arguments.into_iter().next().unwrap_or(Type::Undefined),
                    ))
                }
                (TsEntityName::Ident(name), []) if name.sym == "String" => Type::String,
                (TsEntityName::Ident(name), []) if name.sym == "Number" => Type::Number,
                (TsEntityName::Ident(name), []) if name.sym == "Boolean" => {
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
        Presence,
        Shape,
        Type,
        parse_type,
        tree,
        with_type,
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
        with_type(text, tree).unwrap_or_else(|| Type::Other(String::new()))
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
            ("-2", Type::NumberLiteral(-2.0)),
            (
                "function | null",
                Type::Union(vec![
                    Type::Reference {
                        name: "function".to_owned(),
                        arguments: Vec::new(),
                    },
                    Type::Null,
                ]),
            ),
            (
                "function | 'function'",
                Type::Union(vec![
                    Type::Reference {
                        name: "function".to_owned(),
                        arguments: Vec::new(),
                    },
                    Type::StringLiteral("function".to_owned()),
                ]),
            ),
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

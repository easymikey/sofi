// style: legacy
//! Backend-neutral model of the elements in a manifest.

use crate::{manifest, tag::TagName};
mod attr_type;
mod lower;
mod type_text;

pub(crate) use lower::elements;
pub(crate) use type_text::{TypeLookup, parse_in};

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
    Mapped(JsonShape),
    /// DOM events and `CustomEvent<T>` with a `T` only JS has.
    JsOnly,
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
    pub kind: AttributeKind,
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
    pub ty: AttributeType,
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
pub struct AttributeType {
    pub kind: AttributeKind,
    pub presence: Presence,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AttributeKind {
    String,
    Number,
    Boolean,
    /// A union of literals and keywords, in source order.
    Union(Vec<UnionMember>),
    /// A union declared as a named type in the package; emitted once, under
    /// the name.
    Alias {
        name: String,
        members: Vec<UnionMember>,
    },
    /// Arrays, tuples and objects, rendered as JSON the way Lit's default
    /// converter reads `Array` and `Object` attributes.
    Json(JsonShape),
    /// A type that only exists in JS (DOM nodes, `Date`, functions, …);
    /// holds the original type text.
    JsOnly(String),
    /// Anything sofi does not model; holds the original type text.
    Unknown(String),
}

/// The type of a JSON-rendered value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JsonShape {
    String,
    Number,
    Boolean,
    /// Literals and keywords; `name` when declared as a named type.
    Union {
        name: Option<String>,
        members: Vec<UnionMember>,
    },
    Array(Box<JsonShape>),
    /// Elements; optional ones only after the required ones.
    Tuple(Vec<(JsonShape, Presence)>),
    /// `[A, ...B[]]`, written spread out.
    Rest {
        first: Box<JsonShape>,
        rest: Box<JsonShape>,
    },
    /// Object type; `name` when declared as a named type.
    Object {
        name: Option<String>,
        fields: Vec<Field>,
        /// Function members left out: they only exist in JS.
        dropped: Vec<String>,
    },
    /// `Record<K, V>` and index signatures, keys rendered as strings.
    Map(Box<JsonShape>),
    /// `T | T[]`.
    OneOrMany(Box<JsonShape>),
}

/// One member of a [`JsonShape::Object`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Field {
    pub name: String,
    pub shape: JsonShape,
    pub presence: Presence,
}

/// One member of a [`AttributeKind::Union`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UnionMember {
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

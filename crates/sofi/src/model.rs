//! Backend-neutral model of the elements in a manifest.

use sofi_types::element::TagName;

use crate::manifest::Deprecated;
mod attribute_type;
mod from_manifest;
mod specifier;
mod typescript;

pub(crate) use from_manifest::elements;
pub(crate) use specifier::with_specifiers;
pub(crate) use typescript::{
    NullishExpansion, TypeLookup, nullish_expansion, parse_in, parse_module, text_of,
};

/// One custom element, with the names it exposes to markup and CSS.
#[derive(Debug)]
pub(crate) struct Element {
    /// The tag, renamed when `rename` says so.
    pub(crate) tag: TagName,
    /// The manifest's tag, which Rust names derive from; `tag` may be
    /// renamed.
    pub(crate) manifest_tag: TagName,
    /// The first line of the description.
    pub(crate) summary: Option<String>,
    /// The full description.
    pub(crate) description: Option<String>,
    /// The manifest's deprecation, when it has one.
    pub(crate) deprecated: Option<Deprecated>,
    /// Public instance methods, own and inherited.
    pub(crate) methods: Vec<Named>,
    /// Own and inherited attributes.
    pub(crate) attributes: Vec<Attribute>,
    /// Own and inherited JS fields without an attribute.
    pub(crate) properties: Vec<Property>,
    /// Public JS fields already represented by HTML attributes in the props API.
    pub(crate) reflected_properties: Vec<Property>,
    /// Own and inherited events.
    pub(crate) events: Vec<Event>,
    /// Own and inherited slots.
    pub(crate) slots: Vec<Slot>,
    /// Own and inherited: slots (`""` is the default one), CSS parts, CSS
    /// custom properties and custom states.
    pub(crate) style: Style,
    /// The module that defines the tag: its `custom-element-definition`
    /// export, else the declaring module; a specifier once the package's
    /// `package.json` is known.
    pub(crate) module: Module,
    /// Tags the element renders internally, best effort.
    pub(crate) dependencies: Vec<TagName>,
}

impl Element {
    /// All public JS fields, with existing property getter names allocated first.
    pub(crate) fn js_fields(&self) -> impl Iterator<Item = &Property> {
        self.properties.iter().chain(&self.reflected_properties)
    }

    /// The named slots with their descriptions, in manifest order.
    pub(crate) fn named_slots(&self) -> impl Iterator<Item = (&str, Option<&str>)> {
        self.slots.iter().filter_map(|slot| match slot {
            Slot::Named { name, description } => Some((name.as_str(), description.as_deref())),
            Slot::Default => None,
        })
    }
}

/// The path of a module as the manifest gives it, such as
/// `./components/button.js`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ModulePath(String);

/// What a page imports to load a module: the package name and a path under
/// it, such as `@acme/ui/components/button.js`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ModuleSpecifier(String);

/// The module that defines a tag, named as the manifest or as a page does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Module {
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
    pub(crate) fn as_str(&self) -> &str {
        match self {
            Self::Path(ModulePath(text)) | Self::Specifier(ModuleSpecifier(text)) => text,
        }
    }
}

/// Names an element exposes to markup and CSS, own and inherited.
#[derive(Debug, Default)]
pub(crate) struct Style {
    /// Slot names, `""` for the default one.
    pub(crate) slots: Vec<Named>,
    /// CSS parts.
    pub(crate) parts: Vec<Named>,
    /// CSS custom properties.
    pub(crate) css_properties: Vec<CssProperty>,
    /// Custom states.
    pub(crate) states: Vec<Named>,
}

/// A name and the first line of its description, empty when absent.
#[derive(Debug)]
pub(crate) struct Named {
    /// The name as the manifest has it.
    pub(crate) name: String,
    /// The first line of the description, empty when absent.
    pub(crate) description: String,
    /// The manifest's deprecation, when it has one.
    pub(crate) deprecated: Option<Deprecated>,
}

/// A CSS custom property of an element.
#[derive(Debug)]
pub(crate) struct CssProperty {
    /// The property name, with its leading `--`.
    pub(crate) name: String,
    /// The first line of the description, empty when absent.
    pub(crate) description: String,
    /// The CSS syntax, such as `<length>`.
    pub(crate) syntax: Option<String>,
    /// The default value as CSS text.
    pub(crate) default: Option<String>,
}

/// An event the element fires, own or inherited.
#[derive(Debug)]
pub(crate) struct Event {
    /// The event name.
    pub(crate) name: String,
    /// The TS type text as the manifest has it, empty when absent.
    pub(crate) text: String,
    /// The description, when the manifest has one.
    pub(crate) description: Option<String>,
    /// What `detail` carries.
    pub(crate) detail: Detail,
}

/// What an event carries in `detail`.
#[derive(Debug)]
pub(crate) enum Detail {
    /// `CustomEvent<T>` with a `T` sofi models.
    Mapped(JsonShape),
    /// DOM events and `CustomEvent<T>` with a `T` only JS has.
    JsOnly,
    /// No type in the manifest.
    None,
}

/// A public instance field of the JavaScript element.
#[derive(Debug)]
pub(crate) struct Property {
    /// The field name.
    pub(crate) name: String,
    /// The TS type text as the manifest has it, empty when absent.
    pub(crate) text: String,
    /// The type, as for an attribute.
    pub(crate) kind: AttributeKind,
    /// The nullish values the declared type permits.
    pub(crate) nullish: Nullish,
    /// The full set of valid values when the declared or resolved type is exclusively nullish.
    pub(crate) only_nullish: Option<Nullish>,
    /// Whether an untyped JavaScript getter must reject both nullish values.
    pub(crate) required_value: bool,
    /// Whether the field can be written.
    pub(crate) access: Access,
}

/// Whether a property can be written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Access {
    /// Readable and writable.
    ReadWrite,
    /// Readable only.
    ReadOnly,
}

/// An HTML attribute of an element.
#[derive(Debug)]
pub(crate) struct Attribute {
    /// The attribute name.
    pub(crate) name: String,
    /// The description, when the manifest has one.
    pub(crate) description: Option<String>,
    /// The type and whether it may be absent.
    pub(crate) ty: AttributeType,
    /// Host-type members of the union dropped for server render, as TS text.
    pub(crate) dropped: Option<String>,
    /// The manifest default as JS text; `None` for `undefined`/`null`.
    pub(crate) default: Option<String>,
    /// The manifest's deprecation, when it has one.
    pub(crate) deprecated: Option<Deprecated>,
}

/// Whether the attribute may be absent (`| undefined` or `| null` in the type).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Presence {
    /// Always present.
    Required,
    /// May be absent.
    Optional,
}

/// The empty JavaScript values in a TypeScript union.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Nullish {
    Neither,
    Null,
    Undefined,
    Both,
}

impl Nullish {
    fn union(self, other: Self) -> Self {
        match (self, other) {
            (Self::Neither, value) | (value, Self::Neither) => value,
            (Self::Null, Self::Null) => Self::Null,
            (Self::Undefined, Self::Undefined) => Self::Undefined,
            _ => Self::Both,
        }
    }
}

/// The type of an attribute and whether it may be absent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AttributeType {
    /// The type.
    pub(crate) kind: AttributeKind,
    /// The nullish values the type permits.
    pub(crate) nullish: Nullish,
}

/// The type of an attribute or property.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AttributeKind {
    /// `string`.
    String,
    /// `number`.
    Number,
    /// `boolean`.
    Boolean,
    /// A union of literals and keywords, in source order.
    Union(Vec<UnionMember>),
    /// A union declared as a named type in the package; emitted once, under
    /// the name.
    Alias {
        /// The type's name.
        name: String,
        /// The members, in source order.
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

/// How an attribute value is written into markup; every backend writes the
/// same kinds the same way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Written<'a> {
    /// Present or absent, no value (`boolean`).
    Flag,
    /// The text as it is (`string`, JS-only and unmodelled types).
    Text,
    /// A JS number.
    Number,
    /// JSON text of this shape.
    Json(&'a JsonShape),
    /// A union of literals only: the variant's name as text.
    Literals,
    /// A union that also takes `string`, `number` or `boolean`: displayed.
    Open,
}

impl AttributeKind {
    /// How a value of this type is written as an attribute.
    #[must_use]
    pub(crate) fn written(&self) -> Written<'_> {
        match self {
            Self::Boolean => Written::Flag,
            Self::String | Self::JsOnly(_) | Self::Unknown(_) => Written::Text,
            Self::Number => Written::Number,
            Self::Json(shape) => Written::Json(shape),
            Self::Union(members) | Self::Alias { members, .. } => UnionMember::written(members),
        }
    }

    /// The JSON shape of this type; a bare `Union` is named `name`.
    pub(crate) fn into_shape(self, bare: Option<String>) -> Option<JsonShape> {
        match self {
            Self::String => Some(JsonShape::String),
            Self::Number => Some(JsonShape::Number),
            Self::Boolean => Some(JsonShape::Boolean),
            Self::Union(members) => Some(JsonShape::Union { name: bare, members }),
            Self::Alias { name, members } => Some(JsonShape::Union { name: Some(name), members }),
            Self::Json(shape) => Some(shape),
            Self::JsOnly(_) | Self::Unknown(_) => None,
        }
    }

    /// Whether the type could not be modelled.
    pub(crate) fn is_unknown(&self) -> bool {
        matches!(self, Self::Unknown(_))
    }

    /// The original type text when the type could not be modelled.
    pub(crate) fn unmodelled(&self) -> Option<&str> {
        match self {
            Self::Unknown(text) => Some(text),
            Self::String
            | Self::Number
            | Self::Boolean
            | Self::Union(_)
            | Self::Alias { .. }
            | Self::Json(_)
            | Self::JsOnly(_) => None,
        }
    }

    /// The members of a union, declared or not; `None` for any other type.
    pub(crate) fn union_members(&self) -> Option<&[UnionMember]> {
        match self {
            Self::Union(members) | Self::Alias { members, .. } => Some(members),
            Self::String
            | Self::Number
            | Self::Boolean
            | Self::Json(_)
            | Self::JsOnly(_)
            | Self::Unknown(_) => None,
        }
    }
}

/// The type of a JSON-rendered value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum JsonShape {
    /// `string`.
    String,
    /// `number`.
    Number,
    /// `boolean`.
    Boolean,
    /// Literals and keywords; `name` when declared as a named type.
    Union {
        /// The type's name, when declared.
        name: Option<String>,
        /// The members, in source order.
        members: Vec<UnionMember>,
    },
    /// `T[]`.
    Array(Box<JsonShape>),
    /// Elements; optional ones only after the required ones.
    Tuple(Vec<(JsonShape, Presence)>),
    /// `[A, ...B[]]`, written spread out.
    Rest {
        /// The leading elements.
        first: Box<JsonShape>,
        /// The element type of the spread tail.
        rest: Box<JsonShape>,
    },
    /// Object type; `name` when declared as a named type.
    Object {
        /// The type's name, when declared.
        name: Option<String>,
        /// The data members.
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
pub(crate) struct Field {
    /// The member name.
    pub(crate) name: String,
    /// The member type.
    pub(crate) shape: JsonShape,
    /// Whether the member may be absent.
    pub(crate) presence: Presence,
}

/// One member of a [`AttributeKind::Union`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum UnionMember {
    /// String literal, and the TS enum member name when it has one.
    StringLiteral {
        /// The literal's text.
        value: String,
        /// The TS enum member name, when it has one.
        label: Option<String>,
    },
    /// Number literal: its text, integers without `.0`, and the TS enum
    /// member name when it has one.
    NumberLiteral {
        /// The literal's text.
        text: String,
        /// The TS enum member name, when it has one.
        label: Option<String>,
    },
    /// `string`.
    String,
    /// `number`.
    Number,
    /// `boolean`.
    Boolean,
}

impl UnionMember {
    /// How a union of these members is written: displayed when any member is
    /// a keyword (`string`, `number`, `boolean`), else by variant name.
    fn written(members: &[Self]) -> Written<'static> {
        members
            .iter()
            .find(|member| member.literal_text().is_none())
            .map(|_| Written::Open)
            .unwrap_or(Written::Literals)
    }

    /// The text of a string or number literal, unquoted; `None` for a
    /// keyword.
    pub(crate) fn literal_text(&self) -> Option<&str> {
        match self {
            Self::StringLiteral { value, .. } => Some(value),
            Self::NumberLiteral { text, .. } => Some(text),
            Self::String | Self::Number | Self::Boolean => None,
        }
    }
}

/// A slot of an element.
#[derive(Debug)]
pub(crate) enum Slot {
    /// The unnamed slot.
    Default,
    /// A slot with a name.
    Named {
        /// The slot name.
        name: String,
        /// The description, when the manifest has one.
        description: Option<String>,
    },
}

#[cfg(test)]
mod tests {
    use super::{AttributeKind, UnionMember, Written};

    #[test]
    fn flags_and_unknown_types_write_as_flag_and_text() {
        assert_eq!(AttributeKind::Boolean.written(), Written::Flag);
        assert_eq!(AttributeKind::Unknown("Foo".to_owned()).written(), Written::Text);
    }

    #[test]
    fn a_keyword_makes_a_union_open() {
        let literals = AttributeKind::Union(vec![UnionMember::StringLiteral {
            value: "a".to_owned(),
            label: None,
        }]);
        assert_eq!(literals.written(), Written::Literals);
        assert_eq!(AttributeKind::Union(vec![UnionMember::String]).written(), Written::Open);
    }
}

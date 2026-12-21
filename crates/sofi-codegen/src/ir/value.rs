//! Describes resolved values without any dependence on TypeScript syntax trees.

/// Specifies whether an object field or tuple element may be absent.
///
/// # Examples
///
/// ```
/// use sofi_codegen::ir::{JsonShape, Presence};
/// let pair = JsonShape::Tuple(vec![
///     (JsonShape::Number, Presence::Required),
///     (JsonShape::Number, Presence::Optional),
/// ]);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Presence {
    /// Always present.
    Required,
    /// May be absent.
    Optional,
}

/// Records which empty JavaScript values a type admits.
///
/// # Examples
///
/// ```
/// use sofi_codegen::ir::{Nullish, ValueKind, ValueType};
/// let nullable_text = ValueType { kind: ValueKind::String, nullish: Nullish::Null };
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Nullish {
    /// No empty values.
    Neither,
    /// `null`, but not `undefined`.
    Null,
    /// `undefined`, but not `null`.
    Undefined,
    /// Either `null` or `undefined`.
    Both,
}

impl Nullish {
    /// Combines the empty values allowed by two types.
    ///
    /// # Examples
    ///
    /// ```
    /// use sofi_codegen::ir::Nullish;
    /// assert_eq!(Nullish::Null.union(Nullish::Undefined), Nullish::Both);
    /// ```
    #[must_use]
    pub fn union(self, other: Self) -> Self {
        match (self, other) {
            (Self::Neither, value) | (value, Self::Neither) => value,
            (Self::Null, Self::Null) => Self::Null,
            (Self::Undefined, Self::Undefined) => Self::Undefined,
            (Self::Both, _)
            | (_, Self::Both)
            | (Self::Null, Self::Undefined)
            | (Self::Undefined, Self::Null) => Self::Both,
        }
    }
}

/// Pairs a non-nullish value kind with the empty values it permits.
///
/// # Examples
///
/// ```
/// use sofi_codegen::ir::{Nullish, ValueKind, ValueType};
/// let count = ValueType { kind: ValueKind::Number, nullish: Nullish::Neither };
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValueType {
    /// The type.
    pub kind: ValueKind,
    /// The nullish values the type permits.
    pub nullish: Nullish,
}

/// Selects a client representation for a value available only in JavaScript.
///
/// # Examples
///
/// ```
/// use sofi_codegen::ir::{HostKind, HostValue};
/// let node = HostValue { kind: HostKind::Element, text: "HTMLElement".into() };
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostKind {
    /// A DOM element.
    Element,
    /// A JavaScript `Date`.
    Date,
    /// A JavaScript function.
    Function,
    /// A value without a more specific client representation.
    Opaque,
}

/// Retains the TypeScript spelling of a host type for diagnostics.
///
/// # Examples
///
/// ```
/// use sofi_codegen::ir::{HostKind, HostValue, ValueKind};
/// let date = ValueKind::JsOnly(HostValue { kind: HostKind::Date, text: "Date".into() });
/// assert_eq!(date.into_shape(None), None);
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostValue {
    /// The client representation.
    pub kind: HostKind,
    /// The original TypeScript text.
    pub text: String,
}

/// Describes the non-nullish part of a [`ValueType`].
///
/// # Examples
///
/// ```
/// use sofi_codegen::ir::{JsonShape, ValueKind};
/// let numbers = ValueKind::Json(JsonShape::Array(Box::new(JsonShape::Number)));
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ValueKind {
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
    JsOnly(HostValue),
    /// Anything sofi does not model; holds the original type text.
    Unknown(String),
}

/// Selects the attribute encoding shared by all renderers.
///
/// # Examples
///
/// ```
/// use sofi_codegen::ir::{AttributeFormat, ValueKind};
/// assert_eq!(ValueKind::Boolean.markup_format(), AttributeFormat::Flag);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttributeFormat<'a> {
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

impl ValueKind {
    /// Returns the attribute encoding, including the shape for JSON values.
    ///
    /// # Examples
    ///
    /// ```
    /// use sofi_codegen::ir::{AttributeFormat, JsonShape, ValueKind};
    /// let shape = JsonShape::Array(Box::new(JsonShape::String));
    /// assert_eq!(ValueKind::Json(shape.clone()).markup_format(), AttributeFormat::Json(&shape));
    /// ```
    #[must_use]
    pub fn markup_format(&self) -> AttributeFormat<'_> {
        match self {
            Self::Boolean => AttributeFormat::Flag,
            Self::String | Self::JsOnly(_) | Self::Unknown(_) => AttributeFormat::Text,
            Self::Number => AttributeFormat::Number,
            Self::Json(shape) => AttributeFormat::Json(shape),
            Self::Union(members) | Self::Alias { members, .. } => UnionMember::format(members),
        }
    }

    /// Converts the type to a JSON shape, assigning `bare` to anonymous unions.
    /// Host and unknown types have no JSON shape.
    ///
    /// # Examples
    ///
    /// ```
    /// use sofi_codegen::ir::{JsonShape, ValueKind};
    /// assert_eq!(ValueKind::Boolean.into_shape(None), Some(JsonShape::Boolean));
    /// assert_eq!(ValueKind::Unknown("T".into()).into_shape(None), None);
    /// ```
    #[must_use]
    pub fn into_shape(self, bare: Option<String>) -> Option<JsonShape> {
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

    /// Reports whether no representation was found, even for JavaScript.
    ///
    /// # Examples
    ///
    /// ```
    /// use sofi_codegen::ir::ValueKind;
    /// assert!(ValueKind::Unknown("MissingAlias".into()).is_unknown());
    /// ```
    #[must_use]
    pub fn is_unknown(&self) -> bool {
        matches!(self, Self::Unknown(_))
    }

    /// Borrows the original type text for an unsupported value.
    ///
    /// # Examples
    ///
    /// ```
    /// use sofi_codegen::ir::ValueKind;
    /// let ty = ValueKind::Unknown("MissingAlias".into());
    /// assert_eq!(ty.unmodelled(), Some("MissingAlias"));
    /// ```
    #[must_use]
    pub fn unmodelled(&self) -> Option<&str> {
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

    /// Borrows the members of anonymous and named unions in source order.
    ///
    /// # Examples
    ///
    /// ```
    /// use sofi_codegen::ir::{UnionMember, ValueKind};
    /// let members = [UnionMember::String, UnionMember::Number];
    /// let ty = ValueKind::Alias { name: "Id".into(), members: members.to_vec() };
    /// assert_eq!(ty.union_members(), Some(members.as_slice()));
    /// ```
    #[must_use]
    pub fn union_members(&self) -> Option<&[UnionMember]> {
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

/// Describes the structure of a value that can cross the JSON boundary.
///
/// # Examples
///
/// ```
/// use sofi_codegen::ir::JsonShape;
/// let scores = JsonShape::Map(Box::new(JsonShape::Number));
/// ```
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum JsonShape {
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

/// Describes a data member of a [`JsonShape::Object`].
///
/// # Examples
///
/// ```
/// use sofi_codegen::ir::{Field, JsonShape, Presence};
/// let label = Field {
///     name: "label".into(), shape: JsonShape::String, presence: Presence::Optional,
/// };
/// ```
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Field {
    /// The member name.
    pub name: String,
    /// The member type.
    pub shape: JsonShape,
    /// Whether the member may be absent.
    pub presence: Presence,
}

/// Represents one literal or keyword in a [`ValueKind::Union`].
///
/// # Examples
///
/// ```
/// use sofi_codegen::ir::UnionMember;
/// let small = UnionMember::StringLiteral { value: "sm".into(), label: Some("Small".into()) };
/// assert_eq!(small.literal_text(), Some("sm"));
/// ```
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum UnionMember {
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
    fn format(members: &[Self]) -> AttributeFormat<'static> {
        members
            .iter()
            .find(|member| member.literal_text().is_none())
            .map(|_| AttributeFormat::Open)
            .unwrap_or(AttributeFormat::Literals)
    }

    /// Borrows unquoted string or number text, returning `None` for a keyword.
    ///
    /// # Examples
    ///
    /// ```
    /// use sofi_codegen::ir::UnionMember;
    /// let one = UnionMember::NumberLiteral { text: "1".into(), label: None };
    /// assert_eq!(one.literal_text(), Some("1"));
    /// assert_eq!(UnionMember::Number.literal_text(), None);
    /// ```
    #[must_use]
    pub fn literal_text(&self) -> Option<&str> {
        match self {
            Self::StringLiteral { value, .. } => Some(value),
            Self::NumberLiteral { text, .. } => Some(text),
            Self::String | Self::Number | Self::Boolean => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::ir::value::{AttributeFormat, UnionMember, ValueKind};

    #[test]
    fn flags_and_unknown_types_write_as_flag_and_text() {
        assert_eq!(ValueKind::Boolean.markup_format(), AttributeFormat::Flag);
        assert_eq!(ValueKind::Unknown("Foo".to_owned()).markup_format(), AttributeFormat::Text);
    }

    #[test]
    fn a_keyword_makes_a_union_open() {
        let literals = ValueKind::Union(vec![UnionMember::StringLiteral {
            value: "a".to_owned(),
            label: None,
        }]);
        assert_eq!(literals.markup_format(), AttributeFormat::Literals);
        assert_eq!(
            ValueKind::Union(vec![UnionMember::String]).markup_format(),
            AttributeFormat::Open
        );
    }
}

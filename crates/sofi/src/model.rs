//! Backend-neutral model of the elements in a manifest.

use core::{borrow::Borrow, fmt, ops::Deref, str::FromStr};

use sofi_types::element::{TagName, is_attribute_name};

use crate::manifest::Deprecated;

/// A validated HTML attribute or slot name: non-empty, no whitespace or control
/// character, and none of `"'<>/={}` (so markup and macro literals stay safe).
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct MarkupName(Box<str>);

/// The name cannot appear unescaped as an HTML attribute or slot name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct InvalidMarkupName;

impl MarkupName {
    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

impl FromStr for MarkupName {
    type Err = InvalidMarkupName;

    fn from_str(name: &str) -> Result<Self, Self::Err> {
        let valid = is_attribute_name(name) && !name.contains(['{', '}']);
        valid.then(|| Self(name.into())).ok_or(InvalidMarkupName)
    }
}

impl fmt::Debug for MarkupName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.0, f)
    }
}

impl fmt::Display for MarkupName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl AsRef<str> for MarkupName {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl Borrow<str> for MarkupName {
    fn borrow(&self) -> &str {
        &self.0
    }
}

impl Deref for MarkupName {
    type Target = str;

    fn deref(&self) -> &str {
        &self.0
    }
}

impl PartialEq<str> for MarkupName {
    fn eq(&self, other: &str) -> bool {
        &*self.0 == other
    }
}

impl PartialEq<&str> for MarkupName {
    fn eq(&self, other: &&str) -> bool {
        &*self.0 == *other
    }
}

impl quote::ToTokens for MarkupName {
    fn to_tokens(&self, tokens: &mut proc_macro2::TokenStream) {
        self.0.to_tokens(tokens);
    }
}
mod eval;
mod from_manifest;
mod specifier;
mod typescript;
mod value_type;

#[cfg(test)]
pub(crate) use eval::{lookup_analysis_in, lookup_resolved};
pub(crate) use from_manifest::elements;
pub(crate) use specifier::with_specifiers;
pub(crate) use typescript::TypeAnalysis;
#[cfg(test)]
pub(crate) use typescript::{TypeLookup, parse_in};

/// One custom element, with the names it exposes to markup and CSS.
#[derive(Debug, Clone, PartialEq, Eq)]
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
    pub(crate) dependency_tags: Vec<TagName>,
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

/// Join-semilattice summarizing whether a TypeScript type can yield concrete
/// non-nullish values, unresolved references, or opaque/`any`/`unknown` values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TypeCertainty {
    pub(crate) has_concrete: bool,
    pub(crate) has_unresolved: bool,
    pub(crate) has_opaque_or_any: bool,
}

impl TypeCertainty {
    pub(crate) const NULLISH: Self =
        Self { has_concrete: false, has_unresolved: false, has_opaque_or_any: false };
    pub(crate) const CONCRETE: Self =
        Self { has_concrete: true, has_unresolved: false, has_opaque_or_any: false };
    pub(crate) const UNRESOLVED: Self =
        Self { has_concrete: false, has_unresolved: true, has_opaque_or_any: false };
    pub(crate) const OPAQUE_OR_ANY: Self =
        Self { has_concrete: false, has_unresolved: false, has_opaque_or_any: true };

    #[cfg(test)]
    #[must_use]
    pub(crate) const fn join(self, other: Self) -> Self {
        Self {
            has_concrete: self.has_concrete || other.has_concrete,
            has_unresolved: self.has_unresolved || other.has_unresolved,
            has_opaque_or_any: self.has_opaque_or_any || other.has_opaque_or_any,
        }
    }

    #[must_use]
    pub(crate) const fn is_only_nullish(self) -> bool {
        !self.has_concrete && !self.has_unresolved && !self.has_opaque_or_any
    }

    #[must_use]
    pub(crate) const fn permits_fallback(self) -> bool {
        !self.has_concrete && !self.has_opaque_or_any
    }

    #[must_use]
    pub(crate) const fn is_strictly_concrete(self) -> bool {
        self.has_concrete && !self.has_unresolved && !self.has_opaque_or_any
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
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct Style {
    /// Slot names, `""` for the default one.
    pub(crate) slots: Vec<Named>,
    /// CSS parts.
    pub(crate) parts: Vec<Named>,
    /// CSS custom properties.
    pub(crate) css_custom_properties: Vec<CssCustomProperty>,
    /// Custom states.
    pub(crate) states: Vec<Named>,
}

/// A name and the first line of its description, empty when absent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Named {
    /// The name as the manifest has it.
    pub(crate) name: String,
    /// The first line of the description, empty when absent.
    pub(crate) description: String,
    /// The manifest's deprecation, when it has one.
    pub(crate) deprecated: Option<Deprecated>,
}

/// A CSS custom property of an element.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CssCustomProperty {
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
#[derive(Debug, Clone, PartialEq, Eq)]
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
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Detail {
    /// `CustomEvent<T>` with a `T` sofi models.
    Mapped(JsonShape),
    /// DOM events and `CustomEvent<T>` with a `T` only JS has.
    JsOnly,
    /// No type in the manifest.
    None,
}

/// Whether a JS field has only a property or also reflects an HTML attribute.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AttributeReflection {
    /// Field exists only as a JavaScript property.
    PropertyOnly,
    /// Field also reflects an HTML attribute.
    ReflectedAttribute,
}

/// Orthogonal semantic type of a JS property, eliminating sentinel strings
/// and contradictory nullish/required combinations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum JsPropertyType {
    /// A modelled non-nullish value type (`String`, `Number`, `Boolean`, `Union`, `Alias`, `Json`).
    Modelled(ValueType),
    /// A JS-only host type (`Element`, `Date`, `Function`, `Opaque`).
    JsOnly { host: HostValue, nullish: Nullish, required_value: bool },
    /// Exclusively `null` and/or `undefined`, optionally retaining a fallback type for storage.
    OnlyNullish { allowed: Nullish, fallback: Option<Box<ValueType>> },
    /// An unmodelled non-empty type.
    Unmodelled { text: String, nullish: Nullish, required_value: bool },
    /// Property had no declared type in the manifest.
    Untyped,
}

/// A public instance field of the JavaScript element.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Property {
    /// The field name.
    pub(crate) name: String,
    /// The TS type text as the manifest has it, empty when absent.
    pub(crate) text: String,
    /// Orthogonal semantic type of this property.
    pub(crate) ty: JsPropertyType,
    /// Whether the field is JS-only or also reflects an HTML attribute.
    pub(crate) exposure: AttributeReflection,
    /// Whether the field can be written.
    pub(crate) access: Access,
}

impl Property {
    /// Builds a property from its orthogonal [`JsPropertyType`].
    pub(crate) fn new(
        name: String,
        text: String,
        meta: (AttributeReflection, Access),
        ty: JsPropertyType,
    ) -> Self {
        let (exposure, access) = meta;
        Self { name, text, ty, exposure, access }
    }

    /// The effective optionality of this property in Rust.
    #[cfg(any(test, feature = "tooling"))]
    pub(crate) fn is_optional(&self) -> bool {
        ty_is_optional(&self.ty)
    }

    /// The effective write access of this JS field (reflected attributes are read-only in props API).
    #[cfg(any(test, feature = "tooling"))]
    pub(crate) fn effective_access(&self) -> Access {
        match self.exposure {
            AttributeReflection::PropertyOnly => self.access,
            AttributeReflection::ReflectedAttribute => Access::ReadOnly,
        }
    }
}

#[cfg(any(test, feature = "tooling"))]
fn ty_is_optional(ty: &JsPropertyType) -> bool {
    match ty {
        JsPropertyType::Modelled(vt) => vt.nullish != Nullish::Neither,
        JsPropertyType::JsOnly { nullish, .. } | JsPropertyType::Unmodelled { nullish, .. } => {
            *nullish != Nullish::Neither
        }
        JsPropertyType::OnlyNullish { .. } => true,
        JsPropertyType::Untyped => false,
    }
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
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Attribute {
    /// The attribute name.
    pub(crate) name: MarkupName,
    /// The description, when the manifest has one.
    pub(crate) description: Option<String>,
    /// The type and whether it may be absent.
    pub(crate) ty: ValueType,
    /// Host-type members of the union dropped for server render, as TS text.
    pub(crate) dropped: Option<String>,
    /// The manifest default as JS text; `None` for `undefined`/`null`.
    pub(crate) default: Option<String>,
    /// The manifest's deprecation, when it has one.
    pub(crate) deprecated: Option<Deprecated>,
}

/// Whether the attribute may be absent (`| undefined` or `| null` in the type).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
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
    pub(crate) fn union(self, other: Self) -> Self {
        match (self, other) {
            (Self::Neither, value) | (value, Self::Neither) => value,
            (Self::Null, Self::Null) => Self::Null,
            (Self::Undefined, Self::Undefined) => Self::Undefined,
            _ => Self::Both,
        }
    }
}

/// A modelled value type and the nullish values it permits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ValueType {
    /// The type.
    pub(crate) kind: ValueKind,
    /// The nullish values the type permits.
    pub(crate) nullish: Nullish,
}

/// Which client type can represent the whole non-nullish host value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HostKind {
    Element,
    Date,
    Function,
    Opaque,
}

/// The host type and its TypeScript spelling for diagnostics.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct HostValue {
    pub(crate) kind: HostKind,
    pub(crate) text: String,
}

/// The non-nullish kind of a modelled value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ValueKind {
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

/// How an attribute value is written into markup; every backend writes the
/// same kinds the same way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AttributeFormat<'a> {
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
    /// How a value of this type is written as an attribute.
    #[must_use]
    pub(crate) fn markup_format(&self) -> AttributeFormat<'_> {
        match self {
            Self::Boolean => AttributeFormat::Flag,
            Self::String | Self::JsOnly(_) | Self::Unknown(_) => AttributeFormat::Text,
            Self::Number => AttributeFormat::Number,
            Self::Json(shape) => AttributeFormat::Json(shape),
            Self::Union(members) | Self::Alias { members, .. } => UnionMember::format(members),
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
    #[cfg(feature = "tooling")]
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
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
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
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Field {
    /// The member name.
    pub(crate) name: String,
    /// The member type.
    pub(crate) shape: JsonShape,
    /// Whether the member may be absent.
    pub(crate) presence: Presence,
}

/// One member of a [`ValueKind::Union`].
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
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
    fn format(members: &[Self]) -> AttributeFormat<'static> {
        members
            .iter()
            .find(|member| member.literal_text().is_none())
            .map(|_| AttributeFormat::Open)
            .unwrap_or(AttributeFormat::Literals)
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

/// Canonical identity key of a slot (`Default` vs `Named`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum SlotKey<'a> {
    Default,
    Named(&'a str),
}

/// A slot of an element.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Slot {
    /// The unnamed slot.
    Default,
    /// A slot with a name.
    Named {
        /// The slot name.
        name: MarkupName,
        /// The description, when the manifest has one.
        description: Option<String>,
    },
}

impl Slot {
    /// The canonical identity key of this slot.
    #[cfg(any(test, feature = "tooling"))]
    pub(crate) fn key(&self) -> SlotKey<'_> {
        match self {
            Self::Default => SlotKey::Default,
            Self::Named { name, .. } => SlotKey::Named(name.as_str()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{AttributeFormat, UnionMember, ValueKind};

    #[rstest::rstest]
    #[case::opening_brace("data-{")]
    #[case::closing_brace("data-}")]
    fn manifest_names_reject_macro_delimiters(#[case] name: &str) {
        assert_eq!(name.parse::<super::MarkupName>(), Err(super::InvalidMarkupName));
    }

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

    #[rstest::rstest]
    #[case::nullish(crate::model::TypeCertainty::NULLISH, true, true, false)]
    #[case::concrete(crate::model::TypeCertainty::CONCRETE, false, false, true)]
    #[case::unresolved(crate::model::TypeCertainty::UNRESOLVED, false, true, false)]
    #[case::opaque(crate::model::TypeCertainty::OPAQUE_OR_ANY, false, false, false)]
    #[case::concrete_unresolved(
        crate::model::TypeCertainty::CONCRETE.join(crate::model::TypeCertainty::UNRESOLVED),
        false,
        false,
        false,
    )]
    fn type_certainty_predicates_and_identity(
        #[case] lattice: super::TypeCertainty,
        #[case] only_nullish: bool,
        #[case] permits_fallback: bool,
        #[case] strictly_concrete: bool,
    ) {
        assert_eq!(lattice.is_only_nullish(), only_nullish);
        assert_eq!(lattice.permits_fallback(), permits_fallback);
        assert_eq!(lattice.is_strictly_concrete(), strictly_concrete);
        assert_eq!(super::TypeCertainty::NULLISH.join(lattice), lattice);
        assert_eq!(lattice.join(super::TypeCertainty::NULLISH), lattice);
        assert_eq!(lattice.join(lattice), lattice);
    }

    fn pair_laws(
        basis: &[super::TypeCertainty],
        a: super::TypeCertainty,
        b: super::TypeCertainty,
    ) -> bool {
        a.join(b) == b.join(a) && basis.iter().all(|&c| a.join(b).join(c) == a.join(b.join(c)))
    }

    #[test]
    fn type_certainty_join_is_commutative_and_associative() {
        let basis = [
            super::TypeCertainty::NULLISH,
            super::TypeCertainty::CONCRETE,
            super::TypeCertainty::UNRESOLVED,
            super::TypeCertainty::OPAQUE_OR_ANY,
            super::TypeCertainty::CONCRETE.join(super::TypeCertainty::UNRESOLVED),
        ];
        assert!(basis.iter().all(|&a| basis.iter().all(|&b| pair_laws(&basis, a, b))));
    }

    #[test]
    fn property_access_and_slot_key_invariants() {
        let reflected = super::Property::new(
            "label".to_owned(),
            "string | null".to_owned(),
            (super::AttributeReflection::ReflectedAttribute, super::Access::ReadWrite),
            super::JsPropertyType::Modelled(super::ValueType {
                kind: ValueKind::String,
                nullish: super::Nullish::Null,
            }),
        );
        assert_eq!(reflected.effective_access(), super::Access::ReadOnly);
        assert!(reflected.is_optional());

        let js = super::Property::new(
            "handler".to_owned(),
            "Function".to_owned(),
            (super::AttributeReflection::PropertyOnly, super::Access::ReadWrite),
            super::JsPropertyType::JsOnly {
                host: super::HostValue {
                    kind: super::HostKind::Function,
                    text: "Function".to_owned(),
                },
                nullish: super::Nullish::Neither,
                required_value: true,
            },
        );
        assert_eq!(js.effective_access(), super::Access::ReadWrite);
        assert!(!js.is_optional());
        assert!(matches!(js.ty, super::JsPropertyType::JsOnly { required_value: true, .. }));
        assert!(
            super::Slot::Default.key()
                < super::Slot::Named { name: "a".parse().unwrap(), description: None }.key()
        );
    }
}

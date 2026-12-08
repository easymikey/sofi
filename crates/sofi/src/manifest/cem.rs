//! The subset of the Custom Elements Manifest schema that sofi reads.
#![expect(clippy::disallowed_methods, reason = "serde derive expansion calls Vec::push")]

use serde::Deserialize;

use super::Deprecated;

#[derive(Debug, Deserialize)]
pub(crate) struct Manifest {
    #[serde(default)]
    pub(crate) modules: Vec<Module>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Module {
    #[serde(default)]
    pub(crate) path: String,
    #[serde(default)]
    pub(crate) declarations: Vec<Declaration>,
    #[serde(default)]
    pub(crate) exports: Vec<Export>,
}

/// The kind of a module export in a Custom Elements Manifest.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(from = "String")]
pub(crate) enum ExportKind {
    CustomElementDefinition,
    Js,
    Other(String),
}

impl Default for ExportKind {
    fn default() -> Self {
        Self::Other(String::new())
    }
}

impl ExportKind {
    pub(crate) fn as_str(&self) -> &str {
        match self {
            Self::CustomElementDefinition => "custom-element-definition",
            Self::Js => "js",
            Self::Other(raw) => raw,
        }
    }
}

impl From<String> for ExportKind {
    fn from(raw: String) -> Self {
        match raw.as_str() {
            "custom-element-definition" => Self::CustomElementDefinition,
            "js" => Self::Js,
            _ => Self::Other(raw),
        }
    }
}

impl PartialEq<&str> for ExportKind {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
    }
}

/// The kind of a class member in a Custom Elements Manifest.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(from = "String")]
pub(crate) enum MemberKind {
    Field,
    Method,
    Other(String),
}

impl Default for MemberKind {
    fn default() -> Self {
        Self::Other(String::new())
    }
}

impl MemberKind {
    pub(crate) fn as_str(&self) -> &str {
        match self {
            Self::Field => "field",
            Self::Method => "method",
            Self::Other(raw) => raw,
        }
    }
}

impl From<String> for MemberKind {
    fn from(raw: String) -> Self {
        match raw.as_str() {
            "field" => Self::Field,
            "method" => Self::Method,
            _ => Self::Other(raw),
        }
    }
}

impl PartialEq<&str> for MemberKind {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
    }
}

/// The declared visibility of a class member.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Privacy {
    Public,
    Protected,
    Private,
    #[serde(other)]
    Other,
}

impl Privacy {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Public => "public",
            Self::Protected => "protected",
            Self::Private => "private",
            Self::Other => "",
        }
    }
}

impl std::ops::Deref for Privacy {
    type Target = str;

    fn deref(&self) -> &str {
        self.as_str()
    }
}

/// A module export; `custom-element-definition` ones name the tag the module
/// defines.
#[derive(Debug, Deserialize)]
pub(crate) struct Export {
    #[serde(default)]
    pub(crate) kind: ExportKind,
    #[serde(default)]
    pub(crate) name: String,
    pub(crate) declaration: Option<Reference>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Declaration {
    #[serde(default)]
    pub(crate) name: String,
    #[serde(default)]
    pub(crate) custom_element: bool,
    pub(crate) tag_name: Option<String>,
    pub(crate) summary: Option<String>,
    pub(crate) description: Option<String>,
    #[serde(default, deserialize_with = "deserialize_deprecated")]
    pub(crate) deprecated: Option<Deprecated>,
    #[serde(default)]
    pub(crate) attributes: Vec<Attribute>,
    #[serde(default)]
    pub(crate) slots: Vec<Slot>,
    #[serde(default)]
    pub(crate) members: Vec<Member>,
    #[serde(default)]
    pub(crate) events: Vec<Event>,
    #[serde(default)]
    pub(crate) css_parts: Vec<Slot>,
    #[serde(default)]
    pub(crate) css_properties: Vec<CssProperty>,
    #[serde(default)]
    pub(crate) css_states: Vec<Slot>,
    pub(crate) superclass: Option<Reference>,
    #[serde(default)]
    pub(crate) mixins: Vec<Reference>,
    /// Tags the element renders internally; a Shoelace and Web Awesome
    /// extension, `null` in some manifests.
    #[serde(default)]
    pub(crate) dependencies: Option<Vec<String>>,
}

/// A class member; only fields matter to sofi.
#[derive(Debug, Deserialize)]
pub(crate) struct Member {
    #[serde(default)]
    pub(crate) kind: MemberKind,
    #[serde(default)]
    pub(crate) name: String,
    #[serde(default)]
    pub(crate) readonly: bool,
    pub(crate) attribute: Option<String>,
    pub(crate) privacy: Option<Privacy>,
    #[serde(default, rename = "static")]
    pub(crate) is_static: bool,
    /// The JS initializer text, e.g. `'medium'`.
    pub(crate) default: Option<String>,
    pub(crate) description: Option<String>,
    #[serde(flatten, deserialize_with = "preferred_type")]
    pub(crate) ty: Option<TypeText>,
    #[serde(default, deserialize_with = "deserialize_deprecated")]
    pub(crate) deprecated: Option<Deprecated>,
}

/// An event the element fires.
#[derive(Debug, Deserialize)]
pub(crate) struct Event {
    #[serde(default)]
    pub(crate) name: String,
    pub(crate) description: Option<String>,
    #[serde(flatten, deserialize_with = "preferred_type")]
    pub(crate) ty: Option<TypeText>,
    #[serde(default, deserialize_with = "deserialize_deprecated")]
    pub(crate) deprecated: Option<Deprecated>,
}

/// A declaration, superclass or mixin reference.
#[derive(Debug, Deserialize)]
pub(crate) struct Reference {
    #[serde(default)]
    pub(crate) name: String,
    pub(crate) module: Option<String>,
    pub(crate) package: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Attribute {
    pub(crate) name: String,
    pub(crate) description: Option<String>,
    #[serde(flatten, deserialize_with = "preferred_type")]
    pub(crate) ty: Option<TypeText>,
    /// The JS initializer text, e.g. `'medium'`.
    pub(crate) default: Option<String>,
    #[serde(default, deserialize_with = "deserialize_deprecated")]
    pub(crate) deprecated: Option<Deprecated>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct TypeText {
    pub(crate) text: String,
    /// Names in `text` and where they are declared.
    #[serde(default)]
    pub(crate) references: Vec<Reference>,
    /// The analyzer's resolved text (`expandedType` or `parsedType`).
    #[serde(skip)]
    pub(crate) fallback: Option<String>,
}

/// A slot, CSS part or custom state: a name and a description.
#[derive(Debug, Deserialize)]
pub(crate) struct Slot {
    #[serde(default)]
    pub(crate) name: String,
    pub(crate) description: Option<String>,
    #[serde(default, deserialize_with = "deserialize_deprecated")]
    pub(crate) deprecated: Option<Deprecated>,
}

/// A CSS custom property the element reads.
#[derive(Debug, Deserialize)]
pub(crate) struct CssProperty {
    #[serde(default)]
    pub(crate) name: String,
    pub(crate) description: Option<String>,
    pub(crate) syntax: Option<String>,
    pub(crate) default: Option<String>,
}

fn deserialize_deprecated<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Deprecated>, D::Error> {
    Ok(match Option::<Deprecated>::deserialize(deserializer)? {
        Some(Deprecated::Flag(false)) | None => None,
        Some(other) => Some(other),
    })
}

/// The type fields an analyzer may write; the resolved ones win.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TypeFields {
    #[serde(rename = "type")]
    ty: Option<TypeText>,
    parsed_type: Option<TypeText>,
    expanded_type: Option<TypeText>,
}

/// `type`, with `expandedType` or else `parsedType` kept as the fallback
/// text for when `type` names something sofi cannot resolve.
fn preferred_type<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<TypeText>, D::Error> {
    let fields = TypeFields::deserialize(deserializer)?;
    let fallback = fields.expanded_type.or(fields.parsed_type);
    Ok(match (fields.ty, fallback) {
        (Some(mut ty), fallback) => {
            ty.fallback = fallback.map(|fallback| fallback.text);
            Some(ty)
        }
        (None, fallback) => fallback,
    })
}

#[cfg(test)]
mod tests {
    use crate::model::{UnionMember, ValueKind};

    /// A union of string literals without labels.
    fn union_of(values: &[&str]) -> ValueKind {
        ValueKind::Union(
            values
                .iter()
                .map(|value| UnionMember::StringLiteral { value: (*value).to_owned(), label: None })
                .collect(),
        )
    }

    /// A `parsedType` union beats an unresolvable alias in `type`.
    #[test]
    fn parsed_type_wins_over_type() {
        let json = r#"{"modules": [{"path": "a.js", "declarations": [
            {"name": "A", "customElement": true, "tagName": "x-a",
             "attributes": [{"name": "size", "type": {"text": "Size"},
                "parsedType": {"text": "'s' | 'm'"}}]}]}]}"#;
        let manifest = serde_json::from_str::<super::Manifest>(json).ok();
        let elements = manifest
            .as_ref()
            .map(|manifest| crate::model::elements(manifest, None).0)
            .unwrap_or_default();
        let kind = elements.first().and_then(|e| e.attributes.first()).map(|a| &a.ty.kind);
        assert_eq!(kind, Some(&union_of(&["s", "m"])));
    }

    #[test]
    fn boundary_enums_parse_known_and_unknown_values_and_normalize_deprecated_false() {
        let json = r#"{"modules": [{"path": "a.js",
            "declarations": [{
                "name": "A",
                "deprecated": false,
                "members": [
                    {"kind": "field", "name": "pubField", "privacy": "public", "deprecated": true},
                    {"kind": "method", "name": "protMethod", "privacy": "protected", "deprecated": "Use x."},
                    {"kind": "accessor", "name": "privAcc", "privacy": "private", "deprecated": false},
                    {"kind": "field", "name": "internalField", "privacy": "internal"}
                ]
            }],
            "exports": [
                {"kind": "custom-element-definition", "name": "x-a"},
                {"kind": "js", "name": "A"},
                {"kind": "experimental", "name": "E"}
            ]
        }]}"#;
        let manifest: super::Manifest = serde_json::from_str(json).unwrap();
        let module = &manifest.modules[0];
        let decl = &module.declarations[0];
        assert!(decl.deprecated.is_none());
        assert_eq!(decl.members[0].kind, super::MemberKind::Field);
        assert_eq!(decl.members[0].privacy, Some(super::Privacy::Public));
        assert!(matches!(decl.members[0].deprecated, Some(super::Deprecated::Flag(true))));
        assert_eq!(decl.members[1].kind, super::MemberKind::Method);
        assert_eq!(decl.members[1].privacy, Some(super::Privacy::Protected));
        assert!(matches!(decl.members[1].deprecated, Some(super::Deprecated::Note(_))));
        assert_eq!(decl.members[2].kind, super::MemberKind::Other("accessor".to_owned()));
        assert_eq!(decl.members[2].privacy, Some(super::Privacy::Private));
        assert!(decl.members[2].deprecated.is_none());
        assert_eq!(decl.members[3].privacy, Some(super::Privacy::Other));
        assert_eq!(module.exports[0].kind, super::ExportKind::CustomElementDefinition);
        assert_eq!(module.exports[1].kind, super::ExportKind::Js);
        assert_eq!(module.exports[2].kind, super::ExportKind::Other("experimental".to_owned()));
    }
}

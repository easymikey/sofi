//! The subset of the Custom Elements Manifest schema that sofi reads.

use serde::Deserialize;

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

/// A module export; `custom-element-definition` ones name the tag the module
/// defines.
#[derive(Debug, Deserialize)]
pub(crate) struct Export {
    #[serde(default)]
    pub(crate) kind: String,
    #[serde(default)]
    pub(crate) name: String,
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
    #[serde(default)]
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
    pub(crate) kind: String,
    #[serde(default)]
    pub(crate) name: String,
    #[serde(default)]
    pub(crate) readonly: bool,
    pub(crate) attribute: Option<String>,
    pub(crate) privacy: Option<String>,
    #[serde(default, rename = "static")]
    pub(crate) is_static: bool,
    /// The JS initializer text, e.g. `'medium'`.
    pub(crate) default: Option<String>,
    pub(crate) description: Option<String>,
    #[serde(flatten, deserialize_with = "preferred_type")]
    pub(crate) ty: Option<TypeText>,
    #[serde(default)]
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
    pub(crate) deprecated: Option<Deprecated>,
}

/// A superclass or mixin reference.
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
    #[serde(default)]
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
    #[serde(default)]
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

/// `deprecated` on a manifest entry: a flag or a note.
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
#[non_exhaustive]
pub enum Deprecated {
    /// `deprecated: true`.
    Flag(bool),
    /// `deprecated: "reason"`.
    Note(String),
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
    use crate::model::{AttributeKind, UnionMember};

    /// A union of string literals without labels.
    fn union_of(values: &[&str]) -> AttributeKind {
        AttributeKind::Union(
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
            .map(|manifest| crate::model::elements(manifest, None, &mut Vec::new()))
            .unwrap_or_default();
        let kind = elements.first().and_then(|e| e.attributes.first()).map(|a| &a.ty.kind);
        assert_eq!(kind, Some(&union_of(&["s", "m"])));
    }
}

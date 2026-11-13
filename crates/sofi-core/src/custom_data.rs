//! What editors show for the elements of a generated module: VS Code custom
//! data and the like.
use crate::{Generated, model};

/// What editors show for one element: VS Code custom data and the like.
#[derive(Debug, serde::Serialize)]
pub struct CustomDataElement {
    /// The custom element tag.
    pub tag: String,
    /// The description, else the summary.
    pub description: Option<String>,
    /// Attributes, own and inherited.
    pub attributes: Vec<EditorAttribute>,
    /// CSS custom properties, own and inherited.
    pub css_properties: Vec<CustomDataName>,
    /// CSS shadow parts, own and inherited.
    pub parts: Vec<CustomDataName>,
}

/// An attribute and the literal values its type allows.
#[derive(Debug, serde::Serialize)]
pub struct EditorAttribute {
    /// The attribute name.
    pub name: String,
    /// Its description, if any.
    pub description: Option<String>,
    /// String and number literals of its union, in source order.
    pub values: Vec<String>,
}

/// A name and the first line of its description, empty when absent.
#[derive(Debug, serde::Serialize)]
pub struct CustomDataName {
    /// The name.
    pub name: String,
    /// The first line of its description.
    pub description: String,
}

/// The editor metadata of a [`Generated`] module, one [`CustomDataElement`]
/// each, under the tags the module emits.
///
/// ```no_run
/// # fn main() -> Result<(), sofi_core::Errors> {
/// use sofi_core::{CustomDataData, html::Elements};
///
/// let generated = Elements::new("custom-elements.json").generate()?;
/// let CustomDataData(elements) = CustomDataData::from(&generated);
/// # let _ = elements;
/// # Ok(())
/// # }
/// ```
#[derive(Debug, serde::Serialize)]
pub struct CustomDataData(pub Vec<CustomDataElement>);

impl From<&Generated> for CustomDataData {
    fn from(generated: &Generated) -> Self {
        Self(editor_elements(generated.elements()))
    }
}

/// The editor metadata of `elements`.
fn editor_elements(elements: &[model::Element]) -> Vec<CustomDataElement> {
    let names = |list: &[model::Named]| {
        list.iter()
            .map(|item| CustomDataName {
                name: item.name.clone(),
                description: item.description.clone(),
            })
            .collect()
    };
    elements
        .iter()
        .map(|element| CustomDataElement {
            description: element.description.clone().or(element.summary.clone()),
            attributes: element
                .attributes
                .iter()
                .map(|attribute| EditorAttribute {
                    name: attribute.name.clone(),
                    description: attribute.description.clone(),
                    values: match &attribute.ty.kind {
                        model::AttributeKind::Union(members)
                        | model::AttributeKind::Alias { members, .. } => members
                            .iter()
                            .filter_map(|member| match member {
                                model::UnionMember::StringLiteral { value, .. } => {
                                    Some(value.clone())
                                }
                                model::UnionMember::NumberLiteral { text, .. } => {
                                    Some(text.clone())
                                }
                                model::UnionMember::String
                                | model::UnionMember::Number
                                | model::UnionMember::Boolean => None,
                            })
                            .collect(),
                        model::AttributeKind::String
                        | model::AttributeKind::Number
                        | model::AttributeKind::Boolean
                        | model::AttributeKind::Json(_)
                        | model::AttributeKind::JsOnly(_)
                        | model::AttributeKind::Unknown(_) => Vec::new(),
                    },
                })
                .collect(),
            css_properties: element
                .style
                .css_properties
                .iter()
                .map(|item| CustomDataName {
                    name: item.name.clone(),
                    description: item.description.clone(),
                })
                .collect(),
            parts: names(&element.style.parts),
            tag: element.tag.to_string(),
        })
        .collect()
}

//! What editors show for the elements of a generated module: VS Code custom
//! data and the like.
use crate::{GeneratedModule, model};

/// What editors show for one element: VS Code custom data and the like.
#[derive(Debug, serde::Serialize)]
pub struct CustomDataElement {
    /// The custom element tag.
    pub tag: String,
    /// The description, else the summary.
    pub description: Option<String>,
    /// Attributes, own and inherited.
    pub attributes: Vec<CustomDataAttribute>,
    /// CSS custom properties, own and inherited.
    pub css_properties: Vec<CustomDataName>,
    /// CSS shadow parts, own and inherited.
    pub parts: Vec<CustomDataName>,
}

/// An attribute and the literal values offered for it in editor completions.
///
/// # Examples
///
/// ```
/// use sofi::custom_data::CustomDataAttribute;
///
/// let size = CustomDataAttribute {
///     name: "size".into(),
///     description: None,
///     values: vec!["small".into(), "large".into()],
/// };
/// assert!(size.values.iter().any(|value| value == "small"));
/// ```
#[derive(Debug, serde::Serialize)]
pub struct CustomDataAttribute {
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

/// The custom data for every element in a [`GeneratedModule`], under its emitted tag.
///
/// # Examples
///
/// ```no_run
/// # fn main() -> Result<(), sofi::Errors> {
/// use sofi::{custom_data::CustomDataElements, html::Elements};
///
/// let generated = Elements::new("custom-elements.json").generate()?;
/// let CustomDataElements(elements) = CustomDataElements::from(&generated);
/// # let _ = elements;
/// # Ok(())
/// # }
/// ```
#[derive(Debug, serde::Serialize)]
pub struct CustomDataElements(pub Vec<CustomDataElement>);

impl From<&GeneratedModule> for CustomDataElements {
    fn from(generated: &GeneratedModule) -> Self {
        Self(custom_data_elements(generated.elements()))
    }
}

/// The custom data for the selected elements.
fn custom_data_elements(elements: &[model::Element]) -> Vec<CustomDataElement> {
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
            description: element.description.clone().or_else(|| element.summary.clone()),
            attributes: element
                .attributes
                .iter()
                .map(|attribute| CustomDataAttribute {
                    name: attribute.name.to_string(),
                    description: attribute.description.clone(),
                    values: attribute
                        .ty
                        .kind
                        .union_members()
                        .unwrap_or_default()
                        .iter()
                        .filter_map(model::UnionMember::literal_text)
                        .map(str::to_owned)
                        .collect(),
                })
                .collect(),
            css_properties: element
                .style
                .css_custom_properties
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

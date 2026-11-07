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
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Declaration {
    #[serde(default)]
    pub(crate) name: String,
    #[serde(default)]
    pub(crate) custom_element: bool,
    pub(crate) tag_name: Option<String>,
    pub(crate) description: Option<String>,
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
    pub(crate) description: Option<String>,
    #[serde(rename = "type")]
    pub(crate) ty: Option<TypeText>,
}

/// An event the element fires.
#[derive(Debug, Deserialize)]
pub(crate) struct Event {
    #[serde(default)]
    pub(crate) name: String,
    pub(crate) description: Option<String>,
    #[serde(rename = "type")]
    pub(crate) ty: Option<TypeText>,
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
    #[serde(rename = "type")]
    pub(crate) ty: Option<TypeText>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct TypeText {
    pub(crate) text: String,
    /// Names in `text` and where they are declared.
    #[serde(default)]
    pub(crate) references: Vec<Reference>,
}

/// A slot, CSS part or custom state: a name and a description.
#[derive(Debug, Deserialize)]
pub(crate) struct Slot {
    #[serde(default)]
    pub(crate) name: String,
    pub(crate) description: Option<String>,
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

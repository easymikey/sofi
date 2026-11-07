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
    pub(crate) declarations: Vec<Declaration>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Declaration {
    #[serde(default)]
    pub(crate) custom_element: bool,
    pub(crate) tag_name: Option<String>,
    pub(crate) description: Option<String>,
    #[serde(default)]
    pub(crate) attributes: Vec<Attribute>,
    #[serde(default)]
    pub(crate) slots: Vec<Slot>,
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
}

#[derive(Debug, Deserialize)]
pub(crate) struct Slot {
    #[serde(default)]
    pub(crate) name: String,
    pub(crate) description: Option<String>,
}

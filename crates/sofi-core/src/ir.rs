//! Backend-neutral model of the elements in a manifest.

use crate::manifest::{self, Manifest};

#[derive(Debug)]
pub(crate) struct Element {
    pub(crate) tag: String,
    pub(crate) description: Option<String>,
    pub(crate) attributes: Vec<Attribute>,
    pub(crate) slots: Vec<Slot>,
}

#[derive(Debug)]
pub(crate) struct Attribute {
    pub(crate) name: String,
    pub(crate) description: Option<String>,
    pub(crate) ty: AttrType,
}

/// Whether the attribute may be absent (`| undefined` or `| null` in the type).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Presence {
    Required,
    Optional,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct AttrType {
    pub(crate) kind: Kind,
    pub(crate) presence: Presence,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    String,
    Number,
    Boolean,
    Literals(Vec<String>),
    /// Anything sofi does not model; holds the original type text.
    Unknown(String),
}

#[derive(Debug)]
pub(crate) enum Slot {
    Default,
    Named {
        name: String,
        description: Option<String>,
    },
}

/// Elements by first declaration of each tag; within an element, the first
/// attribute of each name.
pub(crate) fn elements(manifest: &Manifest) -> Vec<Element> {
    let mut tags = std::collections::HashSet::new();
    manifest
        .modules
        .iter()
        .flat_map(|module| &module.declarations)
        .filter(|declaration| declaration.custom_element)
        .filter_map(|declaration| {
            let tag = declaration.tag_name.clone()?;
            if !tags.insert(tag.clone()) {
                return None;
            }
            let mut names = std::collections::HashSet::new();
            Some(Element {
                tag,
                description: declaration.description.clone(),
                attributes: declaration
                    .attributes
                    .iter()
                    .filter(|attribute| names.insert(attribute.name.as_str()))
                    .map(attribute)
                    .collect(),
                slots: declaration.slots.iter().map(slot).collect(),
            })
        })
        .collect()
}

fn attribute(attribute: &manifest::Attribute) -> Attribute {
    Attribute {
        name: attribute.name.clone(),
        description: attribute.description.clone(),
        ty: attribute.ty.as_ref().map_or(
            AttrType {
                kind: Kind::String,
                presence: Presence::Required,
            },
            |ty| parse_type(&ty.text),
        ),
    }
}

fn slot(slot: &manifest::Slot) -> Slot {
    if slot.name.is_empty() {
        Slot::Default
    } else {
        Slot::Named {
            name: slot.name.clone(),
            description: slot.description.clone(),
        }
    }
}

/// Parses TypeScript type text such as `'a' | 'b' | undefined`.
pub(crate) fn parse_type(text: &str) -> AttrType {
    let parts: Vec<&str> = text.split('|').map(str::trim).collect();
    let rest: Vec<&str> = parts
        .iter()
        .copied()
        .filter(|part| !matches!(*part, "undefined" | "null"))
        .collect();
    let presence = if rest.len() == parts.len() {
        Presence::Required
    } else {
        Presence::Optional
    };
    let kind = match rest.as_slice() {
        ["string"] => Kind::String,
        ["number"] => Kind::Number,
        ["boolean"] => Kind::Boolean,
        _ => rest
            .iter()
            .map(|part| literal(part))
            .collect::<Option<Vec<_>>>()
            .filter(|literals| !literals.is_empty())
            .map_or_else(|| Kind::Unknown(rest.join(" | ")), Kind::Literals),
    };
    AttrType { kind, presence }
}

fn literal(part: &str) -> Option<String> {
    ['\'', '"'].iter().find_map(|quote| {
        part.strip_prefix(*quote)?
            .strip_suffix(*quote)
            .map(str::to_owned)
    })
}

#[cfg(test)]
mod tests {
    use super::{AttrType, Kind, Presence, parse_type};

    #[test]
    fn parses_type_text() {
        let lit = |values: &[&str]| {
            Kind::Literals(values.iter().map(|v| (*v).to_owned()).collect())
        };
        let cases = [
            ("string", Kind::String, Presence::Required),
            ("number", Kind::Number, Presence::Required),
            ("boolean", Kind::Boolean, Presence::Required),
            ("string | undefined", Kind::String, Presence::Optional),
            ("number | null", Kind::Number, Presence::Optional),
            ("'a' | 'b'", lit(&["a", "b"]), Presence::Required),
            (
                "\"x\" | 'y' | undefined",
                lit(&["x", "y"]),
                Presence::Optional,
            ),
            (
                "HTMLElement | undefined",
                Kind::Unknown("HTMLElement".to_owned()),
                Presence::Optional,
            ),
            (
                "'a' | number",
                Kind::Unknown("'a' | number".to_owned()),
                Presence::Required,
            ),
            (
                "undefined",
                Kind::Unknown(String::new()),
                Presence::Optional,
            ),
        ];
        for (text, kind, presence) in cases {
            assert_eq!(parse_type(text), AttrType { kind, presence }, "{text}");
        }
    }
}

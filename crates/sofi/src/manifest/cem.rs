//! Supported Custom Elements Manifest fields.

use std::collections::BTreeSet;

use serde::Deserialize;
use sofi_codegen::ir::Deprecated;
use sofi_types::package_name::split_bare;

#[derive(Debug, Default, Clone, PartialEq, Eq, Deserialize)]
pub(crate) struct Manifest {
    #[serde(default)]
    pub(crate) modules: Box<[Module]>,
}

/// Self-package identity derived from a Custom Elements Manifest so intra-package
/// `Reference { package: Some("@scope/pkg" | "@scope/pkg/sub.js"), .. }` entries
/// emitted by `@custom-elements-manifest/analyzer` resolve locally while external
/// npm packages stay external.
#[derive(Debug, Clone)]
pub(crate) struct LocalPackages<'m> {
    own_packages: BTreeSet<&'m str>,
    export_subpaths: BTreeSet<&'m str>,
}

impl Manifest {
    pub(crate) fn local_packages(&self) -> LocalPackages<'_> {
        let modules: BTreeSet<&str> =
            self.modules.iter().map(|module| module.path.as_str()).collect();
        let export_subpaths = modules
            .iter()
            .copied()
            .chain(modules.iter().filter_map(|path| path.strip_prefix("exports/")))
            .collect();
        let own_packages = self
            .modules
            .iter()
            .flat_map(|module| &module.exports)
            .filter_map(|export| export.declaration.as_ref())
            .filter(|decl| decl.module.as_deref().is_some_and(|m| modules.contains(m)))
            .filter_map(|decl| decl.package.as_deref())
            .map(|pkg| split_bare(pkg).0)
            .collect();
        LocalPackages { own_packages, export_subpaths }
    }
}

impl LocalPackages<'_> {
    pub(crate) fn is_local(&self, reference: &Reference) -> bool {
        reference.package.as_deref().is_none_or(|pkg| self.contains_package(pkg))
    }

    fn contains_package(&self, pkg: &str) -> bool {
        let (base, slash_subpath) = split_bare(pkg);
        let subpath = slash_subpath.strip_prefix('/').unwrap_or(slash_subpath);
        self.own_packages.contains(base)
            || (!subpath.is_empty() && self.export_subpaths.contains(subpath))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub(crate) struct Module {
    #[serde(default)]
    pub(crate) path: String,
    #[serde(default)]
    pub(crate) declarations: Box<[Declaration]>,
    #[serde(default)]
    pub(crate) exports: Box<[Export]>,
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

impl From<String> for ExportKind {
    fn from(raw: String) -> Self {
        match raw.as_str() {
            "custom-element-definition" => Self::CustomElementDefinition,
            "js" => Self::Js,
            _ => Self::Other(raw),
        }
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

impl From<String> for MemberKind {
    fn from(raw: String) -> Self {
        match raw.as_str() {
            "field" => Self::Field,
            "method" => Self::Method,
            _ => Self::Other(raw),
        }
    }
}

/// The declared visibility of a class member.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Privacy {
    Public,
    Protected,
    Private,
    #[default]
    #[serde(other)]
    Other,
}

/// A module export; `custom-element-definition` ones name the tag the module
/// defines.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub(crate) struct Export {
    #[serde(default)]
    pub(crate) kind: ExportKind,
    #[serde(default)]
    pub(crate) name: String,
    pub(crate) declaration: Option<Reference>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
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
    pub(crate) attributes: Box<[Attribute]>,
    #[serde(default)]
    pub(crate) slots: Box<[Slot]>,
    #[serde(default)]
    pub(crate) members: Box<[Member]>,
    #[serde(default)]
    pub(crate) events: Box<[Event]>,
    #[serde(default)]
    pub(crate) css_parts: Box<[Slot]>,
    #[serde(default)]
    pub(crate) css_properties: Box<[CssProperty]>,
    #[serde(default)]
    pub(crate) css_states: Box<[Slot]>,
    pub(crate) superclass: Option<Reference>,
    #[serde(default)]
    pub(crate) mixins: Box<[Reference]>,
    /// Tags the element renders internally; a Shoelace and Web Awesome
    /// extension, `null` in some manifests.
    #[serde(default)]
    pub(crate) dependencies: Option<Box<[String]>>,
}

// A flattened entry accepted objects only. Plain derived structs would also
// accept arrays as positional fields, even an empty array for a member.
struct Object<T>(std::marker::PhantomData<T>);

impl<'de, T: Deserialize<'de>> serde::de::Visitor<'de> for Object<T> {
    type Value = T;

    fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("a manifest entry object")
    }

    fn visit_map<A: serde::de::MapAccess<'de>>(self, map: A) -> Result<T, A::Error> {
        T::deserialize(serde::de::value::MapAccessDeserializer::new(map))
    }
}

// Read the three sibling type keys directly. Serde's `flatten` would buffer
// every unknown extension field (including its entire value) for a second pass.
macro_rules! typed_entry {
    ($(#[$doc:meta])* struct $entry:ident { $($(#[$attr:meta])* $field:ident: $ty:ty,)* }) => {
        $(#[$doc])*
        #[derive(Debug, Clone, PartialEq, Eq)]
        pub(crate) struct $entry {
            $(pub(crate) $field: $ty,)*
            pub(crate) ty: Option<TypeText>,
            pub(crate) deprecated: Option<Deprecated>,
        }

        impl<'de> Deserialize<'de> for $entry {
            fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct Wire {
                    $($(#[$attr])* $field: $ty,)*
                    #[serde(rename = "type")]
                    ty: Option<TypeText>,
                    parsed_type: Option<TypeText>,
                    expanded_type: Option<TypeText>,
                    #[serde(default, deserialize_with = "deserialize_deprecated")]
                    deprecated: Option<Deprecated>,
                }
                let raw = deserializer.deserialize_map(Object::<Wire>(std::marker::PhantomData))?;
                Ok(Self {
                    $($field: raw.$field,)*
                    ty: preferred_type(raw.ty, raw.expanded_type.or(raw.parsed_type)),
                    deprecated: raw.deprecated,
                })
            }
        }
    };
}

typed_entry! {
    /// A class member; only fields matter to sofi.
    struct Member {
        #[serde(default)]
        kind: MemberKind,
        #[serde(default)]
        name: String,
        #[serde(default)]
        readonly: bool,
        attribute: Option<String>,
        privacy: Option<Privacy>,
        #[serde(default, rename = "static")]
        is_static: bool,
        default: Option<String>,
        description: Option<String>,
    }
}

typed_entry! {
    /// An event the element fires.
    struct Event {
        #[serde(default)]
        name: String,
        description: Option<String>,
    }
}

typed_entry! {
    struct Attribute {
        name: String,
        description: Option<String>,
        default: Option<String>,
    }
}

/// A declaration, superclass or mixin reference.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub(crate) struct Reference {
    #[serde(default)]
    pub(crate) name: String,
    pub(crate) module: Option<String>,
    pub(crate) package: Option<String>,
}

/// A resolved fallback type from `expandedType` or `parsedType`, preserving its references.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ExpandedType {
    pub(crate) text: String,
    pub(crate) references: Box<[Reference]>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub(crate) struct TypeText {
    pub(crate) text: String,
    /// Names in `text` and where they are declared.
    #[serde(default)]
    pub(crate) references: Box<[Reference]>,
    /// The analyzer's resolved text (`expandedType` or `parsedType`).
    #[serde(skip)]
    pub(crate) fallback: Option<ExpandedType>,
}

/// A slot, CSS part or custom state: a name and a description.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub(crate) struct Slot {
    #[serde(default)]
    pub(crate) name: String,
    pub(crate) description: Option<String>,
    #[serde(default, deserialize_with = "deserialize_deprecated")]
    pub(crate) deprecated: Option<Deprecated>,
}

/// A CSS custom property the element reads.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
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
    #[derive(Deserialize)]
    #[serde(untagged, rename = "Deprecated")]
    enum Wire {
        Flag(bool),
        Note(String),
    }

    Ok(match Option::<Wire>::deserialize(deserializer)? {
        Some(Wire::Flag(false)) | None => None,
        Some(Wire::Flag(true)) => Some(Deprecated::Flag(true)),
        Some(Wire::Note(note)) => Some(Deprecated::Note(note)),
    })
}

/// Keep the declared type and its references when present; use the analyzer's
/// resolved text only as a fallback for unresolved names.
fn preferred_type(declared: Option<TypeText>, resolved: Option<TypeText>) -> Option<TypeText> {
    match declared {
        Some(ty) => Some(TypeText {
            fallback: resolved.map(|fallback| ExpandedType {
                text: fallback.text,
                references: fallback.references,
            }),
            ..ty
        }),
        None => resolved,
    }
}

#[cfg(test)]
mod tests {
    use sofi_codegen::ir::{Deprecated, UnionMember, ValueKind};

    /// A union of string literals without labels.
    fn union_of(values: &[&str]) -> ValueKind {
        ValueKind::Union(
            values
                .iter()
                .map(|value| UnionMember::StringLiteral { value: (*value).to_owned(), label: None })
                .collect(),
        )
    }

    #[test]
    fn typed_entries_reject_positional_fields_and_duplicate_types() {
        serde_json::from_str::<crate::manifest::cem::Member>("[]").unwrap_err();
        serde_json::from_str::<crate::manifest::cem::Attribute>(
            r#"{"name":"x","type":null,"type":null}"#,
        )
        .unwrap_err();
    }

    #[rstest::rstest]
    #[case::expanded_over_parsed(
        r#""parsedType":{"text":"number"},"expandedType":{"text":"boolean"}"#,
        "boolean"
    )]
    #[case::null_expanded(r#""parsedType":{"text":"number"},"expandedType":null"#, "number")]
    fn analyzer_types_supply_missing_types_and_fallbacks(
        #[case] fields: &str,
        #[case] expected: &str,
    ) {
        let member: crate::manifest::cem::Member = serde_json::from_str(&format!(
            r#"{{"type":{{"text":"Alias"}},"extra":{{"type":1}},{fields}}}"#
        ))
        .unwrap();
        let ty = member.ty.unwrap();
        assert_eq!(ty.text, "Alias");
        assert_eq!(ty.fallback.as_ref().map(|fb| fb.text.as_str()), Some(expected));
        let event: crate::manifest::cem::Event =
            serde_json::from_str(&format!("{{{fields}}}")).unwrap();
        assert_eq!(event.ty.unwrap().text, expected);
    }

    #[test]
    fn expanded_type_preserves_fallback_references() {
        let member: crate::manifest::cem::Member = serde_json::from_str(
            r#"{"type":{"text":"Alias"},"expandedType":{"text":"Target","references":[{"name":"Target","module":"defs.js"}]}}"#,
        )
        .unwrap();
        let fallback = member.ty.unwrap().fallback.unwrap();
        assert_eq!(fallback.text, "Target");
        assert_eq!(
            fallback.references.as_ref(),
            [crate::manifest::cem::Reference {
                name: "Target".to_owned(),
                module: Some("defs.js".to_owned()),
                package: None,
            }]
        );
    }

    /// A `parsedType` union beats an unresolvable alias in `type`.
    #[test]
    fn parsed_type_wins_over_type() {
        let json = r#"{"modules": [{"path": "a.js", "declarations": [
            {"name": "A", "customElement": true, "tagName": "x-a",
             "attributes": [{"name": "size", "type": {"text": "Size"},
                "parsedType": {"text": "'s' | 'm'"}}]}]}]}"#;
        let manifest = serde_json::from_str::<crate::manifest::cem::Manifest>(json).ok();
        let elements = manifest
            .as_ref()
            .map(|manifest| crate::model::from_manifest::elements(manifest, None).0)
            .unwrap_or_default();
        let kind = elements.first().and_then(|e| e.attributes.first()).map(|a| &a.ty.kind);
        assert_eq!(kind, Some(&union_of(&["s", "m"])));
    }

    #[test]
    fn deprecation_preserves_string_notes_but_ignores_null_and_rejects_numbers() {
        let entry = serde_json::from_str::<crate::manifest::cem::Member>;
        let note = entry(r#"{"deprecated":"false"}"#).unwrap();
        assert_eq!(note.deprecated, Some(Deprecated::Note("false".to_owned())));
        assert_eq!(entry(r#"{"deprecated":null}"#).unwrap().deprecated, None);
        entry(r#"{"deprecated":1}"#).unwrap_err();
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
        let manifest: crate::manifest::cem::Manifest = serde_json::from_str(json).unwrap();
        let module = &manifest.modules[0];
        let decl = &module.declarations[0];
        assert!(decl.deprecated.is_none());
        assert_eq!(decl.members[0].kind, crate::manifest::cem::MemberKind::Field);
        assert_eq!(decl.members[0].privacy, Some(crate::manifest::cem::Privacy::Public));
        assert!(matches!(decl.members[0].deprecated, Some(Deprecated::Flag(true))));
        assert_eq!(decl.members[1].kind, crate::manifest::cem::MemberKind::Method);
        assert_eq!(decl.members[1].privacy, Some(crate::manifest::cem::Privacy::Protected));
        assert!(matches!(decl.members[1].deprecated, Some(Deprecated::Note(_))));
        assert_eq!(
            decl.members[2].kind,
            crate::manifest::cem::MemberKind::Other("accessor".to_owned())
        );
        assert_eq!(decl.members[2].privacy, Some(crate::manifest::cem::Privacy::Private));
        assert!(decl.members[2].deprecated.is_none());
        assert_eq!(decl.members[3].privacy, Some(crate::manifest::cem::Privacy::Other));
        assert_eq!(
            module.exports[0].kind,
            crate::manifest::cem::ExportKind::CustomElementDefinition
        );
        assert_eq!(module.exports[1].kind, crate::manifest::cem::ExportKind::Js);
        assert_eq!(
            module.exports[2].kind,
            crate::manifest::cem::ExportKind::Other("experimental".to_owned())
        );
    }
}

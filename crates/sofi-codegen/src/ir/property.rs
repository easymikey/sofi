//! Describes the public JavaScript fields of an element.

use self::JsPropertyType::{JsOnly, Modelled, OnlyNullish, Unmodelled, Untyped};
use crate::ir::value::{HostValue, Nullish, ValueType};

/// Distinguishes property-only fields from those also exposed as attributes.
///
/// # Examples
///
/// ```
/// use sofi_codegen::ir::{Access, AttributeReflection};
/// let writable_field = (AttributeReflection::PropertyOnly, Access::ReadWrite);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttributeReflection {
    /// The field exists only as a JavaScript property.
    PropertyOnly,
    /// The field also reflects an HTML attribute.
    ReflectedAttribute,
}

/// Describes how a client binding represents a JavaScript property.
///
/// # Examples
///
/// ```
/// use sofi_codegen::ir::{JsPropertyType, Nullish};
/// let empty = JsPropertyType::OnlyNullish { allowed: Nullish::Null, fallback: None };
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JsPropertyType {
    /// A primitive, union, alias or JSON value, with its nullish members.
    Modelled(ValueType),
    /// A value that exists only in the JavaScript host.
    JsOnly {
        /// The client representation and original type text.
        host: HostValue,
        /// Which empty values the field permits.
        nullish: Nullish,
        /// True only when the field is known to require a non-nullish value.
        required_value: bool,
    },
    /// A type consisting exclusively of `null` or `undefined` or both.
    OnlyNullish {
        /// The allowed empty values, never [`Nullish::Neither`].
        allowed: Nullish,
        /// A resolved type available for storage, not a required value.
        fallback: Option<Box<ValueType>>,
    },
    /// A declared type without a known representation.
    Unmodelled {
        /// The unsupported type text for diagnostics.
        text: String,
        /// Which empty values the field permits.
        nullish: Nullish,
        /// True only when the field is known to require a non-nullish value.
        required_value: bool,
    },
    /// No type was declared.
    Untyped,
}

/// Describes a public instance field of a JavaScript element.
///
/// # Examples
///
/// ```
/// use sofi_codegen::ir::{Access, AttributeReflection, JsPropertyType, Property};
/// let meta = (AttributeReflection::PropertyOnly, Access::ReadOnly);
/// let data = Property::new("data".into(), String::new(), meta, JsPropertyType::Untyped);
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Property {
    /// The field name.
    pub name: String,
    /// The original TypeScript type, empty when absent.
    pub text: String,
    /// The representation chosen for the client binding.
    pub ty: JsPropertyType,
    /// Whether this field already has an attribute setter.
    pub(crate) exposure: AttributeReflection,
    /// The declared write access, before accounting for attribute reflection.
    pub access: Access,
}

impl Property {
    /// Pairs a field's TypeScript spelling with its resolved type and exposure.
    ///
    /// # Examples
    ///
    /// ```
    /// use sofi_codegen::ir::{
    ///     Access, AttributeReflection, JsPropertyType, Nullish, Property, ValueKind, ValueType,
    /// };
    /// let meta = (AttributeReflection::PropertyOnly, Access::ReadWrite);
    /// let ty = ValueType { kind: ValueKind::Number, nullish: Nullish::Null };
    /// let field = Property::new(
    ///     "value".into(), "number | null".into(), meta, JsPropertyType::Modelled(ty),
    /// );
    /// assert!(field.is_optional());
    /// ```
    #[must_use]
    pub fn new(
        name: String,
        text: String,
        meta: (AttributeReflection, Access),
        ty: JsPropertyType,
    ) -> Self {
        let (exposure, access) = meta;
        Self { name, text, ty, exposure, access }
    }

    /// Reports whether the Rust getter must accommodate a nullish value.
    ///
    /// # Examples
    ///
    /// ```
    /// use sofi_codegen::ir::{Access, AttributeReflection, JsPropertyType, Nullish, Property};
    /// let meta = (AttributeReflection::PropertyOnly, Access::ReadOnly);
    /// let ty = JsPropertyType::OnlyNullish { allowed: Nullish::Undefined, fallback: None };
    /// let field = Property::new("empty".into(), "undefined".into(), meta, ty);
    /// assert!(field.is_optional());
    /// ```
    #[must_use]
    pub fn is_optional(&self) -> bool {
        match &self.ty {
            Modelled(value) => value.nullish != Nullish::Neither,
            JsOnly { nullish, .. } | Unmodelled { nullish, .. } => *nullish != Nullish::Neither,
            OnlyNullish { .. } => true,
            Untyped => false,
        }
    }

    /// Returns write access through the generated property interface.
    /// Reflected fields use their attribute setters instead.
    ///
    /// # Examples
    ///
    /// ```
    /// use sofi_codegen::ir::{Access, AttributeReflection, JsPropertyType, Property};
    /// let meta = (AttributeReflection::ReflectedAttribute, Access::ReadWrite);
    /// let field = Property::new("value".into(), String::new(), meta, JsPropertyType::Untyped);
    /// assert_eq!(field.effective_access(), Access::ReadOnly);
    /// ```
    #[must_use]
    pub fn effective_access(&self) -> Access {
        match self.exposure {
            AttributeReflection::PropertyOnly => self.access,
            AttributeReflection::ReflectedAttribute => Access::ReadOnly,
        }
    }
}

/// Specifies whether a field admits writes.
///
/// # Examples
///
/// ```
/// use sofi_codegen::ir::{Access, Property};
/// fn has_setter(field: &Property) -> bool {
///     field.effective_access() == Access::ReadWrite
/// }
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    /// Readable and writable.
    ReadWrite,
    /// Readable only.
    ReadOnly,
}

#[cfg(test)]
mod tests {
    use crate::ir::{
        property::{Access, AttributeReflection, JsPropertyType, Property},
        value::{HostKind, HostValue, Nullish, ValueKind, ValueType},
    };

    #[test]
    fn reflection_removes_property_setters_without_changing_optionality() {
        let reflected = Property::new(
            "label".to_owned(),
            "string | null".to_owned(),
            (AttributeReflection::ReflectedAttribute, Access::ReadWrite),
            JsPropertyType::Modelled(ValueType { kind: ValueKind::String, nullish: Nullish::Null }),
        );
        assert_eq!(reflected.effective_access(), Access::ReadOnly);
        assert!(reflected.is_optional());

        let js = Property::new(
            "handler".to_owned(),
            "Function".to_owned(),
            (AttributeReflection::PropertyOnly, Access::ReadWrite),
            JsPropertyType::JsOnly {
                host: HostValue { kind: HostKind::Function, text: "Function".to_owned() },
                nullish: Nullish::Neither,
                required_value: true,
            },
        );
        assert_eq!(js.effective_access(), Access::ReadWrite);
        assert!(!js.is_optional());
        assert!(matches!(js.ty, JsPropertyType::JsOnly { required_value: true, .. }));
    }
}

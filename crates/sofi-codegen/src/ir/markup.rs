//! Validates the names that renderers interpolate into markup and macro literals.

use core::{borrow::Borrow, fmt, ops::Deref, str::FromStr};

use sofi_types::element::is_attribute_name;

use crate::ir::{Deprecated, value::ValueType};

/// Validates an attribute or named slot for direct use in markup.
///
/// [`FromStr`] rejects empty names, whitespace, control characters and
/// `"'<>/={}`. Braces would introduce substitutions in macro literals.
///
/// # Examples
///
/// ```
/// # use sofi_codegen::ir::{InvalidMarkupName, MarkupName};
/// # fn main() -> Result<(), InvalidMarkupName> {
/// let name: MarkupName = "aria-label".parse()?;
/// assert_eq!(name.as_str(), "aria-label");
/// assert_eq!("data-{key}".parse::<MarkupName>(), Err(InvalidMarkupName));
/// # Ok(())
/// # }
/// ```
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MarkupName(Box<str>);

/// Reports a name that cannot be used as an attribute or named slot.
///
/// # Examples
///
/// ```
/// use sofi_codegen::ir::{InvalidMarkupName, MarkupName};
/// assert_eq!("two words".parse::<MarkupName>(), Err(InvalidMarkupName));
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidMarkupName;

impl fmt::Display for InvalidMarkupName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("invalid attribute or slot name")
    }
}

impl core::error::Error for InvalidMarkupName {}

impl MarkupName {
    /// Borrows the validated spelling without changing its case.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_codegen::ir::{InvalidMarkupName, MarkupName};
    /// # fn main() -> Result<(), InvalidMarkupName> {
    /// let slot: MarkupName = "iconStart".parse()?;
    /// assert_eq!(slot.as_str(), "iconStart");
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn as_str(&self) -> &str {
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

/// Describes an attribute after removing unsupported host types.
///
/// # Examples
///
/// ```
/// # use sofi_codegen::ir::InvalidMarkupName;
/// # fn main() -> Result<(), InvalidMarkupName> {
/// use sofi_codegen::ir::{Attribute, Nullish, ValueKind, ValueType};
/// let open = Attribute {
///     name: "open".parse()?, description: None,
///     ty: ValueType { kind: ValueKind::Boolean, nullish: Nullish::Undefined },
///     dropped: None, default: None, deprecated: None,
/// };
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attribute {
    /// The attribute name.
    pub name: MarkupName,
    /// The description, when present.
    pub description: Option<String>,
    /// The renderable type and the nullish values it permits.
    pub ty: ValueType,
    /// Host members of the union omitted from server rendering, as TypeScript text.
    pub dropped: Option<String>,
    /// The default as JavaScript text; `None` for `undefined` or `null`.
    pub default: Option<String>,
    /// The deprecation marker, when present.
    pub deprecated: Option<Deprecated>,
}

/// Identifies a slot independently of its description.
///
/// # Examples
///
/// ```
/// use sofi_codegen::ir::{Slot, SlotKey};
/// assert_eq!(Slot::Default.key(), SlotKey::Default);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SlotKey<'a> {
    /// The unnamed slot, ordered before all named slots.
    Default,
    /// A slot identified by its name.
    Named(&'a str),
}

/// Describes a default or named slot available to page authors.
///
/// # Examples
///
/// ```
/// # use sofi_codegen::ir::InvalidMarkupName;
/// # fn main() -> Result<(), InvalidMarkupName> {
/// use sofi_codegen::ir::Slot;
/// let title = Slot::Named { name: "title".parse()?, description: Some("Card heading".into()) };
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Slot {
    /// The unnamed slot.
    Default,
    /// A slot with a name.
    Named {
        /// The slot name.
        name: MarkupName,
        /// Documentation, including any deprecation note.
        description: Option<String>,
    },
}

impl Slot {
    /// Returns the key used to deduplicate and compare slots.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_codegen::ir::InvalidMarkupName;
    /// # fn main() -> Result<(), InvalidMarkupName> {
    /// use sofi_codegen::ir::{Slot, SlotKey};
    /// let icon = Slot::Named { name: "icon".parse()?, description: None };
    /// assert_eq!(icon.key(), SlotKey::Named("icon"));
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn key(&self) -> SlotKey<'_> {
        match self {
            Self::Default => SlotKey::Default,
            Self::Named { name, .. } => SlotKey::Named(name.as_str()),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::ir::markup::{InvalidMarkupName, MarkupName, Slot};

    #[test]
    fn markup_names_reject_macro_delimiters() {
        assert_eq!("data-{".parse::<MarkupName>(), Err(InvalidMarkupName));
        assert_eq!("data-}".parse::<MarkupName>(), Err(InvalidMarkupName));
    }

    #[test]
    fn default_slot_precedes_named_slots() {
        let named = Slot::Named { name: "a".parse().unwrap(), description: None };
        assert!(Slot::Default.key() < named.key());
    }
}

//! What changes for Rust users between the elements of two manifests.

use core::fmt;

use crate::element::TagName;

/// Classifies whether a [`Change`] can break callers compiled against the older bindings.
///
/// # Examples
///
/// ```
/// use sofi_types::diff::Magnitude;
/// assert_ne!(Magnitude::Major, Magnitude::Minor);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Magnitude {
    /// New API only.
    Minor,
    /// Code using the old module may stop compiling or behave differently.
    Major,
}

/// One difference between two manifests as seen from the generated Rust.
///
/// # Examples
///
/// ```
/// # use sofi_types::{diff::{Change, Magnitude}, element::InvalidTagName};
/// # fn main() -> Result<(), InvalidTagName> {
/// let change = Change {
///     magnitude: Magnitude::Major,
///     tag: "x-a".parse()?,
///     message: "attribute `size` removed".to_owned(),
/// };
/// assert_eq!(change.to_string(), "major <x-a> attribute `size` removed");
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    /// Minor or major for users of the generated code.
    pub magnitude: Magnitude,
    /// The element that changed.
    pub tag: TagName,
    /// For example ``attribute `size` removed``.
    pub message: String,
}

impl fmt::Display for Change {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let magnitude = match self.magnitude {
            Magnitude::Major => "major",
            Magnitude::Minor => "minor",
        };
        write!(f, "{magnitude} <{}> {}", self.tag, self.message)
    }
}

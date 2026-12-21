//! The pins of the config file and what changed between two sets.

use core::{borrow::Borrow, fmt};

use crate::{integrity::Integrity, package_name::PackageName, range::Version};

/// One `[pins]` entry of the config file: the exact version of a package of
/// the resolved tree and the digest its tarball must have.
///
/// # Examples
///
/// ```
/// # use sofi_types::{integrity::Integrity, pin::Pin, range::{ParseError, Version}};
/// # fn main() -> Result<(), Box<dyn core::error::Error>> {
/// let pin = Pin { version: Version::parse("1.2.0")?, integrity: "sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==".parse::<Integrity>()? };
/// assert_eq!(pin.version.to_string(), "1.2.0");
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pin {
    /// The exact version.
    pub version: Version,
    /// The `sha512-<base64>` of the tarball.
    pub integrity: Integrity,
}

/// The pin of each package, by name.
///
/// # Examples
///
/// ```
/// # use sofi_types::pin::Pins;
/// assert_eq!(Pins::default().iter().count(), 0);
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, serde::Deserialize)]
#[serde(transparent)]
pub struct Pins(alloc::collections::BTreeMap<PackageName, Pin>);

impl FromIterator<(PackageName, Pin)> for Pins {
    fn from_iter<I: IntoIterator<Item = (PackageName, Pin)>>(iter: I) -> Self {
        Self(iter.into_iter().collect())
    }
}

impl IntoIterator for Pins {
    type Item = (PackageName, Pin);
    type IntoIter = alloc::collections::btree_map::IntoIter<PackageName, Pin>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}

impl Pins {
    /// The version of each pin, the preferences a resolution starts from.
    #[must_use]
    pub fn versions(&self) -> alloc::collections::BTreeMap<PackageName, Version> {
        self.0.iter().map(|(name, pin)| (name.clone(), pin.version.clone())).collect()
    }

    /// The pin of the package `name`.
    #[must_use]
    pub fn get<Q: Ord + ?Sized>(&self, name: &Q) -> Option<&Pin>
    where
        PackageName: Borrow<Q>,
    {
        self.0.get(name)
    }

    /// The name and pin of the package `name`.
    #[must_use]
    pub fn get_key_value<Q: Ord + ?Sized>(&self, name: &Q) -> Option<(&PackageName, &Pin)>
    where
        PackageName: Borrow<Q>,
    {
        self.0.get_key_value(name)
    }

    /// Whether no package is pinned.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Every pin, by name.
    pub fn iter(&self) -> impl Iterator<Item = (&PackageName, &Pin)> {
        self.0.iter()
    }

    /// What became of each pin from `self` to `new`, by name; a pin that did
    /// not change yields nothing.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_types::{integrity::Integrity, pin::{Pin, Pins}, package_name::PackageName, range::Version};
    /// # fn main() -> Result<(), Box<dyn core::error::Error>> {
    /// let pin = Pin { version: Version::parse("1.2.0")?, integrity: "sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==".parse::<Integrity>()? };
    /// let old: Pins = [("lit".parse::<PackageName>()?, pin)].into_iter().collect();
    /// assert_eq!(old.diff(&old).count(), 0);
    /// assert_eq!(old.diff(&Pins::default()).count(), 1);
    /// # Ok(())
    /// # }
    /// ```
    pub fn diff<'a>(&'a self, new: &'a Self) -> impl Iterator<Item = PinDiff> + 'a {
        let names: alloc::collections::BTreeSet<&PackageName> =
            self.0.keys().chain(new.0.keys()).collect();
        names
            .into_iter()
            .filter_map(|name| PinDiff::between(name, self.0.get(name), new.0.get(name)))
    }
}

/// What became of one pin between two sets of [`Pins`]; its `Display` is the
/// line users see.
///
/// # Examples
///
/// ```
/// # use sofi_types::{integrity::Integrity, pin::{Pin, Pins}, package_name::PackageName, range::Version};
/// # fn main() -> Result<(), Box<dyn core::error::Error>> {
/// let pin = Pin { version: Version::parse("1.2.0")?, integrity: "sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==".parse::<Integrity>()? };
/// let new: Pins = [("lit".parse::<PackageName>()?, pin)].into_iter().collect();
/// let lines: Vec<String> = Pins::default().diff(&new).map(|change| change.to_string()).collect();
/// assert_eq!(lines, ["+ lit 1.2.0"]);
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PinDiff {
    /// A pin the new set has and the old lacks.
    Added(PackageName, Pin),
    /// A pin the old set has and the new lacks.
    Removed(PackageName, Pin),
    /// The package is pinned at another version.
    Updated {
        /// The package name.
        name: PackageName,
        /// The pin in the old set.
        from: Pin,
        /// The pin in the new set.
        to: Pin,
    },
    /// The package is pinned at the same version with another integrity.
    Repacked {
        /// The package name.
        name: PackageName,
        /// The pin in the old set.
        from: Pin,
        /// The pin in the new set.
        to: Pin,
    },
}

impl PinDiff {
    /// The change of `name` from the pin `old` to the pin `new`, if any.
    fn between(name: &PackageName, old: Option<&Pin>, new: Option<&Pin>) -> Option<Self> {
        use PinDiff::{Added, Removed, Repacked, Updated};
        let name = name.clone();
        let change = match (old.cloned(), new.cloned()) {
            (None, Some(to)) => Added(name, to),
            (Some(from), None) => Removed(name, from),
            (Some(from), Some(to)) if from.version != to.version => Updated { name, from, to },
            (Some(from), Some(to)) if from != to => Repacked { name, from, to },
            _ => return None,
        };
        Some(change)
    }

    /// The package and its old and new pin, when this is a version change.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_types::{integrity::Integrity, pin::{Pin, Pins}, package_name::PackageName, range::Version};
    /// # fn main() -> Result<(), Box<dyn core::error::Error>> {
    /// let pin = Pin { version: Version::parse("1.2.0")?, integrity: "sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==".parse::<Integrity>()? };
    /// let new: Pins = [("lit".parse::<PackageName>()?, pin)].into_iter().collect();
    /// let added = Pins::default().diff(&new).next().ok_or("no change")?;
    /// assert_eq!(added.updated(), None);
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn updated(&self) -> Option<(&PackageName, &Pin, &Pin)> {
        match self {
            Self::Updated { name, from, to } => Some((name, from, to)),
            Self::Added(..) | Self::Removed(..) | Self::Repacked { .. } => None,
        }
    }

    /// Whether the pin is gone.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_types::{integrity::Integrity, pin::{Pin, Pins}, package_name::PackageName, range::Version};
    /// # fn main() -> Result<(), Box<dyn core::error::Error>> {
    /// let pin = Pin { version: Version::parse("1.2.0")?, integrity: "sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==".parse::<Integrity>()? };
    /// let old: Pins = [("lit".parse::<PackageName>()?, pin)].into_iter().collect();
    /// let removed = old.diff(&Pins::default()).next().ok_or("no change")?;
    /// assert!(removed.is_removed());
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn is_removed(&self) -> bool {
        matches!(self, Self::Removed(..))
    }
}

/// What is said of a repacked pin, after its name and version.
const REPACKED: &str = "tarball changed; its new integrity is pinned";

impl fmt::Display for PinDiff {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        use PinDiff::{Added, Removed, Repacked, Updated};
        match self {
            Added(name, pin) => write!(f, "+ {name} {}", pin.version),
            Removed(name, pin) => write!(f, "- {name} {}", pin.version),
            Updated { name, from, to } => write!(f, "~ {name} {} -> {}", from.version, to.version),
            Repacked { name, to, .. } => write!(f, "! {name}@{} {REPACKED}", to.version),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::pin::*;

    fn pin(version: &str, integrity: &str) -> Pin {
        Pin { version: Version::parse(version).unwrap(), integrity: integrity.parse().unwrap() }
    }

    fn pins(entries: &[(&str, &str, &str)]) -> Pins {
        entries
            .iter()
            .map(|(name, version, integrity)| (name.parse().unwrap(), pin(version, integrity)))
            .collect()
    }
    #[test]
    fn two_sets_of_pins_tell_what_was_added_removed_updated_and_repacked() {
        let old = pins(&[
            (
                "a",
                "1.0.0",
                "sha512-YQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==",
            ),
            (
                "b",
                "1.0.0",
                "sha512-YgAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==",
            ),
            (
                "c",
                "1.0.0",
                "sha512-YwAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==",
            ),
            (
                "d",
                "1.0.0",
                "sha512-ZAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==",
            ),
            (
                "e",
                "1.0.0",
                "sha512-ZQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==",
            ),
        ]);
        let new = pins(&[
            (
                "b",
                "1.0.0",
                "sha512-YgAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==",
            ),
            (
                "c",
                "2.0.0",
                "sha512-YzIAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==",
            ),
            (
                "d",
                "1.0.0",
                "sha512-ZDIAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==",
            ),
            (
                "e",
                "1.0.0",
                "sha512-ZQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==",
            ),
            (
                "f",
                "3.0.0",
                "sha512-ZgAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==",
            ),
        ]);
        let lines: Vec<String> = old.diff(&new).map(|change| change.to_string()).collect();
        assert_eq!(
            lines,
            [
                "- a 1.0.0",
                "~ c 1.0.0 -> 2.0.0",
                "! d@1.0.0 tarball changed; its new integrity is pinned",
                "+ f 3.0.0",
            ]
        );
    }
}

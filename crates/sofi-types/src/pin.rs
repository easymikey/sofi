//! Pinned package versions and changes between pin sets.

use alloc::{
    collections::{BTreeMap, BTreeSet, btree_map},
    sync::Arc,
};
use core::{borrow::Borrow, fmt};

use crate::{
    integrity::Integrity,
    package_name::PackageName,
    pin::PinDiff::{Added, Removed, Repacked, Updated},
    range::Version,
    record::Record,
};

/// Holds one pinned package entry: its exact version and verified tarball digest.
///
/// # Examples
///
/// ```
/// # use sofi_types::{integrity::Integrity, pin::Pin, range::Version};
/// # fn main() -> Result<(), Box<dyn core::error::Error>> {
/// # let sri = "sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==";
/// let pin = Pin { version: Version::parse("1.2.0")?, integrity: sri.parse::<Integrity>()? };
/// assert_eq!(pin.version.to_string(), "1.2.0");
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Pin {
    /// The exact version.
    pub version: Version,
    /// The `sha512-<base64>` of the tarball.
    pub integrity: Integrity,
}

impl<'de> serde::Deserialize<'de> for Pin {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Fields {
            version: Version,
            integrity: Integrity,
        }
        let Record(Fields { version, integrity }) = Record::deserialize(deserializer)?;
        Ok(Self { version, integrity })
    }
}

/// Holds the package pins from a version 1 `sofi.lock` document.
///
/// # Examples
///
/// ```
/// # use sofi_types::pin::Lockfile;
/// # fn main() -> serde_json::Result<()> {
/// let lock: Lockfile = serde_json::from_str(r#"{"version":1,"pins":{}}"#)?;
/// assert!(lock.pins.is_empty());
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
#[serde(try_from = "Record<WrittenLockfile>")]
pub struct Lockfile {
    /// Packages resolved for this project.
    pub pins: Pins,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct WrittenLockfile {
    version: u32,
    pins: Pins,
}

impl TryFrom<Record<WrittenLockfile>> for Lockfile {
    type Error = &'static str;

    fn try_from(Record(file): Record<WrittenLockfile>) -> Result<Self, Self::Error> {
        match file.version {
            1 => Ok(Self { pins: file.pins }),
            _ => Err("unsupported sofi.lock version; expected version = 1"),
        }
    }
}

/// The pin of each package, by name. Clones share the immutable map across generation jobs.
///
/// # Examples
///
/// ```
/// # use sofi_types::pin::Pins;
/// assert_eq!(Pins::default().iter().count(), 0);
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, serde::Deserialize)]
#[serde(from = "BTreeMap<PackageName, Pin>")]
pub struct Pins(Arc<BTreeMap<PackageName, Pin>>);

impl From<BTreeMap<PackageName, Pin>> for Pins {
    fn from(pins: BTreeMap<PackageName, Pin>) -> Self {
        Self(Arc::new(pins))
    }
}

impl FromIterator<(PackageName, Pin)> for Pins {
    fn from_iter<I: IntoIterator<Item = (PackageName, Pin)>>(iter: I) -> Self {
        Self(Arc::new(iter.into_iter().collect()))
    }
}

impl IntoIterator for Pins {
    type Item = (PackageName, Pin);
    type IntoIter = btree_map::IntoIter<PackageName, Pin>;

    fn into_iter(self) -> Self::IntoIter {
        Arc::unwrap_or_clone(self.0).into_iter()
    }
}

impl Pins {
    /// Extracts the pinned version of each package as resolution preferences.
    ///
    /// # Examples
    ///
    /// ```
    /// use sofi_types::pin::Pins;
    /// assert!(Pins::default().versions().is_empty());
    /// ```
    #[must_use]
    pub fn versions(&self) -> BTreeMap<PackageName, Version> {
        self.0.iter().map(|(name, pin)| (name.clone(), pin.version.clone())).collect()
    }

    /// Returns the pin recorded for `name`.
    ///
    /// # Examples
    ///
    /// ```
    /// use sofi_types::pin::Pins;
    /// assert!(Pins::default().get("lit").is_none());
    /// ```
    #[must_use]
    pub fn get<Q: Ord + ?Sized>(&self, name: &Q) -> Option<&Pin>
    where
        PackageName: Borrow<Q>,
    {
        self.0.get(name)
    }

    /// Returns the `(PackageName, Pin)` entry recorded for `name`.
    ///
    /// # Examples
    ///
    /// ```
    /// use sofi_types::pin::Pins;
    /// assert!(Pins::default().get_key_value("lit").is_none());
    /// ```
    #[must_use]
    pub fn get_key_value<Q: Ord + ?Sized>(&self, name: &Q) -> Option<(&PackageName, &Pin)>
    where
        PackageName: Borrow<Q>,
    {
        self.0.get_key_value(name)
    }

    /// Returns `true` when no package is pinned.
    ///
    /// # Examples
    ///
    /// ```
    /// use sofi_types::pin::Pins;
    /// assert!(Pins::default().is_empty());
    /// ```
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Iterates over every pin ordered by package name.
    ///
    /// # Examples
    ///
    /// ```
    /// use sofi_types::pin::Pins;
    /// assert_eq!(Pins::default().iter().count(), 0);
    /// ```
    pub fn iter(&self) -> impl Iterator<Item = (&PackageName, &Pin)> {
        self.0.iter()
    }

    /// Yields every [`PinDiff`] from `self` to `new`, treating digest changes at equal precedence as repacks.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_types::{integrity::Integrity, pin::{Pin, Pins}, package_name::PackageName, range::Version};
    /// # fn main() -> Result<(), Box<dyn core::error::Error>> {
    /// # let sri = "sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==";
    /// let pin = Pin { version: Version::parse("1.2.0")?, integrity: sri.parse::<Integrity>()? };
    /// let old: Pins = [("lit".parse::<PackageName>()?, pin)].into_iter().collect();
    /// assert_eq!(old.diff(&old).count(), 0);
    /// assert_eq!(old.diff(&Pins::default()).count(), 1);
    /// # Ok(())
    /// # }
    /// ```
    pub fn diff<'a>(&'a self, new: &'a Self) -> impl Iterator<Item = PinDiff> + 'a {
        let names: BTreeSet<&PackageName> = self.0.keys().chain(new.0.keys()).collect();
        names.into_iter().filter_map(|name| pin_change(name, self.get(name), new.get(name)))
    }
}

/// Describes how one package pin changed between two [`Pins`] sets.
///
/// # Examples
///
/// ```
/// # use sofi_types::{integrity::Integrity, pin::{Pin, Pins}, package_name::PackageName, range::Version};
/// # fn main() -> Result<(), Box<dyn core::error::Error>> {
/// # let sri = "sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==";
/// let pin = Pin { version: Version::parse("1.2.0")?, integrity: sri.parse::<Integrity>()? };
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

fn pin_change(name: &PackageName, old: Option<&Pin>, new: Option<&Pin>) -> Option<PinDiff> {
    match (old, new) {
        (None, Some(to)) => Some(Added(name.clone(), to.clone())),
        (Some(from), None) => Some(Removed(name.clone(), from.clone())),
        // Precedence ignores builds. A digest change at the same precedence is still a repack.
        (Some(from), Some(to)) if from.version == to.version && from.integrity != to.integrity => {
            Some(Repacked { name: name.clone(), from: from.clone(), to: to.clone() })
        }
        (Some(from), Some(to))
            if from.version != to.version || from.version.build() != to.version.build() =>
        {
            Some(Updated { name: name.clone(), from: from.clone(), to: to.clone() })
        }
        (None, None) | (Some(_), Some(_)) => None,
    }
}

impl PinDiff {
    /// Returns `(name, from, to)` when this diff represents a version update.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_types::{integrity::Integrity, pin::{Pin, Pins}, package_name::PackageName, range::Version};
    /// # fn main() -> Result<(), Box<dyn core::error::Error>> {
    /// # let sri = "sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==";
    /// let pin = Pin { version: Version::parse("1.2.0")?, integrity: sri.parse::<Integrity>()? };
    /// let new: Pins = [("lit".parse::<PackageName>()?, pin)].into_iter().collect();
    /// let added = Pins::default().diff(&new).next().ok_or("no change")?;
    /// assert_eq!(added.updated(), None);
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn updated(&self) -> Option<(&PackageName, &Pin, &Pin)> {
        match self {
            Updated { name, from, to } => Some((name, from, to)),
            Added(..) | Removed(..) | Repacked { .. } => None,
        }
    }

    /// Returns `true` when the pin was removed.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_types::{integrity::Integrity, pin::{Pin, Pins}, package_name::PackageName, range::Version};
    /// # fn main() -> Result<(), Box<dyn core::error::Error>> {
    /// # let sri = "sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==";
    /// let pin = Pin { version: Version::parse("1.2.0")?, integrity: sri.parse::<Integrity>()? };
    /// let old: Pins = [("lit".parse::<PackageName>()?, pin)].into_iter().collect();
    /// let removed = old.diff(&Pins::default()).next().ok_or("no change")?;
    /// assert!(removed.is_removed());
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn is_removed(&self) -> bool {
        matches!(self, Removed(..))
    }
}

const REPACKED: &str = "tarball changed; its new integrity is pinned";

impl fmt::Display for PinDiff {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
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
    use alloc::collections::BTreeMap;

    use data_encoding::BASE64;
    use proptest::{
        prelude::{Just, ProptestConfig, Strategy},
        prop_assert_eq, prop_oneof, proptest,
    };

    use crate::{
        integrity::{Algorithm, Integrity},
        package_name::PackageName,
        pin::{Pin, Pins},
        range::Version,
    };

    fn ascii_lower() -> impl Strategy<Value = char> {
        (b'a'..=b'z').prop_map(char::from)
    }

    fn ascii_upper() -> impl Strategy<Value = char> {
        (b'A'..=b'Z').prop_map(char::from)
    }

    fn ascii_digit() -> impl Strategy<Value = char> {
        (b'0'..=b'9').prop_map(char::from)
    }

    fn join_chars(chars: Vec<char>) -> String {
        chars.into_iter().collect()
    }

    fn name_part_strategy() -> impl Strategy<Value = String> {
        let head = prop_oneof![ascii_lower(), ascii_digit()];
        let tail_char = prop_oneof![
            ascii_lower(),
            ascii_upper(),
            ascii_digit(),
            Just('-'),
            Just('_'),
            Just('.'),
        ];
        (head, proptest::collection::vec(tail_char, 0..12))
            .prop_map(|(first, rest)| format!("{first}{}", join_chars(rest)))
    }

    fn package_name_strategy() -> impl Strategy<Value = PackageName> {
        prop_oneof![
            name_part_strategy(),
            (name_part_strategy(), name_part_strategy())
                .prop_map(|(scope, name)| format!("@{scope}/{name}")),
        ]
        .prop_filter_map("valid package name", |raw| raw.parse::<PackageName>().ok())
    }

    fn ident_strategy() -> impl Strategy<Value = String> {
        proptest::collection::vec(prop_oneof![ascii_lower(), ascii_digit()], 1..6)
            .prop_map(join_chars)
    }

    fn parse_generated_version(
        (major, minor, patch, pre, build): (u64, u64, u64, Option<String>, Option<String>),
    ) -> Option<Version> {
        let pre_suffix = pre.map(|p| format!("-{p}")).unwrap_or_default();
        let build_suffix = build.map(|b| format!("+{b}")).unwrap_or_default();
        Version::parse(format!("{major}.{minor}.{patch}{pre_suffix}{build_suffix}")).ok()
    }

    fn version_strategy() -> impl Strategy<Value = Version> {
        (
            0u64..100,
            0u64..100,
            0u64..100,
            proptest::option::of(ident_strategy()),
            proptest::option::of(ident_strategy()),
        )
            .prop_filter_map("valid semver", parse_generated_version)
    }

    fn parse_integrity_for(alg: Algorithm, bytes: &[u8]) -> Option<Integrity> {
        format!("{alg}-{}", BASE64.encode(bytes)).parse::<Integrity>().ok()
    }

    fn integrity_for(alg: Algorithm) -> impl Strategy<Value = Integrity> {
        proptest::collection::vec(proptest::num::u8::ANY, alg.digest_len())
            .prop_filter_map("valid SRI integrity", move |bytes| parse_integrity_for(alg, &bytes))
    }

    fn integrity_strategy() -> impl Strategy<Value = Integrity> {
        prop_oneof![Just(Algorithm::Sha256), Just(Algorithm::Sha384), Just(Algorithm::Sha512),]
            .prop_flat_map(integrity_for)
    }

    fn pin_strategy() -> impl Strategy<Value = Pin> {
        (version_strategy(), integrity_strategy())
            .prop_map(|(version, integrity)| Pin { version, integrity })
    }

    fn pins_strategy() -> impl Strategy<Value = Pins> {
        proptest::collection::btree_map(package_name_strategy(), pin_strategy(), 0..12)
            .prop_map(Pins::from)
    }

    fn pin_to_json_value(pin: &Pin) -> serde_json::Value {
        serde_json::json!({
            "version": pin.version.to_string(),
            "integrity": pin.integrity.to_string(),
        })
    }

    fn pin_to_json_string(pin: &Pin) -> String {
        pin_to_json_value(pin).to_string()
    }

    fn pins_to_json_string(pins: &Pins) -> String {
        let entries: serde_json::Map<String, serde_json::Value> = pins
            .iter()
            .map(|(name, pin)| (name.as_str().to_owned(), pin_to_json_value(pin)))
            .collect();
        serde_json::Value::Object(entries).to_string()
    }

    fn diff_patch_entry(change: crate::pin::PinDiff) -> (PackageName, Option<Pin>) {
        match change {
            crate::pin::PinDiff::Added(name, pin) => (name, Some(pin)),
            crate::pin::PinDiff::Removed(name, _) => (name, None),
            crate::pin::PinDiff::Updated { name, to, .. }
            | crate::pin::PinDiff::Repacked { name, to, .. } => (name, Some(to)),
        }
    }

    fn apply_pin_diff(old: &Pins, new: &Pins) -> Pins {
        let diffs: BTreeMap<PackageName, Option<Pin>> =
            old.diff(new).map(diff_patch_entry).collect();
        let kept: Vec<(PackageName, Pin)> = old
            .iter()
            .filter(|(name, _)| !diffs.contains_key(*name))
            .map(|(name, pin)| (name.clone(), pin.clone()))
            .collect();
        let patched = diffs.into_iter().filter_map(|(name, pin)| pin.map(|p| (name, p)));
        kept.into_iter().chain(patched).collect()
    }

    fn pin_versions(pins: &Pins) -> Vec<(&str, String)> {
        pins.iter().map(|(k, v)| (k.as_str(), v.version.to_string())).collect()
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(64))]

        #[test]
        fn pin_serializes_and_deserializes_identically(pin in pin_strategy()) {
            let encoded = pin_to_json_string(&pin);
            let decoded: Pin = serde_json::from_str(&encoded).unwrap();
            prop_assert_eq!(&decoded, &pin);
            prop_assert_eq!(decoded.version.build(), pin.version.build());
        }

        #[test]
        fn pins_serialize_and_deserialize_identically(pins in pins_strategy()) {
            let encoded = pins_to_json_string(&pins);
            let decoded: Pins = serde_json::from_str(&encoded).unwrap();
            prop_assert_eq!(&decoded, &pins);
            prop_assert_eq!(pin_versions(&decoded), pin_versions(&pins));
        }

        #[test]
        fn pins_diff_is_reflexive_and_reconciles_to_target(
            old in pins_strategy(),
            new in pins_strategy(),
        ) {
            prop_assert_eq!(old.diff(&old).count(), 0);
            let reconciled = apply_pin_diff(&old, &new);
            prop_assert_eq!(&reconciled, &new);
            prop_assert_eq!(pin_versions(&reconciled), pin_versions(&new));
        }
    }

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
    fn prioritizes_repack_over_build_metadata_change() {
        let digest = "sha256-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=";
        let other = "sha256-ungWv48Bz+pBQUDeXa4iI7ADYaOWF3qctBD/YfIAFa0=";
        let old = pins(&[("kit", "1.0.0+stored", digest)]);
        let new = pins(&[("kit", "1.0.0+published", digest)]);
        let repacked = pins(&[("kit", "1.0.0+published", other)]);

        assert_eq!(
            old.diff(&new).next().unwrap().to_string(),
            "~ kit 1.0.0+stored -> 1.0.0+published"
        );
        std::assert_matches!(
            old.diff(&repacked).next(),
            Some(crate::pin::PinDiff::Repacked { .. })
        );
        assert_eq!(old.diff(&old).count(), 0);
    }

    #[test]
    fn clones_pins_independently_of_into_iter() {
        let integrity = "sha512-YQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==";
        let original: Pins = serde_json::from_value(serde_json::json!({
            "lit": {"version": "1.0.0", "integrity": integrity}
        }))
        .unwrap();
        let job = original.clone();

        let consumed: Pins = original.into_iter().collect();

        assert_eq!(job, consumed);
        assert_eq!(job.get("lit"), Some(&pin("1.0.0", integrity)));
        assert_eq!(job.into_iter().collect::<Pins>(), consumed);
    }

    #[test]
    fn classifies_added_removed_updated_and_repacked_pins() {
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

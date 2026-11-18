//! The digest of a tarball.

use core::{fmt, str::FromStr};
use std::path::PathBuf;

use base64::{Engine as _, engine::general_purpose::STANDARD};

use crate::range::ParseError;

/// A hash algorithm of an SRI string, the weakest first so the strongest is the
/// greatest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Algorithm {
    Sha256,
    Sha384,
    Sha512,
}

impl Algorithm {
    fn named(name: &str) -> Option<Self> {
        match name {
            "sha256" => Some(Self::Sha256),
            "sha384" => Some(Self::Sha384),
            "sha512" => Some(Self::Sha512),
            _ => None,
        }
    }

    const fn name(self) -> &'static str {
        match self {
            Self::Sha256 => "sha256",
            Self::Sha384 => "sha384",
            Self::Sha512 => "sha512",
        }
    }
}

/// The strongest sha256, sha384 or sha512 hash of an SRI string; weaker
/// algorithms, such as sha1, are ignored.
///
/// # Examples
///
/// ```
/// # use sofi_types::{integrity::Integrity, range::ParseError};
/// # fn main() -> Result<(), ParseError> {
/// let integrity = "sha1-AQID sha512-AQID?opt".parse::<Integrity>()?;
/// assert_eq!(integrity.to_string(), "sha512-AQID");
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Deserialize)]
#[serde(try_from = "String")]
pub struct Integrity {
    algorithm: Algorithm,
    digest: Box<[u8]>,
}

impl TryFrom<String> for Integrity {
    type Error = ParseError;

    fn try_from(text: String) -> Result<Self, ParseError> {
        text.parse()
    }
}

impl FromStr for Integrity {
    type Err = ParseError;

    fn from_str(text: &str) -> Result<Self, ParseError> {
        text.split_whitespace()
            .filter_map(Self::hash)
            .max()
            .ok_or_else(|| ParseError::Integrity { text: text.to_owned() })
    }
}

impl fmt::Display for Integrity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}-{}", self.algorithm.name(), STANDARD.encode(&self.digest))
    }
}

impl Integrity {
    /// The hash of one SRI token, `<algorithm>-<base64>` with optional `?options`.
    fn hash(token: &str) -> Option<Self> {
        let (name, base64) = token.split('?').next()?.split_once('-')?;
        let digest = STANDARD.decode(base64).ok().filter(|bytes| !bytes.is_empty())?;
        Some(Self { algorithm: Algorithm::named(name)?, digest: digest.into() })
    }

    /// Where a store keeps the package of this hash: the algorithm, then the
    /// digest in lowercase hex, which has no `/` or `+`.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_types::{integrity::Integrity, range::ParseError};
    /// # fn main() -> Result<(), ParseError> {
    /// let path = "sha512-AQID".parse::<Integrity>()?.cache_path();
    /// assert_eq!(path, std::path::Path::new("sha512").join("010203"));
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn cache_path(&self) -> PathBuf {
        let hex = (self.digest.iter())
            .flat_map(|byte| [byte >> 4, byte & 15])
            .filter_map(|nibble| char::from_digit(u32::from(nibble), 16))
            .collect::<String>();
        PathBuf::from(self.algorithm.name()).join(hex)
    }
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::*;

    #[rstest]
    #[case::sha512("sha512-YWJj", "sha512-YWJj")]
    #[case::sha1_dropped("sha1-eA== sha512-YWJj", "sha512-YWJj")]
    #[case::sha256("sha256-YWJj", "sha256-YWJj")]
    #[case::strongest("sha1-eA== sha256-YWJj sha512-YWJk?opt sha384-YWJl", "sha512-YWJk")]
    fn an_integrity_keeps_the_strongest_hash(#[case] text: &str, #[case] kept: &str) {
        let integrity = text.parse::<Integrity>().unwrap();
        assert_eq!(integrity.to_string(), kept);
        assert_eq!(integrity, kept.parse().unwrap());
    }

    #[rstest]
    fn an_integrity_needs_a_sha256_or_stronger_digest(
        #[values("sha1-YWJj", "sha512-", "sha512-x", "")] text: &str,
    ) {
        assert_eq!(
            text.parse::<Integrity>().unwrap_err().to_string(),
            format!("{text} has no sha256, sha384 or sha512 digest")
        );
    }

    #[test]
    fn a_cache_path_is_the_algorithm_and_the_hex_of_the_digest() {
        let sri = "sha512-3a81oZNherrMQXNJriBBMRLm+k6JqX6iCp7u5ktV05ohkpkqJ0/BqDa6PCOj/uu9RU1EI2Q86A4qmslPpUyknw==";
        assert_eq!(
            sri.parse::<Integrity>().unwrap().cache_path(),
            std::path::Path::new(
                "sha512/ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f"
            )
        );
    }
}

//! Tarball integrity digests.

use alloc::collections::BTreeSet;
use core::{fmt, str::FromStr};
use std::path::PathBuf;

use data_encoding::{BASE64, HEXLOWER};

use crate::range::ParseError;

/// A hash algorithm of an SRI string, the weakest first so the strongest is the
/// greatest.
///
/// # Examples
///
/// ```
/// # use sofi_types::integrity::Algorithm;
/// assert!(Algorithm::Sha256 < Algorithm::Sha512);
/// assert_eq!(Algorithm::Sha384.to_string(), "sha384");
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Algorithm {
    /// A digest of 32 bytes.
    Sha256,
    /// A digest of 48 bytes.
    Sha384,
    /// A digest of 64 bytes.
    Sha512,
}

impl Algorithm {
    fn from_name(name: &str) -> Option<Self> {
        match name {
            "sha256" => Some(Self::Sha256),
            "sha384" => Some(Self::Sha384),
            "sha512" => Some(Self::Sha512),
            _ => None,
        }
    }

    /// The bytes of a digest of this algorithm.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_types::integrity::Algorithm;
    /// assert_eq!(Algorithm::Sha384.digest_len(), 48);
    /// ```
    #[must_use]
    pub const fn digest_len(self) -> usize {
        match self {
            Self::Sha256 => 32,
            Self::Sha384 => 48,
            Self::Sha512 => 64,
        }
    }
}

impl fmt::Display for Algorithm {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Sha256 => "sha256",
            Self::Sha384 => "sha384",
            Self::Sha512 => "sha512",
        })
    }
}

/// The hash of the strongest sha256, sha384 or sha512 algorithm of an SRI
/// string, which names the package in a store; weaker algorithms, such as sha1,
/// are ignored, and two different digests of the strongest algorithm are
/// refused, since a tarball matching either would be stored under the one
/// directory of the other.
///
/// # Examples
///
/// ```
/// # use sofi_types::{integrity::Integrity, range::ParseError};
/// # fn main() -> Result<(), ParseError> {
/// let sha256 = "sha256-YWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWE=";
/// let integrity = format!("sha1-AQID {sha256}").parse::<Integrity>()?;
/// assert_eq!(integrity.to_string(), sha256);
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
        let hashes = (text.split_whitespace())
            .filter_map(|token| Self::parse_token(token).transpose())
            .collect::<Result<Vec<_>, _>>()?;
        Self::strongest(hashes, text)
    }
}

impl fmt::Display for Integrity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}-{}", self.algorithm, BASE64.encode(&self.digest))
    }
}

impl Integrity {
    /// The hash of one SRI token, `<algorithm>-<base64>` with optional `?options`;
    /// none when the algorithm is unknown or weaker than sha256, or the base64
    /// is not one.
    fn parse_token(token: &str) -> Result<Option<Self>, ParseError> {
        Self::decode_token(token)
            .map(|(algorithm, digest)| Self::from_digest(token, algorithm, digest))
            .transpose()
    }

    /// The hash of `token` when `digest` is as long as `algorithm` makes it.
    fn from_digest(token: &str, algorithm: Algorithm, digest: Vec<u8>) -> Result<Self, ParseError> {
        let found = digest.len();
        let error = ParseError::IntegrityLength { text: token.to_owned(), algorithm, found };
        (algorithm.digest_len() == found)
            .then(|| Self { algorithm, digest: digest.into() })
            .ok_or(error)
    }

    /// The algorithm and the decoded digest of one SRI token, of whatever length.
    fn decode_token(token: &str) -> Option<(Algorithm, Vec<u8>)> {
        // BASE64 accepts concatenated padded inputs, but SRI permits only one digest.
        let (name, base64) = token
            .split('?')
            .next()?
            .split_once('-')
            .filter(|(_, digest)| !digest.trim_end_matches('=').contains('='))?;
        let digest = BASE64.decode(base64.as_bytes()).ok().filter(|bytes| !bytes.is_empty())?;
        Some((Algorithm::from_name(name)?, digest))
    }

    /// The one hash of the strongest algorithm of `hashes`, the SRI string `text`;
    /// an error without any hash or with two different ones of that algorithm.
    fn strongest(hashes: Vec<Self>, text: &str) -> Result<Self, ParseError> {
        let algorithm = hashes
            .iter()
            .map(Self::algorithm)
            .max()
            .ok_or_else(|| ParseError::Integrity { text: text.to_owned() })?;
        let digests = hashes
            .into_iter()
            .filter(|hash| hash.algorithm == algorithm)
            .map(|hash| hash.digest)
            .collect::<BTreeSet<_>>();
        match <[_; 1]>::try_from(digests.into_iter().collect::<Vec<_>>()) {
            Ok([digest]) => Ok(Self { algorithm, digest }),
            Err(_) => Err(ParseError::IntegrityAmbiguous { text: text.to_owned(), algorithm }),
        }
    }

    /// The algorithm of the hashes.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_types::{integrity::{Algorithm, Integrity}, range::ParseError};
    /// # fn main() -> Result<(), ParseError> {
    /// let integrity = "sha256-YWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWE=".parse::<Integrity>()?;
    /// assert_eq!(integrity.algorithm(), Algorithm::Sha256);
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub const fn algorithm(&self) -> Algorithm {
        self.algorithm
    }

    /// The digest a tarball must have.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_types::{integrity::Integrity, range::ParseError};
    /// # fn main() -> Result<(), ParseError> {
    /// let integrity = "sha256-YWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWE=".parse::<Integrity>()?;
    /// assert_eq!(integrity.digest(), &[b'a'; 32][..]);
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn digest(&self) -> &[u8] {
        &self.digest
    }

    /// Where a store keeps the package of this hash: the algorithm, then the
    /// digest in lowercase hex, which has no `/` or `+`.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_types::{integrity::Integrity, range::ParseError};
    /// # fn main() -> Result<(), ParseError> {
    /// let sri = "sha256-YWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWE=";
    /// let path = sri.parse::<Integrity>()?.cache_path();
    /// assert_eq!(path, std::path::Path::new("sha256").join("61".repeat(32)));
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn cache_path(&self) -> PathBuf {
        let hex = HEXLOWER.encode(&self.digest);
        PathBuf::from(self.algorithm.to_string()).join(hex)
    }
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use crate::{
        integrity::{Algorithm, Integrity},
        range::ParseError,
    };

    #[rstest]
    #[case::sha512(
        "sha512-YWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYQ==",
        "sha512-YWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYQ=="
    )]
    #[case::sha1_dropped(
        "sha1-eA== sha384-YWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFh",
        "sha384-YWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFh"
    )]
    #[case::sha256(
        "sha256-YWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWE=",
        "sha256-YWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWE="
    )]
    #[case::strongest(
        "sha1-eA== sha256-YWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWE= sha512-YmJiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYg==?opt sha384-YWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFh",
        "sha512-YmJiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYg=="
    )]
    #[case::the_same_digest_twice(
        "sha256-YWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWE= sha256-YWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWE=",
        "sha256-YWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWE="
    )]
    fn an_integrity_keeps_the_strongest_hashes(#[case] text: &str, #[case] kept: &str) {
        let integrity = text.parse::<Integrity>().unwrap();
        assert_eq!(integrity.to_string(), kept);
        assert_eq!(integrity, kept.parse().unwrap());
    }

    #[test]
    fn two_digests_of_the_strongest_algorithm_cannot_share_a_directory() {
        let real = "sha512-3a81oZNherrMQXNJriBBMRLm+k6JqX6iCp7u5ktV05ohkpkqJ0/BqDa6PCOj/uu9RU1EI2Q86A4qmslPpUyknw==";
        let hostile = "sha512-YWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYQ==";
        let text = format!("{real} {hostile}");
        assert_eq!(
            text.parse::<Integrity>().unwrap_err(),
            ParseError::IntegrityAmbiguous { text, algorithm: Algorithm::Sha512 }
        );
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

    #[rstest]
    #[case::empty("")]
    #[case::invalid_symbol("!Q==")]
    #[case::missing_padding("YQ")]
    #[case::extra_padding("YQ===")]
    #[case::nonzero_trailing_bits("YR==")]
    #[case::interior_padding("YQ==YQ==")]
    fn malformed_digests_are_ignored_before_checking_length(#[case] digest: &str) {
        let token = format!("sha512-{digest}");
        let valid = "sha256-YWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWE=";
        assert_eq!(format!("{token} {valid}").parse::<Integrity>().unwrap().to_string(), valid);
        assert_eq!(token.parse::<Integrity>(), Err(ParseError::Integrity { text: token }));
    }

    #[rstest]
    #[case::sha512("sha512-AQID", "sha512 digest of 3 bytes, not 64")]
    #[case::sha384(
        "sha384-YWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWE=",
        "sha384 digest of 32 bytes, not 48"
    )]
    #[case::beside_a_valid_hash(
        "sha256-YWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWE= sha256-AQID",
        "sha256 digest of 3 bytes, not 32"
    )]
    fn a_digest_has_the_length_of_its_algorithm(#[case] text: &str, #[case] digest_length: &str) {
        let error = text.parse::<Integrity>().unwrap_err().to_string();
        assert!(error.ends_with(&format!("has a {digest_length}")), "{error}");
    }

    #[rstest]
    #[case::sha256_leading_zeros(
        "sha256-AAoJ/wAKCf8ACgn/AAoJ/wAKCf8ACgn/AAoJ/wAKCf8=",
        "sha256/000a09ff000a09ff000a09ff000a09ff000a09ff000a09ff000a09ff000a09ff"
    )]
    #[case::sha512(
        "sha512-3a81oZNherrMQXNJriBBMRLm+k6JqX6iCp7u5ktV05ohkpkqJ0/BqDa6PCOj/uu9RU1EI2Q86A4qmslPpUyknw==",
        "sha512/ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f"
    )]
    fn a_cache_path_is_the_algorithm_and_the_hex_of_the_digest(
        #[case] sri: &str,
        #[case] path: &str,
    ) {
        assert_eq!(sri.parse::<Integrity>().unwrap().cache_path(), std::path::Path::new(path));
    }
}

//! Ranges, and the error of every text that is not a name, range, digest or URL.

use core::str::FromStr;

// Already parsed and `Ord`; a wrapper would only forward.
pub use nodejs_semver::Version;

use crate::integrity::Algorithm;
#[cfg(feature = "config")]
use crate::registry_url::RedactedUrl;

// Values pasted into the wrong configuration field can still contain URL
// credentials. Keep the original value for API callers, not for display.
pub(crate) fn diagnostic_value(text: &str) -> &str {
    let userinfo = text.rsplit_once('@').is_some_and(|(user, _)| user.contains(':'));
    if userinfo || (text.contains("//") && text.contains(['@', '?', '#'])) {
        "<redacted URL>"
    } else {
        text
    }
}

/// Describes why text failed to parse as a package name, semver range, SRI digest, or registry URL.
///
/// Without the `config` feature this enum is `#[non_exhaustive]` so Cargo feature unification stays compatible.
///
/// # Examples
///
/// ```
/// use sofi_types::range::{ParseError, Range};
/// assert!(matches!("latest".parse::<Range>(), Err(ParseError::Range { .. })));
/// ```
///
/// ```compile_fail,E0004
/// use sofi_types::range::ParseError;
/// fn classify(error: ParseError) {
///     match error {
///         ParseError::PackageName { .. } | ParseError::Range { .. }
///         | ParseError::Integrity { .. } | ParseError::IntegrityLength { .. }
///         | ParseError::IntegrityAmbiguous { .. } => (),
///     }
/// }
/// ```
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[cfg_attr(not(feature = "config"), non_exhaustive)]
pub enum ParseError {
    /// The text is not a package name.
    #[error("{} is not a package name", diagnostic_value(.text))]
    PackageName {
        /// The refused text.
        text: String,
    },
    /// The text is not an npm range.
    #[error("{} is not an npm range", diagnostic_value(.text))]
    Range {
        /// The refused text.
        text: String,
    },
    /// The text has no sha256, sha384 or sha512 digest.
    #[error("{text} has no sha256, sha384 or sha512 digest")]
    Integrity {
        /// The refused text.
        text: String,
    },
    /// The digest of the hash is not as long as its algorithm makes it.
    #[error("{text} has a {algorithm} digest of {found} bytes, not {}", algorithm.digest_len())]
    IntegrityLength {
        /// The refused hash.
        text: String,
        /// The algorithm of the hash.
        algorithm: Algorithm,
        /// The bytes of the digest.
        found: usize,
    },
    /// The text has two different digests of its strongest algorithm.
    #[error("{text} has several {algorithm} digests, and a package has one")]
    IntegrityAmbiguous {
        /// The refused text.
        text: String,
        /// The strongest algorithm of the text.
        algorithm: Algorithm,
    },
    /// The text is not a URL.
    #[cfg(feature = "config")]
    #[error("{url} is not a URL")]
    Url {
        /// The refused text, without the credential.
        url: RedactedUrl,
        /// What is wrong with it.
        #[source]
        reason: url::ParseError,
    },
    /// The URL is neither https nor local http.
    #[cfg(feature = "config")]
    #[error("{url} is not an https URL")]
    UnsupportedOrigin {
        /// The refused URL.
        url: RedactedUrl,
    },
    /// The URL is http to a remote host.
    #[cfg(feature = "config")]
    #[error("{url} would send the token unencrypted")]
    Insecure {
        /// The refused URL.
        url: RedactedUrl,
    },
    /// The registry base URL contains a query or fragment.
    #[cfg(feature = "config")]
    #[error("registry URL {url} contains a query or fragment")]
    RegistryQueryOrFragment {
        /// The registry address with sensitive parts removed.
        url: RedactedUrl,
    },
    /// The URL carries a user name or password.
    #[cfg(feature = "config")]
    #[error("the URL {url} carries a user name or password")]
    Credentials {
        /// The refused URL, without the credential.
        url: RedactedUrl,
    },
}

impl ParseError {
    /// Returns the stable diagnostic code for this failure.
    ///
    /// # Examples
    ///
    /// ```
    /// use sofi_types::range::ParseError;
    /// assert_eq!(ParseError::Range { text: "x".into() }.diagnostic_code(), "SOFI0251");
    /// ```
    #[must_use]
    pub const fn diagnostic_code(&self) -> &'static str {
        match self {
            Self::PackageName { .. } => "SOFI0250",
            Self::Range { .. } => "SOFI0251",
            Self::Integrity { .. } => "SOFI0252",
            Self::IntegrityLength { .. } => "SOFI0253",
            Self::IntegrityAmbiguous { .. } => "SOFI0254",
            #[cfg(feature = "config")]
            Self::Url { .. } => "SOFI0255",
            #[cfg(feature = "config")]
            Self::UnsupportedOrigin { .. } => "SOFI0256",
            #[cfg(feature = "config")]
            Self::Insecure { .. } => "SOFI0257",
            #[cfg(feature = "config")]
            Self::RegistryQueryOrFragment { .. } => "SOFI0258",
            #[cfg(feature = "config")]
            Self::Credentials { .. } => "SOFI0259",
        }
    }
}

/// Holds a parsed npm semver range alongside its original text spelling.
///
/// # Examples
///
/// ```
/// # use sofi_types::range::{ParseError, Range};
/// # fn main() -> Result<(), ParseError> {
/// let range: Range = "^2.1".parse()?;
/// assert_eq!(range.to_string(), "^2.1");
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone)]
pub struct Range {
    value: nodejs_semver::Range,
    repr: Box<str>,
}

impl FromStr for Range {
    type Err = ParseError;

    fn from_str(text: &str) -> Result<Self, ParseError> {
        nodejs_semver::Range::parse(text)
            .map(|value| Self { value, repr: text.into() })
            .map_err(|_| ParseError::Range { text: text.to_owned() })
    }
}

impl TryFrom<&str> for Range {
    type Error = ParseError;

    fn try_from(text: &str) -> Result<Self, ParseError> {
        text.parse()
    }
}

impl TryFrom<String> for Range {
    type Error = ParseError;

    fn try_from(text: String) -> Result<Self, ParseError> {
        match nodejs_semver::Range::parse(&text) {
            Ok(value) => Ok(Self { value, repr: text.into() }),
            Err(_) => Err(ParseError::Range { text }),
        }
    }
}

impl Range {
    /// Whether `version` satisfies the range.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_types::range::{Range, ParseError, Version};
    /// # fn main() -> Result<(), Box<dyn core::error::Error>> {
    /// let range = "^2".parse::<Range>()?;
    /// assert!(range.allows(&"2.1.0".parse::<Version>()?));
    /// assert!(!range.allows(&"3.0.0".parse::<Version>()?));
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn allows(&self, version: &Version) -> bool {
        version.satisfies(&self.value)
    }

    /// The range as written.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_types::range::{Range, ParseError};
    /// # fn main() -> Result<(), ParseError> {
    /// assert_eq!("^2".parse::<Range>()?.as_str(), "^2");
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.repr
    }
}

// By text: two spellings of one range stay two requirements in a conflict message.
impl PartialEq for Range {
    fn eq(&self, other: &Self) -> bool {
        self.repr == other.repr
    }
}

impl Eq for Range {}

impl_str_newtype!(@str_traits Range);

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use crate::range::Range;

    #[rstest]
    #[case::caret("^2")]
    #[case::compound(">=1 <3 || 4.x")]
    #[case::wildcard("*")]
    fn parses_npm_semver_ranges(#[case] text: &str) {
        let range: Range = text.parse().unwrap();

        assert_eq!(range.to_string(), text);
    }

    #[rstest]
    #[case::word("banana")]
    #[case::workspace("workspace:*")]
    #[case::file("file:../kit")]
    #[case::git("git+https://x.dev/kit.git")]
    #[case::dist_tag("latest")]
    fn rejects_malformed_ranges(#[case] text: &str) {
        let err = text.parse::<Range>().unwrap_err();

        assert_eq!(err.to_string(), format!("{text} is not an npm range"));
    }
}

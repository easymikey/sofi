//! Ranges, and the error of every text that is not a name, range, digest or URL.

use core::{fmt, str::FromStr};

use crate::integrity::Algorithm;

#[cfg(feature = "config")]
use crate::registry_url::RedactedUrl;

// Already parsed and `Ord`; a wrapper would only forward.
pub use nodejs_semver::Version;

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

/// Why a text is not a name, range, digest or URL of this module.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[cfg_attr(feature = "config", derive(miette::Diagnostic))]
pub enum ParseError {
    /// The text is not a package name.
    #[error("{} is not a package name", diagnostic_value(.text))]
    #[cfg_attr(feature = "config", diagnostic(code(SOFI0250)))]
    PackageName {
        /// The refused text.
        text: String,
    },
    /// The text is not an npm range.
    #[error("{} is not an npm range", diagnostic_value(.text))]
    #[cfg_attr(feature = "config", diagnostic(code(SOFI0251)))]
    Range {
        /// The refused text.
        text: String,
    },
    /// The text has no sha256, sha384 or sha512 digest.
    #[error("{text} has no sha256, sha384 or sha512 digest")]
    #[cfg_attr(feature = "config", diagnostic(code(SOFI0252)))]
    Integrity {
        /// The refused text.
        text: String,
    },
    /// The digest of the hash is not as long as its algorithm makes it.
    #[error("{text} has a {algorithm} digest of {found} bytes, not {}", algorithm.digest_len())]
    #[cfg_attr(feature = "config", diagnostic(code(SOFI0253)))]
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
    #[cfg_attr(feature = "config", diagnostic(code(SOFI0254)))]
    IntegrityAmbiguous {
        /// The refused text.
        text: String,
        /// The strongest algorithm of the text.
        algorithm: Algorithm,
    },
    /// The text is not a URL.
    #[cfg(feature = "config")]
    #[error("{url} is not a URL")]
    #[cfg_attr(feature = "config", diagnostic(code(SOFI0255)))]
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
    #[cfg_attr(
        feature = "config",
        diagnostic(code(SOFI0256), help("start the URL with https, as in https://npm.acme.dev"))
    )]
    UnsupportedOrigin {
        /// The refused URL.
        url: RedactedUrl,
    },
    /// The URL is http to a remote host.
    #[cfg(feature = "config")]
    #[error("{url} would send the token unencrypted")]
    #[cfg_attr(
        feature = "config",
        diagnostic(
            code(SOFI0257),
            help("use https, or http only for localhost, 127.0.0.1 or [::1]")
        )
    )]
    Insecure {
        /// The refused URL.
        url: RedactedUrl,
    },
    /// The registry base URL contains a query or fragment.
    #[cfg(feature = "config")]
    #[error("registry URL {url} contains a query or fragment")]
    #[cfg_attr(feature = "config", diagnostic(code(SOFI0258)))]
    RegistryQueryOrFragment {
        /// The registry address with sensitive parts removed.
        url: RedactedUrl,
    },
    /// The URL carries a user name or password.
    #[cfg(feature = "config")]
    #[error("the URL {url} carries a user name or password")]
    #[cfg_attr(
        feature = "config",
        diagnostic(
            code(SOFI0259),
            help("remove the user name and password, and put a token in .npmrc")
        )
    )]
    Credentials {
        /// The refused URL, without the credential.
        url: RedactedUrl,
    },
}

/// An npm range as written (`^2`) and parsed; Display gives the text, as
/// error messages need.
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

impl fmt::Display for Range {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.repr)
    }
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use crate::range::Range;

    #[rstest]
    fn a_range_is_what_npm_reads(#[values("^2", ">=1 <3 || 4.x", "*")] text: &str) {
        assert_eq!(text.parse::<Range>().unwrap().to_string(), text);
    }

    #[rstest]
    fn what_npm_does_not_read_is_no_range(
        #[values("banana", "workspace:*", "file:../kit", "git+https://x.dev/kit.git", "latest")]
        text: &str,
    ) {
        assert_eq!(
            text.parse::<Range>().unwrap_err().to_string(),
            format!("{text} is not an npm range")
        );
    }
}

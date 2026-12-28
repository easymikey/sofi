//! Redacted registry credentials.
//!
//! `Debug` prints `<hidden>`. Only the shell needs [`Bearer::expose`].

use core::fmt;

/// A value whose `Debug` output is redacted as `<hidden>`.
///
/// # Examples
///
/// ```
/// # use sofi_core::secret::Secret;
/// let s = Secret::new("s3cret");
/// assert_eq!(format!("{s:?}"), "Secret(<hidden>)");
/// assert_eq!(*s.expose(), "s3cret");
/// ```
#[derive(Clone, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Secret<T>(T);

impl<T> Secret<T> {
    /// Wraps `value` so `Debug` hides it.
    #[must_use]
    pub const fn new(value: T) -> Self {
        Self(value)
    }

    /// Returns a reference to the underlying secret value.
    #[must_use]
    pub const fn expose(&self) -> &T {
        &self.0
    }
}

impl<T> From<T> for Secret<T> {
    fn from(value: T) -> Self {
        Self::new(value)
    }
}

impl<T> fmt::Debug for Secret<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Secret").field(&format_args!("<hidden>")).finish()
    }
}

/// The `Authorization` header value of a registry token. `Debug` hides the token.
///
/// # Examples
///
/// ```
/// # use sofi_core::secret::Bearer;
/// let bearer = Bearer::new("Bearer s3cret".to_owned());
/// assert_eq!(format!("{bearer:?}"), "Bearer(Secret(<hidden>))");
/// assert_eq!(bearer.expose(), "Bearer s3cret");
/// ```
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Bearer(Secret<String>);

impl Bearer {
    /// The header value, `Bearer ` and the token.
    #[must_use]
    pub const fn new(text: String) -> Self {
        Self(Secret::new(text))
    }

    /// The header value itself, for the request.
    #[must_use]
    pub fn expose(&self) -> &str {
        self.0.expose()
    }
}

#[cfg(test)]
mod tests {
    use crate::secret::{Bearer, Secret};

    #[test]
    fn a_token_never_prints() {
        let secret = Secret::new("s3cret");
        let bearer = Bearer::new("Bearer s3cret".to_owned());
        let shown = format!("{secret:?} {secret:#?} {bearer:?} {bearer:#?}");
        assert!(!shown.contains("s3cret"), "{shown}");
        assert!(shown.contains("Secret(<hidden>)"), "{shown}");
    }
}

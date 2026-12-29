//! Stable error codes and short, context-specific hints for the CLI and build adapter.

use alloc::borrow::Cow;

use sofi_types::range::ParseError;

/// Identifies an error in Cargo build diagnostics.
///
/// # Examples
/// ```
/// use sofi_core::diagnostics::for_error;
/// let error = sofi_core::config::Error::TwoSources;
/// assert_eq!(for_error(&error).map(|id| id.code), Some("SOFI0213"));
/// ```
#[derive(Debug)]
pub struct Entry {
    /// Stable error identifier.
    pub code: &'static str,
}

/// Returns the code used by the build adapter for this error.
///
/// # Examples
/// ```
/// use sofi_core::diagnostics::for_error;
/// assert!(for_error(&sofi_core::config::Error::NoSource).is_some());
/// ```
#[must_use]
pub fn for_error(error: &dyn Diagnostic) -> Option<&'static Entry> {
    error.details().entry
}

/// Supplies a diagnostic code and an optional remediation alongside the standard error chain.
///
/// # Examples
/// ```
/// use sofi_core::diagnostics::Diagnostic as _;
/// assert_eq!(sofi_core::config::Error::NoSource.code(), Some("SOFI0211"));
/// ```
pub trait Diagnostic: core::error::Error {
    /// Describes the error without rendering it.
    fn details(&self) -> Details<'_>;

    /// Returns the stable error identifier.
    fn code(&self) -> Option<&'static str> {
        self.details().entry.map(|entry| entry.code)
    }

    /// Returns a suggestion for this particular error.
    fn help(&self) -> Option<Cow<'_, str>> {
        self.details().help
    }
}

/// Holds the diagnostic information attached to one error.
///
/// # Examples
/// ```
/// use sofi_core::diagnostics::Diagnostic as _;
/// let details = sofi_core::config::Error::NoSource.details();
/// assert!(details.help.is_some());
/// ```
#[derive(Debug, Default)]
pub struct Details<'a> {
    /// Stable code if available.
    pub entry: Option<&'static Entry>,
    /// Suggested next step.
    pub help: Option<Cow<'a, str>>,
}

impl<'a> Details<'a> {
    pub(crate) const fn coded(entry: &'static Entry) -> Self {
        Self { entry: Some(entry), help: None }
    }

    pub(crate) fn with_help(self, hint: impl Into<Cow<'a, str>>) -> Self {
        Self { help: Some(hint.into()), ..self }
    }
}

macro_rules! coded {
    ($code:literal, $hint:expr $(,)?) => {
        $crate::diagnostics::coded!($code).with_help($hint)
    };
    ($code:literal) => {
        $crate::diagnostics::Details::coded(&$crate::diagnostics::Entry { code: $code })
    };
}
pub(crate) use coded;

impl Diagnostic for ParseError {
    fn details(&self) -> Details<'_> {
        match self {
            Self::PackageName { .. } => coded!("SOFI0250"),
            Self::Range { .. } => coded!("SOFI0251"),
            Self::Integrity { .. } => coded!("SOFI0252"),
            Self::IntegrityLength { .. } => coded!("SOFI0253"),
            Self::IntegrityAmbiguous { .. } => coded!("SOFI0254"),
            Self::Url { .. } => coded!("SOFI0255"),
            Self::UnsupportedOrigin { .. } => coded!("SOFI0256", "use an HTTPS registry URL"),
            Self::Insecure { .. } => coded!("SOFI0257", "use HTTPS outside localhost"),
            Self::RegistryQueryOrFragment { .. } => coded!("SOFI0258"),
            Self::Credentials { .. } => coded!(
                "SOFI0259",
                "remove the user name and password; set SOFI_REGISTRY_TOKEN or SOFI_REGISTRIES_<NAME>_TOKEN",
            ),
        }
    }
}

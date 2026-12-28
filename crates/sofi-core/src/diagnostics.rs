//! Stable diagnostic codes and their explanations for the CLI and reference pages.

use alloc::borrow::Cow;

use sofi_types::{import_base::ImportBaseProblem, range::ParseError};

mod cli;
mod commands;
mod config;
mod delivery;
mod findings;
mod generation;
mod invocation;
mod registry;

/// Describes one diagnostic without including data from a particular run.
///
/// # Examples
///
/// ```
/// # use sofi_core::diagnostics::{Entry, lookup};
/// # fn example() -> Option<()> {
/// let entry: &Entry = lookup("SOFI0002")?;
/// let related = lookup(entry.related.first()?)?;
/// assert_eq!(related.title, "Invalid command arguments");
/// # Some(())
/// # }
/// # assert_eq!(example(), Some(()));
/// ```
#[derive(Debug)]
pub struct Entry {
    /// Stable identifier consisting of `SOFI` and four decimal digits.
    pub code: &'static str,
    /// Short description for lists and cross references.
    pub title: &'static str,
    /// A next step suitable for the terminal.
    pub help: &'static str,
    /// Why the diagnostic occurs and how to address it.
    pub explanation: &'static str,
    /// Plain text example of the problematic input.
    pub incorrect: &'static str,
    /// Corrected version of the same example.
    pub correct: &'static str,
    /// Other diagnostic codes whose titles can be resolved with [`lookup`].
    pub related: &'static [&'static str],
}

// The allocation tests enforce strict ordering across section boundaries.
static SECTIONS: &[&[Entry]] = &[
    invocation::ENTRIES,
    config::ENTRIES,
    registry::ENTRIES,
    generation::ENTRIES,
    findings::ENTRIES,
    delivery::ENTRIES,
    commands::ENTRIES,
    cli::ENTRIES,
];

/// Lists active diagnostics in ascending code order.
///
/// # Examples
///
/// ```
/// # use sofi_core::diagnostics::entries;
/// let codes = entries().map(|entry| entry.code);
/// assert!(codes.is_sorted());
/// ```
pub fn entries() -> impl Iterator<Item = &'static Entry> {
    SECTIONS.iter().copied().flatten()
}

/// Finds an exact, case-sensitive code or returns `None` for an unknown or retired code.
///
/// # Examples
///
/// ```
/// # use sofi_core::diagnostics::lookup;
/// assert_eq!(lookup("SOFI0001").map(|entry| entry.title), Some("Invalid command arguments"));
/// assert!(lookup("sofi0001").is_none());
/// ```
#[must_use]
pub fn lookup(code: &str) -> Option<&'static Entry> {
    let section_index =
        SECTIONS.partition_point(|section| section.last().is_none_or(|last| last.code < code));
    let section = SECTIONS.get(section_index)?;
    let index = section.binary_search_by(|entry| entry.code.cmp(code)).ok()?;
    section.get(index)
}

/// Finds the first registered diagnostic on an error or its diagnostic sources.
///
/// # Examples
///
/// ```
/// # use sofi_core::{diagnostics, file};
/// let error = file::Error::Missing { path: "sofi.toml".into() };
/// assert_eq!(diagnostics::for_error(&error).map(|entry| entry.code), Some("SOFI0105"));
/// ```
#[must_use]
pub fn for_error(error: &dyn Diagnostic) -> Option<&'static Entry> {
    core::iter::successors(Some(error), |cause| cause.diagnostic_source())
        .find_map(|cause| lookup(cause.code()?))
}

/// Short help for records emitted directly by commands rather than the CLI renderer.
pub(crate) fn help(code: &str) -> &'static str {
    lookup(code).map(|entry| entry.help).unwrap_or_default()
}

/// Stable, renderer-independent information for a typed error.
///
/// # Examples
/// ```
/// use sofi_core::{diagnostics::Diagnostic, file};
/// let missing = file::Error::Missing { path: "sofi.toml".into() };
/// assert_eq!(missing.code(), Some("SOFI0105"));
/// ```
pub trait Diagnostic: core::error::Error {
    /// Describes this error without erasing its typed sources.
    fn details(&self) -> Details<'_>;
    /// Returns the stable code if this node has one.
    fn code(&self) -> Option<&'static str> {
        self.details().code
    }
    /// Returns any native, possibly context-specific hint.
    fn help(&self) -> Option<Cow<'_, str>> {
        self.details().help
    }
    /// Returns a cause with diagnostic information, in preference to the standard source.
    fn diagnostic_source(&self) -> Option<&dyn Diagnostic> {
        self.details().cause
    }
    /// Returns independent errors reported together, in input order.
    fn related(&self) -> Option<Box<dyn Iterator<Item = &dyn Diagnostic> + '_>> {
        self.details().related
    }
}

/// Metadata for a diagnostic node. A missing code or help may be supplied by a cause.
///
/// # Examples
/// ```
/// use sofi_core::{diagnostics::Diagnostic, file};
/// let missing = file::Error::Missing { path: "sofi.toml".into() };
/// assert!(!missing.details().warning);
/// ```
#[derive(Default)]
pub struct Details<'a> {
    /// Stable identifier for lookup in the catalog.
    pub code: Option<&'static str>,
    /// Actionable hint for this specific failure.
    pub help: Option<Cow<'a, str>>,
    /// Whether this node is a nonfatal warning.
    pub warning: bool,
    /// Nested diagnostic, if any.
    pub cause: Option<&'a dyn Diagnostic>,
    /// Independent problems reported alongside this error.
    pub related: Option<Box<dyn Iterator<Item = &'a dyn Diagnostic> + 'a>>,
}

impl core::fmt::Debug for Details<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Details")
            .field("code", &self.code)
            .field("warning", &self.warning)
            .finish_non_exhaustive()
    }
}

impl<'a> Details<'a> {
    pub(crate) fn coded(code: &'static str) -> Self {
        Self { code: Some(code), ..Self::default() }
    }
    pub(crate) fn registered(code: &'static str) -> Self {
        Self::coded(code).with_help(help(code))
    }
    pub(crate) fn with_help(self, hint: impl Into<Cow<'a, str>>) -> Self {
        Self { help: Some(hint.into()), ..self }
    }
    pub(crate) fn caused_by(self, cause: &'a dyn Diagnostic) -> Self {
        Self { cause: Some(cause), ..self }
    }
    #[cfg(feature = "cli")]
    pub(crate) fn with_related<D: Diagnostic + 'a>(
        self,
        problems: impl IntoIterator<Item = &'a D, IntoIter: 'a>,
    ) -> Self {
        Self { related: Some(Box::new(problems.into_iter().map(as_diagnostic))), ..self }
    }
    #[cfg(feature = "cli")]
    pub(crate) fn warning(self) -> Self {
        Self { warning: true, ..self }
    }
}

#[cfg(feature = "cli")]
fn as_diagnostic(error: &impl Diagnostic) -> &dyn Diagnostic {
    error
}

impl Diagnostic for ParseError {
    fn details(&self) -> Details<'_> {
        const HTTPS: &str = "start the URL with https, as in https://npm.acme.dev";
        const CREDENTIALS: &str = "remove the user name and password, and pass credentials via SOFI_REGISTRY_TOKEN or SOFI_REGISTRIES_<NAME>_TOKEN";
        let detail = Details::coded(self.diagnostic_code());
        let hint = match self {
            Self::UnsupportedOrigin { .. } => HTTPS,
            Self::Insecure { .. } => "use https, or http only for localhost, 127.0.0.1 or [::1]",
            Self::Credentials { .. } => CREDENTIALS,
            Self::PackageName { .. }
            | Self::Range { .. }
            | Self::Integrity { .. }
            | Self::IntegrityLength { .. }
            | Self::IntegrityAmbiguous { .. }
            | Self::Url { .. }
            | Self::RegistryQueryOrFragment { .. } => return detail,
        };
        detail.with_help(hint)
    }
}

impl Diagnostic for ImportBaseProblem {
    fn details(&self) -> Details<'_> {
        Details::coded(self.diagnostic_code())
    }
}

#[cfg(test)]
mod tests;

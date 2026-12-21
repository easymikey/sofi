//! Stable diagnostic codes and their explanations for the CLI and reference pages.

mod cli;
mod commands;
mod config;
mod delivery;
mod findings;
mod generation;
mod invocation;
pub(crate) mod registry;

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
pub fn for_error(error: &dyn miette::Diagnostic) -> Option<&'static Entry> {
    core::iter::successors(Some(error), |cause| cause.diagnostic_source())
        .find_map(|cause| lookup(&cause.code()?.to_string()))
}

/// Short help for records emitted directly by commands rather than the CLI renderer.
pub(crate) fn help(code: &str) -> &'static str {
    lookup(code).map(|entry| entry.help).unwrap_or_default()
}

/// Keep native miette help available to callers outside the CLI renderer.
pub(crate) fn native_help(error: &dyn miette::Diagnostic) -> &'static str {
    error.code().map(|code| help(&code.to_string())).unwrap_or_default()
}

#[cfg(test)]
mod tests;

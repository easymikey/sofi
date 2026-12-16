//! Stable diagnostic codes and their explanations for the CLI and reference pages.

mod general;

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
    [general::ENTRIES].into_iter().flatten()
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
    entries().find(|entry| entry.code == code)
}

#[cfg(test)]
mod tests;

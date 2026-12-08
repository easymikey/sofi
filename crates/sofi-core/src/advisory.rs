//! Advisories as the pure side knows them: what a registry warns of one
//! release, and how asking for it fails.

use crate::{fetch::RegistryError, package_name::PackageId};

/// Why the advisories of a release are not known.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, miette::Diagnostic)]
pub enum Error {
    /// The registry did not answer.
    #[error("the advisories of {id} could not be read")]
    Lookup {
        /// The package release.
        id: PackageId,
        /// Why the registry did not answer.
        #[source]
        #[diagnostic_source]
        source: RegistryError,
    },
    /// A line of the answer is not an advisory.
    #[error("`{line}` is not an advisory of {id}: an id, a space, a title")]
    Line {
        /// The package release.
        id: PackageId,
        /// The line as sent.
        line: String,
    },
}

/// A registry warning returned in [`crate::exchange::Responses::advisories`].
/// The response key identifies the release; callers supply only the warning.
///
/// # Examples
///
/// ```
/// use sofi_core::advisory::AdvisoryRecord;
/// let warning = AdvisoryRecord { id: "GHSA-1".into(), title: "a bug".into() };
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdvisoryRecord {
    /// The advisory's id.
    pub id: String,
    /// What it says.
    pub title: String,
}

/// One warning of a registry about one release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Advisory {
    /// The package release.
    pub package: PackageId,
    /// The advisory's id.
    pub id: String,
    /// What it says.
    pub title: String,
}

impl Advisory {
    /// The advisories in `text`, what a registry sent of the release
    /// `package`: one per line, `GHSA-1 the title`.
    ///
    /// # Errors
    ///
    /// [`Error::Line`] for a line that is no id and title.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_core::{advisory::{Advisory, Error}, package_name::{PackageId, PackageName}, range::Version};
    /// # fn main() -> Result<(), Box<dyn core::error::Error>> {
    /// let package = PackageId { name: "lit".parse::<PackageName>()?, version: Version::parse("3.0.0")? };
    /// let advisories = Advisory::parse(&package, "GHSA-1 a bug\n")?;
    /// assert_eq!(advisories.first().map(|found| found.title.as_str()), Some("a bug"));
    /// assert!(matches!(Advisory::parse(&package, "bare"), Err(Error::Line { .. })));
    /// # Ok(())
    /// # }
    /// ```
    pub fn parse(package: &PackageId, text: &str) -> Result<Vec<Self>, Error> {
        text.lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(|line| Self::of(package, line))
            .collect()
    }

    /// The advisory of one trimmed line: an id, a space, a title.
    fn of(package: &PackageId, line: &str) -> Result<Self, Error> {
        line.split_once(' ')
            .map(|(id, title)| Self {
                package: package.clone(),
                id: id.to_owned(),
                title: title.trim().to_owned(),
            })
            .ok_or_else(|| Error::Line { id: package.clone(), line: line.to_owned() })
    }
}

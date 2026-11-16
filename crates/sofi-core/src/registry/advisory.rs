//! Advisories as the pure side knows them: what a registry warns of one
//! release, and how asking for it fails.

use crate::{
    fetch::RegistryError,
    package::{PackageName, Version},
};

/// Why the advisories of a release are not known.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, miette::Diagnostic)]
pub enum Error {
    /// The registry did not answer.
    #[error("the advisories of {name} {version} could not be read")]
    Lookup {
        /// The package.
        name: PackageName,
        /// The release.
        version: Version,
        /// Why the registry did not answer.
        #[source]
        #[diagnostic_source]
        source: RegistryError,
    },
    /// A line of the answer is not an advisory.
    #[error("`{line}` is not an advisory of {name} {version}: an id, a space, a title")]
    Line {
        /// The package.
        name: PackageName,
        /// The release.
        version: Version,
        /// The line as sent.
        line: String,
    },
}

/// One warning of a registry about one release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Advisory {
    /// The package.
    pub name: PackageName,
    /// The release.
    pub version: Version,
    /// The advisory's id.
    pub id: String,
    /// What it says.
    pub title: String,
}

impl Advisory {
    /// The advisories in `text`, what a registry sent of `name` at
    /// `version`: one per line, `GHSA-1 the title`.
    ///
    /// # Errors
    ///
    /// [`Error::Line`] for a line that is no id and title.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_core::{registry::advisory::{Advisory, Error}, package::{PackageName, Version}};
    /// # fn main() -> Result<(), Box<dyn core::error::Error>> {
    /// let advisories = Advisory::parse(&PackageName::try_from("lit")?, &Version::parse("3.0.0")?, "GHSA-1 a bug\n")?;
    /// assert_eq!(advisories.first().map(|found| found.title.as_str()), Some("a bug"));
    /// assert!(matches!(
    ///     Advisory::parse(&PackageName::try_from("lit")?, &Version::parse("3.0.0")?, "bare"),
    ///     Err(Error::Line { .. })
    /// ));
    /// # Ok(())
    /// # }
    /// ```
    pub fn parse(name: &PackageName, version: &Version, text: &str) -> Result<Vec<Self>, Error> {
        text.lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(|line| Self::of(name, version, line))
            .collect()
    }

    /// The advisory of one trimmed line: an id, a space, a title.
    fn of(name: &PackageName, version: &Version, line: &str) -> Result<Self, Error> {
        let (name, version) = (name.clone(), version.clone());
        line.split_once(' ')
            .map(|(id, title)| Self {
                name: name.clone(),
                version: version.clone(),
                id: id.to_owned(),
                title: title.trim().to_owned(),
            })
            .ok_or_else(|| Error::Line { name, version, line: line.to_owned() })
    }
}

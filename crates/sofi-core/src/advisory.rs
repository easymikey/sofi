//! Registry advisories for package releases.

use sofi_types::package_name::PackageId;

use crate::fetch::RegistryError;

/// Why the advisories of a release are not known.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    /// The registry did not answer.
    #[error("the advisories of {id} could not be read")]
    Lookup {
        /// The package release.
        id: PackageId,
        /// Why the registry did not answer.
        #[source]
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

impl crate::diagnostics::Diagnostic for Error {
    fn details(&self) -> crate::diagnostics::Details<'_> {
        use crate::diagnostics::Details;
        match self {
            Self::Lookup { source, .. } => source.details().caused_by(source),
            Self::Line { .. } => Details::coded("SOFI0410"),
        }
    }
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
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{} {}: {id} {title}", package.name, package.version)]
pub struct Advisory {
    /// The package release.
    pub package: PackageId,
    /// The advisory's id.
    pub id: String,
    /// What it says.
    pub title: String,
}

impl crate::diagnostics::Diagnostic for Advisory {
    fn details(&self) -> crate::diagnostics::Details<'_> {
        use crate::diagnostics::Details;
        Details::coded("SOFI0411").warning()
    }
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

#[cfg(test)]
mod tests {
    use crate::diagnostics::Diagnostic as _;
    use sofi_types::{package_name::PackageId, range::Version};

    use crate::{
        advisory::{Advisory, Error},
        fetch::RegistryError,
    };

    #[test]
    fn malformed_advisory_is_distinct_from_a_registry_warning() {
        let id =
            PackageId { name: "lit".parse().unwrap(), version: Version::parse("3.0.0").unwrap() };
        let error = Advisory::parse(&id, "GHSA-1").unwrap_err();
        assert_eq!(error.code().unwrap(), "SOFI0410");
        let warnings = Advisory::parse(&id, "GHSA-1 Input validation").unwrap();
        let warning = warnings.first().unwrap();
        assert_eq!(warning.code().unwrap(), "SOFI0411");
        assert!(warning.details().warning);
    }

    #[test]
    fn lookup_keeps_request_specific_authorization_help() {
        let id =
            PackageId { name: "lit".parse().unwrap(), version: Version::parse("3.0.0").unwrap() };
        let help = "check read permission for the audit endpoint";
        let source = RegistryError::Unauthorized {
            name: id.name.clone(),
            authority: "packages.example".into(),
            status: 403,
            help: help.into(),
        };
        let error = Error::Lookup { id, source };
        assert_eq!(error.code().unwrap(), "SOFI0315");
        assert_eq!(error.help().unwrap().to_string(), help);
        assert_eq!(error.diagnostic_source().unwrap().code().unwrap(), "SOFI0315");
    }
}

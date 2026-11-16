//! The packument of a package, as the resolver reads it: what a registry
//! knows about one package, already parsed.

use alloc::{collections::BTreeMap, rc::Rc};

use crate::package::{Integrity, PackageName, ParseError, Range, TarballUrl, Version};

/// What a registry knows about one package.
///
/// # Examples
///
/// ```
/// # use sofi_core::registry::Packument;
/// let packument = Packument { releases: Default::default(), latest: None };
/// assert!(packument.releases.is_empty());
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct Packument {
    /// Every usable release, by version.
    pub releases: BTreeMap<Version, Rc<Release>>,
    /// The `latest` dist-tag, when it names a release.
    pub latest: Option<Version>,
}

/// One version of a package.
///
/// # Examples
///
/// ```
/// # use sofi_core::{package::{Integrity, TarballUrl}, registry::Release};
/// # fn main() -> Result<(), Box<dyn core::error::Error>> {
/// let release = Release {
///     dependencies: Ok(Default::default()),
///     tarball: TarballUrl::try_from("https://r/x.tgz")?,
///     integrity: Integrity::try_from("sha512-x")?,
/// };
/// assert!(release.dependencies.is_ok());
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct Release {
    /// Package name to npm range: `dependencies` and `peerDependencies`
    /// without the optional ones. Err keeps today's behaviour: a bad range
    /// fails only when the resolver tries this release.
    pub dependencies: Result<BTreeMap<PackageName, Range>, BadDependency>,
    /// Where the tarball is served.
    pub tarball: TarballUrl,
    /// The digest the tarball must have.
    pub integrity: Integrity,
}

/// A dependency of a release whose name or range cannot be read: its name as
/// written, and which of the two is wrong.
///
/// # Examples
///
/// ```
/// # use sofi_core::registry::dependency;
/// let bad = dependency(("lib".to_owned(), "banana".to_owned()));
/// assert_eq!(bad.err().map(|bad| bad.dependency), Some("lib".to_owned()));
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct BadDependency {
    /// The dependency's name as written.
    pub dependency: String,
    /// Which of its name and range is wrong.
    pub source: ParseError,
}

/// A raw dependency entry, read.
///
/// # Errors
///
/// [`BadDependency`] when the name or the range does not parse.
///
/// # Examples
///
/// ```
/// # use sofi_core::registry::{BadDependency, dependency};
/// # fn main() -> Result<(), BadDependency> {
/// let (name, _) = dependency(("lib".to_owned(), "^1".to_owned()))?;
/// assert_eq!(name.as_str(), "lib");
/// # Ok(())
/// # }
/// ```
pub fn dependency((name, range): (String, String)) -> Result<(PackageName, Range), BadDependency> {
    PackageName::try_from(name.as_str())
        .and_then(|package| Range::try_from(range.as_str()).map(|parsed| (package, parsed)))
        .map_err(|source| BadDependency { dependency: name, source })
}

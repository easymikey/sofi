//! Package-relative paths selected for vendoring.

use alloc::collections::{BTreeMap, BTreeSet};
use core::str::FromStr;
use std::path::{Component, Path, PathBuf};

use crate::package_name::PackageName;

/// A path inside a package that `sofi vendor` copies as it is: relative to
/// the package root, without a `..`.
///
/// # Examples
///
/// ```
/// use sofi_core::config::AssetPath;
///
/// # fn main() -> Result<(), sofi_core::config::AssetPathError> {
/// let path = "./dist/assets".parse::<AssetPath>()?;
/// assert_eq!(path.as_path(), std::path::Path::new("dist/assets"));
/// assert!("../dist".parse::<AssetPath>().is_err());
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Deserialize)]
#[serde(try_from = "String")]
pub struct AssetPath(PathBuf);

/// Why a text is no [`AssetPath`].
#[derive(Debug, PartialEq, Eq, thiserror::Error, miette::Diagnostic)]
pub enum AssetPathError {
    /// There is no path in it.
    #[error("an asset path is empty")]
    #[diagnostic(code(SOFI0230))]
    Empty,
    /// It starts at a root or a drive, not in the package.
    #[error("{path} is not relative to the package")]
    #[diagnostic(code(SOFI0231))]
    Absolute {
        /// The text.
        path: String,
    },
    /// It goes up out of the package.
    #[error("{path} leaves the package")]
    #[diagnostic(code(SOFI0232))]
    Parent {
        /// The text.
        path: String,
    },
}

impl AssetPath {
    /// The path, relative to the package root.
    #[must_use]
    pub fn as_path(&self) -> &Path {
        &self.0
    }
}

impl FromStr for AssetPath {
    type Err = AssetPathError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let path = Path::new(text);
        let outside = path
            .components()
            .find(|part| !matches!(part, Component::Normal(_) | Component::CurDir));
        let kept: PathBuf = path.components().filter(|part| *part != Component::CurDir).collect();
        match outside {
            Some(Component::ParentDir) => Err(AssetPathError::Parent { path: text.to_owned() }),
            Some(_) => Err(AssetPathError::Absolute { path: text.to_owned() }),
            None if kept.as_os_str().is_empty() => Err(AssetPathError::Empty),
            None => Ok(Self(kept)),
        }
    }
}

impl TryFrom<String> for AssetPath {
    type Error = AssetPathError;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        text.parse()
    }
}

/// The paths each package lists as `assets`, by the key of its entry.
pub type Assets = BTreeMap<PackageName, Vec<AssetPath>>;

/// Explicit bundle files and the roots from which ordinary modules are reachable.
#[derive(Debug, Default, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Bundles {
    pub(crate) files: BTreeMap<PackageName, AssetPath>,
    pub(crate) roots: BTreeSet<PackageName>,
}

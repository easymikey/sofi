//! Package-relative paths selected for vendoring.

use alloc::collections::{BTreeMap, BTreeSet};
use core::str::FromStr;
use std::path::{Component, Path, PathBuf};

use sofi_types::package_name::PackageName;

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
        let kept = Path::new(text)
            .components()
            .filter_map(|part| asset_component(part, text))
            .collect::<Result<PathBuf, _>>()?;
        (!kept.as_os_str().is_empty()).then_some(Self(kept)).ok_or(AssetPathError::Empty)
    }
}

fn asset_component<'a>(
    part: Component<'a>,
    text: &str,
) -> Option<Result<Component<'a>, AssetPathError>> {
    match part {
        Component::CurDir => None,
        Component::Normal(_) => Some(Ok(part)),
        Component::ParentDir => Some(Err(AssetPathError::Parent { path: text.to_owned() })),
        Component::Prefix(_) | Component::RootDir => {
            Some(Err(AssetPathError::Absolute { path: text.to_owned() }))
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

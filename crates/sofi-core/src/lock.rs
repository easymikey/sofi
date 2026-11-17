//! What is already pinned: the `[pins]` of a config file, or the pins the
//! search made for a library folder. `fetch` and `vendor` start from it.

use std::path::PathBuf;

use crate::{file::Paths, package::Pins};

/// Packages and library folders, and the directory whose `.npmrc` routes them.
#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use = "a value does nothing until the plan goes on from it"]
pub struct Locked {
    dir: PathBuf,
    libraries: Vec<PathBuf>,
    pins: Pins,
}

impl Locked {
    /// The packages `pins` name, to fetch against the digest each pin holds;
    /// `dir` is the directory of the config file, `libraries` the folders of
    /// its path libraries.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_core::{lock::Locked, package::Pins};
    /// let locked = Locked::pinned("app".into(), vec!["app/ui".into()], Pins::default());
    /// assert!(locked.pins().is_empty());
    /// assert_eq!(locked.libraries().len(), 1);
    /// ```
    pub fn pinned(dir: PathBuf, libraries: Vec<PathBuf>, pins: Pins) -> Self {
        Self { dir, libraries, pins }
    }

    /// The folders of the libraries whose files go with the packages: the
    /// path libraries of the config file, or the library folder.
    #[must_use]
    pub fn libraries(&self) -> &[PathBuf] {
        &self.libraries
    }

    /// The packages, in the order of their names.
    #[must_use]
    pub fn pins(&self) -> &Pins {
        &self.pins
    }
}

/// Reading a lock reads no file, only the `.npmrc` beside the config file that routes the packages.
impl Paths for Locked {
    fn paths(&self) -> Vec<PathBuf> {
        Vec::new()
    }

    fn npmrc(&self) -> Option<PathBuf> {
        Some(self.dir.clone())
    }
}

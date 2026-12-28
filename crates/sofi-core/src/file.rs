//! File and directory queries and their results.

use core::fmt;
#[cfg(feature = "cli")]
use std::path::Path;
use std::path::PathBuf;

use sofi_types::package_name::PackageId;

/// An IO failure as a value that can be compared: its kind, and the code of
/// the operating system when it gave one. It prints as `std::io::Error` does,
/// the system's text with `(os error N)` where there is a code.
///
/// # Examples
///
/// ```
/// # use sofi_core::file::Cause;
/// assert_eq!(Cause::from(std::io::ErrorKind::NotFound).to_string(), "entity not found");
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("{}", os.map(std::io::Error::from_raw_os_error).unwrap_or_else(|| (*kind).into()))]
pub struct Cause {
    kind: std::io::ErrorKind,
    os: Option<i32>,
}

impl Cause {
    /// A file that is not there, as the system says it: code 2 is `ENOENT` on
    /// Unix and `ERROR_FILE_NOT_FOUND` on Windows.
    pub const NOT_FOUND: Self = Self { kind: std::io::ErrorKind::NotFound, os: Some(2) };
}

impl From<&std::io::Error> for Cause {
    fn from(error: &std::io::Error) -> Self {
        Self { kind: error.kind(), os: error.raw_os_error() }
    }
}

impl From<std::io::ErrorKind> for Cause {
    fn from(kind: std::io::ErrorKind) -> Self {
        Self { kind, os: None }
    }
}

/// Why a file or a directory could not be used.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    /// The world could not read the file.
    #[error("cannot read {}", path.display())]
    Read {
        /// The file.
        path: PathBuf,
        /// What the world said.
        #[source]
        cause: Cause,
    },
    /// The world could not write the file.
    #[error("cannot write {}", path.display())]
    Write {
        /// The file.
        path: PathBuf,
        /// What the world said.
        #[source]
        cause: Cause,
    },
    /// The project file changed since the command read it.
    #[error("{} changed while sofi was preparing the edit", path.display())]
    ConfigChanged {
        /// The project file that was going to be edited.
        path: PathBuf,
    },
    /// Another project edit owns the staging file beside the target.
    #[error("cannot edit the file while {} exists", lock.display())]
    ConfigLocked {
        /// The staging file.
        lock: PathBuf,
    },
    /// A generated file is, or sits under, a symbolic link.
    #[error("{} is a symbolic link; sofi does not write through it", link.display())]
    Symlink {
        /// The link.
        link: PathBuf,
    },
    /// A file that has to be there is not.
    #[error("{} does not exist", path.display())]
    Missing {
        /// The file.
        path: PathBuf,
    },
    /// A file that has to be text is not UTF-8.
    #[error("{} is not UTF-8 text", path.display())]
    NotText {
        /// The file.
        path: PathBuf,
    },
    /// The `Cargo.toml` beside the config file is not TOML, so it cannot be
    /// told whether the config is in it.
    #[error("{} is not valid TOML", path.display())]
    NotToml {
        /// The `Cargo.toml`.
        path: PathBuf,
        /// What the TOML reader says.
        #[source]
        source: Box<toml_edit::de::Error>,
    },
    /// The config is in a `sofi.toml` and in a `Cargo.toml`.
    #[error("the config is in both {} and {}", sofi_toml.display(), cargo_toml.display())]
    BothConfigs {
        /// The `sofi.toml`.
        sofi_toml: PathBuf,
        /// The `Cargo.toml` with the table `[package.metadata.sofi]`.
        cargo_toml: PathBuf,
    },
    /// A package is not unpacked in the cache.
    #[error("{0} is not in the cache")]
    Uncached(PackageId),
}

impl crate::diagnostics::Diagnostic for Error {
    fn details(&self) -> crate::diagnostics::Details<'_> {
        use crate::diagnostics::Details;
        match self {
            Self::Read { .. } => Details::coded("SOFI0100"),
            Self::Write { .. } => Details::coded("SOFI0101"),
            Self::ConfigChanged { .. } => Details::registered("SOFI0102"),
            Self::ConfigLocked { .. } => Details::registered("SOFI0103"),
            Self::Symlink { .. } => Details::coded("SOFI0104"),
            Self::Missing { .. } => Details::coded("SOFI0105"),
            Self::NotText { .. } => Details::coded("SOFI0106"),
            Self::NotToml { .. } => Details::coded("SOFI0107"),
            Self::BothConfigs { .. } => Details::registered("SOFI0108"),
            Self::Uncached(_) => Details::coded("SOFI0109").with_help("run sofi fetch"),
        }
    }
}

/// A file as the world read it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum File {
    /// A file that is there.
    Found {
        /// Where it is.
        path: PathBuf,
        /// The content as stored, text or not.
        bytes: Vec<u8>,
        /// Its Unix permission bits, which `vendor` copies over as
        /// `std::fs::copy` does; none on a system without them.
        mode: Option<u32>,
    },
    /// A file that is not there.
    Missing {
        /// Where it would be.
        path: PathBuf,
    },
}

impl File {
    /// The path and the text of a file that has to be there.
    ///
    /// # Errors
    ///
    /// The file is missing, or is not UTF-8 text.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_core::file::{Error, File};
    /// # fn main() -> Result<(), Error> {
    /// let file = File::Found { path: "a.txt".into(), bytes: b"hi".to_vec(), mode: None };
    /// assert_eq!(file.into_text()?.1, "hi");
    /// # Ok(())
    /// # }
    /// ```
    pub fn into_text(self) -> Result<(PathBuf, String), Error> {
        match self {
            Self::Missing { path } => Err(Error::Missing { path }),
            Self::Found { .. } => self.into_text_or_empty(),
        }
    }

    pub(crate) fn into_text_or_empty(self) -> Result<(PathBuf, String), Error> {
        let (path, bytes) = self.into_bytes_or_empty();
        match String::from_utf8(bytes) {
            Ok(text) => Ok((path, text)),
            Err(_) => Err(Error::NotText { path }),
        }
    }

    /// The path and the bytes; a file that is not there yet is empty.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_core::file::File;
    /// assert!(File::Missing { path: "a".into() }.into_bytes_or_empty().1.is_empty());
    /// ```
    #[must_use]
    pub fn into_bytes_or_empty(self) -> (PathBuf, Vec<u8>) {
        match self {
            Self::Found { path, bytes, .. } => (path, bytes),
            Self::Missing { path } => (path, Vec::new()),
        }
    }
}

/// A directory requested by a file listing.
///
/// # Examples
///
/// ```
/// # use sofi_core::file::Dir;
/// let dir = Dir::VendorDestination {
///     root: "vendor/widget@1.0.0".into(),
///     out: "vendor".into(),
/// };
/// assert_eq!(dir.to_string(), "vendor/widget@1.0.0");
/// ```
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Dir {
    /// An unpacked package of the cache.
    Cached(PackageId),
    /// A folder of the project.
    Folder(PathBuf),
    /// A package tree, excluding the resolved vendor output directory.
    VendorSource {
        /// The package directory.
        root: PathBuf,
        /// The output directory to skip when nested under the package.
        out: PathBuf,
        /// Only the bundle and source map when configured, otherwise all ordinary files.
        files: Option<Vec<PathBuf>>,
    },
    /// An optional vendor output tree whose entries must all be directories or regular files.
    VendorDestination {
        /// The package's destination directory.
        root: PathBuf,
        /// The output directory where symlink checks start.
        out: PathBuf,
    },
}

impl fmt::Display for Dir {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let dir = match self {
            Self::Cached(id) => return write!(f, "{id}"),
            Self::Folder(root)
            | Self::VendorDestination { root, .. }
            | Self::VendorSource { root, .. } => root,
        };
        dir.display().fmt(f)
    }
}

/// A value that can be followed by `.read()`: it names the files it wants.
#[diagnostic::on_unimplemented(
    message = "`read` needs paths: `{Self}` names no files",
    label = "this value has no files to read",
    note = "`.read()` goes on a value with `impl file::Paths`, at a value that holds one"
)]
#[cfg(feature = "cli")]
pub trait Paths {
    /// The non-config files to read, disjoint from [`Paths::config`].
    fn paths(&self) -> Vec<PathBuf> {
        Vec::new()
    }

    /// The directory whose `.npmrc` is read with the files, as the config
    /// file it sits beside is: its registries come with the answer
    /// ([`Read::into_parts_with_registries`](crate::plan::answer::Read::into_parts_with_registries)).
    /// None for a read that wants no registries.
    fn npmrc(&self) -> Option<PathBuf> {
        None
    }

    /// The config file, disjoint from [`Paths::paths`]: the read also asks for
    /// any `Cargo.toml` beside it, and answers with the selected file
    /// ([`config::select_config_file`](crate::config::select_config_file)) in
    /// [`Read::into_config_parts`](crate::plan::answer::Read::into_config_parts).
    /// None when no config file is read.
    fn config(&self) -> Option<&Path> {
        None
    }
}

/// A value that can be followed by `.list()`: it names directories.
#[diagnostic::on_unimplemented(
    message = "`list` needs directories: `{Self}` names none",
    label = "this value has no directories to list",
    note = "`.list()` goes on a value with `impl file::Dirs`, at a value that holds one"
)]
#[cfg(feature = "cli")]
pub trait Dirs {
    /// The directories to list.
    fn dirs(&self) -> Vec<Dir>;
}

/// A `(source, destination)` pair of file paths to compare before copying.
///
/// # Examples
///
/// ```
/// # use sofi_core::file::CopyPair;
/// let pair = CopyPair { from: "src.js".into(), to: "dst.js".into() };
/// assert_eq!(pair.from, std::path::Path::new("src.js"));
/// ```
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct CopyPair {
    /// Source file path.
    pub from: PathBuf,
    /// Destination file path.
    pub to: PathBuf,
}

/// Whether a destination file already matches its source file or needs copying.
///
/// # Examples
///
/// ```
/// # use sofi_core::file::CopyStatus;
/// assert_ne!(CopyStatus::Unchanged, CopyStatus::Copy { source_mode: Some(0o644) });
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyStatus {
    /// The destination already exists with matching bytes and compatible permissions.
    Unchanged,
    /// The destination is missing or differs from the source and must be copied.
    Copy {
        /// Raw Unix permission bits of the source file (`mode & 0o7777`), if any.
        source_mode: Option<u32>,
    },
}

/// A value that can be followed by `.check_copies()`: it names `(from, to)`
/// file pairs to compare without loading file contents into memory.
#[diagnostic::on_unimplemented(
    message = "`check_copies` needs copy pairs: `{Self}` names none",
    label = "this value has no file copy pairs to compare",
    note = "`.check_copies()` goes on a value with `impl file::CopyPairs`, at a value that holds one"
)]
#[cfg(feature = "cli")]
pub trait CopyPairs {
    /// The `(source, destination)` file pairs to check.
    fn pairs(&self) -> Vec<CopyPair>;
}

#[cfg(test)]
mod tests {
    use core::error::Error as _;
    use std::io;

    use rstest::rstest;

    use crate::file::{Cause, Error};

    #[rstest]
    #[case::os(io::Error::from_raw_os_error(2))]
    #[case::kind(io::ErrorKind::InvalidData.into())]
    fn read_error_preserves_the_typed_cause_and_its_message(#[case] io: io::Error) {
        let cause = Cause::from(&io);
        let error = Error::Read { path: "input".into(), cause };
        assert_eq!(crate::diagnostics::Diagnostic::code(&error).unwrap(), "SOFI0100");
        let source = error.source().unwrap();
        assert_eq!(source.downcast_ref::<Cause>(), Some(&cause));
        assert_eq!(source.to_string(), io.to_string());
        assert!(source.source().is_none());
    }
}

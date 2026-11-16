//! What the shell tells while it works: progress as values, filtered by the
//! verbosity the command line sets.

use std::path::PathBuf;

use crate::{
    elements,
    file::Dir,
    package::{PackageName, RegistryUrl, Version},
};

/// How much of what happens is told. A setting of the entry: `-q`, `-v`.
///
/// # Examples
///
/// ```
/// # use sofi_core::event::Verbosity;
/// assert_eq!(Verbosity::from((true, false)), Verbosity::Quiet);
/// assert!(Verbosity::Quiet < Verbosity::Verbose);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Verbosity {
    /// Only what the run cannot do without telling.
    Quiet,
    /// The default.
    Normal,
    /// Every step.
    Verbose,
}

/// The flags `-q` and `-v`, as clap sets them; `-q` wins, clap refuses both.
impl From<(bool, bool)> for Verbosity {
    fn from((quiet, verbose): (bool, bool)) -> Self {
        match (quiet, verbose) {
            (true, _) => Self::Quiet,
            (false, true) => Self::Verbose,
            (false, false) => Self::Normal,
        }
    }
}

/// Something the shell did or is about to do, told as it happens.
///
/// # Examples
///
/// ```
/// # use sofi_core::event::{Event, Verbosity};
/// let event = Event::Wrote("sofi.toml".into());
/// assert_eq!(event.to_string(), "wrote sofi.toml");
/// assert_eq!(event.level(), Verbosity::Normal);
/// ```
// Derives `Error` only for a `Display` written in the attributes, which the
// nesting lint lets through where a hand-written `fmt` with blocks is not.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Event {
    /// A file is read.
    #[error("reading {}", .0.display())]
    Reading(PathBuf),
    /// The `.npmrc` of this directory is read.
    #[error("routing by {}", .0.join(".npmrc").display())]
    Routing(PathBuf),
    /// A directory is listed.
    #[error("listing {0}")]
    Listing(Dir),
    /// A manifest is described.
    #[error("describing {0}")]
    Describing(elements::Manifest),
    /// A packument is asked of a registry.
    #[error("looking up {name} from {}", registry.as_str())]
    LookingUp {
        /// The package.
        name: PackageName,
        /// The registry asked.
        registry: RegistryUrl,
    },
    /// The advisories of one release are asked of a registry.
    #[error("auditing {name} {version} at {}", registry.as_str())]
    Auditing {
        /// The package.
        name: PackageName,
        /// The release.
        version: Version,
        /// The registry asked.
        registry: RegistryUrl,
    },
    /// A tarball is put into the cache.
    #[error("installing {name} {version}")]
    Installing {
        /// The package.
        name: PackageName,
        /// The release.
        version: Version,
    },
    /// An answer of the person was refused.
    #[error("`{answer}` will not do: {reason}")]
    Rejected {
        /// What was typed.
        answer: String,
        /// Why it will not do.
        reason: String,
    },
    /// A file is written.
    #[error("wrote {}", .0.display())]
    Wrote(PathBuf),
}

impl Event {
    /// The least verbosity that shows this event.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_core::event::{Event, Verbosity};
    /// assert_eq!(Event::Reading("a".into()).level(), Verbosity::Verbose);
    /// ```
    #[must_use]
    pub const fn level(&self) -> Verbosity {
        use Verbosity::{Normal, Quiet, Verbose};
        match self {
            Self::Rejected { .. } => Quiet,
            Self::LookingUp { .. }
            | Self::Auditing { .. }
            | Self::Installing { .. }
            | Self::Wrote(_) => Normal,
            Self::Reading(_) | Self::Routing(_) | Self::Listing(_) | Self::Describing(_) => Verbose,
        }
    }
}
